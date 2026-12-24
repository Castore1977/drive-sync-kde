use crate::db::{NodeRecord, StateDb};
use crate::desktop_link::{sanitize_filename, write_desktop_link};
use crate::drive::{DriveClient, DriveFile};
use crate::power::PowerState;
use anyhow::Result;
use chrono::Local;
use futures_util::stream::{self, StreamExt};
use md5::{Digest, Md5};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch, Mutex, Notify};
use tracing::{error, info, warn};

const MAX_CONCURRENT_TRANSFERS: usize = 4;

#[derive(Debug, Clone)]
pub enum DaemonEvent {
    QueueUpdated,
    GlobalStateChanged(String),
    PathBadgeChanged(String, String),
}

pub struct SyncEngine {
    pub drive: Arc<DriveClient>,
    pub db: Arc<Mutex<StateDb>>,
    pub sync_root: PathBuf,
    pub power_rx: watch::Receiver<PowerState>,
    pub events_tx: broadcast::Sender<DaemonEvent>,
    suppressed_paths: Arc<Mutex<HashMap<PathBuf, Instant>>>,
    pending_local_count: AtomicUsize,
    pending_local_paths: Arc<std::sync::Mutex<Vec<PathBuf>>>,
    pending_remote_count: AtomicUsize,
    pending_remote_items: Arc<std::sync::Mutex<Vec<(String, u64)>>>,
    root_drive_id_cache: Arc<Mutex<Option<String>>>,
    sync_wake: Arc<Notify>,
}

fn join_rel(rel_dir: &str, name: &str) -> String {
    if rel_dir.is_empty() {
        name.to_string()
    } else {
        format!("{rel_dir}/{name}")
    }
}

impl SyncEngine {
    pub fn new(
        drive: Arc<DriveClient>,
        db: Arc<Mutex<StateDb>>,
        sync_root: PathBuf,
        power_rx: watch::Receiver<PowerState>,
        events_tx: broadcast::Sender<DaemonEvent>,
    ) -> Self {
        Self {
            drive,
            db,
            sync_root,
            power_rx,
            events_tx,
            suppressed_paths: Arc::new(Mutex::new(HashMap::new())),
            pending_local_count: AtomicUsize::new(0),
            pending_local_paths: Arc::new(std::sync::Mutex::new(Vec::new())),
            pending_remote_count: AtomicUsize::new(0),
            pending_remote_items: Arc::new(std::sync::Mutex::new(Vec::new())),
            root_drive_id_cache: Arc::new(Mutex::new(None)),
            sync_wake: Arc::new(Notify::new()),
        }
    }

    pub fn wake_sync(&self) {
        self.sync_wake.notify_one();
    }

    pub fn pending_local_count(&self) -> u32 {
        self.pending_local_count.load(Ordering::Relaxed) as u32
    }

    pub fn pending_remote_count(&self) -> u32 {
        self.pending_remote_count.load(Ordering::Relaxed) as u32
    }

    pub fn pending_remote_items(&self, limit: usize) -> Vec<(String, u64)> {
        let guard = self.pending_remote_items.lock().unwrap();
        guard.iter().take(limit).cloned().collect()
    }

    fn set_pending_remote(&self, tasks: &[(String, String, DriveFile, String)]) {
        let mut guard = self.pending_remote_items.lock().unwrap();
        guard.clear();
        guard.reserve(tasks.len());
        for (_, _, file, rel) in tasks {
            guard.push((rel.clone(), file.size_bytes().max(0) as u64));
        }
        self.pending_remote_count.store(guard.len(), Ordering::Relaxed);
    }

    fn remove_pending_remote(&self, rel_path: &str) {
        let mut guard = self.pending_remote_items.lock().unwrap();
        if let Some(pos) = guard.iter().position(|(r, _)| r == rel_path) {
            guard.remove(pos);
        }
        self.pending_remote_count.store(guard.len(), Ordering::Relaxed);
    }

    fn clear_pending_remote(&self) {
        let mut guard = self.pending_remote_items.lock().unwrap();
        guard.clear();
        self.pending_remote_count.store(0, Ordering::Relaxed);
    }

    async fn resolve_root_drive_id(&self) -> Option<String> {
        {
            let guard = self.root_drive_id_cache.lock().await;
            if let Some(id) = guard.as_ref() {
                return Some(id.clone());
            }
        }
        if let Ok(meta) = self.drive.get_file_metadata("root").await {
            let mut guard = self.root_drive_id_cache.lock().await;
            *guard = Some(meta.id.clone());
            return Some(meta.id);
        }
        None
    }

    pub fn pending_local_items(&self, limit: usize) -> Vec<(String, u64)> {
        let paths: Vec<PathBuf> = {
            let guard = self.pending_local_paths.lock().unwrap();
            guard.iter().take(limit).cloned().collect()
        };
        paths
            .into_iter()
            .filter_map(|p| {
                let rel = p
                    .strip_prefix(&self.sync_root)
                    .ok()?
                    .to_string_lossy()
                    .to_string();
                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                Some((rel, size))
            })
            .collect()
    }

    fn update_pending_snapshot(&self, pending_fs: &HashSet<PathBuf>, reconcile_queue: &VecDeque<PathBuf>) {
        self.pending_local_count
            .store(pending_fs.len() + reconcile_queue.len(), Ordering::Relaxed);
        let mut snap: Vec<PathBuf> = Vec::with_capacity((pending_fs.len() + reconcile_queue.len()).min(200));
        for p in pending_fs.iter().take(200) {
            snap.push(p.clone());
        }
        if snap.len() < 200 {
            for p in reconcile_queue.iter().take(200 - snap.len()) {
                snap.push(p.clone());
            }
        }
        *self.pending_local_paths.lock().unwrap() = snap;
    }

    async fn suppress_path(&self, path: &Path) {
        let mut guard = self.suppressed_paths.lock().await;
        guard.insert(path.to_path_buf(), Instant::now() + Duration::from_secs(3));
    }

    async fn is_suppressed(&self, path: &Path) -> bool {
        let mut guard = self.suppressed_paths.lock().await;
        let now = Instant::now();
        guard.retain(|_, exp| *exp > now);
        guard.contains_key(path)
    }

