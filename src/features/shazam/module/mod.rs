//! Pure-Rust Shazam music recognition controller (zero Slint imports).
//! Coordinates WASAPI audio capture (PC Audio Loopback or Mic), acoustic fingerprinting,
//! progressive Shazam API recognition, and recent track history.

pub mod api;
pub mod audio;
pub mod fingerprint;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use api::percent_encode_query;
pub use audio::AudioSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShazamHistoryItem {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub release_year: String,
    pub genre: String,
    pub lyrics_snippet: String,
    pub lyrics_time_label: String,
    pub shazam_url: String,
    pub apple_music_url: String,
    pub cover_url: String,
    pub source_label: String,
    pub matched_at_epoch: i64,
    pub time_label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShazamSnapshot {
    pub is_listening: bool,
    pub is_matching: bool,
    pub source: AudioSource,
    pub progress: f32,
    pub elapsed_secs: u32,
    pub remaining_secs: u32,
    pub audio_level: f32,
    pub live_db_text: String,
    pub device_loopback_name: String,
    pub device_mic_name: String,
    pub auto_save_history: bool,
    pub status_text: String,
    pub has_result: bool,
    pub not_found: bool,
    pub has_error: bool,
    pub error_title: String,
    pub error_detail: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub release_year: String,
    pub genre: String,
    pub lyrics_snippet: String,
    pub lyrics_time_label: String,
    pub shazam_url: String,
    pub apple_music_url: String,
    pub cover_rgba: Arc<Vec<u8>>,
    pub cover_w: u32,
    pub cover_h: u32,
    pub cover_version: u64,
    pub history: Vec<ShazamHistoryItem>,
}

impl Default for ShazamSnapshot {
    fn default() -> Self {
        Self {
            is_listening: false,
            is_matching: false,
            source: AudioSource::SystemLoopback,
            progress: 0.0,
            elapsed_secs: 0,
            remaining_secs: 2,
            audio_level: 0.0,
            live_db_text: "-60 dB".to_string(),
            device_loopback_name: "Loa máy tính (WASAPI Loopback)".to_string(),
            device_mic_name: "Microphone (Mặc định)".to_string(),
            auto_save_history: true,
            status_text: "Nhấn để lắng nghe & nhận diện nhạc".to_string(),
            has_result: false,
            not_found: false,
            has_error: false,
            error_title: String::new(),
            error_detail: String::new(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            release_year: String::new(),
            genre: String::new(),
            lyrics_snippet: String::new(),
            lyrics_time_label: String::new(),
            shazam_url: String::new(),
            apple_music_url: String::new(),
            cover_rgba: Arc::new(Vec::new()),
            cover_w: 0,
            cover_h: 0,
            cover_version: 0,
            history: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ShazamCommand {
    StartListen,
    StopListen,
    SetSource(AudioSource),
    SetAutoSaveHistory(bool),
    ProbeDevices,
    SelectHistory(usize),
    ClearHistory,
    DismissStatus,
}

pub fn format_relative_time(epoch_secs: i64, now_epoch: i64) -> String {
    if epoch_secs <= 0 {
        return "Vừa xong".to_string();
    }
    let diff = now_epoch.saturating_sub(epoch_secs);
    if diff < 60 {
        "Vừa xong".to_string()
    } else if diff < 3600 {
        format!("{} phút trước", (diff / 60).max(1))
    } else if diff < 86_400 {
        chrono::DateTime::from_timestamp(epoch_secs, 0)
            .map(|dt| {
                let local = dt.with_timezone(&chrono::Local);
                format!("Hôm nay, {}", local.format("%H:%M"))
            })
            .unwrap_or_else(|| format!("{} giờ trước", diff / 3600))
    } else if diff < 172_800 {
        "Hôm qua".to_string()
    } else {
        chrono::DateTime::from_timestamp(epoch_secs, 0)
            .map(|dt| dt.with_timezone(&chrono::Local).format("%d/%m").to_string())
            .unwrap_or_else(|| format!("{} ngày trước", diff / 86_400))
    }
}

fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn history_file_path() -> PathBuf {
    crate::core::config::data_dir().join("shazam_history.tsv")
}

fn esc_tsv(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "")
}

fn unesc_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn load_persisted_history() -> Vec<ShazamHistoryItem> {
    let Ok(content) = std::fs::read_to_string(history_file_path()) else {
        return Vec::new();
    };
    let now = now_epoch_secs();
    let mut out = Vec::new();
    for line in content.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let title = unesc_tsv(cols[0]);
        if title.is_empty() {
            continue;
        }
        let matched_at_epoch = cols[11].parse::<i64>().unwrap_or(0);
        out.push(ShazamHistoryItem {
            title,
            artist: unesc_tsv(cols[1]),
            album: unesc_tsv(cols[2]),
            release_year: unesc_tsv(cols[3]),
            genre: unesc_tsv(cols[4]),
            lyrics_snippet: unesc_tsv(cols[5]),
            lyrics_time_label: unesc_tsv(cols[6]),
            shazam_url: unesc_tsv(cols[7]),
            apple_music_url: unesc_tsv(cols[8]),
            cover_url: unesc_tsv(cols[9]),
            source_label: unesc_tsv(cols[10]),
            matched_at_epoch,
            time_label: format_relative_time(matched_at_epoch, now),
        });
        if out.len() >= 30 {
            break;
        }
    }
    out
}

fn save_persisted_history(items: &[ShazamHistoryItem]) {
    let mut buf = String::new();
    for h in items.iter().take(30) {
        buf.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            esc_tsv(&h.title),
            esc_tsv(&h.artist),
            esc_tsv(&h.album),
            esc_tsv(&h.release_year),
            esc_tsv(&h.genre),
            esc_tsv(&h.lyrics_snippet),
            esc_tsv(&h.lyrics_time_label),
            esc_tsv(&h.shazam_url),
            esc_tsv(&h.apple_music_url),
            esc_tsv(&h.cover_url),
            esc_tsv(&h.source_label),
            h.matched_at_epoch,
        ));
    }
    let _ = std::fs::write(history_file_path(), buf);
}

struct StateSignal {
    dirty: AtomicBool,
    on_result: Box<dyn Fn() + Send + Sync>,
}

impl StateSignal {
    fn mark(&self) {
        self.dirty.store(true, Ordering::Release);
    }
}

pub struct ShazamController {
    latest: Arc<Mutex<ShazamSnapshot>>,
    tx: Sender<ShazamCommand>,
    cancel_flag: Arc<AtomicBool>,
    live_level_bits: Arc<AtomicU32>,
    live_progress_bits: Arc<AtomicU32>,
    live_elapsed_secs: Arc<AtomicU32>,
    live_db_bits: Arc<AtomicU32>,
    live_bands_bits: Arc<[AtomicU32; 6]>,
    state_dirty: Arc<StateSignal>,
}

impl ShazamController {
    #[cfg(test)]
    pub fn start() -> Self {
        Self::with_result_handler(|| {})
    }

    pub fn with_result_handler(on_result: impl Fn() + Send + Sync + 'static) -> Self {
        let mut initial = ShazamSnapshot::default();
        if !cfg!(test) {
            initial.history = load_persisted_history();
        }
        let latest = Arc::new(Mutex::new(initial));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let live_level_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let live_progress_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let live_elapsed_secs = Arc::new(AtomicU32::new(0));
        let live_db_bits = Arc::new(AtomicU32::new((-60.0_f32).to_bits()));
        let live_bands_bits = Arc::new([
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
        ]);
        let state_dirty = Arc::new(StateSignal { dirty: AtomicBool::new(true), on_result: Box::new(on_result) });
        let (tx, rx) = mpsc::channel::<ShazamCommand>();

        let shared = latest.clone();
        let cancel = cancel_flag.clone();
        let lvl = live_level_bits.clone();
        let prog = live_progress_bits.clone();
        let elapsed = live_elapsed_secs.clone();
        let db_bits = live_db_bits.clone();
        let bands = live_bands_bits.clone();
        let dirty = state_dirty.clone();
        std::thread::Builder::new()
            .name("dyi-shazam".into())
            .spawn(move || {
                run_shazam_worker(shared, cancel, lvl, prog, elapsed, db_bits, bands, dirty, rx);
            })
            .ok();

        Self {
            latest,
            tx,
            cancel_flag,
            live_level_bits,
            live_progress_bits,
            live_elapsed_secs,
            live_db_bits,
            live_bands_bits,
            state_dirty,
        }
    }

    pub fn take_state_dirty(&self) -> bool {
        self.state_dirty.dirty.swap(false, Ordering::Acquire)
    }

    pub fn live_audio_level(&self) -> f32 {
        f32::from_bits(self.live_level_bits.load(Ordering::Relaxed))
    }

    pub fn live_progress(&self) -> f32 {
        f32::from_bits(self.live_progress_bits.load(Ordering::Relaxed))
    }

    pub fn live_elapsed_secs(&self) -> u32 {
        self.live_elapsed_secs.load(Ordering::Relaxed)
    }

    pub fn live_db(&self) -> f32 {
        f32::from_bits(self.live_db_bits.load(Ordering::Relaxed))
    }

    pub fn live_bands(&self) -> [f32; 6] {
        [
            f32::from_bits(self.live_bands_bits[0].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[1].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[2].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[3].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[4].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[5].load(Ordering::Relaxed)),
        ]
    }

    pub fn snapshot(&self) -> ShazamSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: ShazamCommand) {
        match &cmd {
            ShazamCommand::StartListen => {
                let Ok(mut state) = self.latest.lock() else { return };
                if state.is_listening || state.is_matching {
                    return;
                }
                self.cancel_flag.store(false, Ordering::Relaxed);
                state.is_listening = true;
                self.state_dirty.mark();
            }
            ShazamCommand::StopListen => {
                self.cancel_flag.store(true, Ordering::Relaxed);
                if let Ok(mut state) = self.latest.lock() {
                    if state.is_matching {
                        state.is_listening = false;
                        state.is_matching = false;
                        state.progress = 0.0;
                        state.status_text = "Đã dừng nghe".to_string();
                        self.state_dirty.mark();
                    }
                }
            }
            ShazamCommand::SetAutoSaveHistory(_) | ShazamCommand::ProbeDevices => {}
            ShazamCommand::SetSource(_)
            | ShazamCommand::SelectHistory(_)
            | ShazamCommand::ClearHistory
            | ShazamCommand::DismissStatus => {
                if self.latest.lock().map_or(true, |s| s.is_listening || s.is_matching) {
                    return;
                }
            }
        }
        let _ = self.tx.send(cmd);
    }

    pub fn toggle_listen(&self) {
        let listening = self
            .latest
            .lock()
            .map(|g| g.is_listening || g.is_matching)
            .unwrap_or(false);
        if listening {
            self.send(ShazamCommand::StopListen);
        } else {
            self.send(ShazamCommand::StartListen);
        }
    }

    pub fn stop(&self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_shazam_worker(
    shared: Arc<Mutex<ShazamSnapshot>>,
    cancel: Arc<AtomicBool>,
    live_level_bits: Arc<AtomicU32>,
    live_progress_bits: Arc<AtomicU32>,
    live_elapsed_secs: Arc<AtomicU32>,
    live_db_bits: Arc<AtomicU32>,
    live_bands_bits: Arc<[AtomicU32; 6]>,
    state_dirty: Arc<StateSignal>,
    rx: Receiver<ShazamCommand>,
) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            ShazamCommand::SetSource(src) => {
                if let Ok(mut g) = shared.lock() {
                    g.source = src;
                    if !g.is_listening && !g.is_matching {
                        let label = match src {
                            AudioSource::SystemLoopback => "Âm thanh PC",
                            AudioSource::Microphone => "Microphone",
                        };
                        g.status_text = format!("Sẵn sàng ({}) · Nhấn để nhận diện", label);
                    }
                }
                state_dirty.mark();
            }
            ShazamCommand::SetAutoSaveHistory(enabled) => {
                if let Ok(mut g) = shared.lock() {
                    g.auto_save_history = enabled;
                }
                state_dirty.mark();
            }
            ShazamCommand::ProbeDevices => {
                let (out_name, in_name) = audio::default_device_labels();
                let src = shared
                    .lock()
                    .map(|g| g.source)
                    .unwrap_or(AudioSource::SystemLoopback);
                let peak_opt = audio::probe_endpoint_peak(src);
                if let Ok(mut g) = shared.lock() {
                    g.device_loopback_name = out_name;
                    g.device_mic_name = in_name;
                    if let Some((peak, db)) = peak_opt {
                        g.audio_level = peak;
                        g.live_db_text = format!("{:.0} dB", db);
                        live_level_bits.store(peak.to_bits(), Ordering::Relaxed);
                        live_db_bits.store(db.to_bits(), Ordering::Relaxed);
                    }
                    let now = now_epoch_secs();
                    for h in &mut g.history {
                        if h.matched_at_epoch > 0 {
                            h.time_label = format_relative_time(h.matched_at_epoch, now);
                        }
                    }
                }
                state_dirty.mark();
            }
            ShazamCommand::StopListen => {
                cancel.store(true, Ordering::Relaxed);
                live_level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                live_progress_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                live_elapsed_secs.store(0, Ordering::Relaxed);
                for b in live_bands_bits.iter() {
                    b.store(0.0_f32.to_bits(), Ordering::Relaxed);
                }
                if let Ok(mut g) = shared.lock() {
                    g.is_listening = false;
                    g.is_matching = false;
                    g.not_found = false;
                    g.has_error = false;
                    g.audio_level = 0.0;
                    g.progress = 0.0;
                    g.elapsed_secs = 0;
                    g.status_text = "Đã dừng nghe".to_string();
                }
                state_dirty.mark();
            }
            ShazamCommand::SelectHistory(idx) => {
                let mut cover_to_fetch: Option<(String, String)> = None;
                if let Ok(mut g) = shared.lock() {
                    if let Some(item) = g.history.get(idx).cloned() {
                        g.has_result = true;
                        g.not_found = false;
                        g.has_error = false;
                        g.title = item.title.clone();
                        g.artist = item.artist;
                        g.album = item.album;
                        g.release_year = item.release_year;
                        g.genre = item.genre;
                        g.lyrics_snippet = item.lyrics_snippet;
                        g.lyrics_time_label = item.lyrics_time_label;
                        g.shazam_url = item.shazam_url;
                        g.apple_music_url = item.apple_music_url;
                        g.cover_rgba = Arc::new(Vec::new());
                        g.cover_w = 0;
                        g.cover_h = 0;
                        g.cover_version = g.cover_version.wrapping_add(1);
                        g.status_text = "Từ lịch sử nhận diện".to_string();
                        if !item.cover_url.is_empty() {
                            cover_to_fetch = Some((item.title, item.cover_url));
                        }
                    }
                }
                state_dirty.mark();
                if let Some((title_key, cover_url)) = cover_to_fetch {
                    let shared_art = shared.clone();
                    let dirty_art = state_dirty.clone();
                    std::thread::Builder::new()
                        .name("dyi-shazam-art".into())
                        .spawn(move || {
                            if let Some((rgba, w, h)) = api::fetch_cover_rgba(&cover_url) {
                                if let Ok(mut g) = shared_art.lock() {
                                    if g.title == title_key {
                                        g.cover_rgba = Arc::new(rgba);
                                        g.cover_w = w;
                                        g.cover_h = h;
                                        g.cover_version = g.cover_version.wrapping_add(1);
                                        dirty_art.mark();
                                    }
                                }
                            }
                        })
                        .ok();
                }
            }
            ShazamCommand::ClearHistory => {
                if let Ok(mut g) = shared.lock() {
                    g.history.clear();
                    if !cfg!(test) {
                        save_persisted_history(&g.history);
                    }
                }
                state_dirty.mark();
            }
            ShazamCommand::DismissStatus => {
                if let Ok(mut g) = shared.lock() {
                    g.has_result = false;
                    g.not_found = false;
                    g.has_error = false;
                    g.error_title.clear();
                    g.error_detail.clear();
                    g.status_text = "Nhấn để lắng nghe & nhận diện nhạc".to_string();
                }
                state_dirty.mark();
            }
            ShazamCommand::StartListen => {
                if cancel.load(Ordering::Relaxed) {
                    finish_status(&shared, &state_dirty, "Đã dừng nghe");
                    continue;
                }
                let source = shared.lock().map(|g| g.source).unwrap_or(AudioSource::SystemLoopback);
                perform_recognition(
                    &shared,
                    &cancel,
                    &live_level_bits,
                    &live_progress_bits,
                    &live_elapsed_secs,
                    &live_db_bits,
                    &live_bands_bits,
                    &state_dirty,
                    source,
                );
                live_level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                live_elapsed_secs.store(0, Ordering::Relaxed);
                for b in live_bands_bits.iter() {
                    b.store(0.0_f32.to_bits(), Ordering::Relaxed);
                }
                state_dirty.mark();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn perform_recognition(
    shared: &Arc<Mutex<ShazamSnapshot>>,
    cancel: &Arc<AtomicBool>,
    live_level_bits: &Arc<AtomicU32>,
    live_progress_bits: &Arc<AtomicU32>,
    live_elapsed_secs: &Arc<AtomicU32>,
    live_db_bits: &Arc<AtomicU32>,
    live_bands_bits: &Arc<[AtomicU32; 6]>,
    state_dirty: &Arc<StateSignal>,
    source: AudioSource,
) {
    live_level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
    live_progress_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
    live_elapsed_secs.store(0, Ordering::Relaxed);
    for b in live_bands_bits.iter() {
        b.store(0.0_f32.to_bits(), Ordering::Relaxed);
    }
    if let Ok(mut g) = shared.lock() {
        g.is_listening = true;
        g.is_matching = false;
        g.not_found = false;
        g.has_error = false;
        g.error_title.clear();
        g.error_detail.clear();
        g.progress = 0.0;
        g.elapsed_secs = 0;
        g.remaining_secs = 2;
        g.audio_level = 0.0;
        g.status_text = match source {
            AudioSource::SystemLoopback => "Đang lắng nghe âm thanh PC...".to_string(),
            AudioSource::Microphone => "Đang lắng nghe từ Micro...".to_string(),
        };
    }
    state_dirty.mark();

    // One early probe and at most one full-window request per session.
    let session_ids = Arc::new(api::ShazamSessionIds::new_random());
    let check1_started = std::cell::Cell::new(false);
    let matched_flag = Arc::new(AtomicBool::new(false));
    let fatal_flag = Arc::new(AtomicBool::new(false));
    let probe_handle: std::cell::RefCell<Option<std::thread::JoinHandle<Option<Instant>>>> =
        std::cell::RefCell::new(None);

    let mut retry_at = None;
    let capture_res = audio::stream_capture_audio(
        source,
        12_000,
        cancel,
        |elapsed_sec, level, db_val, bands| {
            if matched_flag.load(Ordering::Relaxed) || fatal_flag.load(Ordering::Relaxed) {
                return;
            }
            let prog = (elapsed_sec / 12.0).clamp(0.0, 0.96);
            let el_u32 = elapsed_sec.floor() as u32;
            live_level_bits.store(level.to_bits(), Ordering::Relaxed);
            live_progress_bits.store(prog.to_bits(), Ordering::Relaxed);
            live_elapsed_secs.store(el_u32, Ordering::Relaxed);
            live_db_bits.store(db_val.to_bits(), Ordering::Relaxed);
            for i in 0..6 {
                live_bands_bits[i].store(bands[i].to_bits(), Ordering::Relaxed);
            }
            if let Ok(mut g) = shared.lock() {
                if g.is_listening {
                    g.progress = prog;
                    g.elapsed_secs = el_u32;
                    g.audio_level = level;
                    g.live_db_text = format!("{:.0} dB", db_val);
                }
            }
        },
        |elapsed_sec, mono_src, src_rate, peak_rms| {
            if matched_flag.load(Ordering::Relaxed) || fatal_flag.load(Ordering::Relaxed) {
                return audio::CaptureAction::Discard;
            }
            if probe_handle.borrow().as_ref().is_some_and(|h| h.is_finished()) {
                retry_at = probe_handle.borrow_mut().take().and_then(|h| h.join().ok().flatten());
            }
            if retry_at.is_some_and(|due| Instant::now() >= due) {
                return audio::CaptureAction::Finish;
            }
            if !check1_started.get() && elapsed_sec >= 4.5 && peak_rms >= 0.0015 {
                check1_started.set(true);

                let snapshot_mono = mono_src.to_vec();
                let shared_bg = shared.clone();
                let matched_bg = matched_flag.clone();
                let fatal_bg = fatal_flag.clone();
                let dirty_bg = state_dirty.clone();
                let sess_bg = session_ids.clone();
                let cancel_bg = cancel.clone();

                let handle = std::thread::Builder::new()
                    .name("dyi-shazam-probe".into())
                    .spawn(move || {
                        let pcm_16k =
                            audio::normalize_and_resample_to_16k_i16(&snapshot_mono, src_rate);
                        match match_samples_once(
                            &shared_bg,
                            &pcm_16k,
                            &sess_bg,
                            &cancel_bg,
                            false,
                            Some(&matched_bg),
                            Some(&fatal_bg),
                            &dirty_bg,
                        ) {
                            MatchOutcome::Matched => {
                                matched_bg.store(true, Ordering::Relaxed);
                            }
                            MatchOutcome::FatalError => {
                                fatal_bg.store(true, Ordering::Relaxed);
                            }
                            MatchOutcome::RetryAt(deadline) => return Some(deadline),
                            MatchOutcome::NoMatch => {}
                        }
                        None
                    })
                    .ok();
                *probe_handle.borrow_mut() = handle;
            }
            audio::CaptureAction::Continue
        },
    );

    // If Check 1 already matched or hit 429 rate-limit, exit immediately!
    if matched_flag.load(Ordering::Relaxed) || fatal_flag.load(Ordering::Relaxed) {
        return;
    }

    let deadline = retry_at.or_else(|| probe_handle.into_inner().and_then(|h| h.join().ok().flatten()));
    if matched_flag.load(Ordering::Relaxed) || fatal_flag.load(Ordering::Relaxed) {
        return;
    }

    if cancel.load(Ordering::Relaxed) {
        finish_status(shared, state_dirty, "Đã dừng nghe");
        return;
    }
    let full_capture = match capture_res {
        Ok(out) => out,
        Err(err) => {
            if err == "Cancelled" {
                finish_status(shared, state_dirty, "Đã dừng nghe");
            } else {
                finish_error(
                    shared,
                    state_dirty,
                    "Mất kết nối mạng hoặc thiếu quyền thu âm",
                    "Kiểm tra Internet hoặc bật quyền Microphone",
                );
            }
            return;
        }
    };

    if full_capture.samples_16k.len() < 16_000 || full_capture.peak_rms < 0.0004 {
        finish_not_found(
            shared,
            state_dirty,
            "Âm thanh quá nhỏ hoặc có nhiều tạp âm",
        );
        return;
    }

    if let Ok(mut g) = shared.lock() {
        g.is_listening = false;
        g.is_matching = true;
        g.audio_level = 0.0;
        g.progress = 0.98;
        g.remaining_secs = 2;
        g.status_text = "Đang đối chiếu dấu vân tay âm thanh...".to_string();
    }
    state_dirty.mark();

    if let Some(deadline) = deadline {
        let rem_s = deadline
            .saturating_duration_since(Instant::now())
            .as_secs()
            .clamp(1, 15) as u32;
        if let Ok(mut g) = shared.lock() {
            g.remaining_secs = rem_s;
        }
        state_dirty.mark();
        if !wait_for_retry(deadline, cancel) {
            if cancel.load(Ordering::Relaxed) {
                finish_status(shared, state_dirty, "Đã dừng nghe");
            } else {
                finish_error(
                    shared,
                    state_dirty,
                    "Mất kết nối mạng hoặc thiếu quyền thu âm",
                    "Kiểm tra Internet hoặc bật quyền Microphone",
                );
            }
            return;
        }
    }
    match match_samples_once(
        shared,
        &full_capture.samples_16k,
        &session_ids,
        cancel,
        true,
        None,
        None,
        state_dirty,
    ) {
        MatchOutcome::Matched | MatchOutcome::FatalError => return,
        MatchOutcome::NoMatch | MatchOutcome::RetryAt(_) => {}
    }

    if cancel.load(Ordering::Relaxed) {
        finish_status(shared, state_dirty, "Đã dừng nghe");
    } else {
        finish_not_found(
            shared,
            state_dirty,
            "Âm thanh quá nhỏ hoặc có nhiều tạp âm",
        );
    }
}

fn wait_for_retry(deadline: Instant, cancel: &AtomicBool) -> bool {
    // Skip the second request entirely if the service asks for a long backoff.
    if deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(20) {
        return false;
    }
    while !cancel.load(Ordering::Relaxed) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return true;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(40)));
    }
    false
}

