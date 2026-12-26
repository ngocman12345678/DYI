use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::core::config::{save_dyi_config, DyiConfig};
use crate::core::platform;
use crate::{AutoclickState, DyiLabWindow};

use super::module::{AutoclickEngine, ClickMode, HotkeyKind, MouseButtonKind};

pub struct AutoclickBridge {
    engine: Rc<RefCell<AutoclickEngine>>,
    last_state: RefCell<(bool, i32)>,
}

impl AutoclickBridge {
    pub fn init(ui: &DyiLabWindow, config: Rc<RefCell<DyiConfig>>) -> Self {
        let engine = Rc::new(RefCell::new(AutoclickEngine::new()));
        let s = ui.global::<AutoclickState>();
        {
            let cfg = config.borrow();
            let mut eng = engine.borrow_mut();
            eng.set_interval_ms(cfg.autoclick_interval_ms.clamp(10, 500));
            let btn = MouseButtonKind::from_index(cfg.autoclick_button);
            eng.set_button_kind(btn);
            eng.set_jitter_enabled(cfg.autoclick_jitter);
            let hk = HotkeyKind::from_index(cfg.autoclick_hotkey);
            eng.set_hotkey_kind(hk);

            let actual = eng.interval_ms();
            let cps = eng.cps_estimate();
            let cps_str = if cps >= 10.0 {
                format!("{:.0}/s", cps)
            } else {
                format!("{:.1}/s", cps)
            };
            s.set_interval_ms(actual as i32);
            s.set_cps_text(cps_str.into());
            s.set_cps_num(cps.round().clamp(1.0, 100.0) as i32);
            s.set_button(btn.index());
            s.set_jitter(cfg.autoclick_jitter);
            s.set_hotkey(hk.index());
            s.set_hotkey_label(hk.label().into());
        }

        let toggle_fn = {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            Rc::new(move || {
                let now_running = engine.borrow().toggle();
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<AutoclickState>();
                    st.set_running(now_running);
                    st.set_count(engine.borrow().click_count() as i32);
                    if now_running {
                        u.set_active_tab(2);
                    }
                }
            })
        };

        {
            let toggle = toggle_fn.clone();
            platform::set_autoclick_hotkey_vk(engine.borrow().hotkey_kind().vk_code());
            platform::set_autoclick_hotkey_callback(Box::new(move || toggle()));
        }
        {
            let toggle = toggle_fn.clone();
            s.on_toggle(move || toggle());
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_set_interval(move |ms| {
                let eng = engine.borrow();
                eng.set_interval_ms(ms.max(10) as u32);
                let actual = eng.interval_ms();
                {
                    let mut c = cfg.borrow_mut();
                    c.autoclick_interval_ms = actual;
                    save_dyi_config(&c);
                }
                let cps = eng.cps_estimate();
                let cps_str = if cps >= 10.0 {
                    format!("{:.0}/s", cps)
                } else {
                    format!("{:.1}/s", cps)
                };
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<AutoclickState>();
                    st.set_interval_ms(actual as i32);
                    st.set_cps_text(cps_str.into());
                    st.set_cps_num(cps.round().clamp(1.0, 100.0) as i32);
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_set_button(move |idx| {
                let btn = MouseButtonKind::from_index(idx);
                engine.borrow().set_button_kind(btn);
                {
                    let mut c = cfg.borrow_mut();
                    c.autoclick_button = btn.index();
                    save_dyi_config(&c);
                }
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<AutoclickState>().set_button(btn.index());
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_toggle_jitter(move || {
                let eng = engine.borrow();
                let next = !eng.jitter_enabled();
                eng.set_jitter_enabled(next);
                {
                    let mut c = cfg.borrow_mut();
                    c.autoclick_jitter = next;
                    save_dyi_config(&c);
                }
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<AutoclickState>().set_jitter(next);
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            s.on_set_click_mode(move |idx| {
                let m = ClickMode::from_index(idx);
                engine.borrow().set_click_mode(m);
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<AutoclickState>().set_click_mode(m.index());
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            s.on_toggle_repeat_limit(move || {
                let eng = engine.borrow();
                let next = if eng.repeat_limit() == 0 { 500 } else { 0 };
                eng.set_repeat_limit(next);
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<AutoclickState>().set_repeat_limit(next as i32);
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            let cfg = config.clone();
            s.on_set_hotkey(move |idx| {
                let hk = HotkeyKind::from_index(idx);
                engine.borrow_mut().set_hotkey_kind(hk);
                platform::set_autoclick_hotkey_vk(hk.vk_code());
                {
                    let mut c = cfg.borrow_mut();
                    c.autoclick_hotkey = hk.index();
                    save_dyi_config(&c);
                }
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<AutoclickState>();
                    st.set_hotkey(hk.index());
                    st.set_hotkey_label(hk.label().into());
                }
            });
        }

        Self {
            engine,
            last_state: RefCell::new((false, -1)),
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        let state = (
            self.engine.borrow().is_running(),
            self.engine.borrow().click_count() as i32,
        );
        if *self.last_state.borrow() != state {
            *self.last_state.borrow_mut() = state;
            let st = ui.global::<AutoclickState>();
            st.set_running(state.0);
            st.set_count(state.1);
        }
    }

    pub fn stop(&self) {
        self.engine.borrow().stop();
    }
}
