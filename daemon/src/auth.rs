use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tracing::{info, warn};
use url::Url;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive";
const SCOPES: &str = "https://www.googleapis.com/auth/drive https://www.googleapis.com/auth/userinfo.email";

#[derive(Debug, Deserialize)]
struct CredentialsFile {
    installed: Option<OAuthClientConfig>,
    web: Option<OAuthClientConfig>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OAuthClientConfig {
    pub client_id: String,
    pub client_secret: String,
    #[serde(default)]
    pub auth_uri: Option<String>,
    #[serde(default)]
    pub token_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub token_type: String,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    token_type: String,
    #[serde(default)]
    scope: Option<String>,
}

pub struct PendingOAuth {
    pub auth_url: String,
    listener: TcpListener,
    verifier: String,
    state: String,
    redirect_uri: String,
}

pub struct AuthManager {
    client_cfg: OAuthClientConfig,
    token_path: PathBuf,
    http: Client,
    token: Option<StoredToken>,
    needs_auth: Arc<AtomicBool>,
}

impl AuthManager {
    pub fn load(credentials_path: &Path, token_path: PathBuf) -> Result<Self> {
        let raw = std::fs::read_to_string(credentials_path).with_context(|| {
            format!(
                "File credenziali OAuth non trovato in {}",
                credentials_path.display()
            )
        })?;
        let parsed: CredentialsFile =
            serde_json::from_str(&raw).context("Formato credentials.json non valido")?;
        let client_cfg = parsed
            .installed
            .or(parsed.web)
            .ok_or_else(|| anyhow!("credentials.json non contiene la sezione 'installed' o 'web'"))?;

        let token = if token_path.exists() {
            match std::fs::read_to_string(&token_path)
                .ok()
                .and_then(|s| serde_json::from_str::<StoredToken>(&s).ok())
            {
                Some(t) => Some(t),
                None => {
                    warn!("token.json esistente illeggibile, sarà richiesta nuova auth");
                    None
                }
            }
        } else {
            None
        };

        let missing = token.is_none();
        Ok(Self {
            client_cfg,
            token_path,
            http: Client::new(),
            token,
            needs_auth: Arc::new(AtomicBool::new(missing)),
        })
    }