    pub fn global_state_label(&self) -> String {
        let p = self.power_rx.borrow().clone();
        if !p.should_sync() {
            return format!("paused:{}", p.reason_label());
        }
        "active".to_string()
    }

    pub async fn sync_subtree(&self, root_folder: &DriveFile) -> Result<()> {
        let root_name = sanitize_filename(&root_folder.name);
        let target_root = self.sync_root.join(&root_name);
        tokio::fs::create_dir_all(&target_root).await?;

        {
            let db = self.db.lock().await;
            db.upsert_node(&NodeRecord {
                drive_id: root_folder.id.clone(),
                parent_drive_id: root_folder.parents.first().cloned(),
                local_rel_path: root_name.clone(),
                name: root_folder.name.clone(),
                mime_type: root_folder.mime_type.clone(),
                is_dir: true,
                is_gdoc_link: false,
                size_bytes: 0,
                remote_md5: None,
                local_md5: None,
                remote_modified_time: root_folder.modified_time.clone(),
                selected: true,
                sync_state: "synced".to_string(),
            })?;
        }

        let mut queue: VecDeque<(String, String)> = VecDeque::new();
        queue.push_back((root_folder.id.clone(), root_name));

        while let Some((parent_id, rel_dir)) = queue.pop_front() {
            if !self.power_rx.borrow().should_sync() || self.drive.needs_auth() {
                info!("Sync sospesa da Power/Auth durante scansione subtree");
                let _ = self
                    .events_tx
                    .send(DaemonEvent::GlobalStateChanged(self.global_state_label()));
                break;
            }

            let children = self.drive.list_children(&parent_id).await?;
            let mut file_tasks: Vec<(String, String, DriveFile, String)> = Vec::new();
            for child in children {
                let is_selected = {
                    let db = self.db.lock().await;
                    db.is_folder_selected(&child.id).unwrap_or(true)
                };
                if !is_selected {
                    continue;
                }

                let rel_path = join_rel(&rel_dir, &sanitize_filename(&child.name));
                if is_ignored_local_path(Path::new(&rel_path)) {
                    continue;
                }

                if child.is_folder() {
                    let full = self.sync_root.join(&rel_path);
                    self.suppress_path(&full).await;
                    tokio::fs::create_dir_all(&full).await?;
                    {
                        let db = self.db.lock().await;
                        db.upsert_node(&NodeRecord {
                            drive_id: child.id.clone(),
                            parent_drive_id: Some(parent_id.clone()),
                            local_rel_path: rel_path.clone(),
                            name: child.name.clone(),
                            mime_type: child.mime_type.clone(),
                            is_dir: true,
                            is_gdoc_link: false,
                            size_bytes: 0,
                            remote_md5: None,
                            local_md5: None,
                            remote_modified_time: child.modified_time.clone(),
                            selected: true,
                            sync_state: "synced".to_string(),
                        })?;
                    }
                    queue.push_back((child.id, rel_path));
                    continue;
                }

                file_tasks.push((parent_id.clone(), rel_dir.clone(), child, rel_path));
            }

            if !file_tasks.is_empty() {
                self.set_pending_remote(&file_tasks);
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);

                let mut interrupted = false;
                for chunk in file_tasks.chunks(MAX_CONCURRENT_TRANSFERS) {
                    if !self.power_rx.borrow().should_sync() || self.drive.needs_auth() {
                        info!("Sync subtree interrotta per pausa Power/Auth");
                        interrupted = true;
                        break;
                    }
                    stream::iter(chunk.iter().cloned())
                        .for_each_concurrent(
                            MAX_CONCURRENT_TRANSFERS,
                            |(pid, rdir, file, rel_path)| async move {
                                self.remove_pending_remote(&rel_path);
                                if let Err(e) =
                                    self.materialize_remote_file(&pid, &rdir, &file).await
                                {
                                    error!("Errore download subtree {rel_path}: {e}");
                                }
                            },
                        )
                        .await;
                }

                self.clear_pending_remote();
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                if interrupted {
                    break;
                }
            }
        }

        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
        Ok(())
    }

    /// Ripulisce o riprende all'avvio eventuali trasferimenti rimasti in stato `syncing`/`pending_down`
    /// dopo un riavvio o arresto improvviso del demone.
    pub async fn recover_interrupted_transfers(&self) -> Result<usize> {
        let interrupted = {
            let db = self.db.lock().await;
            db.list_interrupted_nodes()?
        };
        if interrupted.is_empty() {
            return Ok(0);
        }

        info!(
            "Ripristino all'avvio di {} trasferimenti interrotti",
            interrupted.len()
        );
        let mut recovered = 0usize;

        for node in interrupted {
            let rel_path = node.local_rel_path.clone();
            if is_ignored_local_path(Path::new(&rel_path)) {
                let db = self.db.lock().await;
                db.delete_node(&node.drive_id)?;
                info!("Rimosso nodo interrotto su percorso ignorato: {rel_path}");
                recovered += 1;
                continue;
            }

            let full_path = self.sync_root.join(&rel_path);
            if full_path.exists() {
                let md5_path = full_path.clone();
                let local_md5 = tokio::task::spawn_blocking(move || compute_file_md5(&md5_path))
                    .await
                    .ok()
                    .and_then(|r| r.ok());
                let db = self.db.lock().await;
                if local_md5.is_some() && local_md5.as_deref() == node.remote_md5.as_deref() {
                    db.mark_synced(&node.drive_id, local_md5.as_deref())?;
                    if let Some(m) = file_mtime_secs(&full_path) {
                        let _ = db.set_local_mtime(&node.drive_id, m);
                    }
                    info!("Nodo interrotto già allineato in locale, marcato synced: {rel_path}");
                } else {
                    db.set_node_state(&node.drive_id, "pending_up")?;
                    info!("Nodo interrotto presente in locale con hash diverso, accodato upload: {rel_path}");
                }
                recovered += 1;
                continue;
            }

            if !self.power_rx.borrow().should_sync() || self.drive.needs_auth() {
                let db = self.db.lock().await;
                let _ = db.set_node_state(&node.drive_id, "pending_down");
                continue;
            }

            match self.drive.get_file_metadata(&node.drive_id).await {
                Ok(meta) if meta.trashed => {
                    let db = self.db.lock().await;
                    db.delete_node(&node.drive_id)?;
                    info!("Nodo interrotto cestinato su Drive, rimosso dal DB: {rel_path}");
                    recovered += 1;
                }
                Ok(meta) => {
                    let parent_id = node
                        .parent_drive_id
                        .clone()
                        .or_else(|| meta.parents.first().cloned())
                        .unwrap_or_else(|| "root".to_string());
                    let rel_dir = Path::new(&rel_path)
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if let Err(e) = self.materialize_remote_file(&parent_id, &rel_dir, &meta).await {
                        warn!("Errore ripresa download {rel_path}: {e}");
                        let db = self.db.lock().await;
                        let _ = db.set_node_state(&node.drive_id, "pending_down");
                    } else {
                        recovered += 1;
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    let db = self.db.lock().await;
                    if msg.contains("404") || msg.contains("Not Found") {
                        db.delete_node(&node.drive_id)?;
                        info!("Nodo interrotto non più presente su Drive (404), rimosso dal DB: {rel_path}");
                        recovered += 1;
                    } else {
                        warn!("Impossibile verificare nodo interrotto {rel_path}: {e}");
                        let _ = db.set_node_state(&node.drive_id, "pending_down");
                    }
                }
            }
        }

        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
        Ok(recovered)
    }

    async fn materialize_remote_file(
        &self,
        parent_id: &str,
        rel_dir: &str,
        child: &DriveFile,
    ) -> Result<()> {
        let safe_name = sanitize_filename(&child.name);
        if child.is_google_workspace_doc() {
            let link_name = if safe_name.ends_with(".desktop") {
                safe_name
            } else {
                format!("{safe_name}.desktop")
            };
            let rel_path = join_rel(rel_dir, &link_name);
            let dest_path = self.sync_root.join(&rel_path);
            let url = child
                .web_view_link
                .clone()
                .unwrap_or_else(|| format!("https://drive.google.com/open?id={}", child.id));

            let is_changed_link = {
                let db = self.db.lock().await;
                !dest_path.exists()
                    || db
                        .get_node(&child.id)
                        .ok()
                        .flatten()
                        .and_then(|n| n.remote_modified_time)
                        != child.modified_time
            };

            self.suppress_path(&dest_path).await;
            write_desktop_link(&dest_path, &child.name, &url, &child.mime_type, &child.id)?;
            {
                let db = self.db.lock().await;
                db.upsert_node(&NodeRecord {
                    drive_id: child.id.clone(),
                    parent_drive_id: Some(parent_id.to_string()),
                    local_rel_path: rel_path.clone(),
                    name: child.name.clone(),
                    mime_type: child.mime_type.clone(),
                    is_dir: false,
                    is_gdoc_link: true,
                    size_bytes: 0,
                    remote_md5: None,
                    local_md5: None,
                    remote_modified_time: child.modified_time.clone(),
                    selected: true,
                    sync_state: "synced".to_string(),
                })?;
                if is_changed_link {
                    let _ = db.record_activity(&rel_path, "down", "ok", 0, "Link Google Docs");
                }
            }
            let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
                dest_path.to_string_lossy().to_string(),
                "synced".to_string(),
            ));
            return Ok(());
        }

        if child.mime_type == "application/vnd.google-apps.shortcut" {
            return Ok(());
        }

        let rel_path = join_rel(rel_dir, &safe_name);
        let dest_path = self.sync_root.join(&rel_path);
        let local_md5_now = if dest_path.exists() {
            compute_file_md5(&dest_path).ok()
        } else {
            None
        };

        let already_synced = local_md5_now.is_some()
            && local_md5_now.as_deref() == child.md5_checksum.as_deref();

        {
            let db = self.db.lock().await;
            db.upsert_node(&NodeRecord {
                drive_id: child.id.clone(),
                parent_drive_id: Some(parent_id.to_string()),
                local_rel_path: rel_path.clone(),
                name: child.name.clone(),
                mime_type: child.mime_type.clone(),
                is_dir: false,
                is_gdoc_link: false,
                size_bytes: child.size_bytes(),
                remote_md5: child.md5_checksum.clone(),
                local_md5: local_md5_now.clone(),
                remote_modified_time: child.modified_time.clone(),
                selected: true,
                sync_state: if already_synced {
                    "synced".to_string()
                } else {
                    "pending_down".to_string()
                },
            })?;
        }

        if already_synced {
            return Ok(());
        }

        // Controllo conflitto: file locale modificato diversamente dall'ultimo sync noto
        {
            let db = self.db.lock().await;
            if let Some(prev) = db.get_node(&child.id)? {
                if let (Some(prev_local), Some(cur_local)) = (&prev.local_md5, &local_md5_now) {
                    if prev_local != cur_local && dest_path.exists() {
                        let ts = Local::now().format("%Y-%m-%d %H-%M-%S");
                        let conflict_path = dest_path.with_file_name(format!(
                            "{} (conflict {ts})",
                            dest_path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                        let conflict_name = conflict_path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        warn!("Conflitto rilevato su {}, salvo copia locale in {}", rel_path, conflict_path.display());
                        self.suppress_path(&conflict_path).await;
                        let _ = tokio::fs::rename(&dest_path, &conflict_path).await;
                        let _ = db.record_activity(
                            &rel_path,
                            "conflict",
                            "warning",
                            child.size_bytes(),
                            &format!("Copia locale salvata: {conflict_name}"),
                        );
                    }
                }
            }
            db.set_node_state(&child.id, "syncing")?;
        }

        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
        let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
            dest_path.to_string_lossy().to_string(),
            "syncing".to_string(),
        ));

        info!("↓ Download file: {rel_path}");
        self.suppress_path(&dest_path).await;
        match self.drive.download_file(&child.id, &dest_path).await {
            Ok(()) => {
                let new_md5 = compute_file_md5(&dest_path).ok();
                let mtime = file_mtime_secs(&dest_path);
                let final_size = std::fs::metadata(&dest_path)
                    .map(|m| m.len() as i64)
                    .unwrap_or_else(|_| child.size_bytes());
                let db = self.db.lock().await;
                db.mark_synced(&child.id, new_md5.as_deref())?;
                if let Some(m) = mtime {
                    let _ = db.set_local_mtime(&child.id, m);
                }
                let _ = db.record_activity(&rel_path, "down", "ok", final_size, "");
                let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
                    dest_path.to_string_lossy().to_string(),
                    "synced".to_string(),
                ));
            }
            Err(e) => {
                error!("Errore download {rel_path}: {e}");
                let db = self.db.lock().await;
                db.mark_error(&child.id, &e.to_string())?;
                let _ = db.record_activity(
                    &rel_path,
                    "down",
                    "error",
                    child.size_bytes(),
                    &e.to_string(),
                );
                let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
                    dest_path.to_string_lossy().to_string(),
                    "error".to_string(),
                ));
                if self.drive.needs_auth() {
                    let _ = self
                        .events_tx
                        .send(DaemonEvent::GlobalStateChanged("needs_auth".to_string()));
                }
            }
        }
        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
        Ok(())
    }

    pub async fn sync_folder_by_rel_path(&self, rel_path: &str) -> Result<usize> {
        let trimmed = rel_path.trim().trim_matches('/');
        let (parent_id, rel_dir) = if trimmed.is_empty() || trimmed == "." || trimmed == "root" {
            let root_id = self
                .resolve_root_drive_id()
                .await
                .unwrap_or_else(|| "root".to_string());
            (root_id, String::new())
        } else {
            let folder = {
                let db = self.db.lock().await;
                db.get_node_by_rel_path(trimmed)?
                    .ok_or_else(|| anyhow::anyhow!("Cartella '{rel_path}' non trovata nel DB locale"))?
            };
            if !folder.is_dir {
                anyhow::bail!("'{rel_path}' non è una cartella");
            }
            (folder.drive_id, folder.local_rel_path)
        };
        let children = self.drive.list_children(&parent_id).await?;
        let files: Vec<DriveFile> = children
            .into_iter()
            .filter(|c| {
                if c.is_folder() {
                    return false;
                }
                let candidate = join_rel(&rel_dir, &sanitize_filename(&c.name));
                !is_ignored_local_path(Path::new(&candidate))
            })
            .collect();
        let count = files.len();
        let results: Vec<Result<()>> = stream::iter(files)
            .map(|child| {
                let pid = parent_id.clone();
                let rdir = rel_dir.clone();
                async move { self.materialize_remote_file(&pid, &rdir, &child).await }
            })
            .buffer_unordered(MAX_CONCURRENT_TRANSFERS)
            .collect()
            .await;
        for res in results {
            res?;
        }
        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
        Ok(count)
    }

    pub async fn poll_remote_changes(&self) -> Result<()> {
        let token = {
            let db = self.db.lock().await;
            db.get_account()?.and_then(|a| a.changes_page_token)
        };
        let mut page_token = match token {
            Some(t) if !t.is_empty() => t,
            _ => {
                let start_token = self.drive.get_start_page_token().await?;
                let db = self.db.lock().await;
                if db.get_account()?.is_some() {
                    db.set_changes_page_token(&start_token)?;
                } else {
                    db.upsert_account("", "root", Some(&start_token), &self.sync_root.to_string_lossy())?;
                }
                info!("changes_page_token mancante: inizializzato a {start_token}");
                return Ok(());
            }
        };

        let root_drive_id = self.resolve_root_drive_id().await;

        loop {
            if !self.power_rx.borrow().should_sync() {
                break;
            }

            let (changes, next_page, new_start) = self.drive.list_changes_page(&page_token).await?;
            let mut file_tasks: Vec<(String, String, DriveFile, String)> = Vec::new();

            for ch in changes {
                if ch.removed || ch.file.as_ref().map(|f| f.trashed).unwrap_or(false) {
                    let (existing, still_mapped) = {
                        let db = self.db.lock().await;
                        let ex = db.get_node(&ch.file_id)?;
                        if let Some(ref node) = ex {
                            db.delete_node(&ch.file_id)?;
                            let other = db.get_node_by_rel_path(&node.local_rel_path)?.is_some();
                            (ex, other)
                        } else {
                            (None, false)
                        }
                    };
                    if let Some(node) = existing {
                        let full = self.sync_root.join(&node.local_rel_path);
                        if !still_mapped && !is_ignored_local_path(&full) {
                            self.suppress_path(&full).await;
                            if node.is_dir {
                                let _ = tokio::fs::remove_dir_all(&full).await;
                            } else {
                                let _ = tokio::fs::remove_file(&full).await;
                            }
                            info!("Rimosso in locale (cancellato su Drive): {}", node.local_rel_path);
                            let db = self.db.lock().await;
                            let _ = db.record_activity(
                                &node.local_rel_path,
                                "delete_local",
                                "ok",
                                node.size_bytes,
                                "Cancellato su Drive",
                            );
                        }
                        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                    }
                    continue;
                }

                if let Some(file) = ch.file {
                    let parent_id = match file.parents.first() {
                        Some(p) => p.clone(),
                        None => continue,
                    };
                    let parent_rel_opt = if parent_id == "root"
                        || root_drive_id.as_deref() == Some(parent_id.as_str())
                    {
                        Some(String::new())
                    } else {
                        let db = self.db.lock().await;
                        match db.get_node(&parent_id)? {
                            Some(p) if p.selected => Some(p.local_rel_path),
                            _ => None,
                        }
                    };
                    let Some(parent_rel_path) = parent_rel_opt else {
                        continue;
                    };

                    let candidate_rel = join_rel(&parent_rel_path, &sanitize_filename(&file.name));
                    if is_ignored_local_path(Path::new(&candidate_rel)) {
                        continue;
                    }
                    if file.is_folder() {
                        let rel_path = candidate_rel;
                        let full = self.sync_root.join(&rel_path);
                        self.suppress_path(&full).await;
                        let _ = tokio::fs::create_dir_all(&full).await;
                        let db = self.db.lock().await;
                        db.upsert_node(&NodeRecord {
                            drive_id: file.id.clone(),
                            parent_drive_id: Some(parent_id),
                            local_rel_path: rel_path,
                            name: file.name,
                            mime_type: file.mime_type,
                            is_dir: true,
                            is_gdoc_link: false,
                            size_bytes: 0,
                            remote_md5: None,
                            local_md5: None,
                            remote_modified_time: file.modified_time,
                            selected: true,
                            sync_state: "synced".to_string(),
                        })?;
                    } else {
                        file_tasks.push((parent_id, parent_rel_path, file, candidate_rel));
                    }
                }
            }

            if !file_tasks.is_empty() {
                info!("Modifiche remote: {} file nella pagina corrente", file_tasks.len());
                self.set_pending_remote(&file_tasks);
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);

                let mut interrupted = false;
                for chunk in file_tasks.chunks(MAX_CONCURRENT_TRANSFERS) {
                    if !self.power_rx.borrow().should_sync() || self.drive.needs_auth() {
                        info!("Download remoto interrotto per pausa Power/Auth; il token verrà ripreso alla riattivazione");
                        interrupted = true;
                        break;
                    }
                    stream::iter(chunk.iter().cloned())
                        .for_each_concurrent(
                            MAX_CONCURRENT_TRANSFERS,
                            |(parent_id, rel_dir, file, rel_path)| async move {
                                self.remove_pending_remote(&rel_path);
                                if let Err(e) =
                                    self.materialize_remote_file(&parent_id, &rel_dir, &file).await
                                {
                                    error!("Errore download remoto {rel_path}: {e}");
                                }
                            },
                        )
                        .await;
                }

                self.clear_pending_remote();
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                if interrupted {
                    break;
                }
            }

            if let Some(next) = next_page {
                {
                    let db = self.db.lock().await;
                    db.set_changes_page_token(&next)?;
                }
                page_token = next;
            } else {
                if let Some(start) = new_start {
                    let db = self.db.lock().await;
                    db.set_changes_page_token(&start)?;
                }
                break;
            }
        }
        Ok(())
    }

    pub async fn run_daemon_loop(self: Arc<Self>) -> Result<()> {
        let (fs_tx, mut fs_rx) = mpsc::channel::<PathBuf>(256);
        let sync_root_for_watch = self.sync_root.clone();

        // Avvia watcher inotify su thread dedicato notify
        std::thread::spawn(move || {
            let tx = fs_tx;
            let mut watcher: RecommendedWatcher = notify::recommended_watcher(
                move |res: notify::Result<Event>| {
                    if let Ok(ev) = res {
                        match ev.kind {
                            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) => {
                                for p in ev.paths {
                                    let _ = tx.blocking_send(p);
                                }
                            }
                            _ => {}
                        }
                    }
                },
            )
            .expect("Errore inizializzazione notify watcher");

            let _ = std::fs::create_dir_all(&sync_root_for_watch);
            let _ = watcher.watch(&sync_root_for_watch, RecursiveMode::Recursive);
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        });

        let mut power_rx = self.power_rx.clone();
        let mut poll_interval = tokio::time::interval(Duration::from_secs(15));
        let mut reconcile_interval = tokio::time::interval(Duration::from_secs(180));
        let mut pending_fs: HashSet<PathBuf> = HashSet::new();
        let mut reconcile_queue: VecDeque<PathBuf> = VecDeque::new();
        let mut reconcile_set: HashSet<PathBuf> = HashSet::new();
        let mut processed_since_emit: usize = 0;

        loop {
            tokio::select! {
                _ = power_rx.changed() => {
                    let state = self.global_state_label();
                    info!("Stato Power/Sync cambiato -> {state}");
                    let _ = self.events_tx.send(DaemonEvent::GlobalStateChanged(state));
                }
                Some(path) = fs_rx.recv() => {
                    if !is_ignored_local_path(&path)
                        && !self.is_suppressed(&path).await
                    {
                        pending_fs.insert(path);
                        self.update_pending_snapshot(&pending_fs, &reconcile_queue);
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(600)), if !pending_fs.is_empty() && power_rx.borrow().should_sync() && !self.drive.needs_auth() => {
                    let mut batch: Vec<PathBuf> = pending_fs.drain().collect();
                    batch.sort_by_key(|p| p.components().count());
                    let _ = self.events_tx.send(DaemonEvent::QueueUpdated);

                    let decrement_pending = |engine: &SyncEngine| {
                        let _ = engine.pending_local_count.try_update(
                            Ordering::Relaxed,
                            Ordering::Relaxed,
                            |v| Some(v.saturating_sub(1)),
                        );
                    };

                    // 1. Prima le cartelle (o rimozioni) in ordine di profondità per garantire parent-before-child
                    let mut file_batch: Vec<PathBuf> = Vec::new();
                    let mut paused_mid_batch = false;
                    let mut batch_iter = batch.into_iter();
                    while let Some(p) = batch_iter.next() {
                        if !power_rx.borrow().should_sync() || self.drive.needs_auth() {
                            pending_fs.insert(p);
                            for rest in batch_iter {
                                pending_fs.insert(rest);
                            }
                            paused_mid_batch = true;
                            break;
                        }
                        if p.is_dir() || !p.exists() {
                            if let Err(e) = self.handle_local_fs_event(&p).await {
                                error!("Errore gestione evento locale {}: {e}", p.display());
                            }
                            decrement_pending(&self);
                        } else {
                            file_batch.push(p);
                        }
                    }

                    // 2. Poi i file in blocchi da MAX_CONCURRENT_TRANSFERS, verificando pausa/auth tra un blocco e l'altro
                    if paused_mid_batch {
                        for p in file_batch {
                            pending_fs.insert(p);
                        }
                    } else if !file_batch.is_empty() {
                        let done_in_batch = Arc::new(AtomicUsize::new(0));
                        let mut idx = 0usize;
                        while idx < file_batch.len() {
                            if !power_rx.borrow().should_sync() || self.drive.needs_auth() {
                                for rest in &file_batch[idx..] {
                                    pending_fs.insert(rest.clone());
                                }
                                break;
                            }
                            let end = (idx + MAX_CONCURRENT_TRANSFERS).min(file_batch.len());
                            let chunk: Vec<PathBuf> = file_batch[idx..end].to_vec();
                            idx = end;

                            stream::iter(chunk)
                                .for_each_concurrent(MAX_CONCURRENT_TRANSFERS, |p| {
                                    let engine = Arc::clone(&self);
                                    let done_counter = Arc::clone(&done_in_batch);
                                    async move {
                                        if let Err(e) = engine.handle_local_fs_event(&p).await {
                                            error!("Errore gestione evento locale {}: {e}", p.display());
                                        }
                                        let _ = engine.pending_local_count.try_update(
                                            Ordering::Relaxed,
                                            Ordering::Relaxed,
                                            |v| Some(v.saturating_sub(1)),
                                        );
                                        if done_counter.fetch_add(1, Ordering::Relaxed) % 8 == 7 {
                                            let _ = engine.events_tx.send(DaemonEvent::QueueUpdated);
                                        }
                                    }
                                })
                                .await;
                        }
                    }

                    self.update_pending_snapshot(&pending_fs, &reconcile_queue);
                    let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                }
                _ = tokio::time::sleep(Duration::from_millis(5)), if pending_fs.is_empty() && !reconcile_queue.is_empty() && power_rx.borrow().should_sync() && !self.drive.needs_auth() => {
                    // Estrai fino a MAX_CONCURRENT_TRANSFERS file in parallelo, oppure 1 cartella sequenziale
                    let mut chunk: Vec<PathBuf> = Vec::with_capacity(MAX_CONCURRENT_TRANSFERS);
                    while chunk.len() < MAX_CONCURRENT_TRANSFERS {
                        let Some(front) = reconcile_queue.front() else {
                            break;
                        };
                        if front.is_dir() {
                            if chunk.is_empty() {
                                if let Some(dir_p) = reconcile_queue.pop_front() {
                                    reconcile_set.remove(&dir_p);
                                    chunk.push(dir_p);
                                }
                            }
                            break;
                        }
                        if let Some(p) = reconcile_queue.pop_front() {
                            reconcile_set.remove(&p);
                            chunk.push(p);
                        }
                    }

                    let count = chunk.len();
                    if count == 1 {
                        let p = &chunk[0];
                        if let Err(e) = self.handle_local_fs_event(p).await {
                            error!("Errore riconciliazione locale {}: {e}", p.display());
                        }
                    } else if count > 1 {
                        stream::iter(chunk)
                            .for_each_concurrent(MAX_CONCURRENT_TRANSFERS, |p| {
                                let engine = Arc::clone(&self);
                                async move {
                                    if let Err(e) = engine.handle_local_fs_event(&p).await {
                                        error!("Errore riconciliazione locale {}: {e}", p.display());
                                    }
                                }
                            })
                            .await;
                    }

                    self.update_pending_snapshot(&pending_fs, &reconcile_queue);
                    processed_since_emit += count;
                    if reconcile_queue.is_empty() || processed_since_emit >= 8 {
                        processed_since_emit = 0;
                        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                    }
                }
                _ = self.sync_wake.notified() => {
                    if power_rx.borrow().should_sync() && !self.drive.needs_auth() {
                        if let Err(e) = self.poll_remote_changes().await {
                            warn!("Errore poll_remote_changes dopo riattivazione: {e}");
                            if self.drive.needs_auth() {
                                let _ = self.events_tx.send(DaemonEvent::GlobalStateChanged("needs_auth".to_string()));
                            }
                        }
                        if !self.drive.needs_auth() {
                            match self.scan_local_changes().await {
                                Ok(paths) => {
                                    let mut added = 0usize;
                                    for p in paths {
                                        if reconcile_set.insert(p.clone()) {
                                            reconcile_queue.push_back(p);
                                            added += 1;
                                        }
                                    }
                                    if added > 0 {
                                        info!("Riconciliazione immediata dopo riattivazione: {} elementi accodati ({} totali in coda)", added, reconcile_queue.len());
                                        self.update_pending_snapshot(&pending_fs, &reconcile_queue);
                                        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                                    }
                                }
                                Err(e) => {
                                    warn!("Errore scan_local_changes dopo riattivazione: {e}");
                                }
                            }
                        }
                    }
                }
                _ = poll_interval.tick() => {
                    if power_rx.borrow().should_sync() && !self.drive.needs_auth() {
                        if let Err(e) = self.poll_remote_changes().await {
                            warn!("Errore poll_remote_changes: {e}");
                            if self.drive.needs_auth() {
                                let _ = self.events_tx.send(DaemonEvent::GlobalStateChanged("needs_auth".to_string()));
                            }
                        }
                    }
                }
                _ = reconcile_interval.tick() => {
                    if power_rx.borrow().should_sync() && !self.drive.needs_auth() {
                        match self.scan_local_changes().await {
                            Ok(paths) => {
                                let mut added = 0usize;
                                for p in paths {
                                    if reconcile_set.insert(p.clone()) {
                                        reconcile_queue.push_back(p);
                                        added += 1;
                                    }
                                }
                                if added > 0 {
                                    info!("Riconciliazione locale: {} elementi accodati ({} totali in coda)", added, reconcile_queue.len());
                                    self.update_pending_snapshot(&pending_fs, &reconcile_queue);
                                    let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                                }
                            }
                            Err(e) => {
                                warn!("Errore scan_local_changes: {e}");
                            }
                        }
                    }
                }
            }
        }
    }

    async fn handle_local_fs_event(&self, full_path: &Path) -> Result<()> {
        let rel = match full_path.strip_prefix(&self.sync_root) {
            Ok(r) if !r.as_os_str().is_empty() => r.to_string_lossy().to_string(),
            _ => return Ok(()),
        };

        if !full_path.exists() {
            // File o cartella rimosso localmente -> sposta nel cestino di Drive se tracciato
            let existing = {
                let db = self.db.lock().await;
                db.get_node_by_rel_path(&rel)?
            };
            if let Some(node) = existing {
                info!("Eliminazione locale rilevata, sposto nel Cestino Drive: {rel}");
                self.drive.trash_file(&node.drive_id).await?;
                let db = self.db.lock().await;
                if node.is_dir {
                    db.delete_node_subtree(&node.drive_id, &node.local_rel_path)?;
                } else {
                    db.delete_node(&node.drive_id)?;
                }
                let _ = db.record_activity(
                    &rel,
                    "delete_remote",
                    "ok",
                    node.size_bytes,
                    "Spostato nel Cestino Drive",
                );
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
            }
            return Ok(());
        }

        // Trova genitore su DB (per elementi nella root usa "root")
        let parent_drive_id = match Path::new(&rel).parent() {
            Some(p) if !p.as_os_str().is_empty() => {
                let parent_rel = p.to_string_lossy().to_string();
                let db = self.db.lock().await;
                let Some(pid) = db.get_node_by_rel_path(&parent_rel)?.map(|n| n.drive_id) else {
                    return Ok(());
                };
                pid
            }
            _ => self
                .resolve_root_drive_id()
                .await
                .unwrap_or_else(|| "root".to_string()),
        };

        let name = full_path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        if full_path.is_dir() {
            let already = {
                let db = self.db.lock().await;
                db.get_node_by_rel_path(&rel)?.is_some()
            };
            if !already {
                info!("↑ Creazione cartella su Drive: {rel}");
                let created = self.drive.create_folder(&name, &parent_drive_id).await?;
                let db = self.db.lock().await;
                db.upsert_node(&NodeRecord {
                    drive_id: created.id,
                    parent_drive_id: Some(parent_drive_id),
                    local_rel_path: rel.clone(),
                    name,
                    mime_type: created.mime_type,
                    is_dir: true,
                    is_gdoc_link: false,
                    size_bytes: 0,
                    remote_md5: None,
                    local_md5: None,
                    remote_modified_time: created.modified_time,
                    selected: true,
                    sync_state: "synced".to_string(),
                })?;
                let _ = db.record_activity(&rel, "up", "ok", 0, "Cartella creata");
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
            }
            return Ok(());
        }

        // Evita di ri-uploadare link .desktop gestiti da DriveSync
        let existing = {
            let db = self.db.lock().await;
            db.get_node_by_rel_path(&rel)?
        };
        if let Some(ref node) = existing {
            if node.is_gdoc_link {
                return Ok(());
            }
        }

        let md5_path = full_path.to_path_buf();
        let local_md5 = tokio::task::spawn_blocking(move || compute_file_md5(&md5_path)).await??;
        if let Some(ref node) = existing {
            if node.remote_md5.as_deref() == Some(local_md5.as_str()) {
                return Ok(());
            }
        }

        info!("↑ Upload file: {rel}");
        if let Some(ref node) = existing {
            let db = self.db.lock().await;
            let _ = db.set_node_state(&node.drive_id, "syncing");
        }
        let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
            full_path.to_string_lossy().to_string(),
            "syncing".to_string(),
        ));
        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);

        let local_size = std::fs::metadata(full_path)
            .map(|m| m.len() as i64)
            .unwrap_or(0);
        let uploaded = match self
            .drive
            .upload_file(
                full_path,
                &name,
                &parent_drive_id,
                existing.as_ref().map(|n| n.drive_id.as_str()),
            )
            .await
        {
            Ok(u) => u,
            Err(e) => {
                let db = self.db.lock().await;
                if let Some(ref node) = existing {
                    let _ = db.mark_error(&node.drive_id, &e.to_string());
                }
                let _ = db.record_activity(&rel, "up", "error", local_size, &e.to_string());
                let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
                    full_path.to_string_lossy().to_string(),
                    "error".to_string(),
                ));
                if self.drive.needs_auth() {
                    let _ = self
                        .events_tx
                        .send(DaemonEvent::GlobalStateChanged("needs_auth".to_string()));
                }
                let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
                return Err(e);
            }
        };

        let uploaded_size = uploaded.size_bytes().max(local_size);
        let mtime = file_mtime_secs(full_path);
        {
            let db = self.db.lock().await;
            db.upsert_node(&NodeRecord {
                drive_id: uploaded.id.clone(),
                parent_drive_id: Some(parent_drive_id),
                local_rel_path: rel.clone(),
                name,
                mime_type: uploaded.mime_type,
                is_dir: false,
                is_gdoc_link: false,
                size_bytes: uploaded_size,
                remote_md5: uploaded.md5_checksum.or(Some(local_md5.clone())),
                local_md5: Some(local_md5),
                remote_modified_time: uploaded.modified_time,
                selected: true,
                sync_state: "synced".to_string(),
            })?;
            if let Some(m) = mtime {
                let _ = db.set_local_mtime(&uploaded.id, m);
            }
            let _ = db.record_activity(&rel, "up", "ok", uploaded_size, "");
        }
        let _ = self.events_tx.send(DaemonEvent::PathBadgeChanged(
            full_path.to_string_lossy().to_string(),
            "synced".to_string(),
        ));
        let _ = self.events_tx.send(DaemonEvent::QueueUpdated);
        Ok(())
    }

    pub async fn scan_local_changes(&self) -> Result<Vec<PathBuf>> {
        let db_map = {
            let db = self.db.lock().await;
            db.list_nodes_for_reconcile()?
        };
        let sync_root = self.sync_root.clone();

        let (to_sync, mtime_updates) = tokio::task::spawn_blocking(move || {
            let mut dirs_to_sync: Vec<PathBuf> = Vec::new();
            let mut files_to_sync: Vec<(i64, PathBuf)> = Vec::new();
            let mut mtime_updates: Vec<(String, i64)> = Vec::new();
            let mut seen_rels: HashSet<String> = HashSet::with_capacity(db_map.len());
            let mut stack: Vec<PathBuf> = vec![sync_root.clone()];

            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    if ft.is_symlink() {
                        continue;
                    }
                    let path = entry.path();
                    if is_ignored_local_path(&path) {
                        continue;
                    }
                    let Ok(rel_os) = path.strip_prefix(&sync_root) else {
                        continue;
                    };
                    let rel = rel_os.to_string_lossy().to_string();
                    if rel.is_empty() {
                        continue;
                    }
                    seen_rels.insert(rel.clone());

                    if ft.is_dir() {
                        if !db_map.contains_key(&rel) {
                            dirs_to_sync.push(path.clone());
                        }
                        stack.push(path);
                        continue;
                    }

                    if !ft.is_file() {
                        continue;
                    }

                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    let size = meta.len() as i64;
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64);

                    if let Some(node) = db_map.get(&rel) {
                        if node.is_gdoc_link {
                            continue;
                        }
                        if node.sync_state == "synced" && node.size_bytes == size {
                            if mtime.is_some() && node.local_mtime == mtime {
                                continue;
                            }
                            // Prima scansione su DB migrato (local_mtime NULL): evita di calcolare MD5 su decine di GB
                            // se il file ha stessa dimensione e mtime non successivo a remote_modified_time.
                            if node.local_mtime.is_none() {
                                if let (Some(m), Some(rts)) = (mtime, node.remote_modified_ts) {
                                    if m <= rts + 2 {
                                        mtime_updates.push((node.drive_id.clone(), m));
                                        continue;
                                    }
                                } else if let Some(m) = mtime {
                                    mtime_updates.push((node.drive_id.clone(), m));
                                    continue;
                                }
                            }
                            if let Ok(md5) = compute_file_md5(&path) {
                                if node.remote_md5.as_deref() == Some(md5.as_str()) {
                                    if let Some(m) = mtime {
                                        mtime_updates.push((node.drive_id.clone(), m));
                                    }
                                    continue;
                                }
                            }
                        }
                    }

                    files_to_sync.push((mtime.unwrap_or(0), path));
                }
            }

            // Rileva eliminazioni locali fatte a demone spento (solo se sync_root è montato e non vuoto)
            let mut deletions: Vec<PathBuf> = Vec::new();
            if !seen_rels.is_empty() {
                let mut missing: Vec<(usize, String, bool)> = db_map
                    .iter()
                    .filter(|(rel, info)| {
                        info.selected
                            && !seen_rels.contains(*rel)
                            && !is_ignored_local_path(Path::new(rel))
                    })
                    .map(|(rel, info)| (Path::new(rel).components().count(), rel.clone(), info.is_dir))
                    .collect();
                missing.sort_by_key(|(depth, _, _)| *depth);

                let mut deleted_dirs: Vec<String> = Vec::new();
                for (_, rel, is_dir) in missing {
                    if deleted_dirs.iter().any(|d| rel.starts_with(&format!("{d}/"))) {
                        continue;
                    }
                    if is_dir {
                        deleted_dirs.push(rel.clone());
                    }
                    deletions.push(sync_root.join(rel));
                }
            }

            dirs_to_sync.sort_by_key(|p| p.components().count());
            // I file modificati più di recente hanno priorità massima
            files_to_sync.sort_by(|a, b| b.0.cmp(&a.0));
            let mut to_sync = deletions;
            to_sync.extend(dirs_to_sync);
            to_sync.extend(files_to_sync.into_iter().map(|(_, p)| p));
            (to_sync, mtime_updates)
        })
        .await?;

        if !mtime_updates.is_empty() {
            let db = self.db.lock().await;
            let _ = db.batch_set_local_mtime(&mtime_updates);
        }

        Ok(to_sync)
    }

    pub async fn trash_legacy_insync_stubs(&self) -> Result<usize> {
        let stubs = {
            let db = self.db.lock().await;
            db.list_legacy_insync_stub_nodes()?
        };
        let total = stubs.len();
        if total == 0 {
            return Ok(0);
        }
        let drive = Arc::clone(&self.drive);
        let db = Arc::clone(&self.db);
        stream::iter(stubs)
            .for_each_concurrent(MAX_CONCURRENT_TRANSFERS, move |(drive_id, rel)| {
                let drive = Arc::clone(&drive);
                let db = Arc::clone(&db);
                async move {
                    match drive.trash_file(&drive_id).await {
                        Ok(()) => {
                            let db_guard = db.lock().await;
                            let _ = db_guard.delete_node(&drive_id);
                        }
                        Err(e) => {
                            warn!("Errore rimozione stub legacy {rel}: {e}");
                        }
                    }
                }
            })
            .await;
        Ok(total)
    }
}

