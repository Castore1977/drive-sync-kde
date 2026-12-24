use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct AccountRecord {
    pub email: String,
    pub root_drive_id: String,
    pub changes_page_token: Option<String>,
    pub local_root_path: String,
    pub power_override_mode: String,
}

#[derive(Debug, Clone)]
pub struct ReconcileNodeInfo {
    pub drive_id: String,
    pub is_dir: bool,
    pub is_gdoc_link: bool,
    pub selected: bool,
    pub size_bytes: i64,
    pub local_mtime: Option<i64>,
    pub remote_modified_ts: Option<i64>,
    pub remote_md5: Option<String>,
    pub sync_state: String,
}

#[derive(Debug, Clone)]
pub struct PendingQueueRow {
    pub rel_path: String,
    pub direction: String,
    pub status: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub error: String,
}

#[derive(Debug, Clone)]
pub struct SyncActivityRow {
    pub timestamp: i64,
    pub rel_path: String,
    pub direction: String,
    pub outcome: String,
    pub size_bytes: u64,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct NodeRecord {
    pub drive_id: String,
    pub parent_drive_id: Option<String>,
    pub local_rel_path: String,
    pub name: String,
    pub mime_type: String,
    pub is_dir: bool,
    pub is_gdoc_link: bool,
    pub size_bytes: i64,
    pub remote_md5: Option<String>,
    pub local_md5: Option<String>,
    pub remote_modified_time: Option<String>,
    pub selected: bool,
    pub sync_state: String,
}

pub struct StateDb {
    conn: Connection,
}

impl StateDb {
    pub fn open(db_path: &Path) -> Result<Self> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA cache_size = -4000;
            PRAGMA temp_store = MEMORY;
            PRAGMA mmap_size = 0;

            CREATE TABLE IF NOT EXISTS account (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                email TEXT NOT NULL,
                root_drive_id TEXT NOT NULL,
                changes_page_token TEXT,
                local_root_path TEXT NOT NULL,
                power_override_mode TEXT NOT NULL DEFAULT 'auto'
            );

            CREATE TABLE IF NOT EXISTS nodes (
                drive_id TEXT PRIMARY KEY,
                parent_drive_id TEXT,
                local_rel_path TEXT NOT NULL,
                name TEXT NOT NULL,
                mime_type TEXT NOT NULL,
                is_dir INTEGER NOT NULL,
                is_gdoc_link INTEGER NOT NULL,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                remote_md5 TEXT,
                local_md5 TEXT,
                remote_modified_time TEXT,
                local_mtime INTEGER,
                selected INTEGER NOT NULL DEFAULT 1,
                sync_state TEXT NOT NULL DEFAULT 'pending_down',
                last_error TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_nodes_rel_path ON nodes(local_rel_path);
            CREATE INDEX IF NOT EXISTS idx_nodes_sync_state ON nodes(sync_state);

            CREATE TABLE IF NOT EXISTS transfer_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                node_drive_id TEXT NOT NULL,
                direction TEXT NOT NULL,
                priority INTEGER NOT NULL DEFAULT 0,
                bytes_done INTEGER NOT NULL DEFAULT 0,
                bytes_total INTEGER NOT NULL DEFAULT 0,
                retry_count INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'queued',
                FOREIGN KEY (node_drive_id) REFERENCES nodes(drive_id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS sync_activity (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp INTEGER NOT NULL,
                rel_path TEXT NOT NULL,
                direction TEXT NOT NULL,
                outcome TEXT NOT NULL,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                detail TEXT NOT NULL DEFAULT ''
            );

            CREATE INDEX IF NOT EXISTS idx_sync_activity_ts ON sync_activity(timestamp DESC);
            ",
        )?;
        Ok(Self { conn })
    }

    pub fn upsert_account(
        &self,
        email: &str,
        root_drive_id: &str,
        changes_page_token: Option<&str>,
        local_root_path: &str,
    ) -> Result<()> {
        self.conn.execute(
            "
            INSERT INTO account (id, email, root_drive_id, changes_page_token, local_root_path)
            VALUES (1, ?1, ?2, ?3, ?4)
            ON CONFLICT(id) DO UPDATE SET
                email = excluded.email,
                root_drive_id = excluded.root_drive_id,
                changes_page_token = COALESCE(excluded.changes_page_token, account.changes_page_token),
                local_root_path = excluded.local_root_path
            ",
            params![email, root_drive_id, changes_page_token, local_root_path],
        )?;
        Ok(())
    }

