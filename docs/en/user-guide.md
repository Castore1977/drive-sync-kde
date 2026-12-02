# User Guide (Linux — KDE Plasma 6)

This manual explains daily usage of **DriveSyncKDE**, including the Qt6 tray UI, Dolphin status badges, automatic power management, CLI maintenance commands, and troubleshooting.

> **Compatibility Reminder:** Full desktop integration (tray UI, Dolphin overlay icons, KDE power/session hooks) is supported **only on KDE Plasma 6**.

---

## 1. System Tray & Status Window (`drive-sync-ui`)

Once installed, `drive-sync-ui` starts automatically when you log into KDE Plasma (`~/.config/autostart/drive-sync-ui.desktop`).

From the tray icon and main window you can:
- View real-time daemon status (**Active**, **Syncing**, **Paused**, **Error**).
- Inspect the **Pending Transfer Queue** (both downloads and local uploads queued to Google Drive).
- Manage **Selective Sync** folders.
- Switch the **Power Management Override** mode:
  - **Auto** *(default)*: automatically respects battery & KDE power profiles.
  - **Force Active**: keeps syncing even on battery in `power-saver` mode.
  - **Pause**: manually pauses all background synchronization.

---

## 2. Dolphin Status Overlay Badges

The `dolphin-drive-overlay` KF6 plugin communicates with `drive-syncd` over D-Bus (`org.drivesync.Daemon1`) to draw circular badges directly onto files and folders inside your synced directory:

| Badge | Meaning |
| :--- | :--- |
| Green check (`drivesync-synced.svg`) | File or folder is up to date with Google Drive |
| Blue arrows (`drivesync-syncing.svg`) | Upload or download currently in progress |
| Gray pause (`drivesync-paused.svg`) | Synchronization is paused (manual or battery power-saver) |
| Red alert (`drivesync-error.svg`) | Sync error — check logs with `journalctl --user -u drive-syncd.service` |

> **Tip:** If badges do not appear immediately after the first install, restart Dolphin (`pkill -x dolphin && dolphin &`) and make sure *Dolphin → Configure → Context Menu / Services* does not disable overlay plugins.

---

## 3. Automatic Power Management

DriveSyncKDE monitors **UPower**, **PowerProfilesDaemon**, and **systemd-logind** over D-Bus:
- **On AC Power:** Always active (unless manually paused).
- **On Battery + `power-saver` profile:** Automatically pauses syncing to extend battery life.
- **On Battery + `balanced` or `performance` profile:** Automatically resumes syncing.
- **Suspend / Sleep (`PrepareForSleep`):** Cleanly pauses before sleep and resumes after waking up.

---

## 4. Google Docs, Sheets & Slides

Native Google Workspace documents (`application/vnd.google-apps.*`) are never converted into destructive binary copies; instead, DriveSyncKDE creates lightweight Linux **`.desktop` links** (`Type=Link`) that open the live document directly in your browser when clicked in Dolphin.

---

## 5. CLI Reference (`drive-syncd`)

| Command | Description |
| :--- | :--- |
| `drive-syncd auth` | Runs browser OAuth2 login and verifies your Google account |
| `drive-syncd list-root` | Lists top-level folders in your Google Drive root |
| `drive-syncd sync-folder --folder "<Name>" --dest "<Path>"` | Runs initial sync of a root Drive folder into a local directory |
| `drive-syncd sync-path --path "<rel/path>"` | Re-reconciles a specific subfolder inside your synced root against Google Drive |
| `drive-syncd cleanup-legacy-stubs` | Moves accidental legacy Insync stubs (`.gdlink`, `.gdsheet`, `.gddoc`, `.gdslides`, etc.) to Drive Trash |
| `drive-syncd daemon [--folder "<Name>"] [--dest "<Path>"]` | Runs the continuous background sync daemon (invoked automatically by `systemd`) |

### Useful Monitoring Commands

```bash
# Follow live daemon logs
journalctl --user -u drive-syncd.service -f

# Query D-Bus status & pending queue
gdbus call --session --dest org.drivesync.Daemon1 --object-path /org/drivesync/Daemon1 --method org.drivesync.Daemon1.GetStatus
gdbus call --session --dest org.drivesync.Daemon1 --object-path /org/drivesync/Daemon1 --method org.drivesync.Daemon1.GetPendingQueue
```

---

## 6. Migrating From Commercial Insync

If you point DriveSyncKDE to an existing local folder whose path contains `/Insync/`:
1. **Stop and disable the commercial Insync client first** (`systemctl --user disable --now insync.service`) so two sync daemons never write to the same directory simultaneously.
2. DriveSyncKDE automatically ignores legacy `.gdlink`, `.gdsheet`, `.gddoc`, `.gdslides`, `.gddraw`, `.gdform`, and `.gdscript` files.
3. If any legacy stub was previously uploaded by mistake, run `drive-syncd cleanup-legacy-stubs`.

---

## 7. Troubleshooting

| Issue | Solution |
| :--- | :--- |
| **OAuth login fails with "Access blocked" in Google browser screen** | Make sure you added your own Gmail address under **Test users** in Google Cloud Console → OAuth consent screen. |
| **Daemon is running but not syncing** | Check `GetStatus` via D-Bus or the tray icon: you may be on battery in `power-saver` mode or manually paused. |
| **A folder modified on another PC before setup looks out of date** | Run `drive-syncd sync-path --path "Relative/Folder/Path"` to force an immediate live reconciliation with Google Drive. |
| **Dolphin shows no sync badges** | Confirm `/usr/lib/qt6/plugins/kf6/overlayicon/dolphin-drive-overlay.so` exists and restart Dolphin. Note: overlay badges work **only in KDE Dolphin**. |
