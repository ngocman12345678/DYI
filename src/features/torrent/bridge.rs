use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::core::config::{save_dyi_config, DyiConfig};
use crate::core::platform;
use crate::features::ocr::module::read_clipboard_text;
use crate::{
    DyiLabWindow, TorrentFileRowModel, TorrentManagerWindow, TorrentRowModel, TorrentState,
    WIN_TORRENT,
};

use super::module::ipc::SingleInstanceIpc;
use super::module::{
    format_limit_kbps, TorrentCommand, TorrentController, TorrentFileSnapshot, TorrentSnapshot,
    TorrentTaskSnapshot,
};

const DL_LIMIT_PRESETS: [u32; 6] = [0, 2048, 5120, 10240, 25600, 51200];
const UL_LIMIT_PRESETS: [u32; 6] = [0, 512, 1024, 2048, 5120, 10240];

fn next_preset(cur: u32, presets: &[u32]) -> u32 {
    if let Some(pos) = presets.iter().position(|&v| v == cur) {
        presets[(pos + 1) % presets.len()]
    } else {
        presets[0]
    }
}

pub struct TorrentBridge {
    ctrl: Rc<TorrentController>,
    ipc: SingleInstanceIpc,
    last_rev: Cell<u64>,
    last_mgr_visible: Cell<bool>,
    last_snap: RefCell<Option<TorrentSnapshot>>,
    last_open_seq: Cell<u64>,
    last_open_add_seq: Cell<u64>,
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
    } else if !snap.default_save_dir.is_empty()
        && std::path::Path::new(&snap.default_save_dir).is_dir()
    {
        let _ = std::process::Command::new("explorer")
            .arg(&snap.default_save_dir)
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

fn format_card_telemetry(t: &TorrentTaskSnapshot) -> String {
    if t.status == "error" {
        return t.error_detail.clone();
    }
    if t.is_seeding || t.status == "seeding" {
        return format!(
            "↑ {} · Tỉ lệ chia sẻ {:.2}",
            t.up_speed_text, t.share_ratio
        );
    }
    if t.status == "complete" {
        return format!("Đã tải xong {}", t.total_size_only);
    }
    let mut parts = vec![t.size_text.clone()];
    if t.status == "active" {
        parts.push(format!("↓ {}", t.speed_text));
        if !t.eta_text.is_empty() && t.eta_text != "--" {
            parts.push(t.eta_text.clone());
        }
    } else {
        parts.push("Tạm dừng".to_string());
    }
    if !t.peers_text.is_empty() {
        parts.push(t.peers_text.clone());
    }
    parts.join(" · ")
}

impl TorrentBridge {
    pub fn init(
        ui: &DyiLabWindow,
        mgr_ui: &TorrentManagerWindow,
        config: Rc<RefCell<DyiConfig>>,
        initial_payload: Option<String>,
    ) -> Self {
        let ctrl = Rc::new(TorrentController::start());
        let ipc = SingleInstanceIpc::start(initial_payload);

        let (dl_lim, ul_lim, auto_seed) = {
            let cfg = config.borrow();
            (
                cfg.torrent_dl_limit_kbps,
                cfg.torrent_ul_limit_kbps,
                cfg.torrent_auto_stop_seed,
            )
        };
        ctrl.send(TorrentCommand::SetDownloadLimitKbps(dl_lim));
        ctrl.send(TorrentCommand::SetUploadLimitKbps(ul_lim));
        ctrl.send(TorrentCommand::SetAutoStopSeed(auto_seed));

        let tasks_model = Rc::new(VecModel::<TorrentRowModel>::default());
        let sel_files_model = Rc::new(VecModel::<TorrentFileRowModel>::default());
        let pending_files_model = Rc::new(VecModel::<TorrentFileRowModel>::default());
        mgr_ui.set_tasks(ModelRc::from(tasks_model.clone()));
        mgr_ui.set_selected_files(ModelRc::from(sel_files_model.clone()));
        mgr_ui.set_pending_files(ModelRc::from(pending_files_model.clone()));

        // ─── DYI MINI-HUD & IN-ISLAND SUBVIEWS CALLBACKS ───
        let s = ui.global::<TorrentState>();
        s.set_pending_files(ModelRc::from(pending_files_model.clone()));
        s.set_dl_limit_text(format_limit_kbps(dl_lim).into());
        s.set_ul_limit_text(format_limit_kbps(ul_lim).into());
        s.set_auto_stop_seed(auto_seed);

        {
            let c = ctrl.clone();
            s.on_install_tools(move || c.send(TorrentCommand::InstallTools));
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_paste_magnet(move || {
                let text = read_clipboard_text().unwrap_or_default();
                if let Some(u) = ui_w.upgrade() {
                    let st = u.global::<TorrentState>();
                    st.set_magnet_input(text.clone().into());
                    st.set_subview(1);
                }
                if !text.trim().is_empty() {
                    c.send(TorrentCommand::InspectInputInIsland(text));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_submit_magnet(move |raw| {
                let text = raw.to_string();
                if !text.trim().is_empty() {
                    c.send(TorrentCommand::InspectInputInIsland(text));
                }
            });
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_pick_torrent(move || {
                if let Some(path) = platform::pick_torrent_file_dialog() {
                    if let Some(u) = ui_w.upgrade() {
                        u.global::<TorrentState>().set_subview(1);
                    }
                    c.send(TorrentCommand::InspectInputInIsland(path));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_pick_save_dir(move || {
                if let Some(dir) = platform::pick_folder_dialog() {
                    c.send(TorrentCommand::SetPendingSaveDir(dir));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_toggle_pending_file(move |idx| {
                if idx >= 0 {
                    c.send(TorrentCommand::TogglePendingFile(idx as usize));
                }
            });
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_confirm_pending(move || {
                c.send(TorrentCommand::ConfirmPendingAdd);
                if let Some(u) = ui_w.upgrade() {
                    u.global::<TorrentState>().set_subview(0);
                }
            });
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_quick_start_pending(move || {
                c.send(TorrentCommand::QuickStartPending);
                if let Some(u) = ui_w.upgrade() {
                    u.global::<TorrentState>().set_subview(0);
                }
            });
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_cancel_pending(move || {
                c.send(TorrentCommand::CancelPendingAdd);
                if let Some(u) = ui_w.upgrade() {
                    let st = u.global::<TorrentState>();
                    st.set_magnet_input("".into());
                    st.set_subview(0);
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_toggle_pause(move || c.send(TorrentCommand::TogglePauseSelected));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_pause_gid(move |gid| {
                c.send(TorrentCommand::TogglePauseByGid(gid.into()));
            });
        }
        {
            let c = ctrl.clone();
            s.on_stop_seed_gid(move |gid| {
                c.send(TorrentCommand::StopSeedingByGid(gid.into()));
            });
        }
        {
            let c = ctrl.clone();
            s.on_retry_gid(move |gid| {
                c.send(TorrentCommand::RetryTaskByGid(gid.into()));
            });
        }
        {
            let c = ctrl.clone();
            s.on_remove_gid(move |gid| {
                c.send(TorrentCommand::RemoveByGid(gid.into()));
            });
        }
        {
            let c = ctrl.clone();
            s.on_toggle_pause_all(move || c.send(TorrentCommand::TogglePauseAll));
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
        {
            let c = ctrl.clone();
            let cfg = config.clone();
            let ui_w = ui.as_weak();
            s.on_cycle_dl_limit(move || {
                let next = {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.torrent_dl_limit_kbps =
                        next_preset(cfg_mut.torrent_dl_limit_kbps, &DL_LIMIT_PRESETS);
                    save_dyi_config(&cfg_mut);
                    cfg_mut.torrent_dl_limit_kbps
                };
                if let Some(u) = ui_w.upgrade() {
                    u.global::<TorrentState>()
                        .set_dl_limit_text(format_limit_kbps(next).into());
                }
                c.send(TorrentCommand::SetDownloadLimitKbps(next));
            });
        }
        {
            let c = ctrl.clone();
            let cfg = config.clone();
            let ui_w = ui.as_weak();
            s.on_cycle_ul_limit(move || {
                let next = {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.torrent_ul_limit_kbps =
                        next_preset(cfg_mut.torrent_ul_limit_kbps, &UL_LIMIT_PRESETS);
                    save_dyi_config(&cfg_mut);
                    cfg_mut.torrent_ul_limit_kbps
                };
                if let Some(u) = ui_w.upgrade() {
                    u.global::<TorrentState>()
                        .set_ul_limit_text(format_limit_kbps(next).into());
                }
                c.send(TorrentCommand::SetUploadLimitKbps(next));
            });
        }
        {
            let c = ctrl.clone();
            s.on_pick_default_save_dir(move || {
                if let Some(dir) = platform::pick_folder_dialog() {
                    c.send(TorrentCommand::SetDefaultSaveDir(dir));
                }
            });
        }
        {
            let c = ctrl.clone();
            let cfg = config.clone();
            let ui_w = ui.as_weak();
            s.on_toggle_auto_stop_seed(move || {
                let next = {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.torrent_auto_stop_seed = !cfg_mut.torrent_auto_stop_seed;
                    save_dyi_config(&cfg_mut);
                    cfg_mut.torrent_auto_stop_seed
                };
                if let Some(u) = ui_w.upgrade() {
                    u.global::<TorrentState>().set_auto_stop_seed(next);
                }
                c.send(TorrentCommand::SetAutoStopSeed(next));
            });
        }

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
            last_open_add_seq: Cell::new(0),
            tasks_model,
            sel_files_model,
            pending_files_model,
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow, mgr_ui: &TorrentManagerWindow) {
        for payload in self.ipc.drain() {
            ui.set_active_tab(8);
            ui.global::<TorrentState>().set_subview(1);
            self.ctrl.send(TorrentCommand::InspectInputInIsland(payload));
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

        let mut effective_mgr_visible = mgr_visible;
        if snap.open_manager_seq != self.last_open_seq.get() {
            self.last_open_seq.set(snap.open_manager_seq);
            ui.set_active_tab(8);
            platform::set_window_visible_for(WIN_TORRENT, true);
            effective_mgr_visible = true;
        }
        if snap.open_add_subview_seq != self.last_open_add_seq.get() {
            self.last_open_add_seq.set(snap.open_add_subview_seq);
            ui.set_active_tab(8);
            ui.global::<TorrentState>().set_subview(1);
        }
        self.last_mgr_visible.set(effective_mgr_visible);

        let prev = self.last_snap.borrow();
        let snap_changed = prev.as_ref() != Some(&snap);

        // 1. Update Dynamic Island Torrent HUD + In-Island Subviews
        if snap_changed {
            let st = ui.global::<TorrentState>();
            st.set_tools_ok(snap.tools_installed);
            st.set_installing(snap.is_installing);
            st.set_active(snap.active_count > 0);
            st.set_active_count(snap.active_count as i32);
            st.set_seed_count(snap.seed_count as i32);
            st.set_agg_pct_text(format!("{}%", snap.aggregate_active_pct).into());
            st.set_total_count(snap.total_count as i32);
            st.set_selected_index(snap.selected_index as i32);
            st.set_total_dl_speed(snap.total_dl_speed_text.clone().into());
            st.set_total_ul_speed(snap.total_ul_speed_text.clone().into());
            st.set_status(snap.status_text.clone().into());

            // Bandwidth & storage settings (Subview 2)
            st.set_dl_limit_text(format_limit_kbps(snap.dl_limit_kbps).into());
            st.set_ul_limit_text(format_limit_kbps(snap.ul_limit_kbps).into());
            st.set_default_save_dir(snap.default_save_dir.clone().into());
            st.set_auto_stop_seed(snap.auto_stop_seed);
            st.set_bt_port_text(format!("DHT · Port {}", snap.bt_port).into());

            // Primary selected task summary
            st.set_has_task(snap.has_task);
            st.set_task_gid(snap.selected_gid.clone().into());
            st.set_task_name(snap.task_name.clone().into());
            st.set_task_status(snap.task_status.clone().into());
            st.set_task_is_seeding(snap.task_is_seeding);
            st.set_task_share_ratio_text(format!("{:.2}", snap.task_share_ratio).into());
            st.set_task_progress(snap.task_progress);
            st.set_task_pct_text(format!("{:.0}%", snap.task_progress * 100.0).into());
            st.set_task_speed(snap.task_speed_text.clone().into());
            st.set_task_up_speed(snap.task_up_speed_text.clone().into());
            st.set_task_size(snap.task_size_text.clone().into());
            st.set_task_total_size(snap.task_total_size_only.clone().into());
            st.set_task_peers(snap.task_peers_text.clone().into());
            st.set_task_eta(snap.task_eta_text.clone().into());
            st.set_task_error_title(snap.task_error_title.clone().into());
            st.set_task_error_detail(snap.task_error_detail.clone().into());
            st.set_task_error_badge(snap.task_error_badge.clone().into());

            // Top 2 visible stacked cards (paginated pair based on selected_index)
            let pair_start = if snap.island_tasks.len() <= 2 {
                0
            } else {
                (snap.selected_index / 2) * 2
            };
            if let Some(t0) = snap.island_tasks.get(pair_start) {
                st.set_has_t0(true);
                st.set_t0_gid(t0.gid.clone().into());
                st.set_t0_name(t0.name.clone().into());
                st.set_t0_status(t0.status.clone().into());
                st.set_t0_progress(t0.progress);
                st.set_t0_pct(t0.pct_text.clone().into());
                st.set_t0_meta(format_card_telemetry(t0).into());
            } else {
                st.set_has_t0(false);
                st.set_t0_gid("".into());
                st.set_t0_name("".into());
                st.set_t0_status("".into());
                st.set_t0_progress(0.0);
                st.set_t0_pct("0%".into());
                st.set_t0_meta("".into());
            }
            if let Some(t1) = snap.island_tasks.get(pair_start + 1) {
                st.set_has_t1(true);
                st.set_t1_gid(t1.gid.clone().into());
                st.set_t1_name(t1.name.clone().into());
                st.set_t1_status(t1.status.clone().into());
                st.set_t1_progress(t1.progress);
                st.set_t1_pct(t1.pct_text.clone().into());
                st.set_t1_meta(format_card_telemetry(t1).into());
            } else {
                st.set_has_t1(false);
                st.set_t1_gid("".into());
                st.set_t1_name("".into());
                st.set_t1_status("".into());
                st.set_t1_progress(0.0);
                st.set_t1_pct("0%".into());
                st.set_t1_meta("".into());
            }

            // Pending Add / Metadata fetch state (Async State 1 & Subview 1)
            let p = &snap.pending_add;
            let sel_count = p.files.iter().filter(|f| f.selected).count() as i32;
            st.set_pending_active(p.active);
            st.set_pending_loading_meta(p.is_loading_meta);
            st.set_pending_name(p.name.clone().into());
            st.set_pending_meta_peers(p.meta_peers as i32);
            st.set_pending_save_dir(if p.save_dir.is_empty() {
                snap.default_save_dir.clone().into()
            } else {
                p.save_dir.clone().into()
            });
            st.set_pending_selected_count(sel_count);
            st.set_pending_selected_size(p.selected_size_text.clone().into());
            st.set_pending_hash_line(if !p.raw_uri.is_empty() {
                let short: String = p.raw_uri.chars().take(38).collect();
                format!("{}... · Đang tìm Peers", short).into()
            } else if !p.info_hash.is_empty() {
                format!("magnet:?xt=urn:btih:{}... · Đang tìm Peers", &p.info_hash[..p.info_hash.len().min(12)]).into()
            } else {
                "Đang kết nối DHT & Tracker...".into()
            });

            let pending_files_changed = prev
                .as_ref()
                .map(|pr| pr.pending_add.files != p.files)
                .unwrap_or(true);
            if pending_files_changed {
                let rows = build_file_rows(&p.files);
                sync_vec_model(&self.pending_files_model, &rows);
            }
        }

        // 2. Update TorrentManagerWindow models while the window is visible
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
        }

        drop(prev);
        if snap_changed {
            *self.last_snap.borrow_mut() = Some(snap);
        }
    }

    pub fn inspect_dropped(&self, torrent_path: String) {
        self.ctrl
            .send(TorrentCommand::InspectInputInIsland(torrent_path));
    }

    pub fn stop(&self) {
        self.ipc.stop();
        self.ctrl.stop();
    }
}
