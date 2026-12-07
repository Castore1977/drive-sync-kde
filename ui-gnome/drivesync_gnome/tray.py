"""Pure-D-Bus StatusNotifierItem + com.canonical.dbusmenu tray icon for GNOME.

Works with GNOME's AppIndicator extension (appindicatorsupport@rgcjonas.gmail.com)
with zero GTK3 or Qt6 dependencies.
"""

from __future__ import annotations

import logging
import os
from typing import Callable

import gi

gi.require_version("Gio", "2.0")
gi.require_version("GLib", "2.0")

from gi.repository import Gio, GLib  # noqa: E402

from .dbus_client import DaemonStatus

LOG = logging.getLogger("drivesync.gnome.tray")

SNI_PATH = "/StatusNotifierItem"
MENU_PATH = "/MenuBar"
WATCHER_NAME = "org.kde.StatusNotifierWatcher"
WATCHER_PATH = "/StatusNotifierWatcher"
WATCHER_IFACE = "org.kde.StatusNotifierWatcher"

SNI_XML = """
<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="i" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconThemePath" type="s" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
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
    <signal name="NewToolTip"/>
    <signal name="NewStatus">
      <arg name="status" type="s"/>
    </signal>
  </interface>
</node>
"""

DBUSMENU_XML = """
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
    <signal name="LayoutUpdated">
      <arg name="revision" type="u"/>
      <arg name="parent" type="i"/>
    </signal>
  </interface>
</node>
"""

ID_STATUS = 1
ID_REAUTH = 2
ID_SEP1 = 3
ID_SHOW = 4
ID_OPEN_DIR = 5
ID_POWER_SUB = 6
ID_POWER_AUTO = 61
ID_POWER_FORCE = 62
ID_POWER_PAUSE = 63
ID_SEP2 = 7
ID_QUIT = 8


def status_to_icon_name(status: DaemonStatus) -> str:
    """Choose the best emblem/status icon name for the current daemon status."""
    if not status.connected or status.state == "needs_auth":
        return "drivesync-error"
    if status.state == "paused":
        return "drivesync-paused"
    if status.pending_count > 0:
        return "drivesync-syncing"
    return "drivesync-synced"


def status_to_tooltip(status: DaemonStatus) -> str:
    if not status.connected:
        return "DriveSync — Demone offline"
    if status.state == "needs_auth":
        return "DriveSync — Login Google richiesto"
    return f"DriveSync — {status.detail} ({status.pending_count} file in coda)"


