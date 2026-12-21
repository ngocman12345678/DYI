//! Pure Native Win32 Connected-Device Discovery & Multi-Protocol Battery Monitor (< 200ms, ZERO PowerShell):
//! - Bluetooth & BLE/HFP devices via `SetupDiGetClassDevsW` + `SetupDiGetDevicePropertyW`:
//!   reads `DEVPKEY_Device_FriendlyName`, `DEVPKEY_Device_ContainerId`,
//!   `DEVPKEY_Bluetooth_Battery` (`{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`),
//!   and `DEVPKEY_Device_IsConnected` (`{83DA6326-97A6-4088-9453-A1923F573B29} 15`)
//!   sweeping `BTHENUM`, `BTHLE`, `BTHLEDEVICE`, `BTHHFENUM`, and `HID` child battery nodes by `ContainerId`.
//! - 2.4GHz USB Receivers via `SetupAPI` + `hid.dll`:
//!   - Native Logitech HID++ 2.0 (`VID_046D`: Unifying / Bolt / Lightspeed) exact % + charging.
//!   - Native Compx 2.4GHz (`VID_3554`: AULA / MCHOSE / VXE / ATK / WOBKEY / Redragon, `UP=0xFF02`, cmd `0x13 0x4A`) exact %.
//!   - Generic 2.4GHz wireless dongles/receivers read directly via USB HID `ProductString`.
//! - XInput Wireless Gamepads via dynamic `xinput1_4.dll` (`XInputGetBatteryInformation`).
//! - Laptop / UPS System Battery via `GetSystemPowerStatus` (only shown when a system battery is present).

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WirelessTransport {
    Bluetooth,
    Receiver24G,
    Gamepad,
    Phone,
    System,
}

impl WirelessTransport {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Bluetooth => "BT",
            Self::Receiver24G => "2.4G",
            Self::Gamepad => "PAD",
            Self::Phone => "ADB",
            Self::System => "SYS",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WirelessDeviceEntry {
    pub id: String,
    pub name: String,
    pub transport: WirelessTransport,
    pub category: String, // "Audio" | "Mouse" | "Keyboard" | "Gamepad" | "Device"
    pub connected: bool,
    pub battery_pct: i32, // 0..=100, or -1 if unavailable
    pub charging: bool,
}

pub fn guess_category(name: &str) -> &'static str {
    let l = name.to_lowercase();
    if l.contains("mouse")
        || l.contains("superlight")
        || l.contains("g304")
        || l.contains("g305")
        || l.contains("g502")
        || l.contains("mx master")
        || l.contains("mx anywhere")
        || l.contains("deathadder")
        || l.contains("viper")
        || l.contains("basilisk")
        || l.contains("aerox")
        || l.contains("dragonfly")
        || l.contains("vgn")
        || l.contains("mchose")
        || l.contains("attack shark")
        || l.contains("pulsar")
        || l.contains("lamzu")
    {
        "Mouse"
    } else if l.contains("keyboard")
        || l.contains("keychron")
        || l.contains("mx keys")
        || l.contains("mx mechanical")
        || l.contains("g915")
        || l.contains("akko")
        || l.contains("aula")
        || l.contains("nuphy")
        || l.contains("rainy")
        || l.contains("wooting")
    {
        "Keyboard"
    } else if l.contains("xbox")
        || l.contains("dualsense")
        || l.contains("dualshock")
        || l.contains("controller")
        || l.contains("gamepad")
        || l.contains("8bitdo")
        || l.contains("pro controller")
    {
        "Gamepad"
    } else if l.contains("airpod")
        || l.contains("buds")
        || l.contains("headphone")
        || l.contains("headset")
        || l.contains("earphone")
        || l.contains("audio")
        || l.contains("speaker")
        || l.contains("hitune")
        || l.contains("ugreen")
        || l.contains("wh-1000")
        || l.contains("wf-1000")
        || l.contains("sony")
        || l.contains("bose")
        || l.contains("jbl")
        || l.contains("marshall")
        || l.contains("arctis")
        || l.contains("barracuda")
        || l.contains("blackshark")
        || l.contains("cloud ")
    {
        "Audio"
    } else {
        "Device"
    }
}

fn is_bt_noise_node(name: &str) -> bool {
    let l = name.to_lowercase();
    l.is_empty()
        || l.contains("bluetooth adapter")
        || l.contains("wireless bluetooth")
        || l.contains("intel(r) wireless")
        || l.contains("realtek bluetooth")
        || l.contains("mediatek bluetooth")
        || l.contains("qualcomm bluetooth")
        || l.contains("generic bluetooth")
        || l.contains("bluetooth enumerator")
        || l.contains("bluetooth le enumerator")
        || l.contains("bluetooth device (rfcomm")
        || l.contains("bluetooth device (personal area")
        || l.contains("avrcp")
        || l.contains("hands-free")
        || l.contains("device identification service")
        || l.contains("device information service")
        || l.contains("generic access profile")
        || l.contains("generic attribute profile")
        || l.contains("battery service")
        || l.contains("service discovery")
        || l.contains("microsoft bluetooth")
        || l.contains("standard serial over bluetooth")
        || l.contains("bluetooth avdtp")
        || l.contains("bluetooth le generic")
}

/// Strip noisy Windows profile suffixes (e.g. " Hands-Free AG", " Stereo") when naming a BT device.
fn clean_bt_name(name: &str) -> String {
    let mut s = name.trim().to_string();
    for suffix in [
        " Hands-Free AG Audio",
        " Hands-Free AG",
        " Hands-Free",
        " Avrcp Transport",
        " Stereo",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            if stripped.len() >= 2 {
                s = stripped.trim().to_string();
            }
        }
    }
    s
}

