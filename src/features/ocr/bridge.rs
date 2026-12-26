use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::core::config::{save_dyi_config, DyiConfig};
use crate::core::platform;
use crate::core::shapes::DyiSpringRig;
use crate::{DyiLabWindow, OcrState};

use super::module::{OcrCommand, OcrController, OcrSnapshot, TargetLang};

pub struct OcrBridge {
    ctrl: Rc<OcrController>,
    last_rev: Cell<u64>,
    last_ver: RefCell<u64>,
    last_snap: RefCell<Option<OcrSnapshot>>,
}

impl OcrBridge {
    pub fn init(ui: &DyiLabWindow, config: Rc<RefCell<DyiConfig>>) -> Self {
        let initial_offline = config.borrow().ocr_offline;
        let initial_lang = TargetLang::from_index(config.borrow().ocr_lang);
        let ctrl = Rc::new(OcrController::start(initial_offline));
        ctrl.send(OcrCommand::SetTargetLang(initial_lang));
        let s = ui.global::<OcrState>();
        s.set_offline_mode(initial_offline);
        s.set_engine_label(if initial_offline { "Offline (ONNX)" } else { "Online (Google)" }.into());
        s.set_lang(initial_lang.index());
        s.set_lang_label(initial_lang.label().into());
        s.set_lang_display(initial_lang.display_name().into());

        // Alt+T and "Quét vùng (Alt + T)" always start a fresh realtime region selection.
        {
            let c = ctrl.clone();
            let ui_weak = ui.as_weak();
            let scan = Rc::new(move || {
                if let Some(u) = ui_weak.upgrade() {
                    u.set_active_tab(3);
                }
                c.send(OcrCommand::ScanRegion);
            });
            let hotkey = scan.clone();
            platform::set_ocr_hotkey_callback(Box::new(move || hotkey()));
            s.on_scan_region(move || scan());
        }

        {
            let c = ctrl.clone();
            s.on_toggle_overlay(move || {
                c.send(OcrCommand::ToggleOverlayHidden);
            });
        }

        {
            let c = ctrl.clone();
            s.on_stop_region(move || {
                c.send(OcrCommand::StopRegion);
            });
        }

        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_toggle_offline(move || {
                let next = {
                    let mut c = cfg.borrow_mut();
                    c.ocr_offline = !c.ocr_offline;
                    save_dyi_config(&c);
                    c.ocr_offline
                };
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<OcrState>();
                    st.set_offline_mode(next);
                    st.set_engine_label(if next { "Offline (ONNX)" } else { "Online (Google)" }.into());
                }
                ctrl.send(OcrCommand::SetOfflineMode(next));
            });
        }

        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_cycle_lang(move || {
                let next_lang = {
                    let mut c = cfg.borrow_mut();
                    let next = TargetLang::from_index(c.ocr_lang).next();
                    c.ocr_lang = next.index();
                    save_dyi_config(&c);
                    next
                };
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<OcrState>();
                    st.set_lang(next_lang.index());
                    st.set_lang_label(next_lang.label().into());
                    st.set_lang_display(next_lang.display_name().into());
                }
                ctrl.send(OcrCommand::SetTargetLang(next_lang));
            });
        }

        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_copy_translated(move || {
                let snap = ctrl.snapshot();
                let text = if !snap.translated_text.is_empty() {
                    snap.translated_text
                } else {
                    snap.original_text
                };
                if !text.is_empty() {
                    ctrl.copy_to_clipboard(&text);
                    if let Some(u) = ui_weak.upgrade() {
                        u.global::<OcrState>()
                            .set_status("Đã sao chép bản dịch vào clipboard".into());
                    }
                }
            });
        }

        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_copy_original(move || {
                let text = ctrl.snapshot().original_text;
                if !text.is_empty() {
                    ctrl.copy_to_clipboard(&text);
                    if let Some(u) = ui_weak.upgrade() {
                        u.global::<OcrState>()
                            .set_status("Đã sao chép văn bản gốc vào clipboard".into());
                    }
                }
            });
        }

        Self {
            ctrl,
            last_rev: Cell::new(0),
            last_ver: RefCell::new(0),
            last_snap: RefCell::new(None),
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow, rig: &RefCell<DyiSpringRig>, is_dimmed: bool) {
        let rev = self.ctrl.revision();
        if rev == self.last_rev.get() {
            return;
        }
        self.last_rev.set(rev);
        let snap = self.ctrl.snapshot();
        if self.last_snap.borrow().as_ref() == Some(&snap) {
            return;
        }
        let st = ui.global::<OcrState>();
        st.set_busy(snap.is_busy);
        st.set_live(snap.live);
        st.set_paused(snap.paused);
        st.set_overlay_hidden(snap.overlay_hidden);
        st.set_offline_mode(snap.offline_mode);
        let eng_text = if snap.offline_mode {
            format!("Offline ({})", snap.engine_label)
        } else {
            "Online (Google)".to_string()
        };
        st.set_engine_label(eng_text.into());
        st.set_rate_limited(snap.status_text.contains("(429)"));
        st.set_has_error(snap.has_error);
        st.set_error_title(snap.error_title.clone().into());
        st.set_error_detail(snap.error_detail.clone().into());
        st.set_original(snap.original_text.clone().into());
        st.set_translated(snap.translated_text.clone().into());
        st.set_status(snap.status_text.clone().into());
        st.set_lang(snap.target_lang.index());
        st.set_lang_label(snap.target_lang.label().into());
        st.set_lang_display(snap.target_lang.display_name().into());

        let region_text = if snap.region_w > 0 && snap.region_h > 0 {
            format!("{} × {} px", snap.region_w, snap.region_h)
        } else {
            "Chưa chọn vùng".to_string()
        };
        st.set_region_size_text(region_text.into());

        let telemetry = if snap.latency_ms > 0 && snap.block_count > 0 {
            format!("{} ms · {} khối", snap.latency_ms, snap.block_count)
        } else if snap.latency_ms > 0 {
            format!("{} ms", snap.latency_ms)
        } else if snap.live {
            "Realtime".to_string()
        } else {
            "Sẵn sàng".to_string()
        };
        st.set_telemetry_text(telemetry.into());

        if snap.result_version != *self.last_ver.borrow() {
            *self.last_ver.borrow_mut() = snap.result_version;
            if !is_dimmed && !snap.live {
                ui.set_active_tab(3);
                rig.borrow_mut().set_expanded(true);
            }
        }
        *self.last_snap.borrow_mut() = Some(snap);
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}
