//! Unified Peripheral Device Controller for the Dock Popup.
//! Runs hardware I/O (DDC/CI, WMI, CoreAudio, USB IOCTL, HID++/Bluetooth PnP)
//! on a dedicated background worker thread (0% idle CPU when popup is closed).

pub mod audio;
pub mod brightness;
pub mod usb;
pub mod wireless;

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub use audio::{AppAudioSessionEntry, AudioDeviceEntry};
pub use brightness::MonitorBrightnessEntry;
pub use usb::UsbDriveEntry;
pub use wireless::{summarize_connected_batteries, WirelessDeviceEntry, WirelessTransport};

pub const DEVICES_POPUP_WIDTH: f32 = 432.0;
pub const DEVICES_POPUP_HEIGHT: f32 = 520.0;
pub const DEVICES_MAX_CARD_HEIGHT: f32 = 508.0;

/// Exact card height matching `devices.slint` so the Liquid Glass lens aligns pixel-for-pixel.
/// Pages:
/// - `0`: Tổng quan (`sv2_3l` / `tp_3m`)
/// - `1`: Thiết bị (`usbCard_3h` / `upop_3i`)
/// - `2`: Bộ trộn âm thanh (`svMix_1` / `mixPop_1`)
/// - `3`: Độ sáng màn hình (`svBrt_1` / `brtPop_1`)
pub fn compute_devices_card_height(
    page: i32,
    usb_count: usize,
    wireless_count: usize,
    app_count: usize,
    monitor_count: usize,
    picker_extra_h: f32,
) -> f32 {
    match page {
        0 => {
            let preview_h: f32 = if wireless_count >= 2 {
                92.0
            } else if wireless_count == 1 || usb_count > 0 {
                50.0
            } else {
                42.0
            };
            (244.0_f32 + preview_h).min(DEVICES_MAX_CARD_HEIGHT)
        }
        1 => {
            let total = usb_count + wireless_count;
            let list_h = if total == 0 {
                68.0
            } else {
                let shown = total.min(4) as f32;
                shown * 56.0 + (shown - 1.0) * 8.0 + 4.0
            };
            (102.0 + list_h).min(DEVICES_MAX_CARD_HEIGHT)
        }
        2 => {
            let apps_h = if app_count == 0 {
                50.0
            } else {
                let shown = app_count.min(4) as f32;
                shown * 54.0 + (shown - 1.0) * 7.0 + 4.0
            };
            (238.0 + picker_extra_h.max(0.0) + apps_h).min(DEVICES_MAX_CARD_HEIGHT)
        }
        3 => {
            let shown = monitor_count.clamp(1, 4) as f32;
            let mon_h = shown * 60.0 + (shown - 1.0) * 9.0 + 4.0;
            (72.0 + mon_h).min(DEVICES_MAX_CARD_HEIGHT)
        }
        _ => 340.0,
    }
}

#[derive(Debug, Clone)]
pub struct DevicesSnapshot {
    pub rev: u64,
    pub busy: bool,

    pub monitors: Vec<MonitorBrightnessEntry>,
    pub selected_monitor_idx: i32, // -1 = All monitors, 0..N = specific monitor
    pub brightness_pct: i32,
    pub brightness_supported: bool,

    pub volume_pct: i32,
    pub volume_muted: bool,
    pub mic_pct: i32,
    pub mic_muted: bool,
    pub mic_supported: bool,
    pub audio_outputs: Vec<AudioDeviceEntry>,
    pub audio_inputs: Vec<AudioDeviceEntry>,
    pub app_sessions: Vec<AppAudioSessionEntry>,

    pub usb_drives: Vec<UsbDriveEntry>,
    pub wireless_devices: Vec<WirelessDeviceEntry>,
}

