"""Native GNOME (GTK4 + Libadwaita) UI for DriveSync."""

from __future__ import annotations

from datetime import datetime
import os
import subprocess
import sys
import time

import gi

gi.require_version("Gio", "2.0")
gi.require_version("GLib", "2.0")
gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")

from gi.repository import Adw, Gio, GLib, Gtk  # noqa: E402

from .dbus_client import ActivityItem, DaemonClient, DaemonStatus, RemoteFolder
from .tray import StatusNotifierTray

APP_ID = "org.drivesync.GnomeUI"

TIME_FILTERS: list[tuple[str, int]] = [
    ("Ultime 2 ore", 7200),
    ("Ultime 24 ore", 86400),
    ("Ultimi 7 giorni", 604800),
    ("Tutti i recenti (max 500)", 0),
]

DIR_FILTERS: list[tuple[str, str]] = [
    ("Tutte le azioni", "all"),
    ("↑ Solo Upload", "up"),
    ("↓ Solo Download", "down"),
    ("Eliminazioni & Conflitti", "special"),
    ("Solo Errori", "error"),
]


def format_bytes(num_bytes: int) -> str:
    if num_bytes <= 0:
        return "-"
    units = ("B", "KB", "MB", "GB", "TB")
    val = float(num_bytes)
    idx = 0
    while val >= 1024.0 and idx < len(units) - 1:
        val /= 1024.0
        idx += 1
    if idx == 0:
        return f"{num_bytes} B"
    return f"{val:.1f} {units[idx]}"


def format_direction(direction: str) -> str:
    return {
        "up": "↑ Upload",
        "down": "↓ Download",
        "delete_remote": "Cestino Drive",
        "delete_local": "Rimosso locale",
        "conflict": "⚠ Conflitto",
        "sync": "↻ Sync",
    }.get(direction, direction)


def format_timestamp(unix_secs: int) -> str:
    if unix_secs <= 0:
        return "-"
    dt = datetime.fromtimestamp(unix_secs)
    today = datetime.now().date()
    if dt.date() == today:
        return dt.strftime("%H:%M:%S")
    return dt.strftime("%d/%m %H:%M")


def filter_activity_items(
    items: list[ActivityItem], dir_filter: str
) -> tuple[list[ActivityItem], int, int, int]:
    filtered: list[ActivityItem] = []
    up_count = 0
    down_count = 0
    err_count = 0
    for it in items:
        if it.direction == "up":
            up_count += 1
        elif it.direction == "down":
            down_count += 1
        if it.outcome == "error":
            err_count += 1

        if dir_filter == "up":
            keep = it.direction == "up"
        elif dir_filter == "down":
            keep = it.direction == "down"
        elif dir_filter == "special":
            keep = it.direction in ("delete_remote", "delete_local", "conflict")
        elif dir_filter == "error":
            keep = it.outcome == "error"
        else:
            keep = True

        if keep:
            filtered.append(it)
    return filtered, up_count, down_count, err_count


def _clear_listbox(listbox: Gtk.ListBox) -> None:
    while (child := listbox.get_first_child()) is not None:
        listbox.remove(child)


def _open_uri(uri: str) -> bool:
    try:
        Gio.AppInfo.launch_default_for_uri(uri, None)
        return True
    except GLib.Error:
        return False


