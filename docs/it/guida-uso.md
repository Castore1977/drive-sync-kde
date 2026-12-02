# Guida all'Uso (Linux — KDE Plasma 6)

Questo manuale illustra l'utilizzo quotidiano di **DriveSyncKDE**: icona nella tray Qt6, badge in Dolphin, gestione automatica della batteria, comandi da terminale e risoluzione dei problemi.

> **Promemoria Compatibilità:** L'integrazione desktop completa (tray Qt6, badge overlay in Dolphin, gestione energetica KDE) è supportata **solo su KDE Plasma 6**.

---

## 1. Icona nella Barra di Sistema e Finestra di Stato (`drive-sync-ui`)

Dopo l'installazione, `drive-sync-ui` si avvia automaticamente all'accesso in KDE Plasma (`~/.config/autostart/drive-sync-ui.desktop`).

Dalla tray e dalla finestra principale puoi:
- Vedere lo stato del demone in tempo reale (**Attivo**, **In sincronizzazione**, **In pausa**, **Errore**).
- Controllare la **Coda Trasferimenti** (sia download sia upload locali in coda verso Google Drive).
- Gestire le cartelle di **Selective Sync**.
- Cambiare la modalità di **Gestione Energetica**:
  - **Auto** *(predefinito)*: segue automaticamente batteria e profili energetici di KDE.
  - **Forza Attivo**: continua a sincronizzare anche a batteria in modalità `power-saver`.
  - **Pausa**: mette manualmente in pausa tutta la sincronizzazione.

---

## 2. Badge di Stato in Dolphin

Il plugin KF6 `dolphin-drive-overlay` dialoga con `drive-syncd` tramite D-Bus (`org.drivesync.Daemon1`) mostrando badge circolari direttamente su file e cartelle sincronizzati:

| Badge | Significato |
| :--- | :--- |
| Spunta verde (`drivesync-synced.svg`) | File o cartella allineato con Google Drive |
| Frecce blu (`drivesync-syncing.svg`) | Upload o download in corso |
| Pausa grigia (`drivesync-paused.svg`) | Sincronizzazione in pausa (manuale o risparmio energetico) |
| Allerta rossa (`drivesync-error.svg`) | Errore di sincronizzazione — verifica i log con `journalctl --user -u drive-syncd.service` |

> **Suggerimento:** Se i badge non compaiono subito dopo la prima installazione, riavvia Dolphin (`pkill -x dolphin && dolphin &`).

---

## 3. Gestione Energetica Automatica

DriveSyncKDE monitora **UPower**, **PowerProfilesDaemon** e **systemd-logind** via D-Bus:
- **Con alimentazione AC:** Sempre attivo (salvo pausa manuale).
- **A batteria + profilo `power-saver`:** Mette in pausa la sincronizzazione per risparmiare batteria.
- **A batteria + profilo `balanced` o `performance`:** Riprende automaticamente la sincronizzazione.
- **Sospensione (`PrepareForSleep`):** Sospende in modo pulito prima dello standby e riprende al risveglio.

---

## 4. Google Docs, Fogli e Presentazioni

I documenti nativi Google Workspace (`application/vnd.google-apps.*`) non vengono convertiti in copie binarie statiche: DriveSyncKDE crea leggeri collegamenti Linux **`.desktop`** (`Type=Link`) che, cliccati da Dolphin, aprono subito il documento vivo nel browser.

---

## 5. Riferimento Comandi CLI (`drive-syncd`)

| Comando | Descrizione |
| :--- | :--- |
| `drive-syncd auth` | Esegue il login OAuth2 nel browser e verifica l'account Google |
| `drive-syncd list-root` | Elenca le cartelle nella root del tuo Google Drive |
| `drive-syncd sync-folder --folder "<Nome>" --dest "<Percorso>"` | Esegue la sincronizzazione iniziale di una cartella Drive in locale |
| `drive-syncd sync-path --path "<percorso/relativo>"` | Riallinea live una sottocartella specifica con Google Drive |
| `drive-syncd cleanup-legacy-stubs` | Sposta nel Cestino di Drive eventuali vecchi stub Insync (`.gdlink`, `.gdsheet`, `.gddoc`, `.gdslides`, ecc.) caricati per errore |
| `drive-syncd daemon [--folder "<Nome>"] [--dest "<Percorso>"]` | Avvia il demone continuo (gestito automaticamente da `systemd`) |

### Comandi Utili di Monitoraggio

```bash
# Segui i log del demone in tempo reale
journalctl --user -u drive-syncd.service -f

# Verifica stato e coda pendente via D-Bus
gdbus call --session --dest org.drivesync.Daemon1 --object-path /org/drivesync/Daemon1 --method org.drivesync.Daemon1.GetStatus
gdbus call --session --dest org.drivesync.Daemon1 --object-path /org/drivesync/Daemon1 --method org.drivesync.Daemon1.GetPendingQueue
```

---

## 6. Migrazione dal Client Insync Commerciale

Se punti DriveSyncKDE su una cartella locale esistente che contiene `/Insync/` nel percorso:
1. **Chiudi e disabilita prima il client Insync ufficiale** (`systemctl --user disable --now insync.service`) per evitare che due demoni scrivano contemporaneamente nella stessa cartella.
2. DriveSyncKDE ignora automaticamente i vecchi file stub `.gdlink`, `.gdsheet`, `.gddoc`, `.gdslides`, `.gddraw`, `.gdform` e `.gdscript`.
3. Se qualche stub era stato caricato in precedenza su Drive, puoi rimuoverlo con `drive-syncd cleanup-legacy-stubs`.

---

## 7. Risoluzione dei Problemi

| Problema | Soluzione |
| :--- | :--- |
| **Google blocca l'accesso OAuth ("Accesso bloccato")** | Verifica di aver aggiunto la tua Gmail tra gli **Utenti di test** (*Test users*) nella schermata consenso OAuth di Google Cloud Console. |
| **Il demone è attivo ma non sincronizza** | Controlla lo stato dalla tray o via `GetStatus` D-Bus: potresti essere a batteria in profilo `power-saver` oppure in pausa manuale. |
| **Una cartella modificata da un altro PC non risulta aggiornata** | Esegui `drive-syncd sync-path --path "Percorso/Relativo/Cartella"` per forzare il riallineamento immediato con Google Drive. |
| **Dolphin non mostra i badge di sincronizzazione** | Verifica che esista `/usr/lib/qt6/plugins/kf6/overlayicon/dolphin-drive-overlay.so` e riavvia Dolphin. Ricorda: i badge funzionano **solo in KDE Dolphin**. |
