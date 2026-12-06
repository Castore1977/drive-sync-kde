# Istruzioni — Aggiornamento DriveSyncKDE (PC Fisso e Portatile)

Questo documento guida l'aggiornamento di `drive-syncd` e `drive-sync-ui` su qualsiasi macchina (PC fisso o portatile) dopo gli aggiornamenti pubblicati su GitHub (`Castore1977/drive-sync-kde`).

---

## Novità dell'aggiornamento corrente (Dicembre 2026)

1. **Riautenticazione Google OAuth2 dalla UI (`daemon/src/auth.rs`, `daemon/src/dbus_server.rs`, `ui/src/MainWindow.*`, `ui/src/DaemonClient.*`):**
   - Nuova chiamata D-Bus `StartAuth` che restituisce l'URL OAuth alla UI Qt6 (evita il fallimento di `xdg-open` dal servizio systemd).
   - Pulsante **"Accedi con Google"** e voce di menu nella tray icon (**"Riautentica Google (Browser)..."**).
   - Verifica esplicita dello scope `https://www.googleapis.com/auth/drive` nella callback OAuth e nello scambio token.
2. **Ripresa immediata degli upload dopo il login (`daemon/src/sync_engine.rs`):**
   - Al termine della riautenticazione, `sync_wake` esegue subito sia `poll_remote_changes()` sia `scan_local_changes()`.
   - I file rimasti in stato `error` vengono ritentati immediatamente senza attendere il ciclo di riconciliazione di 180 secondi.
3. **Gestione uniforme errori 401/403 (`daemon/src/drive.rs`, `daemon/src/sync_engine.rs`):**
   - `handle_api_auth_error()` è ora chiamato su tutte le chiamate API Drive (upload multipart/resumable, download, creazione cartelle, cestino, metadata e lista modifiche).
   - Se un upload o download rileva un token revocato o permessi insufficienti, il demone notifica subito `needs_auth` alla UI.
4. **Ottimizzazioni precedenti incluse:**
   - Auto-inizializzazione di `email` e `changes_page_token` in `~/.local/share/drivesync/state.db`.
   - Riconciliazione locale bidirezionale con esclusione stub legacy Insync (`.gdlink`, `.gdsheet`, `.gddoc`, ecc.).
   - `[profile.release]` ottimizzato (~6 MB), build cache esterna in `~/.cache/drivesync-build/`, upload multipart ≤ 2 MiB e streaming resumable O(1) RAM > 2 MiB.

---

## Procedura di aggiornamento sul PC Fisso (o Portatile)

### 1. Aggiorna i sorgenti
Dalla cartella del progetto (`.../Google Drive/Antigravity/Insync` oppure dal clone Git):
- Se usi Git:
  ```bash
  git pull --ff-only origin main
  ```
- Se aggiorni tramite la cartella sincronizzata su Google Drive, verifica che siano aggiornati i file in `daemon/src/` (`auth.rs`, `dbus_server.rs`, `drive.rs`, `main.rs`, `sync_engine.rs`) e `ui/src/` (`DaemonClient.*`, `MainWindow.*`).

---

### 2. Compila e reinstalla demone e UI

#### Opzione A — Installazione completa (demone + UI Qt6 + plugin Dolphin)
Richiede `sudo` solo per il plugin Dolphin:
```bash
./scripts/install-local.sh
```

#### Opzione B — Solo demone e UI Qt6 (senza `sudo`, se il plugin Dolphin è già installato)
```bash
export BUILD_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/drivesync-build"
export CARGO_TARGET_DIR="$BUILD_CACHE/cargo-target"
UI_BUILD_DIR="$BUILD_CACHE/ui-build"

rm -rf daemon/target ui/build dolphin-plugin/build

cargo test --manifest-path daemon/Cargo.toml
cargo build --manifest-path daemon/Cargo.toml --release

cmake -S ui -B "$UI_BUILD_DIR" -DCMAKE_BUILD_TYPE=Release
cmake --build "$UI_BUILD_DIR" -j"$(nproc)"

systemctl --user stop drive-syncd.service
install -m 755 "$CARGO_TARGET_DIR/release/drive-syncd" "$HOME/.local/bin/drive-syncd"
install -m 755 "$UI_BUILD_DIR/drive-sync-ui" "$HOME/.local/bin/drive-sync-ui"

systemctl --user daemon-reload
systemctl --user start drive-syncd.service

pkill -x drive-sync-ui || true
nohup "$HOME/.local/bin/drive-sync-ui" >/dev/null 2>&1 &
```

---

### 3. Riautenticazione una tantum (app OAuth pubblicata in produzione)
Poiché l'app Google Cloud OAuth è stata pubblicata in stato **In produzione**, i vecchi `refresh_token` emessi in modalità Testing continuano a scadere dopo 7 giorni finché non vengono rigenerati.

Su ogni PC (incluso il PC fisso):
1. Apri il menu della tray icon di **DriveSyncKDE** e clicca **"Riautentica Google (Browser)..."** (oppure clicca **"Accedi con Google"** se compare lo stato `NEEDS_AUTH`).
2. Nel browser accedi con l'account Google e **spunta la casella di accesso a Google Drive**.
3. Al termine, il demone salva il nuovo `~/.config/drivesync/token.json` e avvia subito sia il sync remoto sia la riconciliazione locale.

---

### 4. Verifica finale
Attendi 3 secondi e controlla stato, token e coda:
```bash
systemctl --user status drive-syncd.service --no-pager | grep -E "Active:|Memory:|CPU:"
journalctl --user -u drive-syncd.service -n 20 --no-pager
busctl --user call org.drivesync.Daemon1 /org/drivesync/Daemon1 org.drivesync.Daemon1 GetStatus
```
Conferma che:
- lo stato D-Bus sia `"active"` (non `"needs_auth"`),
- `~/.config/drivesync/token.json` sia aggiornato alla data corrente e contenga `refresh_token`,
- la cartella `Antigravity/Insync` non contenga cartelle `target/` o `build/`.

---

### 5. Solo se `changes_page_token` era mancante/NULL
Se una macchina non riceveva modifiche remote prima dell'aggiornamento, verifica `state.db` e riallinea le cartelle modificate:
```bash
sqlite3 -header -column ~/.local/share/drivesync/state.db "SELECT id, email, root_drive_id, changes_page_token FROM account;"
"$HOME/.local/bin/drive-syncd" sync-path --path "Antigravity/Insync"
"$HOME/.local/bin/drive-syncd" cleanup-legacy-stubs
```
