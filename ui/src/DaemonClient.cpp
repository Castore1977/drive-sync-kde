#include "DaemonClient.h"
#include <QDBusArgument>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusReply>

DaemonClient::DaemonClient(QObject* parent)
    : QObject(parent)
    , m_iface("org.drivesync.Daemon1", "/org/drivesync/Daemon1", "org.drivesync.Daemon1",
              QDBusConnection::sessionBus())
{
    QDBusConnection::sessionBus().connect(
        "org.drivesync.Daemon1", "/org/drivesync/Daemon1", "org.drivesync.Daemon1",
        "QueueUpdated", this, SIGNAL(queueUpdated()));
    QDBusConnection::sessionBus().connect(
        "org.drivesync.Daemon1", "/org/drivesync/Daemon1", "org.drivesync.Daemon1",
        "GlobalStateChanged", this, SIGNAL(globalStateChanged(QString)));
}

DaemonStatus DaemonClient::getStatus()
{
    DaemonStatus st;
    if (!m_iface.isValid()) {
        st.state = "offline";
        st.detail = "Demone drive-syncd non in esecuzione";
        return st;
    }

    QDBusMessage reply = m_iface.call("GetStatus");
    if (reply.type() == QDBusMessage::ErrorMessage || reply.arguments().size() < 8) {
        st.state = "offline";
        st.detail = reply.errorMessage();
        return st;
    }

    const auto& args = reply.arguments();
    st.state = args.at(0).toString();
    st.detail = args.at(1).toString();
    st.email = args.at(2).toString();
    st.syncRoot = args.at(3).toString();
    st.powerMode = args.at(4).toString();
    st.onBattery = args.at(5).toBool();
    st.powerProfile = args.at(6).toString();
    st.pendingCount = args.at(7).toUInt();
    st.connected = true;
    return st;
}

QVector<QueueItem> DaemonClient::getPendingQueue()
{
    QVector<QueueItem> out;
    if (!m_iface.isValid()) return out;

    QDBusMessage reply = m_iface.call("GetPendingQueue");
    if (reply.type() == QDBusMessage::ErrorMessage || reply.arguments().isEmpty()) return out;

    const QDBusArgument arg = reply.arguments().at(0).value<QDBusArgument>();
    arg.beginArray();
    while (!arg.atEnd()) {
        QueueItem item;
        arg.beginStructure();
        arg >> item.relPath >> item.direction >> item.status
            >> item.bytesDone >> item.bytesTotal >> item.error;
        arg.endStructure();
        out.push_back(item);
    }
    arg.endArray();
    return out;
}

QVector<ActivityItem> DaemonClient::getRecentActivity(qint64 sinceUnixSecs, quint32 limit)
{
    QVector<ActivityItem> out;
    if (!m_iface.isValid()) return out;

    QDBusMessage reply = m_iface.call(
        "GetRecentActivity",
        QVariant::fromValue<qint64>(sinceUnixSecs),
        QVariant::fromValue<quint32>(limit));
    if (reply.type() == QDBusMessage::ErrorMessage || reply.arguments().isEmpty()) return out;

    const QDBusArgument arg = reply.arguments().at(0).value<QDBusArgument>();
    arg.beginArray();
    while (!arg.atEnd()) {
        ActivityItem item;
        arg.beginStructure();
        arg >> item.timestamp >> item.relPath >> item.direction
            >> item.outcome >> item.bytesTotal >> item.detail;
        arg.endStructure();
        out.push_back(item);
    }
    arg.endArray();
    return out;
}

QVector<RemoteFolderItem> DaemonClient::getRemoteFolderChildren(const QString& driveId)
{
    QVector<RemoteFolderItem> out;
    if (!m_iface.isValid()) return out;

    QDBusMessage reply = m_iface.call("GetRemoteFolderChildren", driveId);
    if (reply.type() == QDBusMessage::ErrorMessage || reply.arguments().isEmpty()) return out;

    const QDBusArgument arg = reply.arguments().at(0).value<QDBusArgument>();
    arg.beginArray();
    while (!arg.atEnd()) {
        RemoteFolderItem item;
        arg.beginStructure();
        arg >> item.driveId >> item.name >> item.selected;
        arg.endStructure();
        out.push_back(item);
    }
    arg.endArray();
    return out;
}

bool DaemonClient::setFolderSelected(const QString& driveId, bool selected)
{
    if (!m_iface.isValid()) return false;
    QDBusReply<bool> reply = m_iface.call("SetFolderSelected", driveId, selected);
    return reply.isValid() && reply.value();
}

bool DaemonClient::setPowerOverride(const QString& mode)
{
    if (!m_iface.isValid()) return false;
    QDBusReply<bool> reply = m_iface.call("SetPowerOverride", mode);
    return reply.isValid() && reply.value();
}

bool DaemonClient::setLocalSyncRoot(const QString& newPath)
{
    if (!m_iface.isValid()) return false;
    QDBusReply<bool> reply = m_iface.call("SetLocalSyncRoot", newPath);
    return reply.isValid() && reply.value();
}

QString DaemonClient::startAuth()
{
    if (!m_iface.isValid()) return {};
    QDBusReply<QString> reply = m_iface.call("StartAuth");
    return reply.isValid() ? reply.value() : QString();
}

bool DaemonClient::triggerAuth()
{
    if (!m_iface.isValid()) return false;
    QDBusReply<bool> reply = m_iface.call("TriggerAuth");
    return reply.isValid() && reply.value();
}
