# Installation Guide (Linux — KDE Plasma 6 Only)

This guide explains how to install dependencies, build **DriveSyncKDE** (`drive-syncd`, `drive-sync-ui`, and `dolphin-drive-overlay`), configure your Google Cloud OAuth credentials, and verify everything on **KDE Plasma 6**.

> **Important Compatibility Notice:**
> **DriveSyncKDE is currently designed, tested, and fully compatible ONLY with Linux running KDE Plasma 6 (Wayland or X11) and Dolphin.**
> Other desktop environments (GNOME, XFCE, Hyprland, etc.) and Windows are **not supported** at this stage because the tray UI (`Qt6`), Dolphin overlay badges (`KF6 KOverlayIconPlugin`), and desktop autostart integration depend on KDE Plasma 6.

---

## 1. Install Build Dependencies

### Arch Linux / CachyOS / EndeavourOS (Recommended / Primary Target)
```bash
sudo pacman -S --needed rust cmake gcc qt6-base qt6-tools kio extra-cmake-modules
```

### Fedora KDE Spin
```bash
sudo dnf install rust cargo cmake gcc-c++ qt6-qtbase-devel qt6-qttools-devel kf6-kio-devel kf6-kcoreaddons-devel extra-cmake-modules
```

### KDE Neon / Kubuntu (Plasma 6)
```bash
sudo apt install cargo rustc cmake g++ qt6-base-dev qt6-tools-dev libkf6kio-dev libkf6coreaddons-dev extra-cmake-modules
```

---

## 2. Clone, Build & Install

All compilation caches are stored outside the repository in `~/.cache/drivesync-build/`.

```bash
git clone https://github.com/Castore1977/drive-sync-kde.git
cd drive-sync-kde
./install.sh
```

> **Note:** `install.sh` builds the Rust daemon (`drive-syncd`), the Qt6 UI (`drive-sync-ui`), and the KF6 Dolphin plugin (`dolphin-drive-overlay`). It asks for `sudo` **only** at the final step to install the Dolphin overlay plugin into `/usr/lib/qt6/plugins/kf6/overlayicon/`.

### What Gets Installed Where

| Component | Path |
| :--- | :--- |
| Rust Sync Daemon | `~/.local/bin/drive-syncd` |
| Qt6 Tray & Status UI | `~/.local/bin/drive-sync-ui` |
| Circular Status Icons | `~/.local/share/drivesync/icons/` |
| Systemd User Service | `~/.config/systemd/user/drive-syncd.service` |
| KDE Autostart Entry | `~/.config/autostart/drive-sync-ui.desktop` |
| Dolphin Overlay Plugin | `/usr/lib/qt6/plugins/kf6/overlayicon/dolphin-drive-overlay.so` |

---

## 3. Create Google Cloud OAuth Credentials

Because DriveSyncKDE is an open-source self-hosted client, each user creates their own free Google Cloud OAuth Desktop Client ID (your credentials never leave your computer):

1. Open [Google Cloud Console](https://console.cloud.google.com/) and create a new project (e.g., `DriveSyncKDE`).
2. Go to **APIs & Services → Library**, search for **Google Drive API**, and click **Enable**.
3. Go to **APIs & Services → OAuth consent screen** (*Google Auth platform*):
   - Choose **External** user type.
   - Enter an application name (e.g., `DriveSyncKDE`) and your email address.
   - Under **Test users**, add your own Gmail address.
   - Under **Scopes**, add:
     - `https://www.googleapis.com/auth/drive`
     - `https://www.googleapis.com/auth/userinfo.email`
4. Go to **APIs & Services → Credentials → Create Credentials → OAuth client ID → Desktop app**.
5. Download the JSON file and save it as:
   ```bash
   mkdir -p ~/.config/drivesync
   mv ~/Downloads/client_secret_*.json ~/.config/drivesync/credentials.json
   chmod 600 ~/.config/drivesync/credentials.json
   ```
   *(See `credentials.example.json` in the repository for the expected JSON structure.)*

---

## 4. First Authentication & Initial Sync

Make sure `~/.local/bin` is in your `$PATH`, then run:

```bash
# 1. Authenticate with Google in your browser
drive-syncd auth

# 2. List folders in your Google Drive root
drive-syncd list-root

# 3. Perform initial sync of a folder (recommended to test on a single folder first!)
drive-syncd sync-folder --folder "MyFolder" --dest "$HOME/GoogleDrive"

# 4. Restart the background daemon so continuous sync starts immediately
systemctl --user restart drive-syncd.service
```

---

## 5. Verifying the Installation

```bash
# Check systemd daemon status
systemctl --user status drive-syncd.service

# Query live status over D-Bus
gdbus call --session \
  --dest org.drivesync.Daemon1 \
  --object-path /org/drivesync/Daemon1 \
  --method org.drivesync.Daemon1.GetStatus
```

You should see `'active'`, your email address, your local sync directory, and the current power profile.

---

## 6. Updating & Uninstalling

### Update
```bash
cd drive-sync-kde
git pull
./install.sh
```

### Uninstall
```bash
./uninstall.sh
```

> `uninstall.sh` stops the daemon and removes binaries, icons, systemd units, and the Dolphin plugin while **leaving your synced Google Drive folder and `~/.config/drivesync/` untouched**.