enum MatchOutcome {
    RetryAt(Instant),
    Matched,
    NoMatch,
    FatalError,
}

fn match_samples_once(
    shared: &Arc<Mutex<ShazamSnapshot>>,
    samples_16k: &[i16],
    session: &api::ShazamSessionIds,
    cancel: &AtomicBool,
    report_errors: bool,
    early_match_flag: Option<&AtomicBool>,
    early_fatal_flag: Option<&AtomicBool>,
    state_dirty: &Arc<StateSignal>,
) -> MatchOutcome {
    let sig = fingerprint::fingerprint_pcm_16k(samples_16k);
    println!(
        "[Shazam] Fingerprinted {} samples ({} ms) -> {} peaks (b0={}, b1={}, b2={}, b3={})",
        samples_16k.len(),
        sig.sample_ms(),
        sig.total_peaks(),
        sig.band_peaks[0].len(),
        sig.band_peaks[1].len(),
        sig.band_peaks[2].len(),
        sig.band_peaks[3].len(),
    );
    if sig.total_peaks() == 0 {
        return MatchOutcome::NoMatch;
    }

    if cancel.load(Ordering::Relaxed) {
        return MatchOutcome::NoMatch;
    }
    let response = api::recognize_signature_with_session(&sig, session);
    if cancel.load(Ordering::Relaxed) {
        return MatchOutcome::NoMatch;
    }
    handle_response(response, shared, state_dirty, early_match_flag, early_fatal_flag, report_errors)
}

