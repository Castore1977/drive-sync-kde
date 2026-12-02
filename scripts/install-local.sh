#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/drivesync-build"
export CARGO_TARGET_DIR="$BUILD_CACHE/cargo-target"
UI_BUILD_DIR="$BUILD_CACHE/ui-build"
DOLPHIN_BUILD_DIR="$BUILD_CACHE/dolphin-build"

mkdir -p "$BUILD_CACHE"

echo "==> 1. Build drive-syncd (Rust release ottimizzato in $CARGO_TARGET_DIR)..."
cargo build --manifest-path "$ROOT_DIR/daemon/Cargo.toml" --release

echo "==> 2. Build drive-sync-ui (Qt6 release in $UI_BUILD_DIR)..."
cmake -S "$ROOT_DIR/ui" -B "$UI_BUILD_DIR" -DCMAKE_BUILD_TYPE=Release
cmake --build "$UI_BUILD_DIR" -j"$(nproc)"

echo "==> 3. Build dolphin-drive-overlay (KF6 release in $DOLPHIN_BUILD_DIR)..."
cmake -S "$ROOT_DIR/dolphin-plugin" -B "$DOLPHIN_BUILD_DIR" \
    -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_BUILD_TYPE=Release
cmake --build "$DOLPHIN_BUILD_DIR" -j"$(nproc)"

echo "==> 4. Installazione binari, icone circolari e unit systemd..."
mkdir -p "$HOME/.local/bin" \
         "$HOME/.local/share/drivesync/icons" \
         "$HOME/.config/systemd/user" \
         "$HOME/.config/autostart"

install -m 755 "$CARGO_TARGET_DIR/release/drive-syncd" "$HOME/.local/bin/drive-syncd"
install -m 755 "$UI_BUILD_DIR/drive-sync-ui" "$HOME/.local/bin/drive-sync-ui"
install -m 644 "$ROOT_DIR/dolphin-plugin/icons/"*.svg "$HOME/.local/share/drivesync/icons/"
install -m 644 "$ROOT_DIR/systemd/drive-syncd.service" "$HOME/.config/systemd/user/drive-syncd.service"
sed "s|%h|$HOME|g" "$ROOT_DIR/systemd/drive-sync-ui.desktop" > "$HOME/.config/autostart/drive-sync-ui.desktop"

echo "==> 5. Installazione plugin Dolphin in /usr/lib/qt6/plugins (richiede sudo)..."
sudo cmake --install "$DOLPHIN_BUILD_DIR"

echo "==> 6. Riavvio demone, tray icon e Dolphin..."
systemctl --user daemon-reload
systemctl --user enable --now drive-syncd.service
systemctl --user restart drive-syncd.service

pkill -x drive-sync-ui || true
nohup "$HOME/.local/bin/drive-sync-ui" >/dev/null 2>&1 &

pkill -x dolphin || true
nohup dolphin >/dev/null 2>nohup dolphin "$HOME/DriveSyncTest" >/dev/null 2>&1 &1 nohup dolphin "$HOME/DriveSyncTest" >/dev/null 2>&1 &

echo ""
echo "Tutto installato e riavviato con successo!"
