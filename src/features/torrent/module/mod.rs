//! Pure-Rust uTorrent-style BitTorrent & Multi-Thread Downloader engine powered by
//! portable `aria2c` (zero Slint imports, zero extra Cargo crates, 0% CPU when idle).

pub mod assoc;
pub mod bencode;
pub mod ipc;
pub mod rpc;

use std::collections::{HashMap, HashSet};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::core::platform;

const MAX_TORRENT_FILE_BYTES: u64 = 16 * 1024 * 1024; // 16 MB safety guard
const MIN_FREE_DISK_BYTES: u64 = 256 * 1024 * 1024; // 256 MB free headroom
const ARIA_IDLE_SHUTDOWN_SECS: u64 = 90;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Public reliable BitTorrent trackers bundled so Magnet links resolve metadata & peers fast.
const DEFAULT_BT_TRACKERS: &str = "udp://tracker.opentrackr.org:1337/announce,\
udp://open.stealth.si:80/announce,\
udp://tracker.torrent.eu.org:451/announce,\
udp://exodus.desync.com:6969/announce,\
udp://tracker.tiny-vps.com:6969/announce,\
udp://explodie.org:6969/announce,\
https://tracker.tamersunion.org:443/announce";

#[derive(Debug, Clone)]
pub enum TorrentCommand {
    InstallTools,
    /// Inspect a `.torrent` file (instant Bencode preview) or `magnet:?` (fetch metadata) or HTTP URL.
    InspectInput(String),
    /// Same as `InspectInput`, opening Subview 1 inside Dynamic Island instead of TorrentManagerWindow.
    InspectInputInIsland(String),
    /// Toggle a checkbox in the Add/Inspect modal (0-based row index in `pending_files`).
    TogglePendingFile(usize),
    SelectAllPendingFiles(bool),
    SetPendingSaveDir(String),
    /// Confirm the Add/Inspect modal and start downloading only the selected files!
    ConfirmPendingAdd,
    /// Skip waiting for Magnet metadata and immediately download all files.
    QuickStartPending,
    CancelPendingAdd,

    /// Bandwidth & Storage settings (dsv08_1c Subview 2)
    SetDownloadLimitKbps(u32),
    SetUploadLimitKbps(u32),
    SetDefaultSaveDir(String),
    SetAutoStopSeed(bool),

    /// Main manager list commands
    SetFilter(i32), // 0=All, 1=Active, 2=Paused, 3=Done
    SelectTaskByGid(String),
    SelectPrev,
    SelectNext,
    TogglePauseSelected,
    TogglePauseByGid(String),
    StopSeedingByGid(String),
    RetryTaskByGid(String),
    TogglePauseAll,
    RemoveSelected,
    RemoveByGid(String),
    ToggleActiveFile(usize), // 1-based aria2 file index on currently selected torrent