/// Merge raw `(transport, container_id, connected, battery_pct, name, id)` records,
/// propagating `ContainerId` battery percentages from child HFP/GATT nodes to parent devices.
pub fn merge_wireless_records(
    records: Vec<(Option<WirelessTransport>, String, bool, i32, String, String)>,
) -> Vec<WirelessDeviceEntry> {
    let mut container_battery: HashMap<String, i32> = HashMap::new();
    let mut container_connected: HashMap<String, bool> = HashMap::new();

    for (_transport, container, connected, bat, _name, _inst) in &records {
        if !container.is_empty() && container != "{00000000-0000-0000-0000-000000000000}" {
            if (0..=100).contains(bat) {
                container_battery
                    .entry(container.clone())
                    .and_modify(|e| *e = (*e).max(*bat))
                    .or_insert(*bat);
            }
            if *connected {
                container_connected.insert(container.clone(), true);
            }
        }
    }

    let mut dedup: HashMap<String, WirelessDeviceEntry> = HashMap::new();
    for (transport_opt, container, connected, direct_bat, raw_name, inst) in records {
        let Some(transport) = transport_opt else {
            continue;
        };
        if transport == WirelessTransport::Bluetooth && is_bt_noise_node(&raw_name) {
            continue;
        }
        let name = if transport == WirelessTransport::Bluetooth {
            clean_bt_name(&raw_name)
        } else {
            raw_name.trim().to_string()
        };
        if name.is_empty() {
            continue;
        }

        let bat = if (0..=100).contains(&direct_bat) {
            direct_bat
        } else if !container.is_empty() {
            container_battery.get(&container).copied().unwrap_or(-1)
        } else {
            -1
        };
        let is_conn = connected
            || (!container.is_empty() && container_connected.get(&container).copied().unwrap_or(false));

        let key = if !container.is_empty() && container != "{00000000-0000-0000-0000-000000000000}" {
            format!("{}:{}", transport.badge(), container)
        } else {
            format!("{}:{}", transport.badge(), name.to_lowercase())
        };

        let entry = WirelessDeviceEntry {
            id: inst,
            category: guess_category(&name).to_string(),
            name,
            transport,
            connected: is_conn,
            battery_pct: bat,
            charging: false,
        };

        dedup
            .entry(key)
            .and_modify(|prev| {
                prev.connected |= entry.connected;
                if entry.battery_pct > prev.battery_pct {
                    prev.battery_pct = entry.battery_pct;
                }
                if entry.name.len() < prev.name.len() && entry.name.len() >= 3 {
                    prev.name = entry.name.clone();
                    prev.category = entry.category.clone();
                }
            })
            .or_insert(entry);
    }

    let mut out: Vec<WirelessDeviceEntry> = dedup.into_values().collect();
    sort_wireless_entries(&mut out);
    out
}

fn sort_wireless_entries(list: &mut [WirelessDeviceEntry]) {
    list.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| (b.battery_pct >= 0).cmp(&(a.battery_pct >= 0)))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// Decode a Logitech HID++ 2.0 `UnifiedBattery` (0x1004, func 1) response payload.
pub fn decode_hidpp20_unified_battery(pkt: &[u8]) -> Option<(i32, bool)> {
    if pkt.len() < 7 {
        return None;
    }
    let pct = pkt[4] as i32;
    if pct > 100 {
        return None;
    }
    let charging = matches!(pkt[6], 1 | 2 | 4);
    Some((pct, charging))
}

/// Decode a Logitech HID++ 2.0 `BatteryStatus` (0x1000, func 0) response payload.
pub fn decode_hidpp20_battery_status(pkt: &[u8]) -> Option<(i32, bool)> {
    if pkt.len() < 7 {
        return None;
    }
    let pct = pkt[4] as i32;
    if pct > 100 {
        return None;
    }
    let charging = matches!(pkt[6], 1 | 2 | 4);
    Some((pct, charging))
}

/// Build a 20-byte Compx 2.4GHz (`VID_3554`, `UP=0xFF02`) `0x13 0x4A` GetBattery request.
pub fn build_compx_13_4a_query() -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0] = 0x13;
    pkt[1] = 0x4A;
    // Standard Compx 8-bit additive checksum over bytes 0..19
    pkt[19] = pkt[0].wrapping_add(pkt[1]);
    pkt
}

/// Decode a Compx 2.4GHz (`VID_3554`, `UP=0xFF02`) `0x13 0x4A` battery response frame.
/// Example live response: `13-4A-01-00-02-64-11-00-...-D5` -> `Some((100, false))`.
pub fn decode_compx_13_4a_battery(pkt: &[u8]) -> Option<(i32, bool)> {
    if pkt.len() < 7 || pkt[0] != 0x13 || pkt[1] != 0x4A {
        return None;
    }
    // pkt[2] == 0 indicates remote device is asleep or offline
    if pkt[2] == 0 {
        return None;
    }
    let pct = pkt[5] as i32;
    if !(0..=100).contains(&pct) {
        return None;
    }
    // Note: 0x11 / 0x01 occur during normal wireless operation on Compx CX52850 firmwares;
    // treat explicit charge-only states (0x02 or 0x10) as actively charging.
    let charging = matches!(pkt[6], 0x02 | 0x10);
    Some((pct, charging))
}

/// Decode an XInput `XINPUT_BATTERY_INFORMATION` `(battery_type, battery_level)` pair.
pub fn decode_xinput_battery(battery_type: u8, battery_level: u8) -> Option<(i32, bool)> {
    match battery_type {
        0 => None, // BATTERY_TYPE_DISCONNECTED
        1 => Some((-1, false)), // BATTERY_TYPE_WIRED (connected, no battery sensor)
        _ => {
            let pct = match battery_level {
                0 => 10,  // BATTERY_LEVEL_EMPTY
                1 => 35,  // BATTERY_LEVEL_LOW
                2 => 70,  // BATTERY_LEVEL_MEDIUM
                3 => 100, // BATTERY_LEVEL_FULL
                _ => return None,
            };
            Some((pct, false))
        }
    }
}

/// Decode Win32 `SYSTEM_POWER_STATUS` into `(pct, charging)` when a system battery exists.
pub fn decode_system_power_status(
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
) -> Option<(i32, bool)> {
    if (battery_flag & 128) != 0 || battery_flag == 255 || battery_life_percent > 100 {
        return None;
    }
    let charging = (battery_flag & 8) != 0 || (ac_line_status == 1 && battery_life_percent < 100);
    Some((battery_life_percent as i32, charging))
}

