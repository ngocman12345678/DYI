use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::core::platform::{self, GlassWindowShape};
use crate::{
    AudioDeviceRowModel, DevicesPopupWindow, DockWindow, MonitorRowModel, UsbDriveRowModel,
    WirelessDeviceRowModel, WIN_DEVICES, WIN_DOCK,
};

use super::module::{
    compute_devices_card_height, summarize_connected_batteries, DeviceCommand, DevicesController,
    WirelessDeviceEntry, WirelessTransport, DEVICES_POPUP_HEIGHT, DEVICES_POPUP_WIDTH,
};

fn apply_devices_glass_shape(page: i32, wireless_count: usize, has_multi_monitor: bool) {
    let card_h = compute_devices_card_height(page, wireless_count, has_multi_monitor);
    platform::set_glass_shape_for(
        WIN_DEVICES,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: DEVICES_POPUP_HEIGHT - card_h - 6.0,
            w: DEVICES_POPUP_WIDTH - 12.0,
            h: card_h,
            radius_top: 12.0,
            radius_bottom: 12.0,
            opacity: 1.0,
        },
    );
}

pub struct DevicesBridge {
    ctrl: Rc<DevicesController>,
    last_rev: Cell<u64>,
    last_phone: RefCell<Option<(String, i32)>>,
}

impl DevicesBridge {
    pub fn init(dev_ui: &DevicesPopupWindow) -> (Self, Rc<dyn Fn(f32, f32)>) {
        let ctrl = Rc::new(DevicesController::start());
        // Perform one lightweight background scan on startup (~150ms, zero idle CPU after)
        // so the Dock Peripherals tooltip & low-battery indicator are immediately live.
        ctrl.send(DeviceCommand::RefreshAll);

        {
            let c = ctrl.clone();
            dev_ui.on_refresh(move || c.send(DeviceCommand::RefreshAll));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_select_monitor(move |idx| c.send(DeviceCommand::SelectMonitor(idx)));
        }
        {
            let c = ctrl.clone();
            let weak = dev_ui.as_weak();
            dev_ui.on_set_brightness(move |pct| {
                let midx = weak
                    .upgrade()
                    .map(|w| w.get_selected_monitor_idx())
                    .unwrap_or(-1);
                c.send(DeviceCommand::SetBrightness {
                    monitor_idx: midx,
                    pct,
                });
            });
        }
        {
            let c = ctrl.clone();
            dev_ui.on_set_volume(move |pct| {
                c.send(DeviceCommand::SetVolume((pct as f32 / 100.0).clamp(0.0, 1.0)));
            });
        }
        {
            let c = ctrl.clone();
            dev_ui.on_toggle_mute(move || c.send(DeviceCommand::ToggleMute));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_select_audio(move |id| c.send(DeviceCommand::SetDefaultAudio(id.to_string())));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_eject_usb(move |letter| c.send(DeviceCommand::EjectUsb(letter.to_string())));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_open_drive(move |path| c.send(DeviceCommand::OpenDrive(path.to_string())));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_open_sound_settings(move || c.send(DeviceCommand::OpenSoundSettings));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_open_bt_settings(move || c.send(DeviceCommand::OpenBluetoothSettings));
        }
        {
            let weak = dev_ui.as_weak();
            dev_ui.on_page_changed(move |page| {
                if let Some(ui) = weak.upgrade() {
                    let wl_n = ui.get_wireless_devices().row_count();
                    let has_multi = ui.get_monitors().row_count() > 1;
                    apply_devices_glass_shape(page, wl_n, has_multi);
                }
            });
        }
        dev_ui.on_close_popup(|| {
            platform::set_window_visible_for(WIN_DEVICES, false);
        });

        let toggle_fn: Rc<dyn Fn(f32, f32)> = {
            let c = ctrl.clone();
            let weak = dev_ui.as_weak();
            Rc::new(move |anchor_x: f32, bar_y: f32| {
                #[cfg(target_os = "windows")]
                if platform::dismissed_devices_on_press() {
                    return;
                }
                let next = !platform::is_window_visible_for(WIN_DEVICES);
                if next {
                    // Always reset back to Home (Quick Settings) on reopen, matching Windows 11
                    let (wl_n, has_multi) = if let Some(ui) = weak.upgrade() {
                        ui.set_active_page(0);
                        (
                            ui.get_wireless_devices().row_count(),
                            ui.get_monitors().row_count() > 1,
                        )
                    } else {
                        let s = c.snapshot();
                        (s.wireless_devices.len(), s.monitors.len() > 1)
                    };
                    c.send(DeviceCommand::RefreshAll);
                    let rel_x = anchor_x - DEVICES_POPUP_WIDTH * 0.5;
                    let rel_y = bar_y - DEVICES_POPUP_HEIGHT - 8.0;
                    apply_devices_glass_shape(0, wl_n, has_multi);
                    platform::set_window_pos_and_visible_for(
                        WIN_DEVICES,
                        WIN_DOCK,
                        rel_x,
                        rel_y,
                        true,
                    );
                } else {
                    platform::set_window_visible_for(WIN_DEVICES, false);
                }
            })
        };

        (
            Self {
                ctrl,
                last_rev: Cell::new(0),
                last_phone: RefCell::new(None),
            },
            toggle_fn,
        )
    }