    pub fn get_node(&self, drive_id: &str) -> Result<Option<NodeRecord>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT drive_id, parent_drive_id, local_rel_path, name, mime_type,
                   is_dir, is_gdoc_link, size_bytes, remote_md5, local_md5,
                   remote_modified_time, selected, sync_state
            FROM nodes WHERE drive_id = ?1
            ",
        )?;
        let mut rows = stmt.query(params![drive_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(NodeRecord {
                drive_id: row.get(0)?,
                parent_drive_id: row.get(1)?,
                local_rel_path: row.get(2)?,
                name: row.get(3)?,
                mime_type: row.get(4)?,
                is_dir: row.get::<_, i64>(5)? != 0,
                is_gdoc_link: row.get::<_, i64>(6)? != 0,
                size_bytes: row.get(7)?,
                remote_md5: row.get(8)?,
                local_md5: row.get(9)?,
                remote_modified_time: row.get(10)?,
                selected: row.get::<_, i64>(11)? != 0,
                sync_state: row.get(12)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn upsert_node(&self, node: &NodeRecord) -> Result<()> {
        self.conn.execute(
            "
            INSERT INTO nodes (
                drive_id, parent_drive_id, local_rel_path, name, mime_type,
                is_dir, is_gdoc_link, size_bytes, remote_md5, local_md5,
                remote_modified_time, selected, sync_state
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            ON CONFLICT(drive_id) DO UPDATE SET
                parent_drive_id = excluded.parent_drive_id,
                local_rel_path = excluded.local_rel_path,
                name = excluded.name,
                mime_type = excluded.mime_type,
                is_dir = excluded.is_dir,
                is_gdoc_link = excluded.is_gdoc_link,
                size_bytes = excluded.size_bytes,
                remote_md5 = excluded.remote_md5,
                local_md5 = COALESCE(excluded.local_md5, nodes.local_md5),
                remote_modified_time = excluded.remote_modified_time,
                selected = excluded.selected,
                sync_state = excluded.sync_state
            ",
            params![
                node.drive_id,
                node.parent_drive_id,
                node.local_rel_path,
                node.name,
                node.mime_type,
                node.is_dir as i64,
                node.is_gdoc_link as i64,
                node.size_bytes,
                node.remote_md5,
                node.local_md5,
                node.remote_modified_time,
                node.selected as i64,
                node.sync_state,
            ],
        )?;
        Ok(())
    }

    pub fn mark_synced(&self, drive_id: &str, local_md5: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE nodes SET sync_state = 'synced', local_md5 = COALESCE(?2, local_md5), last_error = NULL WHERE drive_id = ?1",
            params![drive_id, local_md5],
        )?;
        Ok(())
    }

    pub fn set_local_mtime(&self, drive_id: &str, mtime_secs: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE nodes SET local_mtime = ?2 WHERE drive_id = ?1",
            params![drive_id, mtime_secs],
        )?;
        Ok(())
    }

    pub fn batch_set_local_mtime(&self, updates: &[(String, i64)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached("UPDATE nodes SET local_mtime = ?2 WHERE drive_id = ?1")?;
            for (drive_id, mtime_secs) in updates {
                stmt.execute(params![drive_id, mtime_secs])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_nodes_for_reconcile(&self) -> Result<std::collections::HashMap<String, ReconcileNodeInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT local_rel_path, drive_id, is_dir, is_gdoc_link, selected, size_bytes, local_mtime, remote_modified_time, remote_md5, sync_state FROM nodes",
        )?;
        let rows = stmt.query_map([], |row| {
            let remote_mod_str: Option<String> = row.get(7)?;
            let remote_modified_ts = remote_mod_str
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp());
            Ok((
                row.get::<_, String>(0)?,
                ReconcileNodeInfo {
                    drive_id: row.get(1)?,
                    is_dir: row.get::<_, i64>(2)? != 0,
                    is_gdoc_link: row.get::<_, i64>(3)? != 0,
                    selected: row.get::<_, i64>(4)? != 0,
                    size_bytes: row.get(5)?,
                    local_mtime: row.get(6)?,
                    remote_modified_ts,
                    remote_md5: row.get(8)?,
                    sync_state: row.get(9)?,
                },
            ))
        })?;
        let mut map = std::collections::HashMap::new();
        for r in rows {
            let (rel, info) = r?;
            map.insert(rel, info);
        }
        Ok(map)
    }

    pub fn mark_error(&self, drive_id: &str, err: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE nodes SET sync_state = 'error', last_error = ?2 WHERE drive_id = ?1",
            params![drive_id, err],
        )?;
        Ok(())
    }

    pub fn get_account(&self) -> Result<Option<AccountRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT email, root_drive_id, changes_page_token, local_root_path, power_override_mode FROM account WHERE id = 1",
        )?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            Ok(Some(AccountRecord {
                email: row.get(0)?,
                root_drive_id: row.get(1)?,
                changes_page_token: row.get(2)?,
                local_root_path: row.get(3)?,
                power_override_mode: row.get(4)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn set_changes_page_token(&self, token: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE account SET changes_page_token = ?1 WHERE id = 1",
            params![token],
        )?;
        Ok(())
    }

    pub fn set_power_override(&self, mode: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE account SET power_override_mode = ?1 WHERE id = 1",
            params![mode],
        )?;
        Ok(())
    }

    pub fn set_local_root_path(&self, path: &str) -> Result<()> {
        self.conn.execute(
            "
            INSERT INTO account (id, email, root_drive_id, local_root_path)
            VALUES (1, '', 'root', ?1)
            ON CONFLICT(id) DO UPDATE SET local_root_path = excluded.local_root_path
            ",
            params![path],
        )?;
        Ok(())
    }

    pub fn get_node_by_rel_path(&self, rel_path: &str) -> Result<Option<NodeRecord>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT drive_id, parent_drive_id, local_rel_path, name, mime_type,
                   is_dir, is_gdoc_link, size_bytes, remote_md5, local_md5,
                   remote_modified_time, selected, sync_state
            FROM nodes WHERE local_rel_path = ?1
            ",
        )?;
        let mut rows = stmt.query(params![rel_path])?;
        if let Some(row) = rows.next()? {
            Ok(Some(NodeRecord {
                drive_id: row.get(0)?,
                parent_drive_id: row.get(1)?,
                local_rel_path: row.get(2)?,
                name: row.get(3)?,
                mime_type: row.get(4)?,
                is_dir: row.get::<_, i64>(5)? != 0,
                is_gdoc_link: row.get::<_, i64>(6)? != 0,
                size_bytes: row.get(7)?,
                remote_md5: row.get(8)?,
                local_md5: row.get(9)?,
                remote_modified_time: row.get(10)?,
                selected: row.get::<_, i64>(11)? != 0,
                sync_state: row.get(12)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn delete_node(&self, drive_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM nodes WHERE drive_id = ?1", params![drive_id])?;
        Ok(())
    }

    pub fn delete_node_subtree(&self, drive_id: &str, rel_path: &str) -> Result<()> {
        let prefix = format!("{rel_path}/%");
        self.conn.execute(
            "DELETE FROM nodes WHERE drive_id = ?1 OR local_rel_path LIKE ?2",
            params![drive_id, prefix],
        )?;
        Ok(())
    }

    pub fn list_legacy_insync_stub_nodes(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT drive_id, local_rel_path FROM nodes
            WHERE is_dir = 0 AND (
                local_rel_path LIKE '%.gdlink'
                OR local_rel_path LIKE '%.gdsheet'
                OR local_rel_path LIKE '%.gddoc'
                OR local_rel_path LIKE '%.gdslides'
                OR local_rel_path LIKE '%.gddraw'
                OR local_rel_path LIKE '%.gdform'
                OR local_rel_path LIKE '%.gdscript'
            )
            ",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn set_node_state(&self, drive_id: &str, state: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE nodes SET sync_state = ?2 WHERE drive_id = ?1",
            params![drive_id, state],
        )?;
        Ok(())
    }

    pub fn set_folder_selected(&self, drive_id: &str, selected: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE nodes SET selected = ?2 WHERE drive_id = ?1",
            params![drive_id, selected as i64],
        )?;
        Ok(())
    }

    pub fn is_folder_selected(&self, drive_id: &str) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare("SELECT selected FROM nodes WHERE drive_id = ?1")?;
        let mut rows = stmt.query(params![drive_id])?;
        if let Some(row) = rows.next()? {
            Ok(row.get::<_, i64>(0)? != 0)
        } else {
            Ok(true)
        }
    }

    pub fn list_interrupted_nodes(&self) -> Result<Vec<NodeRecord>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT drive_id, parent_drive_id, local_rel_path, name, mime_type,
                   is_dir, is_gdoc_link, size_bytes, remote_md5, local_md5,
                   remote_modified_time, selected, sync_state
            FROM nodes
            WHERE selected = 1 AND is_dir = 0 AND sync_state IN ('syncing', 'pending_down')
            ORDER BY local_rel_path ASC
            ",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(NodeRecord {
                drive_id: row.get(0)?,
                parent_drive_id: row.get(1)?,
                local_rel_path: row.get(2)?,
                name: row.get(3)?,
                mime_type: row.get(4)?,
                is_dir: row.get::<_, i64>(5)? != 0,
                is_gdoc_link: row.get::<_, i64>(6)? != 0,
                size_bytes: row.get(7)?,
                remote_md5: row.get(8)?,
                local_md5: row.get(9)?,
                remote_modified_time: row.get(10)?,
                selected: row.get::<_, i64>(11)? != 0,
                sync_state: row.get(12)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_pending_queue(&self) -> Result<Vec<PendingQueueRow>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT local_rel_path, sync_state, size_bytes, COALESCE(last_error, '')
            FROM nodes
            WHERE sync_state != 'synced' AND selected = 1
            ORDER BY CASE sync_state
                WHEN 'syncing' THEN 0
                WHEN 'error' THEN 1
                WHEN 'conflict' THEN 2
                ELSE 3
            END, local_rel_path ASC
            ",
        )?;
        let rows = stmt.query_map([], |row| {
            let state: String = row.get(1)?;
            let direction = match state.as_str() {
                "pending_up" => "up",
                "pending_down" => "down",
                "syncing" => "sync",
                _ => "info",
            };
            let size: i64 = row.get(2)?;
            Ok(PendingQueueRow {
                rel_path: row.get(0)?,
                direction: direction.to_string(),
                status: state,
                bytes_done: 0,
                bytes_total: size.max(0) as u64,
                error: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Restituisce lo stato badge per un path relativo: per le cartelle fa rollup sui figli.
    pub fn get_badge_for_rel_path(&self, rel_path: &str) -> Result<String> {
        if let Some(node) = self.get_node_by_rel_path(rel_path)? {
            if !node.is_dir {
                return Ok(match node.sync_state.as_str() {
                    "synced" => "synced",
                    "syncing" => "syncing",
                    "error" | "conflict" => "error",
                    _ => "pending",
                }
                .to_string());
            }
        }

        // Rollup su cartella (o root)
        let prefix = if rel_path.is_empty() {
            "%".to_string()
        } else {
            format!("{rel_path}/%")
        };
        let mut stmt = self.conn.prepare(
            "
            SELECT sync_state FROM nodes
            WHERE selected = 1 AND (local_rel_path = ?1 OR local_rel_path LIKE ?2)
            ",
        )?;
        let rows = stmt.query_map(params![rel_path, prefix], |r| r.get::<_, String>(0))?;

        let mut any = false;
        let mut has_syncing = false;
        let mut has_pending = false;
        let mut has_error = false;
        for st in rows {
            any = true;
            match st?.as_str() {
                "syncing" => has_syncing = true,
                "error" | "conflict" => has_error = true,
                "pending_up" | "pending_down" => has_pending = true,
                _ => {}
            }
        }
        if !any {
            return Ok("none".to_string());
        }
        if has_error {
            Ok("error".to_string())
        } else if has_syncing {
            Ok("syncing".to_string())
        } else if has_pending {
            Ok("pending".to_string())
        } else {
            Ok("synced".to_string())
        }
    }

    /// Registra un evento di sincronizzazione completato (upload, download, eliminazione, conflitto, errore)
    /// e mantiene la cronologia entro un massimo di 1000 righe.
    pub fn record_activity(
        &self,
        rel_path: &str,
        direction: &str,
        outcome: &str,
        size_bytes: i64,
        detail: &str,
    ) -> Result<()> {
        let ts = chrono::Utc::now().timestamp();
        self.record_activity_at(ts, rel_path, direction, outcome, size_bytes, detail)
    }

    pub fn record_activity_at(
        &self,
        timestamp: i64,
        rel_path: &str,
        direction: &str,
        outcome: &str,
        size_bytes: i64,
        detail: &str,
    ) -> Result<()> {
        self.conn.execute(
            "
            INSERT INTO sync_activity (timestamp, rel_path, direction, outcome, size_bytes, detail)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
            params![timestamp, rel_path, direction, outcome, size_bytes.max(0), detail],
        )?;
        // Mantieni al massimo gli ultimi 1000 eventi per evitare crescita illimitata del DB
        self.conn.execute(
            "
            DELETE FROM sync_activity
            WHERE id NOT IN (
                SELECT id FROM sync_activity ORDER BY timestamp DESC, id DESC LIMIT 1000
            )
            ",
            [],
        )?;
        Ok(())
    }

    /// Restituisce gli eventi di sincronizzazione più recenti (opzionalmente filtrati per timestamp >= since_unix_secs).
    pub fn list_recent_activity(
        &self,
        since_unix_secs: i64,
        limit: u32,
    ) -> Result<Vec<SyncActivityRow>> {
        let eff_limit = limit.clamp(1, 1000) as i64;
        let mut stmt = self.conn.prepare(
            "
            SELECT timestamp, rel_path, direction, outcome, size_bytes, detail
            FROM sync_activity
            WHERE timestamp >= ?1
            ORDER BY timestamp DESC, id DESC
            LIMIT ?2
            ",
        )?;
        let rows = stmt.query_map(params![since_unix_secs, eff_limit], |row| {
            let size: i64 = row.get(4)?;
            Ok(SyncActivityRow {
                timestamp: row.get(0)?,
                rel_path: row.get(1)?,
                direction: row.get(2)?,
                outcome: row.get(3)?,
                size_bytes: size.max(0) as u64,
                detail: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_state_db_roundtrip_and_reconcile() {
        let tmp = std::env::temp_dir().join("drivesync_test_state.db");
        let _ = std::fs::remove_file(&tmp);
        let db = StateDb::open(&tmp).unwrap();

        db.upsert_account("test@example.com", "root", Some("12345"), "/tmp/sync")
            .unwrap();
        let acc = db.get_account().unwrap().unwrap();
        assert_eq!(acc.email, "test@example.com");
        assert_eq!(acc.changes_page_token.as_deref(), Some("12345"));

        db.upsert_node(&NodeRecord {
            drive_id: "file_1".to_string(),
            parent_drive_id: Some("root".to_string()),
            local_rel_path: "Docs/a.pdf".to_string(),
            name: "a.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            is_dir: false,
            is_gdoc_link: false,
            size_bytes: 1024,
            remote_md5: Some("deadbeef".to_string()),
            local_md5: Some("deadbeef".to_string()),
            remote_modified_time: Some("2026-11-30T21:00:00Z".to_string()),
            selected: true,
            sync_state: "synced".to_string(),
        })
        .unwrap();

        db.batch_set_local_mtime(&[("file_1".to_string(), 1796072400)])
            .unwrap();
        let map = db.list_nodes_for_reconcile().unwrap();
        let info = map.get("Docs/a.pdf").unwrap();
        assert_eq!(info.size_bytes, 1024);
        assert_eq!(info.local_mtime, Some(1796072400));
        assert!(info.remote_modified_ts.is_some());
        assert_eq!(db.get_badge_for_rel_path("Docs/a.pdf").unwrap(), "synced");

        db.record_activity_at(1000, "Docs/old.pdf", "down", "ok", 512, "")
            .unwrap();
        db.record_activity_at(2000, "Docs/new.pdf", "up", "ok", 2048, "")
            .unwrap();
        let all = db.list_recent_activity(0, 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].rel_path, "Docs/new.pdf");
        assert_eq!(all[0].direction, "up");
        assert_eq!(all[1].rel_path, "Docs/old.pdf");

        let filtered = db.list_recent_activity(1500, 10).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].rel_path, "Docs/new.pdf");

        db.upsert_node(&NodeRecord {
            drive_id: "file_stuck".to_string(),
            parent_drive_id: Some("root".to_string()),
            local_rel_path: "Docs/stuck.bin".to_string(),
            name: "stuck.bin".to_string(),
            mime_type: "application/octet-stream".to_string(),
            is_dir: false,
            is_gdoc_link: false,
            size_bytes: 512,
            remote_md5: Some("cafebabe".to_string()),
            local_md5: None,
            remote_modified_time: None,
            selected: true,
            sync_state: "syncing".to_string(),
        })
        .unwrap();
        let interrupted = db.list_interrupted_nodes().unwrap();
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].drive_id, "file_stuck");

        let _ = std::fs::remove_file(&tmp);
    }
}
