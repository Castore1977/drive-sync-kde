# Guida all'Installazione (Linux — Solo KDE Plasma 6)

Questa guida spiega come installare le dipendenze, compilare **DriveSyncKDE** (`drive-syncd`, `drive-sync-ui` e `dolphin-drive-overlay`), creare le tue credenziali OAuth su Google Cloud e verificare il funzionamento su **KDE Plasma 6**.

> **Avviso Importante di Compatibilità:**
> **Al momento DriveSyncKDE è progettato, testato e perfettamente compatibile SOLO con Linux + KDE Plasma 6 (Wayland o X11) e Dolphin.**
> Altri ambienti desktop (GNOME, XFCE, Hyprland, ecc.) e Windows **non sono ancora supportati**, poiché la tray UI (`Qt6`), i badge in Dolphin (`KF6 KOverlayIconPlugin`) e l'integrazione desktop si basano nativamente su KDE Plasma 6.

---

## 1. Installare le Dipendenze di Compilazione

### Arch Linux / CachyOS / EndeavourOS (Target Principale Consigliato)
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

## 2. Clona, Compila e Installa

Tutti i file temporanei di compilazione vengono salvati fuori dal repository in `~/.cache/drivesync-build/`.

```bash
git clone https://github.com/Castore1977/drive-sync-kde.git
cd drive-sync-kde
./install.sh
```

> **Nota:** `install.sh` compila il demone Rust (`drive-syncd`), l'interfaccia Qt6 (`drive-sync-ui`) e il plugin KF6 per Dolphin (`dolphin-drive-overlay`). La password `sudo` viene richiesta **solo** all'ultimo passaggio per installare il plugin di Dolphin in `/usr/lib/qt6/plugins/kf6/overlayicon/`.

### Dove vengono installati i file

| Componente | Percorso |
| :--- | :--- |
| Demone Rust di sincronizzazione | `~/.local/bin/drive-syncd` |
| Interfaccia Tray Qt6 | `~/.local/bin/drive-sync-ui` |
| Icone circolari di stato | `~/.local/share/drivesync/icons/` |
| Servizio utente systemd | `~/.config/systemd/user/drive-syncd.service` |
| Avvio automatico KDE | `~/.config/autostart/drive-sync-ui.desktop` |
| Plugin Overlay Dolphin | `/usr/lib/qt6/plugins/kf6/overlayicon/dolphin-drive-overlay.so` |

---

## 3. Creare le Credenziali OAuth su Google Cloud Console

Trattandosi di un client open-source autonomo, ogni utente genera gratuitamente il proprio ID client OAuth Desktop su Google Cloud (le credenziali restano esclusivamente sul tuo PC):

1. Apri [Google Cloud Console](https://console.cloud.google.com/) e crea un nuovo progetto (es. `DriveSyncKDE`).
2. Vai su **API e servizi → Libreria**, cerca **Google Drive API** e clicca **Abilita**.
3. Vai su **API e servizi → Schermata consenso OAuth** (*Google Auth platform*):
   - Scegli tipo utente **Esterno** (*External*).
   - Inserisci un nome app (es. `DriveSyncKDE`) e la tua email.
   - In **Utenti di test** (*Test users*) aggiungi **la tua email Gmail**.
   - In **Ambiti** (*Scopes*) aggiungi:
     - `https://www.googleapis.com/auth/drive`
     - `https://www.googleapis.com/auth/userinfo.email`
4. Vai su **API e servizi → Credenziali → Crea credenziali → ID client OAuth → App desktop**.
5. Scarica il file JSON e salvalo in:
   ```bash
   mkdir -p ~/.config/drivesync
   mv ~/Downloads/client_secret_*.json ~/.config/drivesync/credentials.json
   chmod 600 ~/.config/drivesync/credentials.json
   ```
   *(Puoi consultare `credentials.example.json` nel repository per verificare il formato atteso.)*

---

## 4. Primo Accesso e Sincronizzazione Iniziale

Assicurati che `~/.local/bin` sia nel tuo `$PATH`, poi esegui:

```bash
# 1. Effettua il login Google nel browser
drive-syncd auth

# 2. Elenca le cartelle nella root del tuo Google Drive
drive-syncd list-root

# 3. Esegui la prima sincronizzazione (consigliato testare prima su una singola cartella!)
drive-syncd sync-folder --folder "MiaCartella" --dest "$HOME/GoogleDrive"

# 4. Riavvia il demone in background per attivare subito la sincronizzazione continua
systemctl --user restart drive-syncd.service
```

---

## 5. Verifica dell'Installazione

```bash
# Controlla lo stato del servizio systemd
systemctl --user status drive-syncd.service

# Interroga lo stato in tempo reale via D-Bus
gdbus call --session \
  --dest org.drivesync.Daemon1 \
  --object-path /org/drivesync/Daemon1 \
  --method org.drivesync.Daemon1.GetStatus
```

Dovresti vedere `'active'`, la tua email, il percorso della cartella sincronizzata e il profilo energetico attuale.

---

## 6. Aggiornamento e Disinstallazione

### Aggiornamento
```bash
cd drive-sync-kde
git pull
./install.sh
```

### Disinstallazione
```bash
./uninstall.sh
```

> `uninstall.sh` ferma il demone e rimuove binari, icone, servizio systemd e plugin Dolphin, **senza toccare i tuoi file sincronizzati né `~/.config/drivesync/`**.
