use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::core::platform;

const MIN_START_FREE_DISK_BYTES: u64 = 512 * 1024 * 1024; // 512 MB to start recording/convert
const MIN_RUNTIME_FREE_DISK_BYTES: u64 = 256 * 1024 * 1024; // Auto-stop recording if <256 MB left

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordFormat {
    Mp4 = 0,
    Gif = 1,
}

impl RecordFormat {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Gif,
            _ => Self::Mp4,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Gif => "gif",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Gif => "GIF",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickPreset {
    ConvertMp4 = 0,
    Compress = 1,
    ExtractMp3 = 2,
    MakeGif = 3,
}

impl QuickPreset {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Compress,
            2 => Self::ExtractMp3,
            3 => Self::MakeGif,
            _ => Self::ConvertMp4,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Mp4 = 0,
    Mkv = 1,
    Webm = 2,
    Mov = 3,
    Mp3 = 4,
}

impl OutputFormat {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Mkv,
            2 => Self::Webm,
            3 => Self::Mov,
            4 => Self::Mp3,
            _ => Self::Mp4,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Mp3 => "mp3",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Webm => "WebM",
            Self::Mov => "MOV",
            Self::Mp3 => "MP3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264 = 0,
    H265 = 1,
}

impl VideoCodec {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::H265,
            _ => Self::H264,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::H265 => "H.265",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub enum FfmpegCommand {
    InstallTools,
    ReinstallTools,
    SetRecordFormat(RecordFormat),
    ToggleRecord,
    ToggleRegionRecord,
    SetPreset(QuickPreset),
    SetOutputFormat(OutputFormat),
    SetCodec(VideoCodec),
    ToggleNvenc,
    EnqueueFiles(Vec<String>),
    ClearQueue,
    StartQueue,
    CancelConversion,
    RetryFailed,
    RetryWithCpu,
    DismissStatus,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FfmpegSnapshot {
    pub tools_installed: bool,
    pub is_installing: bool,
    pub is_recording: bool,
    pub is_converting: bool,
    pub is_done: bool,
    pub is_error: bool,

    pub record_format: RecordFormat,
    pub record_elapsed_sec: u32,

    pub preset: QuickPreset,
    pub output_format: OutputFormat,
    pub codec: VideoCodec,
    pub use_nvenc: bool,

    pub queue_count: usize,
    pub queue_item0_name: String,
    pub queue_item0_meta: String,
    pub queue_item1_name: String,
    pub queue_item1_meta: String,
    pub queue_overflow_count: usize,

    pub active_file_name: String,
    pub active_index: usize,
    pub active_total: usize,
    pub active_target_label: String,
    pub progress: f32,
    pub progress_pct: u32,
    pub speed_text: String,
    pub eta_text: String,
    pub render_meta: String,

    pub done_title: String,
    pub done_sub: String,
    pub done_collapsed: String,

    pub error_title: String,
    pub error_detail: String,
    pub error_collapsed: String,
    pub error_is_nvenc: bool,

    pub status_text: String,
    pub last_output_path: String,
}

impl Default for FfmpegSnapshot {
    fn default() -> Self {
        Self {
            tools_installed: false,
            is_installing: false,
            is_recording: false,
            is_converting: false,
            is_done: false,
            is_error: false,

            record_format: RecordFormat::Mp4,
            record_elapsed_sec: 0,

            preset: QuickPreset::ConvertMp4,
            output_format: OutputFormat::Mp4,
            codec: VideoCodec::H264,
            use_nvenc: false,

            queue_count: 0,
            queue_item0_name: String::new(),
            queue_item0_meta: String::new(),
            queue_item1_name: String::new(),
            queue_item1_meta: String::new(),
            queue_overflow_count: 0,

            active_file_name: String::new(),
            active_index: 0,
            active_total: 0,
            active_target_label: "MP4".to_string(),
            progress: 0.0,
            progress_pct: 0,
            speed_text: String::new(),
            eta_text: String::new(),
            render_meta: String::new(),

            done_title: String::new(),
            done_sub: String::new(),
            done_collapsed: String::new(),

            error_title: String::new(),
            error_detail: String::new(),
            error_collapsed: String::new(),
            error_is_nvenc: false,

            status_text: "Sẵn sàng · Kéo thả video hoặc audio".to_string(),
            last_output_path: String::new(),
        }
    }
}

pub struct FfmpegController {
    latest: Arc<Mutex<FfmpegSnapshot>>,
    revision: Arc<AtomicU64>,
    tx: Sender<FfmpegCommand>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl FfmpegController {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(FfmpegSnapshot::default()));
        let revision = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::channel::<FfmpegCommand>();
        let shared = latest.clone();
        let rev = revision.clone();

        let handle = std::thread::Builder::new()
            .name("dyi-ffmpeg".into())
            .spawn(move || {
                run_ffmpeg_worker(shared, rev, rx);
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

    pub fn snapshot(&self) -> FfmpegSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: FfmpegCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(FfmpegCommand::Shutdown);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }

    pub fn recordings_dir() -> PathBuf {
        let base = std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        let dir = base.join("Videos").join("GlassIsland");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
}

pub fn format_rec_time(sec: u32) -> String {
    let m = sec / 60;
    let s = sec % 60;
    format!("{:02}:{:02}", m, s)
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        if b >= 100.0 * MB {
            format!("{:.0} MB", b / MB)
        } else {
            format!("{:.1} MB", b / MB)
        }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

fn format_eta_secs(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return String::new();
    }
    let s = secs.round() as u64;
    if s < 60 {
        format!("{}s", s.max(1))
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

fn target_label_for(preset: QuickPreset, fmt: OutputFormat) -> &'static str {
    match preset {
        QuickPreset::MakeGif => "GIF",
        QuickPreset::ExtractMp3 => "MP3",
        _ => fmt.label(),
    }
}

pub fn build_output_path_for(input: &Path, preset: QuickPreset, fmt: OutputFormat) -> PathBuf {
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let in_ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match preset {
        QuickPreset::MakeGif => parent.join(format!("{}.gif", stem)),
        QuickPreset::ExtractMp3 => {
            if in_ext == "mp3" {
                parent.join(format!("{}_audio.mp3", stem))
            } else {
                parent.join(format!("{}.mp3", stem))
            }
        }
        QuickPreset::Compress => parent.join(format!("{}_compressed.{}", stem, fmt.ext())),
        QuickPreset::ConvertMp4 => {
            let ext = fmt.ext();
            if in_ext == ext {
                parent.join(format!("{}_converted.{}", stem, ext))
            } else {
                parent.join(format!("{}.{}", stem, ext))
            }
        }
    }
}

/// Parse `Duration: HH:MM:SS.xx` from ffmpeg stderr line into microseconds.
pub fn parse_duration_us(line: &str) -> Option<u64> {
    let idx = line.find("Duration:")?;
    let rest = line[idx + "Duration:".len()..].trim_start();
    let token = rest.split(',').next()?.trim();
    if token.eq_ignore_ascii_case("N/A") {
        return None;
    }
    let mut parts = token.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    let total_secs = h * 3600.0 + m * 60.0 + s;
    if total_secs > 0.0 {
        Some((total_secs * 1_000_000.0) as u64)
    } else {
        None
    }
}

/// Parse speed string like `2.41x` -> `Some(2.41)`.
pub fn parse_speed_x(val: &str) -> Option<f64> {
    let trimmed = val.trim().trim_end_matches('x').trim();
    let v: f64 = trimmed.parse().ok()?;
    if v.is_finite() && v > 0.01 {
        Some(v)
    } else {
        None
    }
}

fn tools_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local)
            .join("dyi-lab")
            .join("tools")
            .join("ffmpeg");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn find_ffmpeg() -> Option<PathBuf> {
    let local = tools_dir().join("ffmpeg.exe");
    if local.is_file() {
        return Some(local);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("ffmpeg.exe");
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
fn install_ffmpeg_windows(
    shared: &Arc<Mutex<FfmpegSnapshot>>,
    rev: &Arc<AtomicU64>,
) -> Result<(), String> {
    let dest = tools_dir();
    let _ = std::fs::create_dir_all(&dest);

    if let Ok(mut g) = shared.lock() {
        g.is_installing = true;
        g.is_error = false;
        g.status_text = "Đang tải FFmpeg (~75 MB)...".to_string();
    }
    rev.fetch_add(1, Ordering::Release);

    let dest_str = dest.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
         $zip=Join-Path $env:TEMP 'glassisland_ffmpeg.zip'; \
         $tmp=Join-Path $env:TEMP 'glassisland_ffmpeg_extract'; \
         try {{ \
           if(Test-Path $zip){{ Remove-Item -Force $zip -ErrorAction SilentlyContinue }}; \
           curl.exe -L --fail --silent --show-error -o $zip 'https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip'; \
           if(Test-Path $tmp){{ Remove-Item -Recurse -Force $tmp }}; \
           New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
           tar.exe -xf $zip -C $tmp; \
           $exe=Get-ChildItem -Path $tmp -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1; \
           if(-not $exe){{ throw 'ffmpeg.exe not found in archive' }}; \
           New-Item -ItemType Directory -Force -Path '{dest}' | Out-Null; \
           Copy-Item -Path $exe.FullName -Destination (Join-Path '{dest}' 'ffmpeg.exe') -Force; \
         }} finally {{ \
           Remove-Item -Force $zip -ErrorAction SilentlyContinue; \
           Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue; \
         }}",
        dest = dest_str
    );

    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Không thể khởi chạy PowerShell: {}", e))?;
    platform::assign_child_to_job(&child);
    let status = child
        .wait()
        .map_err(|e| format!("Lỗi chờ PowerShell: {}", e))?;

    if status.success() && find_ffmpeg().is_some() {
        Ok(())
    } else {
        Err("Tải FFmpeg thất bại (kiểm tra kết nối mạng)".to_string())
    }
}

#[cfg(not(windows))]
fn install_ffmpeg_windows(
    _shared: &Arc<Mutex<FfmpegSnapshot>>,
    _rev: &Arc<AtomicU64>,
) -> Result<(), String> {
    Err("Tự động cài đặt chỉ hỗ trợ Windows; hãy cài ffmpeg qua package manager".to_string())
}

fn stop_recording_gracefully(child: &mut Child) {
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
        let _ = stdin.flush();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_recording_process(
    ff: &Path,
    rec_format: RecordFormat,
    region: Option<(i32, i32, i32, i32)>,
) -> Result<(Child, PathBuf, Option<platform::RecordingBorderHandle>, String), String> {
    let ts = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let prefix = if region.is_some() {
        "rec_region_"
    } else {
        "rec_"
    };
    let filename = format!("{}{}.{}", prefix, ts, rec_format.ext());
    let out_dir = FfmpegController::recordings_dir();
    if let Some(free) = platform::available_disk_space_bytes(&out_dir) {
        if free < MIN_START_FREE_DISK_BYTES {
            return Err("Ổ đĩa sắp đầy (<512 MB trống) — không thể quay".to_string());
        }
    }
    let out_path = out_dir.join(&filename);

    let mut c = hidden_cmd(ff);
    c.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let even_region = region.map(|(x, y, w, h)| (x, y, (w & !1).max(16), (h & !1).max(16)));
    let border = even_region.map(|(x, y, w, h)| platform::RecordingBorderHandle::show(x, y, w, h));

    c.args(["-y", "-f", "gdigrab"]);
    match rec_format {
        RecordFormat::Mp4 => {
            c.args(["-framerate", "30"]);
        }
        RecordFormat::Gif => {
            c.args(["-framerate", "12"]);
        }
    }
    if let Some((x, y, w, h)) = even_region {
        c.args([
            "-offset_x",
            &x.to_string(),
            "-offset_y",
            &y.to_string(),
            "-video_size",
            &format!("{}x{}", w, h),
        ]);
    }
    c.args(["-i", "desktop"]);

    match rec_format {
        RecordFormat::Mp4 => {
            c.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&out_path);
        }
        RecordFormat::Gif => {
            c.args(["-vf", "scale='min(960,iw)':-1:flags=lanczos"])
                .arg(&out_path);
        }
    }

    match c.spawn() {
        Ok(child) => {
            platform::assign_child_to_job(&child);
            Ok((child, out_path, border, filename))
        }
        Err(e) => {
            if let Some(b) = border {
                b.close();
            }
            Err(format!("Không thể quay màn hình: {}", e))
        }
    }
}

struct ActiveJob {
    child: Child,
    item: QueueItem,
    out_path: PathBuf,
    last_stderr: Arc<Mutex<String>>,
}

struct BatchState {
    pending: Vec<QueueItem>,
    all_items: Vec<QueueItem>,
    total: usize,
    completed: usize,
    total_in_bytes: u64,
    total_out_bytes: u64,
    last_out_path: PathBuf,
}

fn sync_queue_preview(
    g: &mut FfmpegSnapshot,
    queue: &[QueueItem],
    preset: QuickPreset,
    fmt: OutputFormat,
) {
    let target = target_label_for(preset, fmt);
    g.queue_count = queue.len();
    g.active_target_label = target.to_string();

    if let Some(first) = queue.first() {
        g.queue_item0_name = first.file_name.clone();
        g.queue_item0_meta = format!("{} → {}", format_bytes(first.size_bytes), target);
    } else {
        g.queue_item0_name.clear();
        g.queue_item0_meta.clear();
    }

    if let Some(second) = queue.get(1) {
        g.queue_item1_name = second.file_name.clone();
        g.queue_item1_meta = format!("{} → {}", format_bytes(second.size_bytes), target);
    } else {
        g.queue_item1_name.clear();
        g.queue_item1_meta.clear();
    }

    g.queue_overflow_count = queue.len().saturating_sub(2);
}

fn spawn_convert_job(
    ff: &Path,
    item: QueueItem,
    preset: QuickPreset,
    fmt: OutputFormat,
    codec: VideoCodec,
    use_nvenc: bool,
    shared: &Arc<Mutex<FfmpegSnapshot>>,
    rev: &Arc<AtomicU64>,
) -> Result<ActiveJob, String> {
    let out_path = build_output_path_for(&item.path, preset, fmt);
    if let Some(free) = platform::available_disk_space_bytes(&out_path) {
        if free < MIN_START_FREE_DISK_BYTES {
            return Err("Ổ đĩa sắp đầy (<512 MB trống) — không thể xử lý".to_string());
        }
    }

    let mut c = hidden_cmd(ff);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c.args(["-y", "-hide_banner", "-nostats", "-progress", "pipe:1"]);
    c.arg("-i").arg(&item.path);

    let effective_fmt = match preset {
        QuickPreset::ExtractMp3 => OutputFormat::Mp3,
        _ => fmt,
    };

    match preset {
        QuickPreset::ExtractMp3 => {
            c.args(["-vn", "-c:a", "libmp3lame", "-q:a", "2"]);
        }
        QuickPreset::MakeGif => {
            c.args(["-vf", "fps=12,scale=640:-1:flags=lanczos"]);
        }
        QuickPreset::Compress | QuickPreset::ConvertMp4 => {
            if effective_fmt == OutputFormat::Mp3 {
                c.args(["-vn", "-c:a", "libmp3lame", "-q:a", "2"]);
            } else if effective_fmt == OutputFormat::Webm {
                let crf = if preset == QuickPreset::Compress {
                    "34"
                } else {
                    "30"
                };
                if preset == QuickPreset::Compress {
                    c.args(["-vf", "scale='min(1280,iw)':-2"]);
                }
                c.args(["-c:v", "libvpx-vp9", "-crf", crf, "-b:v", "0", "-deadline", "realtime"]);
                c.args(["-c:a", "libopus", "-b:a", "96k"]);
            } else {
                let is_compress = preset == QuickPreset::Compress;
                if is_compress {
                    c.args(["-vf", "scale='min(1280,iw)':-2"]);
                }
                if use_nvenc {
                    let vcodec = match codec {
                        VideoCodec::H264 => "h264_nvenc",
                        VideoCodec::H265 => "hevc_nvenc",
                    };
                    let cq = if is_compress { "30" } else { "24" };
                    c.args(["-c:v", vcodec, "-preset", "p4", "-cq", cq]);
                } else {
                    let vcodec = match codec {
                        VideoCodec::H264 => "libx264",
                        VideoCodec::H265 => "libx265",
                    };
                    let crf = if is_compress { "28" } else { "23" };
                    c.args(["-c:v", vcodec, "-preset", "fast", "-crf", crf]);
                }
                let abitrate = if is_compress { "96k" } else { "128k" };
                c.args(["-c:a", "aac", "-b:a", abitrate]);
                if effective_fmt == OutputFormat::Mp4 || effective_fmt == OutputFormat::Mov {
                    c.args(["-movflags", "+faststart"]);
                }
            }
        }
    }

    c.arg(&out_path);

    let mut child = c
        .spawn()
        .map_err(|e| format!("Không thể khởi chạy FFmpeg: {}", e))?;
    platform::assign_child_to_job(&child);

    let duration_us = Arc::new(AtomicU64::new(0));
    let last_stderr = Arc::new(Mutex::new(String::new()));

    // Thread 1: read stderr for Duration + error diagnostics
    if let Some(stderr) = child.stderr.take() {
        let dur_ref = duration_us.clone();
        let err_ref = last_stderr.clone();
        let _ = std::thread::Builder::new()
            .name("dyi-ffmpeg-err".into())
            .spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    if dur_ref.load(Ordering::Relaxed) == 0 {
                        if let Some(us) = parse_duration_us(&line) {
                            dur_ref.store(us, Ordering::Release);
                        }
                    }
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        if let Ok(mut guard) = err_ref.lock() {
                            *guard = trimmed.to_string();
                        }
                    }
                }
            });
    }

    // Thread 2: read stdout (-progress pipe:1) for live %, speed, ETA, and estimated output size
    if let Some(stdout) = child.stdout.take() {
        let dur_ref = duration_us.clone();
        let shared_ref = shared.clone();
        let rev_ref = rev.clone();
        let in_bytes = item.size_bytes;
        let _ = std::thread::Builder::new()
            .name("dyi-ffmpeg-prog".into())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                let mut out_time_us: u64 = 0;
                let mut total_size_bytes: u64 = 0;
                let mut speed_x: Option<f64> = None;
                let mut last_emit = Instant::now() - Duration::from_secs(1);

                for line in reader.lines().map_while(Result::ok) {
                    if let Some((k, v)) = line.split_once('=') {
                        match k.trim() {
                            "out_time_us" | "out_time_ms" => {
                                if let Ok(us) = v.trim().parse::<u64>() {
                                    out_time_us = us;
                                }
                            }
                            "total_size" => {
                                if let Ok(sz) = v.trim().parse::<u64>() {
                                    total_size_bytes = sz;
                                }
                            }
                            "speed" => {
                                speed_x = parse_speed_x(v);
                            }
                            "progress" => {
                                let now = Instant::now();
                                let is_end = v.trim() == "end";
                                if !is_end && now.duration_since(last_emit) < Duration::from_millis(120) {
                                    continue;
                                }
                                last_emit = now;

                                let total_us = dur_ref.load(Ordering::Acquire);
                                let frac = if is_end {
                                    1.0f32
                                } else if total_us > 0 {
                                    (out_time_us as f64 / total_us as f64).clamp(0.0, 0.99) as f32
                                } else {
                                    0.0
                                };
                                let pct = (frac * 100.0).round() as u32;
                                let speed_str = speed_x
                                    .map(|x| format!("{:.1}x", x))
                                    .unwrap_or_default();
                                let eta_str = if is_end {
                                    "0s".to_string()
                                } else if total_us > out_time_us {
                                    if let Some(sx) = speed_x {
                                        let rem_secs =
                                            ((total_us - out_time_us) as f64 / 1_000_000.0) / sx;
                                        format_eta_secs(rem_secs)
                                    } else {
                                        String::new()
                                    }
                                } else {
                                    String::new()
                                };
                                let est_out_bytes = if is_end && total_size_bytes > 0 {
                                    Some(total_size_bytes)
                                } else if total_size_bytes > 0 && frac >= 0.05 {
                                    Some((total_size_bytes as f64 / frac as f64).round() as u64)
                                } else {
                                    None
                                };
                                let live_meta = build_live_render_meta(
                                    in_bytes,
                                    est_out_bytes,
                                    preset,
                                    fmt,
                                    codec,
                                );

                                if let Ok(mut g) = shared_ref.lock() {
                                    if g.is_converting {
                                        g.progress = frac;
                                        g.progress_pct = pct;
                                        g.speed_text = speed_str;
                                        g.eta_text = eta_str;
                                        g.render_meta = live_meta;
                                    }
                                }
                                rev_ref.fetch_add(1, Ordering::Release);
                            }
                            _ => {}
                        }
                    }
                }
            });
    }

