use anyhow::Result;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::{watch, Mutex};
use tracing::{info, warn};
use zbus::proxy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerOverride {
    Auto,
    ForceActive,
    ManualPause,
}

impl PowerOverride {
    pub fn as_str(&self) -> &'static str {
        match self {
            PowerOverride::Auto => "auto",
            PowerOverride::ForceActive => "force",
            PowerOverride::ManualPause => "pause",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(PowerOverride::Auto),
            "force" => Some(PowerOverride::ForceActive),
            "pause" => Some(PowerOverride::ManualPause),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerState {
    pub on_battery: bool,
    pub active_profile: String,
    pub sleeping: bool,
    pub override_mode: PowerOverride,
}

impl Default for PowerState {
    fn default() -> Self {
        Self {
            on_battery: false,
            active_profile: "balanced".to_string(),
            sleeping: false,
            override_mode: PowerOverride::Auto,
        }
    }
}

impl PowerState {
    pub fn should_sync(&self) -> bool {
        if self.sleeping {
            return false;
        }
        match self.override_mode {
            PowerOverride::ForceActive => true,
            PowerOverride::ManualPause => false,
            PowerOverride::Auto => {
                !self.on_battery
                    || self.active_profile == "balanced"
                    || self.active_profile == "performance"
            }
        }
    }

    pub fn reason_label(&self) -> &'static str {
        if self.sleeping {
            return "Sospensione sistema";
        }
        match self.override_mode {
            PowerOverride::ForceActive => "Forzato attivo",
            PowerOverride::ManualPause => "In pausa manuale",
            PowerOverride::Auto => {
                if !self.on_battery {
                    "Alimentazione AC"
                } else if self.active_profile == "balanced" || self.active_profile == "performance" {
                    "Batteria (profilo attivo)"
                } else {
                    "In pausa (batteria / risparmio)"
                }
            }
        }
    }
}

#[proxy(
    interface = "org.freedesktop.UPower",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower"
)]
trait UPower {
    #[zbus(property)]
    fn on_battery(&self) -> zbus::Result<bool>;
}

#[proxy(
    interface = "org.freedesktop.UPower.PowerProfiles",
    default_service = "org.freedesktop.UPower.PowerProfiles",
    default_path = "/org/freedesktop/UPower/PowerProfiles"
)]
trait UPowerProfiles {
    #[zbus(property)]
    fn active_profile(&self) -> zbus::Result<String>;
}

#[proxy(
    interface = "net.hadess.PowerProfiles",
    default_service = "net.hadess.PowerProfiles",
    default_path = "/net/hadess/PowerProfiles"
)]
trait HadessPowerProfiles {
    #[zbus(property)]
    fn active_profile(&self) -> zbus::Result<String>;
}

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login1Manager {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

pub struct PowerMonitor {
    state: Arc<Mutex<PowerState>>,
    tx: watch::Sender<PowerState>,
}

impl PowerMonitor {
    pub fn new(initial_override: PowerOverride) -> (Self, watch::Receiver<PowerState>) {
        let init = PowerState {
            override_mode: initial_override,
            ..Default::default()
        };
        let (tx, rx) = watch::channel(init.clone());
        (
            Self {
                state: Arc::new(Mutex::new(init)),
                tx,
            },
            rx,
        )
    }

    pub async fn set_override(&self, mode: PowerOverride) {
        let mut guard = self.state.lock().await;
        guard.override_mode = mode;
        info!(
            "Power override -> {} (should_sync={})",
            mode.as_str(),
            guard.should_sync()
        );
        let _ = self.tx.send(guard.clone());
    }

    pub async fn start_background_watchers(self: Arc<Self>) -> Result<()> {
        let conn = match zbus::Connection::system().await {
            Ok(c) => c,
            Err(e) => {
                warn!("Impossibile connettersi al bus D-Bus di sistema: {e}");
                return Ok(());
            }
        };

        // 1. UPower OnBattery
        if let Ok(upower) = UPowerProxy::new(&conn).await {
            if let Ok(on_bat) = upower.on_battery().await {
                let mut g = self.state.lock().await;
                g.on_battery = on_bat;
                let _ = self.tx.send(g.clone());
            }
            let me = Arc::clone(&self);
            tokio::spawn(async move {
                let mut stream = upower.receive_on_battery_changed().await;
                while let Some(prop) = stream.next().await {
                    if let Ok(val) = prop.get().await {
                        let mut g = me.state.lock().await;
                        g.on_battery = val;
                        info!("UPower OnBattery={val} -> should_sync={}", g.should_sync());
                        let _ = me.tx.send(g.clone());
                    }
                }
            });
        }

        // 2. PowerProfiles (org.freedesktop.UPower.PowerProfiles o fallback net.hadess.PowerProfiles)
        if let Ok(pp) = UPowerProfilesProxy::new(&conn).await {
            if let Ok(prof) = pp.active_profile().await {
                let mut g = self.state.lock().await;
                g.active_profile = prof;
                let _ = self.tx.send(g.clone());
                let me = Arc::clone(&self);
                tokio::spawn(async move {
                    let mut stream = pp.receive_active_profile_changed().await;
                    while let Some(prop) = stream.next().await {
                        if let Ok(val) = prop.get().await {
                            let mut g = me.state.lock().await;
                            g.active_profile = val.clone();
                            info!("PowerProfile={val} -> should_sync={}", g.should_sync());
                            let _ = me.tx.send(g.clone());
                        }
                    }
                });
            } else if let Ok(hp) = HadessPowerProfilesProxy::new(&conn).await {
                if let Ok(prof) = hp.active_profile().await {
                    let mut g = self.state.lock().await;
                    g.active_profile = prof;
                    let _ = self.tx.send(g.clone());
                    let me = Arc::clone(&self);
                    tokio::spawn(async move {
                        let mut stream = hp.receive_active_profile_changed().await;
                        while let Some(prop) = stream.next().await {
                            if let Ok(val) = prop.get().await {
                                let mut g = me.state.lock().await;
                                g.active_profile = val.clone();
                                info!("PowerProfile={val} -> should_sync={}", g.should_sync());
                                let _ = me.tx.send(g.clone());
                            }
                        }
                    });
                }
            }
        }

        // 3. systemd-logind PrepareForSleep
        if let Ok(login1) = Login1ManagerProxy::new(&conn).await {
            if let Ok(mut stream) = login1.receive_prepare_for_sleep().await {
                let me = Arc::clone(&self);
                tokio::spawn(async move {
                    while let Some(sig) = stream.next().await {
                        if let Ok(args) = sig.args() {
                            let mut g = me.state.lock().await;
                            g.sleeping = args.start;
                            info!("PrepareForSleep({}) -> should_sync={}", args.start, g.should_sync());
                            let _ = me.tx.send(g.clone());
                        }
                    }
                });
            }
        }

        Ok(())
    }
}
