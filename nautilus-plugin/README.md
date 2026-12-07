# DriveSync — Estensione GNOME Files (Nautilus)

Estensione `nautilus-python` (API Nautilus 4.0 / GNOME 43+) che mostra i badge di stato di **DriveSync** (`synced`, `syncing`, `error`, `paused`) sui file e sulle cartelle sincronizzate tramite il servizio D-Bus `org.drivesync.Daemon1`.

## Prerequisiti su GNOME

Installa il bridge Python per Nautilus in base alla distribuzione:

- **Arch Linux / CachyOS**:
  ```bash
  sudo pacman -S --needed nautilus-python
  ```
- **Debian / Ubuntu**:
  ```bash
  sudo apt install python3-nautilus
  ```
- **Fedora**:
  ```bash
  sudo dnf install nautilus-python
  ```

## Installazione

Lo script `./scripts/install-local.sh` installa automaticamente:
- l'estensione in `~/.local/share/nautilus-python/extensions/drivesync_nautilus.py` (senza `sudo`);
- le 4 icone SVG degli emblemi in `~/.local/share/icons/hicolor/scalable/emblems/` (aggiornando la cache del tema icone).

In alternativa, puoi installare solo l'estensione Nautilus manualmente:

```bash
mkdir -p ~/.local/share/nautilus-python/extensions \
         ~/.local/share/icons/hicolor/scalable/emblems

install -m 644 nautilus-plugin/drivesync_nautilus.py \
    ~/.local/share/nautilus-python/extensions/drivesync_nautilus.py
install -m 644 dolphin-plugin/icons/*.svg \
    ~/.local/share/icons/hicolor/scalable/emblems/

gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor 2>/dev/null || true
nautilus -q
```

## Debug su GNOME

Per verificare il caricamento dell'estensione da terminale:

```bash
nautilus -q
NAUTILUS_PYTHON_DEBUG=misc nautilus
```
