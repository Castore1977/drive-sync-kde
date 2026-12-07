"""Unit tests for the DriveSync Nautilus extension.

Runs without Nautilus installed by stubbing ``gi.repository.Nautilus`` while
using real ``GLib``/``Gio`` types when available.
"""

from __future__ import annotations

import enum
import importlib.util
from pathlib import Path
import sys
import types
import unittest


class _FakeOperationResult(enum.IntEnum):
    COMPLETE = 0
    FAILED = 1
    IN_PROGRESS = 2


class _FakeInfoProvider:
    pass


class _FakeLocation:
    def __init__(self, path: str | None) -> None:
        self._path = path

    def get_path(self) -> str | None:
        return self._path


class _FakeFileInfo:
    def __init__(self, path: str | None, scheme: str = "file") -> None:
        self._scheme = scheme
        self._location = _FakeLocation(path) if path is not None else None
        self.emblems: list[str] = []
        self.invalidated: int = 0

    def get_uri_scheme(self) -> str:
        return self._scheme

    def get_location(self) -> _FakeLocation | None:
        return self._location

    def add_emblem(self, emblem: str) -> None:
        self.emblems.append(emblem)

    def invalidate_extension_info(self) -> None:
        self.invalidated += 1


class _FakeVariant:
    def __init__(self, value: tuple) -> None:
        self._value = value

    def unpack(self) -> tuple:
        return self._value


class _FakeProxy:
    def __init__(self) -> None:
        self.calls: list[tuple[str, object, object, object]] = []
        self.signals: dict[str, object] = {}

    def connect(self, name: str, callback: object) -> None:
        self.signals[name] = callback

    def call(
        self,
        method_name: str,
        parameters: object,
        _flags: object,
        _timeout: int,
        cancellable: object,
        callback: object,
    ) -> None:
        self.calls.append((method_name, parameters, cancellable, callback))

    def call_finish(self, result: object) -> _FakeVariant:
        return result  # type: ignore[return-value]


def _load_extension_module():
    """Load drivesync_nautilus.py with a stubbed Nautilus GI namespace."""
    import gi
    from gi.repository import Gio, GLib, GObject

    orig_require_version = gi.require_version

    def _patched_require_version(namespace: str, version: str) -> None:
        if namespace == "Nautilus":
            assert version in ("4.0", "4.1")
            return
        orig_require_version(namespace, version)

    fake_nautilus = types.ModuleType("gi.repository.Nautilus")
    fake_nautilus.InfoProvider = _FakeInfoProvider  # type: ignore[attr-defined]
    fake_nautilus.FileInfo = _FakeFileInfo  # type: ignore[attr-defined]
    fake_nautilus.OperationResult = _FakeOperationResult  # type: ignore[attr-defined]
    fake_nautilus.completed_calls = []  # type: ignore[attr-defined]

    def _complete_invoke(closure, provider, handle, result) -> None:
        fake_nautilus.completed_calls.append((closure, provider, handle, result))

    fake_nautilus.info_provider_update_complete_invoke = _complete_invoke  # type: ignore[attr-defined]

    import gi.repository as gi_repo

    gi.require_version = _patched_require_version  # type: ignore[assignment]
    setattr(gi_repo, "Nautilus", fake_nautilus)
    sys.modules["gi.repository.Nautilus"] = fake_nautilus

    orig_bus_watch = Gio.bus_watch_name
    Gio.bus_watch_name = lambda *args, **kwargs: 42  # type: ignore[assignment]

    try:
        mod_path = Path(__file__).resolve().parents[1] / "drivesync_nautilus.py"
        spec = importlib.util.spec_from_file_location("drivesync_nautilus", mod_path)
        assert spec and spec.loader
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod, fake_nautilus, GLib
    finally:
        gi.require_version = orig_require_version  # type: ignore[assignment]
        Gio.bus_watch_name = orig_bus_watch  # type: ignore[assignment]


MOD, FAKE_NAUTILUS, GLIB = _load_extension_module()


