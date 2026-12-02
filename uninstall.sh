#!/usr/bin/env bash
# Clean uninstaller for DriveSyncKDE (keeps your synced Google Drive folder untouched)
set -euo pipefail

echo "==> Stopping DriveSyncKDE daemon and tray UI..."
if command -v systemctl >/dev/null 2>&1; then
    systemctl --user disable --now drive-syncd.service 2>/dev/null || true
fi
pkill -x drive-sync-ui 2>/dev/null || true

echo "==> Removing user binaries, icons, systemd unit and autostart entry..."
rm -f "$HOME/.local/bin/drive-syncd" \
      "$HOME/.local/bin/drive-sync-ui" \
      "$HOME/.config/systemd/user/drive-syncd.service" \
      "$HOME/.config/autostart/drive-sync-ui.desktop"
rm -rf "$HOME/.local/share/drivesync/icons"

if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload 2>/dev/null || true
fi

# Remove Dolphin KOverlayIconPlugin if present
PLUGIN_SO="$(find /usr/lib /usr/lib64 -path '*/kf6/overlayicon/dolphin-drive-overlay.so' 2>/dev/null | head -n 1 || true)"
if [[ -n "$PLUGIN_SO" ]]; then
    echo "==> Removing Dolphin overlay plugin ($PLUGIN_SO, requires sudo)..."
    sudo rm -f "$PLUGIN_SO"
fi

echo ""
echo "DriveSyncKDE uninstalled."
echo "Note: Your synced Google Drive files, ~/.config/drivesync/, and ~/.local/share/drivesync/state.db were preserved."
echo "Remove them manually if you also want to erase credentials and sync metadata."
