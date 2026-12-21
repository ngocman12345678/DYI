use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::core::platform;
use crate::{AutoclickState, DyiLabWindow};

use super::module::{AutoclickEngine, HotkeyKind, MouseButtonKind};

pub struct AutoclickBridge {
    engine: Rc<RefCell<AutoclickEngine>>,
    last_state: RefCell<(bool, i32)>,
}

impl AutoclickBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let engine = Rc::new(RefCell::new(AutoclickEngine::new()));
        let s = ui.global::<AutoclickState>();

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
            s.on_set_interval(move |ms| {
                let eng = engine.borrow();
                eng.set_interval_ms(ms.max(10) as u32);
                let actual = eng.interval_ms();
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
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            s.on_set_button(move |idx| {
                let btn = MouseButtonKind::from_index(idx);
                engine.borrow().set_button_kind(btn);
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<AutoclickState>().set_button(btn.index());
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            s.on_toggle_jitter(move || {
                let eng = engine.borrow();
                let next = !eng.jitter_enabled();
                eng.set_jitter_enabled(next);
                if let Some(u) = ui_weak.upgrade() {
                    u.global::<AutoclickState>().set_jitter(next);
                }
            });
        }
        {
            let engine = engine.clone();
            let ui_weak = ui.as_weak();
            s.on_set_hotkey(move |idx| {
                let hk = HotkeyKind::from_index(idx);
                engine.borrow_mut().set_hotkey_kind(hk);
                platform::set_autoclick_hotkey_vk(hk.vk_code());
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
