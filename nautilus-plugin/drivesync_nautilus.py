"""DriveSync overlay badge extension for GNOME Files (Nautilus 4.0+).

Connects to the local ``org.drivesync.Daemon1`` session D-Bus service to display
sync status emblems on files and folders inside the DriveSync root directory.

Requirements:
    - ``nautilus-python`` (Arch/Fedora) / ``python3-nautilus`` (Debian/Ubuntu)
    - Emblem SVGs installed in ``~/.local/share/icons/hicolor/scalable/emblems/``
"""

from __future__ import annotations

from collections import OrderedDict
import logging
import os
from typing import Any

import gi

gi.require_version("Gio", "2.0")
gi.require_version("GLib", "2.0")
gi.require_version("GObject", "2.0")
try:
    gi.require_version("Nautilus", "4.1")
except ValueError:
    try:
        gi.require_version("Nautilus", "4.0")
    except ValueError:
        # Nautilus typelib already loaded by nautilus-python with another 4.x version
        pass

from gi.repository import Gio, GLib, GObject, Nautilus  # noqa: E402

LOG = logging.getLogger("drivesync.nautilus")

DBUS_NAME = "org.drivesync.Daemon1"
DBUS_PATH = "/org/drivesync/Daemon1"
DBUS_IFACE = "org.drivesync.Daemon1"
DBUS_TIMEOUT_MS = 2000

MAX_CACHE_ENTRIES = 8192
MAX_TRACKED_FILES = 2048

BADGE_TO_EMBLEM: dict[str, str] = {
    "synced": "drivesync-synced",
    "syncing": "drivesync-syncing",
    "pending": "drivesync-syncing",
    "error": "drivesync-error",
    "paused": "drivesync-paused",
}

BADGE_TO_FALLBACK_EMBLEM: dict[str, str] = {
    "synced": "emblem-default",
    "syncing": "emblem-synchronizing",
    "pending": "emblem-synchronizing",
    "error": "emblem-important",
    "paused": "emblem-unreadable",
}


def badge_to_emblem(badge: str, has_custom_icons: bool = True) -> str | None:
    """Map a daemon badge string to a freedesktop emblem icon name."""
    table = BADGE_TO_EMBLEM if has_custom_icons else BADGE_TO_FALLBACK_EMBLEM
    return table.get(badge)


def has_installed_custom_emblems() -> bool:
    """Check whether the custom DriveSync SVG emblems exist in the hicolor theme."""
    xdg_data_home = os.environ.get(
        "XDG_DATA_HOME", os.path.expanduser("~/.local/share")
    )
    candidate_dirs = [
        os.path.join(xdg_data_home, "icons", "hicolor", "scalable", "emblems"),
        "/usr/local/share/icons/hicolor/scalable/emblems",
        "/usr/share/icons/hicolor/scalable/emblems",
    ]
    return any(
        os.path.isfile(os.path.join(d, "drivesync-synced.svg"))
        for d in candidate_dirs
    )


def path_is_inside_root(path: str, sync_root: str | None) -> bool:
    """Return True if *path* equals *sync_root* or is located inside it.

    When *sync_root* is unknown (``None`` or empty), return True so the daemon
    can decide.
    """
    if not sync_root:
        return True
    norm_root = os.path.normpath(sync_root)
    norm_path = os.path.normpath(path)
    if norm_path == norm_root:
        return True
    prefix = norm_root if norm_root.endswith(os.sep) else norm_root + os.sep
    return norm_path.startswith(prefix)


def _handle_key(handle: Any) -> Any:
    """Return a stable dictionary key for a Nautilus operation handle."""
    try:
        hash(handle)
        return handle
    except TypeError:
        return id(handle)