    Ok(ActiveJob {
        child,
        item,
        out_path,
        last_stderr,
    })
}

fn build_live_render_meta(
    in_bytes: u64,
    est_out_bytes: Option<u64>,
    preset: QuickPreset,
    fmt: OutputFormat,
    codec: VideoCodec,
) -> String {
    let in_sz = format_bytes(in_bytes);
    match preset {
        QuickPreset::ExtractMp3 => match est_out_bytes {
            Some(est) => format!("MP3 · Đang tách {} → ~{}", in_sz, format_bytes(est)),
            None => format!("MP3 · Tách âm thanh từ {}", in_sz),
        },
        QuickPreset::MakeGif => match est_out_bytes {
            Some(est) => format!("GIF · Đang tạo {} → ~{}", in_sz, format_bytes(est)),
            None => format!("GIF · Tạo ảnh động từ {}", in_sz),
        },
        QuickPreset::Compress => match est_out_bytes {
            Some(est) => format!("{} · Đang nén {} → ~{}", codec.label(), in_sz, format_bytes(est)),
            None if in_bytes > 25 * 1024 * 1024 => {
                format!("{} · Đang nén {} → ~24 MB", codec.label(), in_sz)
            }
            None => format!("{} · Đang nén {} → tối ưu", codec.label(), in_sz),
        },
        QuickPreset::ConvertMp4 => match est_out_bytes {
            Some(est) => format!(
                "{} · Đang chuyển {} → ~{} ({})",
                codec.label(),
                in_sz,
                format_bytes(est),
                fmt.label()
            ),
            None => format!("{} · Chuyển {} → {}", codec.label(), in_sz, fmt.label()),
        },
    }
}