    pub fn sync(
        &self,
        dev_ui: &DevicesPopupWindow,
        dock_ui: Option<&DockWindow>,
        phone_battery: Option<(String, i32)>,
    ) {
        let snap = self.ctrl.snapshot();
        let phone_changed = *self.last_phone.borrow() != phone_battery;
        if snap.rev == self.last_rev.get() && !phone_changed {
            return;
        }
        self.last_rev.set(snap.rev);
        *self.last_phone.borrow_mut() = phone_battery.clone();

        // Merge connected Android phone battery (if ADB Bridge is connected) with wireless devices
        let mut merged_wireless = snap.wireless_devices;
        if let Some((phone_name, phone_pct)) = phone_battery {
            if !merged_wireless
                .iter()
                .any(|w| w.transport == WirelessTransport::Phone)
            {
                merged_wireless.push(WirelessDeviceEntry {
                    id: "adb:phone".to_string(),
                    name: phone_name,
                    transport: WirelessTransport::Phone,
                    category: "Phone".to_string(),
                    connected: true,
                    battery_pct: phone_pct.clamp(0, 100),
                    charging: false,
                });
            }
        }

        let (dock_tooltip, has_low_battery, known_count) =
            summarize_connected_batteries(&merged_wireless);

        if let Some(dk) = dock_ui {
            dk.set_devices_tooltip(dock_tooltip.into());
            dk.set_devices_low_battery(has_low_battery);
        }

        dev_ui.set_busy(snap.busy);
        dev_ui.set_battery_known_count(known_count);
        dev_ui.set_brightness_supported(snap.brightness_supported);
        dev_ui.set_brightness_pct(snap.brightness_pct);
        dev_ui.set_selected_monitor_idx(snap.selected_monitor_idx);
        dev_ui.set_volume_pct(snap.volume_pct);
        dev_ui.set_volume_muted(snap.volume_muted);

        let wl_count = merged_wireless.len();
        let has_multi_monitor = snap.monitors.len() > 1;
        let mon_rows: Vec<MonitorRowModel> = snap
            .monitors
            .into_iter()
            .enumerate()
            .map(|(i, m)| MonitorRowModel {
                idx: i as i32,
                name: m.name.into(),
                brightness: m.brightness_pct,
                selected: snap.selected_monitor_idx == i as i32,
            })
            .collect();
        dev_ui.set_monitors(ModelRc::new(VecModel::from(mon_rows)));
        if platform::is_window_visible_for(WIN_DEVICES) {
            apply_devices_glass_shape(dev_ui.get_active_page(), wl_count, has_multi_monitor);
        }

        let out_rows: Vec<AudioDeviceRowModel> = snap
            .audio_outputs
            .into_iter()
            .map(|d| AudioDeviceRowModel {
                id: d.id.into(),
                name: d.name.into(),
                is_default: d.is_default,
            })
            .collect();
        dev_ui.set_audio_outputs(ModelRc::new(VecModel::from(out_rows)));

        let in_rows: Vec<AudioDeviceRowModel> = snap
            .audio_inputs
            .into_iter()
            .map(|d| AudioDeviceRowModel {
                id: d.id.into(),
                name: d.name.into(),
                is_default: d.is_default,
            })
            .collect();
        dev_ui.set_audio_inputs(ModelRc::new(VecModel::from(in_rows)));

        let usb_rows: Vec<UsbDriveRowModel> = snap
            .usb_drives
            .into_iter()
            .map(|u| UsbDriveRowModel {
                drive_letter: u.drive_letter.into(),
                root_path: u.root_path.into(),
                label: u.label.into(),
                capacity_text: u.capacity_text.into(),
            })
            .collect();
        dev_ui.set_usb_drives(ModelRc::new(VecModel::from(usb_rows)));

        let wl_rows: Vec<WirelessDeviceRowModel> = merged_wireless
            .into_iter()
            .map(|w| {
                let state_str = if w.connected {
                    if w.charging {
                        "Connected · Charging"
                    } else {
                        "Connected"
                    }
                } else if w.battery_pct >= 0 {
                    "Paired · Last known"
                } else {
                    "Paired"
                };
                let subtitle = format!("{} · {}", w.category, state_str);
                WirelessDeviceRowModel {
                    name: w.name.into(),
                    transport_badge: w.transport.badge().into(),
                    subtitle: subtitle.into(),
                    connected: w.connected,
                    battery_pct: w.battery_pct,
                    charging: w.charging,
                }
            })
            .collect();
        dev_ui.set_wireless_devices(ModelRc::new(VecModel::from(wl_rows)));
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}
