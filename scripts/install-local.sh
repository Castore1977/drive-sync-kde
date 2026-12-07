#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/drivesync-build"
export CARGO_TARGET_DIR="$BUILD_CACHE/cargo-target"
UI_BUILD_DIR="$BUILD_CACHE/ui-build"
DOLPHIN_BUILD_DIR="$BUILD_CACHE/dolphin-build"

mkdir -p "$BUILD_CACHE"

IS_GNOME=0
if [[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]]; then
    IS_GNOME=1
fi

echo "==> 1. Build drive-syncd (Rust release ottimizzato in $CARGO_TARGET_DIR)..."
cargo build --manifest-path "$ROOT_DIR/daemon/Cargo.toml" --release

HAS_QT_UI=0
if [[ "$IS_GNOME" -eq 0 ]] && command -v cmake >/dev/null 2>&1 && [[ -d /usr/lib/cmake/Qt6 ]]; then
    echo "==> 2. Build drive-sync-ui (Qt6 release in $UI_BUILD_DIR)..."
    cmake -S "$ROOT_DIR/ui" -B "$UI_BUILD_DIR" -DCMAKE_BUILD_TYPE=Release
    cmake --build "$UI_BUILD_DIR" -j"$(nproc)"
    HAS_QT_UI=1
else
    echo "==> 2. Build drive-sync-ui (Qt6) saltata (ambiente GNOME o Qt6 non presente)."
fi

echo "==> 3. Build dolphin-drive-overlay (KF6, se Dolphin/ECM sono presenti)..."
HAS_DOLPHIN_PLUGIN=0
if [[ "$IS_GNOME" -eq 0 ]] && command -v dolphin >/dev/null 2>&1 && [[ -d /usr/share/ECM/cmake ]]; then
    cmake -S "$ROOT_DIR/dolphin-plugin" -B "$DOLPHIN_BUILD_DIR" \
        -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_BUILD_TYPE=Release
    cmake --build "$DOLPHIN_BUILD_DIR" -j"$(nproc)"
    HAS_DOLPHIN_PLUGIN=1
else
    echo "    Dolphin o extra-cmake-modules non trovati (o ambiente GNOME): salto il plugin Dolphin."
fi

echo "==> 4. Installazione binari, UI GNOME, icone circolari, estensione Nautilus e unit systemd..."
mkdir -p "$HOME/.local/bin" \
         "$HOME/.local/share/applications" \
         "$HOME/.local/share/dbus-1/services" \
         "$HOME/.local/share/drivesync/icons" \
         "$HOME/.local/share/drivesync/ui-gnome/drivesync_gnome" \
         "$HOME/.local/share/icons/hicolor/scalable/emblems" \
         "$HOME/.local/share/nautilus-python/extensions" \
         "$HOME/.config/systemd/user" \
         "$HOME/.config/autostart"

install -m 755 "$CARGO_TARGET_DIR/release/drive-syncd" "$HOME/.local/bin/drive-syncd"
if [[ "$HAS_QT_UI" -eq 1 ]]; then
    install -m 755 "$UI_BUILD_DIR/drive-sync-ui" "$HOME/.local/bin/drive-sync-ui"
fi

# Installa sempre la UI nativa GNOME (GTK4/Libadwaita)
install -m 755 "$ROOT_DIR/ui-gnome/drivesync-gnome" "$HOME/.local/bin/drivesync-gnome"
install -m 644 "$ROOT_DIR/ui-gnome/drivesync_gnome/"*.py \
    "$HOME/.local/share/drivesync/ui-gnome/drivesync_gnome/"
sed "s|%h|$HOME|g" "$ROOT_DIR/ui-gnome/drivesync-gnome.desktop" > "$HOME/.local/share/applications/drivesync-gnome.desktop"

install -m 644 "$ROOT_DIR/dolphin-plugin/icons/"*.svg "$HOME/.local/share/drivesync/icons/"
install -m 644 "$ROOT_DIR/dolphin-plugin/icons/"*.svg "$HOME/.local/share/icons/hicolor/scalable/emblems/"
install -m 644 "$ROOT_DIR/nautilus-plugin/drivesync_nautilus.py" \
    "$HOME/.local/share/nautilus-python/extensions/drivesync_nautilus.py"
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi
install -m 644 "$ROOT_DIR/systemd/drive-syncd.service" "$HOME/.config/systemd/user/drive-syncd.service"
sed "s|%h|$HOME|g" "$ROOT_DIR/systemd/org.drivesync.Daemon1.service" > "$HOME/.local/share/dbus-1/services/org.drivesync.Daemon1.service"

if [[ "$IS_GNOME" -eq 1 ]]; then
    rm -f "$HOME/.config/autostart/drive-sync-ui.desktop"
    sed "s|%h|$HOME|g" "$ROOT_DIR/ui-gnome/drivesync-gnome-autostart.desktop" > "$HOME/.config/autostart/drivesync-gnome.desktop"
else
    rm -f "$HOME/.config/autostart/drivesync-gnome.desktop"
    sed "s|%h|$HOME|g" "$ROOT_DIR/systemd/drive-sync-ui.desktop" > "$HOME/.config/autostart/drive-sync-ui.desktop"
fi

if [[ "$HAS_DOLPHIN_PLUGIN" -eq 1 ]]; then
    echo "==> 5. Installazione plugin Dolphin in /usr/lib/qt6/plugins (richiede sudo)..."
    sudo cmake --install "$DOLPHIN_BUILD_DIR"
else
    echo "==> 5. Plugin Dolphin saltato (non necessario su GNOME)."
fi

echo "==> 6. Riavvio demone, tray icon e file manager attivi..."
systemctl --user daemon-reload
systemctl --user reenable drive-syncd.service
systemctl --user restart drive-syncd.service

pkill -x drive-sync-ui || true
pkill -f "drivesync-gnome" || true
if [[ "$IS_GNOME" -eq 1 ]]; then
    nohup "$HOME/.local/bin/drivesync-gnome" --background >/dev/null 2>&1 &
elif [[ -x "$HOME/.local/bin/drive-sync-ui" ]]; then
    nohup "$HOME/.local/bin/drive-sync-ui" >/dev/null 2>&1 &
fi

if pgrep -x dolphin >/dev/null 2>&1; then
    pkill -x dolphin || true
    nohup dolphin >/dev/null 2>&1 &
fi

if pgrep -x nautilus >/dev/null 2>&1; then
    nautilus -q || true
fi

echo ""
echo "Tutto installato e riavviato con successo!"
if command -v nautilus >/dev/null 2>&1; then
    echo "Nota GNOME: assicurati di avere installato 'nautilus-python' (Arch/Fedora) / 'python3-nautilus' (Debian/Ubuntu)."
fi