    /// HKCU zero-Admin browser `magnet:` & `.torrent` association
    ToggleBrowserLink,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentTaskSnapshot {
    pub gid: String,
    pub name: String,
    pub status: String, // "active" | "seeding" | "paused" | "waiting" | "complete" | "error"
    pub is_seeding: bool,
    pub share_ratio: f32,
    pub progress: f32,
    pub pct_text: String,
    pub speed_text: String,
    pub up_speed_text: String,
    pub size_text: String,
    pub total_size_only: String,
    pub peers_text: String,
    pub eta_text: String,
    pub info_hash: String,
    pub save_dir: String,
    pub file_path: String,
    pub error_title: String,
    pub error_detail: String,
    pub error_badge: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentFileSnapshot {
    pub index: usize, // 1-based aria2 index
    pub path: String,
    pub size_text: String,
    pub pct_text: String,
    pub progress: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingAddSnapshot {
    pub active: bool,
    pub is_loading_meta: bool,
    pub is_magnet: bool,
    pub raw_uri: String,
    pub meta_peers: u32,
    pub name: String,
    pub info_hash: String,
    pub total_size_text: String,
    pub selected_size_text: String,
    pub save_dir: String,
    pub tracker_info: String,
    pub files: Vec<TorrentFileSnapshot>,
}

impl Default for PendingAddSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            is_loading_meta: false,
            is_magnet: false,
            raw_uri: String::new(),
            meta_peers: 0,
            name: String::new(),
            info_hash: String::new(),
            total_size_text: "0 B".to_string(),
            selected_size_text: "0 B".to_string(),
            save_dir: String::new(),
            tracker_info: String::new(),
            files: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentSnapshot {
    pub tools_installed: bool,
    pub is_installing: bool,
    pub engine_running: bool,
    pub browser_linked: bool,
    pub filter_mode: i32, // 0=All, 1=Active, 2=Paused, 3=Done
    pub active_count: usize,
    pub seed_count: usize,
    pub aggregate_active_pct: u32,
    pub total_count: usize,
    pub selected_index: usize,
    pub selected_gid: String,
    pub total_dl_speed_text: String,
    pub total_ul_speed_text: String,
    pub status_text: String,
    pub open_manager_seq: u64,
    pub open_add_subview_seq: u64,

    // Bandwidth & Storage settings (dsv08_1c Subview 2)
    pub dl_limit_kbps: u32,
    pub ul_limit_kbps: u32,
    pub auto_stop_seed: bool,
    pub default_save_dir: String,
    pub bt_port: u16,

    // Summary of currently selected task (used by compact DYI mini-HUD)
    pub has_task: bool,
    pub task_name: String,
    pub task_status: String,
    pub task_is_seeding: bool,
    pub task_share_ratio: f32,
    pub task_progress: f32,
    pub task_speed_text: String,
    pub task_size_text: String,
    pub task_total_size_only: String,
    pub task_peers_text: String,
    pub task_eta_text: String,
    pub task_path: String,
    pub task_save_dir: String,
    pub task_info_hash: String,
    pub task_up_speed_text: String,
    pub task_error_title: String,
    pub task_error_detail: String,
    pub task_error_badge: String,

    // Full manager lists
    pub tasks: Vec<TorrentTaskSnapshot>,
    pub island_tasks: Vec<TorrentTaskSnapshot>,
    pub selected_files: Vec<TorrentFileSnapshot>,
    pub pending_add: PendingAddSnapshot,
}

impl Default for TorrentSnapshot {
    fn default() -> Self {
        Self {
            tools_installed: false,
            is_installing: false,
            engine_running: false,
            browser_linked: false,
            filter_mode: 0,
            active_count: 0,
            seed_count: 0,
            aggregate_active_pct: 0,
            total_count: 0,
            selected_index: 0,
            selected_gid: String::new(),
            total_dl_speed_text: "0 B/s".to_string(),
            total_ul_speed_text: "0 B/s".to_string(),
            status_text: "Dán link Magnet hoặc kéo thả tệp .torrent".to_string(),
            open_manager_seq: 0,
            open_add_subview_seq: 0,
            dl_limit_kbps: 0,
            ul_limit_kbps: 5120,
            auto_stop_seed: true,
            default_save_dir: load_last_save_dir(),
            bt_port: 6881,
            has_task: false,
            task_name: String::new(),
            task_status: String::new(),
            task_is_seeding: false,
            task_share_ratio: 0.0,
            task_progress: 0.0,
            task_speed_text: "0 B/s".to_string(),
            task_size_text: "0 B".to_string(),
            task_total_size_only: "0 B".to_string(),
            task_peers_text: String::new(),
            task_eta_text: "--".to_string(),
            task_path: String::new(),
            task_save_dir: String::new(),
            task_info_hash: String::new(),
            task_up_speed_text: "0 B/s".to_string(),
            task_error_title: String::new(),
            task_error_detail: String::new(),
            task_error_badge: String::new(),
            tasks: Vec::new(),
            island_tasks: Vec::new(),
            selected_files: Vec::new(),
            pending_add: PendingAddSnapshot::default(),
        }
    }
}

pub struct TorrentController {
    latest: Arc<Mutex<TorrentSnapshot>>,
    revision: Arc<AtomicU64>,
    tx: Sender<TorrentCommand>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl TorrentController {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(TorrentSnapshot::default()));
        let revision = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::channel::<TorrentCommand>();
        let shared = latest.clone();
        let rev = revision.clone();

        let handle = std::thread::Builder::new()
            .name("dyi-torrent".into())
            .spawn(move || {
                run_torrent_worker(shared, rev, rx);
            })
            .ok();

        Self {
            latest,
            revision,
            tx,
            worker: Mutex::new(handle),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> TorrentSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: TorrentCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(TorrentCommand::Shutdown);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }

    pub fn downloads_dir() -> PathBuf {
        let base = std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        let dir = base.join("Downloads").join("GlassIsland");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
}

fn last_save_dir_file() -> PathBuf {
    tools_dir().join("last_save_dir.txt")
}

fn load_last_save_dir() -> String {
    if let Ok(s) = std::fs::read_to_string(last_save_dir_file()) {
        let trimmed = s.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
            return trimmed.to_string();
        }
    }
    TorrentController::downloads_dir()
        .to_string_lossy()
        .into_owned()
}

fn save_last_save_dir(dir: &str) {
    if !dir.trim().is_empty() {
        let _ = std::fs::write(last_save_dir_file(), dir.trim());
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_speed(bps: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bps as f64;
    if b >= MB {
        format!("{:.1} MB/s", b / MB)
    } else if b >= KB {
        format!("{:.0} KB/s", b / KB)
    } else {
        format!("{} B/s", bps)
    }
}

pub fn format_eta(remaining_bytes: u64, bps: u64) -> String {
    if bps == 0 || remaining_bytes == 0 {
        return "--".to_string();
    }
    let sec = remaining_bytes / bps;
    if sec >= 3600 {
        format!("{}h {:02}m", sec / 3600, (sec % 3600) / 60)
    } else if sec >= 60 {
        format!("{}m {:02}s", sec / 60, sec % 60)
    } else {
        format!("{}s", sec.max(1))
    }
}

pub fn format_limit_kbps(kbps: u32) -> String {
    if kbps == 0 {
        "Không giới hạn".to_string()
    } else if kbps >= 1024 {
        format!("{:.1} MB/s", kbps as f64 / 1024.0)
    } else {
        format!("{} KB/s", kbps)
    }
}

fn tools_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab").join("tools").join("aria2");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn find_aria2c() -> Option<PathBuf> {
    let local = tools_dir().join("aria2c.exe");
    if local.is_file() {
        return Some(local);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("aria2c.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn hidden_cmd(program: &Path) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(windows)]
fn install_aria2_windows(
    shared: &Arc<Mutex<TorrentSnapshot>>,
    rev: &Arc<AtomicU64>,
) -> Result<(), String> {
    let dest = tools_dir();
    let _ = std::fs::create_dir_all(&dest);

    if let Ok(mut g) = shared.lock() {
        g.is_installing = true;
        g.status_text = "Downloading aria2c (~2.3 MB)...".to_string();
    }
    rev.fetch_add(1, Ordering::Release);

    let dest_str = dest.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
         $zip=Join-Path $env:TEMP 'glassisland_aria2.zip'; \
         $tmp=Join-Path $env:TEMP 'glassisland_aria2_extract'; \
         try {{ \
           if(Test-Path $zip){{ Remove-Item -Force $zip -ErrorAction SilentlyContinue }}; \
           curl.exe -L --fail --silent --show-error -o $zip 'https://github.com/aria2/aria2/releases/download/release-1.37.0/aria2-1.37.0-win-64bit-build1.zip'; \
           if(Test-Path $tmp){{ Remove-Item -Recurse -Force $tmp }}; \
           New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
           tar.exe -xf $zip -C $tmp; \
           $exe=Get-ChildItem -Path $tmp -Recurse -Filter 'aria2c.exe' | Select-Object -First 1; \
           if(-not $exe){{ throw 'aria2c.exe not found in archive' }}; \
           New-Item -ItemType Directory -Force -Path '{dest}' | Out-Null; \
           Copy-Item -Path $exe.FullName -Destination (Join-Path '{dest}' 'aria2c.exe') -Force; \
         }} finally {{ \
           Remove-Item -Force $zip -ErrorAction SilentlyContinue; \
           Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue; \
         }}",
        dest = dest_str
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

    if status.success() && find_aria2c().is_some() {
        Ok(())
    } else {
        Err("Failed to install aria2c (check internet)".to_string())
    }
}

#[cfg(not(windows))]
fn install_aria2_windows(
    _shared: &Arc<Mutex<TorrentSnapshot>>,
    _rev: &Arc<AtomicU64>,
) -> Result<(), String> {
    Err("1-click installer is Windows-only; install aria2 via package manager".to_string())
}

struct AriaDaemon {
    child: Child,
    port: u16,
    secret: String,
}

#[derive(Clone)]
struct DaemonPrefs {
    dl_limit_kbps: u32,
    ul_limit_kbps: u32,
    auto_stop_seed: bool,
    save_dir: String,
    bt_port: u16,
}

impl AriaDaemon {
    fn start(aria2_exe: &Path, prefs: &DaemonPrefs) -> Result<Self, String> {
        let port = pick_free_rpc_port().ok_or_else(|| "Không tìm thấy cổng RPC trống".to_string())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(42);
        let secret = format!("gi{:016x}", now ^ ((std::process::id() as u64) << 32));
        let dht_file = tools_dir().join("dht.dat");
        let dl_lim = if prefs.dl_limit_kbps == 0 {
            "0".to_string()
        } else {
            format!("{}K", prefs.dl_limit_kbps)
        };
        let ul_lim = if prefs.ul_limit_kbps == 0 {
            "0".to_string()
        } else {
            format!("{}K", prefs.ul_limit_kbps)
        };
        let seed_ratio = if prefs.auto_stop_seed { "1.0" } else { "0.0" };

        let mut c = hidden_cmd(aria2_exe);
        c.args([
            "--enable-rpc=true",
            "--rpc-listen-all=false",
            &format!("--rpc-listen-port={}", port),
            &format!("--rpc-secret={}", secret),
            "--enable-dht=true",
            "--enable-dht6=false",
            "--dht-entry-point=router.bittorrent.com:6881",
            &format!("--listen-port={}", prefs.bt_port),
            &format!("--dht-listen-port={}", prefs.bt_port),
            &format!("--dht-file-path={}", dht_file.to_string_lossy()),
            "--bt-enable-lpd=true",
            "--enable-peer-exchange=true",
            "--bt-save-metadata=false",
            "--rpc-save-upload-metadata=false",
            "--follow-torrent=true",
            &format!("--seed-ratio={}", seed_ratio),
            &format!("--max-overall-download-limit={}", dl_lim),
            &format!("--max-overall-upload-limit={}", ul_lim),
            "--bt-max-peers=50",
            "--disk-cache=8M",
            "--max-download-result=32",
            &format!("--bt-tracker={}", DEFAULT_BT_TRACKERS),
            "--max-connection-per-server=16",
            "--split=16",
            "--min-split-size=1M",
            "--continue=true",
            "--auto-file-renaming=true",
            "--file-allocation=none",
            "--console-log-level=error",
            &format!("--dir={}", prefs.save_dir),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let mut child = c
            .spawn()
            .map_err(|e| format!("Không thể khởi chạy aria2c: {}", e))?;
        platform::assign_child_to_job(&child);

        for _ in 0..25 {
            if let Ok(Some(_)) = child.try_wait() {
                return Err("aria2c thoát đột ngột khi khởi động".to_string());
            }
            if rpc::rpc_call(port, &secret, "getVersion", "").is_ok() {
                return Ok(Self {
                    child,
                    port,
                    secret,
                });
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        let _ = child.kill();
        let _ = child.wait();
        Err("Quá thời gian chờ kết nối aria2c RPC".to_string())
    }

    fn apply_global_limits(&self, prefs: &DaemonPrefs) {
        let dl = if prefs.dl_limit_kbps == 0 {
            "0".to_string()
        } else {
            format!("{}K", prefs.dl_limit_kbps)
        };
        let ul = if prefs.ul_limit_kbps == 0 {
            "0".to_string()
        } else {
            format!("{}K", prefs.ul_limit_kbps)
        };
        let params = format!(
            r#"{{"max-overall-download-limit":"{}","max-overall-upload-limit":"{}","dir":"{}"}}"#,
            dl,
            ul,
            rpc::escape_json_str(&prefs.save_dir)
        );
        let _ = rpc::rpc_call(self.port, &self.secret, "changeGlobalOption", &params);
    }

    fn shutdown(mut self) {
        let _ = rpc::rpc_call(self.port, &self.secret, "shutdown", "");
        for _ in 0..15 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Clone)]
enum RetrySource {
    Uri { uri: String, save_dir: String },
    TorrentBytes { raw_bytes: Vec<u8>, save_dir: String, select_spec: String },
}

fn pick_free_rpc_port() -> Option<u16> {
    (16800..=16840).find(|&port| TcpListener::bind(("127.0.0.1", port)).is_ok())
}

enum PendingSource {
    TorrentBytes {
        raw_bytes: Vec<u8>,
    },
    Magnet {
        meta_gid: String,
        paused_gid: Option<String>,
        quick_start: bool,
    },
}

struct PendingAddState {
    source: PendingSource,
    raw_uri: String,
    meta_peers: u32,
    name: String,
    info_hash: String,
    total_bytes: u64,
    save_dir: String,
    tracker_info: String,
    files: Vec<bencode::TorrentMetaFile>,
}

impl PendingAddState {
    fn to_snapshot(&self) -> PendingAddSnapshot {
        let (is_loading_meta, is_magnet) = match &self.source {
            PendingSource::TorrentBytes { .. } => (false, false),
            PendingSource::Magnet { paused_gid, .. } => (paused_gid.is_none(), true),
        };
        let selected_bytes: u64 = self
            .files
            .iter()
            .filter(|f| f.selected)
            .map(|f| f.size_bytes)
            .sum();
        let files = self
            .files
            .iter()
            .map(|f| TorrentFileSnapshot {
                index: f.index,
                path: f.path.clone(),
                size_text: format_bytes(f.size_bytes),
                pct_text: "0%".to_string(),
                progress: 0.0,
                selected: f.selected,
            })
            .collect();
        PendingAddSnapshot {
            active: true,
            is_loading_meta,
            is_magnet,
            raw_uri: self.raw_uri.clone(),
            meta_peers: self.meta_peers,
            name: self.name.clone(),
            info_hash: self.info_hash.clone(),
            total_size_text: if self.total_bytes > 0 {
                format_bytes(self.total_bytes)
            } else {
                "Đang tải...".to_string()
            },
            selected_size_text: if self.files.is_empty() {
                "0 B".to_string()
            } else {
                format_bytes(selected_bytes)
            },
            save_dir: self.save_dir.clone(),
            tracker_info: self.tracker_info.clone(),
            files,
        }
    }
}

fn ensure_daemon<'a>(
    aria2_exe: &Option<PathBuf>,
    daemon: &'a mut Option<AriaDaemon>,
    prefs: &DaemonPrefs,
    shared: &Arc<Mutex<TorrentSnapshot>>,
    rev: &Arc<AtomicU64>,
) -> Result<&'a AriaDaemon, String> {
    if let Some(ref mut d) = daemon {
        if matches!(d.child.try_wait(), Ok(Some(_))) {
            *daemon = None;
        }
    }
    if daemon.is_none() {
        let Some(ref exe) = aria2_exe else {
            return Err("Hãy cài aria2c trước (1-click trong tab Torrent)".to_string());
        };
        set_status(shared, rev, "Đang khởi động động cơ BitTorrent...");
        *daemon = Some(AriaDaemon::start(exe, prefs)?);
    }
    Ok(daemon.as_ref().expect("daemon initialized"))
}

fn poll_all_tasks(daemon: &AriaDaemon, hidden_gids: &[&str]) -> Vec<rpc::AriaTask> {
    let mut all = Vec::new();
    let active_params = rpc::ARIA_TASK_KEYS_JSON;
    let waiting_params = format!("0,32,{}", rpc::ARIA_TASK_KEYS_JSON);
    let stopped_params = format!("0,24,{}", rpc::ARIA_TASK_KEYS_JSON);

    if let Ok(resp) = rpc::rpc_call(daemon.port, &daemon.secret, "tellActive", active_params) {
        for t in rpc::parse_aria_task_list(&resp) {
            if !hidden_gids.contains(&t.gid.as_str()) {
                all.push(t);
            }
        }
    }
    if let Ok(resp) = rpc::rpc_call(daemon.port, &daemon.secret, "tellWaiting", &waiting_params) {
        for t in rpc::parse_aria_task_list(&resp) {
            if !hidden_gids.contains(&t.gid.as_str()) {
                all.push(t);
            }
        }
    }
    if let Ok(resp) = rpc::rpc_call(daemon.port, &daemon.secret, "tellStopped", &stopped_params) {
        for t in rpc::parse_aria_task_list(&resp) {
            if !t.is_metadata_stub
                && t.status != "removed"
                && !hidden_gids.contains(&t.gid.as_str())
            {
                all.push(t);
            }
        }
    }
    all
}

fn build_select_file_spec(files: &[(usize, bool)]) -> String {
    let mut selected: Vec<String> = files
        .iter()
        .filter(|(_, sel)| *sel)
        .map(|(idx, _)| idx.to_string())
        .collect();
    if selected.is_empty() {
        if let Some((first_idx, _)) = files.first() {
            selected.push(first_idx.to_string());
        }
    }
    selected.join(",")
}

fn run_torrent_worker(
    shared: Arc<Mutex<TorrentSnapshot>>,
    rev: Arc<AtomicU64>,
    rx: Receiver<TorrentCommand>,
) {
    let mut aria2_exe = find_aria2c();
    let mut daemon: Option<AriaDaemon> = None;
    let mut tasks: Vec<rpc::AriaTask> = Vec::new();
    let mut selected_gid = String::new();
    let mut filter_mode: i32 = 0;
    let mut pending: Option<PendingAddState> = None;
    let mut prefs = DaemonPrefs {
        dl_limit_kbps: 0,
        ul_limit_kbps: 5120,
        auto_stop_seed: true,
        save_dir: load_last_save_dir(),
        bt_port: 6881,
    };
    let mut task_sources: HashMap<String, RetrySource> = HashMap::new();
    let mut stopped_seed_gids: HashSet<String> = HashSet::new();
    let mut browser_linked = assoc::is_browser_linked();
    let mut idle_since: Option<Instant> = None;

    if let Ok(mut g) = shared.lock() {
        g.tools_installed = aria2_exe.is_some();
        g.browser_linked = browser_linked;
        g.dl_limit_kbps = prefs.dl_limit_kbps;
        g.ul_limit_kbps = prefs.ul_limit_kbps;
        g.auto_stop_seed = prefs.auto_stop_seed;
        g.default_save_dir = prefs.save_dir.clone();
        g.bt_port = prefs.bt_port;
        g.status_text = if aria2_exe.is_some() {
            "Kéo thả file .torrent hoặc dán link Magnet".to_string()
        } else {
            "Nhấn Cài aria2c (~2.3 MB) để tải BitTorrent tốc độ cao".to_string()
        };
    }
    rev.fetch_add(1, Ordering::Release);

    loop {
        // 1. Poll Magnet metadata staging if waiting for peers to return file list
        if let (Some(ref d), Some(ref mut p)) = (&daemon, &mut pending) {
            if let PendingSource::Magnet {
                ref meta_gid,
                ref mut paused_gid,
                quick_start,
            } = p.source
            {
                if paused_gid.is_none() {
                    let param = format!(r#""{}""#, rpc::escape_json_str(meta_gid));
                    if let Ok(resp) = rpc::rpc_call(d.port, &d.secret, "tellStatus", &param) {
                        if let Some(meta_task) = rpc::parse_aria_single_task(&resp) {
                            p.meta_peers = meta_task.peers;
                            if let Some(child_gid) = meta_task.followed_by {
                                let c_param = format!(r#""{}""#, rpc::escape_json_str(&child_gid));
                                if let Ok(c_resp) =
                                    rpc::rpc_call(d.port, &d.secret, "tellStatus", &c_param)
                                {
                                    if let Some(real_task) = rpc::parse_aria_single_task(&c_resp) {
                                        p.name = real_task.name;
                                        p.info_hash = real_task.info_hash;
                                        p.total_bytes = real_task.total_bytes;
                                        let aria_files = if !real_task.files.is_empty() {
                                            real_task.files
                                        } else {
                                            rpc::rpc_call(d.port, &d.secret, "getFiles", &c_param)
                                                .map(|fr| {
                                                    rpc::parse_aria_files_response(
                                                        &fr,
                                                        &real_task.save_dir,
                                                    )
                                                })
                                                .unwrap_or_default()
                                        };
                                        p.files = aria_files
                                            .into_iter()
                                            .map(|f| bencode::TorrentMetaFile {
                                                index: f.index,
                                                path: f.path,
                                                size_bytes: f.size_bytes,
                                                selected: true,
                                            })
                                            .collect();
                                        p.tracker_info =
                                            format!("{} tệp · Magnet", p.files.len());
                                        *paused_gid = Some(child_gid.clone());

                                        if !p.raw_uri.is_empty() {
                                            task_sources.insert(
                                                child_gid.clone(),
                                                RetrySource::Uri {
                                                    uri: p.raw_uri.clone(),
                                                    save_dir: p.save_dir.clone(),
                                                },
                                            );
                                        }

                                        if quick_start {
                                            let _ = rpc::rpc_call(
                                                d.port,
                                                &d.secret,
                                                "unpause",
                                                &c_param,
                                            );
                                            selected_gid = child_gid;
                                            pending = None;
                                        }
                                    }
                                }
                            } else if meta_task.status == "error" {
                                set_status(
                                    &shared,
                                    &rev,
                                    &format!(
                                        "Lỗi lấy metadata: {}",
                                        if meta_task.error_message.is_empty() {
                                            "không tìm thấy peers"
                                        } else {
                                            &meta_task.error_message
                                        }
                                    ),
                                );
                                pending = None;
                            }
                        }
                    }
                }
            }
        }

        // 2. Poll active/waiting/stopped tasks (hiding any pending staged magnet GIDs)
        if let Some(ref d) = daemon {
            let mut hidden: Vec<&str> = Vec::new();
            if let Some(ref p) = pending {
                if let PendingSource::Magnet {
                    ref meta_gid,
                    ref paused_gid,
                    ..
                } = p.source
                {
                    hidden.push(meta_gid.as_str());
                    if let Some(ref pg) = paused_gid {
                        hidden.push(pg.as_str());
                    }
                }
            }
            tasks = poll_all_tasks(d, &hidden);
        }

        // 3. Auto-shutdown aria2c after 90s idle (no pending modal, no active/paused downloads)
        let has_unfinished = pending.is_some()
            || tasks
                .iter()
                .any(|t| !t.is_finished() && !stopped_seed_gids.contains(&t.gid));
        if daemon.is_some() && !has_unfinished {
            let started = idle_since.get_or_insert_with(Instant::now);
            if started.elapsed() >= Duration::from_secs(ARIA_IDLE_SHUTDOWN_SECS) {
                if let Some(d) = daemon.take() {
                    d.shutdown();
                }
                idle_since = None;
                set_status(
                    &shared,
                    &rev,
                    "Động cơ tạm ngủ (0 MB RAM) — thả .torrent hoặc dán Magnet để chạy",
                );
            }
        } else {
            idle_since = None;
        }

        publish_snapshot(
            &shared,
            &rev,
            &tasks,
            &stopped_seed_gids,
            &mut selected_gid,
            filter_mode,
            daemon.is_some(),
            browser_linked,
            &prefs,
            pending.as_ref(),
        );

        // 4. Adaptive wait: 0 wakeups/sec when completely idle; 500ms when downloading; 2.5s when paused/done
        let cmd_res = if daemon.is_none() && pending.is_none() {
            rx.recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else if pending.is_some() || tasks.iter().any(|t| t.is_active()) {
            rx.recv_timeout(Duration::from_millis(500))
        } else {
            rx.recv_timeout(Duration::from_millis(2500))
        };

        match cmd_res {
            Ok(TorrentCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(d) = daemon.take() {
                    d.shutdown();
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(cmd) => match cmd {
                TorrentCommand::InstallTools => {
                    if aria2_exe.is_some() {
                        continue;
                    }
                    match install_aria2_windows(&shared, &rev) {
                        Ok(()) => {
                            aria2_exe = find_aria2c();
                            if let Ok(mut g) = shared.lock() {
                                g.tools_installed = aria2_exe.is_some();
                                g.is_installing = false;
                                g.status_text =
                                    "Đã cài aria2c! Thả tệp .torrent hoặc dán link Magnet".to_string();
                            }
                            rev.fetch_add(1, Ordering::Release);
                        }
                        Err(e) => {
                            if let Ok(mut g) = shared.lock() {
                                g.is_installing = false;
                                g.status_text = e;
                            }
                            rev.fetch_add(1, Ordering::Release);
                        }
                    }
                }
                TorrentCommand::InspectInput(ref raw)
                | TorrentCommand::InspectInputInIsland(ref raw) => {
                    let in_island = matches!(cmd, TorrentCommand::InspectInputInIsland(_));
                    let input = raw.trim().trim_matches('"');
                    if input.is_empty() {
                        set_status(
                            &shared,
                            &rev,
                            "Clipboard trống — hãy sao chép link Magnet hoặc URL trước",
                        );
                        continue;
                    }
                    cleanup_pending_magnet(&daemon, &mut pending);

                    if input.to_ascii_lowercase().ends_with(".torrent") && Path::new(input).is_file()
                    {
                        let file_len = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
                        if file_len > MAX_TORRENT_FILE_BYTES {
                            set_status(
                                &shared,
                                &rev,
                                "Tệp .torrent vượt quá giới hạn an toàn 16 MB",
                            );
                            continue;
                        }
                        match std::fs::read(input).and_then(|b| {
                            bencode::parse_torrent_bytes(&b)
                                .map(|m| (b, m))
                                .map_err(std::io::Error::other)
                        }) {
                            Ok((raw_bytes, meta)) => {
                                let tracker_info = format!(
                                    "{} tệp · {} trackers{}",
                                    meta.files.len(),
                                    meta.tracker_count,
                                    if meta.piece_length > 0 {
                                        format!(" · {} pieces", format_bytes(meta.piece_length))
                                    } else {
                                        String::new()
                                    }
                                );
                                pending = Some(PendingAddState {
                                    source: PendingSource::TorrentBytes { raw_bytes },
                                    raw_uri: input.to_string(),
                                    meta_peers: 0,
                                    name: meta.name,
                                    info_hash: meta.info_hash,
                                    total_bytes: meta.total_bytes,
                                    save_dir: prefs.save_dir.clone(),
                                    tracker_info,
                                    files: meta.files,
                                });
                                if in_island {
                                    bump_open_add_subview(&shared, &rev);
                                } else {
                                    bump_open_manager(&shared, &rev);
                                }
                            }
                            Err(e) => {
                                set_status(&shared, &rev, &format!("Tệp .torrent không hợp lệ: {}", e));
                            }
                        }
                    } else if input.starts_with("magnet:?") {
                        match ensure_daemon(&aria2_exe, &mut daemon, &prefs, &shared, &rev) {
                            Ok(d) => {
                                let opts = format!(
                                    r#"["{}"],{{"pause-metadata":"true","dir":"{}"}}"#,
                                    rpc::escape_json_str(input),
                                    rpc::escape_json_str(&prefs.save_dir)
                                );
                                match rpc::rpc_call(d.port, &d.secret, "addUri", &opts) {
                                    Ok(resp) => {
                                        if let Some(meta_gid) = rpc::parse_aria_result_string(&resp)
                                        {
                                            let dn = rpc::extract_magnet_dn(input).unwrap_or_else(
                                                || "Đang lấy thông tin Magnet...".to_string(),
                                            );
                                            pending = Some(PendingAddState {
                                                source: PendingSource::Magnet {
                                                    meta_gid,
                                                    paused_gid: None,
                                                    quick_start: false,
                                                },
                                                raw_uri: input.to_string(),
                                                meta_peers: 0,
                                                name: dn,
                                                info_hash: extract_magnet_btih(input)
                                                    .unwrap_or_default(),
                                                total_bytes: 0,
                                                save_dir: prefs.save_dir.clone(),
                                                tracker_info: "Đang tải metadata từ DHT & Tracker..."
                                                    .to_string(),
                                                files: Vec::new(),
                                            });
                                            if in_island {
                                                bump_open_add_subview(&shared, &rev);
                                            } else {
                                                bump_open_manager(&shared, &rev);
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        set_status(&shared, &rev, &format!("Lỗi Magnet: {}", e))
                                    }
                                }
                            }
                            Err(e) => {
                                set_status(&shared, &rev, &e);
                            }
                        }
                    } else if input.starts_with("http://")
                        || input.starts_with("https://")
                        || input.starts_with("ftp://")
                    {
                        if let Some(free) =
                            platform::available_disk_space_bytes(Path::new(&prefs.save_dir))
                        {
                            if free < MIN_FREE_DISK_BYTES {
                                set_status(
                                    &shared,
                                    &rev,
                                    "Không đủ dung lượng ổ đĩa (<256 MB trống)",
                                );
                                continue;
                            }
                        }
                        match ensure_daemon(&aria2_exe, &mut daemon, &prefs, &shared, &rev) {
                            Ok(d) => {
                                let params = format!(
                                    r#"["{}"],{{"dir":"{}"}}"#,
                                    rpc::escape_json_str(input),
                                    rpc::escape_json_str(&prefs.save_dir)
                                );
                                match rpc::rpc_call(d.port, &d.secret, "addUri", &params) {
                                    Ok(resp) => {
                                        if let Some(gid) = rpc::parse_aria_result_string(&resp) {
                                            task_sources.insert(
                                                gid.clone(),
                                                RetrySource::Uri {
                                                    uri: input.to_string(),
                                                    save_dir: prefs.save_dir.clone(),
                                                },
                                            );
                                            selected_gid = gid;
                                        }
                                        set_status(
                                            &shared,
                                            &rev,
                                            "Đã bắt đầu tải đa luồng 16x",
                                        );
                                    }
                                    Err(e) => {
                                        set_status(&shared, &rev, &format!("Lỗi thêm URL: {}", e))
                                    }
                                }
                            }
                            Err(e) => set_status(&shared, &rev, &e),
                        }
                    } else {
                        set_status(
                            &shared,
                            &rev,
                            "Hãy chọn tệp .torrent hoặc dán liên kết magnet:? / https://",
                        );
                    }
                }
                TorrentCommand::TogglePendingFile(idx) => {
                    if let Some(ref mut p) = pending {
                        if let Some(f) = p.files.get_mut(idx) {
                            f.selected = !f.selected;
                        }
                    }
                }
                TorrentCommand::SelectAllPendingFiles(val) => {
                    if let Some(ref mut p) = pending {
                        for f in &mut p.files {
                            f.selected = val;
                        }
                    }
                }
                TorrentCommand::SetPendingSaveDir(dir) => {
                    let trimmed = dir.trim();
                    if !trimmed.is_empty() {
                        prefs.save_dir = trimmed.to_string();
                        save_last_save_dir(&prefs.save_dir);
                        if let Some(ref mut p) = pending {
                            p.save_dir = prefs.save_dir.clone();
                        }
                        if let Some(ref d) = daemon {
                            d.apply_global_limits(&prefs);
                        }
                    }
                }
                TorrentCommand::SetDownloadLimitKbps(kbps) => {
                    prefs.dl_limit_kbps = kbps;
                    if let Some(ref d) = daemon {
                        d.apply_global_limits(&prefs);
                    }
                }
                TorrentCommand::SetUploadLimitKbps(kbps) => {
                    prefs.ul_limit_kbps = kbps;
                    if let Some(ref d) = daemon {
                        d.apply_global_limits(&prefs);
                    }
                }
                TorrentCommand::SetDefaultSaveDir(dir) => {
                    let trimmed = dir.trim();
                    if !trimmed.is_empty() {
                        prefs.save_dir = trimmed.to_string();
                        save_last_save_dir(&prefs.save_dir);
                        if let Some(ref d) = daemon {
                            d.apply_global_limits(&prefs);
                        }
                    }
                }
                TorrentCommand::SetAutoStopSeed(val) => {
                    prefs.auto_stop_seed = val;
                }
                TorrentCommand::QuickStartPending => {
                    if let Some(ref mut p) = pending {
                        if let PendingSource::Magnet {
                            ref paused_gid,
                            ref mut quick_start,
                            ..
                        } = p.source
                        {
                            if let (Some(ref d), Some(ref pg)) = (&daemon, paused_gid) {
                                let param = format!(r#""{}""#, rpc::escape_json_str(pg));
                                let _ = rpc::rpc_call(d.port, &d.secret, "unpause", &param);
                                selected_gid = pg.clone();
                                pending = None;
                            } else {
                                *quick_start = true;
                                p.tracker_info =
                                    "Tải ngay — sẽ tự bắt đầu khi metadata hoàn tất..."
                                        .to_string();
                            }
                        }
                    }
                }
                TorrentCommand::ConfirmPendingAdd => {
                    let Some(p) = pending.take() else {
                        continue;
                    };
                    let _ = std::fs::create_dir_all(&p.save_dir);
                    let selected_bytes: u64 = p
                        .files
                        .iter()
                        .filter(|f| f.selected)
                        .map(|f| f.size_bytes)
                        .sum();
                    if let Some(free) = platform::available_disk_space_bytes(Path::new(&p.save_dir))
                    {
                        let needed = selected_bytes.saturating_add(MIN_FREE_DISK_BYTES);
                        if free < needed && free < MIN_FREE_DISK_BYTES.max(selected_bytes) {
                            set_status(
                                &shared,
                                &rev,
                                &format!(
                                    "Không đủ dung lượng (trống {}, cần {})",
                                    format_bytes(free),
                                    format_bytes(selected_bytes)
                                ),
                            );
                            pending = Some(p);
                            continue;
                        }
                    }
                    save_last_save_dir(&p.save_dir);
                    let pairs: Vec<(usize, bool)> =
                        p.files.iter().map(|f| (f.index, f.selected)).collect();
                    let select_spec = build_select_file_spec(&pairs);

                    match p.source {
                        PendingSource::TorrentBytes { raw_bytes } => {
                            match ensure_daemon(&aria2_exe, &mut daemon, &prefs, &shared, &rev) {
                                Ok(d) => {
                                    let b64 = rpc::base64_encode(&raw_bytes);
                                    let params = format!(
                                        r#""{}",[],{{"dir":"{}","select-file":"{}"}}"#,
                                        b64,
                                        rpc::escape_json_str(&p.save_dir),
                                        select_spec
                                    );
                                    match rpc::rpc_call(d.port, &d.secret, "addTorrent", &params) {
                                        Ok(resp) => {
                                            if let Some(gid) = rpc::parse_aria_result_string(&resp)
                                            {
                                                task_sources.insert(
                                                    gid.clone(),
                                                    RetrySource::TorrentBytes {
                                                        raw_bytes,
                                                        save_dir: p.save_dir.clone(),
                                                        select_spec,
                                                    },
                                                );
                                                selected_gid = gid;
                                            }
                                            set_status(&shared, &rev, "Đã bắt đầu tải Torrent!");
                                        }
                                        Err(e) => {
                                            set_status(
                                                &shared,
                                                &rev,
                                                &format!("Thêm Torrent thất bại: {}", e),
                                            );
                                        }
                                    }
                                }
                                Err(e) => {
                                    set_status(&shared, &rev, &e);
                                    pending = Some(PendingAddState {
                                        source: PendingSource::TorrentBytes { raw_bytes },
                                        ..p
                                    });
                                }
                            }
                        }
                        PendingSource::Magnet {
                            meta_gid,
                            paused_gid,
                            ..
                        } => {
                            if let (Some(ref d), Some(pg)) = (&daemon, paused_gid) {
                                let opt_params = format!(
                                    r#""{}",{{"select-file":"{}","dir":"{}"}}"#,
                                    rpc::escape_json_str(&pg),
                                    select_spec,
                                    rpc::escape_json_str(&p.save_dir)
                                );
                                let _ = rpc::rpc_call(d.port, &d.secret, "changeOption", &opt_params);
                                let gid_param = format!(r#""{}""#, rpc::escape_json_str(&pg));
                                let _ = rpc::rpc_call(d.port, &d.secret, "unpause", &gid_param);
                                selected_gid = pg;
                                set_status(&shared, &rev, "Đã bắt đầu tải Torrent!");
                            } else {
                                pending = Some(PendingAddState {
                                    source: PendingSource::Magnet {
                                        meta_gid,
                                        paused_gid: None,
                                        quick_start: true,
                                    },
                                    ..p
                                });
                            }
                        }
                    }
                }
                TorrentCommand::CancelPendingAdd => {
                    cleanup_pending_magnet(&daemon, &mut pending);
                }
                TorrentCommand::SetFilter(f) => {
                    filter_mode = f.clamp(0, 3);
                }
                TorrentCommand::SelectTaskByGid(gid) => {
                    selected_gid = gid;
                }
                TorrentCommand::SelectPrev => {
                    if !tasks.is_empty() {
                        let cur = tasks
                            .iter()
                            .position(|t| t.gid == selected_gid)
                            .unwrap_or(0);
                        let next = if cur == 0 { tasks.len() - 1 } else { cur - 1 };
                        selected_gid = tasks[next].gid.clone();
                    }
                }
                TorrentCommand::SelectNext => {
                    if !tasks.is_empty() {
                        let cur = tasks
                            .iter()
                            .position(|t| t.gid == selected_gid)
                            .unwrap_or(0);
                        let next = (cur + 1) % tasks.len();
                        selected_gid = tasks[next].gid.clone();
                    }
                }
                TorrentCommand::TogglePauseSelected => {
                    toggle_pause_gid(&daemon, &tasks, &selected_gid);
                }
                TorrentCommand::TogglePauseByGid(gid) => {
                    stopped_seed_gids.remove(&gid);
                    toggle_pause_gid(&daemon, &tasks, &gid);
                }
                TorrentCommand::StopSeedingByGid(gid) => {
                    if let Some(ref d) = daemon {
                        let param = format!(r#""{}""#, rpc::escape_json_str(&gid));
                        let _ = rpc::rpc_call(d.port, &d.secret, "forcePause", &param);
                        stopped_seed_gids.insert(gid);
                        set_status(&shared, &rev, "Đã dừng Seed (giữ nguyên tệp đã tải)");
                    }
                }
                TorrentCommand::RetryTaskByGid(gid) => {
                    let old_task = tasks.iter().find(|t| t.gid == gid).cloned();
                    let src = task_sources.get(&gid).cloned().or_else(|| {
                        old_task.as_ref().and_then(|t| {
                            if !t.first_uri.is_empty() {
                                Some(RetrySource::Uri {
                                    uri: t.first_uri.clone(),
                                    save_dir: if t.save_dir.is_empty() {
                                        prefs.save_dir.clone()
                                    } else {
                                        t.save_dir.clone()
                                    },
                                })
                            } else if !t.info_hash.is_empty() {
                                Some(RetrySource::Uri {
                                    uri: format!("magnet:?xt=urn:btih:{}", t.info_hash),
                                    save_dir: if t.save_dir.is_empty() {
                                        prefs.save_dir.clone()
                                    } else {
                                        t.save_dir.clone()
                                    },
                                })
                            } else {
                                None
                            }
                        })
                    });
                    if let Some(retry_src) = src {
                        remove_gid(&daemon, &tasks, &gid);
                        if let Ok(d) = ensure_daemon(&aria2_exe, &mut daemon, &prefs, &shared, &rev)
                        {
                            match retry_src {
                                RetrySource::Uri { uri, save_dir } => {
                                    let params = format!(
                                        r#"["{}"],{{"dir":"{}"}}"#,
                                        rpc::escape_json_str(&uri),
                                        rpc::escape_json_str(&save_dir)
                                    );
                                    if let Ok(resp) = rpc::rpc_call(d.port, &d.secret, "addUri", &params) {
                                        if let Some(new_gid) = rpc::parse_aria_result_string(&resp) {
                                            task_sources.insert(
                                                new_gid.clone(),
                                                RetrySource::Uri { uri, save_dir },
                                            );
                                            selected_gid = new_gid;
                                            set_status(&shared, &rev, "Đang thử tải lại...");
                                        }
                                    }
                                }
                                RetrySource::TorrentBytes {
                                    raw_bytes,
                                    save_dir,
                                    select_spec,
                                } => {
                                    let b64 = rpc::base64_encode(&raw_bytes);
                                    let params = format!(
                                        r#""{}",[],{{"dir":"{}","select-file":"{}"}}"#,
                                        b64,
                                        rpc::escape_json_str(&save_dir),
                                        select_spec
                                    );
                                    if let Ok(resp) = rpc::rpc_call(d.port, &d.secret, "addTorrent", &params) {
                                        if let Some(new_gid) = rpc::parse_aria_result_string(&resp) {
                                            task_sources.insert(
                                                new_gid.clone(),
                                                RetrySource::TorrentBytes {
                                                    raw_bytes,
                                                    save_dir,
                                                    select_spec,
                                                },
                                            );
                                            selected_gid = new_gid;
                                            set_status(&shared, &rev, "Đang thử tải lại...");
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        set_status(&shared, &rev, "Không tìm thấy nguồn gốc để thử lại");
                    }
                }
                TorrentCommand::TogglePauseAll => {
                    if let Some(ref d) = daemon {
                        let any_active = tasks.iter().any(|t| t.is_downloading());
                        let method = if any_active { "pauseAll" } else { "unpauseAll" };
                        let _ = rpc::rpc_call(d.port, &d.secret, method, "");
                    }
                }
                TorrentCommand::RemoveSelected => {
                    stopped_seed_gids.remove(&selected_gid);
                    remove_gid(&daemon, &tasks, &selected_gid);
                }
                TorrentCommand::RemoveByGid(gid) => {
                    stopped_seed_gids.remove(&gid);
                    remove_gid(&daemon, &tasks, &gid);
                }
                TorrentCommand::ToggleActiveFile(file_index) => {
                    if let (Some(ref d), Some(task)) = (
                        &daemon,
                        tasks.iter().find(|t| t.gid == selected_gid),
                    ) {
                        if !task.files.is_empty() && !task.is_finished() {
                            let pairs: Vec<(usize, bool)> = task
                                .files
                                .iter()
                                .map(|f| {
                                    let sel = if f.index == file_index {
                                        !f.selected
                                    } else {
                                        f.selected
                                    };
                                    (f.index, sel)
                                })
                                .collect();
                            let spec = build_select_file_spec(&pairs);
                            let params = format!(
                                r#""{}",{{"select-file":"{}"}}"#,
                                rpc::escape_json_str(&task.gid),
                                spec
                            );
                            let _ = rpc::rpc_call(d.port, &d.secret, "changeOption", &params);
                        }
                    }
                }
                TorrentCommand::ToggleBrowserLink => {
                    if browser_linked {
                        match assoc::unregister_browser_association() {
                            Ok(()) => {
                                browser_linked = false;
                                set_status(&shared, &rev, "Đã tắt liên kết magnet: & .torrent");
                            }
                            Err(e) => set_status(&shared, &rev, &e),
                        }
                    } else {
                        match assoc::register_browser_association() {
                            Ok(()) => {
                                browser_linked = true;
                                set_status(
                                    &shared,
                                    &rev,
                                    "Đã gắn liên kết! magnet: & .torrent sẽ mở trong GlassIsland",
                                );
                            }
                            Err(e) => set_status(&shared, &rev, &e),
                        }
                    }
                }
                TorrentCommand::Shutdown => unreachable!(),
            },
        }
    }
}

fn cleanup_pending_magnet(daemon: &Option<AriaDaemon>, pending: &mut Option<PendingAddState>) {
    if let Some(p) = pending.take() {
        if let (
            Some(ref d),
            PendingSource::Magnet {
                meta_gid,
                paused_gid,
                ..
            },
        ) = (daemon, p.source)
        {
            for g in [Some(meta_gid), paused_gid].into_iter().flatten() {
                let param = format!(r#""{}""#, rpc::escape_json_str(&g));
                let _ = rpc::rpc_call(d.port, &d.secret, "forceRemove", &param);
                let _ = rpc::rpc_call(d.port, &d.secret, "removeDownloadResult", &param);
            }
        }
    }
}

fn toggle_pause_gid(daemon: &Option<AriaDaemon>, tasks: &[rpc::AriaTask], gid: &str) {
    if let (Some(ref d), Some(task)) = (daemon, tasks.iter().find(|t| t.gid == gid)) {
        let params = format!(r#""{}""#, rpc::escape_json_str(&task.gid));
        if task.is_active() {
            let _ = rpc::rpc_call(d.port, &d.secret, "pause", &params);
        } else if task.is_paused() {
            let _ = rpc::rpc_call(d.port, &d.secret, "unpause", &params);
        }
    }
}

fn remove_gid(daemon: &Option<AriaDaemon>, tasks: &[rpc::AriaTask], gid: &str) {
    if let (Some(ref d), Some(task)) = (daemon, tasks.iter().find(|t| t.gid == gid)) {
        let params = format!(r#""{}""#, rpc::escape_json_str(&task.gid));
        if task.is_finished() {
            let _ = rpc::rpc_call(d.port, &d.secret, "removeDownloadResult", &params);
        } else {
            let _ = rpc::rpc_call(d.port, &d.secret, "forceRemove", &params);
            let _ = rpc::rpc_call(d.port, &d.secret, "removeDownloadResult", &params);
        }
    }
}

fn extract_magnet_btih(uri: &str) -> Option<String> {
    let q = uri.strip_prefix("magnet:?")?;
    for pair in q.split('&') {
        if let Some(xt) = pair.strip_prefix("xt=") {
            let lower = xt.to_ascii_lowercase();
            if let Some(hash) = lower.strip_prefix("urn:btih:") {
                if !hash.is_empty() {
                    return Some(hash.to_string());
                }
            }
        }
    }
    None
}

fn bump_open_manager(shared: &Arc<Mutex<TorrentSnapshot>>, rev: &Arc<AtomicU64>) {
    if let Ok(mut g) = shared.lock() {
        g.open_manager_seq = g.open_manager_seq.wrapping_add(1);
    }
    rev.fetch_add(1, Ordering::Release);
}

fn bump_open_add_subview(shared: &Arc<Mutex<TorrentSnapshot>>, rev: &Arc<AtomicU64>) {
    if let Ok(mut g) = shared.lock() {
        g.open_add_subview_seq = g.open_add_subview_seq.wrapping_add(1);
    }
    rev.fetch_add(1, Ordering::Release);
}

fn set_status(shared: &Arc<Mutex<TorrentSnapshot>>, rev: &Arc<AtomicU64>, msg: &str) {
    if let Ok(mut g) = shared.lock() {
        g.status_text = msg.to_string();
    }
    rev.fetch_add(1, Ordering::Release);
}

fn task_matches_filter(t: &rpc::AriaTask, filter_mode: i32) -> bool {
    match filter_mode {
        1 => t.is_active(),
        2 => t.is_paused(),
        3 => t.status == "complete" || t.is_seeding,
        _ => true,
    }
}

fn build_task_snapshot(
    t: &rpc::AriaTask,
    stopped_seed_gids: &HashSet<String>,
) -> TorrentTaskSnapshot {
    let user_stopped_seed = stopped_seed_gids.contains(&t.gid) && t.progress_ratio() >= 0.999;
    let is_seeding = t.is_seeding && t.status == "active" && !user_stopped_seed;
    let effective_status = if user_stopped_seed {
        "complete".to_string()
    } else if is_seeding {
        "seeding".to_string()
    } else {
        t.status.clone()
    };
    let prog = t.progress_ratio();
    let rem = t.total_bytes.saturating_sub(t.completed_bytes);
    let total_size_only = if t.total_bytes > 0 {
        format_bytes(t.total_bytes)
    } else {
        format_bytes(t.completed_bytes)
    };
    let size_text = if t.total_bytes > 0 {
        format!("{} / {}", format_bytes(t.completed_bytes), format_bytes(t.total_bytes))
    } else if t.completed_bytes > 0 {
        format_bytes(t.completed_bytes)
    } else {
        "Metadata...".to_string()
    };
    let peers_text = if t.peers > 0 {
        format!("{} peers", t.peers)
    } else if t.seeders > 0 {
        format!("{} peers", t.seeders)
    } else {
        String::new()
    };
    let eta_text = if effective_status == "complete" || effective_status == "seeding" {
        "Đã xong".to_string()
    } else {
        format_eta(rem, t.download_speed)
    };

    let (error_title, error_detail, error_badge) = if effective_status == "error" {
        let lower = t.error_message.to_ascii_lowercase();
        let is_disk = lower.contains("space") || lower.contains("disk") || lower.contains("enospc");
        if is_disk || t.peers == 0 {
            let need_str = if t.total_bytes > 0 {
                format_bytes(t.total_bytes)
            } else {
                "dung lượng trống".to_string()
            };
            (
                "Không đủ dung lượng ổ đĩa hoặc 0 peers".to_string(),
                format!("Cần trống {} tại {} · Kiểm tra Tracker", need_str, t.save_dir),
                if is_disk { "Thiếu ổ đĩa".to_string() } else { "0 peers".to_string() },
            )
        } else {
            (
                format!("Lỗi tải {}", t.name),
                if t.error_message.is_empty() {
                    "Kiểm tra Tracker hoặc kết nối mạng".to_string()
                } else {
                    t.error_message.chars().take(90).collect()
                },
                "0 peers".to_string(),
            )
        }
    } else {
        (String::new(), String::new(), String::new())
    };

    TorrentTaskSnapshot {
        gid: t.gid.clone(),
        name: t.name.clone(),
        status: effective_status,
        is_seeding,
        share_ratio: t.share_ratio(),
        progress: prog,
        pct_text: format!("{:.0}%", prog * 100.0),
        speed_text: format_speed(t.download_speed),
        up_speed_text: format_speed(t.upload_speed),
        size_text,
        total_size_only,
        peers_text,
        eta_text,
        info_hash: t.info_hash.clone(),
        save_dir: t.save_dir.clone(),
        file_path: t.file_path.clone(),
        error_title,
        error_detail,
        error_badge,
    }
}

#[allow(clippy::too_many_arguments)]
fn publish_snapshot(
    shared: &Arc<Mutex<TorrentSnapshot>>,
    rev: &Arc<AtomicU64>,
    tasks: &[rpc::AriaTask],
    stopped_seed_gids: &HashSet<String>,
    selected_gid: &mut String,
    filter_mode: i32,
    engine_running: bool,
    browser_linked: bool,
    prefs: &DaemonPrefs,
    pending: Option<&PendingAddState>,
) {
    let active_count = tasks.iter().filter(|t| t.is_downloading()).count();
    let seed_count = tasks
        .iter()
        .filter(|t| t.is_seeding && t.status == "active" && !stopped_seed_gids.contains(&t.gid))
        .count();
    let total_dl: u64 = tasks.iter().map(|t| t.download_speed).sum();
    let total_ul: u64 = tasks.iter().map(|t| t.upload_speed).sum();

    let (dl_done_sum, dl_total_sum): (u64, u64) = tasks
        .iter()
        .filter(|t| t.is_downloading())
        .fold((0, 0), |(d, tot), t| {
            (d.saturating_add(t.completed_bytes), tot.saturating_add(t.total_bytes))
        });
    let aggregate_active_pct = if dl_total_sum > 0 {
        ((dl_done_sum as f64 / dl_total_sum as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32
    } else {
        0
    };

    let filtered: Vec<&rpc::AriaTask> = tasks
        .iter()
        .filter(|t| task_matches_filter(t, filter_mode))
        .collect();

    if !tasks.iter().any(|t| t.gid == *selected_gid) {
        *selected_gid = filtered
            .first()
            .copied()
            .or_else(|| tasks.first())
            .map(|t| t.gid.clone())
            .unwrap_or_default();
    }
    let selected_index = tasks
        .iter()
        .position(|t| t.gid == *selected_gid)
        .unwrap_or(0);

    let task_snaps: Vec<TorrentTaskSnapshot> = filtered
        .iter()
        .map(|t| build_task_snapshot(t, stopped_seed_gids))
        .collect();
    let island_snaps: Vec<TorrentTaskSnapshot> = tasks
        .iter()
        .map(|t| build_task_snapshot(t, stopped_seed_gids))
        .collect();

    let selected_task = tasks.iter().find(|t| t.gid == *selected_gid);
    let selected_snap = selected_task.map(|t| build_task_snapshot(t, stopped_seed_gids));
    let selected_files: Vec<TorrentFileSnapshot> = selected_task
        .map(|t| {
            t.files
                .iter()
                .map(|f| {
                    let p = f.progress_ratio();
                    TorrentFileSnapshot {
                        index: f.index,
                        path: f.path.clone(),
                        size_text: format_bytes(f.size_bytes),
                        pct_text: format!("{:.0}%", p * 100.0),
                        progress: p,
                        selected: f.selected,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let pending_snap = pending.map(PendingAddState::to_snapshot).unwrap_or_default();

    if let Ok(mut g) = shared.lock() {
        g.engine_running = engine_running;
        g.browser_linked = browser_linked;
        g.filter_mode = filter_mode;
        g.active_count = active_count;
        g.seed_count = seed_count;
        g.aggregate_active_pct = aggregate_active_pct;
        g.total_count = tasks.len();
        g.selected_index = selected_index;
        g.selected_gid = selected_gid.clone();
        g.total_dl_speed_text = format_speed(total_dl);
        g.total_ul_speed_text = format_speed(total_ul);
        g.dl_limit_kbps = prefs.dl_limit_kbps;
        g.ul_limit_kbps = prefs.ul_limit_kbps;
        g.auto_stop_seed = prefs.auto_stop_seed;
        g.default_save_dir = prefs.save_dir.clone();
        g.bt_port = prefs.bt_port;
        g.tasks = task_snaps;
        g.island_tasks = island_snaps;
        g.selected_files = selected_files;
        g.pending_add = pending_snap;

        if let Some(s) = selected_snap {
            g.has_task = true;
            g.task_name = s.name;
            g.task_status = s.status;
            g.task_is_seeding = s.is_seeding;
            g.task_share_ratio = s.share_ratio;
            g.task_progress = s.progress;
            g.task_speed_text = s.speed_text;
            g.task_up_speed_text = s.up_speed_text;
            g.task_size_text = s.size_text;
            g.task_total_size_only = s.total_size_only;
            g.task_peers_text = s.peers_text;
            g.task_eta_text = s.eta_text;
            g.task_path = s.file_path;
            g.task_save_dir = s.save_dir;
            g.task_info_hash = s.info_hash;
            g.task_error_title = s.error_title;
            g.task_error_detail = s.error_detail;
            g.task_error_badge = s.error_badge;
        } else {
            g.has_task = false;
            g.task_name.clear();
            g.task_status.clear();
            g.task_is_seeding = false;
            g.task_share_ratio = 0.0;
            g.task_progress = 0.0;
            g.task_speed_text = "0 B/s".to_string();
            g.task_up_speed_text = "0 B/s".to_string();
            g.task_size_text = "0 B".to_string();
            g.task_total_size_only = "0 B".to_string();
            g.task_peers_text.clear();
            g.task_eta_text = "--".to_string();
            g.task_path.clear();
            g.task_save_dir.clear();
            g.task_info_hash.clear();
            g.task_error_title.clear();
            g.task_error_detail.clear();
            g.task_error_badge.clear();
        }
    }
    rev.fetch_add(1, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_torrent_bytes_speed_and_eta() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(256 * 1024), "256 KB");
        assert_eq!(format_bytes(15 * 1024 * 1024), "15.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
        assert_eq!(format_speed(5 * 1024 * 1024), "5.0 MB/s");
        assert_eq!(format_eta(125 * 1024 * 1024, 1024 * 1024), "2m 05s");
        assert_eq!(format_eta(1000, 0), "--");
        assert_eq!(format_limit_kbps(0), "Không giới hạn");
        assert_eq!(format_limit_kbps(5120), "5.0 MB/s");
        assert_eq!(
            build_select_file_spec(&[(1, true), (2, false), (3, true)]),
            "1,3"
        );
    }
}
