use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::core::platform;
use crate::features::ocr::module::read_clipboard_text;
use crate::{
    DyiLabWindow, TorrentFileRowModel, TorrentManagerWindow, TorrentRowModel, TorrentState,
    WIN_TORRENT,
};

use super::module::ipc::SingleInstanceIpc;
use super::module::{TorrentCommand, TorrentController, TorrentFileSnapshot, TorrentSnapshot};

pub struct TorrentBridge {
    ctrl: Rc<TorrentController>,
    ipc: SingleInstanceIpc,
    last_rev: Cell<u64>,
    last_mgr_visible: Cell<bool>,
    last_snap: RefCell<Option<TorrentSnapshot>>,
    last_open_seq: Cell<u64>,
    tasks_model: Rc<VecModel<TorrentRowModel>>,
    sel_files_model: Rc<VecModel<TorrentFileRowModel>>,
    pending_files_model: Rc<VecModel<TorrentFileRowModel>>,
}

fn open_selected_folder(ctrl: &TorrentController) {
    let snap = ctrl.snapshot();
    if !snap.task_path.is_empty() && std::path::Path::new(&snap.task_path).exists() {
        platform::open_file_location_native(&snap.task_path);
    } else if !snap.task_save_dir.is_empty() && std::path::Path::new(&snap.task_save_dir).is_dir() {
        let _ = std::process::Command::new("explorer")
            .arg(&snap.task_save_dir)
            .spawn();
    } else {
        let dir = TorrentController::downloads_dir();
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
}

fn sync_vec_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, next: &[T]) {
    let cur_len = model.row_count();
    let new_len = next.len();
    let common = cur_len.min(new_len);
    for (i, item) in next.iter().take(common).enumerate() {
        if model.row_data(i).as_ref() != Some(item) {
            model.set_row_data(i, item.clone());
        }
    }
    if new_len > cur_len {
        for item in &next[cur_len..] {
            model.push(item.clone());
        }
    } else if cur_len > new_len {
        for i in (new_len..cur_len).rev() {
            model.remove(i);
        }
    }
}

fn build_file_rows(files: &[TorrentFileSnapshot]) -> Vec<TorrentFileRowModel> {
    files
        .iter()
        .map(|f| TorrentFileRowModel {
            index: f.index as i32,
            path: f.path.clone().into(),
            size_text: f.size_text.clone().into(),
            pct_text: f.pct_text.clone().into(),
            progress: f.progress,
            selected: f.selected,
        })
        .collect()
}