/// Summarize connected/known batteries for the Dock icon tooltip and low-battery indicator.
/// Returns `(dock_tooltip, has_low_battery, known_battery_count)`.
pub fn summarize_connected_batteries(devices: &[WirelessDeviceEntry]) -> (String, bool, i32) {
    let mut with_bat: Vec<&WirelessDeviceEntry> = devices
        .iter()
        .filter(|d| d.battery_pct >= 0)
        .collect();
    // Prioritize connected devices first, then lowest battery first so critical devices stand out
    with_bat.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.battery_pct.cmp(&b.battery_pct))
    });

    let known_count = with_bat.len() as i32;
    let has_low_battery = with_bat
        .iter()
        .any(|d| d.connected && d.battery_pct < 20 && !d.charging);

    if with_bat.is_empty() {
        return (
            "Peripherals · Brightness, Audio & Battery".to_string(),
            false,
            0,
        );
    }

    let mut parts: Vec<String> = Vec::new();
    for d in with_bat.iter().take(2) {
        let short_name = shorten_device_name(&d.name, 20);
        let chg = if d.charging { "+" } else { "" };
        parts.push(format!("{} {}{}%", short_name, chg, d.battery_pct));
    }
    if with_bat.len() > 2 {
        parts.push(format!("+{} more", with_bat.len() - 2));
    }
    let dock_tooltip = format!("Peripherals · {}", parts.join(" · "));
    (dock_tooltip, has_low_battery, known_count)
}

