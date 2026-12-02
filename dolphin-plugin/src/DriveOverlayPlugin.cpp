#include "DriveOverlayPlugin.h"
#include <QDBusConnection>
#include <QDBusPendingCall>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QStandardPaths>

DriveOverlayPlugin::DriveOverlayPlugin(QObject* parent)
    : KOverlayIconPlugin(parent)
    , m_iface("org.drivesync.Daemon1", "/org/drivesync/Daemon1", "org.drivesync.Daemon1",
              QDBusConnection::sessionBus())
{
    QDBusConnection::sessionBus().connect(
        "org.drivesync.Daemon1", "/org/drivesync/Daemon1", "org.drivesync.Daemon1",
        "PathBadgeChanged", this, SLOT(onBadgeChanged(QString,QString)));

    QDBusConnection::sessionBus().connect(
        "org.drivesync.Daemon1", "/org/drivesync/Daemon1", "org.drivesync.Daemon1",
        "GlobalStateChanged", this, SLOT(onGlobalStateChanged(QString)));
}

QStringList DriveOverlayPlugin::getOverlays(const QUrl& item)
{
    if (!item.isLocalFile()) {
        return {};
    }

    const QString path = item.toLocalFile();
    if (m_cache.contains(path)) {
        return badgeToEmblems(m_cache.value(path));
    }

    if (!m_iface.isValid() || m_inflight.contains(path)) {
        return {};
    }

    m_inflight.insert(path);
    QDBusPendingCall call = m_iface.asyncCall("GetPathBadge", path);
    auto* watcher = new QDBusPendingCallWatcher(call, this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this, path, item, watcher]() {
        m_inflight.remove(path);
        QDBusPendingReply<QString> reply = *watcher;
        if (reply.isValid()) {
            const QString badge = reply.value();
            m_cache.insert(path, badge);
            const QStringList emblems = badgeToEmblems(badge);
            if (!emblems.isEmpty()) {
                emit overlaysChanged(item, emblems);
            }
        }
        watcher->deleteLater();
    });

    return {};
}

void DriveOverlayPlugin::onBadgeChanged(const QString& localPath, const QString& badge)
{
    m_cache.insert(localPath, badge);
    emit overlaysChanged(QUrl::fromLocalFile(localPath), badgeToEmblems(badge));
}

void DriveOverlayPlugin::onGlobalStateChanged(const QString&)
{
    m_cache.clear();
}

QStringList DriveOverlayPlugin::badgeToEmblems(const QString& badge) const
{
    auto iconFor = [](const QString& svgName, const QString& fallback) -> QString {
        QString path = QStandardPaths::locate(
            QStandardPaths::GenericDataLocation,
            QStringLiteral("drivesync/icons/%1.svg").arg(svgName));
        return path.isEmpty() ? fallback : path;
    };

    if (badge == "synced") return {iconFor("drivesync-synced", "emblem-checked")};
    if (badge == "syncing" || badge == "pending") {
        return {iconFor("drivesync-syncing", "emblem-synchronizing-symbolic")};
    }
    if (badge == "error") return {iconFor("drivesync-error", "emblem-error")};
    if (badge == "paused") return {iconFor("drivesync-paused", "emblem-pause")};
    return {};
}
