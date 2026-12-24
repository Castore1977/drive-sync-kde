"""StatusNotifierItem + DBusMenu tray icon for DriveSync GNOME UI.

Exports ``org.kde.StatusNotifierItem`` at ``/StatusNotifierItem`` and
``com.canonical.dbusmenu`` at ``/MenuBar`` on the session D-Bus so GNOME's
AppIndicator / KStatusNotifierItem extension displays the tray icon and menu
without requiring GTK3 / libayatana-appindicator.
"""

from __future__ import annotations

import logging
import os
from typing import Any, Callable

import gi

gi.require_version("Gio", "2.0")
gi.require_version("GLib", "2.0")

from gi.repository import Gio, GLib  # noqa: E402

from .dbus_client import DaemonStatus

LOG = logging.getLogger("drivesync.gnome.tray")

SNI_PATH = "/StatusNotifierItem"
SNI_IFACE = "org.kde.StatusNotifierItem"
MENU_PATH = "/MenuBar"
MENU_IFACE = "com.canonical.dbusmenu"
WATCHER_NAME = "org.kde.StatusNotifierWatcher"
WATCHER_PATH = "/StatusNotifierWatcher"
WATCHER_IFACE = "org.kde.StatusNotifierWatcher"

ID_ROOT = 0
ID_STATUS = 1
ID_SHOW = 2
ID_OPEN_FOLDER = 3
ID_SEP_1 = 4
ID_POWER_AUTO = 5
ID_POWER_FORCE = 6
ID_POWER_PAUSE = 7
ID_SEP_2 = 8
ID_REAUTH = 9
ID_SEP_3 = 10
ID_QUIT = 11

SNI_INTROSPECTION_XML = """
<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="u" access="read"/>
    <property name="IconThemePath" type="s" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="OverlayIconName" type="s" access="read"/>
    <property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionIconName" type="s" access="read"/>
    <property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionMovieName" type="s" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <method name="ContextMenu">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Activate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="SecondaryActivate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Scroll">
      <arg name="delta" type="i" direction="in"/>
      <arg name="orientation" type="s" direction="in"/>
    </method>
    <signal name="NewTitle"/>
    <signal name="NewIcon"/>
    <signal name="NewAttentionIcon"/>
    <signal name="NewOverlayIcon"/>
    <signal name="NewToolTip"/>
    <signal name="NewStatus">
      <arg name="status" type="s"/>
    </signal>
  </interface>
</node>
"""

DBUSMENU_INTROSPECTION_XML = """
<node>
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout">
      <arg name="parentId" type="i" direction="in"/>
      <arg name="recursionDepth" type="i" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="revision" type="u" direction="out"/>
      <arg name="layout" type="(ia{sv}av)" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="properties" type="a(ia{sv})" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg name="id" type="i" direction="in"/>
      <arg name="name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Event">
      <arg name="id" type="i" direction="in"/>
      <arg name="eventId" type="s" direction="in"/>
      <arg name="data" type="v" direction="in"/>
      <arg name="timestamp" type="u" direction="in"/>
    </method>
    <method name="EventGroup">
      <arg name="events" type="a(isvu)" direction="in"/>
      <arg name="idErrors" type="ai" direction="out"/>
    </method>
    <method name="AboutToShow">
      <arg name="id" type="i" direction="in"/>
      <arg name="needUpdate" type="b" direction="out"/>
    </method>
    <method name="AboutToShowGroup">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="updatesNeeded" type="ai" direction="out"/>
      <arg name="idErrors" type="ai" direction="out"/>
    </method>
    <signal name="ItemsPropertiesUpdated">
      <arg name="updatedProps" type="a(ia{sv})"/>
      <arg name="removedProps" type="a(ias)"/>
    </signal>
    <signal name="LayoutUpdated">
      <arg name="revision" type="u"/>
      <arg name="parent" type="i"/>
    </signal>
    <signal name="ItemActivationRequested">
      <arg name="id" type="i"/>
      <arg name="timestamp" type="u"/>
    </signal>
  </interface>
</node>
"""


def _default_icon_theme_path() -> str:
    xdg_data_home = os.environ.get(
        "XDG_DATA_HOME", os.path.expanduser("~/.local/share")
    )
    return os.path.join(xdg_data_home, "drivesync", "icons")


def status_to_icon_name(status: DaemonStatus) -> str:
    """Map daemon status to a DriveSync SVG icon name."""
    if not status.connected:
        return "drivesync-error"
    if status.state in ("needs_auth", "error"):
        return "drivesync-error"
    if status.state == "paused":
        return "drivesync-paused"
    if status.state == "syncing" or status.pending_count > 0:
        return "drivesync-syncing"
    return "drivesync-synced"


