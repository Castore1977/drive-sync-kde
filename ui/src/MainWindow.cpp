#include "MainWindow.h"
#include <QAction>
#include <QApplication>
#include <QDesktopServices>
#include <QFileDialog>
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

MainWindow::MainWindow(DaemonClient* client, QWidget* parent)
    : QMainWindow(parent)
    , m_client(client)
{
    setWindowTitle("DriveSyncKDE — Stato Sincronizzazione");
    resize(780, 520);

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
    connect(m_reauthBtn, &QPushButton::clicked, [this]() { m_client->triggerAuth(); });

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

    m_queueTable = new QTableWidget(0, 5, this);
    m_queueTable->setHorizontalHeaderLabels({"File", "Direzione", "Stato", "Dimensione", "Errore"});
    m_queueTable->horizontalHeader()->setSectionResizeMode(0, QHeaderView::Stretch);
    m_queueTable->setEditTriggers(QAbstractItemView::NoEditTriggers);
    m_queueTable->setSelectionBehavior(QAbstractItemView::SelectRows);
    queueLayout->addWidget(m_queueTable);
    tabs->addTab(queueTab, "Coda File");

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
    connect(m_trayReauthAction, &QAction::triggered, [this]() { m_client->triggerAuth(); });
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
    connect(m_tray, &QSystemTrayIcon::messageClicked, [this]() { m_client->triggerAuth(); });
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
        m_reauthBtn->setVisible(st.connected && st.state == "needs_auth");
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
    m_queueTable->setRowCount(items.size());
    for (int i = 0; i < items.size(); ++i) {
        const auto& it = items[i];
        m_queueTable->setItem(i, 0, new QTableWidgetItem(it.relPath));
        m_queueTable->setItem(i, 1, new QTableWidgetItem(it.direction));
        m_queueTable->setItem(i, 2, new QTableWidgetItem(it.status));
        m_queueTable->setItem(i, 3, new QTableWidgetItem(QString::number(it.bytesTotal)));
        m_queueTable->setItem(i, 4, new QTableWidgetItem(it.error));
    }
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
