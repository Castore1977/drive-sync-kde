#include "MainWindow.h"
#include <QAction>
#include <QApplication>
#include <QDateTime>
#include <QDesktopServices>
#include <QDir>
#include <QFileDialog>
#include <QFileInfo>
#include <QGroupBox>
#include <QHBoxLayout>
#include <QHeaderView>
#include <QIcon>
#include <QMenu>
#include <QMessageBox>
#include <QPainter>
#include <QPixmap>
#include <QProcess>
#include <QPushButton>
#include <QTabWidget>
#include <QTimer>
#include <QUrl>
#include <QVBoxLayout>

namespace {
QString formatBytes(quint64 bytes)
{
    if (bytes == 0) return "-";
    static const char* units[] = {"B", "KB", "MB", "GB", "TB"};
    double val = static_cast<double>(bytes);
    int u = 0;
    while (val >= 1024.0 && u < 4) {
        val /= 1024.0;
        ++u;
    }
    return (u == 0) ? QString("%1 B").arg(bytes) : QString("%1 %2").arg(val, 0, 'f', 1).arg(units[u]);
}

QString formatDirection(const QString& dir)
{
    if (dir == "up") return "↑ Upload";
    if (dir == "down") return "↓ Download";
    if (dir == "delete_remote") return "🗑 Cestino Drive";
    if (dir == "delete_local") return "🗑 Rimosso locale";
    if (dir == "conflict") return "⚠ Conflitto";
    if (dir == "sync") return "↻ Sync";
    return dir;
}

QString formatTimestamp(qint64 unixSecs)
{
    if (unixSecs <= 0) return "-";
    QDateTime dt = QDateTime::fromSecsSinceEpoch(unixSecs).toLocalTime();
    if (dt.date() == QDate::currentDate()) {
        return dt.toString("HH:mm:ss");
    }
    return dt.toString("dd/MM HH:mm");
}
} // namespace

