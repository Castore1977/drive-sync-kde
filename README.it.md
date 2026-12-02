# DriveSyncKDE — Client Google Drive ad Alte Prestazioni per KDE Plasma 6

> **[Read in English](README.md)** | **Piattaforma:** Linux — **Solo KDE Plasma 6** (Wayland & X11) | **Licenza:** GPL-3.0-or-later

**Download Diretti (Ultima Release):**
- **[Scarica Manuale Completo — Italiano (PDF)](https://github.com/Castore1977/drive-sync-kde/releases/latest/download/Manuale_IT.pdf)**
- **[Download Complete Manual — English (PDF)](https://github.com/Castore1977/drive-sync-kde/releases/latest/download/Manual_EN.pdf)**
- **[Scarica binario `drive-syncd` precompilato (Linux x86_64)](https://github.com/Castore1977/drive-sync-kde/releases/latest/download/drive-syncd-linux-x86_64)**
- **[Tutti i file della Release (`.tar.gz`, binario, PDF)](https://github.com/Castore1977/drive-sync-kde/releases/latest)**

---

> **Avviso di Compatibilità — Solo KDE Plasma 6:**
> Al momento **DriveSyncKDE è progettato, testato e perfettamente compatibile SOLO con Linux + KDE Plasma 6 (Wayland / X11) e Dolphin**.
> Sebbene il demone Rust sia indipendente dall'interfaccia grafica, l'icona di stato nella tray (`Qt6`), i badge di sincronizzazione in Dolphin (`KF6 KOverlayIconPlugin`) e l'integrazione desktop richiedono KDE Plasma 6. GNOME, altri ambienti desktop e Windows non sono ancora supportati.

---

## Cos'è DriveSyncKDE

**DriveSyncKDE** è un client open-source leggero per la sincronizzazione bidirezionale con Google Drive ispirato a Insync, scritto nativamente per **KDE Plasma 6** in **Rust + C++20/Qt6 + KDE Frameworks 6 (KF6)**:

| Componente | Stack Tecnologico | Ruolo |
| :--- | :--- | :--- |
| **`drive-syncd`** | Rust (`tokio`, `reqwest`, `rusqlite` WAL, `notify`, `zbus`) | Demone di sincronizzazione in background (~6 MB compilato release): sync bidirezionale (`inotify` + Google Drive Changes API), riconciliazione locale periodica, upload/download in streaming, 4 trasferimenti paralleli, gestione batteria UPower/PowerProfiles, server D-Bus (`org.drivesync.Daemon1`). |
| **`drive-sync-ui`** | C++20 / Qt6 (`Widgets`, `DBus`) | Icona nella barra di sistema e finestra di stato con coda trasferimenti in tempo reale, override manuale risparmio energetico (*Forza Attivo* / *Pausa*) e albero Selective Sync. |
| **`dolphin-drive-overlay`** | C++20 / KF6 (`KIO`, `KCoreAddons`) | Plugin nativo `KOverlayIconPlugin` per Dolphin che mostra i badge di stato (sincronizzato, in corso, in pausa, errore) su file e cartelle. |

### Punti di Forza
- **Gestione Energetica Intelligente:** Si mette automaticamente in pausa a batteria con profilo `power-saver`, riprende con `balanced`/`performance` o alimentazione AC, gestisce `PrepareForSleep` e offre l'override manuale dalla tray.
- **Trasferimenti Veloci a Basso Consumo RAM:** Upload `multipart` (1 richiesta) per file ≤ 2 MiB, upload `resumable` in streaming da disco O(1) RAM per file grandi, download bufferizzati 256 KiB e 4 trasferimenti simultanei.
- **Google Docs come Collegamenti `.desktop`:** Google Docs/Sheets/Slides vengono creati come collegamenti web `.desktop` (`Type=Link`), leggeri e sempre aggiornati.
- **Compatibile con migrazioni da Insync:** Ignora automaticamente i vecchi stub `.gdlink`/`.gdsheet`/`.gddoc` e include `drive-syncd cleanup-legacy-stubs`.

---

## Documentazione

Puoi leggere le guide qui su GitHub oppure scaricare i **Manuali PDF completi** dai link diretti in cima alla pagina:

- **Italiano:** [Guida all'Installazione](docs/it/installazione.md) · [Guida all'Uso](docs/it/guida-uso.md)
- **English:** [Installation Guide](docs/en/installation.md) · [User Guide](docs/en/user-guide.md)

---

## Avvio Rapido (Linux — KDE Plasma 6)

1. **Installa le dipendenze di compilazione** (esempio su **Arch / CachyOS**):
   ```bash
   sudo pacman -S --needed rust cmake gcc qt6-base qt6-tools kio extra-cmake-modules
   ```
2. **Clona, compila e installa tutti e 3 i componenti** (demone + UI Qt6 + plugin Dolphin):
   ```bash
   git clone https://github.com/Castore1977/drive-sync-kde.git
   cd drive-sync-kde
   ./install.sh
   ```
3. **Crea le tue credenziali OAuth Desktop su Google Cloud Console** (vedi la guida passo-passo in [Guida all'Installazione](docs/it/installazione.md)) e salva il file JSON in:
   ```text
   ~/.config/drivesync/credentials.json
   ```
   *(Vedi [credentials.example.json](credentials.example.json) per il formato atteso.)*
4. **Autenticati e avvia la sincronizzazione:**
   ```bash
   drive-syncd auth
   drive-syncd list-root
   drive-syncd sync-folder --folder "MiaCartella" --dest "$HOME/GoogleDrive"
   systemctl --user restart drive-syncd.service
   ```
