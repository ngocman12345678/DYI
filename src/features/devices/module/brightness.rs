//! Hardware screen brightness control for both Laptop internal panels (WMI)
//! and External Desktop Monitors (DDC/CI via `dxva2.dll`).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorBrightnessEntry {
    pub id: String,
    pub name: String,
    pub brightness_pct: i32, // 0..=100, or -1 if unknown
}

#[cfg(windows)]
mod win_impl {
    use super::MonitorBrightnessEntry;
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use windows::core::PCSTR;
    use windows::Win32::Foundation::{BOOL, HANDLE, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemPowerStatus(lp_status: *mut SystemPowerStatus) -> BOOL;
    }

    fn system_has_battery() -> bool {
        let mut st = SystemPowerStatus::default();
        unsafe { GetSystemPowerStatus(&mut st).as_bool() && (st.battery_flag & 128) == 0 }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PhysicalMonitor {
        h_physical_monitor: HANDLE,
        sz_physical_monitor_description: [u16; 128],
    }

    type FnGetNumPhys = unsafe extern "system" fn(HMONITOR, *mut u32) -> BOOL;
    type FnGetPhys = unsafe extern "system" fn(HMONITOR, u32, *mut PhysicalMonitor) -> BOOL;
    type FnGetBright = unsafe extern "system" fn(HANDLE, *mut u32, *mut u32, *mut u32) -> BOOL;
    type FnSetBright = unsafe extern "system" fn(HANDLE, u32) -> BOOL;
    type FnDestroyPhys = unsafe extern "system" fn(u32, *const PhysicalMonitor) -> BOOL;

    struct Dxva2Api {
        get_num: FnGetNumPhys,
        get_phys: FnGetPhys,
        get_bright: FnGetBright,
        set_bright: FnSetBright,
        destroy_phys: FnDestroyPhys,
    }

    impl Dxva2Api {
        fn load() -> Option<Self> {
            unsafe {
                let wide: Vec<u16> = "dxva2.dll\0".encode_utf16().collect();
                let hmod = LoadLibraryW(windows::core::PCWSTR(wide.as_ptr())).ok()?;
                let p_num = GetProcAddress(
                    hmod,
                    PCSTR(b"GetNumberOfPhysicalMonitorsFromHMONITOR\0".as_ptr()),
                )?;
                let p_phys = GetProcAddress(
                    hmod,
                    PCSTR(b"GetPhysicalMonitorsFromHMONITOR\0".as_ptr()),
                )?;
                let p_get = GetProcAddress(hmod, PCSTR(b"GetMonitorBrightness\0".as_ptr()))?;
                let p_set = GetProcAddress(hmod, PCSTR(b"SetMonitorBrightness\0".as_ptr()))?;
                let p_destroy =
                    GetProcAddress(hmod, PCSTR(b"DestroyPhysicalMonitors\0".as_ptr()))?;
                Some(Self {
                    get_num: std::mem::transmute::<_, FnGetNumPhys>(p_num),
                    get_phys: std::mem::transmute::<_, FnGetPhys>(p_phys),
                    get_bright: std::mem::transmute::<_, FnGetBright>(p_get),
                    set_bright: std::mem::transmute::<_, FnSetBright>(p_set),
                    destroy_phys: std::mem::transmute::<_, FnDestroyPhys>(p_destroy),
                })
            }
        }
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<HMONITOR>);
        list.push(hmon);
        BOOL(1)
    }

    fn collect_hmonitors() -> Vec<HMONITOR> {
        let mut mons = Vec::new();
        unsafe {
            let ptr = &mut mons as *mut Vec<HMONITOR> as *mut c_void as isize;
            let _ = EnumDisplayMonitors(None, None, Some(enum_monitor_cb), LPARAM(ptr));
        }
        mons
    }