MainWindow::MainWindow(DaemonClient* client, QWidget* parent)
    : QMainWindow(parent)
    , m_client(client)
{
    setWindowTitle("DriveSyncKDE — Stato Sincronizzazione");
    resize(900, 600);

    auto* tabs = new QTabWidget(this);
    setCentralWidget(tabs);

    // Tab 1: Attività & Coda File
    auto* queueTab = new QWidget(this);
    auto* queueLayout = new QVBoxLayout(queueTab);

    auto* headerBox = new QHBoxLayout();
    m_statusLabel = new QLabel("Stato: ...", this);
    m_statusLabel->setStyleSheet("font-weight: bold; font-size: 14px;");
    m_accountLabel = new QLabel("Account: ...", this);
    m_reauthBtn = new QPushButton("Accedi con Google", this);
    m_reauthBtn->setStyleSheet("background-color: #d35400; color: white; font-weight: bold; padding: 5px 10px;");
    m_reauthBtn->setVisible(false);
    connect(m_reauthBtn, &QPushButton::clicked, this, &MainWindow::startGoogleAuth);

    auto* openBtn = new QPushButton("Apri cartella", this);
    auto* refreshBtn = new QPushButton("Aggiorna", this);
    connect(openBtn, &QPushButton::clicked, this, &MainWindow::openSyncFolder);
    connect(refreshBtn, &QPushButton::clicked, this, &MainWindow::refreshAll);

    headerBox->addWidget(m_statusLabel);
    headerBox->addStretch();
    headerBox->addWidget(m_accountLabel);
    headerBox->addWidget(m_reauthBtn);
    headerBox->addWidget(openBtn);
    headerBox->addWidget(refreshBtn);
    queueLayout->addLayout(headerBox);

    // Sezione Coda in corso (compatta quando vuota)
    auto* queueGroup = new QGroupBox("Coda in corso", this);
    auto* queueGroupLayout = new QVBoxLayout(queueGroup);
    m_queueEmptyLabel = new QLabel("✓ Nessun file in coda — tutto aggiornato", queueGroup);
    m_queueEmptyLabel->setStyleSheet("color: #27ae60; padding: 2px 4px;");
    queueGroupLayout->addWidget(m_queueEmptyLabel);

    m_queueTable = new QTableWidget(0, 5, queueGroup);
    m_queueTable->setHorizontalHeaderLabels({"File", "Direzione", "Stato", "Dimensione", "Errore"});
    m_queueTable->horizontalHeader()->setSectionResizeMode(0, QHeaderView::Stretch);
    m_queueTable->setEditTriggers(QAbstractItemView::NoEditTriggers);
    m_queueTable->setSelectionBehavior(QAbstractItemView::SelectRows);
    m_queueTable->setMaximumHeight(180);
    m_queueTable->setVisible(false);
    queueGroupLayout->addWidget(m_queueTable);
    queueLayout->addWidget(queueGroup);

    // Sezione Cronologia Sincronizzazioni Recenti
    auto* activityGroup = new QGroupBox("File sincronizzati di recente (verifica)", this);
    auto* activityLayout = new QVBoxLayout(activityGroup);

    auto* filterBar = new QHBoxLayout();
    filterBar->addWidget(new QLabel("Periodo:", activityGroup));
    m_timeFilterCombo = new QComboBox(activityGroup);
    m_timeFilterCombo->addItem("Ultime 2 ore", 7200);
    m_timeFilterCombo->addItem("Ultime 24 ore", 86400);
    m_timeFilterCombo->addItem("Ultimi 7 giorni", 604800);
    m_timeFilterCombo->addItem("Tutti i recenti (max 500)", 0);
    filterBar->addWidget(m_timeFilterCombo);

    filterBar->addSpacing(12);
    filterBar->addWidget(new QLabel("Filtro:", activityGroup));
    m_dirFilterCombo = new QComboBox(activityGroup);
    m_dirFilterCombo->addItem("Tutte le azioni", "all");
    m_dirFilterCombo->addItem("↑ Solo Upload", "up");
    m_dirFilterCombo->addItem("↓ Solo Download", "down");
    m_dirFilterCombo->addItem("🗑 Eliminazioni & Conflitti", "special");
    m_dirFilterCombo->addItem("⚠ Solo Errori", "error");
    filterBar->addWidget(m_dirFilterCombo);

    filterBar->addStretch();
    m_activitySummaryLabel = new QLabel("", activityGroup);
    m_activitySummaryLabel->setStyleSheet("color: #666;");
    filterBar->addWidget(m_activitySummaryLabel);
    activityLayout->addLayout(filterBar);

    connect(m_timeFilterCombo, QOverload<int>::of(&QComboBox::currentIndexChanged),
            this, &MainWindow::refreshActivity);
    connect(m_dirFilterCombo, QOverload<int>::of(&QComboBox::currentIndexChanged),
            this, &MainWindow::refreshActivity);

    m_activityTable = new QTableWidget(0, 6, activityGroup);
    m_activityTable->setHorizontalHeaderLabels({"Ora", "Azione", "File", "Dimensione", "Esito", "Dettaglio"});
    m_activityTable->horizontalHeader()->setSectionResizeMode(0, QHeaderView::ResizeToContents);
    m_activityTable->horizontalHeader()->setSectionResizeMode(1, QHeaderView::ResizeToContents);
    m_activityTable->horizontalHeader()->setSectionResizeMode(2, QHeaderView::Stretch);
    m_activityTable->horizontalHeader()->setSectionResizeMode(3, QHeaderView::ResizeToContents);
    m_activityTable->horizontalHeader()->setSectionResizeMode(4, QHeaderView::ResizeToContents);
    m_activityTable->horizontalHeader()->setSectionResizeMode(5, QHeaderView::Interactive);
    m_activityTable->setEditTriggers(QAbstractItemView::NoEditTriggers);
    m_activityTable->setSelectionBehavior(QAbstractItemView::SelectRows);
    m_activityTable->setAlternatingRowColors(true);
    connect(m_activityTable, &QTableWidget::cellDoubleClicked,
            this, &MainWindow::onActivityDoubleClicked);
    activityLayout->addWidget(m_activityTable);

    queueLayout->addWidget(activityGroup, 1);
    tabs->addTab(queueTab, "Attività & Coda");

    // Tab 2: Cartelle (Selective Sync)
    auto* folderTab = new QWidget(this);
    auto* folderLayout = new QVBoxLayout(folderTab);
    auto* loadFoldersBtn = new QPushButton("Carica cartelle da Google Drive", this);
    connect(loadFoldersBtn, &QPushButton::clicked, this, &MainWindow::loadRemoteFolders);

    m_folderTree = new QTreeWidget(this);
    m_folderTree->setHeaderLabel("Cartelle su Google Drive");
    connect(m_folderTree, &QTreeWidget::itemExpanded, this, &MainWindow::onFolderItemExpanded);
    connect(m_folderTree, &QTreeWidget::itemChanged, this, &MainWindow::onFolderItemChanged);

    folderLayout->addWidget(loadFoldersBtn);
    folderLayout->addWidget(m_folderTree);
    tabs->addTab(folderTab, "Selective Sync");

    // Tab 3: Cartella Locale & Energia
    auto* powerTab = new QWidget(this);
    auto* powerLayout = new QVBoxLayout(powerTab);

    auto* folderGroup = new QGroupBox("Cartella Locale di Sincronizzazione", this);
    auto* fgLayout = new QHBoxLayout(folderGroup);
    m_syncRootLabel = new QLabel("...", folderGroup);
    m_syncRootLabel->setTextInteractionFlags(Qt::TextSelectableByMouse);
    auto* changeFolderBtn = new QPushButton("Cambia cartella...", folderGroup);
    connect(changeFolderBtn, &QPushButton::clicked, this, &MainWindow::chooseSyncFolder);
    fgLayout->addWidget(m_syncRootLabel, 1);
    fgLayout->addWidget(changeFolderBtn);
    powerLayout->addWidget(folderGroup);

    m_powerInfoLabel = new QLabel("Rilevamento batteria/profilo...", this);
    powerLayout->addWidget(m_powerInfoLabel);

    auto* group = new QGroupBox("Modalità Sincronizzazione & Risparmio Energetico", this);
    auto* gLayout = new QVBoxLayout(group);
    m_radioAuto = new QRadioButton("Auto (pausa a batteria in Power Saver, attiva su Balanced/Performance o AC)", group);
    m_radioForce = new QRadioButton("Forza Attivo (sincronizza anche a batteria in Power Saver)", group);
    m_radioPause = new QRadioButton("Pausa Manuale", group);

    connect(m_radioAuto, &QRadioButton::clicked, [this]() { m_client->setPowerOverride("auto"); refreshAll(); });
    connect(m_radioForce, &QRadioButton::clicked, [this]() { m_client->setPowerOverride("force"); refreshAll(); });
    connect(m_radioPause, &QRadioButton::clicked, [this]() { m_client->setPowerOverride("pause"); refreshAll(); });

    gLayout->addWidget(m_radioAuto);
    gLayout->addWidget(m_radioForce);
    gLayout->addWidget(m_radioPause);
    powerLayout->addWidget(group);
    powerLayout->addStretch();
    tabs->addTab(powerTab, "Cartella & Energia");

    setupTray();

    connect(m_client, &DaemonClient::queueUpdated, this, &MainWindow::refreshAll);
    connect(m_client, &DaemonClient::globalStateChanged, this, &MainWindow::refreshAll);

    auto* timer = new QTimer(this);
    connect(timer, &QTimer::timeout, this, &MainWindow::refreshAll);
    timer->start(4000);

    refreshAll();
}