fn build_render_meta(item: &QueueItem, preset: QuickPreset, fmt: OutputFormat, codec: VideoCodec) -> String {
    build_live_render_meta(item.size_bytes, None, preset, fmt, codec)
}

fn start_next_in_batch(
    ff: &Path,
    batch: &mut Option<BatchState>,
    active_job: &mut Option<ActiveJob>,
    preset: QuickPreset,
    fmt: OutputFormat,
    codec: VideoCodec,
    use_nvenc: bool,
    shared: &Arc<Mutex<FfmpegSnapshot>>,
    rev: &Arc<AtomicU64>,
) {
    let Some(b) = batch.as_mut() else {
        return;
    };
    if b.pending.is_empty() {
        // Batch finished!
        let count = b.completed;
        let in_b = b.total_in_bytes;
        let out_b = b.total_out_bytes;
        let last_out = b.last_out_path.to_string_lossy().to_string();
        let saved_pct = if in_b > 0 && out_b < in_b {
            (((in_b - out_b) as f64 / in_b as f64) * 100.0).round() as i32
        } else {
            0
        };

        let done_title = format!("Đã xử lý xong {} tệp", count);
        let done_sub = if saved_pct > 0 {
            format!(
                "{} → {} · Tiết kiệm {}%",
                format_bytes(in_b),
                format_bytes(out_b),
                saved_pct
            )
        } else {
            format!("{} → {}", format_bytes(in_b), format_bytes(out_b))
        };
        let done_collapsed = if saved_pct > 0 {
            format!("Đã xong {} tệp (-{}% size)", count, saved_pct)
        } else {
            format!("Đã xong {} tệp", count)
        };

        *batch = None;
        if let Ok(mut g) = shared.lock() {
            g.is_converting = false;
            g.is_done = true;
            g.is_error = false;
            g.progress = 1.0;
            g.progress_pct = 100;
            g.done_title = done_title;
            g.done_sub = done_sub;
            g.done_collapsed = done_collapsed;
            g.last_output_path = last_out;
            g.status_text = "Hoàn tất xử lý".to_string();
        }
        rev.fetch_add(1, Ordering::Release);
        return;
    }

    let item = b.pending.remove(0);
    let idx = b.completed + 1;
    let total = b.total;
    let target_label = target_label_for(preset, fmt).to_string();
    let meta = build_render_meta(&item, preset, fmt, codec);
    let file_name = item.file_name.clone();

    match spawn_convert_job(ff, item, preset, fmt, codec, use_nvenc, shared, rev) {
        Ok(job) => {
            *active_job = Some(job);
            if let Ok(mut g) = shared.lock() {
                g.is_converting = true;
                g.is_done = false;
                g.is_error = false;
                g.active_file_name = file_name;
                g.active_index = idx;
                g.active_total = total;
                g.active_target_label = target_label;
                g.progress = 0.0;
                g.progress_pct = 0;
                g.speed_text.clear();
                g.eta_text.clear();
                g.render_meta = meta;
            }
            rev.fetch_add(1, Ordering::Release);
        }
        Err(e) => {
            *batch = None;
            if let Ok(mut g) = shared.lock() {
                g.is_converting = false;
                g.is_done = false;
                g.is_error = true;
                g.error_title = format!("Lỗi xử lý {}", file_name);
                g.error_detail = e;
                g.error_collapsed = format!("Lỗi xử lý {}", file_name);
                g.error_is_nvenc = use_nvenc;
            }
            rev.fetch_add(1, Ordering::Release);
        }
    }
}

