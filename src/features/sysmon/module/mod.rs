mod power;
pub use power::PowerSample;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const HISTORY_LEN: usize = 24;

#[derive(Debug, Clone)]
pub struct StaticHardwareSpecs {
    pub cpu_cores: usize,
    pub ram_speed_mts: Option<u32>,
    pub disk_bus_tag: String,
}

impl Default for StaticHardwareSpecs {
    fn default() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0);
        Self {
            cpu_cores: if threads >= 2 { threads / 2 } else { threads },
            ram_speed_mts: None,
            disk_bus_tag: "SSD".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SystemSnapshot {
    pub cpu_pct: f32,
    pub cpu_cores: usize,
    pub ram_pct: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub ram_speed_mts: Option<u32>,
    pub gpu_pct: f32,
    pub disk_pct: f32,
    pub disk_read_mbs: f32,
    pub disk_write_mbs: f32,
    pub disk_bus_tag: String,
    pub disk_c_used_gb: f32,
    pub disk_c_total_gb: f32,
    pub peak_pct: f32,
    pub peak_total_watts: f32,

    pub cpu_spark_line: String,
    pub cpu_spark_fill: String,
    pub ram_spark_line: String,
    pub ram_spark_fill: String,
    pub gpu_spark_line: String,
    pub gpu_spark_fill: String,
    pub disk_spark_line: String,
    pub disk_spark_fill: String,

    pub power: PowerSample,
}

impl Default for SystemSnapshot {
    fn default() -> Self {
        let flat_line = "M 0 26 L 100 26".to_string();
        let flat_fill = "M 0 28 L 0 26 L 100 26 L 100 28 Z".to_string();
        let specs = StaticHardwareSpecs::default();
        Self {
            cpu_pct: 0.0,
            cpu_cores: specs.cpu_cores,
            ram_pct: 0.0,
            ram_used_gb: 0.0,
            ram_total_gb: 0.0,
            ram_speed_mts: specs.ram_speed_mts,
            gpu_pct: 0.0,
            disk_pct: 0.0,
            disk_read_mbs: 0.0,
            disk_write_mbs: 0.0,
            disk_bus_tag: specs.disk_bus_tag,
            disk_c_used_gb: 0.0,
            disk_c_total_gb: 0.0,
            peak_pct: 0.0,
            peak_total_watts: 0.0,
            cpu_spark_line: flat_line.clone(),
            cpu_spark_fill: flat_fill.clone(),
            ram_spark_line: flat_line.clone(),
            ram_spark_fill: flat_fill.clone(),
            gpu_spark_line: flat_line.clone(),
            gpu_spark_fill: flat_fill.clone(),
            disk_spark_line: flat_line,
            disk_spark_fill: flat_fill,
            power: PowerSample::default(),
        }
    }
}

pub struct SystemMonitor {
    latest: Arc<Mutex<SystemSnapshot>>,
    revision: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
}

impl SystemMonitor {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(SystemSnapshot::default()));
        let revision = Arc::new(AtomicU64::new(1));
        let active = Arc::new(AtomicBool::new(true));
        let shutdown = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));

        let shared = latest.clone();
        let rev = revision.clone();
        let act = active.clone();
        let stop = shutdown.clone();
        let wk = wake.clone();

        std::thread::Builder::new()
            .name("dyi-sysmon".into())
            .spawn(move || {
                run_monitor_loop(shared, rev, act, stop, wk);
            })
            .ok();

        Self {
            latest,
            revision,
            active,
            shutdown,
            wake,
        }
    }

    pub fn set_active(&self, enabled: bool) {
        let prev = self.active.swap(enabled, Ordering::AcqRel);
        if enabled && !prev {
            let (lock, cvar) = &*self.wake;
            if let Ok(_g) = lock.lock() {
                cvar.notify_one();
            }
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> SystemSnapshot {
        self.latest
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Release);
        let (lock, cvar) = &*self.wake;
        if let Ok(_g) = lock.lock() {
            cvar.notify_one();
        }
    }
}

