#pragma once

#include "DaemonClient.h"
#include <QLabel>
#include <QMainWindow>
#include <QPushButton>
#include <QRadioButton>
#include <QSystemTrayIcon>
#include <QTableWidget>
#include <QTreeWidget>

class MainWindow : public QMainWindow {
    Q_OBJECT
public:
    explicit MainWindow(DaemonClient* client, QWidget* parent = nullptr);

private slots:
    void refreshAll();
    void onTrayActivated(QSystemTrayIcon::ActivationReason reason);
    void openSyncFolder();
    void chooseSyncFolder();
    void loadRemoteFolders();
    void onFolderItemExpanded(QTreeWidgetItem* item);
    void onFolderItemChanged(QTreeWidgetItem* item, int column);

private:
    void setupTray();
    void updateTrayIcon(const DaemonStatus& st);

    DaemonClient* m_client;
    QSystemTrayIcon* m_tray = nullptr;
    QAction* m_trayStatusAction = nullptr;
    QAction* m_trayReauthAction = nullptr;

    QLabel* m_statusLabel = nullptr;
    QLabel* m_accountLabel = nullptr;
    QPushButton* m_reauthBtn = nullptr;
    QLabel* m_syncRootLabel = nullptr;
    QLabel* m_powerInfoLabel = nullptr;
    QTableWidget* m_queueTable = nullptr;
    QTreeWidget* m_folderTree = nullptr;

    QRadioButton* m_radioAuto = nullptr;
    QRadioButton* m_radioForce = nullptr;
    QRadioButton* m_radioPause = nullptr;

    QString m_syncRoot;
    bool m_updatingTree = false;
    bool m_notifiedAuth = false;
};
