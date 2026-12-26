//! Real-time system power consumption & clock/temperature telemetry for Windows.
//!
//! Tiered zero-admin strategy:
//! 1. NVIDIA GPU: direct dynamic `nvml.dll` (`nvmlDeviceGetPowerUsage`, temp, graphics clock, name).
//! 2. CPU live clock: `powrprof.dll` `CallNtPowerInformation(ProcessorInformation)`.
//! 3. Laptop battery total power: `powrprof.dll` `CallNtPowerInformation(SystemBatteryState)`.
//! 4. Smart TDP fallback curve (using CPU model from Registry) for CPU/GPU when hardware sensors are unavailable.

#[derive(Debug, Clone)]
pub struct PowerSample {
    pub cpu_watts: f32,
    pub cpu_measured: bool,
    pub cpu_ghz: f32,
    pub gpu_watts: f32,
    pub gpu_measured: bool,
    pub gpu_ghz: f32,
    pub gpu_temp_c: Option<u32>,
    pub gpu_tag: String,
    pub other_watts: f32,
    pub total_watts: f32,
    pub total_measured: bool,
    pub psu_watts: u32,
    pub psu_load_pct: f32,
    pub on_battery: bool,
}

impl Default for PowerSample {
    fn default() -> Self {
        Self {
            cpu_watts: 0.0,
            cpu_measured: false,
            cpu_ghz: 0.0,
            gpu_watts: 0.0,
            gpu_measured: false,
            gpu_ghz: 0.0,
            gpu_temp_c: None,
            gpu_tag: "3D".to_string(),
            other_watts: 0.0,
            total_watts: 0.0,
            total_measured: false,
            psu_watts: 650,
            psu_load_pct: 0.0,
            on_battery: false,
        }
    }
}

#[cfg(windows)]
mod win_power {
    use super::PowerSample;
    use std::ffi::c_void;
    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type FnNvmlInit = unsafe extern "C" fn() -> i32;
    type FnNvmlShutdown = unsafe extern "C" fn() -> i32;
    type FnNvmlGetHandle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
    type FnNvmlGetPower = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
    type FnNvmlGetTemp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
    type FnNvmlGetClock = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
    type FnNvmlGetName = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32;

    type FnCallNtPowerInfo =
        unsafe extern "system" fn(i32, *const c_void, u32, *mut c_void, u32) -> i32;