fn build_sparkline_paths(history: &VecDeque<f32>) -> (String, String) {
    let n = history.len();
    if n < 2 {
        return (
            "M 0 26 L 100 26".to_string(),
            "M 0 28 L 0 26 L 100 26 L 100 28 Z".to_string(),
        );
    }

    let w = 100.0_f32;
    let h = 28.0_f32;
    let pad_top = 2.0_f32;
    let pad_bottom = 2.0_f32;
    let usable_h = h - pad_top - pad_bottom;

    let mut line = String::with_capacity(n * 14);
    for (i, &val) in history.iter().enumerate() {
        let x = (i as f32 / (n - 1) as f32) * w;
        let clamped = val.clamp(0.0, 100.0) / 100.0;
        let y = pad_top + (1.0 - clamped) * usable_h;
        if i == 0 {
            line.push_str(&format!("M {:.1} {:.1}", x, y));
        } else {
            line.push_str(&format!(" L {:.1} {:.1}", x, y));
        }
    }

    let mut fill = String::with_capacity(line.len() + 32);
    fill.push_str(&line);
    fill.push_str(&format!(" L {:.1} {:.1} L 0.0 {:.1} Z", w, h, h));

    (line, fill)
}

fn push_history(buf: &mut VecDeque<f32>, val: f32) {
    if buf.len() >= HISTORY_LEN {
        buf.pop_front();
    }
    buf.push_back(val.clamp(0.0, 100.0));
}

/// Extracts the per-adapter, per-engine key from a Windows PDH `\GPU Engine(*)` instance name
/// (e.g. `pid_4212_luid_0x00000000_0x00010A2B_phys_0_eng_0_engtype_3D` ->
/// `luid_0x00000000_0x00010A2B_phys_0_eng_0_engtype_3D`).
/// Summing across PIDs within each unique engine key prevents summing iGPU + dGPU or
/// distinct hardware engines together, matching Task Manager's GPU % calculation.
fn gpu_engine_key(instance_name: &str) -> &str {
    if let Some(idx) = instance_name.find("luid_") {
        &instance_name[idx..]
    } else if let Some(idx) = instance_name.find("engtype_") {
        &instance_name[idx + 8..]
    } else {
        "3D"
    }
}

/// Converts a PDH `\PhysicalDisk(*)\% Idle Time` reading into Task Manager Active Time %.
fn disk_active_from_idle(idle_pct: f64) -> f64 {
    if !idle_pct.is_finite() {
        return 0.0;
    }
    (100.0 - idle_pct).clamp(0.0, 100.0)
}

#[cfg(windows)]
fn parse_static_hw_line(line: &str) -> StaticHardwareSpecs {
    let mut specs = StaticHardwareSpecs::default();
    let parts: Vec<&str> = line.trim().split('|').collect();
    if let Some(c) = parts.first().and_then(|s| s.trim().parse::<usize>().ok()) {
        if c > 0 && c <= 256 {
            specs.cpu_cores = c;
        }
    }
    if let Some(r) = parts.get(1).and_then(|s| s.trim().parse::<u32>().ok()) {
        if (400..=16000).contains(&r) {
            specs.ram_speed_mts = Some(r);
        }
    }
    if let Some(dt) = parts.get(2).map(|s| s.trim()) {
        if !dt.is_empty() {
            specs.disk_bus_tag = dt.to_string();
        }
    }
    specs
}

#[cfg(windows)]
fn probe_static_hardware_specs_once(target: Arc<Mutex<StaticHardwareSpecs>>) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::thread::Builder::new()
        .name("dyi-sysmon-hwspecs".into())
        .spawn(move || {
            let mut cmd = std::process::Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "$c=(Get-CimInstance Win32_Processor -EA 0 | Measure-Object -Property NumberOfCores -Sum).Sum; \
                 $r=(Get-CimInstance Win32_PhysicalMemory -EA 0 | Select-Object -First 1 -ExpandProperty ConfiguredClockSpeed); \
                 $d=(Get-PhysicalDisk -EA 0 | Sort-Object DeviceId | Select-Object -First 1); \
                 $dt=if($d.BusType -eq 'NVMe'){'NVMe'}elseif($d.MediaType -eq 'SSD'){'SSD'}elseif($d.MediaType -eq 'HDD'){'HDD'}else{'SSD'}; \
                 Write-Output \"$c|$r|$dt\"",
            ]);
            cmd.creation_flags(CREATE_NO_WINDOW);
            if let Ok(out) = cmd.output() {
                if out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout);
                    if let Some(line) = txt.lines().rev().find(|l| l.contains('|')) {
                        let parsed = parse_static_hw_line(line);
                        if let Ok(mut g) = target.lock() {
                            *g = parsed;
                        }
                    }
                }
            }
        })
        .ok();
}

