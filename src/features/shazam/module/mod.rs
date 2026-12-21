//! Pure-Rust Shazam music recognition controller (zero Slint imports).
//! Coordinates WASAPI audio capture (PC Audio Loopback or Mic), acoustic fingerprinting,
//! progressive Shazam API recognition, and recent track history.

pub mod api;
pub mod audio;
pub mod fingerprint;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use api::percent_encode_query;
pub use audio::AudioSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShazamHistoryItem {
    pub title: String,
    pub artist: String,
    pub shazam_url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShazamSnapshot {
    pub is_listening: bool,
    pub is_matching: bool,
    pub source: AudioSource,
    pub progress: f32,
    pub audio_level: f32,
    pub status_text: String,
    pub has_result: bool,
    pub title: String,
    pub artist: String,
    pub genre: String,
    pub shazam_url: String,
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
            audio_level: 0.0,
            status_text: "Tap Shazam to identify playing music".to_string(),
            has_result: false,
            title: String::new(),
            artist: String::new(),
            genre: String::new(),
            shazam_url: String::new(),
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
    SelectHistory(usize),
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
    live_bands_bits: Arc<[AtomicU32; 4]>,
    state_dirty: Arc<StateSignal>,
}

impl ShazamController {
    #[cfg(test)]
    pub fn start() -> Self {
        Self::with_result_handler(|| {})
    }

    pub fn with_result_handler(on_result: impl Fn() + Send + Sync + 'static) -> Self {
        let latest = Arc::new(Mutex::new(ShazamSnapshot::default()));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let live_level_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let live_progress_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let live_bands_bits = Arc::new([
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
        let bands = live_bands_bits.clone();
        let dirty = state_dirty.clone();
        std::thread::Builder::new()
            .name("dyi-shazam".into())
            .spawn(move || {
                run_shazam_worker(shared, cancel, lvl, prog, bands, dirty, rx);
            })
            .ok();

        Self {
            latest,
            tx,
            cancel_flag,
            live_level_bits,
            live_progress_bits,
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

    pub fn live_bands(&self) -> [f32; 4] {
        [
            f32::from_bits(self.live_bands_bits[0].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[1].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[2].load(Ordering::Relaxed)),
            f32::from_bits(self.live_bands_bits[3].load(Ordering::Relaxed)),
        ]
    }

    pub fn snapshot(&self) -> ShazamSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: ShazamCommand) {
        match cmd {
            ShazamCommand::StartListen => {
                let Ok(mut state) = self.latest.lock() else { return };
                if state.is_listening || state.is_matching {
                    return;
                }
                self.cancel_flag.store(false, Ordering::Relaxed);
                state.is_listening = true;
                self.state_dirty.mark();
            }
            ShazamCommand::StopListen => self.cancel_flag.store(true, Ordering::Relaxed),
            ShazamCommand::SetSource(_) | ShazamCommand::SelectHistory(_) => {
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

fn run_shazam_worker(
    shared: Arc<Mutex<ShazamSnapshot>>,
    cancel: Arc<AtomicBool>,
    live_level_bits: Arc<AtomicU32>,
    live_progress_bits: Arc<AtomicU32>,
    live_bands_bits: Arc<[AtomicU32; 4]>,
    state_dirty: Arc<StateSignal>,
    rx: Receiver<ShazamCommand>,
) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            ShazamCommand::SetSource(src) => {
                if let Ok(mut g) = shared.lock() {
                    g.source = src;
                    if !g.is_listening && !g.is_matching {
                        g.status_text = format!("Ready ({}) — tap orb to identify", src.label());
                    }
                }
                state_dirty.mark();
            }
            ShazamCommand::StopListen => {
                cancel.store(true, Ordering::Relaxed);
                live_level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                live_progress_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                for b in live_bands_bits.iter() {
                    b.store(0.0_f32.to_bits(), Ordering::Relaxed);
                }
                if let Ok(mut g) = shared.lock() {
                    g.is_listening = false;
                    g.is_matching = false;
                    g.audio_level = 0.0;
                    g.progress = 0.0;
                    g.status_text = "Stopped".to_string();
                }
                state_dirty.mark();
            }
            ShazamCommand::SelectHistory(idx) => {
                if let Ok(mut g) = shared.lock() {
                    if let Some(item) = g.history.get(idx).cloned() {
                        g.has_result = true;
                        g.title = item.title;
                        g.artist = item.artist;
                        g.shazam_url = item.shazam_url;
                        g.genre.clear();
                        g.cover_rgba = Arc::new(Vec::new());
                        g.cover_w = 0;
                        g.cover_h = 0;
                        g.cover_version = g.cover_version.wrapping_add(1);
                        g.status_text = "From recent history".to_string();
                    }
                }
                state_dirty.mark();
            }
            ShazamCommand::StartListen => {
                if cancel.load(Ordering::Relaxed) {
                    finish_status(&shared, &state_dirty, "Stopped");
                    continue;
                }
                let source = shared.lock().map(|g| g.source).unwrap_or(AudioSource::SystemLoopback);
                perform_recognition(
                    &shared,
                    &cancel,
                    &live_level_bits,
                    &live_progress_bits,
                    &live_bands_bits,
                    &state_dirty,
                    source,
                );
                live_level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
                for b in live_bands_bits.iter() {
                    b.store(0.0_f32.to_bits(), Ordering::Relaxed);
                }
                state_dirty.mark();
            }
        }
    }
}

fn perform_recognition(
    shared: &Arc<Mutex<ShazamSnapshot>>,
    cancel: &Arc<AtomicBool>,
    live_level_bits: &Arc<AtomicU32>,
    live_progress_bits: &Arc<AtomicU32>,
    live_bands_bits: &Arc<[AtomicU32; 4]>,
    state_dirty: &Arc<StateSignal>,
    source: AudioSource,
) {
    live_level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
    live_progress_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
    for b in live_bands_bits.iter() {
        b.store(0.0_f32.to_bits(), Ordering::Relaxed);
    }
    if let Ok(mut g) = shared.lock() {
        g.is_listening = true;
        g.is_matching = false;
        g.progress = 0.0;
        g.audio_level = 0.0;
        g.status_text = format!("Listening ({})...", source.label());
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
        |elapsed_sec, level, bands| {
            if matched_flag.load(Ordering::Relaxed) || fatal_flag.load(Ordering::Relaxed) {
                return;
            }
            let prog = (elapsed_sec / 12.0).clamp(0.0, 0.96);
            live_level_bits.store(level.to_bits(), Ordering::Relaxed);
            live_progress_bits.store(prog.to_bits(), Ordering::Relaxed);
            for i in 0..4 {
                live_bands_bits[i].store(bands[i].to_bits(), Ordering::Relaxed);
            }
            if let Ok(mut g) = shared.lock() {
                if g.is_listening {
                    g.progress = prog;
                    g.audio_level = level;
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
        finish_status(shared, state_dirty, "Stopped");
        return;
    }
    let full_capture = match capture_res {
        Ok(out) => out,
        Err(err) => {
            if err == "Cancelled" {
                finish_status(shared, state_dirty, "Stopped");
            } else {
                finish_status(shared, state_dirty, &err);
            }
            return;
        }
    };

    if full_capture.samples_16k.len() < 16_000 || full_capture.peak_rms < 0.0004 {
        finish_status(
            shared,
            state_dirty,
            match source {
                AudioSource::SystemLoopback => "No PC audio detected — play some music!",
                AudioSource::Microphone => "No sound detected from Mic",
            },
        );
        return;
    }

    if let Ok(mut g) = shared.lock() {
        g.is_listening = false;
        g.is_matching = true;
        g.audio_level = 0.0;
        g.progress = 0.98;
        g.status_text = "Matching with Shazam...".to_string();
    }
    state_dirty.mark();

    if let Some(deadline) = deadline {
        if !wait_for_retry(deadline, cancel) {
            let status = if cancel.load(Ordering::Relaxed) {
                "Stopped"
            } else {
                "Shazam requested a longer pause. Try again later."
            };
            finish_status(shared, state_dirty, status);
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

    let message = if cancel.load(Ordering::Relaxed) {
        "Stopped"
    } else {
        "No match found — try closer to the chorus"
    };
    finish_status(shared, state_dirty, message);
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
                g.title = track.title.clone();
                g.artist = track.artist.clone();
                g.genre = track.genre.clone();
                g.shazam_url = track.shazam_url.clone();
                g.cover_rgba = Arc::new(Vec::new());
                g.cover_w = 0;
                g.cover_h = 0;
                g.cover_version = g.cover_version.wrapping_add(1);
                g.status_text = if g.genre.is_empty() {
                    "Matched via Shazam".to_string()
                } else {
                    format!("Matched • {}", g.genre)
                };

                // Prepend to recent history (deduplicated, max 4)
                g.history
                    .retain(|h| !(h.title == track.title && h.artist == track.artist));
                g.history.insert(
                    0,
                    ShazamHistoryItem {
                        title: track.title,
                        artist: track.artist,
                        shazam_url: track.shazam_url,
                    },
                );
                g.history.truncate(4);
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
            finish_status(shared, state_dirty, "Shazam busy (429) — wait ~10s & try again");
            MatchOutcome::FatalError
        }
        Err(err) => {
            let msg = err.to_string();
            println!("[Shazam] Error: {}", msg);
            if report_errors {
                finish_status(shared, state_dirty, &msg);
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
        g.progress = 0.0;
        g.audio_level = 0.0;
        // Let the status label show a failed attempt even after an earlier match.
        // The previous track remains available in Recent.
        g.has_result = false;
        g.status_text = msg.to_string();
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
        let stopped = wait_for(&c, |s| s.status_text == "Stopped");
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
            shazam_url: "https://www.shazam.com/track/123".into(),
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
