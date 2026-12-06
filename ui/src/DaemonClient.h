#pragma once

#include <QDBusInterface>
#include <QObject>
#include <QString>
#include <QVector>

struct DaemonStatus {
    QString state;
    QString detail;
    QString email;
    QString syncRoot;
    QString powerMode;
    bool onBattery = false;
    QString powerProfile;
    quint32 pendingCount = 0;
    bool connected = false;
};

struct QueueItem {
    QString relPath;
    QString direction;
    QString status;
    quint64 bytesDone = 0;
    quint64 bytesTotal = 0;
    QString error;
};

struct ActivityItem {
    qint64 timestamp = 0;
    QString relPath;
    QString direction;
    QString outcome;
    quint64 bytesTotal = 0;
    QString detail;
};

struct RemoteFolderItem {
    QString driveId;
    QString name;
    bool selected = false;
};

class DaemonClient : public QObject {
    Q_OBJECT
public:
    explicit DaemonClient(QObject* parent = nullptr);

    DaemonStatus getStatus();
    QVector<QueueItem> getPendingQueue();
    QVector<ActivityItem> getRecentActivity(qint64 sinceUnixSecs, quint32 limit);
    QVector<RemoteFolderItem> getRemoteFolderChildren(const QString& driveId);
    bool setFolderSelected(const QString& driveId, bool selected);
    bool setPowerOverride(const QString& mode);
    bool setLocalSyncRoot(const QString& newPath);
    QString startAuth();
    bool triggerAuth();

signals:
    void queueUpdated();
    void globalStateChanged(const QString& state);

private:
    QDBusInterface m_iface;
};