#[cfg(windows)]
fn run_monitor_loop(
    shared: Arc<Mutex<SystemSnapshot>>,
    rev: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
) {
    use std::collections::HashMap;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE,
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe {
        let mut query = 0isize;
        let pdh_ok = PdhOpenQueryW(PCWSTR::null(), 0, &mut query) == 0;
        let power_mon = power::PowerMonitor::new();
        let hw_specs = Arc::new(Mutex::new(StaticHardwareSpecs::default()));
        probe_static_hardware_specs_once(hw_specs.clone());

        let mut cpu_counter = 0isize;
        let mut disk_counter = 0isize;
        let mut disk_read_counter = 0isize;
        let mut disk_write_counter = 0isize;
        let mut gpu_counter = 0isize;

        let mut has_cpu = false;
        let mut has_disk = false;
        let mut has_disk_read = false;
        let mut has_disk_write = false;
        let mut has_gpu = false;

        if pdh_ok {
            // Use % Processor Time (matches Windows 11 Task Manager without Turbo Boost >100% inflation)
            let cpu_info_path = wide(r"\Processor Information(_Total)\% Processor Time");
            if PdhAddEnglishCounterW(query, PCWSTR(cpu_info_path.as_ptr()), 0, &mut cpu_counter)
                == 0
            {
                has_cpu = true;
            } else {
                let cpu_time_path = wide(r"\Processor(_Total)\% Processor Time");
                if PdhAddEnglishCounterW(query, PCWSTR(cpu_time_path.as_ptr()), 0, &mut cpu_counter)
                    == 0
                {
                    has_cpu = true;
                }
            }

            // Use per-disk % Idle Time so Active Time = max(100 - % Idle Time) across physical disks
            // (matches Task Manager; % Disk Time inflates to 100%+ on NVMe queued I/O)
            let disk_path = wide(r"\PhysicalDisk(*)\% Idle Time");
            if PdhAddEnglishCounterW(query, PCWSTR(disk_path.as_ptr()), 0, &mut disk_counter) == 0 {
                has_disk = true;
            }

            let disk_r_path = wide(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec");
            if PdhAddEnglishCounterW(
                query,
                PCWSTR(disk_r_path.as_ptr()),
                0,
                &mut disk_read_counter,
            ) == 0
            {
                has_disk_read = true;
            }

            let disk_w_path = wide(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec");
            if PdhAddEnglishCounterW(
                query,
                PCWSTR(disk_w_path.as_ptr()),
                0,
                &mut disk_write_counter,
            ) == 0
            {
                has_disk_write = true;
            }

            let gpu_path = wide(r"\GPU Engine(*)\Utilization Percentage");
            if PdhAddEnglishCounterW(query, PCWSTR(gpu_path.as_ptr()), 0, &mut gpu_counter) == 0 {
                has_gpu = true;
            }

            // Prime first sample (PDH rate counters need 2 samples to produce a delta)
            let _ = PdhCollectQueryData(query);
        }

        let mut cpu_hist = VecDeque::from(vec![0.0_f32; HISTORY_LEN]);
        let mut ram_hist = VecDeque::from(vec![0.0_f32; HISTORY_LEN]);
        let mut gpu_hist = VecDeque::from(vec![0.0_f32; HISTORY_LEN]);
        let mut disk_hist = VecDeque::from(vec![0.0_f32; HISTORY_LEN]);

        let c_drive = wide(r"C:\");
        let mut gpu_buf: Vec<u8> = Vec::with_capacity(16 * 1024);
        let mut disk_buf: Vec<u8> = Vec::with_capacity(4 * 1024);
        let mut engine_totals: HashMap<String, f64> = HashMap::with_capacity(16);
        let mut disk_c_used_gb = 0.0_f32;
        let mut disk_c_total_gb = 0.0_f32;
        let mut peak_total_watts = 0.0_f32;
        let mut last_disk_space_check: Option<Instant> = None;

        // Quick initial sleep so first real sample is ready fast (~350ms)
        std::thread::sleep(Duration::from_millis(350));

        while !shutdown.load(Ordering::Acquire) {
            // Park cleanly with 0% PDH GPU wildcard CPU whenever Sysmon tab is hidden/inactive
            if !active.load(Ordering::Acquire) {
                let (lock, cvar) = &*wake;
                if let Ok(mut guard) = lock.lock() {
                    while !active.load(Ordering::Acquire) && !shutdown.load(Ordering::Acquire) {
                        guard = match cvar.wait(guard) {
                            Ok(g) => g,
                            Err(e) => e.into_inner(),
                        };
                    }
                }
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                // Re-prime PDH rate delta cleanly after waking from idle pause
                if pdh_ok {
                    let _ = PdhCollectQueryData(query);
                    std::thread::sleep(Duration::from_millis(200));
                }
            }

            if pdh_ok {
                let _ = PdhCollectQueryData(query);
            }

            // 1. CPU %
            let mut cpu_pct = 0.0_f32;
            if has_cpu {
                let mut val = PDH_FMT_COUNTERVALUE::default();
                let status = PdhGetFormattedCounterValue(
                    cpu_counter,
                    PDH_FMT_DOUBLE,
                    None,
                    &mut val,
                );
                if status == 0 {
                    cpu_pct = (val.Anonymous.doubleValue as f32).clamp(0.0, 100.0);
                }
            }

            // 2. RAM (GB & %)
            let mut ram_pct = 0.0_f32;
            let mut ram_used_gb = 0.0_f32;
            let mut ram_total_gb = 0.0_f32;
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem).is_ok() && mem.ullTotalPhys > 0 {
                let total = mem.ullTotalPhys as f64 / 1_073_741_824.0;
                let used = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys) as f64
                    / 1_073_741_824.0;
                ram_total_gb = total as f32;
                ram_used_gb = used as f32;
                ram_pct = ((used / total) * 100.0).clamp(0.0, 100.0) as f32;
            }

            // 3. GPU % (Max across GPU engine types, matching Task Manager)
            let mut gpu_pct = 0.0_f32;
            if has_gpu {
                let mut buf_size = gpu_buf.len() as u32;
                let mut item_count = 0u32;
                let mut status = PdhGetFormattedCounterArrayW(
                    gpu_counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    if buf_size > 0 {
                        Some(gpu_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W)
                    } else {
                        None
                    },
                );

                if status == PDH_MORE_DATA {
                    gpu_buf.resize(buf_size as usize, 0);
                    status = PdhGetFormattedCounterArrayW(
                        gpu_counter,
                        PDH_FMT_DOUBLE,
                        &mut buf_size,
                        &mut item_count,
                        Some(gpu_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
                    );
                }

                if status == 0 && item_count > 0 {
                    engine_totals.clear();
                    let items = std::slice::from_raw_parts(
                        gpu_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
                        item_count as usize,
                    );
                    for it in items {
                        if it.FmtValue.CStatus != 0 {
                            continue;
                        }
                        let v = it.FmtValue.Anonymous.doubleValue;
                        if !v.is_finite() || v <= 0.0 {
                            continue;
                        }
                        let name = it.szName.to_string().unwrap_or_default();
                        let engine_key = gpu_engine_key(&name);
                        *engine_totals.entry(engine_key.to_string()).or_insert(0.0) += v;
                    }
                    let max_engine = engine_totals
                        .values()
                        .copied()
                        .fold(0.0_f64, f64::max);
                    gpu_pct = (max_engine as f32).clamp(0.0, 100.0);
                }
            }

            // 4. Disk Active I/O % (max across physical disks of 100 - % Idle Time)
            let mut disk_pct = 0.0_f32;
            if has_disk {
                let mut buf_size = disk_buf.len() as u32;
                let mut item_count = 0u32;
                let mut status = PdhGetFormattedCounterArrayW(
                    disk_counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    if buf_size > 0 {
                        Some(disk_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W)
                    } else {
                        None
                    },
                );

                if status == PDH_MORE_DATA {
                    disk_buf.resize(buf_size as usize, 0);
                    status = PdhGetFormattedCounterArrayW(
                        disk_counter,
                        PDH_FMT_DOUBLE,
                        &mut buf_size,
                        &mut item_count,
                        Some(disk_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
                    );
                }

                if status == 0 && item_count > 0 {
                    let items = std::slice::from_raw_parts(
                        disk_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
                        item_count as usize,
                    );
                    let mut max_active = 0.0_f64;
                    let mut saw_individual = false;
                    let mut total_active = 0.0_f64;
                    for it in items {
                        if it.FmtValue.CStatus != 0 {
                            continue;
                        }
                        let active = disk_active_from_idle(it.FmtValue.Anonymous.doubleValue);
                        let name = it.szName.to_string().unwrap_or_default();
                        if name == "_Total" {
                            total_active = active;
                        } else {
                            saw_individual = true;
                            max_active = max_active.max(active);
                        }
                    }
                    let chosen = if saw_individual {
                        max_active
                    } else {
                        total_active
                    };
                    disk_pct = (chosen as f32).clamp(0.0, 100.0);
                }
            }

            // 4b. Live Disk Read/Write Throughput (MB/s)
            let mut disk_read_mbs = 0.0_f32;
            if has_disk_read {
                let mut val = PDH_FMT_COUNTERVALUE::default();
                if PdhGetFormattedCounterValue(disk_read_counter, PDH_FMT_DOUBLE, None, &mut val)
                    == 0
                {
                    let bps = val.Anonymous.doubleValue;
                    if bps.is_finite() && bps > 0.0 {
                        disk_read_mbs = (bps / 1_048_576.0) as f32;
                    }
                }
            }
            let mut disk_write_mbs = 0.0_f32;
            if has_disk_write {
                let mut val = PDH_FMT_COUNTERVALUE::default();
                if PdhGetFormattedCounterValue(disk_write_counter, PDH_FMT_DOUBLE, None, &mut val)
                    == 0
                {
                    let bps = val.Anonymous.doubleValue;
                    if bps.is_finite() && bps > 0.0 {
                        disk_write_mbs = (bps / 1_048_576.0) as f32;
                    }
                }
            }

            // 5. C: Drive capacity (GB) — refresh every 30s instead of every 1s
            let need_disk_check = last_disk_space_check
                .map(|t| t.elapsed() >= Duration::from_secs(30))
                .unwrap_or(true);
            if need_disk_check {
                last_disk_space_check = Some(Instant::now());
                let mut free_avail = 0u64;
                let mut total_bytes = 0u64;
                let mut total_free = 0u64;
                if GetDiskFreeSpaceExW(
                    PCWSTR(c_drive.as_ptr()),
                    Some(&mut free_avail),
                    Some(&mut total_bytes),
                    Some(&mut total_free),
                )
                .is_ok()
                    && total_bytes > 0
                {
                    disk_c_total_gb = (total_bytes as f64 / 1_073_741_824.0) as f32;
                    disk_c_used_gb =
                        (total_bytes.saturating_sub(total_free) as f64 / 1_073_741_824.0) as f32;
                }
            }

            push_history(&mut cpu_hist, cpu_pct);
            push_history(&mut ram_hist, ram_pct);
            push_history(&mut gpu_hist, gpu_pct);
            push_history(&mut disk_hist, disk_pct);

            let (cpu_spark_line, cpu_spark_fill) = build_sparkline_paths(&cpu_hist);
            let (ram_spark_line, ram_spark_fill) = build_sparkline_paths(&ram_hist);
            let (gpu_spark_line, gpu_spark_fill) = build_sparkline_paths(&gpu_hist);
            let (disk_spark_line, disk_spark_fill) = build_sparkline_paths(&disk_hist);

            let peak_pct = cpu_pct.max(ram_pct).max(gpu_pct).max(disk_pct);
            let power = power_mon.sample(cpu_pct, gpu_pct, ram_pct, disk_pct);
            peak_total_watts = peak_total_watts.max(power.total_watts);
            let specs = hw_specs.lock().map(|g| g.clone()).unwrap_or_default();

            if let Ok(mut guard) = shared.lock() {
                *guard = SystemSnapshot {
                    cpu_pct,
                    cpu_cores: specs.cpu_cores,
                    ram_pct,
                    ram_used_gb,
                    ram_total_gb,
                    ram_speed_mts: specs.ram_speed_mts,
                    gpu_pct,
                    disk_pct,
                    disk_read_mbs,
                    disk_write_mbs,
                    disk_bus_tag: specs.disk_bus_tag,
                    disk_c_used_gb,
                    disk_c_total_gb,
                    peak_pct,
                    peak_total_watts,
                    cpu_spark_line,
                    cpu_spark_fill,
                    ram_spark_line,
                    ram_spark_fill,
                    gpu_spark_line,
                    gpu_spark_fill,
                    disk_spark_line,
                    disk_spark_fill,
                    power,
                };
            }
            rev.fetch_add(1, Ordering::Release);

            // Interruptible 1000ms wait so shutdown exits immediately
            let (lock, cvar) = &*wake;
            if let Ok(guard) = lock.lock() {
                let _ = cvar.wait_timeout(guard, Duration::from_millis(1000));
            }
        }

        if pdh_ok {
            let _ = PdhCloseQuery(query);
        }
    }
}

#[cfg(not(windows))]
fn run_monitor_loop(
    _shared: Arc<Mutex<SystemSnapshot>>,
    _rev: Arc<AtomicU64>,
    _active: Arc<AtomicBool>,
    _shutdown: Arc<AtomicBool>,
    _wake: Arc<(Mutex<()>, Condvar)>,
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_engine_key_separates_adapters_and_engines() {
        let a = "pid_100_luid_0x00000000_0x00010A2B_phys_0_eng_0_engtype_3D";
        let b = "pid_200_luid_0x00000000_0x00010A2B_phys_0_eng_0_engtype_3D";
        let c = "pid_100_luid_0x00000000_0x00099999_phys_0_eng_0_engtype_3D";
        assert_eq!(gpu_engine_key(a), gpu_engine_key(b));
        assert_ne!(gpu_engine_key(a), gpu_engine_key(c));
    }

    #[test]
    fn disk_active_from_idle_clamps_properly() {
        assert_eq!(disk_active_from_idle(95.0), 5.0);
        assert_eq!(disk_active_from_idle(0.0), 100.0);
        assert_eq!(disk_active_from_idle(105.0), 0.0);
        assert_eq!(disk_active_from_idle(-5.0), 100.0);
        assert_eq!(disk_active_from_idle(f64::NAN), 0.0);
    }

    #[test]
    fn sparkline_paths_are_well_formed() {
        let hist = VecDeque::from(vec![0.0_f32, 25.0, 50.0, 100.0]);
        let (line, fill) = build_sparkline_paths(&hist);
        assert!(line.starts_with("M 0.0 "));
        assert!(fill.ends_with(" Z"));
        assert!(fill.contains(&line));
    }

    #[cfg(windows)]
    #[test]
    fn live_win32_sysmon_samples_valid_ranges() {
        let mon = SystemMonitor::start();
        let mut snap = mon.snapshot();
        for _ in 0..25 {
            if snap.ram_total_gb > 0.5 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            snap = mon.snapshot();
        }
        assert!(snap.ram_total_gb > 0.5, "expected positive RAM total");
        assert!(snap.disk_c_total_gb > 1.0, "expected positive C: drive size");
        assert!((0.0..=100.0).contains(&snap.cpu_pct));
        assert!((0.0..=100.0).contains(&snap.ram_pct));
        assert!((0.0..=100.0).contains(&snap.gpu_pct));
        assert!((0.0..=100.0).contains(&snap.disk_pct));
        mon.stop();
    }

    #[cfg(windows)]
    #[test]
    fn live_samples_refresh_pause_and_resume() {
        let monitor = SystemMonitor::start();
        let wait_next = |previous| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while monitor.revision() == previous {
                assert!(std::time::Instant::now() < deadline, "sample timed out");
                std::thread::sleep(Duration::from_millis(50));
            }
            monitor.revision()
        };
        let mut rev = monitor.revision();
        for _ in 0..5 {
            rev = wait_next(rev);
            let s = monitor.snapshot();
            println!("sample {rev}: CPU {:.1}% RAM {:.1}% ({:.2}/{:.2} GiB) GPU {:.1}% DISK {:.1}% C: {:.2}/{:.2} GiB",
                s.cpu_pct, s.ram_pct, s.ram_used_gb, s.ram_total_gb, s.gpu_pct,
                s.disk_pct, s.disk_c_used_gb, s.disk_c_total_gb);
            for v in [s.cpu_pct, s.ram_pct, s.gpu_pct, s.disk_pct] {
                assert!((0.0..=100.0).contains(&v));
            }
            assert!((s.ram_used_gb / s.ram_total_gb * 100.0 - s.ram_pct).abs() < 0.1);
            assert!(s.disk_c_total_gb > 0.0 && (0.0..=s.disk_c_total_gb).contains(&s.disk_c_used_gb));
            assert_eq!(s.peak_pct, s.cpu_pct.max(s.ram_pct).max(s.gpu_pct).max(s.disk_pct));
            for (line, fill) in [
                (s.cpu_spark_line, s.cpu_spark_fill), (s.ram_spark_line, s.ram_spark_fill),
                (s.gpu_spark_line, s.gpu_spark_fill), (s.disk_spark_line, s.disk_spark_fill),
            ] {
                assert!(line.starts_with("M ") && fill.contains(&line) && fill.ends_with(" Z"));
            }
        }
        monitor.set_active(false);
        std::thread::sleep(Duration::from_millis(1250));
        let paused = monitor.revision();
        std::thread::sleep(Duration::from_millis(1300));
        assert_eq!(paused, monitor.revision());
        monitor.set_active(true);
        assert!(wait_next(paused) > paused);
        monitor.stop();
    }

}
