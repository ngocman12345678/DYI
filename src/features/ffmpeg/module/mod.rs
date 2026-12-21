use std::io::Write;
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
pub enum ConvertPreset {
    CompressMp4 = 0,
    ExtractMp3 = 1,
    ToGif = 2,
}

impl ConvertPreset {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::ExtractMp3,
            2 => Self::ToGif,
            _ => Self::CompressMp4,
        }
    }
}

#[derive(Debug, Clone)]
pub enum FfmpegCommand {
    InstallTools,
    SetRecordFormat(RecordFormat),
    ToggleRecord,
    ToggleRegionRecord,
    ConvertFile { path: String, preset: ConvertPreset },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegSnapshot {
    pub tools_installed: bool,
    pub is_installing: bool,
    pub is_recording: bool,
    pub is_converting: bool,
    pub record_format: RecordFormat,
    pub record_elapsed_sec: u32,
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
            record_format: RecordFormat::Mp4,
            record_elapsed_sec: 0,
            status_text: "Ready · Record screen or convert media".to_string(),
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

fn tools_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab").join("tools").join("ffmpeg");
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
        g.status_text = "Downloading FFmpeg (fast curl)...".to_string();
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

    if status.success() && find_ffmpeg().is_some() {
        Ok(())
    } else {
        Err("Failed to download FFmpeg (check internet)".to_string())
    }
}

#[cfg(not(windows))]
fn install_ffmpeg_windows(
    _shared: &Arc<Mutex<FfmpegSnapshot>>,
    _rev: &Arc<AtomicU64>,
) -> Result<(), String> {
    Err("Auto-install is supported on Windows; install ffmpeg via package manager".to_string())
}

fn build_output_path(input: &Path, preset: ConvertPreset) -> PathBuf {
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    match preset {
        ConvertPreset::CompressMp4 => parent.join(format!("{}_compressed.mp4", stem)),
        ConvertPreset::ExtractMp3 => parent.join(format!("{}.mp3", stem)),
        ConvertPreset::ToGif => parent.join(format!("{}.gif", stem)),
    }
}

fn stop_recording_gracefully(child: &mut Child) {
    // Send 'q\n' to ffmpeg stdin so MP4 moov atom is finalized cleanly!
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
    let prefix = if region.is_some() { "rec_region_" } else { "rec_" };
    let filename = format!("{}{}.{}", prefix, ts, rec_format.ext());
    let out_dir = FfmpegController::recordings_dir();
    if let Some(free) = platform::available_disk_space_bytes(&out_dir) {
        if free < MIN_START_FREE_DISK_BYTES {
            return Err("Low disk space (<512 MB free) — recording blocked".to_string());
        }
    }
    let out_path = out_dir.join(&filename);

    let mut c = hidden_cmd(ff);
    c.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Normalize region to even dimensions (required by libx264 yuv420p)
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
            Err(format!("FFmpeg record failed: {}", e))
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
    let mut rec_child: Option<(
        Child,
        Instant,
        Instant,
        PathBuf,
        Option<platform::RecordingBorderHandle>,
    )> = None;
    let mut conv_child: Option<(Child, PathBuf, String)> = None;

    if let Ok(mut g) = shared.lock() {
        g.tools_installed = ffmpeg_path.is_some();
        g.status_text = if ffmpeg_path.is_some() {
            "Ready · Record screen (Win+Shift+R region) or convert".to_string()
        } else {
            "Click Install FFmpeg (1-click) to enable Recording & Convert".to_string()
        };
    }
    rev.fetch_add(1, Ordering::Release);

    loop {
        // 1. Update live recording timer & guard against filling the disk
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
                    g.status_text = format!("Saved: {}", name);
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
                    g.status_text = "Auto-stopped: low disk space (<256 MB free)".to_string();
                }
                rev.fetch_add(1, Ordering::Release);
            }
        }

        // 2. Poll non-blocking conversion child process
        if let Some((ref mut child, ref out_path, ref out_name)) = conv_child {
            if let Ok(Some(status)) = child.try_wait() {
                let ok = status.success();
                let full = out_path.to_string_lossy().to_string();
                let name = out_name.clone();
                if !ok {
                    let _ = std::fs::remove_file(out_path);
                }
                conv_child = None;
                if let Ok(mut g) = shared.lock() {
                    g.is_converting = false;
                    if ok {
                        g.last_output_path = full;
                        g.status_text = format!("Done: {}", name);
                    } else {
                        g.status_text = format!("Convert failed for {}", name);
                    }
                }
                rev.fetch_add(1, Ordering::Release);
            }
        }

        // 3. Block with 0 wakeups/sec when idle; poll every 250ms only while recording/converting
        let cmd_res = if rec_child.is_none() && conv_child.is_none() {
            rx.recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(Duration::from_millis(250))
        };

        match cmd_res {
            Ok(FfmpegCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some((mut child, _, _, _, border)) = rec_child.take() {
                    if let Some(b) = border {
                        b.close();
                    }
                    stop_recording_gracefully(&mut child);
                }
                if let Some((mut child, out_path, _)) = conv_child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&out_path);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(cmd) => match cmd {
                FfmpegCommand::InstallTools => {
                    if ffmpeg_path.is_some() {
                        continue;
                    }
                    match install_ffmpeg_windows(&shared, &rev) {
                        Ok(()) => {
                            ffmpeg_path = find_ffmpeg();
                            if let Ok(mut g) = shared.lock() {
                                g.tools_installed = ffmpeg_path.is_some();
                                g.is_installing = false;
                                g.status_text =
                                    "FFmpeg installed! Ready to record or convert.".to_string();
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
                FfmpegCommand::SetRecordFormat(fmt) => {
                    rec_format = fmt;
                    if let Ok(mut g) = shared.lock() {
                        g.record_format = fmt;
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
                            g.status_text = "Finalizing recording...".to_string();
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
                            g.status_text = format!("Saved: {}", name);
                        }
                        rev.fetch_add(1, Ordering::Release);
                    } else if let Some(ref ff) = ffmpeg_path {
                        let region = if is_region {
                            if let Ok(mut g) = shared.lock() {
                                g.status_text =
                                    "Drag to select recording region (Esc to cancel)...".to_string();
                            }
                            rev.fetch_add(1, Ordering::Release);
                            match platform::select_screen_region_native() {
                                Some(r) => Some(r),
                                None => {
                                    if let Ok(mut g) = shared.lock() {
                                        g.status_text = "Region selection cancelled".to_string();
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
                                            "REC {}x{} {} · Win+Shift+R to stop",
                                            (w & !1).max(16),
                                            (h & !1).max(16),
                                            rec_format.label()
                                        )
                                    } else {
                                        format!("Recording {} · {}", rec_format.label(), filename)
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
                            g.status_text = "Install FFmpeg first to record!".to_string();
                        }
                        rev.fetch_add(1, Ordering::Release);
                    }
                }
                FfmpegCommand::ConvertFile { path, preset } => {
                    let Some(ref ff) = ffmpeg_path else {
                        continue;
                    };
                    if conv_child.is_some() {
                        if let Ok(mut g) = shared.lock() {
                            g.status_text = "Already converting another file...".to_string();
                        }
                        rev.fetch_add(1, Ordering::Release);
                        continue;
                    }
                    let in_path = PathBuf::from(&path);
                    let out_path = build_output_path(&in_path, preset);
                    if let Some(free) = platform::available_disk_space_bytes(&out_path) {
                        if free < MIN_START_FREE_DISK_BYTES {
                            if let Ok(mut g) = shared.lock() {
                                g.status_text =
                                    "Low disk space (<512 MB free) — convert blocked".to_string();
                            }
                            rev.fetch_add(1, Ordering::Release);
                            continue;
                        }
                    }
                    let out_name = out_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("output")
                        .to_string();

                    let preset_label = match preset {
                        ConvertPreset::CompressMp4 => "Compressing MP4",
                        ConvertPreset::ExtractMp3 => "Extracting MP3",
                        ConvertPreset::ToGif => "Creating GIF",
                    };

                    let mut c = hidden_cmd(ff);
                    c.stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    c.arg("-y").arg("-i").arg(&in_path);

                    match preset {
                        ConvertPreset::CompressMp4 => {
                            c.args([
                                "-c:v",
                                "libx264",
                                "-preset",
                                "fast",
                                "-crf",
                                "28",
                                "-c:a",
                                "aac",
                                "-b:a",
                                "128k",
                                "-movflags",
                                "+faststart",
                            ]);
                        }
                        ConvertPreset::ExtractMp3 => {
                            c.args(["-vn", "-c:a", "libmp3lame", "-q:a", "2"]);
                        }
                        ConvertPreset::ToGif => {
                            c.args(["-vf", "fps=12,scale=640:-1:flags=lanczos"]);
                        }
                    }
                    c.arg(&out_path);

                    match c.spawn() {
                        Ok(child) => {
                            platform::assign_child_to_job(&child);
                            conv_child = Some((child, out_path, out_name.clone()));
                            if let Ok(mut g) = shared.lock() {
                                g.is_converting = true;
                                g.status_text = format!("{}: {}...", preset_label, out_name);
                            }
                        }
                        Err(e) => {
                            if let Ok(mut g) = shared.lock() {
                                g.is_converting = false;
                                g.status_text = format!("Convert launch failed: {}", e);
                            }
                        }
                    }
                    rev.fetch_add(1, Ordering::Release);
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

        let src = Path::new("C:\\Videos\\demo.mov");
        assert_eq!(
            build_output_path(src, ConvertPreset::CompressMp4),
            PathBuf::from("C:\\Videos\\demo_compressed.mp4")
        );
        assert_eq!(
            build_output_path(src, ConvertPreset::ExtractMp3),
            PathBuf::from("C:\\Videos\\demo.mp3")
        );
        assert_eq!(
            build_output_path(src, ConvertPreset::ToGif),
            PathBuf::from("C:\\Videos\\demo.gif")
        );
    }
}
