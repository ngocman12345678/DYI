use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::core::platform::{self, GlassWindowShape};
use crate::{
    AppAudioRowModel, AudioDeviceRowModel, DevicesPopupWindow, DockWindow, MonitorRowModel,
    UsbDriveRowModel, WirelessDeviceRowModel, WIN_DEVICES, WIN_DOCK,
};

use super::module::{
    compute_devices_card_height, summarize_connected_batteries, DeviceCommand, DevicesController,
    WirelessDeviceEntry, WirelessTransport, DEVICES_POPUP_HEIGHT, DEVICES_POPUP_WIDTH,
};

fn compute_picker_extra_height(ui: &DevicesPopupWindow) -> f32 {
    let mut extra = 0.0_f32;
    if ui.get_mic_picker_open() {
        let n = ui.get_audio_inputs().row_count().clamp(1, 4) as f32;
        extra += n * 30.0 + 10.0;
    }
    if ui.get_out_picker_open() {
        let n = ui.get_audio_outputs().row_count().clamp(1, 4) as f32;
        extra += n * 30.0 + 10.0;
    }
    extra
}

fn apply_devices_glass_shape_from_ui(ui: &DevicesPopupWindow) {
    let page = ui.get_active_page();
    let usb_n = ui.get_usb_drives().row_count();
    let wl_n = ui.get_wireless_devices().row_count();
    let app_n = ui.get_app_sessions().row_count();
    let mon_n = ui.get_monitors().row_count();
    let picker_h = if page == 2 {
        compute_picker_extra_height(ui)
    } else {
        0.0
    };
    let card_h = compute_devices_card_height(page, usb_n, wl_n, app_n, mon_n, picker_h);
    platform::set_glass_shape_for(
        WIN_DEVICES,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: DEVICES_POPUP_HEIGHT - card_h - 6.0,
            w: DEVICES_POPUP_WIDTH - 12.0,
            h: card_h,
            radius_top: 20.0,
            radius_bottom: 20.0,
            opacity: 1.0,
        },
    );
}

