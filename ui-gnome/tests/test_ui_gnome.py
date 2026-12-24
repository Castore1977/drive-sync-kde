"""Unit tests for the DriveSync GNOME (GTK4/Libadwaita) UI."""

from __future__ import annotations

from pathlib import Path
import sys
import unittest

UI_GNOME_DIR = Path(__file__).resolve().parents[1]
if str(UI_GNOME_DIR) not in sys.path:
    sys.path.insert(0, str(UI_GNOME_DIR))

from gi.repository import GLib  # noqa: E402

from drivesync_gnome.app import (  # noqa: E402
    filter_activity_items,
    format_bytes,
    format_direction,
)
from drivesync_gnome.dbus_client import ActivityItem, DaemonStatus  # noqa: E402
from drivesync_gnome.tray import (  # noqa: E402
    ID_POWER_AUTO,
    ID_POWER_FORCE,
    ID_POWER_PAUSE,
    ID_QUIT,
    ID_REAUTH,
    StatusNotifierTray,
    status_to_icon_name,
    status_to_tooltip,
)


class FakeInvocation:
    def __init__(self) -> None:
        self.returned: GLib.Variant | None = None

    def return_value(self, val: GLib.Variant | None) -> None:
        self.returned = val


class DriveSyncGnomeTests(unittest.TestCase):
    def test_format_helpers(self) -> None:
        self.assertEqual(format_bytes(0), "-")
        self.assertEqual(format_bytes(512), "512 B")
        self.assertEqual(format_bytes(2048), "2.0 KB")
        self.assertEqual(format_bytes(5 * 1024 * 1024), "5.0 MB")
        self.assertEqual(format_direction("up"), "↑ Upload")
        self.assertEqual(format_direction("down"), "↓ Download")
        self.assertEqual(format_direction("conflict"), "⚠ Conflitto")

    def test_filter_activity_items(self) -> None:
        items = [
            ActivityItem(100, "a.txt", "up", "ok", 10, ""),
            ActivityItem(101, "b.txt", "down", "ok", 20, ""),
            ActivityItem(102, "c.txt", "up", "error", 30, "fail"),
            ActivityItem(103, "d.txt", "conflict", "warning", 40, "dup"),
        ]
        filtered, up_c, down_c, err_c = filter_activity_items(items, "all")
        self.assertEqual(len(filtered), 4)
        self.assertEqual((up_c, down_c, err_c), (2, 1, 1))

        filtered_up, *_ = filter_activity_items(items, "up")
        self.assertEqual([i.rel_path for i in filtered_up], ["a.txt", "c.txt"])

        filtered_err, *_ = filter_activity_items(items, "error")
        self.assertEqual([i.rel_path for i in filtered_err], ["c.txt"])

        filtered_sp, *_ = filter_activity_items(items, "special")
        self.assertEqual([i.rel_path for i in filtered_sp], ["d.txt"])

    def test_tray_icon_and_tooltip_mapping(self) -> None:
        self.assertEqual(status_to_icon_name(DaemonStatus(connected=False)), "drivesync-error")
        self.assertEqual(
            status_to_icon_name(DaemonStatus(connected=True, state="needs_auth")),
            "drivesync-error",
        )
        self.assertEqual(
            status_to_icon_name(DaemonStatus(connected=True, state="paused")),
            "drivesync-paused",
        )
        self.assertEqual(
            status_to_icon_name(DaemonStatus(connected=True, state="active", pending_count=3)),
            "drivesync-syncing",
        )
        self.assertEqual(
            status_to_icon_name(DaemonStatus(connected=True, state="active", pending_count=0)),
            "drivesync-synced",
        )
        self.assertIn(
            "3 file in coda",
            status_to_tooltip(DaemonStatus(connected=True, detail="Attivo", pending_count=3)),
        )

    def test_dbusmenu_get_layout_and_actions(self) -> None:
        events: list[str] = []
        tray = StatusNotifierTray(
            on_toggle_window=lambda: events.append("toggle"),
            on_show_window=lambda: events.append("show"),
            on_open_folder=lambda: events.append("open"),
            on_reauth=lambda: events.append("reauth"),
            on_power_mode=lambda m: events.append(f"power:{m}"),
            on_quit=lambda: events.append("quit"),
        )
        try:
            tray.update(
                DaemonStatus(
                    connected=True,
                    state="active",
                    detail="Attivo",
                    sync_root="/tmp/drive",
                    power_mode="force",
                    pending_count=0,
                )
            )

            inv = FakeInvocation()
            tray._handle_menu_method(
                None,
                None,
                "/MenuBar",
                "com.canonical.dbusmenu",
                "GetLayout",
                GLib.Variant("(iias)", (0, -1, [])),
                inv,
            )
            self.assertIsNotNone(inv.returned)
            assert inv.returned is not None
            rev, layout = inv.returned.unpack()
            self.assertGreaterEqual(rev, 2)
            root_id, _root_props, children = layout
            self.assertEqual(root_id, 0)
            self.assertGreaterEqual(len(children), 6)

            tray._trigger_menu_item(ID_REAUTH)
            tray._trigger_menu_item(ID_POWER_AUTO)
            tray._trigger_menu_item(ID_POWER_FORCE)
            tray._trigger_menu_item(ID_POWER_PAUSE)
            tray._trigger_menu_item(ID_QUIT)
            self.assertEqual(
                events,
                ["reauth", "power:auto", "power:force", "power:pause", "quit"],
            )
        finally:
            tray.close()

    def test_tray_update_emits_items_properties_updated(self) -> None:
        emitted: list[tuple[str, str, GLib.Variant | None]] = []

        class FakeConn:
            def emit_signal(self, _dest, _path, iface, name, params) -> None:
                emitted.append((iface, name, params))

            def unregister_object(self, _reg_id) -> None:
                pass

        tray = StatusNotifierTray(
            on_toggle_window=lambda: None,
            on_show_window=lambda: None,
            on_open_folder=lambda: None,
            on_reauth=lambda: None,
            on_power_mode=lambda _m: None,
            on_quit=lambda: None,
        )
        try:
            tray.close()
            tray._conn = FakeConn()  # type: ignore[assignment]
            tray.update(
                DaemonStatus(
                    connected=True,
                    state="paused",
                    detail="In pausa (batteria / risparmio)",
                    sync_root="/tmp/drive",
                    power_mode="auto",
                    pending_count=2,
                )
            )
            prop_signals = [
                params for iface, name, params in emitted
                if iface == "com.canonical.dbusmenu" and name == "ItemsPropertiesUpdated"
            ]
            self.assertEqual(len(prop_signals), 1)
            assert prop_signals[0] is not None
            updated_rows, removed_rows = prop_signals[0].unpack()
            self.assertEqual(removed_rows, [])
            by_id = dict(updated_rows)
            self.assertEqual(by_id[ID_POWER_AUTO]["toggle-state"], 1)
            self.assertEqual(by_id[ID_POWER_FORCE]["toggle-state"], 0)
            self.assertEqual(by_id[ID_POWER_PAUSE]["toggle-state"], 0)
        finally:
            tray._conn = None


if __name__ == "__main__":
    unittest.main()