    pub fn needs_auth_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.needs_auth)
    }

    pub fn client_config(&self) -> OAuthClientConfig {
        self.client_cfg.clone()
    }

    pub fn apply_token(&mut self, new_tok: StoredToken) -> Result<()> {
        self.save_token(&new_tok)?;
        self.token = Some(new_tok);
        self.needs_auth.store(false, Ordering::Relaxed);
        Ok(())
    }

    pub fn invalidate_token(&mut self) {
        self.token = None;
        self.needs_auth.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.token_path);
    }

    pub async fn get_valid_access_token(&mut self, interactive_if_needed: bool) -> Result<String> {
        if let Some(tok) = &self.token {
            if tok.expires_at > Utc::now() + Duration::seconds(90) {
                self.needs_auth.store(false, Ordering::Relaxed);
                return Ok(tok.access_token.clone());
            }
            if let Some(refresh_tok) = tok.refresh_token.clone() {
                match self.refresh_access_token(&refresh_tok).await {
                    Ok(new_tok) => {
                        self.save_token(&new_tok)?;
                        self.token = Some(new_tok.clone());
                        self.needs_auth.store(false, Ordering::Relaxed);
                        return Ok(new_tok.access_token);
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        let is_revoked = msg.contains("invalid_grant")
                            || msg.contains("invalid_client")
                            || msg.contains("unauthorized_client");
                        if is_revoked {
                            warn!("Refresh token scaduto o revocato (possibile scadenza 7gg Testing): {e}");
                            self.token = None;
                            self.needs_auth.store(true, Ordering::Relaxed);
                        } else {
                            warn!("Errore temporaneo refresh token (rete?): {e}");
                            if !interactive_if_needed {
                                return Err(e);
                            }
                        }
                    }
                }
            } else {
                self.needs_auth.store(true, Ordering::Relaxed);
            }
        } else {
            self.needs_auth.store(true, Ordering::Relaxed);
        }

        if !interactive_if_needed {
            bail!("Autenticazione richiesta: eseguire il login via browser");
        }

        let new_tok = self.authorize_via_browser(None).await?;
        let access = new_tok.access_token.clone();
        self.apply_token(new_tok)?;
        Ok(access)
    }

    #[allow(dead_code)]
    pub async fn reauthorize(&mut self, login_hint: Option<&str>) -> Result<()> {
        let new_tok = self.authorize_via_browser(login_hint).await?;
        self.apply_token(new_tok)?;
        Ok(())
    }

    async fn refresh_access_token(&self, refresh_token: &str) -> Result<StoredToken> {
        let token_uri = self.client_cfg.token_uri.as_deref().unwrap_or(TOKEN_URL);
        let resp = self
            .http
            .post(token_uri)
            .form(&[
                ("client_id", self.client_cfg.client_id.as_str()),
                ("client_secret", self.client_cfg.client_secret.as_str()),
                ("refresh_token", refresh_token),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await?;

        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!("Errore refresh token: {body}");
        }

        let tr: TokenResponse = resp.json().await?;
        Ok(StoredToken {
            access_token: tr.access_token,
            refresh_token: tr.refresh_token.or_else(|| Some(refresh_token.to_string())),
            expires_at: Utc::now() + Duration::seconds(tr.expires_in),
            token_type: tr.token_type,
        })
    }

    pub async fn start_browser_auth(&self, login_hint: Option<&str>) -> Result<PendingOAuth> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");

        let verifier = random_urlsafe(48);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random_urlsafe(24);

        let auth_uri = self.client_cfg.auth_uri.as_deref().unwrap_or(AUTH_URL);
        let mut url = Url::parse(auth_uri)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("client_id", &self.client_cfg.client_id)
                .append_pair("redirect_uri", &redirect_uri)
                .append_pair("response_type", "code")
                .append_pair("scope", SCOPES)
                .append_pair("access_type", "offline")
                .append_pair("prompt", "consent")
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("state", &state);
            if let Some(hint) = login_hint.filter(|s| !s.is_empty()) {
                pairs.append_pair("login_hint", hint);
            }
        }

        Ok(PendingOAuth {
            auth_url: url.to_string(),
            listener,
            verifier,
            state,
            redirect_uri,
        })
    }

    pub async fn complete_pending_auth(
        client_cfg: &OAuthClientConfig,
        http: &Client,
        pending: PendingOAuth,
        timeout: std::time::Duration,
    ) -> Result<StoredToken> {
        let code = tokio::time::timeout(
            timeout,
            wait_for_oauth_callback(pending.listener, &pending.state),
        )
        .await
        .map_err(|_| anyhow!("Timeout attesa autenticazione Google (5 minuti)"))??;

        exchange_code_with_cfg(http, client_cfg, &code, &pending.verifier, &pending.redirect_uri)
            .await
    }

    pub async fn authorize_via_browser(&self, login_hint: Option<&str>) -> Result<StoredToken> {
        let pending = self.start_browser_auth(login_hint).await?;
        info!("Apertura browser per autenticazione Google OAuth2...");
        let auth_url_str = pending.auth_url.clone();
        if let Err(e) = std::process::Command::new("xdg-open")
            .arg(&auth_url_str)
            .spawn()
        {
            warn!("Impossibile aprire xdg-open ({e}). Apri manualmente:\n{auth_url_str}");
        } else {
            println!("Se il browser non si apre automaticamente, visita:\n{auth_url_str}");
        }

        Self::complete_pending_auth(
            &self.client_cfg,
            &self.http,
            pending,
            std::time::Duration::from_secs(300),
        )
        .await
    }

    fn save_token(&self, tok: &StoredToken) -> Result<()> {
        let json = serde_json::to_string_pretty(tok)?;
        std::fs::write(&self.token_path, json)?;
        std::fs::set_permissions(&self.token_path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
}

fn random_urlsafe(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

async fn exchange_code_with_cfg(
    http: &Client,
    client_cfg: &OAuthClientConfig,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<StoredToken> {
    let token_uri = client_cfg.token_uri.as_deref().unwrap_or(TOKEN_URL);
    let resp = http
        .post(token_uri)
        .form(&[
            ("client_id", client_cfg.client_id.as_str()),
            ("client_secret", client_cfg.client_secret.as_str()),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!("Scambio codice OAuth fallito: {body}");
    }

    let tr: TokenResponse = resp.json().await?;
    if let Some(ref granted) = tr.scope {
        let has_drive = granted.split_whitespace().any(|s| s == DRIVE_SCOPE);
        if !has_drive {
            bail!(
                "Permesso Google Drive mancante nel token (scope concessi: '{granted}'). \
                Ripeti il login e spunta la casella di accesso a Google Drive."
            );
        }
    }
    Ok(StoredToken {
        access_token: tr.access_token,
        refresh_token: tr.refresh_token,
        expires_at: Utc::now() + Duration::seconds(tr.expires_in),
        token_type: tr.token_type,
    })
}

async fn wait_for_oauth_callback(listener: TcpListener, expected_state: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut reader = BufReader::new(&mut socket);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).await?;

        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/");
        if !path.starts_with("/callback") {
            let _ = socket
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await;
            continue;
        }

        let parsed = Url::parse(&format!("http://127.0.0.1{path}"))?;
        let params: HashMap<_, _> = parsed.query_pairs().into_owned().collect();

        if let Some(err) = params.get("error") {
            let html = format!(
                "<html><body><h2>Autenticazione annullata</h2><p>Errore: {err}</p></body></html>"
            );
            write_http_response(&mut socket, &html).await?;
            bail!("OAuth2 negato dall'utente: {err}");
        }

        let state_ok = params.get("state").map(String::as_str) == Some(expected_state);
        let code = params.get("code").cloned();

        if !state_ok || code.is_none() {
            write_http_response(
                &mut socket,
                "<html><body><h2>Richiesta OAuth non valida</h2></body></html>",
            )
            .await?;
            bail!("Callback OAuth con state non valido o code mancante");
        }

        if let Some(granted_scope) = params.get("scope") {
            let has_drive = granted_scope.split_whitespace().any(|s| s == DRIVE_SCOPE);
            if !has_drive {
                write_http_response(
                    &mut socket,
                    "<html><body style='font-family:sans-serif;text-align:center;margin-top:60px;color:#c0392b'>\
                    <h2>Permesso Google Drive non selezionato!</h2>\
                    <p>Nella schermata Google devi <b>spuntare la casella</b> per consentire l'accesso a Google Drive.</p>\
                    <p>Chiudi questa scheda, torna in DriveSyncKDE e clicca di nuovo <b>Accedi con Google</b>.</p></body></html>",
                )
                .await?;
                bail!(
                    "Permesso Google Drive non concesso dall'utente nella schermata OAuth (scope: '{granted_scope}')"
                );
            }
        }

        write_http_response(
            &mut socket,
            "<html><body style='font-family:sans-serif;text-align:center;margin-top:60px'>\
            <h2>Autenticazione DriveSyncKDE completata!</h2>\
            <p>Puoi chiudere questa scheda e tornare all'applicazione.</p></body></html>",
        )
        .await?;

        return Ok(code.unwrap());
    }
}

async fn write_http_response(socket: &mut tokio::net::TcpStream, html: &str) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        html.len(),
        html
    );
    socket.write_all(resp.as_bytes()).await?;
    socket.flush().await?;
    Ok(())
}
