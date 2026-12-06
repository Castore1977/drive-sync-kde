use crate::auth::{AuthManager, OAuthClientConfig, PendingOAuth};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use reqwest::Client;
use serde::Deserialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

const DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";

#[derive(Debug, Deserialize)]
pub struct AboutResponse {
    pub user: AboutUser,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AboutUser {
    pub display_name: Option<String>,
    pub email_address: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveFile {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(default)]
    pub parents: Vec<String>,
    pub md5_checksum: Option<String>,
    pub size: Option<String>,
    pub modified_time: Option<String>,
    pub web_view_link: Option<String>,
    #[serde(default)]
    pub trashed: bool,
}

impl DriveFile {
    pub fn is_folder(&self) -> bool {
        self.mime_type == "application/vnd.google-apps.folder"
    }

    pub fn is_google_workspace_doc(&self) -> bool {
        self.mime_type.starts_with("application/vnd.google-apps.")
            && self.mime_type != "application/vnd.google-apps.folder"
            && self.mime_type != "application/vnd.google-apps.shortcut"
    }

    pub fn size_bytes(&self) -> i64 {
        self.size
            .as_deref()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileListResponse {
    next_page_token: Option<String>,
    files: Vec<DriveFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartPageTokenResponse {
    start_page_token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveChange {
    pub file_id: String,
    #[serde(default)]
    pub removed: bool,
    pub file: Option<DriveFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangesListResponse {
    next_page_token: Option<String>,
    new_start_page_token: Option<String>,
    #[serde(default)]
    changes: Vec<DriveChange>,
}

pub struct DriveClient {
    http: Client,
    auth: Arc<Mutex<AuthManager>>,
    needs_auth: Arc<AtomicBool>,
    interactive_auth: bool,
}

fn build_http_client() -> Client {
    Client::builder()
        .tcp_nodelay(true)
        .pool_max_idle_per_host(8)
        .pool_idle_timeout(std::time::Duration::from_secs(60))
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| Client::new())
}

impl DriveClient {
    pub fn new(auth: Arc<Mutex<AuthManager>>) -> Self {
        let needs_auth = auth
            .try_lock()
            .expect("AuthManager lock non conteso all'avvio")
            .needs_auth_flag();
        Self {
            http: build_http_client(),
            auth,
            needs_auth,
            interactive_auth: true,
        }
    }

    pub fn new_daemon(auth: Arc<Mutex<AuthManager>>) -> Self {
        let needs_auth = auth
            .try_lock()
            .expect("AuthManager lock non conteso all'avvio")
            .needs_auth_flag();
        Self {
            http: build_http_client(),
            auth,
            needs_auth,
            interactive_auth: false,
        }
    }

    /// Lock-free: non acquisisce mai il mutex di AuthManager (evita deadlock durante OAuth)
    pub fn needs_auth(&self) -> bool {
        self.needs_auth.load(Ordering::Relaxed)
    }

    async fn handle_api_auth_error(&self, status: reqwest::StatusCode, body: &str) {
        if status == reqwest::StatusCode::UNAUTHORIZED
            || (status == reqwest::StatusCode::FORBIDDEN
                && (body.contains("ACCESS_TOKEN_SCOPE_INSUFFICIENT")
                    || body.contains("insufficientPermissions")))
        {
            let mut guard = self.auth.lock().await;
            guard.invalidate_token();
        }
    }

    pub async fn begin_reauth(
        &self,
        login_hint: Option<&str>,
    ) -> Result<(String, PendingOAuth, OAuthClientConfig)> {
        let guard = self.auth.lock().await;
        let pending = guard.start_browser_auth(login_hint).await?;
        let url = pending.auth_url.clone();
        let cfg = guard.client_config();
        Ok((url, pending, cfg))
    }

    pub async fn finish_reauth(
        &self,
        pending: PendingOAuth,
        cfg: OAuthClientConfig,
    ) -> Result<()> {
        let new_tok = AuthManager::complete_pending_auth(
            &cfg,
            &self.http,
            pending,
            std::time::Duration::from_secs(300),
        )
        .await?;
        let mut guard = self.auth.lock().await;
        guard.apply_token(new_tok)?;
        Ok(())
    }

    async fn bearer(&self) -> Result<String> {
        let mut guard = self.auth.lock().await;
        guard.get_valid_access_token(self.interactive_auth).await
    }

    pub async fn about_get(&self) -> Result<AboutResponse> {
        let token = self.bearer().await?;
        let resp = self
            .http
            .get(format!("{DRIVE_API_BASE}/about"))
            .query(&[("fields", "user(displayName,emailAddress)")])
            .bearer_auth(token)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Drive about.get fallito ({status}): {text}");
        }
        Ok(resp.json().await?)
    }

    pub async fn get_start_page_token(&self) -> Result<String> {
        let token = self.bearer().await?;
        let resp = self
            .http
            .get(format!("{DRIVE_API_BASE}/changes/startPageToken"))
            .bearer_auth(token)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Drive changes.getStartPageToken fallito ({status}): {text}");
        }
        let parsed: StartPageTokenResponse = resp.json().await?;
        Ok(parsed.start_page_token)
    }

    pub async fn find_folder_in_root(&self, folder_name: &str) -> Result<Option<DriveFile>> {
        let escaped = folder_name.replace('\'', "\\'");
        let q = format!(
            "'root' in parents and mimeType = 'application/vnd.google-apps.folder' and name = '{escaped}' and trashed = false"
        );
        let files = self.query_files(&q).await?;
        Ok(files.into_iter().next())
    }

    pub async fn get_file_metadata(&self, file_id: &str) -> Result<DriveFile> {
        let token = self.bearer().await?;
        let resp = self
            .http
            .get(format!("{DRIVE_API_BASE}/files/{file_id}"))
            .bearer_auth(token)
            .query(&[(
                "fields",
                "id,name,mimeType,parents,md5Checksum,size,modifiedTime,webViewLink,trashed",
            )])
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Drive files.get({file_id}) fallito ({status}): {text}");
        }
        Ok(resp.json().await?)
    }

    pub async fn list_children(&self, parent_id: &str) -> Result<Vec<DriveFile>> {
        let q = format!("'{parent_id}' in parents and trashed = false");
        self.query_files(&q).await
    }

    async fn query_files(&self, query: &str) -> Result<Vec<DriveFile>> {
        let mut all = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let token = self.bearer().await?;
            let mut req = self
                .http
                .get(format!("{DRIVE_API_BASE}/files"))
                .bearer_auth(token)
                .query(&[
                    ("q", query),
                    ("pageSize", "200"),
                    (
                        "fields",
                        "nextPageToken,files(id,name,mimeType,parents,md5Checksum,size,modifiedTime,webViewLink,trashed)",
                    ),
                ]);
            if let Some(pt) = &page_token {
                req = req.query(&[("pageToken", pt.as_str())]);
            }

            let resp = req.send().await?;
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                self.handle_api_auth_error(status, &text).await;
                bail!("Drive files.list fallito ({status}): {text}");
            }

            let parsed: FileListResponse = resp.json().await?;
            all.extend(parsed.files);
            match parsed.next_page_token {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }
        Ok(all)
    }