impl Default for DevicesSnapshot {
    fn default() -> Self {
        Self {
            rev: 0,
            busy: false,
            monitors: Vec::new(),
            selected_monitor_idx: -1,
            brightness_pct: 75,
            brightness_supported: false,
            volume_pct: 50,
            volume_muted: false,
            mic_pct: 80,
            mic_muted: false,
            mic_supported: false,
            audio_outputs: Vec::new(),
            audio_inputs: Vec::new(),
            app_sessions: Vec::new(),
            usb_drives: Vec::new(),
            wireless_devices: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum DeviceCommand {
    RefreshAll,
    RefreshAudioFast,
    SelectMonitor(i32),
    SetBrightness { monitor_idx: i32, pct: i32 },
    SetVolume(f32),
    ToggleMute,
    SetMicVolume(f32),
    ToggleMicMute,
    SetAppVolume { app_key: String, ratio: f32 },
    ToggleAppMute(String),
    ResetAppVolumes,
    SetDefaultAudio(String),
    EjectUsb(String),
    OpenDrive(String),
    OpenSoundSettings,
    OpenBluetoothSettings,
    Shutdown,
}

pub struct DevicesController {
    tx: Sender<DeviceCommand>,
    state: Arc<Mutex<DevicesSnapshot>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl DevicesController {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<DeviceCommand>();
        let state = Arc::new(Mutex::new(DevicesSnapshot::default()));
        let bg = state.clone();

        let handle = std::thread::Builder::new()
            .name("dyi-devices".into())
            .spawn(move || worker_loop(rx, bg))
            .ok();

        Self {
            tx,
            state,
            worker: Mutex::new(handle),
        }
    }

    pub fn send(&self, cmd: DeviceCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> DevicesSnapshot {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn stop(&self) {
        let _ = self.tx.send(DeviceCommand::Shutdown);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}

fn update_state(state: &Arc<Mutex<DevicesSnapshot>>, f: impl FnOnce(&mut DevicesSnapshot)) {
    if let Ok(mut s) = state.lock() {
        f(&mut s);
        s.rev = s.rev.wrapping_add(1);
    }
}

fn compute_display_brightness(monitors: &[MonitorBrightnessEntry], selected: i32) -> i32 {
    if monitors.is_empty() {
        return 75;
    }
    if selected >= 0 {
        if let Some(m) = monitors.get(selected as usize) {
            return m.brightness_pct.clamp(0, 100);
        }
    }
    let sum: i32 = monitors.iter().map(|m| m.brightness_pct.clamp(0, 100)).sum();
    (sum / monitors.len() as i32).clamp(0, 100)
}

fn apply_last_known_batteries(
    devices: &mut [WirelessDeviceEntry],
    cache: &mut HashMap<String, (i32, bool)>,
) {
    for d in devices.iter_mut() {
        if d.battery_pct >= 0 {
            cache.insert(d.id.clone(), (d.battery_pct, d.charging));
        } else if let Some(&(pct, charging)) = cache.get(&d.id) {
            // Preserve last known % if a 2.4GHz peripheral temporarily entered RF sleep
            d.battery_pct = pct;
            d.charging = charging;
        }
    }
}

fn worker_loop(rx: Receiver<DeviceCommand>, state: Arc<Mutex<DevicesSnapshot>>) {
    #[cfg(windows)]
    let com_ok = unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        )
        .is_ok()
    };

    let mut battery_cache: HashMap<String, (i32, bool)> = HashMap::new();

    while let Ok(first_cmd) = rx.recv() {
        // Coalesce burst slider updates (brightness / volume / mic / app volume) AND duplicate refreshes
        // so hardware I2C / WASAPI never lags and Sync can never queue/spin repeatedly.
        let mut cmd = first_cmd;
        let mut shutdown = matches!(cmd, DeviceCommand::Shutdown);
        if matches!(
            cmd,
            DeviceCommand::SetBrightness { .. }
                | DeviceCommand::SetVolume(_)
                | DeviceCommand::SetMicVolume(_)
                | DeviceCommand::SetAppVolume { .. }
                | DeviceCommand::RefreshAll
                | DeviceCommand::RefreshAudioFast
        ) {
            while let Ok(next) = rx.try_recv() {
                match (&cmd, next) {
                    (_, DeviceCommand::Shutdown) => {
                        shutdown = true;
                        break;
                    }
                    (
                        DeviceCommand::SetBrightness { monitor_idx: a, .. },
                        n @ DeviceCommand::SetBrightness { monitor_idx: b, .. },
                    ) if *a == b => {
                        cmd = n;
                    }
                    (DeviceCommand::SetVolume(_), n @ DeviceCommand::SetVolume(_)) => {
                        cmd = n;
                    }
                    (DeviceCommand::SetMicVolume(_), n @ DeviceCommand::SetMicVolume(_)) => {
                        cmd = n;
                    }
                    (
                        DeviceCommand::SetAppVolume { app_key: a, .. },
                        DeviceCommand::SetAppVolume { app_key: b, ratio },
                    ) if *a == b => {
                        cmd = DeviceCommand::SetAppVolume { app_key: b, ratio };
                    }
                    (DeviceCommand::RefreshAll, n @ DeviceCommand::RefreshAll) => {
                        cmd = n;
                    }
                    (DeviceCommand::RefreshAudioFast, n @ DeviceCommand::RefreshAudioFast) => {
                        cmd = n;
                    }
                    (_, other) => {
                        handle_command(&state, cmd, &mut battery_cache);
                        cmd = other;
                        break;
                    }
                }
            }
        }
        if shutdown {
            break;
        }
        handle_command(&state, cmd, &mut battery_cache);
    }

    #[cfg(windows)]
    if com_ok {
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}

fn handle_command(
    state: &Arc<Mutex<DevicesSnapshot>>,
    cmd: DeviceCommand,
    battery_cache: &mut HashMap<String, (i32, bool)>,
) {
    match cmd {
        DeviceCommand::Shutdown => {}
        DeviceCommand::RefreshAll => {
            update_state(state, |s| {
                s.busy = true;
            });

            // Fast Win32 native calls first (Audio + Mixer + USB) so UI updates in <20ms!
            let audio_snap = audio::query_audio_snapshot();
            let usb_drives = usb::list_usb_drives();
            update_state(state, |s| {
                s.volume_pct = audio_snap.volume_pct;
                s.volume_muted = audio_snap.volume_muted;
                s.mic_pct = audio_snap.mic_pct;
                s.mic_muted = audio_snap.mic_muted;
                s.mic_supported = audio_snap.mic_supported;
                s.audio_outputs = audio_snap.outputs;
                s.audio_inputs = audio_snap.inputs;
                s.app_sessions = audio_snap.app_sessions;
                s.usb_drives = usb_drives;
            });

            // Displays (DDC/CI + Laptop WMI)
            let monitors = brightness::list_monitors();
            update_state(state, |s| {
                let sel = if s.selected_monitor_idx >= monitors.len() as i32 {
                    -1
                } else {
                    s.selected_monitor_idx
                };
                s.selected_monitor_idx = sel;
                s.brightness_supported = !monitors.is_empty();
                s.brightness_pct = compute_display_brightness(&monitors, sel);
                s.monitors = monitors;
            });

            // Wireless & Connected Device Batteries (BT + Compx 2.4G + Logitech HID++ + XInput + System)
            let mut wireless_devices = wireless::list_wireless_devices();
            apply_last_known_batteries(&mut wireless_devices, battery_cache);
            update_state(state, |s| {
                s.wireless_devices = wireless_devices;
                s.busy = false;
            });
        }
        DeviceCommand::RefreshAudioFast => {
            let audio_snap = audio::query_audio_snapshot();
            update_state(state, |s| {
                s.volume_pct = audio_snap.volume_pct;
                s.volume_muted = audio_snap.volume_muted;
                s.mic_pct = audio_snap.mic_pct;
                s.mic_muted = audio_snap.mic_muted;
                s.mic_supported = audio_snap.mic_supported;
                s.audio_outputs = audio_snap.outputs;
                s.audio_inputs = audio_snap.inputs;
                s.app_sessions = audio_snap.app_sessions;
            });
        }
        DeviceCommand::SelectMonitor(idx) => {
            update_state(state, |s| {
                let sel = if idx < -1 || idx >= s.monitors.len() as i32 {
                    -1
                } else {
                    idx
                };
                s.selected_monitor_idx = sel;
                s.brightness_pct = compute_display_brightness(&s.monitors, sel);
            });
        }
        DeviceCommand::SetBrightness { monitor_idx, pct } => {
            let clamped = brightness::clamp_brightness(pct);
            let target_id = state.lock().ok().and_then(|s| {
                if monitor_idx >= 0 {
                    s.monitors.get(monitor_idx as usize).map(|m| m.id.clone())
                } else {
                    None
                }
            });
            if brightness::set_brightness(target_id.as_deref(), clamped).is_ok() {
                update_state(state, |s| {
                    for (i, m) in s.monitors.iter_mut().enumerate() {
                        if monitor_idx < 0 || i as i32 == monitor_idx {
                            m.brightness_pct = clamped as i32;
                        }
                    }
                    s.brightness_pct =
                        compute_display_brightness(&s.monitors, s.selected_monitor_idx);
                });
            }
        }
        DeviceCommand::SetVolume(ratio) => {
            if let Ok(pct) = audio::set_master_volume(ratio) {
                update_state(state, |s| {
                    s.volume_pct = pct;
                    if pct > 0 {
                        s.volume_muted = false;
                    }
                });
            }
        }
        DeviceCommand::ToggleMute => {
            if let Ok(muted) = audio::toggle_master_mute() {
                update_state(state, |s| {
                    s.volume_muted = muted;
                });
            }
        }
        DeviceCommand::SetMicVolume(ratio) => {
            if let Ok(pct) = audio::set_mic_volume(ratio) {
                update_state(state, |s| {
                    s.mic_pct = pct;
                    if pct > 0 {
                        s.mic_muted = false;
                    }
                });
            }
        }
        DeviceCommand::ToggleMicMute => {
            if let Ok(muted) = audio::toggle_mic_mute() {
                update_state(state, |s| {
                    s.mic_muted = muted;
                });
            }
        }
        DeviceCommand::SetAppVolume { app_key, ratio } => {
            if let Ok(pct) = audio::set_app_volume(&app_key, ratio) {
                update_state(state, |s| {
                    if let Some(app) = s.app_sessions.iter_mut().find(|a| a.app_key == app_key) {
                        app.volume_pct = pct;
                        if pct > 0 {
                            app.muted = false;
                        }
                    }
                });
            }
        }
        DeviceCommand::ToggleAppMute(app_key) => {
            if let Ok(muted) = audio::toggle_app_mute(&app_key) {
                update_state(state, |s| {
                    if let Some(app) = s.app_sessions.iter_mut().find(|a| a.app_key == app_key) {
                        app.muted = muted;
                        if muted {
                            app.is_playing = false;
                        }
                    }
                });
            }
        }
        DeviceCommand::ResetAppVolumes => {
            let _ = audio::reset_all_app_volumes();
            let snap = audio::query_audio_snapshot();
            update_state(state, |s| {
                s.volume_pct = snap.volume_pct;
                s.volume_muted = snap.volume_muted;
                s.mic_pct = snap.mic_pct;
                s.mic_muted = snap.mic_muted;
                s.mic_supported = snap.mic_supported;
                s.audio_outputs = snap.outputs;
                s.audio_inputs = snap.inputs;
                s.app_sessions = snap.app_sessions;
            });
        }
        DeviceCommand::SetDefaultAudio(id) => {
            update_state(state, |s| {
                s.busy = true;
            });
            if audio::set_default_audio_endpoint(&id).is_ok() {
                let snap = audio::query_audio_snapshot();
                update_state(state, |s| {
                    s.volume_pct = snap.volume_pct;
                    s.volume_muted = snap.volume_muted;
                    s.mic_pct = snap.mic_pct;
                    s.mic_muted = snap.mic_muted;
                    s.mic_supported = snap.mic_supported;
                    s.audio_outputs = snap.outputs;
                    s.audio_inputs = snap.inputs;
                    s.app_sessions = snap.app_sessions;
                    s.busy = false;
                });
            } else {
                update_state(state, |s| {
                    s.busy = false;
                });
            }
        }
        DeviceCommand::EjectUsb(drive_letter) => {
            update_state(state, |s| {
                s.busy = true;
            });
            let _ = usb::eject_usb_drive(&drive_letter);
            let drives = usb::list_usb_drives();
            update_state(state, |s| {
                s.usb_drives = drives;
                s.busy = false;
            });
        }
        DeviceCommand::OpenDrive(root_path) => {
            let _ = std::process::Command::new("explorer.exe")
                .arg(root_path)
                .spawn();
        }
        DeviceCommand::OpenSoundSettings => {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "start", "", "ms-settings:sound"]);
            #[cfg(windows)]
            c.creation_flags(CREATE_NO_WINDOW);
            let _ = c.spawn();
        }
        DeviceCommand::OpenBluetoothSettings => {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "start", "", "ms-settings:bluetooth"]);
            #[cfg(windows)]
            c.creation_flags(CREATE_NO_WINDOW);
            let _ = c.spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_wireless_records_with_container_battery_and_dedup() {
        let records = vec![
            (Some(WirelessTransport::Bluetooth), "{aaa-111}".into(), true, -1, "Sony WH-1000XM5".into(), "BTHENUM\\DEV_1".into()),
            (Some(WirelessTransport::Bluetooth), "{aaa-111}".into(), true, -1, "Sony WH-1000XM5 Avrcp Transport".into(), "BTHENUM\\DEV_1_AVRCP".into()),
            (None, "{aaa-111}".into(), true, 84, "Sony WH-1000XM5 Hands-Free AG".into(), "BTHENUM\\DEV_1_HFP".into()),
            (Some(WirelessTransport::Bluetooth), "{bbb-222}".into(), false, -1, "Keychron K2 Pro".into(), "BTHLE\\DEV_2".into()),
            (Some(WirelessTransport::Bluetooth), "{ccc-333}".into(), true, -1, "Intel(R) Wireless Bluetooth(R)".into(), "USB\\VID_8087".into()),
            (Some(WirelessTransport::Receiver24G), "{ddd-444}".into(), true, 65, "Attack Shark X3 2.4G Wireless Mouse".into(), "USB\\VID_1234".into()),
        ];
        let list = wireless::merge_wireless_records(records);
        assert_eq!(list.len(), 3);
        // Connected devices with battery sorted first
        assert_eq!(list[0].name, "Attack Shark X3 2.4G Wireless Mouse");
        assert_eq!(list[0].transport, WirelessTransport::Receiver24G);
        assert_eq!(list[0].category, "Mouse");
        assert_eq!(list[0].battery_pct, 65);

        assert_eq!(list[1].name, "Sony WH-1000XM5");
        assert_eq!(list[1].transport, WirelessTransport::Bluetooth);
        assert_eq!(list[1].category, "Audio");
        assert_eq!(list[1].battery_pct, 84);
        assert!(list[1].connected);

        assert_eq!(list[2].name, "Keychron K2 Pro");
        assert_eq!(list[2].category, "Keyboard");
        assert!(!list[2].connected);
    }

    #[test]
    fn parses_hidpp20_battery_responses() {
        // UnifiedBattery (0x1004): 72%, recharging (status = 1)
        let pkt_unified = [0x11, 0x01, 0x07, 0x1C, 72, 0x04, 0x01, 0x01];
        assert_eq!(
            wireless::decode_hidpp20_unified_battery(&pkt_unified),
            Some((72, true))
        );
        // BatteryStatus (0x1000): 90%, discharging (status = 0)
        let pkt_legacy = [0x10, 0x01, 0x05, 0x0C, 90, 50, 0x00];
        assert_eq!(
            wireless::decode_hidpp20_battery_status(&pkt_legacy),
            Some((90, false))
        );
        // Invalid >100% rejected
        let pkt_bad = [0x10, 0x01, 0x05, 0x0C, 255, 0, 0];
        assert_eq!(wireless::decode_hidpp20_battery_status(&pkt_bad), None);
    }

    #[test]
    fn formats_drive_capacity_and_brightness_clamping() {
        let txt = usb::format_capacity(16 * 1024 * 1024 * 1024, 64 * 1024 * 1024 * 1024);
        assert_eq!(txt, "Trống 16.0 GB / 64.0 GB");
        assert_eq!(brightness::clamp_brightness(-10), 0);
        assert_eq!(brightness::clamp_brightness(140), 100);
        // Card height invariants across all 4 unified pages
        assert!(compute_devices_card_height(0, 1, 3, 0, 2, 0.0) <= DEVICES_MAX_CARD_HEIGHT);
        assert!(compute_devices_card_height(1, 1, 3, 0, 2, 0.0) <= DEVICES_MAX_CARD_HEIGHT);
        assert!(compute_devices_card_height(2, 1, 3, 4, 2, 120.0) <= DEVICES_MAX_CARD_HEIGHT);
        assert!(compute_devices_card_height(3, 1, 3, 0, 2, 0.0) < 260.0);
    }

    #[test]
    fn decodes_compx_xinput_system_and_battery_summaries() {
        // Real captured Compx 3554:FA09 response (100% battery)
        let pkt_ok: [u8; 20] = [
            0x13, 0x4A, 0x01, 0x00, 0x02, 0x64, 0x11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xD5,
        ];
        assert_eq!(wireless::decode_compx_13_4a_battery(&pkt_ok), Some((100, false)));

        // Charging state (0x10) at 65%
        let pkt_chg: [u8; 20] = [
            0x13, 0x4A, 0x01, 0x00, 0x02, 65, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(wireless::decode_compx_13_4a_battery(&pkt_chg), Some((65, true)));

        // Offline / asleep (pkt[2] == 0) rejected
        let pkt_off: [u8; 20] = [
            0x13, 0x4A, 0x00, 0x00, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(wireless::decode_compx_13_4a_battery(&pkt_off), None);

        // Checksum on Compx query
        let q = wireless::build_compx_13_4a_query();
        assert_eq!(q[0], 0x13);
        assert_eq!(q[1], 0x4A);
        assert_eq!(q[19], 0x5D);

        // XInput mappings
        assert_eq!(wireless::decode_xinput_battery(0, 3), None);
        assert_eq!(wireless::decode_xinput_battery(1, 0), Some((-1, false)));
        assert_eq!(wireless::decode_xinput_battery(2, 0), Some((10, false)));
        assert_eq!(wireless::decode_xinput_battery(3, 2), Some((70, false)));
        assert_eq!(wireless::decode_xinput_battery(3, 3), Some((100, false)));

        // System power status
        assert_eq!(wireless::decode_system_power_status(1, 128, 255), None); // Desktop PC
        assert_eq!(wireless::decode_system_power_status(1, 9, 82), Some((82, true))); // Laptop charging
        assert_eq!(wireless::decode_system_power_status(0, 1, 55), Some((55, false))); // Laptop discharging

        // Battery summary & low-battery alert
        let devs = vec![
            WirelessDeviceEntry {
                id: "1".into(),
                name: "2.4G Wireless Receiver".into(),
                transport: WirelessTransport::Receiver24G,
                category: "Wireless".into(),
                connected: true,
                battery_pct: 100,
                charging: false,
            },
            WirelessDeviceEntry {
                id: "2".into(),
                name: "UGREEN HiTune Max5c".into(),
                transport: WirelessTransport::Bluetooth,
                category: "Audio".into(),
                connected: true,
                battery_pct: 15,
                charging: false,
            },
        ];
        let (tip, low, cnt) = wireless::summarize_connected_batteries(&devs);
        assert!(low);
        assert_eq!(cnt, 2);
        assert!(tip.contains("15%"));
        assert!(tip.contains("100%"));
        assert!(tip.starts_with("Peripherals · "));
    }

    #[test]
    fn native_wireless_and_display_scan_is_fast() {
        let t0 = std::time::Instant::now();
        let wl = wireless::list_wireless_devices();
        let wl_ms = t0.elapsed().as_millis();
        let t1 = std::time::Instant::now();
        let mons = brightness::list_monitors();
        let mon_ms = t1.elapsed().as_millis();
        println!("Native scan: wireless={} ({}ms), monitors={} ({}ms)", wl.len(), wl_ms, mons.len(), mon_ms);
        for d in &wl {
            println!("  [{}] {} | {} | conn={} | bat={}%", d.transport.badge(), d.name, d.category, d.connected, d.battery_pct);
        }
        for m in &mons {
            println!("  [MON] {} = {}%", m.name, m.brightness_pct);
        }
        assert!(wl_ms < 2500, "native wireless scan should be fast, took {}ms", wl_ms);
    }
}
