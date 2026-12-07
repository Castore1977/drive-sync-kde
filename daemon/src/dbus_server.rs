use crate::power::{PowerMonitor, PowerOverride};
use crate::sync_engine::{DaemonEvent, SyncEngine};
use anyhow::Result;
use futures_util::StreamExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, Mutex};
use tracing::{error, info, warn};
use zbus::{interface, object_server::SignalEmitter};

pub struct DriveSyncDbus {
    engine: Arc<SyncEngine>,
    power: Arc<PowerMonitor>,
    pending_auth: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
}

impl DriveSyncDbus {
    async fn start_auth_flow(&self, try_xdg_open: bool) -> String {
        let email = {
            let db = self.engine.db.lock().await;
            db.get_account().ok().flatten().map(|a| a.email)
        };
        let hint = email.as_deref().filter(|s| !s.is_empty());

        let (auth_url, pending, cfg) = match self.engine.drive.begin_reauth(hint).await {
            Ok(v) => v,
            Err(e) => {
                error!("Impossibile avviare il flusso OAuth2: {e}");
                return String::new();
            }
        };

        // Annulla eventuale tentativo OAuth precedente ancora in attesa
        {
            let mut prev = self.pending_auth.lock().await;
            if let Some(handle) = prev.take() {
                handle.abort();
            }
        }

        info!("Flusso OAuth2 avviato (URL pronto per il browser)");
        if try_xdg_open {
            if let Err(e) = std::process::Command::new("xdg-open").arg(&auth_url).spawn() {
                warn!("Impossibile avviare xdg-open dal demone ({e})");
            }
        }

        let engine = Arc::clone(&self.engine);
        let pending_auth = Arc::clone(&self.pending_auth);
        let handle = tokio::spawn(async move {
            match engine.drive.finish_reauth(pending, cfg).await {
                Ok(()) => {
                    info!("Riautenticazione Google completata con successo!");
                    let _ = engine
                        .events_tx
                        .send(DaemonEvent::GlobalStateChanged("active".to_string()));
                    engine.wake_sync();
                }
                Err(e) => {
                    error!("Riautenticazione fallita: {e}");
                }
            }
            let mut prev = pending_auth.lock().await;
            *prev = None;
        });

        let mut prev = self.pending_auth.lock().await;
        *prev = Some(handle.abort_handle());

        auth_url
    }
}

#[interface(name = "org.drivesync.Daemon1")]
impl DriveSyncDbus {
    /// Restituisce: (state, detail, email, sync_root, power_mode, on_battery, power_profile, pending_count)
    async fn get_status(&self) -> (String, String, String, String, String, bool, String, u32) {
        let p = self.engine.power_rx.borrow().clone();
        let needs_auth = self.engine.drive.needs_auth();
        let state = if needs_auth {
            "needs_auth".to_string()
        } else if !p.should_sync() {
            "paused".to_string()
        } else {
            "active".to_string()
        };
        let detail = if needs_auth {
            "Login Google richiesto".to_string()
        } else {
            p.reason_label().to_string()
        };

        let (email, sync_root, pending) = {
            let db = self.engine.db.lock().await;
            let acc = db.get_account().ok().flatten();
            let email = acc.as_ref().map(|a| a.email.clone()).unwrap_or_default();
            let root = acc
                .as_ref()
                .map(|a| a.local_root_path.clone())
                .unwrap_or_else(|| self.engine.sync_root.to_string_lossy().to_string());
            let q = db.list_pending_queue().map(|v| v.len() as u32).unwrap_or(0)
                + self.engine.pending_local_count()
                + self.engine.pending_remote_count();
            (email, root, q)
        };

        (
            state,
            detail,
            email,
            sync_root,
            p.override_mode.as_str().to_string(),
            p.on_battery,
            p.active_profile,
            pending,
        )
    }

    /// Restituisce lista: (rel_path, direction, status, bytes_done, bytes_total, error)
    async fn get_pending_queue(&self) -> Vec<(String, String, String, u64, u64, String)> {
        let mut items: Vec<(String, String, String, u64, u64, String)> = {
            let db = self.engine.db.lock().await;
            db.list_pending_queue()
                .unwrap_or_default()
                .into_iter()
                .map(|r| (r.rel_path, r.direction, r.status, r.bytes_done, r.bytes_total, r.error))
                .collect()
        };
        let mut seen: std::collections::HashSet<String> =
            items.iter().map(|i| i.0.clone()).collect();
        for (rel, size) in self.engine.pending_remote_items(200) {
            if seen.insert(rel.clone()) {
                items.push((rel, "down".to_string(), "pending_down".to_string(), 0, size, String::new()));
            }
        }
        for (rel, size) in self.engine.pending_local_items(200) {
            if seen.insert(rel.clone()) {
                items.push((rel, "up".to_string(), "pending_up".to_string(), 0, size, String::new()));
            }
        }
        items
    }

