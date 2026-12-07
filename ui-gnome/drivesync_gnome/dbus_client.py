"""Session D-Bus client for org.drivesync.Daemon1 using Gio."""

from __future__ import annotations

from dataclasses import dataclass
import logging
from typing import Callable

import gi

gi.require_version("Gio", "2.0")
gi.require_version("GLib", "2.0")

from gi.repository import Gio, GLib  # noqa: E402

LOG = logging.getLogger("drivesync.gnome.dbus")

DBUS_NAME = "org.drivesync.Daemon1"
DBUS_PATH = "/org/drivesync/Daemon1"
DBUS_IFACE = "org.drivesync.Daemon1"
DBUS_TIMEOUT_MS = 3000


@dataclass(slots=True)
class DaemonStatus:
    connected: bool = False
    state: str = "offline"
    detail: str = "Demone non raggiungibile"
    email: str = ""
    sync_root: str = ""
    power_mode: str = "auto"
    on_battery: bool = False
    power_profile: str = "balanced"
    pending_count: int = 0


@dataclass(slots=True)
class QueueItem:
    rel_path: str
    direction: str
    status: str
    bytes_done: int
    bytes_total: int
    error: str


@dataclass(slots=True)
class ActivityItem:
    timestamp: int
    rel_path: str
    direction: str
    outcome: str
    bytes_total: int
    detail: str


@dataclass(slots=True)
class RemoteFolder:
    drive_id: str
    name: str
    selected: bool


class DaemonClient:
    """Thin Gio.DBusProxy wrapper for drive-syncd."""

    def __init__(
        self,
        on_changed: Callable[[], None] | None = None,
    ) -> None:
        self._on_changed = on_changed
        self._proxy: Gio.DBusProxy | None = None
        self._watch_id: int = Gio.bus_watch_name(
            Gio.BusType.SESSION,
            DBUS_NAME,
            Gio.BusNameWatcherFlags.AUTO_START,
            self._on_name_appeared,
            self._on_name_vanished,
        )

    def close(self) -> None:
        if self._watch_id:
            Gio.bus_unwatch_name(self._watch_id)
            self._watch_id = 0
        self._proxy = None

    def _on_name_appeared(
        self, _conn: Gio.DBusConnection, _name: str, _owner: str
    ) -> None:
        try:
            self._proxy = Gio.DBusProxy.new_for_bus_sync(
                Gio.BusType.SESSION,
                Gio.DBusProxyFlags.DO_NOT_LOAD_PROPERTIES,
                None,
                DBUS_NAME,
                DBUS_PATH,
                DBUS_IFACE,
                None,
            )
            self._proxy.connect("g-signal", self._on_signal)
        except GLib.Error as exc:
            LOG.warning("Cannot connect to %s: %s", DBUS_NAME, exc)
            self._proxy = None
        if self._on_changed:
            self._on_changed()

    def _on_name_vanished(self, _conn: Gio.DBusConnection, _name: str) -> None:
        self._proxy = None
        if self._on_changed:
            self._on_changed()

    def _on_signal(
        self,
        _proxy: Gio.DBusProxy,
        _sender: str | None,
        signal_name: str,
        _params: GLib.Variant,
    ) -> None:
        if signal_name in ("QueueUpdated", "GlobalStateChanged") and self._on_changed:
            self._on_changed()

    def _call_sync(
        self, method: str, params: GLib.Variant | None = None, timeout_ms: int = DBUS_TIMEOUT_MS
    ) -> GLib.Variant | None:
        if self._proxy is None:
            return None
        try:
            return self._proxy.call_sync(
                method,
                params,
                Gio.DBusCallFlags.NONE,
                timeout_ms,
                None,
            )
        except GLib.Error as exc:
            LOG.debug("D-Bus call %s failed: %s", method, exc)
            return None

    def get_status(self) -> DaemonStatus:
        res = self._call_sync("GetStatus")
        if res is None:
            return DaemonStatus()
        vals = res.unpack()
        if len(vals) < 8:
            return DaemonStatus()
        return DaemonStatus(
            connected=True,
            state=str(vals[0]),
            detail=str(vals[1]),
            email=str(vals[2]),
            sync_root=str(vals[3]),
            power_mode=str(vals[4]),
            on_battery=bool(vals[5]),
            power_profile=str(vals[6]),
            pending_count=int(vals[7]),
        )

    def get_pending_queue(self) -> list[QueueItem]:
        res = self._call_sync("GetPendingQueue")
        if res is None:
            return []
        (rows,) = res.unpack()
        return [
            QueueItem(
                rel_path=str(r[0]),
                direction=str(r[1]),
                status=str(r[2]),
                bytes_done=int(r[3]),
                bytes_total=int(r[4]),
                error=str(r[5]),
            )
            for r in rows
        ]

    def get_recent_activity(
        self, since_unix_secs: int, limit: int = 500
    ) -> list[ActivityItem]:
        res = self._call_sync(
            "GetRecentActivity",
            GLib.Variant("(xu)", (int(since_unix_secs), int(limit))),
        )
        if res is None:
            return []
        (rows,) = res.unpack()
        return [
            ActivityItem(
                timestamp=int(r[0]),
                rel_path=str(r[1]),
                direction=str(r[2]),
                outcome=str(r[3]),
                bytes_total=int(r[4]),
                detail=str(r[5]),
            )
            for r in rows
        ]

    def get_remote_folder_children(self, drive_id: str = "root") -> list[RemoteFolder]:
        res = self._call_sync(
            "GetRemoteFolderChildren",
            GLib.Variant("(s)", (drive_id,)),
            timeout_ms=15000,
        )
        if res is None:
            return []
        (rows,) = res.unpack()
        return [
            RemoteFolder(
                drive_id=str(r[0]),
                name=str(r[1]),
                selected=bool(r[2]),
            )
            for r in rows
        ]

    def set_folder_selected(self, drive_id: str, selected: bool) -> bool:
        res = self._call_sync(
            "SetFolderSelected",
            GLib.Variant("(sb)", (drive_id, bool(selected))),
        )
        return bool(res.unpack()[0]) if res is not None else False

    def set_power_override(self, mode: str) -> bool:
        res = self._call_sync(
            "SetPowerOverride",
            GLib.Variant("(s)", (mode,)),
        )
        return bool(res.unpack()[0]) if res is not None else False

    def set_local_sync_root(self, path: str) -> bool:
        res = self._call_sync(
            "SetLocalSyncRoot",
            GLib.Variant("(s)", (path,)),
        )
        return bool(res.unpack()[0]) if res is not None else False

    def start_auth(self) -> str:
        res = self._call_sync("StartAuth", timeout_ms=10000)
        if res is None:
            return ""
        return str(res.unpack()[0])
