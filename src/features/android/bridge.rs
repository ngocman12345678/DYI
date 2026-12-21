use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::{DyiLabWindow, PhoneState};

use super::module::{AndroidCommand, AndroidController, AndroidKey, AndroidSnapshot};

pub struct AndroidBridge {
    ctrl: Rc<AndroidController>,
    last_snap: RefCell<Option<AndroidSnapshot>>,
}

impl AndroidBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let ctrl = Rc::new(AndroidController::start());
        let s = ui.global::<PhoneState>();

        {
            let c = ctrl.clone();
            s.on_install_tools(move || c.send(AndroidCommand::InstallTools));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_service(move || c.send(AndroidCommand::ToggleService));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_live(move || c.send(AndroidCommand::ToggleLive));
        }
        {
            let c = ctrl.clone();
            s.on_wifi_action(move || c.send(AndroidCommand::SwitchOrReconnectWifi));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_screen_off(move || c.send(AndroidCommand::ToggleScreenOff));
        }
        {
            let c = ctrl.clone();
            s.on_toggle_audio(move || c.send(AndroidCommand::ToggleAudio));
        }
        {
            let c = ctrl.clone();
            s.on_send_key(move |code| {
                let key = match code {
                    0 => AndroidKey::Back,
                    1 => AndroidKey::Home,
                    2 => AndroidKey::Recents,
                    _ => AndroidKey::Power,
                };
                c.send(AndroidCommand::SendKey(key));
            });
        }

        Self {
            ctrl,
            last_snap: RefCell::new(None),
        }
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        let snap = self.ctrl.snapshot();
        if self.last_snap.borrow().as_ref() == Some(&snap) {
            return;
        }
        let st = ui.global::<PhoneState>();
        st.set_tools_ok(snap.tools_installed);
        st.set_installing(snap.is_installing);
        st.set_busy(snap.is_busy);
        st.set_enabled(snap.service_enabled);
        st.set_connected(snap.connected);
        st.set_wifi(snap.is_wifi);
        st.set_live(snap.is_live);
        st.set_name(snap.device_name.clone().into());
        let batt = if snap.battery_pct >= 0 {
            format!("{}%", snap.battery_pct)
        } else {
            String::new()
        };
        st.set_battery_text(batt.into());
        st.set_screen_off(snap.screen_off);
        st.set_audio(snap.audio_enabled);
        st.set_has_saved_ip(!snap.saved_wifi_ip.is_empty());
        st.set_status(snap.status_text.clone().into());
        *self.last_snap.borrow_mut() = Some(snap);
    }

    pub fn connected_battery(&self) -> Option<(String, i32)> {
        let snap = self.ctrl.snapshot();
        if snap.service_enabled && snap.connected && snap.battery_pct >= 0 {
            let name = if snap.device_name.trim().is_empty() {
                "Android Phone".to_string()
            } else {
                snap.device_name
            };
            Some((name, snap.battery_pct))
        } else {
            None
        }
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}