class StatusNotifierTray:
    """Exports StatusNotifierItem + DBusMenu on the session bus."""

    def __init__(
        self,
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
        self._icon_name = "drivesync-synced"
        self._tooltip = "DriveSync — Avvio..."
        self._revision = 1

        xdg_data = os.environ.get("XDG_DATA_HOME", os.path.expanduser("~/.local/share"))
        emblems_dir = os.path.join(xdg_data, "icons", "hicolor", "scalable", "emblems")
        self._icon_theme_path = emblems_dir if os.path.isdir(emblems_dir) else ""

        self._conn: Gio.DBusConnection | None = None
        self._sni_reg_id = 0
        self._menu_reg_id = 0
        self._watcher_watch_id = 0

        try:
            self._conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            sni_info = Gio.DBusNodeInfo.new_for_xml(SNI_XML)
            menu_info = Gio.DBusNodeInfo.new_for_xml(DBUSMENU_XML)

            self._sni_reg_id = self._conn.register_object(
                SNI_PATH,
                sni_info.interfaces[0],
                self._handle_sni_method,
                self._handle_sni_get_prop,
                None,
            )
            self._menu_reg_id = self._conn.register_object(
                MENU_PATH,
                menu_info.interfaces[0],
                self._handle_menu_method,
                self._handle_menu_get_prop,
                None,
            )
            self._watcher_watch_id = Gio.bus_watch_name_on_connection(
                self._conn,
                WATCHER_NAME,
                Gio.BusNameWatcherFlags.NONE,
                self._on_watcher_appeared,
                None,
            )
        except GLib.Error as exc:
            LOG.warning("Unable to register StatusNotifierItem: %s", exc)

    def close(self) -> None:
        if self._watcher_watch_id:
            Gio.bus_unwatch_name(self._watcher_watch_id)
            self._watcher_watch_id = 0
        if self._conn is not None:
            if self._sni_reg_id:
                self._conn.unregister_object(self._sni_reg_id)
                self._sni_reg_id = 0
            if self._menu_reg_id:
                self._conn.unregister_object(self._menu_reg_id)
                self._menu_reg_id = 0

    def _on_watcher_appeared(
        self, conn: Gio.DBusConnection, _name: str, _owner: str
    ) -> None:
        unique_name = conn.get_unique_name()
        if not unique_name:
            return
        conn.call(
            WATCHER_NAME,
            WATCHER_PATH,
            WATCHER_IFACE,
            "RegisterStatusNotifierItem",
            GLib.Variant("(s)", (unique_name,)),
            None,
            Gio.DBusCallFlags.NONE,
            2000,
            None,
            None,
        )

    def update(self, status: DaemonStatus) -> None:
        self._status = status
        new_icon = status_to_icon_name(status)
        new_tip = status_to_tooltip(status)

        icon_changed = new_icon != self._icon_name
        tip_changed = new_tip != self._tooltip
        self._icon_name = new_icon
        self._tooltip = new_tip
        self._revision += 1

        if self._conn is None:
            return
        if icon_changed:
            self._conn.emit_signal(
                None, SNI_PATH, "org.kde.StatusNotifierItem", "NewIcon", None
            )
        if tip_changed:
            self._conn.emit_signal(
                None, SNI_PATH, "org.kde.StatusNotifierItem", "NewToolTip", None
            )
        self._conn.emit_signal(
            None,
            MENU_PATH,
            "com.canonical.dbusmenu",
            "LayoutUpdated",
            GLib.Variant("(ui)", (self._revision, 0)),
        )

    # ------------------------------------------------------------------
    # StatusNotifierItem D-Bus handlers
    # ------------------------------------------------------------------

    def _handle_sni_get_prop(
        self, _conn, _sender, _path, _iface, prop_name: str
    ) -> GLib.Variant | None:
        if prop_name == "Category":
            return GLib.Variant("s", "ApplicationStatus")
        if prop_name == "Id":
            return GLib.Variant("s", "drivesync")
        if prop_name == "Title":
            return GLib.Variant("s", "DriveSync")
        if prop_name == "Status":
            return GLib.Variant("s", "Active")
        if prop_name == "WindowId":
            return GLib.Variant("i", 0)
        if prop_name == "IconName":
            return GLib.Variant("s", self._icon_name)
        if prop_name == "IconThemePath":
            return GLib.Variant("s", self._icon_theme_path)
        if prop_name == "Menu":
            return GLib.Variant("o", MENU_PATH)
        if prop_name == "ItemIsMenu":
            return GLib.Variant("b", False)
        if prop_name == "ToolTip":
            return GLib.Variant(
                "(sa(iiay)ss)", (self._icon_name, [], "DriveSync", self._tooltip)
            )
        return None

    def _handle_sni_method(
        self, _conn, _sender, _path, _iface, method_name: str, _params, invocation
    ) -> None:
        if method_name in ("Activate", "SecondaryActivate"):
            GLib.idle_add(self._on_toggle_window)
        invocation.return_value(None)

    # ------------------------------------------------------------------
    # com.canonical.dbusmenu D-Bus handlers
    # ------------------------------------------------------------------

    def _build_menu_nodes(self) -> dict[int, tuple[dict[str, GLib.Variant], list[int]]]:
        reauth_label = (
            "⚠ LOGIN RICHIESTO — Accedi con Google"
            if self._status.state == "needs_auth"
            else "Riautentica Google (Browser)..."
        )
        mode = self._status.power_mode

        def _radio(label: str, active: bool) -> dict[str, GLib.Variant]:
            return {
                "label": GLib.Variant("s", label),
                "toggle-type": GLib.Variant("s", "radio"),
                "toggle-state": GLib.Variant("i", 1 if active else 0),
                "enabled": GLib.Variant("b", True),
                "visible": GLib.Variant("b", True),
            }

        return {
            0: (
                {"children-display": GLib.Variant("s", "submenu")},
                [
                    ID_STATUS,
                    ID_REAUTH,
                    ID_SEP1,
                    ID_SHOW,
                    ID_OPEN_DIR,
                    ID_POWER_SUB,
                    ID_SEP2,
                    ID_QUIT,
                ],
            ),
            ID_STATUS: (
                {
                    "label": GLib.Variant("s", self._tooltip),
                    "enabled": GLib.Variant("b", False),
                    "visible": GLib.Variant("b", True),
                },
                [],
            ),
            ID_REAUTH: (
                {
                    "label": GLib.Variant("s", reauth_label),
                    "enabled": GLib.Variant("b", True),
                    "visible": GLib.Variant("b", True),
                },
                [],
            ),
            ID_SEP1: ({"type": GLib.Variant("s", "separator"), "visible": GLib.Variant("b", True)}, []),
            ID_SHOW: (
                {
                    "label": GLib.Variant("s", "Mostra Coda e Impostazioni"),
                    "enabled": GLib.Variant("b", True),
                    "visible": GLib.Variant("b", True),
                },
                [],
            ),
            ID_OPEN_DIR: (
                {
                    "label": GLib.Variant("s", "Apri cartella in File"),
                    "enabled": GLib.Variant("b", bool(self._status.sync_root)),
                    "visible": GLib.Variant("b", True),
                },
                [],
            ),
            ID_POWER_SUB: (
                {
                    "label": GLib.Variant("s", "Energia & Sync"),
                    "children-display": GLib.Variant("s", "submenu"),
                    "enabled": GLib.Variant("b", True),
                    "visible": GLib.Variant("b", True),
                },
                [ID_POWER_AUTO, ID_POWER_FORCE, ID_POWER_PAUSE],
            ),
            ID_POWER_AUTO: (_radio("Auto (Power-Aware)", mode == "auto"), []),
            ID_POWER_FORCE: (_radio("Forza Attivo", mode == "force"), []),
            ID_POWER_PAUSE: (_radio("Pausa", mode == "pause"), []),
            ID_SEP2: ({"type": GLib.Variant("s", "separator"), "visible": GLib.Variant("b", True)}, []),
            ID_QUIT: (
                {
                    "label": GLib.Variant("s", "Esci"),
                    "enabled": GLib.Variant("b", True),
                    "visible": GLib.Variant("b", True),
                },
                [],
            ),
        }

    def _serialize_node_tuple(
        self,
        nodes: dict[int, tuple[dict[str, GLib.Variant], list[int]]],
        node_id: int,
        depth: int,
    ) -> tuple[int, dict[str, GLib.Variant], list[GLib.Variant]]:
        props, children_ids = nodes.get(node_id, ({}, []))
        children_variants: list[GLib.Variant] = []
        if depth != 0:
            next_depth = depth - 1 if depth > 0 else -1
            for cid in children_ids:
                child_tuple = self._serialize_node_tuple(nodes, cid, next_depth)
                children_variants.append(GLib.Variant("(ia{sv}av)", child_tuple))
        return (node_id, props, children_variants)

    def _handle_menu_get_prop(
        self, _conn, _sender, _path, _iface, prop_name: str
    ) -> GLib.Variant | None:
        if prop_name == "Version":
            return GLib.Variant("u", 3)
        if prop_name == "TextDirection":
            return GLib.Variant("s", "ltr")
        if prop_name == "Status":
            return GLib.Variant("s", "normal")
        if prop_name == "IconThemePath":
            paths = [self._icon_theme_path] if self._icon_theme_path else []
            return GLib.Variant("as", paths)
        return None

    def _trigger_menu_item(self, item_id: int) -> None:
        if item_id == ID_REAUTH:
            self._on_reauth()
        elif item_id == ID_SHOW:
            self._on_show_window()
        elif item_id == ID_OPEN_DIR:
            self._on_open_folder()
        elif item_id == ID_POWER_AUTO:
            self._on_power_mode("auto")
        elif item_id == ID_POWER_FORCE:
            self._on_power_mode("force")
        elif item_id == ID_POWER_PAUSE:
            self._on_power_mode("pause")
        elif item_id == ID_QUIT:
            self._on_quit()

    def _handle_menu_method(
        self, _conn, _sender, _path, _iface, method_name: str, params, invocation
    ) -> None:
        nodes = self._build_menu_nodes()
        if method_name == "GetLayout":
            parent_id, depth, _prop_names = params.unpack()
            layout_tuple = self._serialize_node_tuple(nodes, int(parent_id), int(depth))
            invocation.return_value(
                GLib.Variant("(u(ia{sv}av))", (self._revision, layout_tuple))
            )
            return

        if method_name == "GetGroupProperties":
            ids, _prop_names = params.unpack()
            result = [(int(i), nodes[int(i)][0]) for i in ids if int(i) in nodes]
            invocation.return_value(GLib.Variant("(a(ia{sv}))", (result,)))
            return

        if method_name == "GetProperty":
            item_id, name = params.unpack()
            props = nodes.get(int(item_id), ({}, []))[0]
            val = props.get(name, GLib.Variant("s", ""))
            invocation.return_value(GLib.Variant("(v)", (val,)))
            return

        if method_name == "Event":
            item_id, event_id, _data, _ts = params.unpack()
            if event_id == "clicked":
                GLib.idle_add(self._trigger_menu_item, int(item_id))
            invocation.return_value(None)
            return

        if method_name == "EventGroup":
            (events,) = params.unpack()
            for item_id, event_id, _data, _ts in events:
                if event_id == "clicked":
                    GLib.idle_add(self._trigger_menu_item, int(item_id))
            invocation.return_value(GLib.Variant("(ai)", ([],)))
            return

        if method_name == "AboutToShow":
            invocation.return_value(GLib.Variant("(b)", (False,)))
            return

        if method_name == "AboutToShowGroup":
            invocation.return_value(GLib.Variant("(aiai)", ([], [])))
            return

        invocation.return_value(None)