impl TorrentBridge {
    pub fn init(
        ui: &DyiLabWindow,
        mgr_ui: &TorrentManagerWindow,
        initial_payload: Option<String>,
    ) -> Self {
        let ctrl = Rc::new(TorrentController::start());
        let ipc = SingleInstanceIpc::start(initial_payload);

        let tasks_model = Rc::new(VecModel::<TorrentRowModel>::default());
        let sel_files_model = Rc::new(VecModel::<TorrentFileRowModel>::default());
        let pending_files_model = Rc::new(VecModel::<TorrentFileRowModel>::default());
        mgr_ui.set_tasks(ModelRc::from(tasks_model.clone()));
        mgr_ui.set_selected_files(ModelRc::from(sel_files_model.clone()));
        mgr_ui.set_pending_files(ModelRc::from(pending_files_model.clone()));

        // Register Windows Explorer drag-and-drop onto DYI pill & TorrentManagerWindow
        {
            let c = ctrl.clone();
            let ui_weak = ui.as_weak();
            platform::set_drop_files_callback(Box::new(move |paths| {
                if let Some(torrent_path) = paths
                    .into_iter()
                    .find(|p| p.to_ascii_lowercase().ends_with(".torrent"))
                {
                    if let Some(u) = ui_weak.upgrade() {
                        u.set_active_tab(8);
                    }
                    c.send(TorrentCommand::InspectInput(torrent_path));
                    platform::set_window_visible_for(WIN_TORRENT, true);
                }
            }));
        }

        // ─── DYI MINI-HUD CALLBACKS ───
        let s = ui.global::<TorrentState>();
        {
            let c = ctrl.clone();
            s.on_install_tools(move || c.send(TorrentCommand::InstallTools));
        }
        {
            let c = ctrl.clone();
            s.on_paste_magnet(move || {
                let text = read_clipboard_text().unwrap_or_default();
                c.send(TorrentCommand::InspectInput(text));
            });
        }
        {
            let c = ctrl.clone();
            s.on_pick_torrent(move || {
                if let Some(path) = platform::pick_torrent_file_dialog() {
                    c.send(TorrentCommand::InspectInput(path));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_toggle_pause(move || c.send(TorrentCommand::TogglePauseSelected));
        }
        {
            let c = ctrl.clone();
            s.on_remove_task(move || c.send(TorrentCommand::RemoveSelected));
        }
        {
            let c = ctrl.clone();
            s.on_prev_task(move || c.send(TorrentCommand::SelectPrev));
        }
        {
            let c = ctrl.clone();
            s.on_next_task(move || c.send(TorrentCommand::SelectNext));
        }
        {
            let c = ctrl.clone();
            s.on_open_folder(move || open_selected_folder(&c));
        }
        s.on_open_manager(|| {
            platform::set_window_visible_for(WIN_TORRENT, true);
        });

        // ─── TORRENT MANAGER WINDOW CALLBACKS ───
        {
            let c = ctrl.clone();
            mgr_ui.on_install_tools(move || c.send(TorrentCommand::InstallTools));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_pick_torrent(move || {
                if let Some(path) = platform::pick_torrent_file_dialog() {
                    c.send(TorrentCommand::InspectInput(path));
                }
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_paste_magnet(move || {
                let text = read_clipboard_text().unwrap_or_default();
                c.send(TorrentCommand::InspectInput(text));
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_toggle_browser_link(move || c.send(TorrentCommand::ToggleBrowserLink));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_open_folder(move || open_selected_folder(&c));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_close_manager(move || {
                // Release any abandoned `.torrent` bytes or staged magnet GIDs on close
                c.send(TorrentCommand::CancelPendingAdd);
                platform::set_window_visible_for(WIN_TORRENT, false);
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_set_filter(move |f| c.send(TorrentCommand::SetFilter(f)));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_select_task(move |gid| c.send(TorrentCommand::SelectTaskByGid(gid.into())));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_toggle_pause_gid(move |gid| {
                c.send(TorrentCommand::TogglePauseByGid(gid.into()));
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_remove_gid(move |gid| c.send(TorrentCommand::RemoveByGid(gid.into())));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_toggle_active_file(move |idx| {
                if idx > 0 {
                    c.send(TorrentCommand::ToggleActiveFile(idx as usize));
                }
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_pick_save_dir(move || {
                if let Some(dir) = platform::pick_folder_dialog() {
                    c.send(TorrentCommand::SetPendingSaveDir(dir));
                }
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_toggle_pending_file(move |idx| {
                if idx >= 0 {
                    c.send(TorrentCommand::TogglePendingFile(idx as usize));
                }
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_select_all_pending(move |all| {
                c.send(TorrentCommand::SelectAllPendingFiles(all));
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_confirm_pending(move || c.send(TorrentCommand::ConfirmPendingAdd));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_quick_start_pending(move || c.send(TorrentCommand::QuickStartPending));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_cancel_pending(move || c.send(TorrentCommand::CancelPendingAdd));
        }

        Self {
            ctrl,
            ipc,
            last_rev: Cell::new(0),
            last_mgr_visible: Cell::new(false),
            last_snap: RefCell::new(None),
            last_open_seq: Cell::new(0),
            tasks_model,
            sel_files_model,
            pending_files_model,
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow, mgr_ui: &TorrentManagerWindow) {
        // Forward any browser `magnet:` or Explorer `.torrent` payloads received over localhost IPC
        for payload in self.ipc.drain() {
            ui.set_active_tab(8);
            self.ctrl.send(TorrentCommand::InspectInput(payload));
        }

        let rev = self.ctrl.revision();
        let mgr_visible = platform::is_window_visible_for(WIN_TORRENT);
        let mgr_just_opened = mgr_visible && !self.last_mgr_visible.get();
        if rev == self.last_rev.get() && !mgr_just_opened {
            self.last_mgr_visible.set(mgr_visible);
            return;
        }
        self.last_rev.set(rev);

        let snap = self.ctrl.snapshot();

        // Auto-open Torrent Manager when a new .torrent / magnet inspect begins
        let mut effective_mgr_visible = mgr_visible;
        if snap.open_manager_seq != self.last_open_seq.get() {
            self.last_open_seq.set(snap.open_manager_seq);
            ui.set_active_tab(8);
            platform::set_window_visible_for(WIN_TORRENT, true);
            effective_mgr_visible = true;
        }
        self.last_mgr_visible.set(effective_mgr_visible);

        let prev = self.last_snap.borrow();
        let snap_changed = prev.as_ref() != Some(&snap);

        // 1. Update compact DYI Torrent mini-HUD when snapshot changed
        if snap_changed {
            let st = ui.global::<TorrentState>();
            st.set_tools_ok(snap.tools_installed);
            st.set_installing(snap.is_installing);
            st.set_active(snap.active_count > 0);
            st.set_active_count(snap.active_count as i32);
            st.set_total_count(snap.total_count as i32);
            st.set_selected_index(snap.selected_index as i32);
            st.set_status(snap.status_text.clone().into());
            st.set_has_task(snap.has_task);
            st.set_task_name(snap.task_name.clone().into());
            st.set_task_status(snap.task_status.clone().into());
            st.set_task_progress(snap.task_progress);
            st.set_task_pct_text(format!("{:.0}%", snap.task_progress * 100.0).into());
            st.set_task_speed(snap.task_speed_text.clone().into());
            st.set_task_size(snap.task_size_text.clone().into());
            st.set_task_peers(snap.task_peers_text.clone().into());
            st.set_task_eta(snap.task_eta_text.clone().into());
        }

        // 2. Only update TorrentManagerWindow models while the window is actually visible
        if effective_mgr_visible && (snap_changed || mgr_just_opened) {
            mgr_ui.set_tools_ok(snap.tools_installed);
            mgr_ui.set_installing(snap.is_installing);
            mgr_ui.set_browser_linked(snap.browser_linked);
            mgr_ui.set_filter_mode(snap.filter_mode);
            mgr_ui.set_active_count(snap.active_count as i32);
            mgr_ui.set_total_count(snap.total_count as i32);
            mgr_ui.set_total_dl_speed(snap.total_dl_speed_text.clone().into());
            mgr_ui.set_total_ul_speed(snap.total_ul_speed_text.clone().into());
            mgr_ui.set_status_text(snap.status_text.clone().into());

            let task_rows: Vec<TorrentRowModel> = snap
                .tasks
                .iter()
                .map(|t| TorrentRowModel {
                    gid: t.gid.clone().into(),
                    name: t.name.clone().into(),
                    status: t.status.clone().into(),
                    progress: t.progress,
                    pct_text: t.pct_text.clone().into(),
                    speed_text: t.speed_text.clone().into(),
                    up_speed_text: t.up_speed_text.clone().into(),
                    size_text: t.size_text.clone().into(),
                    peers_text: t.peers_text.clone().into(),
                    eta_text: t.eta_text.clone().into(),
                    selected: t.gid == snap.selected_gid,
                })
                .collect();
            sync_vec_model(&self.tasks_model, &task_rows);

            mgr_ui.set_has_selected(snap.has_task);
            mgr_ui.set_sel_name(snap.task_name.clone().into());
            mgr_ui.set_sel_status(snap.task_status.clone().into());
            mgr_ui.set_sel_save_dir(snap.task_save_dir.clone().into());
            mgr_ui.set_sel_info_hash(snap.task_info_hash.clone().into());
            mgr_ui.set_sel_size(snap.task_size_text.clone().into());
            mgr_ui.set_sel_dl_speed(snap.task_speed_text.clone().into());
            mgr_ui.set_sel_ul_speed(snap.task_up_speed_text.clone().into());
            mgr_ui.set_sel_peers(snap.task_peers_text.clone().into());
            mgr_ui.set_sel_eta(snap.task_eta_text.clone().into());

            let sel_files_changed = mgr_just_opened
                || prev
                    .as_ref()
                    .map(|p| p.selected_files != snap.selected_files)
                    .unwrap_or(true);
            if sel_files_changed {
                let rows = build_file_rows(&snap.selected_files);
                sync_vec_model(&self.sel_files_model, &rows);
            }

            let p = &snap.pending_add;
            let sel_count = p.files.iter().filter(|f| f.selected).count() as i32;
            mgr_ui.set_pending_active(p.active);
            mgr_ui.set_pending_loading_meta(p.is_loading_meta);
            mgr_ui.set_pending_is_magnet(p.is_magnet);
            mgr_ui.set_pending_name(p.name.clone().into());
            mgr_ui.set_pending_info_hash(p.info_hash.clone().into());
            mgr_ui.set_pending_total_size(p.total_size_text.clone().into());
            mgr_ui.set_pending_selected_size(p.selected_size_text.clone().into());
            mgr_ui.set_pending_selected_count(sel_count);
            mgr_ui.set_pending_save_dir(p.save_dir.clone().into());
            mgr_ui.set_pending_tracker_info(p.tracker_info.clone().into());

            let pending_files_changed = mgr_just_opened
                || prev
                    .as_ref()
                    .map(|pr| pr.pending_add.files != p.files)
                    .unwrap_or(true);
            if pending_files_changed {
                let rows = build_file_rows(&p.files);
                sync_vec_model(&self.pending_files_model, &rows);
            }
        }

        drop(prev);
        if snap_changed {
            *self.last_snap.borrow_mut() = Some(snap);
        }
    }

    pub fn inspect_dropped(&self, torrent_path: String) {
        self.ctrl.send(TorrentCommand::InspectInput(torrent_path));
    }

    pub fn stop(&self) {
        self.ipc.stop();
        self.ctrl.stop();
    }
}
