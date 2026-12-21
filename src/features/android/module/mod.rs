use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::core::platform;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidKey {
    Back,
    Home,
    Recents,
    Power,
}

impl AndroidKey {
    fn keyevent_code(self) -> &'static str {
        match self {
            Self::Back => "4",
            Self::Home => "3",
            Self::Recents => "187",
            Self::Power => "26",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum AndroidCommand {
    InstallTools,
    ToggleService,
    ToggleLive,
    StopLive,
    SwitchOrReconnectWifi,
    ToggleScreenOff,
    ToggleAudio,
    SendKey(AndroidKey),
    RefreshNow,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidSnapshot {
    pub tools_installed: bool,
    pub is_installing: bool,
    pub is_busy: bool,
    pub service_enabled: bool,
    pub connected: bool,
    pub is_wifi: bool,
    pub is_live: bool,
    pub device_name: String,
    pub battery_pct: i32, // -1 if unknown
    pub screen_off: bool,
    pub audio_enabled: bool,
    pub saved_wifi_ip: String,
    pub status_text: String,
}

impl Default for AndroidSnapshot {
    fn default() -> Self {
        Self {
            tools_installed: false,
            is_installing: false,
            is_busy: false,
            service_enabled: false,
            connected: false,
            is_wifi: false,
            is_live: false,
            device_name: String::new(),
            battery_pct: -1,
            screen_off: true,
            audio_enabled: true,
            saved_wifi_ip: String::new(),
            status_text: "Android service OFF (0 MB RAM)".to_string(),
        }
    }
}

pub struct AndroidController {
    latest: Arc<Mutex<AndroidSnapshot>>,
    tx: Sender<AndroidCommand>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl AndroidController {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(AndroidSnapshot::default()));
        let (tx, rx) = mpsc::channel::<AndroidCommand>();
        let shared = latest.clone();

        let handle = std::thread::Builder::new()
            .name("dyi-android".into())
            .spawn(move || {
                run_android_worker(shared, rx);
            })
            .ok();

        Self {
            latest,
            tx,
            worker: Mutex::new(handle),
        }
    }

    pub fn snapshot(&self) -> AndroidSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: AndroidCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(AndroidCommand::Shutdown);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}

fn kill_child_clean(slot: &mut Option<Child>) {
    if let Some(mut child) = slot.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn tools_dir() -> PathBuf {
    data_dir().join("tools").join("scrcpy")
}

fn saved_ip_path() -> PathBuf {
    data_dir().join("android_ip.txt")
}

fn load_saved_ip() -> String {
    std::fs::read_to_string(saved_ip_path())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn save_wifi_ip(ip: &str) {
    if !ip.trim().is_empty() {
        let _ = std::fs::write(saved_ip_path(), ip.trim());
    }
}

fn hidden_cmd(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn find_tools() -> Option<(PathBuf, PathBuf)> {
    let local_dir = tools_dir();
    let local_scrcpy = local_dir.join("scrcpy.exe");
    let local_adb = local_dir.join("adb.exe");
    if local_scrcpy.is_file() && local_adb.is_file() {
        return Some((local_scrcpy, local_adb));
    }

    // Also check one level down inside tools/scrcpy/scrcpy-win64-*
    if let Ok(entries) = std::fs::read_dir(&local_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let sc = p.join("scrcpy.exe");
                let ad = p.join("adb.exe");
                if sc.is_file() && ad.is_file() {
                    return Some((sc, ad));
                }
            }
        }
    }

    // Fallback to PATH
    if let Ok(path_var) = std::env::var("PATH") {
        let mut found_scrcpy = None;
        let mut found_adb = None;
        for dir in std::env::split_paths(&path_var) {
            if found_scrcpy.is_none() {
                let sc = dir.join("scrcpy.exe");
                if sc.is_file() {
                    found_scrcpy = Some(sc);
                }
            }
            if found_adb.is_none() {
                let ad = dir.join("adb.exe");
                if ad.is_file() {
                    found_adb = Some(ad);
                }
            }
        }
        if let (Some(sc), Some(ad)) = (found_scrcpy, found_adb) {
            return Some((sc, ad));
        }
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AdbDevice {
    serial: String,
    model: String,
    is_wifi: bool,
    unauthorized: bool,
}

fn parse_adb_devices(output: &str) -> Option<AdbDevice> {
    let mut best_usb: Option<AdbDevice> = None;
    let mut best_wifi: Option<AdbDevice> = None;
    let mut fallback_unauth: Option<AdbDevice> = None;

    for line in output.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut tokens = trimmed.split_whitespace();
        let Some(serial) = tokens.next() else {
            continue;
        };
        let Some(state) = tokens.next() else {
            continue;
        };

        let is_wifi = serial.contains(':');
        if state == "unauthorized" {
            fallback_unauth = Some(AdbDevice {
                serial: serial.to_string(),
                model: "Android".to_string(),
                is_wifi,
                unauthorized: true,
            });
            continue;
        }
        if state != "device" {
            continue;
        }

        let mut model = String::new();
        for tok in tokens {
            if let Some(m) = tok.strip_prefix("model:") {
                model = m.replace('_', " ");
                break;
            }
        }
        if model.is_empty() {
            model = if is_wifi {
                "Android Wi-Fi".to_string()
            } else {
                "Android Phone".to_string()
            };
        }

        let dev = AdbDevice {
            serial: serial.to_string(),
            model,
            is_wifi,
            unauthorized: false,
        };
        if is_wifi {
            if best_wifi.is_none() {
                best_wifi = Some(dev);
            }
        } else if best_usb.is_none() {
            best_usb = Some(dev);
        }
    }

    // Prefer Wi-Fi device when both USB and Wi-Fi are attached (right after Switch Wi-Fi!)
    best_wifi.or(best_usb).or(fallback_unauth)
}

fn parse_battery_level(dumpsys_out: &str) -> Option<i32> {
    for line in dumpsys_out.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("level:") {
            if let Ok(v) = rest.trim().parse::<i32>() {
                return Some(v.clamp(0, 100));
            }
        }
    }
    None
}

fn parse_wlan_addr_output(ip_addr_out: &str) -> Option<String> {
    for line in ip_addr_out.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            if let Some(cidr) = rest.split_whitespace().next() {
                let ip = cidr.split('/').next().unwrap_or("");
                if !ip.is_empty() && !ip.starts_with("127.") {
                    return Some(ip.to_string());
                }
            }
        }
    }
    None
}

fn parse_phone_wlan_ip(ip_route_out: &str) -> Option<String> {
    // Only trust wlan* routes so we never pick cellular (ccmni*/rmnet*) IPs!
    for line in ip_route_out.lines() {
        if !line.contains("dev wlan") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for pair in tokens.windows(2) {
            if pair[0] == "src" {
                let ip = pair[1];
                if !ip.is_empty() && !ip.starts_with("127.") {
                    return Some(ip.to_string());
                }
            }
        }
    }
    None
}

fn run_adb_capture(adb: &Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    let mut child = hidden_cmd(adb)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    platform::assign_child_to_job(&child);

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let mut buf = Vec::new();
                if let Some(out) = child.stdout.take() {
                    let _ = out.take(256 * 1024).read_to_end(&mut buf);
                }
                return Some(String::from_utf8_lossy(&buf).to_string());
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(windows)]
fn install_scrcpy_windows(shared: &Arc<Mutex<AndroidSnapshot>>) -> Result<(), String> {
    let target_dir = tools_dir();
    let _ = std::fs::create_dir_all(&target_dir);

    if let Ok(mut g) = shared.lock() {
        g.is_installing = true;
        g.status_text = "Downloading latest scrcpy + adb from GitHub...".to_string();
    }

    let target_str = target_dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
         [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; \
         $zip=Join-Path $env:TEMP 'glassisland_scrcpy.zip'; \
         try {{ \
           $rel=Invoke-RestMethod -Uri 'https://api.github.com/repos/Genymobile/scrcpy/releases/latest' -Headers @{{'User-Agent'='GlassIsland'}}; \
           $asset=$rel.assets | Where-Object {{ $_.name -match '^scrcpy-win64-.*\\.zip$' }} | Select-Object -First 1; \
           if(-not $asset){{ throw 'No win64 asset found' }}; \
           curl.exe -L --fail --silent --show-error -o $zip $asset.browser_download_url; \
           $dest='{target}'; \
           if(Test-Path $dest){{ Remove-Item -Recurse -Force $dest }}; \
           New-Item -ItemType Directory -Force -Path $dest | Out-Null; \
           tar.exe -xf $zip -C $dest; \
           $inner=Get-ChildItem -Path $dest -Directory | Select-Object -First 1; \
           if($inner){{ Get-ChildItem -Path $inner.FullName | Move-Item -Destination $dest -Force; Remove-Item -Force $inner.FullName -ErrorAction SilentlyContinue }}; \
         }} finally {{ \
           Remove-Item -Force $zip -ErrorAction SilentlyContinue; \
         }}",
        target = target_str
    );

    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("PowerShell launch failed: {}", e))?;
    platform::assign_child_to_job(&child);
    let status = child
        .wait()
        .map_err(|e| format!("PowerShell wait failed: {}", e))?;