def status_to_tooltip(status: DaemonStatus) -> str:
    """Build a human-readable Italian tooltip for the tray icon."""
    if not status.connected:
        return "DriveSync — Demone non raggiungibile"
    if status.state == "needs_auth":
        return "DriveSync — Login Google richiesto"
    detail = status.detail or status.state
    base = f"DriveSync — {detail}"
    if status.pending_count > 0:
        return f"{base} ({status.pending_count} file in coda)"
    return base


def _variant_props(props: dict[str, Any]) -> dict[str, GLib.Variant]:
    out: dict[str, GLib.Variant] = {}
    for key, val in props.items():
        if isinstance(val, bool):
            out[key] = GLib.Variant("b", val)
        elif isinstance(val, int):
            out[key] = GLib.Variant("i", val)
        elif isinstance(val, str):
            out[key] = GLib.Variant("s", val)
    return out


class StatusNotifierTray:
    """Session D-Bus StatusNotifierItem + DBusMenu implementation."""

    _instance_counter = 0

    def __init__(
        self,
        *,
        on_toggle_window: Callable[[], None],
        on_show_window: Callable[[], None],
        on_open_folder: Callable[[], None],
        on_reauth: Callable[[], None],
        on_power_mode: Callable[[str], None],
        on_quit: Callable[[], None],
    ) -> None:
        self._on_toggle_window = on_toggle_window
        self._on_show_window = on_show_window
        self._on_open_folder = on_open_folder
        self._on_reauth = on_reauth
        self._on_power_mode = on_power_mode
        self._on_quit = on_quit

        self._status = DaemonStatus()
        self._revision = 1
        self._icon_theme_path = _default_icon_theme_path()

        self._conn: Gio.DBusConnection | None = None
        self._sni_reg_id = 0
        self._menu_reg_id = 0
        self._name_owner_id = 0
        self._watcher_watch_id = 0

        StatusNotifierTray._instance_counter += 1
        self._bus_name = (
            f"org.kde.StatusNotifierItem-{os.getpid()}-{StatusNotifierTray._instance_counter}"
        )

        self._setup_dbus()

    def _setup_dbus(self) -> None:
        try:
            self._conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        except GLib.Error as exc:
            LOG.warning("Session D-Bus unavailable for tray icon: %s", exc)
            self._conn = None
            return

        sni_node = Gio.DBusNodeInfo.new_for_xml(SNI_INTROSPECTION_XML)
        menu_node = Gio.DBusNodeInfo.new_for_xml(DBUSMENU_INTROSPECTION_XML)

        self._sni_reg_id = self._conn.register_object(
            SNI_PATH,
            sni_node.interfaces[0],
            self._handle_sni_method,
            self._handle_sni_get_property,
            None,
        )
        self._menu_reg_id = self._conn.register_object(
            MENU_PATH,
            menu_node.interfaces[0],
            self._handle_menu_method,
            self._handle_menu_get_property,
            None,
        )

        self._name_owner_id = Gio.bus_own_name_on_connection(
            self._conn,
            self._bus_name,
            Gio.BusNameOwnerFlags.NONE,
            self._on_name_acquired,
            None,
        )
        self._watcher_watch_id = Gio.bus_watch_name_on_connection(
            self._conn,
            WATCHER_NAME,
            Gio.BusNameWatcherFlags.NONE,
            self._on_watcher_appeared,
            None,
        )

    def _on_name_acquired(self, _conn: Gio.DBusConnection, _name: str) -> None:
        self._register_with_watcher()

    def _on_watcher_appeared(
        self, _conn: Gio.DBusConnection, _name: str, _owner: str
    ) -> None:
        self._register_with_watcher()

    def _register_with_watcher(self) -> None:
        if self._conn is None:
            return
        self._conn.call(
            WATCHER_NAME,
            WATCHER_PATH,
            WATCHER_IFACE,
            "RegisterStatusNotifierItem",
            GLib.Variant("(s)", (self._bus_name,)),
            None,
            Gio.DBusCallFlags.NONE,
            2000,
            None,
            self._on_register_done,
        )

    def _on_register_done(self, conn: Gio.DBusConnection, result: Gio.AsyncResult) -> None:
        try:
            conn.call_finish(result)
        except GLib.Error as exc:
            LOG.debug("RegisterStatusNotifierItem failed: %s", exc)

    def close(self) -> None:
        if self._watcher_watch_id:
            Gio.bus_unwatch_name(self._watcher_watch_id)
            self._watcher_watch_id = 0
        if self._name_owner_id:
            Gio.bus_unown_name(self._name_owner_id)
            self._name_owner_id = 0
        if self._conn is not None:
            if self._sni_reg_id:
                self._conn.unregister_object(self._sni_reg_id)
                self._sni_reg_id = 0
            if self._menu_reg_id:
                self._conn.unregister_object(self._menu_reg_id)
                self._menu_reg_id = 0
            self._conn = None

    def update(self, status: DaemonStatus) -> None:
        """Update icon, tooltip, and menu items from daemon status."""
        if self._revision > 1 and status == self._status:
            return
        self._status = status
        self._revision += 1

        if self._conn is None:
            return

        sni_status = self._sni_status()
        for signal_name, params in (
            ("NewIcon", None),
            ("NewToolTip", None),
            ("NewStatus", GLib.Variant("(s)", (sni_status,))),
        ):
            try:
                self._conn.emit_signal(
                    None, SNI_PATH, SNI_IFACE, signal_name, params
                )
            except GLib.Error as exc:
                LOG.debug("Failed to emit SNI signal %s: %s", signal_name, exc)

        updated_props = [
            (item_id, _variant_props(props))
            for item_id, props in self._build_menu_items()
            if props.get("type") != "separator"
        ]
        try:
            self._conn.emit_signal(
                None,
                MENU_PATH,
                MENU_IFACE,
                "ItemsPropertiesUpdated",
                GLib.Variant("(a(ia{sv})a(ias))", (updated_props, [])),
            )
        except GLib.Error as exc:
            LOG.debug("Failed to emit ItemsPropertiesUpdated: %s", exc)

    def _sni_status(self) -> str:
        if not self._status.connected or self._status.state in ("needs_auth", "error"):
            return "NeedsAttention"
        return "Active"

    # ------------------------------------------------------------------
    # StatusNotifierItem D-Bus handlers
    # ------------------------------------------------------------------

    def _handle_sni_method(
        self,
        _conn: Any,
        _sender: Any,
        _object_path: str,
        _interface_name: str,
        method_name: str,
        _parameters: GLib.Variant,
        invocation: Any,
    ) -> None:
        if method_name in ("Activate", "SecondaryActivate"):
            self._on_toggle_window()
        invocation.return_value(None)

    def _handle_sni_get_property(
        self,
        _conn: Any,
        _sender: Any,
        _object_path: str,
        _interface_name: str,
        property_name: str,
    ) -> GLib.Variant | None:
        icon_name = status_to_icon_name(self._status)
        tooltip = status_to_tooltip(self._status)
        props: dict[str, GLib.Variant] = {
            "Category": GLib.Variant("s", "ApplicationStatus"),
            "Id": GLib.Variant("s", "drivesync-gnome"),
            "Title": GLib.Variant("s", "DriveSync"),
            "Status": GLib.Variant("s", self._sni_status()),
            "WindowId": GLib.Variant("u", 0),
            "IconThemePath": GLib.Variant("s", self._icon_theme_path),
            "IconName": GLib.Variant("s", icon_name),
            "IconPixmap": GLib.Variant("a(iiay)", []),
            "OverlayIconName": GLib.Variant("s", ""),
            "OverlayIconPixmap": GLib.Variant("a(iiay)", []),
            "AttentionIconName": GLib.Variant("s", ""),
            "AttentionIconPixmap": GLib.Variant("a(iiay)", []),
            "AttentionMovieName": GLib.Variant("s", ""),
            "ToolTip": GLib.Variant("(sa(iiay)ss)", (icon_name, [], "DriveSync", tooltip)),
            "ItemIsMenu": GLib.Variant("b", False),
            "Menu": GLib.Variant("o", MENU_PATH),
        }
        return props.get(property_name)

    # ------------------------------------------------------------------
    # DBusMenu layout & handlers
    # ------------------------------------------------------------------

    def _build_menu_items(self) -> list[tuple[int, dict[str, Any]]]:
        st = self._status
        mode = st.power_mode if st.connected else "auto"
        has_root = bool(st.sync_root)

        if not st.connected:
            status_label = "Stato: Demone offline"
        elif st.state == "needs_auth":
            status_label = "Stato: Login Google richiesto"
        elif st.pending_count > 0:
            status_label = f"Stato: {st.detail or st.state} ({st.pending_count} in coda)"
        else:
            status_label = f"Stato: {st.detail or st.state}"

        items: list[tuple[int, dict[str, Any]]] = [
            (ID_STATUS, {"label": status_label, "enabled": False}),
            (ID_SHOW, {"label": "Apri DriveSync", "enabled": True}),
            (ID_OPEN_FOLDER, {"label": "Apri cartella sincronizzata", "enabled": has_root}),
            (ID_SEP_1, {"type": "separator"}),
            (
                ID_POWER_AUTO,
                {
                    "label": "Sincronizzazione automatica",
                    "enabled": st.connected,
                    "toggle-type": "radio",
                    "toggle-state": 1 if mode == "auto" else 0,
                },
            ),
            (
                ID_POWER_FORCE,
                {
                    "label": "Forza sincronizzazione (anche a batteria)",
                    "enabled": st.connected,
                    "toggle-type": "radio",
                    "toggle-state": 1 if mode == "force" else 0,
                },
            ),
            (
                ID_POWER_PAUSE,
                {
                    "label": "Metti in pausa",
                    "enabled": st.connected,
                    "toggle-type": "radio",
                    "toggle-state": 1 if mode == "pause" else 0,
                },
            ),
            (ID_SEP_2, {"type": "separator"}),
            (ID_REAUTH, {"label": "Accedi / Riautentica Google...", "enabled": st.connected}),
            (ID_SEP_3, {"type": "separator"}),
            (ID_QUIT, {"label": "Esci", "enabled": True}),
        ]
        return items

    def _filter_props(
        self, props: dict[str, Any], property_names: list[str]
    ) -> dict[str, GLib.Variant]:
        if property_names:
            filtered = {k: v for k, v in props.items() if k in property_names}
        else:
            filtered = props
        return _variant_props(filtered)

    def _build_layout_tuple(
        self, parent_id: int, recursion_depth: int, property_names: list[str]
    ) -> tuple[int, dict[str, GLib.Variant], list[GLib.Variant]]:
        items = self._build_menu_items()
        if parent_id == ID_ROOT:
            children: list[GLib.Variant] = []
            if recursion_depth != 0:
                for item_id, props in items:
                    vprops = self._filter_props(props, property_names)
                    children.append(GLib.Variant("(ia{sv}av)", (item_id, vprops, [])))
            root_props = self._filter_props({"children-display": "submenu"}, property_names)
            return (ID_ROOT, root_props, children)

        for item_id, props in items:
            if item_id == parent_id:
                vprops = self._filter_props(props, property_names)
                return (item_id, vprops, [])
        return (parent_id, {}, [])

    def _trigger_menu_item(self, item_id: int) -> None:
        if item_id == ID_SHOW:
            self._on_show_window()
        elif item_id == ID_OPEN_FOLDER:
            self._on_open_folder()
        elif item_id == ID_REAUTH:
            self._on_reauth()
        elif item_id == ID_POWER_AUTO:
            self._on_power_mode("auto")
        elif item_id == ID_POWER_FORCE:
            self._on_power_mode("force")
        elif item_id == ID_POWER_PAUSE:
            self._on_power_mode("pause")
        elif item_id == ID_QUIT:
            self._on_quit()

    def _handle_menu_method(
        self,
        _conn: Any,
        _sender: Any,
        _object_path: str,
        _interface_name: str,
        method_name: str,
        parameters: GLib.Variant,
        invocation: Any,
    ) -> None:
        if method_name == "GetLayout":
            parent_id, recursion_depth, prop_names = parameters.unpack()
            layout = self._build_layout_tuple(parent_id, recursion_depth, list(prop_names))
            invocation.return_value(
                GLib.Variant("(u(ia{sv}av))", (self._revision, layout))
            )
        elif method_name == "GetGroupProperties":
            ids, prop_names = parameters.unpack()
            item_map = dict(self._build_menu_items())
            result_rows = []
            for item_id in ids:
                if item_id in item_map:
                    result_rows.append(
                        (item_id, self._filter_props(item_map[item_id], list(prop_names)))
                    )
            invocation.return_value(GLib.Variant("(a(ia{sv}))", (result_rows,)))
        elif method_name == "GetProperty":
            item_id, prop_name = parameters.unpack()
            item_map = dict(self._build_menu_items())
            props = item_map.get(item_id, {})
            vprops = _variant_props(props)
            val = vprops.get(prop_name, GLib.Variant("s", ""))
            invocation.return_value(GLib.Variant("(v)", (val,)))
        elif method_name == "Event":
            item_id, event_id, _data, _timestamp = parameters.unpack()
            if event_id == "clicked":
                self._trigger_menu_item(int(item_id))
            invocation.return_value(None)
        elif method_name == "EventGroup":
            (events,) = parameters.unpack()
            for item_id, event_id, _data, _timestamp in events:
                if event_id == "clicked":
                    self._trigger_menu_item(int(item_id))
            invocation.return_value(GLib.Variant("(ai)", ([],)))
        elif method_name == "AboutToShow":
            invocation.return_value(GLib.Variant("(b)", (False,)))
        elif method_name == "AboutToShowGroup":
            invocation.return_value(GLib.Variant("(aiai)", ([], [])))
        else:
            invocation.return_value(None)

    def _handle_menu_get_property(
        self,
        _conn: Any,
        _sender: Any,
        _object_path: str,
        _interface_name: str,
        property_name: str,
    ) -> GLib.Variant | None:
        props: dict[str, GLib.Variant] = {
            "Version": GLib.Variant("u", 3),
            "TextDirection": GLib.Variant("s", "ltr"),
            "Status": GLib.Variant("s", "normal"),
            "IconThemePath": GLib.Variant("as", [self._icon_theme_path]),
        }
        return props.get(property_name)
