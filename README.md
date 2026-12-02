# DriveSyncKDE — High-Performance Google Drive Sync Client for KDE Plasma 6

> **[Leggi in Italiano](README.it.md)** | **Platform:** Linux — **KDE Plasma 6 Only** (Wayland & X11) | **License:** GPL-3.0-or-later

**Direct Downloads (Latest Release):**
- **[Download Complete Manual — English (PDF)](https://github.com/Castore1977/drive-sync-kde/releases/latest/download/Manual_EN.pdf)**
- **[Scarica Manuale Completo — Italiano (PDF)](https://github.com/Castore1977/drive-sync-kde/releases/latest/download/Manuale_IT.pdf)**
- **[Download Prebuilt `drive-syncd` Daemon (Linux x86_64)](https://github.com/Castore1977/drive-sync-kde/releases/latest/download/drive-syncd-linux-x86_64)**
- **[All Release Assets (`.tar.gz`, binary, PDFs)](https://github.com/Castore1977/drive-sync-kde/releases/latest)**

---

> **Compatibility Notice — KDE Plasma 6 Only:**
> At this time, **DriveSyncKDE is designed, tested, and fully compatible ONLY with Linux running KDE Plasma 6 (Wayland / X11) and Dolphin**.
> While the Rust daemon itself is headless, the tray UI (`Qt6`), Dolphin status overlay badges (`KF6 KOverlayIconPlugin`), and desktop integration rely directly on KDE Plasma 6 components. GNOME, other desktop environments, and Windows are not supported yet.

---

## What It Is

**DriveSyncKDE** is an open-source, lightweight Google Drive bidirectional sync client inspired by Insync, built natively for **KDE Plasma 6** using **Rust + C++20/Qt6 + KDE Frameworks 6 (KF6)**:

| Component | Tech Stack | Role |
| :--- | :--- | :--- |
| **`drive-syncd`** | Rust (`tokio`, `reqwest`, `rusqlite` WAL, `notify`, `zbus`) | Background sync daemon (~6 MB stripped release binary): bidirectional sync (`inotify` + Google Drive Changes API), periodic local reconciliation, streaming uploads/downloads, 4x concurrent transfers, UPower/PowerProfiles battery awareness, D-Bus server (`org.drivesync.Daemon1`). |
| **`drive-sync-ui`** | C++20 / Qt6 (`Widgets`, `DBus`) | System tray icon & status window showing live sync state, transfer queue, manual Pause / Force Active power override, and Selective Sync folder tree. |
| **`dolphin-drive-overlay`** | C++20 / KF6 (`KIO`, `KCoreAddons`) | Native Dolphin `KOverlayIconPlugin` displaying synced / syncing / paused / error badges directly on files and folders. |

### Key Highlights
- **Smart Power Management:** Automatically pauses on battery in `power-saver` profile, resumes on `balanced`/`performance` or AC power, handles `PrepareForSleep`, and supports manual override from the tray icon.
- **Fast & Low-Memory Transfers:** Single-request `multipart` uploads for files ≤ 2 MiB, O(1) RAM disk-streaming `resumable` uploads for larger files, 256 KiB buffered downloads, and up to 4 concurrent transfers.
- **Google Docs as `.desktop` Links:** Native Google Docs/Sheets/Slides are materialized cleanly as `.desktop` web shortcuts (`Type=Link`) rather than broken binary exports.
- **Legacy Insync Migration Friendly:** Automatically ignores legacy `.gdlink`/`.gdsheet`/`.gddoc` stubs and includes `drive-syncd cleanup-legacy-stubs`.

---

## Documentation

Read directly on GitHub or download the complete **PDF Manuals** from the direct links at the top:

- **English:** [Installation Guide](docs/en/installation.md) · [User Guide](docs/en/user-guide.md)
- **Italiano:** [Guida all'Installazione](docs/it/installazione.md) · [Guida all'Uso](docs/it/guida-uso.md)

---

## Quick Start (Linux — KDE Plasma 6)

1. **Install build dependencies** (example for **Arch / CachyOS**):
   ```bash
   sudo pacman -S --needed rust cmake gcc qt6-base qt6-tools kio extra-cmake-modules
   ```
2. **Clone, build, and install all 3 components** (daemon + Qt6 UI + Dolphin plugin):
   ```bash
   git clone https://github.com/Castore1977/drive-sync-kde.git
   cd drive-sync-kde
   ./install.sh
   ```
3. **Create your Google OAuth Desktop credentials** in Google Cloud Console (see step-by-step instructions in [Installation Guide](docs/en/installation.md)) and save the JSON file to:
   ```text
   ~/.config/drivesync/credentials.json
   ```
   *(See [credentials.example.json](credentials.example.json) for the expected format.)*
4. **Authenticate and start syncing:**
   ```bash
   drive-syncd auth
   drive-syncd list-root
   drive-syncd sync-folder --folder "MyFolder" --dest "$HOME/GoogleDrive"
   systemctl --user restart drive-syncd.service
   ```
