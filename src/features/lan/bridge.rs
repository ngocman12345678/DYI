use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use slint::ComponentHandle;

use crate::core::platform;
use crate::features::ocr::module as clipboard;
use crate::{DyiLabWindow, LanState};

use super::module::lan_transfer::{LanSnapshot, LanTransferServer};
use super::module::qr::render_qr_slint_image;

pub struct LanBridge {
    server: Arc<LanTransferServer>,
    last_rev: Cell<u64>,
    last_snap: RefCell<Option<LanSnapshot>>,
    last_qr_url: Rc<RefCell<String>>,
    last_peer_connected: Rc<Cell<bool>>,
}

impl LanBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let server = Arc::new(LanTransferServer::new());
        let last_qr_url = Rc::new(RefCell::new(String::new()));
        let last_peer_connected = Rc::new(Cell::new(false));
        let s = ui.global::<LanState>();

        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            s.on_toggle(move || {
                if let Some(u) = ui_weak.upgrade() {
                    let msg = if srv.is_running() {
                        "Đang dừng máy chủ LAN..."
                    } else {
                        "Đang bật máy chủ LAN..."
                    };
                    u.global::<LanState>().set_status(msg.into());
                }
                let srv_bg = srv.clone();
                let ui_bg = ui_weak.clone();
                std::thread::Builder::new()
                    .name("dyi-lan-toggle".into())
                    .spawn(move || {
                        srv_bg.toggle();
                        let _ = ui_bg.upgrade_in_event_loop(|_| {});
                    })
                    .ok();
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            s.on_toggle_remote(move || {
                let srv_bg = srv.clone();
                let ui_bg = ui_weak.clone();
                std::thread::Builder::new()
                    .name("dyi-lan-remote".into())
                    .spawn(move || {
                        srv_bg.toggle_remote();
                        let _ = ui_bg.upgrade_in_event_loop(|_| {});
                    })
                    .ok();
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            let qr_cache = last_qr_url.clone();
            let peer_cache = last_peer_connected.clone();
            s.on_share_file(move || {
                if let Some(path) = platform::pick_any_file_dialog() {
                    srv.add_shared_file(&path);
                    if let Some(u) = ui_weak.upgrade() {
                        Self::apply_snap(&u, &srv.snapshot(), &qr_cache, &peer_cache);
                    }
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            let qr_cache = last_qr_url.clone();
            let peer_cache = last_peer_connected.clone();
            s.on_share_clipboard(move || {
                if let Some(clip) = clipboard::read_clipboard_text() {
                    if !clip.trim().is_empty() {
                        srv.set_shared_text(clip);
                        if let Some(u) = ui_weak.upgrade() {
                            Self::apply_snap(&u, &srv.snapshot(), &qr_cache, &peer_cache);
                        }
                        return;
                    }
                }
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<LanState>()
                        .set_status("Clipboard PC chưa có văn bản để chia sẻ".into());
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            s.on_copy_url(move || {
                let url = srv.snapshot().url;
                if !url.is_empty() {
                    clipboard::write_clipboard_text(&url);
                    if let Some(u) = ui_weak.upgrade() {
                        u.global::<LanState>()
                            .set_status(format!("Đã sao chép {}", url).into());
                    }
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            s.on_copy_received_text(move || {
                let txt = srv.snapshot().last_received_text;
                if !txt.is_empty() {
                    clipboard::write_clipboard_text(&txt);
                    if let Some(u) = ui_weak.upgrade() {
                        u.global::<LanState>()
                            .set_status("Đã sao chép văn bản nhận được vào Clipboard".into());
                    }
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            s.on_open_last_file(move || {
                let fname = srv.snapshot().last_received_file;
                if fname.is_empty() {
                    return;
                }
                let full_path = LanTransferServer::downloads_dir().join(&fname);
                if !full_path.exists() {
                    if let Some(u) = ui_weak.upgrade() {
                        u.global::<LanState>()
                            .set_status("Không tìm thấy tệp vừa nhận".into());
                    }
                    return;
                }
                #[cfg(windows)]
                {
                    use windows::core::{w, HSTRING, PCWSTR};
                    use windows::Win32::UI::{
                        Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL,
                    };
                    let target = HSTRING::from(full_path.to_string_lossy().as_ref());
                    unsafe {
                        ShellExecuteW(
                            None,
                            w!("open"),
                            &target,
                            PCWSTR::null(),
                            PCWSTR::null(),
                            SW_SHOWNORMAL,
                        );
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = std::process::Command::new("open").arg(&full_path).spawn();
                }
            });
        }
        {
            s.on_open_folder(|| {
                let dir = LanTransferServer::downloads_dir();
                let _ = std::process::Command::new("explorer").arg(dir).spawn();
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            let qr_cache = last_qr_url.clone();
            let peer_cache = last_peer_connected.clone();
            s.on_deny_peer(move || {
                srv.deny_pending_peer();
                if let Some(u) = ui_weak.upgrade() {
                    Self::apply_snap(&u, &srv.snapshot(), &qr_cache, &peer_cache);
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            let qr_cache = last_qr_url.clone();
            let peer_cache = last_peer_connected.clone();
            s.on_cancel_transfer(move || {
                srv.cancel_transfer();
                if let Some(u) = ui_weak.upgrade() {
                    Self::apply_snap(&u, &srv.snapshot(), &qr_cache, &peer_cache);
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            let qr_cache = last_qr_url.clone();
            let peer_cache = last_peer_connected.clone();
            s.on_dismiss_async(move || {
                srv.dismiss_async_state();
                if let Some(u) = ui_weak.upgrade() {
                    Self::apply_snap(&u, &srv.snapshot(), &qr_cache, &peer_cache);
                }
            });
        }
        {
            let srv = server.clone();
            let ui_weak = ui.as_weak();
            let qr_cache = last_qr_url.clone();
            let peer_cache = last_peer_connected.clone();
            s.on_retry_connection(move || {
                srv.retry_connection();
                if let Some(u) = ui_weak.upgrade() {
                    Self::apply_snap(&u, &srv.snapshot(), &qr_cache, &peer_cache);
                }
            });
        }

        Self {
            server,
            last_rev: Cell::new(0),
            last_snap: RefCell::new(None),
            last_qr_url,
            last_peer_connected,
        }
    }

    fn apply_snap(
        ui: &DyiLabWindow,
        snap: &LanSnapshot,
        last_qr_url: &RefCell<String>,
        last_peer_connected: &Cell<bool>,
    ) {
        let st = ui.global::<LanState>();
        st.set_running(snap.running);
        st.set_peer_connected(snap.peer_connected);
        st.set_remote_on(snap.remote_enabled);
        st.set_remote_pin(snap.remote_pin.clone().into());
        st.set_url(snap.url.clone().into());
        st.set_status(snap.status_text.clone().into());
        st.set_received_count(snap.received_count as i32);
        st.set_shared_count(snap.shared_count as i32);
        st.set_last_text(snap.last_received_text.clone().into());
        st.set_last_file(snap.last_received_file.clone().into());
        st.set_async_state(snap.async_state);
        st.set_peer_name(snap.peer_name.clone().into());
        st.set_peer_ip(snap.peer_ip.clone().into());
        st.set_xfer_title(snap.xfer_title.clone().into());
        st.set_xfer_collapsed_text(snap.xfer_collapsed_text.clone().into());
        st.set_xfer_speed_text(snap.xfer_speed_text.clone().into());
        st.set_xfer_speed_eta_text(snap.xfer_speed_eta_text.clone().into());
        st.set_xfer_size_text(snap.xfer_size_text.clone().into());
        st.set_xfer_pct(snap.xfer_pct);
        st.set_done_title(snap.done_title.clone().into());
        st.set_done_sub(snap.done_sub.clone().into());
        st.set_done_collapsed_text(snap.done_collapsed_text.clone().into());
        st.set_error_title(snap.error_title.clone().into());
        st.set_error_sub(snap.error_sub.clone().into());

        if snap.running && !snap.url.is_empty() {
            let mut prev_url = last_qr_url.borrow_mut();
            let url_changed = *prev_url != snap.url;
            if url_changed {
                if let Some(img) = render_qr_slint_image(&snap.url) {
                    st.set_qr_image(img);
                    st.set_has_qr(true);
                    *prev_url = snap.url.clone();
                } else {
                    st.set_has_qr(false);
                }
                // Freshly started server -> open Big QR stage automatically when not yet connected
                st.set_qr_expanded(!snap.peer_connected);
            }
            if snap.peer_connected && !last_peer_connected.get() {
                // Auto-collapse Big QR into full controls once phone opens the LAN page
                st.set_qr_expanded(false);
            }
            last_peer_connected.set(snap.peer_connected);
        } else {
            st.set_has_qr(false);
            st.set_qr_expanded(false);
            last_qr_url.borrow_mut().clear();
            last_peer_connected.set(false);
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        let rev = self.server.revision();
        if rev == self.last_rev.get() {
            return;
        }
        self.last_rev.set(rev);
        let snap = self.server.snapshot();
        if self.last_snap.borrow().as_ref() != Some(&snap) {
            Self::apply_snap(ui, &snap, &self.last_qr_url, &self.last_peer_connected);
            *self.last_snap.borrow_mut() = Some(snap);
        }
    }

    pub fn is_running(&self) -> bool {
        self.server.is_running()
    }

    pub fn share_dropped_paths(&self, paths: Vec<String>) {
        for p in paths {
            self.server.add_shared_file(&p);
        }
        if !self.server.is_running() {
            let srv_bg = self.server.clone();
            std::thread::Builder::new()
                .name("dyi-lan-drop-start".into())
                .spawn(move || {
                    srv_bg.start();
                })
                .ok();
        }
    }

    pub fn stop(&self) {
        self.server.stop();
    }
}
