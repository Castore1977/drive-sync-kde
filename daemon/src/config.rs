use anyhow::{Context, Result};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub credentials_file: PathBuf,
    pub token_file: PathBuf,
    pub db_file: PathBuf,
    pub default_sync_root: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let config_dir = dirs::config_dir()
            .context("Impossibile determinare la directory config XDG")?
            .join("drivesync");
        let data_dir = dirs::data_local_dir()
            .context("Impossibile determinare la directory data XDG")?
            .join("drivesync");
        let home_dir = dirs::home_dir().context("Impossibile determinare la home directory")?;

        std::fs::create_dir_all(&config_dir)?;
        std::fs::create_dir_all(&data_dir)?;

        Ok(Self {
            credentials_file: config_dir.join("credentials.json"),
            token_file: config_dir.join("token.json"),
            db_file: data_dir.join("state.db"),
            default_sync_root: home_dir.join("DriveSyncTest"),
        })
    }
}