void MainWindow::setupTray()
{
    m_tray = new QSystemTrayIcon(QIcon::fromTheme("folder-cloud", QIcon::fromTheme("folder-sync")), this);
    auto* menu = new QMenu(this);

    m_trayStatusAction = menu->addAction("DriveSyncKDE: Avvio...");
    m_trayStatusAction->setEnabled(false);

    m_trayReauthAction = menu->addAction("Riautentica Google (Browser)...");
    connect(m_trayReauthAction, &QAction::triggered, this, &MainWindow::startGoogleAuth);
    menu->addSeparator();

    auto* showAct = menu->addAction("Mostra Coda e Impostazioni");
    connect(showAct, &QAction::triggered, [this]() { show(); raise(); activateWindow(); });

    auto* openDirAct = menu->addAction("Apri cartella in Dolphin");
    connect(openDirAct, &QAction::triggered, this, &MainWindow::openSyncFolder);

    auto* powerMenu = menu->addMenu("Energia & Sync");
    connect(powerMenu->addAction("Auto (Power-Aware)"), &QAction::triggered, [this]() {
        m_client->setPowerOverride("auto"); refreshAll();
    });
    connect(powerMenu->addAction("Forza Attivo"), &QAction::triggered, [this]() {
        m_client->setPowerOverride("force"); refreshAll();
    });
    connect(powerMenu->addAction("Pausa"), &QAction::triggered, [this]() {
        m_client->setPowerOverride("pause"); refreshAll();
    });

    menu->addSeparator();
    connect(menu->addAction("Esci"), &QAction::triggered, qApp, &QApplication::quit);

    m_tray->setContextMenu(menu);
    connect(m_tray, &QSystemTrayIcon::activated, this, &MainWindow::onTrayActivated);
    connect(m_tray, &QSystemTrayIcon::messageClicked, this, &MainWindow::startGoogleAuth);
    m_tray->show();
}

