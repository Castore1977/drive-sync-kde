mod auth;
mod config;
mod db;
mod dbus_server;
mod desktop_link;
mod drive;
mod power;
mod sync_engine;

use crate::auth::AuthManager;
use crate::config::AppPaths;
use crate::db::StateDb;
use crate::dbus_server::start_dbus_server;
use crate::drive::DriveClient;
use crate::power::{PowerMonitor, PowerOverride};
use crate::sync_engine::{DaemonEvent, SyncEngine};
use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex};
use tracing::{info, warn};

#[derive(Parser)]
#[command(name = "drive-syncd", about = "Google Drive sync daemon for KDE Plasma")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Esegue il login Google OAuth2 tramite browser e verifica l'account
    Auth,
    /// Elenca le cartelle nella root di Google Drive
    ListRoot,
    /// Sincronizza una singola cartella di Google Drive in una directory locale isolata (one-shot)
    SyncFolder {
        #[arg(long)]
        folder: String,
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Riallinea i file di una cartella già presente nel DB locale (es. "Documenti/Alimenti/2026")
    SyncPath {
        #[arg(long)]
        path: String,
    },
    /// Sposta nel Cestino di Drive eventuali stub legacy Insync (.gdlink/.gdsheet/...) caricati per errore
    CleanupLegacyStubs,
    /// Avvia il demone continuo (inotify + Changes API + Power Management + D-Bus)
    Daemon {
        #[arg(long)]
        folder: Option<String>,
        #[arg(long)]
        dest: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let paths = AppPaths::resolve()?;

    let auth = Arc::new(Mutex::new(AuthManager::load(
        &paths.credentials_file,
        paths.token_file.clone(),
    )?));
    let drive = Arc::new(if matches!(cli.command, Commands::Daemon { .. }) {
        DriveClient::new_daemon(auth)
    } else {
        DriveClient::new(auth)
    });

    match cli.command {
        Commands::Auth => {
            let about = drive.about_get().await?;
            println!(
                "Autenticato con successo: {} ({})",
                about.user.display_name.unwrap_or_default(),
                about.user.email_address
            );
        }
        Commands::ListRoot => {
            let children = drive.list_children("root").await?;
            println!("Cartelle nella root di Google Drive:");
            for item in children.into_iter().filter(|f| f.is_folder()) {
                println!("  - {} (id: {})", item.name, item.id);
            }
        }
        Commands::SyncFolder { folder, dest } => {
            let sync_root = dest.unwrap_or(paths.default_sync_root.clone());
            ensure_safe_sync_root(&sync_root)?;

            let about = drive.about_get().await?;
            let start_token = drive.get_start_page_token().await?;
            let root_folder = drive
                .find_folder_in_root(&folder)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Cartella '{folder}' non trovata nella root di Drive"))?;

            let db = Arc::new(Mutex::new(StateDb::open(&paths.db_file)?));
            {
                let db_guard = db.lock().await;
                db_guard.upsert_account(
                    &about.user.email_address,
                    &root_folder.id,
                    Some(&start_token),
                    &sync_root.to_string_lossy(),
                )?;
            }

            let (_power, power_rx) = PowerMonitor::new(PowerOverride::Auto);
            let (events_tx, _) = broadcast::channel::<DaemonEvent>(64);
            let engine = SyncEngine::new(drive, db, sync_root.clone(), power_rx, events_tx);
            engine.sync_subtree(&root_folder).await?;
            println!("Sync completata in {}", sync_root.display());
        }
        Commands::SyncPath { path } => {
            let db = Arc::new(Mutex::new(StateDb::open(&paths.db_file)?));
            let acc = {
                let db_guard = db.lock().await;
                db_guard.get_account()?
            };
            let sync_root = acc
                .map(|a| PathBuf::from(a.local_root_path))
                .unwrap_or(paths.default_sync_root.clone());
            ensure_safe_sync_root(&sync_root)?;

            let (_power, power_rx) = PowerMonitor::new(PowerOverride::Auto);
            let (events_tx, _) = broadcast::channel::<DaemonEvent>(64);
            let engine = SyncEngine::new(drive, db, sync_root, power_rx, events_tx);
            let count = engine.sync_folder_by_rel_path(&path).await?;
            println!("Riallineamento completato per '{path}': {count} file verificati.");
        }
        Commands::CleanupLegacyStubs => {
            let db = Arc::new(Mutex::new(StateDb::open(&paths.db_file)?));
            let acc = {
                let db_guard = db.lock().await;
                db_guard.get_account()?
            };
            let sync_root = acc
                .map(|a| PathBuf::from(a.local_root_path))
                .unwrap_or(paths.default_sync_root.clone());
            let (_power, power_rx) = PowerMonitor::new(PowerOverride::Auto);
            let (events_tx, _) = broadcast::channel::<DaemonEvent>(64);
            let engine = SyncEngine::new(drive, db, sync_root, power_rx, events_tx);
            let removed = engine.trash_legacy_insync_stubs().await?;
            println!("Rimossi {removed} stub legacy Insync da Drive e state.db.");
        }
        Commands::Daemon { folder, dest } => {
            let db = Arc::new(Mutex::new(StateDb::open(&paths.db_file)?));
            let existing_acc = {
                let db_guard = db.lock().await;
                db_guard.get_account()?
            };

            let sync_root = dest
                .or_else(|| existing_acc.as_ref().map(|a| PathBuf::from(&a.local_root_path)))
                .unwrap_or(paths.default_sync_root.clone());
            ensure_safe_sync_root(&sync_root)?;

            // Ad ogni avvio/riavvio il demone torna sempre in modalità automatica (power-aware).
            if existing_acc
                .as_ref()
                .map(|a| a.power_override_mode.as_str() != PowerOverride::Auto.as_str())
                .unwrap_or(false)
            {
                let db_guard = db.lock().await;
                if let Err(e) = db_guard.set_power_override(PowerOverride::Auto.as_str()) {
                    warn!("Impossibile reimpostare power_override_mode su auto nel DB: {e}");
                }
            }

            let (power, power_rx) = PowerMonitor::new(PowerOverride::Auto);
            let power = Arc::new(power);
            Arc::clone(&power).start_background_watchers().await?;

            let (events_tx, events_rx) = broadcast::channel::<DaemonEvent>(256);
            let engine = Arc::new(SyncEngine::new(
                Arc::clone(&drive),
                Arc::clone(&db),
                sync_root.clone(),
                power_rx,
                events_tx,
            ));

            if let Some(folder_name) = folder {
                let about = drive.about_get().await?;
                let start_token = drive.get_start_page_token().await?;
                let root_folder = drive
                    .find_folder_in_root(&folder_name)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("Cartella '{folder_name}' non trovata"))?;
                {
                    let db_guard = db.lock().await;
                    db_guard.upsert_account(
                        &about.user.email_address,
                        &root_folder.id,
                        Some(&start_token),
                        &sync_root.to_string_lossy(),
                    )?;
                }
                engine.sync_subtree(&root_folder).await?;
            } else {
                let needs_token = existing_acc
                    .as_ref()
                    .and_then(|a| a.changes_page_token.as_ref())
                    .map(|t| t.is_empty())
                    .unwrap_or(true);
                let needs_email = existing_acc
                    .as_ref()
                    .map(|a| a.email.is_empty())
                    .unwrap_or(true);
                if needs_token || needs_email {
                    match tokio::try_join!(drive.about_get(), drive.get_start_page_token()) {
                        Ok((about, start_token)) => {
                            let root_id = existing_acc
                                .as_ref()
                                .map(|a| a.root_drive_id.as_str())
                                .unwrap_or("root");
                            let db_guard = db.lock().await;
                            db_guard.upsert_account(
                                &about.user.email_address,
                                root_id,
                                Some(&start_token),
                                &sync_root.to_string_lossy(),
                            )?;
                            info!(
                                "Account e changes_page_token inizializzati ({}, token={})",
                                about.user.email_address, start_token
                            );
                        }
                        Err(e) => {
                            warn!("Impossibile inizializzare account/changes_page_token all'avvio: {e}");
                        }
                    }
                }
            }

            start_dbus_server(Arc::clone(&engine), Arc::clone(&power), events_rx).await?;
            info!("drive-syncd avviato su {}", sync_root.display());

            let recovery_engine = Arc::clone(&engine);
            tokio::spawn(async move {
                match recovery_engine.recover_interrupted_transfers().await {
                    Ok(n) if n > 0 => info!("Ripristino avvio completato: {n} nodi gestiti"),
                    Ok(_) => {}
                    Err(e) => warn!("Errore ripristino trasferimenti interrotti: {e}"),
                }
            });

            tokio::select! {
                res = Arc::clone(&engine).run_daemon_loop() => {
                    res?;
                }
                _ = tokio::signal::ctrl_c() => {
                    info!("Chiusura pulita su SIGINT/SIGTERM...");
                }
            }
        }
    }

    Ok(())
}

fn ensure_safe_sync_root(sync_root: &PathBuf) -> Result<()> {
    if sync_root.to_string_lossy().contains("/Insync/") {
        warn!(
            "La cartella {} contiene '/Insync/': assicurati che il client Insync ufficiale sia chiuso per evitare conflitti!",
            sync_root.display()
        );
    }
    if sync_root.as_os_str().is_empty() {
        bail!("Il percorso della cartella locale non può essere vuoto");
    }
    Ok(())
}