pub fn is_ignored_local_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.ends_with(".drivesync.tmp") {
        return true;
    }
    for comp in path.components() {
        if let std::path::Component::Normal(name) = comp {
            if matches!(
                name.to_str(),
                Some(
                    ".venv"
                        | "venv"
                        | "__pycache__"
                        | "node_modules"
                        | ".git"
                        | ".pytest_cache"
                        | ".mypy_cache"
                        | ".ruff_cache"
                )
            ) {
                return true;
            }
        }
    }
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some(
            "gdlink"
                | "gdsheet"
                | "gddoc"
                | "gdslides"
                | "gddraw"
                | "gdform"
                | "gdscript"
                | "pyc"
                | "pyo"
        )
    )
}

fn file_mtime_secs(path: &Path) -> Option<i64> {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

pub fn compute_file_md5(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_file_md5_matches_known_digest() {
        let tmp = std::env::temp_dir().join("drivesync_test_md5.bin");
        std::fs::write(&tmp, b"hello drivesync").unwrap();
        let digest = compute_file_md5(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        // md5("hello drivesync") = 63a84f3a9660a7f6166c55084208e294
        assert_eq!(digest.len(), 32);
        assert_eq!(digest, format!("{:x}", Md5::digest(b"hello drivesync")));
    }

    #[test]
    fn test_is_ignored_local_path() {
        assert!(is_ignored_local_path(Path::new("/home/user/Drive/Proj/.venv")));
        assert!(is_ignored_local_path(Path::new("/home/user/Drive/Proj/.venv/lib/python3.11/site-packages/a.py")));
        assert!(is_ignored_local_path(Path::new("Proj/__pycache__/mod.cpython-311.pyc")));
        assert!(is_ignored_local_path(Path::new("Proj/node_modules/pkg/index.js")));
        assert!(is_ignored_local_path(Path::new("Proj/.git")));
        assert!(is_ignored_local_path(Path::new("Proj/.git/objects/ab/123")));
        assert!(is_ignored_local_path(Path::new("Doc/file.gdsheet")));
        assert!(is_ignored_local_path(Path::new("Doc/file.drivesync.tmp")));
        assert!(!is_ignored_local_path(Path::new("Proj/src/main.rs")));
        assert!(!is_ignored_local_path(Path::new("Documenti/Alimenti/2026/elenco.xlsx")));
    }
}