void MainWindow::onTrayActivated(QSystemTrayIcon::ActivationReason reason)
{
    if (reason == QSystemTrayIcon::Trigger) {
        if (isVisible()) hide();
        else { show(); raise(); activateWindow(); }
    }
}

void MainWindow::openSyncFolder()
{
    if (!m_syncRoot.isEmpty()) {
        QDesktopServices::openUrl(QUrl::fromLocalFile(m_syncRoot));
    }
}

void MainWindow::startGoogleAuth()
{
    const QString authUrl = m_client->startAuth();
    if (authUrl.isEmpty()) {
        QMessageBox::warning(
            this,
            "Autenticazione Google",
            "Impossibile avviare il login Google: il demone drive-syncd non risponde.\n"
            "Verifica il servizio con: systemctl --user status drive-syncd.service");
        return;
    }

    if (m_reauthBtn) {
        m_reauthBtn->setText("Completa nel browser (o riprova)");
    }

    if (!QDesktopServices::openUrl(QUrl(authUrl))) {
        QMessageBox box(this);
        box.setIcon(QMessageBox::Information);
        box.setWindowTitle("Apri nel browser");
        box.setText("Impossibile aprire automaticamente il browser.\nCopia e apri questo link:");
        box.setInformativeText(authUrl);
        box.setTextInteractionFlags(Qt::TextSelectableByMouse);
        box.exec();
    }
}

void MainWindow::chooseSyncFolder()
{
    QString startDir = m_syncRoot.isEmpty() ? QDir::homePath() : m_syncRoot;
    QString chosen = QFileDialog::getExistingDirectory(
        this, "Scegli la cartella locale di sincronizzazione", startDir);
    if (chosen.isEmpty() || chosen == m_syncRoot) {
        return;
    }

    QString warningText = QString("Impostare '%1' come cartella di sincronizzazione?\n"
                                  "I file già presenti con lo stesso hash MD5 verranno saltati senza essere riscaricati.")
                              .arg(chosen);
    if (chosen.contains("Insync", Qt::CaseInsensitive)) {
        warningText += "\n\nATTENZIONE: questa cartella sembra usata dal client Insync ufficiale.\n"
                       "Assicurati di chiudere e disabilitare l'Insync ufficiale prima di procedere per evitare conflitti!";
    }

    if (QMessageBox::question(this, "Conferma Cartella Locale", warningText) != QMessageBox::Yes) {
        return;
    }

    if (m_client->setLocalSyncRoot(chosen)) {
        QProcess::startDetached("systemctl", {"--user", "restart", "drive-syncd.service"});
        m_syncRoot = chosen;
        QTimer::singleShot(1200, this, &MainWindow::refreshAll);
    } else {
        QMessageBox::warning(this, "Errore", "Impossibile impostare la cartella selezionata.");
    }
}