    fn read_wmi_internal_brightness() -> Option<i32> {
        let mut cmd = std::process::Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "$b = Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness -ErrorAction SilentlyContinue | Select-Object -First 1; if ($b) { $b.CurrentBrightness }",
        ]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout);
        s.trim().parse::<i32>().ok().map(|v| v.clamp(0, 100))
    }

    fn set_wmi_internal_brightness(pct: u32) -> Result<(), String> {
        let clamped = pct.min(100);
        let script = format!(
            "$m = Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightnessMethods -ErrorAction SilentlyContinue | Select-Object -First 1; if ($m) {{ Invoke-CimMethod -InputObject $m -MethodName WmiSetBrightness -Arguments @{{ Timeout = [uint32]1; Brightness = [byte]{} }} | Out-Null }} else {{ exit 1 }}",
            clamped
        );
        let mut cmd = std::process::Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let st = cmd.status().map_err(|e| format!("WMI brightness error: {e}"))?;
        if st.success() {
            Ok(())
        } else {
            Err("Built-in brightness unavailable".to_string())
        }
    }

    pub fn list_monitors() -> Vec<MonitorBrightnessEntry> {
        let mut result = Vec::new();

        // 1. Check Laptop / Built-in WMI backlight ONLY on systems with an internal battery
        //    (avoids ~1.5s PowerShell/CIM latency on desktop PCs!).
        if system_has_battery() {
            if let Some(wmi_pct) = read_wmi_internal_brightness() {
                result.push(MonitorBrightnessEntry {
                    id: "wmi:internal".to_string(),
                    name: "Built-in Display".to_string(),
                    brightness_pct: wmi_pct,
                });
            }
        }

        // 2. Check External Monitors via DDC/CI (`dxva2.dll`)
        if let Some(api) = Dxva2Api::load() {
            let hmons = collect_hmonitors();
            let mut ext_idx = 0usize;
            for (m_i, hmon) in hmons.into_iter().enumerate() {
                let mut count = 0u32;
                let ok_num = unsafe { (api.get_num)(hmon, &mut count) }.as_bool();
                if !ok_num || count == 0 {
                    continue;
                }
                let mut phys = vec![
                    PhysicalMonitor {
                        h_physical_monitor: HANDLE::default(),
                        sz_physical_monitor_description: [0u16; 128],
                    };
                    count as usize
                ];
                let ok_phys = unsafe { (api.get_phys)(hmon, count, phys.as_mut_ptr()) }.as_bool();
                if !ok_phys {
                    continue;
                }
                for (p_i, pm) in phys.iter().enumerate() {
                    let mut min_b = 0u32;
                    let mut cur_b = 0u32;
                    let mut max_b = 0u32;
                    let supported = unsafe {
                        (api.get_bright)(pm.h_physical_monitor, &mut min_b, &mut cur_b, &mut max_b)
                    }
                    .as_bool();
                    if supported && max_b > min_b {
                        ext_idx += 1;
                        let nul = pm
                            .sz_physical_monitor_description
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(pm.sz_physical_monitor_description.len());
                        let raw_name =
                            String::from_utf16_lossy(&pm.sz_physical_monitor_description[..nul])
                                .trim()
                                .to_string();
                        let name = if raw_name.is_empty()
                            || raw_name.eq_ignore_ascii_case("Generic PnP Monitor")
                        {
                            format!("External Monitor {}", ext_idx)
                        } else {
                            raw_name
                        };
                        let pct = ((cur_b.saturating_sub(min_b)) as f32 / (max_b - min_b) as f32
                            * 100.0)
                            .round()
                            .clamp(0.0, 100.0) as i32;
                        result.push(MonitorBrightnessEntry {
                            id: format!("ddc:{}:{}", m_i, p_i),
                            name,
                            brightness_pct: pct,
                        });
                    }
                }
                unsafe {
                    let _ = (api.destroy_phys)(count, phys.as_ptr());
                }
            }
        }

        result
    }

    pub fn set_brightness(target_id: Option<&str>, pct: u32) -> Result<(), String> {
        let clamped = pct.min(100);
        let mut any_ok = false;
        let mut last_err: Option<String> = None;

        // Laptop WMI internal display (only if explicitly targeted or system has battery)
        if target_id == Some("wmi:internal") || (target_id.is_none() && system_has_battery()) {
            match set_wmi_internal_brightness(clamped) {
                Ok(()) => any_ok = true,
                Err(e) => {
                    if target_id == Some("wmi:internal") {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }

        // External DDC/CI monitors
        if target_id != Some("wmi:internal") {
            if let Some(api) = Dxva2Api::load() {
                let hmons = collect_hmonitors();
                for (m_i, hmon) in hmons.into_iter().enumerate() {
                    let mut count = 0u32;
                    if !unsafe { (api.get_num)(hmon, &mut count) }.as_bool() || count == 0 {
                        continue;
                    }
                    let mut phys = vec![
                        PhysicalMonitor {
                            h_physical_monitor: HANDLE::default(),
                            sz_physical_monitor_description: [0u16; 128],
                        };
                        count as usize
                    ];
                    if !unsafe { (api.get_phys)(hmon, count, phys.as_mut_ptr()) }.as_bool() {
                        continue;
                    }
                    for (p_i, pm) in phys.iter().enumerate() {
                        let id = format!("ddc:{}:{}", m_i, p_i);
                        if let Some(tid) = target_id {
                            if tid != id {
                                continue;
                            }
                        }
                        let mut min_b = 0u32;
                        let mut cur_b = 0u32;
                        let mut max_b = 0u32;
                        if unsafe {
                            (api.get_bright)(
                                pm.h_physical_monitor,
                                &mut min_b,
                                &mut cur_b,
                                &mut max_b,
                            )
                        }
                        .as_bool()
                            && max_b > min_b
                        {
                            let raw_val = min_b
                                + ((clamped as f32 / 100.0) * (max_b - min_b) as f32).round()
                                    as u32;
                            if unsafe { (api.set_bright)(pm.h_physical_monitor, raw_val) }.as_bool()
                            {
                                any_ok = true;
                            } else {
                                last_err = Some("DDC/CI set brightness rejected".to_string());
                            }
                        }
                    }
                    unsafe {
                        let _ = (api.destroy_phys)(count, phys.as_ptr());
                    }
                }
            }
        }

        if any_ok {
            Ok(())
        } else {
            Err(last_err.unwrap_or_else(|| "DDC/CI unavailable (enable DDC/CI in monitor OSD)".to_string()))
        }
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::MonitorBrightnessEntry;
    pub fn list_monitors() -> Vec<MonitorBrightnessEntry> {
        Vec::new()
    }
    pub fn set_brightness(_target_id: Option<&str>, _pct: u32) -> Result<(), String> {
        Err("Brightness control requires Windows".to_string())
    }
}

pub use win_impl::{list_monitors, set_brightness};

pub fn clamp_brightness(val: i32) -> u32 {
    val.clamp(0, 100) as u32
}