    if status.success() && find_tools().is_some() {
        Ok(())
    } else {
        Err("Failed to download scrcpy (check internet)".to_string())
    }
}

#[cfg(not(windows))]
fn install_scrcpy_windows(_shared: &Arc<Mutex<AndroidSnapshot>>) -> Result<(), String> {
    Err("Auto-install is supported on Windows; install scrcpy via package manager".to_string())
}

fn run_android_worker(shared: Arc<Mutex<AndroidSnapshot>>, rx: Receiver<AndroidCommand>) {
    let mut tools = find_tools();
    let mut service_enabled = false;
    let mut saved_ip = load_saved_ip();
    let mut screen_off = true;
    let mut audio_enabled = true;
    let mut scrcpy_child: Option<Child> = None;
    let mut active_device: Option<AdbDevice> = None;
    let mut waiting_for_usb = false;
    let mut cached_battery: i32 = -1;
    let mut last_battery_check = Instant::now() - Duration::from_secs(30);
    let mut last_poll = Instant::now() - Duration::from_secs(10);

    let sync_snapshot = |shared: &Arc<Mutex<AndroidSnapshot>>,
                         tools_ok: bool,
                         installing: bool,
                         enabled: bool,
                         dev: &Option<AdbDevice>,
                         live: bool,
                         batt: i32,
                         scr_off: bool,
                         audio: bool,
                         ip: &str,
                         custom_status: Option<String>| {
        if let Ok(mut g) = shared.lock() {
            g.tools_installed = tools_ok;
            g.is_installing = installing;
            g.is_busy = false;
            g.service_enabled = enabled;
            g.connected = enabled && dev.as_ref().map(|d| !d.unauthorized).unwrap_or(false);
            g.is_wifi = enabled && dev.as_ref().map(|d| d.is_wifi).unwrap_or(false);
            g.is_live = enabled && live;
            g.device_name = if enabled {
                dev.as_ref().map(|d| d.model.clone()).unwrap_or_default()
            } else {
                String::new()
            };
            g.battery_pct = if enabled { batt } else { -1 };
            g.screen_off = scr_off;
            g.audio_enabled = audio;
            g.saved_wifi_ip = ip.to_string();
            if let Some(s) = custom_status {
                g.status_text = s;
            } else if !tools_ok {
                g.status_text = "Click Install scrcpy (1-click) to enable Android Live".to_string();
            } else if !enabled {
                g.status_text = "ADB & scrcpy OFF (0 MB RAM · 0% CPU)".to_string();
            } else if let Some(d) = dev {
                if d.unauthorized {
                    g.status_text = "Allow USB Debugging popup on your phone!".to_string();
                } else if live {
                    g.status_text = format!(
                        "Live · {} ({})",
                        d.model,
                        if d.is_wifi { "Wi-Fi" } else { "USB" }
                    );
                } else {
                    g.status_text = format!(
                        "Connected · {} ({})",
                        d.model,
                        if d.is_wifi { "Wi-Fi" } else { "USB" }
                    );
                }
            } else if !ip.is_empty() {
                g.status_text = format!("Plug USB or click Wi-Fi ({})", ip);
            } else {
                g.status_text = "Plug Android USB (enable USB Debugging)".to_string();
            }
        }
    };

    sync_snapshot(
        &shared,
        tools.is_some(),
        false,
        service_enabled,
        &active_device,
        false,
        cached_battery,
        screen_off,
        audio_enabled,
        &saved_ip,
        None,
    );

    loop {
        // When OFF, block completely with 0 CPU and 0 adb polling until a command arrives
        if !service_enabled {
            match rx.recv() {
                Ok(AndroidCommand::Shutdown) | Err(_) => break,
                Ok(AndroidCommand::ToggleService) => {
                    tools = find_tools();
                    if tools.is_some() {
                        service_enabled = true;
                        last_poll = Instant::now() - Duration::from_secs(10);
                        sync_snapshot(
                            &shared,
                            true,
                            false,
                            true,
                            &active_device,
                            false,
                            cached_battery,
                            screen_off,
                            audio_enabled,
                            &saved_ip,
                            Some("Starting ADB & scanning Android...".to_string()),
                        );
                        if let Ok(mut g) = shared.lock() {
                            g.is_busy = true;
                        }
                    }
                }
                Ok(AndroidCommand::InstallTools) => match install_scrcpy_windows(&shared) {
                    Ok(()) => {
                        tools = find_tools();
                        service_enabled = tools.is_some();
                        last_poll = Instant::now() - Duration::from_secs(10);
                        sync_snapshot(
                            &shared,
                            tools.is_some(),
                            false,
                            service_enabled,
                            &active_device,
                            false,
                            cached_battery,
                            screen_off,
                            audio_enabled,
                            &saved_ip,
                            Some("scrcpy + adb installed! Plug in Android USB.".to_string()),
                        );
                    }
                    Err(e) => {
                        sync_snapshot(
                            &shared,
                            tools.is_some(),
                            false,
                            false,
                            &active_device,
                            false,
                            cached_battery,
                            screen_off,
                            audio_enabled,
                            &saved_ip,
                            Some(e),
                        );
                    }
                },
                Ok(_) => {}
            }
            continue;
        }

        // Check if scrcpy process exited on its own
        if let Some(ref mut child) = scrcpy_child {
            if let Ok(Some(_)) = child.try_wait() {
                scrcpy_child = None;
                sync_snapshot(
                    &shared,
                    tools.is_some(),
                    false,
                    service_enabled,
                    &active_device,
                    false,
                    cached_battery,
                    screen_off,
                    audio_enabled,
                    &saved_ip,
                    None,
                );
            }
        }

        // Poll adb devices: 2.5s when connected or awaiting USB; back off to 6s when disconnected
        let poll_interval = if active_device.is_some() || waiting_for_usb {
            Duration::from_millis(2500)
        } else {
            Duration::from_secs(6)
        };
        if let Some((_, ref adb_path)) = tools {
            if last_poll.elapsed() >= poll_interval {
                last_poll = Instant::now();
                let next_dev = run_adb_capture(adb_path, &["devices", "-l"])
                    .and_then(|out| parse_adb_devices(&out));

                let serial_changed = next_dev.as_ref().map(|d| &d.serial)
                    != active_device.as_ref().map(|d| &d.serial);
                active_device = next_dev;

                if let Some(ref dev) = active_device {
                    if !dev.is_wifi && !dev.unauthorized {
                        waiting_for_usb = false;
                    }
                    // Avoid running adb shell dumpsys over Wi-Fi while scrcpy is actively streaming
                    let pause_shell_poll = scrcpy_child.is_some() && dev.is_wifi;
                    if !dev.unauthorized
                        && !pause_shell_poll
                        && (serial_changed || last_battery_check.elapsed() >= Duration::from_secs(12))
                    {
                        last_battery_check = Instant::now();
                        cached_battery =
                            run_adb_capture(adb_path, &["-s", &dev.serial, "shell", "dumpsys", "battery"])
                                .and_then(|o| parse_battery_level(&o))
                                .unwrap_or(cached_battery);
                    }
                } else {
                    cached_battery = -1;
                }

                let override_status = if waiting_for_usb && active_device.is_none() {
                    Some("Waiting for USB cable... Plug in Android".to_string())
                } else {
                    None
                };

                sync_snapshot(
                    &shared,
                    true,
                    false,
                    service_enabled,
                    &active_device,
                    scrcpy_child.is_some(),
                    cached_battery,
                    screen_off,
                    audio_enabled,
                    &saved_ip,
                    override_status,
                );
            }
        }

        let wait_ms = if scrcpy_child.is_some() { 350 } else { 1000 };
        match rx.recv_timeout(Duration::from_millis(wait_ms)) {
            Ok(AndroidCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                kill_child_clean(&mut scrcpy_child);
                if let Some((_, ref adb_path)) = tools {
                    let _ = run_adb_capture(adb_path, &["kill-server"]);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(cmd) => match cmd {
                AndroidCommand::ToggleService => {
                    if let Ok(mut g) = shared.lock() {
                        g.is_busy = true;
                        g.status_text = "Stopping ADB & scrcpy...".to_string();
                    }
                    // Shut down scrcpy, close phone TCP 5555 if connected, and kill adb.exe daemon
                    kill_child_clean(&mut scrcpy_child);
                    if let Some((_, ref adb_path)) = tools {
                        if let Some(ref dev) = active_device {
                            if !dev.unauthorized {
                                let _ = run_adb_capture(adb_path, &["-s", &dev.serial, "usb"]);
                            }
                        }
                        let _ = run_adb_capture(adb_path, &["kill-server"]);
                    }
                    active_device = None;
                    waiting_for_usb = false;
                    cached_battery = -1;
                    service_enabled = false;
                    sync_snapshot(
                        &shared,
                        tools.is_some(),
                        false,
                        false,
                        &active_device,
                        false,
                        cached_battery,
                        screen_off,
                        audio_enabled,
                        &saved_ip,
                        None,
                    );
                }
                AndroidCommand::InstallTools => {
                    match install_scrcpy_windows(&shared) {
                        Ok(()) => {
                            tools = find_tools();
                            last_poll = Instant::now() - Duration::from_secs(10);
                            sync_snapshot(
                                &shared,
                                tools.is_some(),
                                false,
                                service_enabled,
                                &active_device,
                                false,
                                cached_battery,
                                screen_off,
                                audio_enabled,
                                &saved_ip,
                                Some("scrcpy + adb installed! Plug in Android USB.".to_string()),
                            );
                        }
                        Err(e) => {
                            sync_snapshot(
                                &shared,
                                tools.is_some(),
                                false,
                                service_enabled,
                                &active_device,
                                false,
                                cached_battery,
                                screen_off,
                                audio_enabled,
                                &saved_ip,
                                Some(e),
                            );
                        }
                    }
                }
                AndroidCommand::StopLive => {
                    kill_child_clean(&mut scrcpy_child);
                    sync_snapshot(
                        &shared,
                        tools.is_some(),
                        false,
                        service_enabled,
                        &active_device,
                        false,
                        cached_battery,
                        screen_off,
                        audio_enabled,
                        &saved_ip,
                        None,
                    );
                }
                AndroidCommand::ToggleLive => {
                    if scrcpy_child.is_some() {
                        kill_child_clean(&mut scrcpy_child);
                        sync_snapshot(
                            &shared,
                            tools.is_some(),
                            false,
                            service_enabled,
                            &active_device,
                            false,
                            cached_battery,
                            screen_off,
                            audio_enabled,
                            &saved_ip,
                            None,
                        );
                    } else if let (Some((ref scrcpy_path, _)), Some(ref dev)) =
                        (&tools, &active_device)
                    {
                        if !dev.unauthorized {
                            let mut c = hidden_cmd(scrcpy_path);
                            c.stdout(Stdio::null()).stderr(Stdio::null());
                            c.args([
                                "-s",
                                &dev.serial,
                                "--always-on-top",
                                "--stay-awake",
                                "--max-fps=60",
                                "--window-title=GlassIsland Android",
                            ]);
                            if dev.is_wifi {
                                // Low-latency Wi-Fi profile: 2 Mbps + 860p prevents TCP congestion on 2.4/5GHz Wi-Fi
                                c.args([
                                    "--max-size=860",
                                    "--video-bit-rate=2M",
                                    "--video-buffer=0",
                                    "--audio-bit-rate=64K",
                                ]);
                            } else {
                                c.args(["--max-size=1080", "--video-bit-rate=8M"]);
                            }
                            if screen_off {
                                c.arg("--turn-screen-off");
                            }
                            if !audio_enabled {
                                c.arg("--no-audio");
                            }
                            match c.spawn() {
                                Ok(child) => {
                                    platform::assign_child_to_job(&child);
                                    scrcpy_child = Some(child);
                                    sync_snapshot(
                                        &shared,
                                        true,
                                        false,
                                        service_enabled,
                                        &active_device,
                                        true,
                                        cached_battery,
                                        screen_off,
                                        audio_enabled,
                                        &saved_ip,
                                        None,
                                    );
                                }
                                Err(e) => {
                                    sync_snapshot(
                                        &shared,
                                        true,
                                        false,
                                        service_enabled,
                                        &active_device,
                                        false,
                                        cached_battery,
                                        screen_off,
                                        audio_enabled,
                                        &saved_ip,
                                        Some(format!("scrcpy failed: {}", e)),
                                    );
                                }
                            }
                        }
                    }
                }
                AndroidCommand::SwitchOrReconnectWifi => {
                    if let Some((_, ref adb_path)) = tools {
                        if let Some(ref dev) = active_device {
                            if dev.is_wifi {
                                if let Ok(mut g) = shared.lock() {
                                    g.is_busy = true;
                                    g.status_text = "Switching Android back to USB ADB...".to_string();
                                }
                                // Currently on Wi-Fi -> disconnect Wi-Fi ADB and switch back to USB
                                kill_child_clean(&mut scrcpy_child);
                                let _ = run_adb_capture(adb_path, &["disconnect", &dev.serial]);
                                let next_dev = run_adb_capture(adb_path, &["devices", "-l"])
                                    .and_then(|out| parse_adb_devices(&out));
                                active_device = next_dev;
                                last_poll = Instant::now();

                                if let Some(ref usb_dev) = active_device {
                                    if !usb_dev.is_wifi && !usb_dev.unauthorized {
                                        waiting_for_usb = false;
                                        sync_snapshot(
                                            &shared,
                                            true,
                                            false,
                                            service_enabled,
                                            &active_device,
                                            false,
                                            cached_battery,
                                            screen_off,
                                            audio_enabled,
                                            &saved_ip,
                                            Some(format!("Switched to USB · {}", usb_dev.model)),
                                        );
                                    } else {
                                        waiting_for_usb = true;
                                        sync_snapshot(
                                            &shared,
                                            true,
                                            false,
                                            service_enabled,
                                            &active_device,
                                            false,
                                            cached_battery,
                                            screen_off,
                                            audio_enabled,
                                            &saved_ip,
                                            Some("Waiting for USB cable... Plug in Android".to_string()),
                                        );
                                    }
                                } else {
                                    waiting_for_usb = true;
                                    cached_battery = -1;
                                    sync_snapshot(
                                        &shared,
                                        true,
                                        false,
                                        service_enabled,
                                        &active_device,
                                        false,
                                        cached_battery,
                                        screen_off,
                                        audio_enabled,
                                        &saved_ip,
                                        Some("Waiting for USB cable... Plug in Android".to_string()),
                                    );
                                }
                            } else if !dev.unauthorized {
                                waiting_for_usb = false;
                                sync_snapshot(
                                    &shared,
                                    true,
                                    false,
                                    service_enabled,
                                    &active_device,
                                    scrcpy_child.is_some(),
                                    cached_battery,
                                    screen_off,
                                    audio_enabled,
                                    &saved_ip,
                                    Some("Switching Android to Wi-Fi ADB...".to_string()),
                                );
                                if let Ok(mut g) = shared.lock() {
                                    g.is_busy = true;
                                }
                                // Prefer wlan0 interface address directly (avoids cellular ccmni/rmnet IPs)
                                let phone_ip = run_adb_capture(
                                    adb_path,
                                    &["-s", &dev.serial, "shell", "ip", "-f", "inet", "addr", "show", "wlan0"],
                                )
                                .and_then(|o| parse_wlan_addr_output(&o))
                                .or_else(|| {
                                    run_adb_capture(
                                        adb_path,
                                        &["-s", &dev.serial, "shell", "ip", "route"],
                                    )
                                    .and_then(|o| parse_phone_wlan_ip(&o))
                                });

                                if let Some(ip) = phone_ip {
                                    let _ = run_adb_capture(
                                        adb_path,
                                        &["-s", &dev.serial, "tcpip", "5555"],
                                    );
                                    std::thread::sleep(Duration::from_millis(1600));
                                    let target = format!("{}:5555", ip);
                                    let mut connected_ok = false;
                                    for _ in 0..3 {
                                        if let Some(out) = run_adb_capture(adb_path, &["connect", &target]) {
                                            let lower = out.to_lowercase();
                                            if lower.contains("connected to") || lower.contains("already connected") {
                                                connected_ok = true;
                                                break;
                                            }
                                        }
                                        std::thread::sleep(Duration::from_millis(800));
                                    }

                                    save_wifi_ip(&ip);
                                    saved_ip = ip.clone();
                                    last_poll = Instant::now() - Duration::from_secs(10);

                                    let msg = if connected_ok {
                                        format!("Wi-Fi ON ({}) — unplug USB anytime!", ip)
                                    } else {
                                        format!("Wi-Fi connect failed ({}) — check same Wi-Fi", ip)
                                    };
                                    sync_snapshot(
                                        &shared,
                                        true,
                                        false,
                                        service_enabled,
                                        &active_device,
                                        scrcpy_child.is_some(),
                                        cached_battery,
                                        screen_off,
                                        audio_enabled,
                                        &saved_ip,
                                        Some(msg),
                                    );
                                } else {
                                    sync_snapshot(
                                        &shared,
                                        true,
                                        false,
                                        service_enabled,
                                        &active_device,
                                        scrcpy_child.is_some(),
                                        cached_battery,
                                        screen_off,
                                        audio_enabled,
                                        &saved_ip,
                                        Some("Phone Wi-Fi IP not found (turn on Wi-Fi)".to_string()),
                                    );
                                }
                            }
                        } else if !saved_ip.is_empty() {
                            waiting_for_usb = false;
                            sync_snapshot(
                                &shared,
                                true,
                                false,
                                service_enabled,
                                &active_device,
                                false,
                                cached_battery,
                                screen_off,
                                audio_enabled,
                                &saved_ip,
                                Some(format!("Reconnecting {}:5555...", saved_ip)),
                            );
                            if let Ok(mut g) = shared.lock() {
                                g.is_busy = true;
                            }
                            let target = format!("{}:5555", saved_ip);
                            let _ = run_adb_capture(adb_path, &["connect", &target]);
                            last_poll = Instant::now() - Duration::from_secs(10);
                        }
                    }
                }
                AndroidCommand::ToggleScreenOff => {
                    screen_off = !screen_off;
                    sync_snapshot(
                        &shared,
                        tools.is_some(),
                        false,
                        service_enabled,
                        &active_device,
                        scrcpy_child.is_some(),
                        cached_battery,
                        screen_off,
                        audio_enabled,
                        &saved_ip,
                        None,
                    );
                }
                AndroidCommand::ToggleAudio => {
                    audio_enabled = !audio_enabled;
                    sync_snapshot(
                        &shared,
                        tools.is_some(),
                        false,
                        service_enabled,
                        &active_device,
                        scrcpy_child.is_some(),
                        cached_battery,
                        screen_off,
                        audio_enabled,
                        &saved_ip,
                        None,
                    );
                }
                AndroidCommand::SendKey(key) => {
                    if let (Some((_, ref adb_path)), Some(ref dev)) = (&tools, &active_device) {
                        if !dev.unauthorized {
                            let _ = run_adb_capture(
                                adb_path,
                                &[
                                    "-s",
                                    &dev.serial,
                                    "shell",
                                    "input",
                                    "keyevent",
                                    key.keyevent_code(),
                                ],
                            );
                        }
                    }
                }
                AndroidCommand::RefreshNow => {
                    tools = find_tools();
                    last_poll = Instant::now() - Duration::from_secs(10);
                }
                AndroidCommand::Shutdown => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices_usb_and_wifi() {
        let usb = "List of devices attached\nR5CT123456\tdevice product:dm1q model:SM_S911B device:dm1q\n";
        let dev = parse_adb_devices(usb).unwrap();
        assert_eq!(dev.serial, "R5CT123456");
        assert_eq!(dev.model, "SM S911B");
        assert!(!dev.is_wifi);
        assert!(!dev.unauthorized);

        let wifi = "List of devices attached\n192.168.1.42:5555\tdevice model:Pixel_8_Pro\n";
        let dev2 = parse_adb_devices(wifi).unwrap();
        assert_eq!(dev2.model, "Pixel 8 Pro");
        assert!(dev2.is_wifi);
    }

    #[test]
    fn parses_battery_and_wlan_ip() {
        let batt = "Current Battery Service state:\n  level: 84\n  scale: 100\n";
        assert_eq!(parse_battery_level(batt), Some(84));

        // Must ignore cellular ccmni2 10.x route and pick wlan0 192.168.1.95
        let route = "10.0.0.0/8 dev ccmni2 proto kernel scope link src 10.115.61.104\n\
                     192.168.1.0/24 dev wlan0 proto kernel scope link src 192.168.1.95\n";
        assert_eq!(parse_phone_wlan_ip(route).as_deref(), Some("192.168.1.95"));

        let addr = "36: wlan0: <BROADCAST,MULTICAST,UP,LOWER_UP>\n    inet 192.168.1.95/24 brd 192.168.1.255 scope global dynamic wlan0\n";
        assert_eq!(parse_wlan_addr_output(addr).as_deref(), Some("192.168.1.95"));
    }
}