void MainWindow::refreshAll()
{
    DaemonStatus st = m_client->getStatus();
    m_syncRoot = st.syncRoot;

    QString statusText = st.connected
        ? QString("%1 (%2) — %3 file in coda").arg(st.state.toUpper(), st.detail).arg(st.pendingCount)
        : QString("Offline: %1").arg(st.detail);

    m_statusLabel->setText(statusText);
    m_accountLabel->setText(st.email.isEmpty() ? "Nessun account" : st.email);
    if (m_reauthBtn) {
        const bool needsAuth = st.connected && st.state == "needs_auth";
        m_reauthBtn->setVisible(needsAuth);
        if (!needsAuth) {
            m_reauthBtn->setText("Accedi con Google");
        }
    }
    if (m_trayReauthAction) {
        m_trayReauthAction->setText(
            st.state == "needs_auth"
                ? "⚠ LOGIN RICHIESTO — Clicca per accedere con Google"
                : "Riautentica Google (Browser)...");
    }
    if (m_syncRootLabel) {
        m_syncRootLabel->setText(m_syncRoot.isEmpty() ? "(non impostata)" : m_syncRoot);
    }
    m_powerInfoLabel->setText(QString("Alimentazione: %1 | Profilo energetico: %2")
        .arg(st.onBattery ? "A batteria" : "In carica (AC)", st.powerProfile));

    if (st.powerMode == "force") m_radioForce->setChecked(true);
    else if (st.powerMode == "pause") m_radioPause->setChecked(true);
    else m_radioAuto->setChecked(true);

    updateTrayIcon(st);

    auto items = m_client->getPendingQueue();
    m_queueEmptyLabel->setVisible(items.isEmpty());
    m_queueTable->setVisible(!items.isEmpty());
    m_queueTable->setRowCount(items.size());
    for (int i = 0; i < items.size(); ++i) {
        const auto& it = items[i];
        m_queueTable->setItem(i, 0, new QTableWidgetItem(it.relPath));
        m_queueTable->setItem(i, 1, new QTableWidgetItem(formatDirection(it.direction)));
        m_queueTable->setItem(i, 2, new QTableWidgetItem(it.status));
        m_queueTable->setItem(i, 3, new QTableWidgetItem(formatBytes(it.bytesTotal)));
        m_queueTable->setItem(i, 4, new QTableWidgetItem(it.error));
    }

    refreshActivity();
}