    /// Restituisce cronologia sincronizzazioni recenti: (timestamp_unix, rel_path, direction, outcome, size_bytes, detail)
    async fn get_recent_activity(
        &self,
        since_unix_secs: i64,
        limit: u32,
    ) -> Vec<(i64, String, String, String, u64, String)> {
        let db = self.engine.db.lock().await;
        db.list_recent_activity(since_unix_secs, limit)
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                (
                    r.timestamp,
                    r.rel_path,
                    r.direction,
                    r.outcome,
                    r.size_bytes,
                    r.detail,
                )
            })
            .collect()
    }

    /// Restituisce sottocartelle remote di drive_id ("root" per la root): (drive_id, name, selected)
    async fn get_remote_folder_children(&self, drive_id: String) -> Vec<(String, String, bool)> {
        let target = if drive_id.is_empty() {
            "root".to_string()
        } else {
            drive_id
        };
        let Ok(children) = self.engine.drive.list_children(&target).await else {
            return Vec::new();
        };
        let db = self.engine.db.lock().await;
        children
            .into_iter()
            .filter(|f| f.is_folder())
            .map(|f| {
                let selected = db.get_node(&f.id).ok().flatten().map(|n| n.selected).unwrap_or(false);
                (f.id, f.name, selected)
            })
            .collect()
    }

    async fn set_folder_selected(&self, drive_id: String, selected: bool) -> bool {
        let node_path = {
            let db = self.engine.db.lock().await;
            let _ = db.set_folder_selected(&drive_id, selected);
            db.get_node(&drive_id)
                .ok()
                .flatten()
                .map(|n| self.engine.sync_root.join(n.local_rel_path))
        };
        if !selected {
            if let Some(p) = node_path {
                let _ = tokio::fs::remove_dir_all(p).await;
            }
        } else {
            let engine = Arc::clone(&self.engine);
            tokio::spawn(async move {
                if let Ok(folder_meta) = engine.drive.get_file_metadata(&drive_id).await {
                    let _ = engine.sync_subtree(&folder_meta).await;
                }
            });
        }
        true
    }

    async fn set_power_override(&self, mode: String) -> bool {
        let Some(parsed) = PowerOverride::from_str(&mode) else {
            return false;
        };
        self.power.set_override(parsed).await;
        let db = self.engine.db.lock().await;
        let _ = db.set_power_override(parsed.as_str());
        true
    }

    async fn set_local_sync_root(&self, new_path: String) -> bool {
        let p = Path::new(&new_path);
        if !p.is_absolute() {
            return false;
        }
        if tokio::fs::create_dir_all(p).await.is_err() {
            return false;
        }
        let db = self.engine.db.lock().await;
        db.set_local_root_path(&new_path).is_ok()
    }

    /// Avvia un nuovo flusso OAuth2 locale e restituisce l'URL Google da aprire nel browser della UI.
    async fn start_auth(&self) -> String {
        self.start_auth_flow(false).await
    }

    async fn trigger_auth(&self) -> bool {
        !self.start_auth_flow(true).await.is_empty()
    }

    /// Restituisce badge per Dolphin: "synced" | "syncing" | "pending" | "error" | "paused" | "none"
    async fn get_path_badge(&self, local_path: String) -> String {
        let p = Path::new(&local_path);
        let Ok(rel) = p.strip_prefix(&self.engine.sync_root) else {
            return "none".to_string();
        };
        let rel_str = rel.to_string_lossy().to_string();
        let db = self.engine.db.lock().await;
        let badge = db
            .get_badge_for_rel_path(&rel_str)
            .unwrap_or_else(|_| "none".to_string());
        if badge != "none" && !self.engine.power_rx.borrow().should_sync() && badge == "pending" {
            return "paused".to_string();
        }
        badge
    }

    #[zbus(signal)]
    async fn queue_updated(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn global_state_changed(ctxt: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn path_badge_changed(
        ctxt: &SignalEmitter<'_>,
        local_path: &str,
        badge: &str,
    ) -> zbus::Result<()>;
}

const DBUS_NAME: &str = "org.drivesync.Daemon1";
const DBUS_PATH: &str = "/org/drivesync/Daemon1";

async fn connect_dbus(
    engine: Arc<SyncEngine>,
    power: Arc<PowerMonitor>,
    pending_auth: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
) -> Result<zbus::Connection> {
    let iface = DriveSyncDbus {
        engine,
        power,
        pending_auth,
    };
    let conn = zbus::connection::Builder::session()?
        .name(DBUS_NAME)?
        .serve_at(DBUS_PATH, iface)?
        .build()
        .await?;
    info!("Server D-Bus attivo su {DBUS_NAME}");
    Ok(conn)
}

async fn run_dbus_connection(
    conn: zbus::Connection,
    mut events_rx: broadcast::Receiver<DaemonEvent>,
) -> &'static str {
    let Ok(iface_ref) = conn
        .object_server()
        .interface::<_, DriveSyncDbus>(DBUS_PATH)
        .await
    else {
        return "interfaccia D-Bus non trovata";
    };

    let Ok(dbus_proxy) = zbus::fdo::DBusProxy::new(&conn).await else {
        return "impossibile creare DBusProxy";
    };
    let Ok(mut name_lost_stream) = dbus_proxy.receive_name_lost().await else {
        return "impossibile monitorare NameLost";
    };
    let Ok(well_known_name) = zbus::names::BusName::try_from(DBUS_NAME) else {
        return "nome D-Bus non valido";
    };

    let mut health_tick = tokio::time::interval(Duration::from_secs(30));
    health_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    health_tick.tick().await; // consuma il tick immediato

    loop {
        tokio::select! {
            ev = events_rx.recv() => {
                match ev {
                    Ok(ev) => {
                        let emitter = iface_ref.signal_emitter();
                        let res = match ev {
                            DaemonEvent::QueueUpdated => {
                                DriveSyncDbus::queue_updated(emitter).await
                            }
                            DaemonEvent::GlobalStateChanged(st) => {
                                DriveSyncDbus::global_state_changed(emitter, &st).await
                            }
                            DaemonEvent::PathBadgeChanged(p, b) => {
                                DriveSyncDbus::path_badge_changed(emitter, &p, &b).await
                            }
                        };
                        if let Err(e) = res {
                            warn!("Errore invio segnale D-Bus: {e}");
                            return "errore invio segnale D-Bus";
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return "canale eventi chiuso",
                }
            }
            sig = name_lost_stream.next() => {
                match sig {
                    Some(signal) => {
                        if let Ok(args) = signal.args() {
                            if args.name() == DBUS_NAME {
                                return "nome D-Bus perso (NameLost)";
                            }
                        }
                    }
                    None => return "socket D-Bus chiuso",
                }
            }
            _ = health_tick.tick() => {
                match dbus_proxy.get_name_owner(well_known_name.clone()).await {
                    Ok(owner) => {
                        if let Some(unique) = conn.unique_name() {
                            if owner.as_str() != unique.as_str() {
                                return "proprietà nome D-Bus persa";
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Health check D-Bus fallito: {e}");
                        return "health check D-Bus fallito";
                    }
                }
            }
        }
    }
}

pub async fn start_dbus_server(
    engine: Arc<SyncEngine>,
    power: Arc<PowerMonitor>,
    events_rx: broadcast::Receiver<DaemonEvent>,
) -> Result<()> {
    let pending_auth = Arc::new(Mutex::new(None));
    let initial_conn = connect_dbus(
        Arc::clone(&engine),
        Arc::clone(&power),
        Arc::clone(&pending_auth),
    )
    .await?;

    tokio::spawn(async move {
        let mut conn = initial_conn;
        let mut rx = events_rx;

        loop {
            let reason = run_dbus_connection(conn, rx).await;
            if reason == "canale eventi chiuso" {
                break;
            }
            warn!("Connessione D-Bus interrotta ({reason}): tentativo di riconnessione...");

            let mut backoff_secs = 2u64;
            loop {
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                match connect_dbus(
                    Arc::clone(&engine),
                    Arc::clone(&power),
                    Arc::clone(&pending_auth),
                )
                .await
                {
                    Ok(new_conn) => {
                        conn = new_conn;
                        rx = engine.events_tx.subscribe();
                        info!("Server D-Bus riconnesso con successo su {DBUS_NAME}");
                        break;
                    }
                    Err(e) => {
                        warn!(
                            "Riconnessione D-Bus fallita ({e}), nuovo tentativo tra {backoff_secs}s..."
                        );
                        backoff_secs = (backoff_secs * 2).min(15);
                    }
                }
            }
        }
    });

    Ok(())
}