    pub async fn download_file(&self, file_id: &str, dest_path: &Path) -> Result<()> {
        if let Some(parent) = dest_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp_path = dest_path.with_extension("drivesync.tmp");
        let token = self.bearer().await?;

        let resp = self
            .http
            .get(format!("{DRIVE_API_BASE}/files/{file_id}"))
            .query(&[("alt", "media")])
            .bearer_auth(token)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Download file {file_id} fallito ({status}): {text}");
        }

        let file = tokio::fs::File::create(&tmp_path)
            .await
            .with_context(|| format!("Impossibile creare {}", tmp_path.display()))?;
        let mut writer = tokio::io::BufWriter::with_capacity(256 * 1024, file);
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            writer.write_all(&bytes).await?;
        }
        writer.flush().await?;
        drop(writer);

        tokio::fs::rename(&tmp_path, dest_path).await?;
        Ok(())
    }

    pub async fn list_changes_page(
        &self,
        page_token: &str,
    ) -> Result<(Vec<DriveChange>, Option<String>, Option<String>)> {
        let token = self.bearer().await?;
        let resp = self
            .http
            .get(format!("{DRIVE_API_BASE}/changes"))
            .bearer_auth(token)
            .query(&[
                ("pageToken", page_token),
                ("pageSize", "200"),
                ("includeRemoved", "true"),
                (
                    "fields",
                    "nextPageToken,newStartPageToken,changes(fileId,removed,file(id,name,mimeType,parents,md5Checksum,size,modifiedTime,webViewLink,trashed))",
                ),
            ])
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Drive changes.list fallito ({status}): {text}");
        }

        let parsed: ChangesListResponse = resp.json().await?;
        Ok((parsed.changes, parsed.next_page_token, parsed.new_start_page_token))
    }

    #[allow(dead_code)]
    pub async fn list_changes(&self, mut page_token: String) -> Result<(Vec<DriveChange>, String)> {
        let mut all_changes = Vec::new();
        loop {
            let (changes, next_page, new_start) = self.list_changes_page(&page_token).await?;
            all_changes.extend(changes);
            if let Some(next) = next_page {
                page_token = next;
            } else {
                let new_token = new_start.unwrap_or(page_token);
                return Ok((all_changes, new_token));
            }
        }
    }

    pub async fn create_folder(&self, name: &str, parent_id: &str) -> Result<DriveFile> {
        let token = self.bearer().await?;
        let body = serde_json::json!({
            "name": name,
            "mimeType": "application/vnd.google-apps.folder",
            "parents": [parent_id],
        });
        let resp = self
            .http
            .post(format!("{DRIVE_API_BASE}/files"))
            .bearer_auth(token)
            .query(&[("fields", "id,name,mimeType,parents,md5Checksum,size,modifiedTime,webViewLink,trashed")])
            .json(&body)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Creazione cartella su Drive fallita ({status}): {text}");
        }
        Ok(resp.json().await?)
    }

    pub async fn upload_file(
        &self,
        local_path: &Path,
        name: &str,
        parent_id: &str,
        existing_file_id: Option<&str>,
    ) -> Result<DriveFile> {
        const MULTIPART_THRESHOLD: u64 = 2 * 1024 * 1024; // 2 MiB
        let token = self.bearer().await?;
        let file_size = tokio::fs::metadata(local_path).await?.len();

        let (method, url, metadata) = if let Some(fid) = existing_file_id {
            (
                reqwest::Method::PATCH,
                format!("https://www.googleapis.com/upload/drive/v3/files/{fid}"),
                serde_json::json!({ "name": name }),
            )
        } else {
            (
                reqwest::Method::POST,
                "https://www.googleapis.com/upload/drive/v3/files".to_string(),
                serde_json::json!({ "name": name, "parents": [parent_id] }),
            )
        };

        // Fast-path per file <= 2 MiB: uploadType=multipart (1 solo round-trip HTTP)
        if file_size <= MULTIPART_THRESHOLD {
            let data = tokio::fs::read(local_path).await?;
            let boundary = "drivesync_multipart_7f8e9a1b2c3d";
            let body = build_multipart_body(boundary, &metadata, &data);

            let resp = self
                .http
                .request(method, &url)
                .bearer_auth(&token)
                .query(&[
                    ("uploadType", "multipart"),
                    ("fields", "id,name,mimeType,parents,md5Checksum,size,modifiedTime,webViewLink,trashed"),
                ])
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/related; boundary={boundary}"),
                )
                .body(body)
                .send()
                .await?;

            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                self.handle_api_auth_error(status, &text).await;
                bail!("Upload multipart fallito ({status}): {text}");
            }
            return Ok(resp.json().await?);
        }

        // Streaming resumable per file > 2 MiB (consumo RAM O(1), non carica il file in memoria)
        let init_resp = self
            .http
            .request(method, &url)
            .bearer_auth(&token)
            .query(&[
                ("uploadType", "resumable"),
                ("fields", "id,name,mimeType,parents,md5Checksum,size,modifiedTime,webViewLink,trashed"),
            ])
            .header("X-Upload-Content-Length", file_size.to_string())
            .json(&metadata)
            .send()
            .await?;

        if !init_resp.status().is_success() {
            let status = init_resp.status();
            let text = init_resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Avvio upload resumable fallito ({status}): {text}");
        }

        let upload_uri = init_resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("Header Location mancante nella risposta resumable")?
            .to_string();

        let file = tokio::fs::File::open(local_path).await?;
        let put_resp = self
            .http
            .put(&upload_uri)
            .header("Content-Length", file_size.to_string())
            .body(reqwest::Body::from(file))
            .send()
            .await?;

        if !put_resp.status().is_success() {
            let status = put_resp.status();
            let text = put_resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Upload streaming file fallito ({status}): {text}");
        }
        Ok(put_resp.json().await?)
    }

    pub async fn trash_file(&self, file_id: &str) -> Result<()> {
        let token = self.bearer().await?;
        let resp = self
            .http
            .patch(format!("{DRIVE_API_BASE}/files/{file_id}"))
            .bearer_auth(token)
            .json(&serde_json::json!({ "trashed": true }))
            .send()
            .await?;

        if !resp.status().is_success() && resp.status() != reqwest::StatusCode::NOT_FOUND {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            self.handle_api_auth_error(status, &text).await;
            bail!("Trash file {file_id} fallito ({status}): {text}");
        }
        Ok(())
    }
}

pub(crate) fn build_multipart_body(
    boundary: &str,
    metadata: &serde_json::Value,
    data: &[u8],
) -> Vec<u8> {
    let meta_json = metadata.to_string();
    let header_part = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta_json}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    let footer = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(header_part.len() + data.len() + footer.len());
    body.extend_from_slice(header_part.as_bytes());
    body.extend_from_slice(data);
    body.extend_from_slice(footer.as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_multipart_body_format() {
        let meta = serde_json::json!({"name": "test.txt", "parents": ["root"]});
        let payload = b"hello world";
        let body = build_multipart_body("bnd123", &meta, payload);
        let text = String::from_utf8(body).unwrap();
        assert!(text.starts_with("--bnd123\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n"));
        assert!(text.contains("\"name\":\"test.txt\""));
        assert!(text.contains("\r\n--bnd123\r\nContent-Type: application/octet-stream\r\n\r\nhello world\r\n--bnd123--\r\n"));
    }
}
