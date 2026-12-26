use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::core::platform;
use crate::features::ocr::module::read_clipboard_text;
use crate::{
    DyiLabWindow, TelegramCloudWindow, TelegramState, TgExplorerItem, TgGridRow, WIN_TG_CLOUD,
};

use super::module::{
    format_bytes, normalize_folder_path, parent_folder_path, TgCloudController, TgCloudSnapshot,
    TgCommand,
};

pub struct TelegramBridge {
    ctrl: Rc<TgCloudController>,
    last_rev: Cell<u64>,
    selected_idx: Cell<usize>,
    current_folder: Rc<RefCell<String>>,
    items_model: Rc<VecModel<TgExplorerItem>>,
    grid_model: Rc<VecModel<TgGridRow>>,
}

impl TelegramBridge {
    pub fn init(ui: &DyiLabWindow, mgr_ui: &TelegramCloudWindow) -> Self {
        let ctrl = Rc::new(TgCloudController::start());
        let items_model = Rc::new(VecModel::<TgExplorerItem>::default());
        let grid_model = Rc::new(VecModel::<TgGridRow>::default());
        mgr_ui.set_items(ModelRc::from(items_model.clone()));
        mgr_ui.set_grid_rows(ModelRc::from(grid_model.clone()));

        let initial_snap = ctrl.snapshot();
        mgr_ui.set_token_input(initial_snap.bot_token.clone().into());
        mgr_ui.set_chat_id_input(initial_snap.chat_id.clone().into());
        mgr_ui.set_show_config(!initial_snap.configured);
        mgr_ui.set_current_folder("/".into());

        let selected_idx = Rc::new(Cell::new(0usize));
        let current_folder = Rc::new(RefCell::new("/".to_string()));

        // ─── DYI HUD Callbacks ───
        let s = ui.global::<TelegramState>();
        {
            let c = ctrl.clone();
            s.on_toggle_enabled(move || c.send(TgCommand::ToggleEnabled));
        }
        {
            let c = ctrl.clone();
            s.on_cancel_transfer(move || c.cancel_transfer());
        }
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            s.on_upload_file(move || {
                if let Some(path) = platform::pick_any_file_dialog() {
                    c.send(TgCommand::UploadFiles {
                        paths: vec![path],
                        folder: cf.borrow().clone(),
                    });
                }
            });
        }
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            s.on_upload_folder_zip(move || {
                if let Some(dir) = platform::pick_folder_dialog() {
                    let folder_target = cf.borrow().clone();
                    let dir_path = std::path::PathBuf::from(&dir);
                    let folder_name = dir_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("folder")
                        .to_string();
                    let parent_dir = dir_path
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| std::path::PathBuf::from("."));
                    let zip_path = std::env::temp_dir().join(format!("{}.zip", folder_name));
                    let _ = std::fs::remove_file(&zip_path);
                    let mut cmd = std::process::Command::new("tar.exe");
                    cmd.args(["-a", "-c", "-f"])
                        .arg(&zip_path)
                        .arg("-C")
                        .arg(&parent_dir)
                        .arg(&folder_name);
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    if let Ok(status) = cmd.status() {
                        if status.success() && zip_path.is_file() {
                            c.send(TgCommand::UploadFiles {
                                paths: vec![zip_path.to_string_lossy().to_string()],
                                folder: folder_target,
                            });
                        }
                    }
                }
            });
        }
        {
            let c = ctrl.clone();
            let sel = selected_idx.clone();
            s.on_download_selected(move || {
                let snap = c.snapshot();
                if snap.files.is_empty() {
                    return;
                }
                let idx = sel.get().min(snap.files.len() - 1);
                c.send(TgCommand::DownloadFile {
                    id: snap.files[idx].id.clone(),
                });
            });
        }
        {
            let c = ctrl.clone();
            let sel = selected_idx.clone();
            let ui_weak = ui.as_weak();
            s.on_prev_file(move || {
                let snap = c.snapshot();
                if snap.files.is_empty() {
                    return;
                }
                let cur = sel.get();
                let next = if cur == 0 { snap.files.len() - 1 } else { cur - 1 };
                sel.set(next);
                if let Some(u) = ui_weak.upgrade() {
                    Self::apply_hud(&u, &snap, next);
                }
            });
        }
        {
            let c = ctrl.clone();
            let sel = selected_idx.clone();
            let ui_weak = ui.as_weak();
            s.on_next_file(move || {
                let snap = c.snapshot();
                if snap.files.is_empty() {
                    return;
                }
                let next = (sel.get() + 1) % snap.files.len();
                sel.set(next);
                if let Some(u) = ui_weak.upgrade() {
                    Self::apply_hud(&u, &snap, next);
                }
            });
        }
        s.on_open_folder(|| {
            let dir = TgCloudController::cloud_downloads_dir();
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
        });
        s.on_open_manager(|| {
            platform::set_window_visible_for(WIN_TG_CLOUD, true);
        });

        // ─── Manager Window Callbacks ───
        {
            let c = ctrl.clone();
            mgr_ui.on_toggle_enabled(move || c.send(TgCommand::ToggleEnabled));
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_cancel_transfer(move || c.cancel_transfer());
        }
        {
            let mgr_weak = mgr_ui.as_weak();
            mgr_ui.on_paste_token(move || {
                if let Some(clip) = read_clipboard_text() {
                    if let Some(m) = mgr_weak.upgrade() {
                        m.set_token_input(clip.trim().into());
                    }
                }
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_detect_chat_id(move |token| {
                c.send(TgCommand::DetectChatId {
                    token: token.to_string(),
                });
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_save_config(move |token, chat_id| {
                c.send(TgCommand::SaveAndTest {
                    token: token.to_string(),
                    chat_id: chat_id.to_string(),
                });
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_sync_cloud(move || {
                c.send(TgCommand::SyncFromTelegram);
            });
        }
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            mgr_ui.on_upload_file(move || {
                if let Some(path) = platform::pick_any_file_dialog() {
                    c.send(TgCommand::UploadFiles {
                        paths: vec![path],
                        folder: cf.borrow().clone(),
                    });
                }
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_download_file(move |id| {
                c.send(TgCommand::DownloadFile { id: id.to_string() });
            });
        }
        {
            let c = ctrl.clone();
            mgr_ui.on_delete_item(move |is_folder, id| {
                if is_folder {
                    c.send(TgCommand::DeleteFolder {
                        path: id.to_string(),
                    });
                } else {
                    c.send(TgCommand::DeleteFile { id: id.to_string() });
                }
            });
        }
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            let mgr_weak = mgr_ui.as_weak();
            let im = items_model.clone();
            let gm = grid_model.clone();
            mgr_ui.on_open_folder(move |path| {
                let norm = normalize_folder_path(path.as_str());
                *cf.borrow_mut() = norm.clone();
                if let Some(m) = mgr_weak.upgrade() {
                    m.set_current_folder(norm.clone().into());
                    let q = m.get_search_query().to_string();
                    Self::sync_explorer(&im, &gm, &c.snapshot(), &norm, &q);
                }
            });
        }
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            let mgr_weak = mgr_ui.as_weak();
            let im = items_model.clone();
            let gm = grid_model.clone();
            mgr_ui.on_go_up(move || {
                let up = parent_folder_path(&cf.borrow());
                *cf.borrow_mut() = up.clone();
                if let Some(m) = mgr_weak.upgrade() {
                    m.set_current_folder(up.clone().into());
                    let q = m.get_search_query().to_string();
                    Self::sync_explorer(&im, &gm, &c.snapshot(), &up, &q);
                }
            });
        }
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            mgr_ui.on_create_folder(move |name| {
                c.send(TgCommand::CreateFolder {
                    parent: cf.borrow().clone(),
                    name: name.to_string(),
                });
            });
        }
        mgr_ui.on_open_local_folder(|| {
            let dir = TgCloudController::cloud_downloads_dir();
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
        });
        {
            let c = ctrl.clone();
            let cf = current_folder.clone();
            let im = items_model.clone();
            let gm = grid_model.clone();
            mgr_ui.on_search_changed(move |q| {
                Self::sync_explorer(&im, &gm, &c.snapshot(), &cf.borrow(), q.as_str());
            });
        }
        mgr_ui.on_close_window(|| {
            platform::set_window_visible_for(WIN_TG_CLOUD, false);
        });

        let bridge = Self {
            ctrl,
            last_rev: Cell::new(0),
            selected_idx: Cell::new(0),
            current_folder,
            items_model,
            grid_model,
        };
        let _ = selected_idx;
        bridge.apply_all(ui, mgr_ui, &initial_snap);
        bridge
    }

    pub fn is_configured(&self) -> bool {
        let s = self.ctrl.snapshot();
        s.enabled && s.configured
    }

    pub fn upload_paths(&self, paths: Vec<String>) {
        if !paths.is_empty() {
            self.ctrl.send(TgCommand::UploadFiles {
                paths,
                folder: self.current_folder.borrow().clone(),
            });
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow, mgr_ui: &TelegramCloudWindow) {
        let snap = self.ctrl.snapshot();
        if snap.rev == self.last_rev.get() {
            return;
        }
        self.last_rev.set(snap.rev);
        self.apply_all(ui, mgr_ui, &snap);
    }

    fn apply_all(&self, ui: &DyiLabWindow, mgr_ui: &TelegramCloudWindow, snap: &TgCloudSnapshot) {
        if snap.files.is_empty() {
            self.selected_idx.set(0);
        } else if self.selected_idx.get() >= snap.files.len() {
            self.selected_idx.set(snap.files.len() - 1);
        }
        Self::apply_hud(ui, snap, self.selected_idx.get());

        mgr_ui.set_enabled(snap.enabled);
        mgr_ui.set_configured(snap.configured);
        mgr_ui.set_connected(snap.connected);
        mgr_ui.set_busy(snap.busy);
        mgr_ui.set_progress(snap.progress);
        mgr_ui.set_status_text(snap.status.clone().into());
        mgr_ui.set_bot_username(snap.bot_username.clone().into());
        mgr_ui.set_chat_label(snap.chat_label.clone().into());
        mgr_ui.set_file_count(snap.files.len() as i32);
        mgr_ui.set_total_size_text(format_bytes(snap.total_bytes).into());
        if !snap.chat_id.is_empty() && mgr_ui.get_chat_id_input().is_empty() {
            mgr_ui.set_chat_id_input(snap.chat_id.clone().into());
        }

        let cur = self.current_folder.borrow().clone();
        let q = mgr_ui.get_search_query().to_string();
        Self::sync_explorer(&self.items_model, &self.grid_model, snap, &cur, &q);
    }

    fn apply_hud(ui: &DyiLabWindow, snap: &TgCloudSnapshot, sel_idx: usize) {
        let st = ui.global::<TelegramState>();
        st.set_enabled(snap.enabled);
        st.set_configured(snap.configured);
        st.set_connected(snap.connected);
        st.set_busy(snap.busy);
        st.set_is_uploading(snap.is_uploading);
        st.set_is_downloading(snap.is_downloading);
        st.set_progress(snap.progress);
        st.set_status(snap.status.clone().into());
        st.set_bot_label(snap.bot_username.clone().into());
        st.set_chat_label(snap.chat_label.clone().into());
        st.set_file_count(snap.files.len() as i32);
        st.set_total_size_text(format_bytes(snap.total_bytes).into());
        st.set_active_file_name(snap.active_file_name.clone().into());

        if let Some(item) = snap.files.get(sel_idx) {
            st.set_has_selected(true);
            st.set_sel_index(sel_idx as i32);
            st.set_sel_name(item.name.clone().into());
            st.set_sel_size_text(format_bytes(item.size).into());
            st.set_sel_date(item.uploaded_at.clone().into());
            st.set_sel_kind(item.kind_tag.clone().into());
        } else {
            st.set_has_selected(false);
            st.set_sel_index(0);
        }
    }

    fn sync_explorer(
        items_model: &VecModel<TgExplorerItem>,
        grid_model: &VecModel<TgGridRow>,
        snap: &TgCloudSnapshot,
        current_folder: &str,
        query: &str,
    ) {
        let q = query.trim().to_lowercase();
        let cur = normalize_folder_path(current_folder);
        let mut combined: Vec<TgExplorerItem> = Vec::new();

        if q.is_empty() {
            // Direct child folders of `cur`
            let mut child_folders: BTreeSet<String> = BTreeSet::new();
            let prefix = if cur == "/" {
                "/".to_string()
            } else {
                format!("{}/", cur)
            };
            for f in &snap.folders {
                if let Some(rest) = f.strip_prefix(&prefix) {
                    if let Some(seg) = rest.split('/').next() {
                        if !seg.is_empty() {
                            let child_path = if cur == "/" {
                                format!("/{}", seg)
                            } else {
                                format!("{}/{}", cur, seg)
                            };
                            child_folders.insert(child_path);
                        }
                    }
                }
            }

            for child in child_folders {
                let name = child.rsplit('/').next().unwrap_or(&child).to_string();
                let child_prefix = format!("{}/", child);
                let count = snap
                    .files
                    .iter()
                    .filter(|f| f.folder == child || f.folder.starts_with(&child_prefix))
                    .count();
                combined.push(TgExplorerItem {
                    is_folder: true,
                    id: child.into(),
                    name: name.into(),
                    sub_text: format!("{} file(s)", count).into(),
                    kind_tag: "DIR".into(),
                    chunk_count: 0,
                });
            }

            // Files directly inside `cur`
            for f in &snap.files {
                if normalize_folder_path(&f.folder) == cur {
                    let sub = if f.chunks.len() > 1 {
                        format!(
                            "{} · {} parts · {}",
                            format_bytes(f.size),
                            f.chunks.len(),
                            f.uploaded_at
                        )
                    } else {
                        format!("{} · {}", format_bytes(f.size), f.uploaded_at)
                    };
                    combined.push(TgExplorerItem {
                        is_folder: false,
                        id: f.id.clone().into(),
                        name: f.name.clone().into(),
                        sub_text: sub.into(),
                        kind_tag: f.kind_tag.clone().into(),
                        chunk_count: f.chunks.len() as i32,
                    });
                }
            }
        } else {
            // Search across all folders & files
            for f in &snap.files {
                if f.name.to_lowercase().contains(&q) || f.folder.to_lowercase().contains(&q) {
                    combined.push(TgExplorerItem {
                        is_folder: false,
                        id: f.id.clone().into(),
                        name: f.name.clone().into(),
                        sub_text: format!("{} · {}", format_bytes(f.size), f.folder).into(),
                        kind_tag: f.kind_tag.clone().into(),
                        chunk_count: f.chunks.len() as i32,
                    });
                }
            }
        }

        sync_vec_model(items_model, &combined);

        let dummy = TgExplorerItem {
            is_folder: false,
            id: "".into(),
            name: "".into(),
            sub_text: "".into(),
            kind_tag: "".into(),
            chunk_count: 0,
        };
        let mut rows: Vec<TgGridRow> = Vec::with_capacity((combined.len() + 3) / 4);
        for chunk in combined.chunks(4) {
            rows.push(TgGridRow {
                c0_valid: !chunk.is_empty(),
                c0: chunk.first().cloned().unwrap_or_else(|| dummy.clone()),
                c1_valid: chunk.len() > 1,
                c1: chunk.get(1).cloned().unwrap_or_else(|| dummy.clone()),
                c2_valid: chunk.len() > 2,
                c2: chunk.get(2).cloned().unwrap_or_else(|| dummy.clone()),
                c3_valid: chunk.len() > 3,
                c3: chunk.get(3).cloned().unwrap_or_else(|| dummy.clone()),
            });
        }
        sync_vec_model(grid_model, &rows);
    }
    pub fn stop(&self) {
        self.ctrl.cancel_transfer();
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