void MainWindow::refreshActivity()
{
    if (!m_activityTable || !m_timeFilterCombo || !m_dirFilterCombo) return;

    const qint64 windowSecs = m_timeFilterCombo->currentData().toLongLong();
    const qint64 sinceTs = (windowSecs > 0)
        ? (QDateTime::currentSecsSinceEpoch() - windowSecs)
        : 0;
    const QString dirFilter = m_dirFilterCombo->currentData().toString();

    const auto allItems = m_client->getRecentActivity(sinceTs, 500);
    QVector<ActivityItem> filtered;
    filtered.reserve(allItems.size());

    int upCount = 0;
    int downCount = 0;
    int errCount = 0;
    for (const auto& it : allItems) {
        if (it.direction == "up") ++upCount;
        else if (it.direction == "down") ++downCount;
        if (it.outcome == "error") ++errCount;

        bool keep = true;
        if (dirFilter == "up") keep = (it.direction == "up");
        else if (dirFilter == "down") keep = (it.direction == "down");
        else if (dirFilter == "special") {
            keep = (it.direction == "delete_remote" || it.direction == "delete_local" || it.direction == "conflict");
        } else if (dirFilter == "error") {
            keep = (it.outcome == "error");
        }
        if (keep) filtered.push_back(it);
    }

    m_activityTable->setRowCount(filtered.size());
    for (int i = 0; i < filtered.size(); ++i) {
        const auto& it = filtered[i];

        auto* timeItem = new QTableWidgetItem(formatTimestamp(it.timestamp));
        timeItem->setToolTip(QDateTime::fromSecsSinceEpoch(it.timestamp).toLocalTime().toString("yyyy-MM-dd HH:mm:ss"));

        auto* dirItem = new QTableWidgetItem(formatDirection(it.direction));
        if (it.direction == "up") dirItem->setForeground(QColor("#2980b9"));
        else if (it.direction == "down") dirItem->setForeground(QColor("#27ae60"));
        else if (it.direction == "conflict") dirItem->setForeground(QColor("#d35400"));
        else if (it.direction.startsWith("delete")) dirItem->setForeground(QColor("#8e44ad"));

        auto* pathItem = new QTableWidgetItem(it.relPath);
        pathItem->setToolTip(it.relPath);

        auto* sizeItem = new QTableWidgetItem(formatBytes(it.bytesTotal));
        sizeItem->setTextAlignment(Qt::AlignRight | Qt::AlignVCenter);

        QString outcomeLabel = "✓ OK";
        QColor outcomeColor("#27ae60");
        if (it.outcome == "error") {
            outcomeLabel = "✗ Errore";
            outcomeColor = QColor("#e74c3c");
        } else if (it.outcome == "warning") {
            outcomeLabel = "⚠ Avviso";
            outcomeColor = QColor("#d35400");
        }
        auto* outcomeItem = new QTableWidgetItem(outcomeLabel);
        outcomeItem->setForeground(outcomeColor);

        auto* detailItem = new QTableWidgetItem(it.detail);
        detailItem->setToolTip(it.detail);

        m_activityTable->setItem(i, 0, timeItem);
        m_activityTable->setItem(i, 1, dirItem);
        m_activityTable->setItem(i, 2, pathItem);
        m_activityTable->setItem(i, 3, sizeItem);
        m_activityTable->setItem(i, 4, outcomeItem);
        m_activityTable->setItem(i, 5, detailItem);
    }

    QString summary = QString("%1 mostrati (↑ %2  ↓ %3").arg(filtered.size()).arg(upCount).arg(downCount);
    if (errCount > 0) summary += QString("  ⚠ %1 errori").arg(errCount);
    summary += ")";
    m_activitySummaryLabel->setText(summary);
}

void MainWindow::onActivityDoubleClicked(int row, int /*column*/)
{
    if (m_syncRoot.isEmpty() || !m_activityTable) return;
    auto* item = m_activityTable->item(row, 2);
    if (!item) return;
    QString fullPath = QDir(m_syncRoot).filePath(item->text());
    QFileInfo fi(fullPath);
    QString targetDir = fi.exists() ? (fi.isDir() ? fi.absoluteFilePath() : fi.absolutePath()) : m_syncRoot;
    QDesktopServices::openUrl(QUrl::fromLocalFile(targetDir));
}