class DriveSyncWindow(Adw.ApplicationWindow):
    """Main Libadwaita window with 3 tabs matching the Qt6 UI."""

    def __init__(self, app: "DriveSyncApplication") -> None:
        super().__init__(application=app, title="DriveSync")
        self._app = app
        self.set_default_size(920, 620)
        self.set_size_request(920, 620)
        self.set_resizable(False)
        self.connect("close-request", self._on_close_request)

        self._updating_power_radios = False
        self._sync_root = ""
        self._last_queue_sig: tuple = ()
        self._last_activity_sig: tuple = ()

        # Root layout: Adw.ToolbarView + HeaderBar + ViewSwitcher
        toolbar_view = Adw.ToolbarView()
        header = Adw.HeaderBar()

        self._stack = Adw.ViewStack()
        switcher = Adw.ViewSwitcher()
        switcher.set_stack(self._stack)
        switcher.set_policy(Adw.ViewSwitcherPolicy.WIDE)
        header.set_title_widget(switcher)

        open_btn = Gtk.Button(icon_name="folder-open-symbolic", tooltip_text="Apri cartella sincronizzata")
        open_btn.connect("clicked", lambda _b: self._app.open_sync_folder())
        header.pack_end(open_btn)

        refresh_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Aggiorna")
        refresh_btn.connect("clicked", lambda _b: self._app.refresh_all())
        header.pack_end(refresh_btn)

        toolbar_view.add_top_bar(header)

        # Auth banner (visible only when needs_auth)
        self._auth_banner = Adw.Banner(
            title="Login Google richiesto — la sessione è scaduta",
            button_label="Accedi con Google",
            revealed=False,
        )
        self._auth_banner.connect("button-clicked", lambda _b: self._app.start_google_auth())
        toolbar_view.add_top_bar(self._auth_banner)

        # Pages
        self._build_activity_page()
        self._build_selective_sync_page()
        self._build_settings_page()

        toolbar_view.set_content(self._stack)
        self.set_content(toolbar_view)

    def _on_close_request(self, _win: Gtk.Window) -> bool:
        self.set_visible(False)
        return True

    # ------------------------------------------------------------------
    # Tab 1: Attività & Coda
    # ------------------------------------------------------------------

    def _build_activity_page(self) -> None:
        page_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        page_box.set_margin_top(14)
        page_box.set_margin_bottom(14)
        page_box.set_margin_start(16)
        page_box.set_margin_end(16)

        # Status summary bar
        status_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        self._status_label = Gtk.Label(label="Stato: ...", xalign=0.0, hexpand=True)
        self._status_label.add_css_class("title-4")
        self._account_label = Gtk.Label(label="", xalign=1.0)
        self._account_label.add_css_class("dim-label")
        status_row.append(self._status_label)
        status_row.append(self._account_label)
        page_box.append(status_row)

        # Pending queue section
        queue_heading = Gtk.Label(label="Coda in corso", xalign=0.0)
        queue_heading.add_css_class("heading")
        page_box.append(queue_heading)

        self._queue_empty_label = Gtk.Label(
            label="✓ Nessun file in coda — tutto aggiornato", xalign=0.0
        )
        self._queue_empty_label.add_css_class("success")
        page_box.append(self._queue_empty_label)

        self._queue_scroll = Gtk.ScrolledWindow()
        self._queue_scroll.set_min_content_height(120)
        self._queue_scroll.set_max_content_height(180)
        self._queue_scroll.set_propagate_natural_height(True)
        self._queue_scroll.set_visible(False)

        self._queue_list = Gtk.ListBox()
        self._queue_list.set_selection_mode(Gtk.SelectionMode.NONE)
        self._queue_list.add_css_class("boxed-list")
        self._queue_scroll.set_child(self._queue_list)
        page_box.append(self._queue_scroll)

        # Recent activity header + filters
        act_header = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        act_title = Gtk.Label(label="File sincronizzati di recente", xalign=0.0)
        act_title.add_css_class("heading")
        act_header.append(act_title)

        self._time_dropdown = Gtk.DropDown.new_from_strings([t[0] for t in TIME_FILTERS])
        self._time_dropdown.connect("notify::selected", lambda *_a: self.refresh_activity())
        act_header.append(self._time_dropdown)

        self._dir_dropdown = Gtk.DropDown.new_from_strings([d[0] for d in DIR_FILTERS])
        self._dir_dropdown.connect("notify::selected", lambda *_a: self.refresh_activity())
        act_header.append(self._dir_dropdown)

        self._activity_summary = Gtk.Label(label="", xalign=1.0, hexpand=True)
        self._activity_summary.add_css_class("dim-label")
        act_header.append(self._activity_summary)
        page_box.append(act_header)

        act_scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        self._activity_list = Gtk.ListBox()
        self._activity_list.set_selection_mode(Gtk.SelectionMode.SINGLE)
        self._activity_list.add_css_class("boxed-list")
        self._activity_list.connect("row-activated", self._on_activity_row_activated)
        act_scroll.set_child(self._activity_list)
        page_box.append(act_scroll)

        page = self._stack.add_titled(page_box, "activity", "Attività & Coda")
        page.set_icon_name("document-open-recent-symbolic")

    def _on_activity_row_activated(self, _listbox: Gtk.ListBox, row: Gtk.ListBoxRow) -> None:
        rel_path = getattr(row, "_rel_path", "")
        if not self._sync_root or not rel_path:
            return
        full_path = os.path.join(self._sync_root, rel_path)
        if os.path.isdir(full_path):
            target = full_path
        elif os.path.exists(full_path):
            target = os.path.dirname(full_path)
        else:
            target = self._sync_root
        _open_uri(Gio.File.new_for_path(target).get_uri())

    # ------------------------------------------------------------------
    # Tab 2: Selective Sync
    # ------------------------------------------------------------------

    def _build_selective_sync_page(self) -> None:
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        box.set_margin_top(14)
        box.set_margin_bottom(14)
        box.set_margin_start(16)
        box.set_margin_end(16)

        top_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        desc = Gtk.Label(
            label="Seleziona le cartelle di Google Drive da mantenere sincronizzate localmente.",
            xalign=0.0,
            hexpand=True,
        )
        desc.add_css_class("dim-label")
        load_btn = Gtk.Button(label="Carica cartelle da Google Drive")
        load_btn.add_css_class("suggested-action")
        load_btn.connect("clicked", lambda _b: self._load_remote_folders())
        top_bar.append(desc)
        top_bar.append(load_btn)
        box.append(top_bar)

        scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        self._folders_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        scroll.set_child(self._folders_box)
        box.append(scroll)

        page = self._stack.add_titled(box, "folders", "Selective Sync")
        page.set_icon_name("folder-symbolic")

    def _clear_box(self, box: Gtk.Box) -> None:
        while (child := box.get_first_child()) is not None:
            box.remove(child)

    def _load_remote_folders(self) -> None:
        self._clear_box(self._folders_box)
        children = self._app.client.get_remote_folder_children("root")
        if not children:
            empty = Gtk.Label(label="Nessuna cartella trovata o demone offline.")
            empty.add_css_class("dim-label")
            self._folders_box.append(empty)
            return
        for folder in children:
            self._folders_box.append(self._make_folder_widget(folder, depth=0))

    def _make_folder_widget(self, folder: RemoteFolder, depth: int) -> Gtk.Widget:
        wrapper = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        wrapper.set_margin_start(depth * 22)

        row_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        expand_btn = Gtk.ToggleButton(icon_name="pan-end-symbolic")
        expand_btn.add_css_class("flat")

        check = Gtk.CheckButton(label=folder.name, active=folder.selected)
        check.set_hexpand(True)

        children_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        children_box.set_visible(False)
        loaded_flag = [False]
        updating_flag = [False]

        def _on_expand(btn: Gtk.ToggleButton) -> None:
            expanded = btn.get_active()
            btn.set_icon_name("pan-down-symbolic" if expanded else "pan-end-symbolic")
            children_box.set_visible(expanded)
            if expanded and not loaded_flag[0]:
                loaded_flag[0] = True
                subfolders = self._app.client.get_remote_folder_children(folder.drive_id)
                for sub in subfolders:
                    children_box.append(self._make_folder_widget(sub, depth=depth + 1))

        def _on_toggled(cb: Gtk.CheckButton) -> None:
            if updating_flag[0]:
                return
            selected = cb.get_active()
            if not selected:
                dialog = Adw.AlertDialog(
                    heading="Deseleziona cartella",
                    body=(
                        f"Rimuovere la copia locale di '{folder.name}'?\n"
                        "I file su Google Drive NON verranno toccati."
                    ),
                )
                dialog.add_response("cancel", "Annulla")
                dialog.add_response("confirm", "Rimuovi copia locale")
                dialog.set_response_appearance("confirm", Adw.ResponseAppearance.DESTRUCTIVE)

                def _on_resp(_d, response: str) -> None:
                    if response == "confirm":
                        self._app.client.set_folder_selected(folder.drive_id, False)
                    else:
                        updating_flag[0] = True
                        cb.set_active(True)
                        updating_flag[0] = False

                dialog.connect("response", _on_resp)
                dialog.present(self)
            else:
                self._app.client.set_folder_selected(folder.drive_id, True)

        expand_btn.connect("toggled", _on_expand)
        check.connect("toggled", _on_toggled)

        row_box.append(expand_btn)
        row_box.append(check)
        wrapper.append(row_box)
        wrapper.append(children_box)
        return wrapper

    # ------------------------------------------------------------------
    # Tab 3: Cartella & Energia
    # ------------------------------------------------------------------

    def _build_settings_page(self) -> None:
        pref_page = Adw.PreferencesPage()

        # Local sync folder group
        folder_group = Adw.PreferencesGroup(title="Cartella Locale di Sincronizzazione")
        self._folder_row = Adw.ActionRow(title="Percorso attivo", subtitle="(non impostata)")
        change_btn = Gtk.Button(label="Cambia cartella...", valign=Gtk.Align.CENTER)
        change_btn.connect("clicked", lambda _b: self._choose_sync_folder())
        self._folder_row.add_suffix(change_btn)
        folder_group.add(self._folder_row)
        pref_page.add(folder_group)

        # Power management group
        self._power_group = Adw.PreferencesGroup(
            title="Modalità Sincronizzazione &amp; Risparmio Energetico",
            description="Rilevamento alimentazione e profilo...",
        )

        self._radio_auto = Gtk.CheckButton()
        self._radio_force = Gtk.CheckButton(group=self._radio_auto)
        self._radio_pause = Gtk.CheckButton(group=self._radio_auto)

        self._radio_auto.connect("toggled", self._on_power_radio_toggled, "auto")
        self._radio_force.connect("toggled", self._on_power_radio_toggled, "force")
        self._radio_pause.connect("toggled", self._on_power_radio_toggled, "pause")

        for radio, title, subtitle in (
            (
                self._radio_auto,
                "Auto (Power-Aware)",
                "Pausa a batteria in Power Saver, attiva su Balanced/Performance o AC",
            ),
            (
                self._radio_force,
                "Forza Attivo",
                "Sincronizza anche a batteria in Power Saver",
            ),
            (
                self._radio_pause,
                "Pausa Manuale",
                "Sospende temporaneamente tutte le sincronizzazioni",
            ),
        ):
            row = Adw.ActionRow(title=title, subtitle=subtitle)
            row.add_prefix(radio)
            row.set_activatable_widget(radio)
            self._power_group.add(row)

        pref_page.add(self._power_group)

        page = self._stack.add_titled(pref_page, "settings", "Cartella & Energia")
        page.set_icon_name("preferences-system-symbolic")

    def _on_power_radio_toggled(self, btn: Gtk.CheckButton, mode: str) -> None:
        if self._updating_power_radios or not btn.get_active():
            return
        self._app.set_power_mode(mode)

    def _choose_sync_folder(self) -> None:
        dialog = Gtk.FileDialog(title="Scegli la cartella locale di sincronizzazione")
        start = self._sync_root or os.path.expanduser("~")
        if os.path.isdir(start):
            dialog.set_initial_folder(Gio.File.new_for_path(start))

        def _on_folder_chosen(dlg: Gtk.FileDialog, res: Gio.AsyncResult) -> None:
            try:
                gfile = dlg.select_folder_finish(res)
            except GLib.Error:
                return
            chosen = gfile.get_path() if gfile else None
            if not chosen or chosen == self._sync_root:
                return

            body = (
                f"Impostare '{chosen}' come cartella di sincronizzazione?\n"
                "I file già presenti con lo stesso hash MD5 verranno saltati."
            )
            if "insync" in chosen.lower():
                body += (
                    "\n\nATTENZIONE: assicurati che il vecchio client Insync sia chiuso "
                    "e disabilitato per evitare conflitti."
                )

            confirm = Adw.AlertDialog(heading="Conferma Cartella Locale", body=body)
            confirm.add_response("cancel", "Annulla")
            confirm.add_response("ok", "Imposta cartella")
            confirm.set_response_appearance("ok", Adw.ResponseAppearance.SUGGESTED)

            def _on_confirm(_d, response: str) -> None:
                if response != "ok":
                    return
                if self._app.client.set_local_sync_root(chosen):
                    subprocess.Popen(
                        ["systemctl", "--user", "restart", "drive-syncd.service"],
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                    )
                    self._sync_root = chosen
                    GLib.timeout_add(1200, self._delayed_refresh)

            confirm.connect("response", _on_confirm)
            confirm.present(self)

        dialog.select_folder(self, None, _on_folder_chosen)

    def _delayed_refresh(self) -> bool:
        self._app.refresh_all()
        return False

    # ------------------------------------------------------------------
    # Data refresh
    # ------------------------------------------------------------------

    def update_from_status(self, st: DaemonStatus) -> None:
        self._sync_root = st.sync_root
        if st.connected:
            self._status_label.set_label(
                f"{st.state.upper()} ({st.detail}) — {st.pending_count} file in coda"
            )
        else:
            self._status_label.set_label(f"Offline: {st.detail}")

        self._account_label.set_label(st.email or "Nessun account")
        self._auth_banner.set_revealed(st.connected and st.state == "needs_auth")
        self._folder_row.set_subtitle(st.sync_root or "(non impostata)")

        power_src = "A batteria" if st.on_battery else "In carica (AC)"
        self._power_group.set_description(
            f"Alimentazione: {power_src} | Profilo energetico: {st.power_profile}"
        )

        self._updating_power_radios = True
        if st.power_mode == "force":
            self._radio_force.set_active(True)
        elif st.power_mode == "pause":
            self._radio_pause.set_active(True)
        else:
            self._radio_auto.set_active(True)
        self._updating_power_radios = False

        # Pending queue
        items = self._app.client.get_pending_queue()
        queue_sig = tuple(
            (it.rel_path, it.direction, it.status, it.bytes_total, it.error)
            for it in items
        )
        if queue_sig != self._last_queue_sig:
            self._last_queue_sig = queue_sig
            self._queue_empty_label.set_visible(len(items) == 0)
            self._queue_scroll.set_visible(len(items) > 0)
            _clear_listbox(self._queue_list)
            for it in items:
                subtitle_parts = [format_direction(it.direction), it.status, format_bytes(it.bytes_total)]
                if it.error:
                    subtitle_parts.append(it.error)
                row = Adw.ActionRow(
                    title=GLib.markup_escape_text(it.rel_path),
                    subtitle=GLib.markup_escape_text(" · ".join(subtitle_parts)),
                )
                self._queue_list.append(row)

        self.refresh_activity()

    def refresh_activity(self) -> None:
        t_idx = self._time_dropdown.get_selected()
        d_idx = self._dir_dropdown.get_selected()
        window_secs = TIME_FILTERS[t_idx][1] if t_idx < len(TIME_FILTERS) else 7200
        dir_filter = DIR_FILTERS[d_idx][1] if d_idx < len(DIR_FILTERS) else "all"
        since_ts = int(time.time()) - window_secs if window_secs > 0 else 0

        all_items = self._app.client.get_recent_activity(since_ts, 500)
        filtered, up_count, down_count, err_count = filter_activity_items(
            all_items, dir_filter
        )

        act_sig = (
            t_idx,
            d_idx,
            up_count,
            down_count,
            err_count,
            tuple(
                (it.timestamp, it.rel_path, it.direction, it.outcome, it.bytes_total, it.detail)
                for it in filtered
            ),
        )
        if act_sig == self._last_activity_sig:
            return
        self._last_activity_sig = act_sig

        _clear_listbox(self._activity_list)
        for it in filtered:
            outcome = "✓ OK"
            if it.outcome == "error":
                outcome = "✗ Errore"
            elif it.outcome == "warning":
                outcome = "⚠ Avviso"

            meta = f"{format_timestamp(it.timestamp)} · {format_direction(it.direction)} · {format_bytes(it.bytes_total)}"
            if it.detail:
                meta += f" · {it.detail}"

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(it.rel_path),
                subtitle=GLib.markup_escape_text(meta),
            )
            row.set_activatable(True)
            row._rel_path = it.rel_path  # type: ignore[attr-defined]

            badge = Gtk.Label(label=outcome)
            if it.outcome == "error":
                badge.add_css_class("error")
            elif it.outcome == "warning":
                badge.add_css_class("warning")
            else:
                badge.add_css_class("success")
            row.add_suffix(badge)
            self._activity_list.append(row)

        summary = f"{len(filtered)} mostrati (↑ {up_count}  ↓ {down_count}"
        if err_count > 0:
            summary += f"  ⚠ {err_count} errori"
        summary += ")"
        self._activity_summary.set_label(summary)


