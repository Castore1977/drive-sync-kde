#pragma once

#include <KOverlayIconPlugin>
#include <QDBusInterface>
#include <QHash>
#include <QSet>
#include <QStringList>
#include <QUrl>

class DriveOverlayPlugin : public KOverlayIconPlugin {
    Q_PLUGIN_METADATA(IID "org.kde.overlayicon.dolphin-drive-overlay")
    Q_OBJECT
public:
    explicit DriveOverlayPlugin(QObject* parent = nullptr);
    QStringList getOverlays(const QUrl& item) override;

private slots:
    void onBadgeChanged(const QString& localPath, const QString& badge);
    void onGlobalStateChanged(const QString& state);

private:
    QStringList badgeToEmblems(const QString& badge) const;
    QDBusInterface m_iface;
    QHash<QString, QString> m_cache;
    QSet<QString> m_inflight;
};