fn run_ffmpeg_worker(
    shared: Arc<Mutex<FfmpegSnapshot>>,
    rev: Arc<AtomicU64>,
    rx: Receiver<FfmpegCommand>,
) {
    let mut ffmpeg_path = find_ffmpeg();
    let mut rec_format = RecordFormat::Mp4;
    let mut preset = QuickPreset::ConvertMp4;
    let mut output_format = OutputFormat::Mp4;
    let mut codec = VideoCodec::H264;
    let mut use_nvenc = false;

    let mut queue: Vec<QueueItem> = Vec::new();
    let mut last_failed_items: Vec<QueueItem> = Vec::new();
    let mut batch: Option<BatchState> = None;
    let mut active_job: Option<ActiveJob> = None;

    let mut rec_child: Option<(
        Child,
        Instant,
        Instant,
        PathBuf,
        Option<platform::RecordingBorderHandle>,
    )> = None;

    if let Ok(mut g) = shared.lock() {
        g.tools_installed = ffmpeg_path.is_some();
        g.status_text = if ffmpeg_path.is_some() {
            "Sẵn sàng · Kéo thả video hoặc audio".to_string()
        } else {
            "Thiếu ffmpeg.exe · Nhấn Cài FFmpeg (1-click)".to_string()
        };
    }
    rev.fetch_add(1, Ordering::Release);

    loop {
        // 1. Update live recording timer & disk guard
        let mut disk_low_stop = false;
        if let Some((ref mut child, started, ref mut last_disk_check, ref out_path, _)) = rec_child
        {
            if let Ok(Some(_)) = child.try_wait() {
                let name = out_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("recording")
                    .to_string();
                let full = out_path.to_string_lossy().to_string();
                if let Some((_, _, _, _, Some(border))) = rec_child.take() {
                    border.close();
                }
                if let Ok(mut g) = shared.lock() {
                    g.is_recording = false;
                    g.record_elapsed_sec = 0;
                    g.last_output_path = full;
                    g.status_text = format!("Đã lưu: {}", name);
                }
                rev.fetch_add(1, Ordering::Release);
            } else {
                let elapsed_sec = started.elapsed().as_secs() as u32;
                let mut changed = false;
                if let Ok(mut g) = shared.lock() {
                    if g.record_elapsed_sec != elapsed_sec {
                        g.record_elapsed_sec = elapsed_sec;
                        changed = true;
                    }
                }
                if changed {
                    rev.fetch_add(1, Ordering::Release);
                }
                if last_disk_check.elapsed() >= Duration::from_secs(5) {
                    *last_disk_check = Instant::now();
                    if let Some(free) = platform::available_disk_space_bytes(out_path) {
                        if free < MIN_RUNTIME_FREE_DISK_BYTES {
                            disk_low_stop = true;
                        }
                    }
                }
            }
        }
        if disk_low_stop {
            if let Some((mut child, _, _, out_path, border)) = rec_child.take() {
                if let Some(b) = border {
                    b.close();
                }
                stop_recording_gracefully(&mut child);
                if let Ok(mut g) = shared.lock() {
                    g.is_recording = false;
                    g.record_elapsed_sec = 0;
                    g.last_output_path = out_path.to_string_lossy().to_string();
                    g.status_text = "Tự dừng quay: ổ đĩa sắp đầy (<256 MB)".to_string();
                }
                rev.fetch_add(1, Ordering::Release);
            }
        }

        // 2. Poll active conversion job
        let mut job_done: Option<bool> = None;
        if let Some(ref mut job) = active_job {
            if let Ok(Some(status)) = job.child.try_wait() {
                job_done = Some(status.success());
            }
        }
        if let Some(ok) = job_done {
            if let Some(job) = active_job.take() {
                if ok {
                    let out_size = std::fs::metadata(&job.out_path)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    if let Some(ref mut b) = batch {
                        b.completed += 1;
                        b.total_in_bytes = b.total_in_bytes.saturating_add(job.item.size_bytes);
                        b.total_out_bytes = b.total_out_bytes.saturating_add(out_size);
                        b.last_out_path = job.out_path.clone();
                    }
                    if let Some(ref ff) = ffmpeg_path {
                        start_next_in_batch(
                            ff,
                            &mut batch,
                            &mut active_job,
                            preset,
                            output_format,
                            codec,
                            use_nvenc,
                            &shared,
                            &rev,
                        );
                    }
                } else {
                    let _ = std::fs::remove_file(&job.out_path);
                    let err_line = job
                        .last_stderr
                        .lock()
                        .map(|s| s.clone())
                        .unwrap_or_default();
                    let err_lower = err_line.to_ascii_lowercase();
                    let nvenc_err = use_nvenc
                        && (err_lower.contains("nvenc")
                            || err_lower.contains("driver")
                            || err_lower.contains("cuda")
                            || err_lower.contains("codec")
                            || err_lower.contains("encoder")
                            || err_line.is_empty());

                    if let Some(b) = batch.take() {
                        last_failed_items = b.all_items;
                    } else {
                        last_failed_items = vec![job.item.clone()];
                    }

                    if let Ok(mut g) = shared.lock() {
                        g.is_converting = false;
                        g.is_done = false;
                        g.is_error = true;
                        g.error_is_nvenc = nvenc_err;
                        g.error_collapsed = format!("Lỗi xử lý {}", job.item.file_name);
                        if nvenc_err {
                            g.error_title = "Thiếu ffmpeg.exe hoặc lỗi codec NVENC".to_string();
                            g.error_detail =
                                "Thử chuyển sang H.264 CPU hoặc tải lại binary".to_string();
                        } else {
                            g.error_title = format!("Lỗi xử lý {}", job.item.file_name);
                            g.error_detail = if err_line.is_empty() {
                                "Thử chuyển sang H.264 CPU hoặc tải lại binary".to_string()
                            } else {
                                err_line.chars().take(90).collect()
                            };
                        }
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
            }
        }

        // 3. Sleep with 0 wakeups when idle; poll 150ms when recording/converting
        let cmd_res = if rec_child.is_none() && active_job.is_none() {
            rx.recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(Duration::from_millis(150))
        };

        match cmd_res {
            Ok(FfmpegCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some((mut child, _, _, _, border)) = rec_child.take() {
                    if let Some(b) = border {
                        b.close();
                    }
                    stop_recording_gracefully(&mut child);
                }
                if let Some(mut job) = active_job.take() {
                    let _ = job.child.kill();
                    let _ = job.child.wait();
                    let _ = std::fs::remove_file(&job.out_path);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(cmd) => match cmd {
                FfmpegCommand::InstallTools | FfmpegCommand::ReinstallTools => {
                    let is_reinstall = matches!(cmd, FfmpegCommand::ReinstallTools);
                    if !is_reinstall && ffmpeg_path.is_some() {
                        continue;
                    }
                    if let Ok(mut g) = shared.lock() {
                        g.tools_installed = false;
                        g.is_error = false;
                        g.is_done = false;
                        g.is_installing = true;
                        g.status_text = "Đang tải lại ffmpeg.exe (~75 MB)...".to_string();
                    }
                    rev.fetch_add(1, Ordering::Release);
                    match install_ffmpeg_windows(&shared, &rev) {
                        Ok(()) => {
                            ffmpeg_path = find_ffmpeg();
                            if let Ok(mut g) = shared.lock() {
                                g.tools_installed = ffmpeg_path.is_some();
                                g.is_installing = false;
                                g.is_error = false;
                                g.status_text = "Đã cài FFmpeg · Sẵn sàng xử lý".to_string();
                            }
                            rev.fetch_add(1, Ordering::Release);
                        }
                        Err(e) => {
                            if let Ok(mut g) = shared.lock() {
                                g.tools_installed = ffmpeg_path.is_some();
                                g.is_installing = false;
                                g.status_text = e;
                            }
                            rev.fetch_add(1, Ordering::Release);
                        }
                    }
                }
                FfmpegCommand::SetRecordFormat(fmt) => {
                    rec_format = fmt;
                    if let Ok(mut g) = shared.lock() {
                        g.record_format = fmt;
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::SetPreset(p) => {
                    preset = p;
                    match p {
                        QuickPreset::ConvertMp4 | QuickPreset::Compress => {
                            if output_format == OutputFormat::Mp3 {
                                output_format = OutputFormat::Mp4;
                            }
                        }
                        QuickPreset::ExtractMp3 => {
                            output_format = OutputFormat::Mp3;
                        }
                        QuickPreset::MakeGif => {}
                    }
                    if let Ok(mut g) = shared.lock() {
                        g.preset = preset;
                        g.output_format = output_format;
                        sync_queue_preview(&mut g, &queue, preset, output_format);
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::SetOutputFormat(fmt) => {
                    output_format = fmt;
                    if fmt == OutputFormat::Mp3 {
                        preset = QuickPreset::ExtractMp3;
                    } else if preset == QuickPreset::ExtractMp3 || preset == QuickPreset::MakeGif {
                        preset = QuickPreset::ConvertMp4;
                    }
                    if let Ok(mut g) = shared.lock() {
                        g.preset = preset;
                        g.output_format = output_format;
                        sync_queue_preview(&mut g, &queue, preset, output_format);
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::SetCodec(c) => {
                    codec = c;
                    if let Ok(mut g) = shared.lock() {
                        g.codec = codec;
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::ToggleNvenc => {
                    use_nvenc = !use_nvenc;
                    if let Ok(mut g) = shared.lock() {
                        g.use_nvenc = use_nvenc;
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::EnqueueFiles(paths) => {
                    let mut added = 0usize;
                    for raw in paths {
                        let pb = PathBuf::from(&raw);
                        if !pb.is_file() {
                            continue;
                        }
                        if queue.iter().any(|q| q.path == pb) {
                            continue;
                        }
                        let file_name = pb
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("media")
                            .to_string();
                        let size_bytes = std::fs::metadata(&pb).map(|m| m.len()).unwrap_or(0);
                        queue.push(QueueItem {
                            path: pb,
                            file_name,
                            size_bytes,
                        });
                        added += 1;
                    }
                    if added > 0 {
                        if let Ok(mut g) = shared.lock() {
                            g.is_done = false;
                            g.is_error = false;
                            sync_queue_preview(&mut g, &queue, preset, output_format);
                        }
                        rev.fetch_add(1, Ordering::Release);
                    }
                }
                FfmpegCommand::ClearQueue => {
                    queue.clear();
                    if let Ok(mut g) = shared.lock() {
                        g.is_done = false;
                        g.is_error = false;
                        sync_queue_preview(&mut g, &queue, preset, output_format);
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::StartQueue => {
                    let Some(ref ff) = ffmpeg_path else {
                        if let Ok(mut g) = shared.lock() {
                            g.is_error = true;
                            g.error_is_nvenc = true;
                            g.error_title = "Thiếu ffmpeg.exe hoặc lỗi codec NVENC".to_string();
                            g.error_detail =
                                "Thử chuyển sang H.264 CPU hoặc tải lại binary".to_string();
                            g.error_collapsed = "Thiếu ffmpeg.exe".to_string();
                        }
                        rev.fetch_add(1, Ordering::Release);
                        continue;
                    };
                    if active_job.is_some() || queue.is_empty() {
                        continue;
                    }
                    let items = std::mem::take(&mut queue);
                    let total = items.len();
                    batch = Some(BatchState {
                        pending: items.clone(),
                        all_items: items,
                        total,
                        completed: 0,
                        total_in_bytes: 0,
                        total_out_bytes: 0,
                        last_out_path: PathBuf::new(),
                    });
                    if let Ok(mut g) = shared.lock() {
                        sync_queue_preview(&mut g, &queue, preset, output_format);
                    }
                    start_next_in_batch(
                        ff,
                        &mut batch,
                        &mut active_job,
                        preset,
                        output_format,
                        codec,
                        use_nvenc,
                        &shared,
                        &rev,
                    );
                }
                FfmpegCommand::CancelConversion => {
                    if let Some(mut job) = active_job.take() {
                        let _ = job.child.kill();
                        let _ = job.child.wait();
                        let _ = std::fs::remove_file(&job.out_path);
                    }
                    batch = None;
                    if let Ok(mut g) = shared.lock() {
                        g.is_converting = false;
                        g.progress = 0.0;
                        g.progress_pct = 0;
                        g.status_text = "Đã hủy render".to_string();
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::RetryFailed | FfmpegCommand::RetryWithCpu => {
                    if matches!(cmd, FfmpegCommand::RetryWithCpu) {
                        use_nvenc = false;
                        if let Ok(mut g) = shared.lock() {
                            g.use_nvenc = false;
                        }
                    }
                    let Some(ref ff) = ffmpeg_path else {
                        continue;
                    };
                    if active_job.is_some() {
                        continue;
                    }
                    let items = if !last_failed_items.is_empty() {
                        std::mem::take(&mut last_failed_items)
                    } else if !queue.is_empty() {
                        std::mem::take(&mut queue)
                    } else {
                        continue;
                    };
                    let total = items.len();
                    batch = Some(BatchState {
                        pending: items.clone(),
                        all_items: items,
                        total,
                        completed: 0,
                        total_in_bytes: 0,
                        total_out_bytes: 0,
                        last_out_path: PathBuf::new(),
                    });
                    start_next_in_batch(
                        ff,
                        &mut batch,
                        &mut active_job,
                        preset,
                        output_format,
                        codec,
                        use_nvenc,
                        &shared,
                        &rev,
                    );
                }
                FfmpegCommand::DismissStatus => {
                    if let Ok(mut g) = shared.lock() {
                        g.is_done = false;
                        g.is_error = false;
                        sync_queue_preview(&mut g, &queue, preset, output_format);
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
                FfmpegCommand::ToggleRecord | FfmpegCommand::ToggleRegionRecord => {
                    let is_region = matches!(cmd, FfmpegCommand::ToggleRegionRecord);
                    if let Some((mut child, _, _, out_path, border)) = rec_child.take() {
                        if let Some(b) = border {
                            b.close();
                        }
                        if let Ok(mut g) = shared.lock() {
                            g.status_text = "Đang hoàn tất video quay...".to_string();
                        }
                        rev.fetch_add(1, Ordering::Release);
                        stop_recording_gracefully(&mut child);
                        let name = out_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("recording")
                            .to_string();
                        if let Ok(mut g) = shared.lock() {
                            g.is_recording = false;
                            g.record_elapsed_sec = 0;
                            g.last_output_path = out_path.to_string_lossy().to_string();
                            g.status_text = format!("Đã lưu: {}", name);
                        }
                        rev.fetch_add(1, Ordering::Release);
                    } else if let Some(ref ff) = ffmpeg_path {
                        let region = if is_region {
                            if let Ok(mut g) = shared.lock() {
                                g.status_text = "Kéo chọn vùng quay (Esc để hủy)...".to_string();
                            }
                            rev.fetch_add(1, Ordering::Release);
                            match platform::select_screen_region_native() {
                                Some(r) => Some(r),
                                None => {
                                    if let Ok(mut g) = shared.lock() {
                                        g.status_text = "Đã hủy chọn vùng quay".to_string();
                                    }
                                    rev.fetch_add(1, Ordering::Release);
                                    continue;
                                }
                            }
                        } else {
                            None
                        };

                        match spawn_recording_process(ff, rec_format, region) {
                            Ok((child, out_path, border, filename)) => {
                                let now = Instant::now();
                                rec_child = Some((child, now, now, out_path, border));
                                if let Ok(mut g) = shared.lock() {
                                    g.is_recording = true;
                                    g.record_elapsed_sec = 0;
                                    g.status_text = if let Some((_, _, w, h)) = region {
                                        format!(
                                            "Quay vùng {}×{} {} · Win+Shift+R để dừng",
                                            (w & !1).max(16),
                                            (h & !1).max(16),
                                            rec_format.label()
                                        )
                                    } else {
                                        format!("Đang quay {} · {}", rec_format.label(), filename)
                                    };
                                }
                                rev.fetch_add(1, Ordering::Release);
                            }
                            Err(e) => {
                                if let Ok(mut g) = shared.lock() {
                                    g.status_text = e;
                                }
                                rev.fetch_add(1, Ordering::Release);
                            }
                        }
                    } else {
                        if let Ok(mut g) = shared.lock() {
                            g.status_text = "Cài FFmpeg trước để quay màn hình!".to_string();
                        }
                        rev.fetch_add(1, Ordering::Release);
                    }
                }
                FfmpegCommand::Shutdown => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_recording_time_and_output_paths() {
        assert_eq!(format_rec_time(0), "00:00");
        assert_eq!(format_rec_time(75), "01:15");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(184 * 1024 * 1024), "184 MB");

        let src = Path::new("C:\\Videos\\demo.mov");
        assert_eq!(
            build_output_path_for(src, QuickPreset::ConvertMp4, OutputFormat::Mp4),
            PathBuf::from("C:\\Videos\\demo.mp4")
        );
        assert_eq!(
            build_output_path_for(src, QuickPreset::Compress, OutputFormat::Mp4),
            PathBuf::from("C:\\Videos\\demo_compressed.mp4")
        );
        assert_eq!(
            build_output_path_for(src, QuickPreset::ExtractMp3, OutputFormat::Mp3),
            PathBuf::from("C:\\Videos\\demo.mp3")
        );
        assert_eq!(
            build_output_path_for(src, QuickPreset::MakeGif, OutputFormat::Mp4),
            PathBuf::from("C:\\Videos\\demo.gif")
        );
    }

    #[test]
    fn parses_ffmpeg_duration_and_speed() {
        let line = "  Duration: 00:01:30.50, start: 0.000000, bitrate: 15000 kb/s";
        assert_eq!(parse_duration_us(line), Some(90_500_000));
        assert_eq!(parse_duration_us("Duration: N/A"), None);
        assert_eq!(parse_speed_x("2.41x"), Some(2.41));
        assert_eq!(parse_speed_x("N/A"), None);
    }

    #[test]
    fn formats_render_meta_and_estimates_live_size() {
        let bytes_184mb = 184 * 1024 * 1024;
        let bytes_24mb = 24 * 1024 * 1024;
        assert_eq!(
            build_live_render_meta(
                bytes_184mb,
                None,
                QuickPreset::Compress,
                OutputFormat::Mp4,
                VideoCodec::H264
            ),
            "H.264 · Đang nén 184 MB → ~24 MB"
        );
        assert_eq!(
            build_live_render_meta(
                bytes_184mb,
                Some(bytes_24mb),
                QuickPreset::Compress,
                OutputFormat::Mp4,
                VideoCodec::H264
            ),
            "H.264 · Đang nén 184 MB → ~24.0 MB"
        );
        assert_eq!(
            build_live_render_meta(
                bytes_184mb,
                None,
                QuickPreset::ConvertMp4,
                OutputFormat::Mp4,
                VideoCodec::H265
            ),
            "H.265 · Chuyển 184 MB → MP4"
        );
    }
}