class DriveSyncApplication(Adw.Application):
    """Single-instance Adw.Application with persistent tray icon."""

    def __init__(self, start_hidden: bool = False) -> None:
        super().__init__(
            application_id=APP_ID,
            flags=Gio.ApplicationFlags.DEFAULT_FLAGS,
        )
        self._start_hidden = start_hidden
        self._window: DriveSyncWindow | None = None
        self.client = DaemonClient(on_changed=self._schedule_refresh)
        self._tray: StatusNotifierTray | None = None
        self._refresh_timer_id = 0
        self._pending_refresh_id = 0
        self._notified_auth = False
        self._sync_root = ""

    def do_startup(self) -> None:
        Adw.Application.do_startup(self)
        self.hold()

        self._tray = StatusNotifierTray(
            on_toggle_window=self.toggle_window,
            on_show_window=self.show_window,
            on_open_folder=self.open_sync_folder,
            on_reauth=self.start_google_auth,
            on_power_mode=self.set_power_mode,
            on_quit=self.quit_app,
        )
        self._refresh_timer_id = GLib.timeout_add_seconds(4, self._on_timer)
        self.refresh_all()

    def do_activate(self) -> None:
        if self._start_hidden:
            self._start_hidden = False
            return
        self.show_window()

    def do_shutdown(self) -> None:
        if self._pending_refresh_id:
            GLib.source_remove(self._pending_refresh_id)
            self._pending_refresh_id = 0
        if self._refresh_timer_id:
            GLib.source_remove(self._refresh_timer_id)
            self._refresh_timer_id = 0
        if self._tray is not None:
            self._tray.close()
        self.client.close()
        Adw.Application.do_shutdown(self)

    def _ensure_window(self) -> DriveSyncWindow:
        if self._window is None:
            self._window = DriveSyncWindow(self)
        return self._window

    def show_window(self) -> None:
        win = self._ensure_window()
        win.present()
        self.refresh_all()

    def toggle_window(self) -> None:
        if self._window is not None and self._window.get_visible():
            self._window.set_visible(False)
        else:
            self.show_window()

    def open_sync_folder(self) -> None:
        if self._sync_root:
            _open_uri(Gio.File.new_for_path(self._sync_root).get_uri())

    def set_power_mode(self, mode: str) -> None:
        self.client.set_power_override(mode)
        self.refresh_all()

    def start_google_auth(self) -> None:
        auth_url = self.client.start_auth()
        if not auth_url:
            win = self._ensure_window()
            win.present()
            dlg = Adw.AlertDialog(
                heading="Autenticazione Google",
                body=(
                    "Impossibile avviare il login Google: il demone drive-syncd non risponde.\n"
                    "Verifica il servizio con: systemctl --user status drive-syncd.service"
                ),
            )
            dlg.add_response("ok", "Chiudi")
            dlg.present(win)
            return
        _open_uri(auth_url)

    def quit_app(self) -> None:
        self.release()
        self.quit()

    def _schedule_refresh(self) -> None:
        if self._pending_refresh_id:
            return
        self._pending_refresh_id = GLib.timeout_add(750, self._debounced_refresh)

    def _debounced_refresh(self) -> bool:
        self._pending_refresh_id = 0
        self.refresh_all()
        return False

    def _on_timer(self) -> bool:
        self.refresh_all()
        return True

    def refresh_all(self) -> None:
        if self._pending_refresh_id:
            GLib.source_remove(self._pending_refresh_id)
            self._pending_refresh_id = 0
        st = self.client.get_status()
        self._sync_root = st.sync_root

        if st.connected and st.state == "needs_auth":
            if not self._notified_auth:
                self._notified_auth = True
                notif = Gio.Notification.new("DriveSync — Login Google richiesto")
                notif.set_body(
                    "La sessione è scaduta. Apri DriveSync o il menu nella barra in alto per accedere."
                )
                self.send_notification("needs-auth", notif)
        else:
            self._notified_auth = False

        if self._tray is not None:
            self._tray.update(st)
        if self._window is not None and self._window.get_visible():
            self._window.update_from_status(st)


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    start_hidden = "--background" in args
    gtk_args = [sys.argv[0]] + [a for a in args if a != "--background"]
    app = DriveSyncApplication(start_hidden=start_hidden)
    return app.run(gtk_args)