void MainWindow::updateTrayIcon(const DaemonStatus& st)
{
    QPixmap pix(64, 64);
    pix.fill(Qt::transparent);

    QPainter p(&pix);
    p.setRenderHint(QPainter::Antialiasing);

    // Base icona cloud/cartella dal tema Breeze
    QIcon baseIcon = QIcon::fromTheme("folder-cloud", QIcon::fromTheme("folder-sync"));
    baseIcon.paint(&p, 0, 0, 64, 64);

    // Badge di stato ben visibile in basso a destra
    QColor badgeColor("#27ae60"); // Verde: tutto aggiornato
    QString symbol = "✓";

    if (!st.connected) {
        badgeColor = QColor("#e74c3c"); // Rosso: offline/errore
        symbol = "!";
    } else if (st.state == "needs_auth") {
        badgeColor = QColor("#d35400"); // Arancione scuro: login richiesto
        symbol = "!";
        if (!m_notifiedAuth) {
            m_notifiedAuth = true;
            m_tray->showMessage(
                "DriveSyncKDE — Login Google richiesto",
                "La sessione è scaduta. Clicca su questa notifica per aprire il browser e accedere.",
                QSystemTrayIcon::Warning,
                10000);
        }
    } else if (st.state == "paused") {
        m_notifiedAuth = false;
        badgeColor = QColor("#f39c12"); // Arancione: in pausa
        symbol = "❚❚";
    } else if (st.pendingCount > 0) {
        m_notifiedAuth = false;
        badgeColor = QColor("#2980b9"); // Blu: sta aggiornando
        symbol = "↻";
    } else {
        m_notifiedAuth = false;
    }

    p.setBrush(badgeColor);
    p.setPen(QPen(Qt::white, 2.5));
    p.drawEllipse(34, 34, 28, 28);

    QFont f = p.font();
    f.setBold(true);
    f.setPixelSize(16);
    p.setFont(f);
    p.setPen(Qt::white);
    p.drawText(QRect(34, 34, 28, 28), Qt::AlignCenter, symbol);
    p.end();

    m_tray->setIcon(QIcon(pix));
    QString tip = st.connected
        ? QString("DriveSyncKDE — %1 (%2 file in coda)").arg(st.detail).arg(st.pendingCount)
        : "DriveSyncKDE — Demone offline";
    m_tray->setToolTip(tip);
    if (m_trayStatusAction) m_trayStatusAction->setText(tip);
}

void MainWindow::loadRemoteFolders()
{
    m_updatingTree = true;
    m_folderTree->clear();
    auto children = m_client->getRemoteFolderChildren("root");
    for (const auto& f : children) {
        auto* item = new QTreeWidgetItem(m_folderTree, {f.name});
        item->setData(0, Qt::UserRole, f.driveId);
        item->setCheckState(0, f.selected ? Qt::Checked : Qt::Unchecked);
        item->setChildIndicatorPolicy(QTreeWidgetItem::ShowIndicator);
    }
    m_updatingTree = false;
}

void MainWindow::onFolderItemExpanded(QTreeWidgetItem* item)
{
    if (item->childCount() > 0) return;
    m_updatingTree = true;
    QString driveId = item->data(0, Qt::UserRole).toString();
    auto children = m_client->getRemoteFolderChildren(driveId);
    for (const auto& f : children) {
        auto* child = new QTreeWidgetItem(item, {f.name});
        child->setData(0, Qt::UserRole, f.driveId);
        child->setCheckState(0, f.selected ? Qt::Checked : Qt::Unchecked);
        child->setChildIndicatorPolicy(QTreeWidgetItem::ShowIndicator);
    }
    m_updatingTree = false;
}

void MainWindow::onFolderItemChanged(QTreeWidgetItem* item, int column)
{
    if (m_updatingTree || column != 0) return;
    QString driveId = item->data(0, Qt::UserRole).toString();
    bool selected = (item->checkState(0) == Qt::Checked);
    if (!selected) {
        auto res = QMessageBox::question(
            this, "Deseleziona cartella",
            QString("Rimuovere la copia locale di '%1'? (I file su Google Drive NON verranno toccati)").arg(item->text(0)));
        if (res != QMessageBox::Yes) {
            m_updatingTree = true;
            item->setCheckState(0, Qt::Checked);
            m_updatingTree = false;
            return;
        }
    }
    m_client->setFolderSelected(driveId, selected);
}