class DriveSyncOverlayProvider(GObject.GObject, Nautilus.InfoProvider):
    """Nautilus InfoProvider showing DriveSync status emblems via D-Bus."""

    def __init__(self) -> None:
        super().__init__()
        self._proxy: Gio.DBusProxy | None = None
        self._daemon_available: bool = False
        self._sync_root: str | None = None
        self._has_custom_icons: bool = has_installed_custom_emblems()

        self._cache: OrderedDict[str, str] = OrderedDict()
        self._tracked_files: OrderedDict[str, Any] = OrderedDict()
        self._pending_handles: dict[Any, Gio.Cancellable] = {}

        self._watch_id: int = Gio.bus_watch_name(
            Gio.BusType.SESSION,
            DBUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            self._on_name_appeared,
            self._on_name_vanished,
        )

    # ------------------------------------------------------------------
    # D-Bus lifecycle & signals
    # ------------------------------------------------------------------

    def _on_name_appeared(
        self, _connection: Gio.DBusConnection, _name: str, _owner: str
    ) -> None:
        self._daemon_available = True
        self._has_custom_icons = has_installed_custom_emblems()
        Gio.DBusProxy.new_for_bus(
            Gio.BusType.SESSION,
            Gio.DBusProxyFlags.DO_NOT_LOAD_PROPERTIES,
            None,
            DBUS_NAME,
            DBUS_PATH,
            DBUS_IFACE,
            None,
            self._on_proxy_ready,
        )

    def _on_name_vanished(
        self, _connection: Gio.DBusConnection, _name: str
    ) -> None:
        self._daemon_available = False
        self._proxy = None
        self._cache.clear()
        self._invalidate_all_tracked()

    def _on_proxy_ready(self, _source: Any, result: Gio.AsyncResult) -> None:
        try:
            proxy = Gio.DBusProxy.new_for_bus_finish(result)
        except GLib.Error as exc:
            LOG.warning("Failed to create DriveSync D-Bus proxy: %s", exc)
            return

        self._proxy = proxy
        self._proxy.connect("g-signal", self._on_dbus_signal)
        self._refresh_sync_root()
        self._cache.clear()
        self._invalidate_all_tracked()

    def _refresh_sync_root(self) -> None:
        if self._proxy is None:
            return
        self._proxy.call(
            "GetStatus",
            None,
            Gio.DBusCallFlags.NONE,
            DBUS_TIMEOUT_MS,
            None,
            self._on_status_ready,
        )

    def _on_status_ready(self, proxy: Gio.DBusProxy, result: Gio.AsyncResult) -> None:
        try:
            variant = proxy.call_finish(result)
            # GetStatus returns (state, detail, email, sync_root, power_mode,
            # on_battery, power_profile, pending_count)
            values = variant.unpack()
            if len(values) >= 4 and isinstance(values[3], str) and values[3]:
                self._sync_root = values[3]
        except GLib.Error as exc:
            LOG.debug("GetStatus failed: %s", exc)

    def _on_dbus_signal(
        self,
        _proxy: Gio.DBusProxy,
        _sender: str | None,
        signal_name: str,
        parameters: GLib.Variant,
    ) -> None:
        if signal_name == "PathBadgeChanged":
            try:
                local_path, badge = parameters.unpack()
            except (TypeError, ValueError):
                return
            self._set_cache(local_path, badge)
            file_info = self._tracked_files.get(local_path)
            if file_info is not None:
                file_info.invalidate_extension_info()
        elif signal_name == "GlobalStateChanged":
            self._cache.clear()
            self._refresh_sync_root()
            self._invalidate_all_tracked()

    # ------------------------------------------------------------------
    # Cache & tracking helpers
    # ------------------------------------------------------------------

    def _set_cache(self, path: str, badge: str) -> None:
        self._cache[path] = badge
        self._cache.move_to_end(path)
        while len(self._cache) > MAX_CACHE_ENTRIES:
            self._cache.popitem(last=False)

    def _track_file(self, path: str, file_info: Any) -> None:
        self._tracked_files[path] = file_info
        self._tracked_files.move_to_end(path)
        while len(self._tracked_files) > MAX_TRACKED_FILES:
            self._tracked_files.popitem(last=False)

    def _invalidate_all_tracked(self) -> None:
        for file_info in list(self._tracked_files.values()):
            try:
                file_info.invalidate_extension_info()
            except Exception:
                pass

    def _apply_badge(self, file_info: Any, badge: str) -> None:
        emblem = badge_to_emblem(badge, self._has_custom_icons)
        if emblem:
            file_info.add_emblem(emblem)

    # ------------------------------------------------------------------
    # Nautilus.InfoProvider implementation
    # ------------------------------------------------------------------

    def update_file_info_full(
        self,
        provider: Nautilus.InfoProvider,
        handle: Any,
        closure: Any,
        file_info: Nautilus.FileInfo,
    ) -> Nautilus.OperationResult:
        if file_info.get_uri_scheme() != "file":
            return Nautilus.OperationResult.COMPLETE

        location = file_info.get_location()
        if location is None:
            return Nautilus.OperationResult.COMPLETE

        path = location.get_path()
        if not path:
            return Nautilus.OperationResult.COMPLETE

        if not path_is_inside_root(path, self._sync_root):
            return Nautilus.OperationResult.COMPLETE

        self._track_file(path, file_info)

        cached = self._cache.get(path)
        if cached is not None:
            self._cache.move_to_end(path)
            self._apply_badge(file_info, cached)
            return Nautilus.OperationResult.COMPLETE

        if not self._daemon_available or self._proxy is None:
            return Nautilus.OperationResult.COMPLETE

        cancellable = Gio.Cancellable()
        handle_key = _handle_key(handle)
        self._pending_handles[handle_key] = cancellable

        def _on_badge_reply(proxy: Gio.DBusProxy, result: Gio.AsyncResult) -> None:
            self._pending_handles.pop(handle_key, None)
            if cancellable.is_cancelled():
                return
            try:
                variant = proxy.call_finish(result)
                (badge,) = variant.unpack()
            except GLib.Error:
                badge = "none"
            except (TypeError, ValueError):
                badge = "none"

            self._set_cache(path, badge)
            self._apply_badge(file_info, badge)
            Nautilus.info_provider_update_complete_invoke(
                closure,
                provider,
                handle,
                Nautilus.OperationResult.COMPLETE,
            )

        self._proxy.call(
            "GetPathBadge",
            GLib.Variant("(s)", (path,)),
            Gio.DBusCallFlags.NONE,
            DBUS_TIMEOUT_MS,
            cancellable,
            _on_badge_reply,
        )
        return Nautilus.OperationResult.IN_PROGRESS

    def cancel_update(
        self, _provider: Nautilus.InfoProvider, handle: Any
    ) -> None:
        cancellable = self._pending_handles.pop(_handle_key(handle), None)
        if cancellable is not None:
            cancellable.cancel()