class DriveSyncNautilusTests(unittest.TestCase):
    def setUp(self) -> None:
        FAKE_NAUTILUS.completed_calls.clear()
        self.provider = MOD.DriveSyncOverlayProvider()
        self.proxy = _FakeProxy()
        self.provider._proxy = self.proxy
        self.provider._daemon_available = True
        self.provider._has_custom_icons = True
        self.provider._sync_root = "/home/user/Drive"

    def test_badge_mapping_custom_and_fallback(self) -> None:
        self.assertEqual(MOD.badge_to_emblem("synced", True), "drivesync-synced")
        self.assertEqual(MOD.badge_to_emblem("syncing", True), "drivesync-syncing")
        self.assertEqual(MOD.badge_to_emblem("pending", True), "drivesync-syncing")
        self.assertEqual(MOD.badge_to_emblem("error", True), "drivesync-error")
        self.assertEqual(MOD.badge_to_emblem("paused", True), "drivesync-paused")
        self.assertIsNone(MOD.badge_to_emblem("none", True))

        self.assertEqual(MOD.badge_to_emblem("synced", False), "emblem-default")
        self.assertEqual(MOD.badge_to_emblem("error", False), "emblem-important")

    def test_path_is_inside_root(self) -> None:
        self.assertTrue(MOD.path_is_inside_root("/home/user/Drive", "/home/user/Drive"))
        self.assertTrue(
            MOD.path_is_inside_root("/home/user/Drive/doc.pdf", "/home/user/Drive")
        )
        self.assertFalse(
            MOD.path_is_inside_root("/home/user/DriveOther/doc.pdf", "/home/user/Drive")
        )
        self.assertTrue(MOD.path_is_inside_root("/anywhere/file", None))

    def test_ignores_non_local_and_outside_sync_root(self) -> None:
        remote = _FakeFileInfo("/home/user/Drive/a.txt", scheme="sftp")
        res = self.provider.update_file_info_full(self.provider, 1, "c1", remote)
        self.assertEqual(res, FAKE_NAUTILUS.OperationResult.COMPLETE)
        self.assertEqual(self.proxy.calls, [])

        outside = _FakeFileInfo("/home/user/Downloads/a.txt")
        res = self.provider.update_file_info_full(self.provider, 2, "c2", outside)
        self.assertEqual(res, FAKE_NAUTILUS.OperationResult.COMPLETE)
        self.assertEqual(self.proxy.calls, [])

    def test_async_badge_fetch_caches_and_applies_emblem(self) -> None:
        finfo = _FakeFileInfo("/home/user/Drive/report.pdf")
        res = self.provider.update_file_info_full(self.provider, 10, "c10", finfo)
        self.assertEqual(res, FAKE_NAUTILUS.OperationResult.IN_PROGRESS)
        self.assertEqual(len(self.proxy.calls), 1)

        method, _params, _cancellable, callback = self.proxy.calls[0]
        self.assertEqual(method, "GetPathBadge")
        callback(self.proxy, _FakeVariant(("synced",)))

        self.assertEqual(finfo.emblems, ["drivesync-synced"])
        self.assertEqual(len(FAKE_NAUTILUS.completed_calls), 1)

        # Second call should be served synchronously from cache
        finfo2 = _FakeFileInfo("/home/user/Drive/report.pdf")
        res2 = self.provider.update_file_info_full(self.provider, 11, "c11", finfo2)
        self.assertEqual(res2, FAKE_NAUTILUS.OperationResult.COMPLETE)
        self.assertEqual(finfo2.emblems, ["drivesync-synced"])
        self.assertEqual(len(self.proxy.calls), 1)

    def test_cancel_update_skips_completion_callback(self) -> None:
        finfo = _FakeFileInfo("/home/user/Drive/big.zip")
        res = self.provider.update_file_info_full(self.provider, 20, "c20", finfo)
        self.assertEqual(res, FAKE_NAUTILUS.OperationResult.IN_PROGRESS)

        self.provider.cancel_update(self.provider, 20)
        _method, _params, _cancellable, callback = self.proxy.calls[0]
        callback(self.proxy, _FakeVariant(("syncing",)))

        self.assertEqual(finfo.emblems, [])
        self.assertEqual(FAKE_NAUTILUS.completed_calls, [])

    def test_dbus_signals_update_cache_and_invalidate(self) -> None:
        path = "/home/user/Drive/notes.md"
        finfo = _FakeFileInfo(path)
        self.provider._track_file(path, finfo)

        self.provider._on_dbus_signal(
            self.proxy, None, "PathBadgeChanged", _FakeVariant((path, "error"))
        )
        self.assertEqual(self.provider._cache[path], "error")
        self.assertEqual(finfo.invalidated, 1)

        self.provider._on_dbus_signal(
            self.proxy, None, "GlobalStateChanged", _FakeVariant(("paused",))
        )
        self.assertEqual(len(self.provider._cache), 0)
        self.assertEqual(finfo.invalidated, 2)


if __name__ == "__main__":
    unittest.main()