fn shorten_device_name(name: &str, max_chars: usize) -> String {
    let trimmed = name
        .trim()
        .replace("Wireless Receiver", "Receiver")
        .replace("2.4G Receiver", "2.4G");
    if trimmed.chars().count() <= max_chars {
        trimmed
    } else {
        let mut s: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

#[cfg(windows)]
mod win_impl {
    use super::{
        build_compx_13_4a_query, decode_compx_13_4a_battery, decode_hidpp20_battery_status,
        decode_hidpp20_unified_battery, decode_system_power_status, decode_xinput_battery,
        guess_category, merge_wireless_records, sort_wireless_entries, WirelessDeviceEntry,
        WirelessTransport,
    };
    use std::collections::HashMap;
    use std::ffi::c_void;
    use windows::core::{GUID, PCSTR, PCWSTR};
    use windows::Win32::Foundation::{
        BOOL, CloseHandle, GetLastError, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_EVENT,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Threading::WaitForSingleObject;

    const GENERIC_READ_FLAG: u32 = 0x8000_0000;
    const GENERIC_WRITE_FLAG: u32 = 0x4000_0000;
    const DIGCF_PRESENT: u32 = 0x0000_0002;
    const DIGCF_ALLCLASSES: u32 = 0x0000_0004;
    const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;
    const LOGITECH_VID: u16 = 0x046D;
    const COMPX_VID: u16 = 0x3554;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DevPropKey {
        fmtid: GUID,
        pid: u32,
    }

    // Standard Windows DEVPKEY definitions
    const DEVPKEY_DEVICE_FRIENDLY_NAME: DevPropKey = DevPropKey {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    const DEVPKEY_DEVICE_DEVICEDESC: DevPropKey = DevPropKey {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 2,
    };
    const DEVPKEY_DEVICE_CONTAINER_ID: DevPropKey = DevPropKey {
        fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
        pid: 2,
    };
    const DEVPKEY_DEVICE_IS_CONNECTED: DevPropKey = DevPropKey {
        fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
        pid: 15,
    };
    const DEVPKEY_BLUETOOTH_BATTERY: DevPropKey = DevPropKey {
        fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
        pid: 2,
    };

    #[repr(C)]
    struct SpDevinfoData {
        cb_size: u32,
        class_guid: GUID,
        dev_inst: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: GUID,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct HiddAttributes {
        size: u32,
        vendor_id: u16,
        product_id: u16,
        version_number: u16,
    }

    #[repr(C)]
    struct HidpCaps {
        usage: u16,
        usage_page: u16,
        input_report_byte_length: u16,
        output_report_byte_length: u16,
        feature_report_byte_length: u16,
        reserved: [u16; 17],
        number_link_collection_nodes: u16,
        number_input_button_caps: u16,
        number_input_value_caps: u16,
        number_input_data_indices: u16,
        number_output_button_caps: u16,
        number_output_value_caps: u16,
        number_output_data_indices: u16,
        number_feature_button_caps: u16,
        number_feature_value_caps: u16,
        number_feature_data_indices: u16,
    }

    #[repr(C)]
    struct RawOverlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: HANDLE,
    }

    #[link(name = "hid")]
    extern "system" {
        fn HidD_GetHidGuid(hid_guid: *mut GUID);
        fn HidD_GetAttributes(hid_dev: HANDLE, attrs: *mut HiddAttributes) -> u8;
        fn HidD_GetProductString(hid_dev: HANDLE, buf: *mut c_void, buf_len: u32) -> u8;
        fn HidD_GetPreparsedData(hid_dev: HANDLE, ppd: *mut *mut c_void) -> u8;
        fn HidD_FreePreparsedData(ppd: *mut c_void) -> u8;
        fn HidP_GetCaps(ppd: *mut c_void, caps: *mut HidpCaps) -> i32;
    }

    #[link(name = "setupapi")]
    extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const GUID,
            enumerator: PCWSTR,
            hwnd_parent: HANDLE,
            flags: u32,
        ) -> HANDLE;
        fn SetupDiEnumDeviceInfo(
            dev_info_set: HANDLE,
            member_index: u32,
            dev_info_data: *mut SpDevinfoData,
        ) -> BOOL;
        fn SetupDiGetDeviceInstanceIdW(
            dev_info_set: HANDLE,
            dev_info_data: *const SpDevinfoData,
            buf: *mut u16,
            buf_chars: u32,
            required_chars: *mut u32,
        ) -> BOOL;
        fn SetupDiGetDevicePropertyW(
            dev_info_set: HANDLE,
            dev_info_data: *const SpDevinfoData,
            property_key: *const DevPropKey,
            property_type: *mut u32,
            property_buffer: *mut u8,
            property_buffer_size: u32,
            required_size: *mut u32,
            flags: u32,
        ) -> BOOL;
        fn SetupDiEnumDeviceInterfaces(
            dev_info_set: HANDLE,
            dev_info_data: *mut c_void,
            interface_class_guid: *const GUID,
            member_index: u32,
            device_interface_data: *mut SpDeviceInterfaceData,
        ) -> BOOL;
        fn SetupDiGetDeviceInterfaceDetailW(
            dev_info_set: HANDLE,
            device_interface_data: *const SpDeviceInterfaceData,
            detail_data: *mut c_void,
            detail_data_size: u32,
            required_size: *mut u32,
            dev_info_data: *mut c_void,
        ) -> BOOL;
        fn SetupDiDestroyDeviceInfoList(dev_info_set: HANDLE) -> BOOL;
    }

    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct XInputBatteryInformation {
        battery_type: u8,
        battery_level: u8,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemPowerStatus(lp_status: *mut SystemPowerStatus) -> BOOL;
        fn CreateFileW(
            lp_file_name: PCWSTR,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: HANDLE,
        ) -> HANDLE;
        fn CreateEventW(
            lp_event_attributes: *const c_void,
            b_manual_reset: BOOL,
            b_initial_state: BOOL,
            lp_name: PCWSTR,
        ) -> HANDLE;
        fn WriteFile(
            h_file: HANDLE,
            lp_buffer: *const c_void,
            n_bytes: u32,
            lp_written: *mut u32,
            lp_overlapped: *mut RawOverlapped,
        ) -> BOOL;
        fn ReadFile(
            h_file: HANDLE,
            lp_buffer: *mut c_void,
            n_bytes: u32,
            lp_read: *mut u32,
            lp_overlapped: *mut RawOverlapped,
        ) -> BOOL;
        fn GetOverlappedResult(
            h_file: HANDLE,
            lp_overlapped: *const RawOverlapped,
            lp_transferred: *mut u32,
            b_wait: BOOL,
        ) -> BOOL;
        fn CancelIoEx(h_file: HANDLE, lp_overlapped: *const RawOverlapped) -> BOOL;
    }

    unsafe fn prop_string(set: HANDLE, dev: &SpDevinfoData, key: &DevPropKey) -> Option<String> {
        let mut ptype = 0u32;
        let mut buf = [0u8; 512];
        let mut req = 0u32;
        if !SetupDiGetDevicePropertyW(
            set,
            dev,
            key,
            &mut ptype,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut req,
            0,
        )
        .as_bool()
            || req < 2
        {
            return None;
        }
        let u16_len = (req as usize).min(buf.len()) / 2;
        let words: Vec<u16> = (0..u16_len)
            .map(|i| u16::from_le_bytes([buf[i * 2], buf[i * 2 + 1]]))
            .collect();
        let nul = words.iter().position(|&c| c == 0).unwrap_or(words.len());
        let s = String::from_utf16_lossy(&words[..nul]).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    unsafe fn prop_guid_string(set: HANDLE, dev: &SpDevinfoData, key: &DevPropKey) -> String {
        let mut ptype = 0u32;
        let mut guid = GUID::default();
        let mut req = 0u32;
        if SetupDiGetDevicePropertyW(
            set,
            dev,
            key,
            &mut ptype,
            &mut guid as *mut GUID as *mut u8,
            std::mem::size_of::<GUID>() as u32,
            &mut req,
            0,
        )
        .as_bool()
            && req as usize == std::mem::size_of::<GUID>()
        {
            format!("{:?}", guid).to_lowercase()
        } else {
            String::new()
        }
    }

    unsafe fn prop_bool(set: HANDLE, dev: &SpDevinfoData, key: &DevPropKey) -> bool {
        let mut ptype = 0u32;
        let mut val: u8 = 0;
        let mut req = 0u32;
        SetupDiGetDevicePropertyW(set, dev, key, &mut ptype, &mut val, 1, &mut req, 0).as_bool()
            && val != 0
    }

    unsafe fn prop_u8_battery(set: HANDLE, dev: &SpDevinfoData, key: &DevPropKey) -> i32 {
        let mut ptype = 0u32;
        let mut buf = [0u8; 4];
        let mut req = 0u32;
        if SetupDiGetDevicePropertyW(
            set,
            dev,
            key,
            &mut ptype,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut req,
            0,
        )
        .as_bool()
            && req >= 1
        {
            let v = buf[0] as i32;
            if (0..=100).contains(&v) {
                return v;
            }
        }
        -1
    }

    /// Ultra-fast (<10ms) native SetupAPI scan across Bluetooth & child battery enumerators
    /// (`BTHENUM`, `BTHLE`, `BTHLEDEVICE`, plus `BTHHFENUM` & present `HID` for child battery nodes).
    unsafe fn query_native_bluetooth_devices() -> Vec<WirelessDeviceEntry> {
        let mut records = Vec::new();
        let scans: [(&str, u32, bool); 5] = [
            ("BTHENUM", DIGCF_ALLCLASSES, true),
            ("BTHLE", DIGCF_ALLCLASSES, true),
            ("BTHLEDEVICE", DIGCF_ALLCLASSES, true),
            ("BTHHFENUM", DIGCF_ALLCLASSES, false),
            ("HID", DIGCF_PRESENT | DIGCF_ALLCLASSES, false),
        ];
        for (enumerator, flags, expose_devices) in scans {
            let enum_w: Vec<u16> = enumerator.encode_utf16().chain(std::iter::once(0)).collect();
            let set = SetupDiGetClassDevsW(
                std::ptr::null(),
                PCWSTR(enum_w.as_ptr()),
                HANDLE::default(),
                flags,
            );
            if set == INVALID_HANDLE_VALUE || set.is_invalid() {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut dev = SpDevinfoData {
                    cb_size: std::mem::size_of::<SpDevinfoData>() as u32,
                    class_guid: GUID::default(),
                    dev_inst: 0,
                    reserved: 0,
                };
                if !SetupDiEnumDeviceInfo(set, idx, &mut dev).as_bool() {
                    break;
                }
                idx += 1;

                let bat = prop_u8_battery(set, &dev, &DEVPKEY_BLUETOOTH_BATTERY);
                if !expose_devices && bat < 0 {
                    // For BTHHFENUM / HID auxiliary scans, skip immediately if no BT battery property
                    continue;
                }

                let mut id_buf = [0u16; 260];
                let mut id_req = 0u32;
                let inst_id = if SetupDiGetDeviceInstanceIdW(
                    set,
                    &dev,
                    id_buf.as_mut_ptr(),
                    id_buf.len() as u32,
                    &mut id_req,
                )
                .as_bool()
                {
                    let nul = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
                    String::from_utf16_lossy(&id_buf[..nul])
                } else {
                    String::new()
                };

                let name = prop_string(set, &dev, &DEVPKEY_DEVICE_FRIENDLY_NAME)
                    .or_else(|| prop_string(set, &dev, &DEVPKEY_DEVICE_DEVICEDESC))
                    .unwrap_or_default();
                let cid = prop_guid_string(set, &dev, &DEVPKEY_DEVICE_CONTAINER_ID);
                let connected = prop_bool(set, &dev, &DEVPKEY_DEVICE_IS_CONNECTED);

                if !name.is_empty() || bat >= 0 {
                    // Always record battery/connection on the container, and expose real BT devices
                    let is_primary = expose_devices
                        && (inst_id.to_uppercase().contains("\\DEV_")
                            || (!name.is_empty()
                                && !name.to_lowercase().contains("hands-free")
                                && !name.to_lowercase().contains("avrcp")));
                    let transport = if is_primary {
                        Some(WirelessTransport::Bluetooth)
                    } else {
                        None
                    };
                    records.push((transport, cid, connected, bat, name, inst_id));
                }
            }
            let _ = SetupDiDestroyDeviceInfoList(set);
        }

        merge_wireless_records(records)
    }

    /// Query a Compx 2.4GHz (`VID_3554`, `UP=0xFF02`) HID interface for exact battery %.
    /// Retries once if the wireless peripheral was in RF sleep and needed the first packet to wake.
    unsafe fn query_compx_13_4a_battery(h: HANDLE) -> Option<(i32, bool)> {
        let req = build_compx_13_4a_query();
        for attempt in 0..2 {
            let ev_w = CreateEventW(std::ptr::null(), BOOL(1), BOOL(0), PCWSTR::null());
            if ev_w.is_invalid() {
                return None;
            }
            let mut ov_w = RawOverlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: ev_w,
            };
            let mut written = 0u32;
            let wok = WriteFile(
                h,
                req.as_ptr() as *const c_void,
                req.len() as u32,
                &mut written,
                &mut ov_w,
            )
            .as_bool();
            if !wok {
                if GetLastError() == ERROR_IO_PENDING {
                    if WaitForSingleObject(ev_w, 100) == WAIT_EVENT(0) {
                        let _ = GetOverlappedResult(h, &ov_w, &mut written, BOOL(0));
                    } else {
                        let _ = CancelIoEx(h, &ov_w);
                        let _ = CloseHandle(ev_w);
                        return None;
                    }
                } else {
                    let _ = CloseHandle(ev_w);
                    return None;
                }
            }
            let _ = CloseHandle(ev_w);

            let wait_ms = if attempt == 0 { 140 } else { 180 };
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
            for _ in 0..4 {
                let rem = deadline
                    .saturating_duration_since(std::time::Instant::now())
                    .as_millis() as u32;
                if rem == 0 {
                    break;
                }
                let ev_r = CreateEventW(std::ptr::null(), BOOL(1), BOOL(0), PCWSTR::null());
                if ev_r.is_invalid() {
                    break;
                }
                let mut ov_r = RawOverlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: ev_r,
                };
                let mut buf = [0u8; 20];
                let mut nread = 0u32;
                let rok = ReadFile(
                    h,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    &mut nread,
                    &mut ov_r,
                )
                .as_bool();
                let got = if rok {
                    true
                } else if GetLastError() == ERROR_IO_PENDING {
                    if WaitForSingleObject(ev_r, rem) == WAIT_EVENT(0) {
                        GetOverlappedResult(h, &ov_r, &mut nread, BOOL(0)).as_bool()
                    } else {
                        let _ = CancelIoEx(h, &ov_r);
                        false
                    }
                } else {
                    false
                };
                let _ = CloseHandle(ev_r);
                if !got || nread < 7 {
                    continue;
                }
                if let Some(decoded) = decode_compx_13_4a_battery(&buf[..nread as usize]) {
                    return Some(decoded);
                }
            }
            if attempt == 0 {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        None
    }

    /// Query XInput wireless gamepads (slots 0..4) via dynamic `xinput1_4.dll` / `xinput1_3.dll`.
    unsafe fn query_xinput_controllers() -> Vec<WirelessDeviceEntry> {
        type FnXInputGetBat = unsafe extern "system" fn(u32, u8, *mut XInputBatteryInformation) -> u32;
        let mut out = Vec::new();
        let dlls = ["xinput1_4.dll\0", "xinput1_3.dll\0"];
        let mut func: Option<FnXInputGetBat> = None;
        for dll in dlls {
            let wide: Vec<u16> = dll.encode_utf16().collect();
            if let Ok(hmod) = LoadLibraryW(PCWSTR(wide.as_ptr())) {
                if let Some(p) = GetProcAddress(hmod, PCSTR(b"XInputGetBatteryInformation\0".as_ptr())) {
                    func = Some(std::mem::transmute::<_, FnXInputGetBat>(p));
                    break;
                }
            }
        }
        let Some(get_bat) = func else {
            return out;
        };

        for slot in 0..4u32 {
            let mut info = XInputBatteryInformation::default();
            if (get_bat)(slot, 0, &mut info) == 0 {
                if let Some((pct, charging)) = decode_xinput_battery(info.battery_type, info.battery_level) {
                    out.push(WirelessDeviceEntry {
                        id: format!("xinput:{}", slot),
                        name: format!("Xbox Controller #{}", slot + 1),
                        transport: WirelessTransport::Gamepad,
                        category: "Gamepad".to_string(),
                        connected: true,
                        battery_pct: pct,
                        charging,
                    });
                }
            }
        }
        out
    }

    /// Query System / Laptop / UPS battery (returns `None` on desktop PCs without a battery).
    unsafe fn query_system_battery() -> Option<WirelessDeviceEntry> {
        let mut st = SystemPowerStatus::default();
        if !GetSystemPowerStatus(&mut st).as_bool() {
            return None;
        }
        let (pct, charging) =
            decode_system_power_status(st.ac_line_status, st.battery_flag, st.battery_life_percent)?;
        Some(WirelessDeviceEntry {
            id: "sys:battery".to_string(),
            name: "This PC (System Battery)".to_string(),
            transport: WirelessTransport::System,
            category: "Laptop".to_string(),
            connected: true,
            battery_pct: pct,
            charging,
        })
    }

    unsafe fn hidpp_exchange(
        h: HANDLE,
        out_pkt: &[u8],
        expected_dev: u8,
        expected_sw: u8,
        timeout_ms: u32,
    ) -> Option<[u8; 20]> {
        let ev_w = CreateEventW(std::ptr::null(), BOOL(1), BOOL(0), PCWSTR::null());
        if ev_w.is_invalid() {
            return None;
        }
        let mut ov_w = RawOverlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: ev_w,
        };
        let mut written = 0u32;
        let wok = WriteFile(
            h,
            out_pkt.as_ptr() as *const c_void,
            out_pkt.len() as u32,
            &mut written,
            &mut ov_w,
        )
        .as_bool();
        if !wok {
            if GetLastError() == ERROR_IO_PENDING {
                if WaitForSingleObject(ev_w, timeout_ms) == WAIT_EVENT(0) {
                    let _ = GetOverlappedResult(h, &ov_w, &mut written, BOOL(0));
                } else {
                    let _ = CancelIoEx(h, &ov_w);
                    let _ = CloseHandle(ev_w);
                    return None;
                }
            } else {
                let _ = CloseHandle(ev_w);
                return None;
            }
        }
        let _ = CloseHandle(ev_w);

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
        for _ in 0..3 {
            let rem = deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_millis() as u32;
            if rem == 0 {
                break;
            }
            let ev_r = CreateEventW(std::ptr::null(), BOOL(1), BOOL(0), PCWSTR::null());
            if ev_r.is_invalid() {
                break;
            }
            let mut ov_r = RawOverlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: ev_r,
            };
            let mut buf = [0u8; 20];
            let mut nread = 0u32;
            let rok = ReadFile(
                h,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut nread,
                &mut ov_r,
            )
            .as_bool();
            let got = if rok {
                true
            } else if GetLastError() == ERROR_IO_PENDING {
                if WaitForSingleObject(ev_r, rem) == WAIT_EVENT(0) {
                    GetOverlappedResult(h, &ov_r, &mut nread, BOOL(0)).as_bool()
                } else {
                    let _ = CancelIoEx(h, &ov_r);
                    false
                }
            } else {
                false
            };
            let _ = CloseHandle(ev_r);
            if !got || nread < 7 {
                continue;
            }
            if (buf[0] == 0x10 || buf[0] == 0x11)
                && buf[1] == expected_dev
                && (buf[3] & 0x0F) == expected_sw
            {
                if buf[2] == 0x8F || buf[2] == 0xFF {
                    return None;
                }
                return Some(buf);
            }
        }
        None
    }

    unsafe fn hidpp20_get_feature_index(h: HANDLE, dev_idx: u8, feature_id: u16, long_report: bool) -> Option<u8> {
        let sw = 0x0A;
        let mut req = if long_report { vec![0u8; 20] } else { vec![0u8; 7] };
        req[0] = if long_report { 0x11 } else { 0x10 };
        req[1] = dev_idx;
        req[2] = 0x00;
        req[3] = sw;
        req[4] = (feature_id >> 8) as u8;
        req[5] = (feature_id & 0xFF) as u8;
        let resp = hidpp_exchange(h, &req, dev_idx, sw, 60)?;
        if resp[4] != 0 { Some(resp[4]) } else { None }
    }

    unsafe fn hidpp20_read_device_name(h: HANDLE, dev_idx: u8, feat_idx: u8, long_report: bool) -> Option<String> {
        let sw = 0x0B;
        let mut req = if long_report { vec![0u8; 20] } else { vec![0u8; 7] };
        req[0] = if long_report { 0x11 } else { 0x10 };
        req[1] = dev_idx;
        req[2] = feat_idx;
        req[3] = sw;
        let resp = hidpp_exchange(h, &req, dev_idx, sw, 60)?;
        let total_len = (resp[4] as usize).min(48);
        if total_len == 0 {
            return None;
        }
        let mut name_bytes = Vec::with_capacity(total_len);
        while name_bytes.len() < total_len {
            let mut r2 = if long_report { vec![0u8; 20] } else { vec![0u8; 7] };
            r2[0] = if long_report { 0x11 } else { 0x10 };
            r2[1] = dev_idx;
            r2[2] = feat_idx;
            r2[3] = (1 << 4) | sw;
            r2[4] = name_bytes.len() as u8;
            let Some(p) = hidpp_exchange(h, &r2, dev_idx, sw, 60) else {
                break;
            };
            let chunk_cap = if p[0] == 0x11 { 16 } else { 3 };
            let take = (total_len - name_bytes.len()).min(chunk_cap);
            name_bytes.extend_from_slice(&p[4..4 + take]);
        }
        let s = String::from_utf8_lossy(&name_bytes)
            .trim_matches('\0')
            .trim()
            .to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    fn looks_like_24g_receiver(vid: u16, product_name: &str) -> bool {
        let l = product_name.to_lowercase();
        // Known 2.4GHz mouse/keyboard receiver chipsets (Compx 0x3554, 2.4G dongle 0x1EA7, Nordic/Telink, etc.)
        if matches!(vid, 0x3554 | 0x1EA7 | 0x248A) {
            return true;
        }
        l.contains("receiver")
            || l.contains("2.4g")
            || l.contains("2.4 ghz")
            || l.contains("wireless")
            || l.contains("dongle")
            || l.contains("lightspeed")
            || l.contains("unifying")
            || l.contains("bolt")
            || l.contains("hyperspeed")
            || l.contains("slipstream")
    }

    /// Ultra-fast native HID scan:
    /// 1. Queries Logitech HID++ 2.0 (`VID_046D`) for exact % battery & charging status.
    /// 2. Queries Compx 2.4GHz receivers (`VID_3554`, `UP=0xFF02`, `0x13 0x4A`) for exact % battery.
    /// 3. Aggregates all connected 2.4GHz wireless dongles/receivers by `(VID, PID)` so battery
    ///    interfaces enumerated after keyboard/mouse interfaces always enrich the same entry.
    unsafe fn query_native_hid_receivers() -> Vec<WirelessDeviceEntry> {
        let mut found = Vec::new();
        let mut generic_by_vp: HashMap<(u16, u16), WirelessDeviceEntry> = HashMap::new();
        let mut hidpp_probed_pids: Vec<u16> = Vec::new();
        let mut compx_probed_vp: Vec<(u16, u16)> = Vec::new();

        let mut hid_guid = GUID::default();
        HidD_GetHidGuid(&mut hid_guid);

        let info_set = SetupDiGetClassDevsW(
            &hid_guid,
            PCWSTR::null(),
            HANDLE::default(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if info_set == INVALID_HANDLE_VALUE || info_set.is_invalid() {
            return found;
        }

        let mut idx = 0u32;
        loop {
            let mut iface = SpDeviceInterfaceData {
                cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                interface_class_guid: GUID::default(),
                flags: 0,
                reserved: 0,
            };
            if !SetupDiEnumDeviceInterfaces(
                info_set,
                std::ptr::null_mut(),
                &hid_guid,
                idx,
                &mut iface,
            )
            .as_bool()
            {
                break;
            }
            idx += 1;

            let mut req_size = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(
                info_set,
                &iface,
                std::ptr::null_mut(),
                0,
                &mut req_size,
                std::ptr::null_mut(),
            );
            if req_size < 8 || req_size > 4096 {
                continue;
            }
            let mut detail_buf = vec![0u8; req_size as usize];
            let cb_detail: u32 = if std::mem::size_of::<usize>() == 8 { 8 } else { 6 };
            detail_buf[0..4].copy_from_slice(&cb_detail.to_ne_bytes());
            if !SetupDiGetDeviceInterfaceDetailW(
                info_set,
                &iface,
                detail_buf.as_mut_ptr() as *mut c_void,
                req_size,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
            .as_bool()
            {
                continue;
            }
            let path_ptr = detail_buf.as_ptr().add(4) as *const u16;

            // Open with access = 0 first (succeeds even on Mice/Keyboards locked by Windows!)
            let h_meta = CreateFileW(
                PCWSTR(path_ptr),
                0,
                (FILE_SHARE_READ | FILE_SHARE_WRITE).0,
                std::ptr::null(),
                OPEN_EXISTING.0,
                0,
                HANDLE::default(),
            );
            if h_meta == INVALID_HANDLE_VALUE || h_meta.is_invalid() {
                continue;
            }

            let mut attrs = HiddAttributes {
                size: std::mem::size_of::<HiddAttributes>() as u32,
                vendor_id: 0,
                product_id: 0,
                version_number: 0,
            };
            if HidD_GetAttributes(h_meta, &mut attrs) == 0 || attrs.vendor_id == 0 {
                let _ = CloseHandle(h_meta);
                continue;
            }

            let mut prod_buf = [0u16; 128];
            let product_name = if HidD_GetProductString(
                h_meta,
                prod_buf.as_mut_ptr() as *mut c_void,
                (prod_buf.len() * 2) as u32,
            ) != 0
            {
                let nul = prod_buf.iter().position(|&c| c == 0).unwrap_or(prod_buf.len());
                String::from_utf16_lossy(&prod_buf[..nul]).trim().to_string()
            } else {
                String::new()
            };

            let mut ppd: *mut c_void = std::ptr::null_mut();
            let mut caps: HidpCaps = std::mem::zeroed();
            let has_caps = HidD_GetPreparsedData(h_meta, &mut ppd) != 0 && !ppd.is_null();
            let caps_ok = if has_caps {
                let ok = HidP_GetCaps(ppd, &mut caps) >= 0;
                let _ = HidD_FreePreparsedData(ppd);
                ok
            } else {
                false
            };
            let _ = CloseHandle(h_meta);

            let vp = (attrs.vendor_id, attrs.product_id);

            // 1. Logitech HID++ 2.0 exact battery probe
            if attrs.vendor_id == LOGITECH_VID
                && caps_ok
                && caps.usage_page == 0xFF00
                && (caps.output_report_byte_length == 7 || caps.output_report_byte_length == 20)
                && !hidpp_probed_pids.contains(&attrs.product_id)
            {
                let h_rw = CreateFileW(
                    PCWSTR(path_ptr),
                    GENERIC_READ_FLAG | GENERIC_WRITE_FLAG,
                    (FILE_SHARE_READ | FILE_SHARE_WRITE).0,
                    std::ptr::null(),
                    OPEN_EXISTING.0,
                    FILE_FLAG_OVERLAPPED.0,
                    HANDLE::default(),
                );
                if h_rw != INVALID_HANDLE_VALUE && !h_rw.is_invalid() {
                    let long_report = caps.output_report_byte_length == 20;
                    let mut got_any = false;
                    for dev_idx in [1u8, 2, 3, 4, 5, 6, 0xFF] {
                        let unified_idx = hidpp20_get_feature_index(h_rw, dev_idx, 0x1004, long_report);
                        let legacy_idx = if unified_idx.is_none() {
                            hidpp20_get_feature_index(h_rw, dev_idx, 0x1000, long_report)
                        } else {
                            None
                        };
                        let bat_res = if let Some(fi) = unified_idx {
                            let sw = 0x0C;
                            let mut req = if long_report { vec![0u8; 20] } else { vec![0u8; 7] };
                            req[0] = if long_report { 0x11 } else { 0x10 };
                            req[1] = dev_idx;
                            req[2] = fi;
                            req[3] = (1 << 4) | sw;
                            hidpp_exchange(h_rw, &req, dev_idx, sw, 60)
                                .and_then(|p| decode_hidpp20_unified_battery(&p))
                        } else if let Some(fi) = legacy_idx {
                            let sw = 0x0C;
                            let mut req = if long_report { vec![0u8; 20] } else { vec![0u8; 7] };
                            req[0] = if long_report { 0x11 } else { 0x10 };
                            req[1] = dev_idx;
                            req[2] = fi;
                            req[3] = sw;
                            hidpp_exchange(h_rw, &req, dev_idx, sw, 60)
                                .and_then(|p| decode_hidpp20_battery_status(&p))
                        } else {
                            None
                        };
                        if let Some((pct, charging)) = bat_res {
                            got_any = true;
                            let name = hidpp20_get_feature_index(h_rw, dev_idx, 0x0005, long_report)
                                .and_then(|nfi| hidpp20_read_device_name(h_rw, dev_idx, nfi, long_report))
                                .unwrap_or_else(|| {
                                    if product_name.is_empty() {
                                        "Logitech Wireless".to_string()
                                    } else {
                                        product_name.clone()
                                    }
                                });
                            found.push(WirelessDeviceEntry {
                                id: format!("hidpp:{:04x}:{}", attrs.product_id, dev_idx),
                                category: guess_category(&name).to_string(),
                                name,
                                transport: WirelessTransport::Receiver24G,
                                connected: true,
                                battery_pct: pct,
                                charging,
                            });
                            if dev_idx == 0xFF {
                                break;
                            }
                        }
                    }
                    if got_any {
                        hidpp_probed_pids.push(attrs.product_id);
                        generic_by_vp.remove(&vp);
                    }
                    let _ = CloseHandle(h_rw);
                    continue;
                }
            }

            // 2. Compx 2.4GHz Wireless Receivers (VID_3554, UP=0xFF02, 20-byte report 0x13 0x4A)
            let mut compx_bat: Option<(i32, bool)> = None;
            if attrs.vendor_id == COMPX_VID
                && caps_ok
                && caps.usage_page == 0xFF02
                && caps.output_report_byte_length == 20
                && caps.input_report_byte_length == 20
                && !compx_probed_vp.contains(&vp)
            {
                compx_probed_vp.push(vp);
                let h_rw = CreateFileW(
                    PCWSTR(path_ptr),
                    GENERIC_READ_FLAG | GENERIC_WRITE_FLAG,
                    (FILE_SHARE_READ | FILE_SHARE_WRITE).0,
                    std::ptr::null(),
                    OPEN_EXISTING.0,
                    FILE_FLAG_OVERLAPPED.0,
                    HANDLE::default(),
                );
                if h_rw != INVALID_HANDLE_VALUE && !h_rw.is_invalid() {
                    compx_bat = query_compx_13_4a_battery(h_rw);
                    let _ = CloseHandle(h_rw);
                }
            }

            // 3. Aggregate 2.4GHz Wireless Receivers by (VID, PID)
            if (attrs.vendor_id != LOGITECH_VID || !hidpp_probed_pids.contains(&attrs.product_id))
                && (compx_bat.is_some() || looks_like_24g_receiver(attrs.vendor_id, &product_name))
            {
                let display_name = if product_name.is_empty() {
                    format!("2.4G Wireless Receiver ({:04X}:{:04X})", attrs.vendor_id, attrs.product_id)
                } else {
                    product_name
                };
                let cat = guess_category(&display_name);
                let entry = generic_by_vp.entry(vp).or_insert_with(|| WirelessDeviceEntry {
                    id: format!("usb24g:{:04x}:{:04x}", attrs.vendor_id, attrs.product_id),
                    category: if cat == "Device" { "Wireless".to_string() } else { cat.to_string() },
                    name: display_name.clone(),
                    transport: WirelessTransport::Receiver24G,
                    connected: true,
                    battery_pct: -1,
                    charging: false,
                });
                if let Some((pct, charging)) = compx_bat {
                    entry.battery_pct = pct;
                    entry.charging = charging;
                }
                if entry.name.starts_with("2.4G Wireless Receiver (") && !display_name.starts_with("2.4G Wireless Receiver (") {
                    entry.name = display_name;
                }
            }
        }

        let _ = SetupDiDestroyDeviceInfoList(info_set);
        found.extend(generic_by_vp.into_values());
        found
    }

    pub fn list_wireless_devices() -> Vec<WirelessDeviceEntry> {
        let mut devices = unsafe { query_native_bluetooth_devices() };
        let receivers = unsafe { query_native_hid_receivers() };
        for r in receivers {
            if !devices.iter().any(|d| d.name.eq_ignore_ascii_case(&r.name)) {
                devices.push(r);
            }
        }
        let gamepads = unsafe { query_xinput_controllers() };
        devices.extend(gamepads);
        if let Some(sys_bat) = unsafe { query_system_battery() } {
            devices.push(sys_bat);
        }
        sort_wireless_entries(&mut devices);
        devices
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::WirelessDeviceEntry;
    pub fn list_wireless_devices() -> Vec<WirelessDeviceEntry> {
        Vec::new()
    }
}

pub use win_impl::list_wireless_devices;
