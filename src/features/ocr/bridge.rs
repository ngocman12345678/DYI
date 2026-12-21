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
        let ctrl = Rc::new(OcrController::start(initial_offline));
        let s = ui.global::<OcrState>();
        s.set_offline_mode(initial_offline);
        s.set_engine_label(if initial_offline { "Offline" } else { "Google" }.into());

        #[cfg(windows)]
        {
            let c = ctrl.clone();
            s.on_open_google_web(move || {
                use windows::core::{w, HSTRING, PCWSTR};
                use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
                let snap = c.snapshot();
                if !snap.status_text.contains("(429)") { return; }
                if let Some(url) = super::module::web_translation_url(&snap.original_text,snap.target_lang) {
                    let target = HSTRING::from(url);
                    unsafe {
                        ShellExecuteW(None, w!("open"), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
                    }
                }
            });
        }

        let trigger_snip = {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            Rc::new(move || {
                if let Some(u) = ui_weak.upgrade() {
                    u.set_active_tab(3);
                    let st = u.global::<OcrState>();
                    st.set_busy(true);
                    st.set_status("Drag to select screen region (Esc to cancel)...".into());
                }
                ctrl.send(OcrCommand::SnipAndTranslate);
            })
        };

        {
            let c = ctrl.clone();
            let toggle = Rc::new(move || {
                if !c.snapshot().is_busy {
                    c.send(OcrCommand::ToggleLive);
                }
            });
            let hotkey = toggle.clone();
            platform::set_ocr_hotkey_callback(Box::new(move || hotkey()));
            s.on_toggle_live(move || toggle());
        }
        {
            let t = trigger_snip.clone();
            s.on_snip(move || t());
        }
        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_clipboard(move || {
                let snap = ctrl.snapshot();
                if snap.live || snap.is_busy { return; }
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<OcrState>();
                    st.set_busy(true);
                    st.set_status("Translating clipboard...".into());
                }
                ctrl.send(OcrCommand::TranslateClipboard);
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
                }
                ctrl.send(OcrCommand::SetOfflineMode(next));
            });
        }
        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_set_lang(move |idx| {
                let lang = TargetLang::from_index(idx);
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<OcrState>();
                    st.set_lang(lang.index());
                    st.set_lang_label(lang.label().into());
                }
                ctrl.send(OcrCommand::SetTargetLang(lang));
            });
        }
        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_copy_translated(move || {
                let text = ctrl.snapshot().translated_text;
                ctrl.copy_to_clipboard(&text);
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<OcrState>()
                        .set_status("Copied translation to clipboard".into());
                }
            });
        }
        {
            let ctrl = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_copy_original(move || {
                let text = ctrl.snapshot().original_text;
                ctrl.copy_to_clipboard(&text);
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<OcrState>()
                        .set_status("Copied original text to clipboard".into());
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
        st.set_offline_mode(snap.offline_mode);
        st.set_engine_label(snap.engine_label.clone().into());
        st.set_rate_limited(snap.status_text.contains("(429)"));
        st.set_original(snap.original_text.clone().into());
        st.set_translated(snap.translated_text.clone().into());
        st.set_status(snap.status_text.clone().into());
        if snap.result_version != *self.last_ver.borrow() {
            *self.last_ver.borrow_mut() = snap.result_version;
            if !is_dimmed && !snap.live {
                ui.set_active_tab(3);
                rig.borrow_mut().set_expanded(true);
            }
        }
        *self.last_snap.borrow_mut() = Some(snap);
    }
}