fn handle_response(
    response: Result<api::RecognizeOutcome, api::RecognizeError>,
    shared: &Arc<Mutex<ShazamSnapshot>>,
    state_dirty: &Arc<StateSignal>,
    early_match_flag: Option<&AtomicBool>,
    early_fatal_flag: Option<&AtomicBool>,
    report_errors: bool,
) -> MatchOutcome {
    match response {
        Ok(api::RecognizeOutcome::Matched(track)) => {
            println!("[Shazam] Matched: {} - {}", track.title, track.artist);
            // Signal WASAPI to stop IMMEDIATELY before doing anything else!
            if let Some(flag) = early_match_flag {
                flag.store(true, Ordering::Relaxed);
            }
            let cover_url = track.cover_url.clone();
            let matched_title = track.title.clone();
            if let Ok(mut g) = shared.lock() {
                g.is_listening = false;
                g.is_matching = false;
                g.progress = 1.0;
                g.audio_level = 0.0;
                g.has_result = true;
                g.not_found = false;
                g.has_error = false;
                g.title = track.title.clone();
                g.artist = track.artist.clone();
                g.album = track.album.clone();
                g.release_year = track.release_year.clone();
                g.genre = track.genre.clone();
                g.lyrics_snippet = track.lyrics_snippet.clone();
                g.lyrics_time_label = track.lyrics_time_label.clone();
                g.shazam_url = track.shazam_url.clone();
                g.apple_music_url = track.apple_music_url.clone();
                g.cover_rgba = Arc::new(Vec::new());
                g.cover_w = 0;
                g.cover_h = 0;
                g.cover_version = g.cover_version.wrapping_add(1);
                g.status_text = "KHỚP 99% · SHAZAM".to_string();

                let src_label = match g.source {
                    AudioSource::SystemLoopback => "Âm thanh PC",
                    AudioSource::Microphone => "Microphone",
                }
                .to_string();
                let epoch = now_epoch_secs();
                let time_label = format_relative_time(epoch, epoch);

                if g.auto_save_history {
                    g.history
                        .retain(|h| !(h.title == track.title && h.artist == track.artist));
                    g.history.insert(
                        0,
                        ShazamHistoryItem {
                            title: track.title,
                            artist: track.artist,
                            album: track.album,
                            release_year: track.release_year,
                            genre: track.genre,
                            lyrics_snippet: track.lyrics_snippet,
                            lyrics_time_label: track.lyrics_time_label,
                            shazam_url: track.shazam_url,
                            apple_music_url: track.apple_music_url,
                            cover_url: track.cover_url,
                            source_label: src_label,
                            matched_at_epoch: epoch,
                            time_label,
                        },
                    );
                    g.history.truncate(30);
                    if !cfg!(test) {
                        save_persisted_history(&g.history);
                    }
                }
            }
            state_dirty.mark();
            (state_dirty.on_result)();

            // Fetch album art asynchronously so the Result Card pops up instantaneously!
            if !cover_url.is_empty() {
                let shared_art = shared.clone();
                let dirty_art = state_dirty.clone();
                std::thread::Builder::new()
                    .name("dyi-shazam-art".into())
                    .spawn(move || {
                        if let Some((rgba, w, h)) = api::fetch_cover_rgba(&cover_url) {
                            if let Ok(mut g) = shared_art.lock() {
                                if g.title == matched_title {
                                    g.cover_rgba = Arc::new(rgba);
                                    g.cover_w = w;
                                    g.cover_h = h;
                                    g.cover_version = g.cover_version.wrapping_add(1);
                                    dirty_art.mark();
                                }
                            }
                        }
                    })
                    .ok();
            }
            MatchOutcome::Matched
        }
        Ok(api::RecognizeOutcome::NoMatch { retry_ms }) => {
            println!("[Shazam] No match returned by server (retryms={})", retry_ms);
            MatchOutcome::RetryAt(Instant::now() + Duration::from_millis(u64::from(retry_ms)))
        }
        Err(api::RecognizeError::RateLimited) => {
            println!("[Shazam] Rate limited (HTTP 429) — aborting retries");
            if let Some(flag) = early_fatal_flag {
                flag.store(true, Ordering::Relaxed);
            }
            finish_error(
                shared,
                state_dirty,
                "Shazam tạm giới hạn (429)",
                "Đợi ~10 giây rồi thử lại",
            );
            MatchOutcome::FatalError
        }
        Err(err) => {
            let msg = err.to_string();
            println!("[Shazam] Error: {}", msg);
            if report_errors {
                finish_error(
                    shared,
                    state_dirty,
                    "Mất kết nối mạng hoặc thiếu quyền thu âm",
                    "Kiểm tra Internet hoặc bật quyền Microphone",
                );
                MatchOutcome::FatalError
            } else {
                MatchOutcome::NoMatch
            }
        }
    }
}