    type FnRegGetValueW = unsafe extern "system" fn(
        isize,
        *const u16,
        *const u16,
        u32,
        *mut u32,
        *mut c_void,
        *mut u32,
    ) -> i32;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct SystemBatteryState {
        ac_on_line: u8,
        battery_present: u8,
        charging: u8,
        discharging: u8,
        spare1: [u8; 3],
        tag: u8,
        max_capacity: u32,
        remaining_capacity: u32,
        rate: i32,
        estimated_time: u32,
        default_alert1: u32,
        default_alert2: u32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct ProcessorPowerInformation {
        number: u32,
        max_mhz: u32,
        current_mhz: u32,
        mhz_limit: u32,
        max_idle_state: u32,
        current_idle_state: u32,
    }

    struct NvmlSession {
        lib: HMODULE,
        device: *mut c_void,
        shutdown: Option<FnNvmlShutdown>,
        get_power: Option<FnNvmlGetPower>,
        get_temp: Option<FnNvmlGetTemp>,
        get_clock: Option<FnNvmlGetClock>,
        gpu_tag: String,
    }

    impl Drop for NvmlSession {
        fn drop(&mut self) {
            unsafe {
                if let Some(sh) = self.shutdown {
                    let _ = sh();
                }
                let _ = FreeLibrary(self.lib);
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn try_init_nvml() -> Option<NvmlSession> {
        let candidates = [
            "nvml.dll",
            r"C:\Windows\System32\nvml.dll",
            r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll",
        ];
        let mut lib = None;
        for path in candidates {
            let w = wide(path);
            if let Ok(h) = LoadLibraryW(PCWSTR(w.as_ptr())) {
                if !h.is_invalid() {
                    lib = Some(h);
                    break;
                }
            }
        }
        let lib = lib?;

        let init: FnNvmlInit = std::mem::transmute(
            GetProcAddress(lib, PCSTR(b"nvmlInit_v2\0".as_ptr()))
                .or_else(|| GetProcAddress(lib, PCSTR(b"nvmlInit\0".as_ptr())))?,
        );
        if init() != 0 {
            let _ = FreeLibrary(lib);
            return None;
        }

        let shutdown: Option<FnNvmlShutdown> =
            GetProcAddress(lib, PCSTR(b"nvmlShutdown\0".as_ptr())).map(|f| std::mem::transmute(f));
        let get_handle: Option<FnNvmlGetHandle> =
            GetProcAddress(lib, PCSTR(b"nvmlDeviceGetHandleByIndex_v2\0".as_ptr()))
                .or_else(|| GetProcAddress(lib, PCSTR(b"nvmlDeviceGetHandleByIndex\0".as_ptr())))
                .map(|f| std::mem::transmute(f));

        let mut device: *mut c_void = std::ptr::null_mut();
        let ok = get_handle.is_some_and(|f| f(0, &mut device) == 0 && !device.is_null());
        if !ok {
            if let Some(sh) = shutdown {
                let _ = sh();
            }
            let _ = FreeLibrary(lib);
            return None;
        }

        let get_power: Option<FnNvmlGetPower> =
            GetProcAddress(lib, PCSTR(b"nvmlDeviceGetPowerUsage\0".as_ptr()))
                .map(|f| std::mem::transmute(f));
        let get_temp: Option<FnNvmlGetTemp> =
            GetProcAddress(lib, PCSTR(b"nvmlDeviceGetTemperature\0".as_ptr()))
                .map(|f| std::mem::transmute(f));
        let get_clock: Option<FnNvmlGetClock> =
            GetProcAddress(lib, PCSTR(b"nvmlDeviceGetClockInfo\0".as_ptr()))
                .map(|f| std::mem::transmute(f));
        let get_name: Option<FnNvmlGetName> =
            GetProcAddress(lib, PCSTR(b"nvmlDeviceGetName\0".as_ptr()))
                .map(|f| std::mem::transmute(f));

        let mut gpu_tag = "GPU".to_string();
        if let Some(f) = get_name {
            let mut buf = [0u8; 96];
            if f(device, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                let name = String::from_utf8_lossy(&buf[..end]).to_ascii_uppercase();
                if name.contains("RTX") {
                    gpu_tag = "RTX".to_string();
                } else if name.contains("GTX") {
                    gpu_tag = "GTX".to_string();
                } else if name.contains("QUADRO") {
                    gpu_tag = "PRO".to_string();
                } else {
                    gpu_tag = "NV".to_string();
                }
            }
        }

        Some(NvmlSession {
            lib,
            device,
            shutdown,
            get_power,
            get_temp,
            get_clock,
            gpu_tag,
        })
    }

    unsafe fn read_cpu_brand_string() -> String {
        let dll = wide("advapi32.dll");
        let Ok(h) = LoadLibraryW(PCWSTR(dll.as_ptr())) else {
            return String::new();
        };
        let Some(proc) = GetProcAddress(h, PCSTR(b"RegGetValueW\0".as_ptr())) else {
            let _ = FreeLibrary(h);
            return String::new();
        };
        let reg_get: FnRegGetValueW = std::mem::transmute(proc);
        let subkey = wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        let val = wide("ProcessorNameString");
        let mut buf = [0u16; 128];
        let mut bytes = (buf.len() * 2) as u32;
        const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as isize;
        const RRF_RT_REG_SZ: u32 = 0x0000_0002;
        let rc = reg_get(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            val.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut bytes,
        );
        let _ = FreeLibrary(h);
        if rc == 0 {
            let len = (bytes as usize / 2).min(buf.len());
            let s = String::from_utf16_lossy(&buf[..len]);
            s.trim_end_matches('\0').trim().to_string()
        } else {
            String::new()
        }
    }

    fn infer_cpu_tdp(brand: &str, logical_cores: usize, is_laptop: bool) -> (f32, f32) {
        let u = brand.to_ascii_uppercase();
        if is_laptop {
            if u.contains("HX") {
                return (10.0, 65.0);
            }
            if u.contains("H ") || u.ends_with('H') || u.contains("HS") {
                return (8.0, 48.0);
            }
            if u.contains("P ") || u.ends_with('P') {
                return (6.0, 32.0);
            }
            return (5.0, 25.0);
        }
        if u.contains("I9") || u.contains("RYZEN 9") || u.contains("ULTRA 9") {
            (18.0, 135.0)
        } else if u.contains("I7") || u.contains("RYZEN 7") || u.contains("ULTRA 7") {
            (15.0, 100.0)
        } else if u.contains("I5") || u.contains("RYZEN 5") || u.contains("ULTRA 5") {
            (12.0, 72.0)
        } else if u.contains("I3") || u.contains("RYZEN 3") {
            (10.0, 50.0)
        } else if logical_cores >= 16 {
            (15.0, 105.0)
        } else {
            (12.0, 65.0)
        }
    }

    pub struct PowerMonitor {
        nvml: Option<NvmlSession>,
        powrprof: Option<HMODULE>,
        call_nt_power: Option<FnCallNtPowerInfo>,
        logical_cores: usize,
        is_laptop: bool,
        cpu_idle_w: f32,
        cpu_tdp_w: f32,
        gpu_idle_w: f32,
        gpu_tdp_w: f32,
        psu_watts: u32,
    }

    impl Drop for PowerMonitor {
        fn drop(&mut self) {
            if let Some(h) = self.powrprof.take() {
                unsafe {
                    let _ = FreeLibrary(h);
                }
            }
        }
    }

    impl PowerMonitor {
        pub fn new() -> Self {
            let logical_cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(8)
                .clamp(1, 128);

            let (powrprof, call_nt_power) = unsafe {
                let dll = wide("powrprof.dll");
                match LoadLibraryW(PCWSTR(dll.as_ptr())) {
                    Ok(h) if !h.is_invalid() => {
                        let f: Option<FnCallNtPowerInfo> =
                            GetProcAddress(h, PCSTR(b"CallNtPowerInformation\0".as_ptr()))
                                .map(|p| std::mem::transmute(p));
                        (Some(h), f)
                    }
                    _ => (None, None),
                }
            };

            let nvml = unsafe { try_init_nvml() };

            let mut is_laptop = false;
            if let Some(f) = call_nt_power {
                let mut bat = SystemBatteryState::default();
                let status = unsafe {
                    f(
                        5, // SystemBatteryState
                        std::ptr::null(),
                        0,
                        &mut bat as *mut _ as *mut c_void,
                        std::mem::size_of::<SystemBatteryState>() as u32,
                    )
                };
                if status == 0 && bat.battery_present != 0 {
                    is_laptop = true;
                }
            }

            let brand = unsafe { read_cpu_brand_string() };
            let (cpu_idle_w, cpu_tdp_w) = infer_cpu_tdp(&brand, logical_cores, is_laptop);
            let (gpu_idle_w, gpu_tdp_w) = if is_laptop {
                if nvml.is_some() {
                    (6.0, 90.0)
                } else {
                    (2.0, 18.0)
                }
            } else if nvml.is_some() {
                (14.0, 175.0)
            } else {
                (5.0, 35.0)
            };
            let psu_watts = if is_laptop {
                if nvml.is_some() { 180 } else { 65 }
            } else if nvml.is_some() {
                650
            } else {
                450
            };

            Self {
                nvml,
                powrprof,
                call_nt_power,
                logical_cores,
                is_laptop,
                cpu_idle_w,
                cpu_tdp_w,
                gpu_idle_w,
                gpu_tdp_w,
                psu_watts,
            }
        }

        pub fn sample(&self, cpu_pct: f32, gpu_pct: f32, ram_pct: f32, disk_pct: f32) -> PowerSample {
            let mut out = PowerSample {
                psu_watts: self.psu_watts,
                gpu_tag: self
                    .nvml
                    .as_ref()
                    .map(|n| n.gpu_tag.clone())
                    .unwrap_or_else(|| "3D".to_string()),
                ..PowerSample::default()
            };

            // 1. Live CPU clock via CallNtPowerInformation(ProcessorInformation = 11)
            if let Some(f) = self.call_nt_power {
                let mut infos = vec![ProcessorPowerInformation::default(); self.logical_cores];
                let byte_len =
                    (infos.len() * std::mem::size_of::<ProcessorPowerInformation>()) as u32;
                let rc = unsafe {
                    f(
                        11,
                        std::ptr::null(),
                        0,
                        infos.as_mut_ptr() as *mut c_void,
                        byte_len,
                    )
                };
                if rc == 0 {
                    let max_cur = infos.iter().map(|i| i.current_mhz).max().unwrap_or(0);
                    let max_base = infos.iter().map(|i| i.max_mhz).max().unwrap_or(0);
                    let mhz = if max_cur > 0 { max_cur } else { max_base };
                    if mhz > 0 {
                        out.cpu_ghz = mhz as f32 / 1000.0;
                    }
                }
            }

            // 2. Real NVIDIA GPU Power, Temp, Clock via nvml.dll
            if let Some(ref nv) = self.nvml {
                unsafe {
                    if let Some(gp) = nv.get_power {
                        let mut mw = 0u32;
                        if gp(nv.device, &mut mw) == 0 && mw > 0 {
                            out.gpu_watts = mw as f32 / 1000.0;
                            out.gpu_measured = true;
                        }
                    }
                    if let Some(gt) = nv.get_temp {
                        let mut temp = 0u32;
                        if gt(nv.device, 0, &mut temp) == 0 && temp > 0 && temp < 130 {
                            out.gpu_temp_c = Some(temp);
                        }
                    }
                    if let Some(gc) = nv.get_clock {
                        let mut mhz = 0u32;
                        if gc(nv.device, 0, &mut mhz) == 0 && mhz > 0 {
                            out.gpu_ghz = mhz as f32 / 1000.0;
                        }
                    }
                }
            }

            // Fallback GPU watts if NVML wasn't available
            if !out.gpu_measured {
                let g_load = (gpu_pct / 100.0).clamp(0.0, 1.0).powf(1.2);
                out.gpu_watts = self.gpu_idle_w + (self.gpu_tdp_w - self.gpu_idle_w) * g_load;
            }

            // 3. CPU watts via non-linear TDP curve
            let c_load = (cpu_pct / 100.0).clamp(0.0, 1.0).powf(1.25);
            out.cpu_watts = self.cpu_idle_w + (self.cpu_tdp_w - self.cpu_idle_w) * c_load;

            // 4. Other components (RAM + NVMe + Board/Fans)
            let base_other = if self.is_laptop { 6.0 } else { 14.0 };
            out.other_watts = base_other
                + (ram_pct / 100.0).clamp(0.0, 1.0) * 3.5
                + (disk_pct / 100.0).clamp(0.0, 1.0) * 4.5;

            out.total_watts = out.cpu_watts + out.gpu_watts + out.other_watts;

            // 5. Real laptop battery discharge rate overrides total watts when on battery
            if self.is_laptop {
                if let Some(f) = self.call_nt_power {
                    let mut bat = SystemBatteryState::default();
                    let rc = unsafe {
                        f(
                            5,
                            std::ptr::null(),
                            0,
                            &mut bat as *mut _ as *mut c_void,
                            std::mem::size_of::<SystemBatteryState>() as u32,
                        )
                    };
                    if rc == 0 && bat.battery_present != 0 && bat.ac_on_line == 0 {
                        out.on_battery = true;
                        if bat.discharging != 0 && bat.rate != 0 {
                            let bat_w = (bat.rate.unsigned_abs() as f32 / 1000.0).clamp(2.0, 250.0);
                            out.total_watts = bat_w;
                            out.total_measured = true;
                            // Reconcile breakdown to match measured battery draw
                            let sum = (out.cpu_watts + out.gpu_watts + out.other_watts).max(1.0);
                            if out.gpu_measured && out.gpu_watts < bat_w {
                                let rem = (bat_w - out.gpu_watts).max(1.0);
                                let co = (out.cpu_watts + out.other_watts).max(1.0);
                                out.cpu_watts = rem * (out.cpu_watts / co);
                                out.other_watts = (rem - out.cpu_watts).max(1.0);
                            } else {
                                let scale = bat_w / sum;
                                out.cpu_watts *= scale;
                                out.gpu_watts *= scale;
                                out.other_watts *= scale;
                            }
                        }
                    }
                }
            }

            out.psu_load_pct = (out.total_watts / self.psu_watts as f32 * 100.0).clamp(0.0, 100.0);
            out
        }
    }
}

#[cfg(not(windows))]
mod win_power {
    use super::PowerSample;
    pub struct PowerMonitor;
    impl PowerMonitor {
        pub fn new() -> Self {
            Self
        }
        pub fn sample(&self, _c: f32, _g: f32, _r: f32, _d: f32) -> PowerSample {
            PowerSample::default()
        }
    }
}

pub use win_power::PowerMonitor;