fn shorten_label(s: &str, max_chars: usize) -> String {
    let clean = s
        .split('(')
        .next()
        .unwrap_or(s)
        .trim();
    let base = if clean.is_empty() { s.trim() } else { clean };
    if base.chars().count() <= max_chars {
        base.to_string()
    } else {
        let mut out: String = base.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn category_icon_and_vi(category: &str) -> (i32, &'static str) {
    match category {
        "Keyboard" => (1, "Bàn phím"),
        "Mouse" => (2, "Chuột"),
        "Audio" => (3, "Tai nghe"),
        "Gamepad" => (4, "Tay cầm"),
        "Phone" => (5, "Điện thoại"),
        _ => (0, "Thiết bị"),
    }
}

fn transport_vi(t: WirelessTransport) -> &'static str {
    match t {
        WirelessTransport::Bluetooth => "Wireless Bluetooth",
        WirelessTransport::Receiver24G => "Wireless 2.4GHz",
        WirelessTransport::Gamepad => "Tay cầm không dây",
        WirelessTransport::Phone => "USB / ADB",
        WirelessTransport::System => "Hệ thống",
    }
}

pub struct DevicesBridge {
    ctrl: Rc<DevicesController>,
    last_rev: Cell<u64>,
    last_phone: RefCell<Option<(String, i32)>>,
    mixer_poll_tick: Cell<u8>,
}

impl DevicesBridge {
    pub fn init(dev_ui: &DevicesPopupWindow) -> (Self, Rc<dyn Fn(f32, f32, i32)>) {
        let ctrl = Rc::new(DevicesController::start());
        // Perform one lightweight background scan on startup (~150ms, zero idle CPU after)
        // so the Dock tooltip & low-battery indicator are immediately live.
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
            dev_ui.on_set_monitor_brightness(move |idx, pct| {
                c.send(DeviceCommand::SetBrightness {
                    monitor_idx: idx,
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
            dev_ui.on_set_mic_volume(move |pct| {
                c.send(DeviceCommand::SetMicVolume((pct as f32 / 100.0).clamp(0.0, 1.0)));
            });
        }
        {
            let c = ctrl.clone();
            dev_ui.on_toggle_mic_mute(move || c.send(DeviceCommand::ToggleMicMute));
        }
        {
            let c = ctrl.clone();
            dev_ui.on_set_app_volume(move |key, pct| {
                c.send(DeviceCommand::SetAppVolume {
                    app_key: key.to_string(),
                    ratio: (pct as f32 / 100.0).clamp(0.0, 1.0),
                });
            });
        }
        {
            let c = ctrl.clone();
            dev_ui.on_toggle_app_mute(move |key| {
                c.send(DeviceCommand::ToggleAppMute(key.to_string()));
            });
        }
        {
            let c = ctrl.clone();
            dev_ui.on_reset_app_volumes(move || c.send(DeviceCommand::ResetAppVolumes));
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
        dev_ui.on_open_quick_settings(|| {
            platform::set_window_visible_for(WIN_DEVICES, false);
            #[cfg(windows)]
            platform::open_quick_settings();
        });
        {
            let weak = dev_ui.as_weak();
            let c = ctrl.clone();
            dev_ui.on_page_changed(move |page| {
                if let Some(ui) = weak.upgrade() {
                    if page != 2 {
                        ui.set_mic_picker_open(false);
                        ui.set_out_picker_open(false);
                    } else {
                        c.send(DeviceCommand::RefreshAudioFast);
                    }
                    apply_devices_glass_shape_from_ui(&ui);
                }
            });
        }
        {
            let weak = dev_ui.as_weak();
            dev_ui.on_layout_changed(move || {
                if let Some(ui) = weak.upgrade() {
                    apply_devices_glass_shape_from_ui(&ui);
                }
            });
        }
        dev_ui.on_close_popup(|| {
            platform::set_window_visible_for(WIN_DEVICES, false);
        });

        let toggle_fn: Rc<dyn Fn(f32, f32, i32)> = {
            let c = ctrl.clone();
            let weak = dev_ui.as_weak();
            Rc::new(move |anchor_x: f32, bar_y: f32, target_page: i32| {
                #[cfg(target_os = "windows")]
                if platform::dismissed_devices_on_press() {
                    return;
                }
                let currently_visible = platform::is_window_visible_for(WIN_DEVICES);
                let current_page = weak.upgrade().map(|ui| ui.get_active_page()).unwrap_or(0);
                // Clicking the unified tray pill (target_page == 0) while any subview is open toggles it closed cleanly.
                let should_show = if target_page == 0 {
                    !currently_visible
                } else {
                    !currently_visible || current_page != target_page
                };
                if should_show {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_active_page(target_page);
                        ui.set_mic_picker_open(false);
                        ui.set_out_picker_open(false);
                        apply_devices_glass_shape_from_ui(&ui);
                    }
                    c.send(DeviceCommand::RefreshAll);
                    let rel_x = anchor_x - DEVICES_POPUP_WIDTH * 0.5;
                    let rel_y = bar_y - DEVICES_POPUP_HEIGHT - 8.0;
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
                mixer_poll_tick: Cell::new(0),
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
        // Live ~1s audio mixer refresh ONLY while the Audio Mixer subview (page 2) is open
        if platform::is_window_visible_for(WIN_DEVICES) && dev_ui.get_active_page() == 2 {
            let next = self.mixer_poll_tick.get().wrapping_add(1);
            if next >= 3 {
                self.mixer_poll_tick.set(0);
                self.ctrl.send(DeviceCommand::RefreshAudioFast);
            } else {
                self.mixer_poll_tick.set(next);
            }
        } else {
            self.mixer_poll_tick.set(0);
        }

        // Always keep network label synced with Dock tray monitor when popup is open
        if let Some(dk) = dock_ui {
            let net_lbl = dk.get_network_label();
            let net_icon = dk.get_network_icon();
            if dev_ui.get_network_label() != net_lbl {
                dev_ui.set_network_label(net_lbl);
            }
            let online = net_icon != 0 && net_icon != 4;
            if dev_ui.get_network_online() != online {
                dev_ui.set_network_online(online);
            }
        }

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

        let connected_wl = merged_wireless.iter().filter(|w| w.connected).count() as i32;
        dev_ui.set_connected_wireless_count(connected_wl);
        dev_ui.set_busy(snap.busy);
        dev_ui.set_battery_known_count(known_count);
        dev_ui.set_brightness_supported(snap.brightness_supported);
        dev_ui.set_brightness_pct(snap.brightness_pct);
        dev_ui.set_selected_monitor_idx(snap.selected_monitor_idx);
        dev_ui.set_volume_pct(snap.volume_pct);
        dev_ui.set_volume_muted(snap.volume_muted);
        dev_ui.set_mic_pct(snap.mic_pct);
        dev_ui.set_mic_muted(snap.mic_muted);
        dev_ui.set_mic_supported(snap.mic_supported);

        let default_out_name = snap
            .audio_outputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| snap.audio_outputs.first())
            .map(|d| shorten_label(&d.name, 20))
            .unwrap_or_else(|| "Chưa có loa".to_string());
        dev_ui.set_default_output_name(default_out_name.into());

        let default_in_name = snap
            .audio_inputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| snap.audio_inputs.first())
            .map(|d| shorten_label(&d.name, 20))
            .unwrap_or_else(|| "Chưa có mic".to_string());
        dev_ui.set_default_input_name(default_in_name.into());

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

        let app_rows: Vec<AppAudioRowModel> = snap
            .app_sessions
            .into_iter()
            .map(|a| {
                let icon = if !a.exe_path.is_empty() && !a.is_system {
                    platform::get_icon_for_exe_native(&a.exe_path)
                } else {
                    slint::Image::default()
                };
                let has_icon = icon.size().width > 0;
                AppAudioRowModel {
                    app_key: a.app_key.into(),
                    name: a.name.into(),
                    icon,
                    has_icon,
                    fallback_kind: a.fallback_kind,
                    volume_pct: a.volume_pct,
                    muted: a.muted,
                    is_playing: a.is_playing,
                    is_system: a.is_system,
                }
            })
            .collect();
        dev_ui.set_app_sessions(ModelRc::new(VecModel::from(app_rows)));

        let usb_rows: Vec<UsbDriveRowModel> = snap
            .usb_drives
            .into_iter()
            .map(|u| UsbDriveRowModel {
                drive_letter: u.drive_letter.into(),
                root_path: u.root_path.into(),
                label: u.label.into(),
                bus_label: u.bus_label.into(),
                capacity_text: u.capacity_text.into(),
                used_text: u.used_text.into(),
                used_ratio: u.used_ratio,
            })
            .collect();
        dev_ui.set_usb_drives(ModelRc::new(VecModel::from(usb_rows)));

        let wl_rows: Vec<WirelessDeviceRowModel> = merged_wireless
            .into_iter()
            .map(|w| {
                let (icon_kind, cat_vi) = category_icon_and_vi(&w.category);
                let tr_vi = transport_vi(w.transport);
                let subtitle = if w.connected {
                    if w.charging {
                        format!("{cat_vi} · {tr_vi} · Đang sạc")
                    } else {
                        format!("{cat_vi} · {tr_vi}")
                    }
                } else {
                    format!("{cat_vi} · Đã ghép đôi")
                };
                let short_name = shorten_label(&w.name, 16);
                WirelessDeviceRowModel {
                    name: w.name.into(),
                    short_name: short_name.into(),
                    category_vi: cat_vi.into(),
                    icon_kind,
                    transport_badge: w.transport.badge().into(),
                    subtitle: subtitle.into(),
                    connected: w.connected,
                    battery_pct: w.battery_pct,
                    charging: w.charging,
                }
            })
            .collect();
        dev_ui.set_wireless_devices(ModelRc::new(VecModel::from(wl_rows)));

        if platform::is_window_visible_for(WIN_DEVICES) {
            apply_devices_glass_shape_from_ui(dev_ui);
        }
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}