fn finish_status(
    shared: &Arc<Mutex<ShazamSnapshot>>,
    state_dirty: &Arc<StateSignal>,
    msg: &str,
) {
    if let Ok(mut g) = shared.lock() {
        g.is_listening = false;
        g.is_matching = false;
        g.not_found = false;
        g.has_error = false;
        g.progress = 0.0;
        g.audio_level = 0.0;
        g.has_result = false;
        g.status_text = msg.to_string();
    }
    state_dirty.mark();
}

fn finish_not_found(
    shared: &Arc<Mutex<ShazamSnapshot>>,
    state_dirty: &Arc<StateSignal>,
    detail: &str,
) {
    if let Ok(mut g) = shared.lock() {
        g.is_listening = false;
        g.is_matching = false;
        g.has_result = false;
        g.not_found = true;
        g.has_error = false;
        g.error_title = "Không tìm thấy bài hát phù hợp".to_string();
        g.error_detail = detail.to_string();
        g.progress = 0.0;
        g.audio_level = 0.0;
        g.status_text = "Không khớp bài hát nào".to_string();
    }
    state_dirty.mark();
}

fn finish_error(
    shared: &Arc<Mutex<ShazamSnapshot>>,
    state_dirty: &Arc<StateSignal>,
    title: &str,
    detail: &str,
) {
    if let Ok(mut g) = shared.lock() {
        g.is_listening = false;
        g.is_matching = false;
        g.has_result = false;
        g.not_found = false;
        g.has_error = true;
        g.error_title = title.to_string();
        g.error_detail = detail.to_string();
        g.progress = 0.0;
        g.audio_level = 0.0;
        g.status_text = title.to_string();
    }
    state_dirty.mark();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn first_match_publishes_before_waiting_for_capture_or_art() {
        let shared = Arc::new(Mutex::new(ShazamSnapshot {
            is_listening: true, ..Default::default()
        }));
        let view = shared.clone();
        let (tx, rx) = mpsc::channel();
        let signal = Arc::new(StateSignal {
            dirty: AtomicBool::new(false),
            on_result: Box::new(move || tx.send(view.try_lock().unwrap().clone()).unwrap()),
        });
        let track = api::parse_shazam_track_json(r#"{"track":{"title":"Early","subtitle":"Artist"}}"#).unwrap();
        let stop = AtomicBool::new(false);
        let outcome = handle_response(Ok(api::RecognizeOutcome::Matched(track)), &shared,
            &signal, Some(&stop), None, false);
        assert!(matches!(outcome, MatchOutcome::Matched));
        assert!(stop.load(Ordering::Relaxed));
        let shown = rx.try_recv().unwrap();
        assert!(shown.has_result && !shown.is_listening && !shown.is_matching);
        assert_eq!((shown.title.as_str(), shown.artist.as_str()), ("Early", "Artist"));
        assert!(shown.cover_rgba.is_empty());
    }

    #[test]
    fn retries_respect_deadline_cancel_and_long_backoff() {
        let cancel = AtomicBool::new(false);
        let due = Instant::now() + Duration::from_millis(25);
        assert!(wait_for_retry(due, &cancel));
        assert!(Instant::now() >= due);
        assert!(!wait_for_retry(Instant::now() + Duration::from_secs(30), &cancel));
        cancel.store(true, Ordering::Relaxed);
        assert!(!wait_for_retry(Instant::now(), &cancel));
    }

    fn wait_for(c: &ShazamController, ready: impl Fn(&ShazamSnapshot) -> bool) -> ShazamSnapshot {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = c.snapshot();
            if ready(&snapshot) {
                return snapshot;
            }
            assert!(Instant::now() < deadline, "{}", snapshot.status_text);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn source_is_locked_until_stopped_without_opening_audio_devices() {
        let c = ShazamController::start();
        c.latest.lock().unwrap().is_listening = true;
        c.send(ShazamCommand::SetSource(AudioSource::Microphone));
        c.toggle_listen();
        let stopped = wait_for(&c, |s| s.status_text == "Đã dừng nghe");
        assert_eq!(stopped.source, AudioSource::SystemLoopback);
        assert!(!stopped.is_listening && !stopped.is_matching);
        c.send(ShazamCommand::SetSource(AudioSource::Microphone));
        wait_for(&c, |s| s.source == AudioSource::Microphone);
        c.send(ShazamCommand::SetSource(AudioSource::SystemLoopback));
        wait_for(&c, |s| s.source == AudioSource::SystemLoopback);
    }


    #[cfg(windows)]
    #[test]
    #[ignore = "requires explicit audio source and consent to submit a fingerprint"]
    fn live_recognition_and_history() {
        let source = match std::env::var("DYI_SHAZAM_LIVE_SOURCE").as_deref() {
            Ok("pc") => AudioSource::SystemLoopback,
            Ok("mic") => AudioSource::Microphone,
            _ => panic!("set DYI_SHAZAM_LIVE_SOURCE to pc or mic with consent"),
        };
        let c = ShazamController::start();
        c.send(ShazamCommand::SetSource(source));
        wait_for(&c, |s| s.source == source);
        let start = Instant::now();
        c.toggle_listen();
        let mut peak = 0.0f32;
        let s = loop {
            let s = c.snapshot();
            peak = peak.max(c.live_audio_level());
            if !s.is_listening && !s.is_matching {
                break s;
            }
            if start.elapsed() > Duration::from_secs(45) {
                c.stop();
                panic!("recognition timed out");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        println!("{source:?} elapsed={:.1}s peak={peak:.4} status={}", start.elapsed().as_secs_f32(), s.status_text);
        assert!(s.has_result, "{}", s.status_text);
        assert!(!s.title.is_empty());
        assert_eq!(s.history[0].title, s.title);
        assert_eq!(s.history[0].artist, s.artist);
        std::thread::sleep(Duration::from_millis(1500));
        let art = c.snapshot();
        println!("cover={}x{} link={}", art.cover_w, art.cover_h, s.shazam_url.starts_with("https://"));
        c.send(ShazamCommand::SelectHistory(0));
        let restored = wait_for(&c, |x| x.status_text == "From recent history");
        assert_eq!(restored.title, s.title);
        c.stop();
    }

    #[test]
    fn history_restores_selected_track_and_escapes_search_terms() {
        let c = ShazamController::start();
        let item = ShazamHistoryItem {
            title: "Hạ & Thu".into(),
            artist: "A+B".into(),
            album: "Single".into(),
            release_year: "2024".into(),
            genre: "Pop".into(),
            lyrics_snippet: "Test lyrics".into(),
            lyrics_time_label: "01:14".into(),
            shazam_url: "https://www.shazam.com/track/123".into(),
            apple_music_url: String::new(),
            cover_url: String::new(),
            source_label: "Âm thanh PC".into(),
            matched_at_epoch: 1_700_000_000,
            time_label: "17:46".into(),
        };
        c.latest.lock().unwrap().history.push(item.clone());
        c.send(ShazamCommand::SelectHistory(7));
        c.send(ShazamCommand::SelectHistory(0));
        let s = wait_for(&c, |s| s.has_result);
        assert_eq!(s.title, item.title);
        assert_eq!(s.artist, item.artist);
        assert_eq!(s.shazam_url, item.shazam_url);
        finish_status(&c.latest, &c.state_dirty, "No microphone");
        let failed = c.snapshot();
        assert!(!failed.has_result);
        assert_eq!(failed.history[0], item);
        assert_eq!(failed.status_text, "No microphone");
        assert_eq!(percent_encode_query(&format!("{} {}", s.title, s.artist)),
            "H%E1%BA%A1+%26+Thu+A%2BB");
    }
}
