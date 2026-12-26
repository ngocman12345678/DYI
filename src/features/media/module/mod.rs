pub mod meter;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
    SeekRatio(f32),
    SetVolume(f32),
    ToggleMute,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkipState {
    pub previous: bool,
    pub next: bool,
    pub failed: bool,
}

#[derive(Debug, Clone)]
pub struct MediaSnapshot {
    pub has_session: bool,
    pub skip: SkipState,
    pub is_playing: bool,
    pub source_app: String,
    pub title: String,
    pub artist: String,
    pub position_sec: f32,
    pub duration_sec: f32,
    pub volume_pct: i32,
    pub volume_muted: bool,
    pub accent_rgb: (u8, u8, u8),
    pub cover_version: u64,
    pub cover_rgba: Option<Arc<(u32, u32, Vec<u8>)>>,
}

impl Default for MediaSnapshot {
    fn default() -> Self {
        Self {
            has_session: false,
            skip: SkipState::default(),
            is_playing: false,
            source_app: String::new(),
            title: String::new(),
            artist: String::new(),
            position_sec: 0.0,
            duration_sec: 0.0,
            volume_pct: 50,
            volume_muted: false,
            accent_rgb: (255, 255, 255),
            cover_version: 0,
            cover_rgba: None,
        }
    }
}

pub struct MediaController {
    latest: Arc<Mutex<MediaSnapshot>>,
    revision: Arc<AtomicU64>,
    tx: Sender<MediaCommand>,
}

impl MediaController {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(MediaSnapshot::default()));
        let revision = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::channel::<MediaCommand>();
        let shared = latest.clone();
        let rev = revision.clone();

        std::thread::Builder::new()
            .name("dyi-media".into())
            .spawn(move || {
                run_media_loop(shared, rev, rx);
            })
            .ok();

        Self {
            latest,
            revision,
            tx,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> MediaSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(MediaCommand::Shutdown);
    }
}

pub fn format_mm_ss(sec: f32) -> String {
    let total = sec.max(0.0).floor() as u32;
    let m = total / 60;
    let s = total % 60;
    format!("{}:{:02}", m, s)
}

fn format_source_app(aumid: &str) -> String {
    let lower = aumid.to_ascii_lowercase();
    if lower.contains("spotify") {
        return "SPOTIFY".to_string();
    }
    if lower.contains("chrome") {
        return "CHROME".to_string();
    }
    if lower.contains("msedge") || lower.contains("edge") {
        return "EDGE".to_string();
    }
    if lower.contains("firefox") {
        return "FIREFOX".to_string();
    }
    if lower.contains("brave") {
        return "BRAVE".to_string();
    }
    if lower.contains("opera") {
        return "OPERA".to_string();
    }
    if lower.contains("applemusic") {
        return "APPLE MUSIC".to_string();
    }
    if lower.contains("zunemusic") || lower.contains("mediaplayer") {
        return "MEDIA PLAYER".to_string();
    }
    if lower.contains("vlc") {
        return "VLC".to_string();
    }
    if lower.contains("foobar") {
        return "FOOBAR2000".to_string();
    }
    if lower.contains("youtube") {
        return "YOUTUBE".to_string();
    }
    let trimmed = aumid
        .rsplit(['\\', '/', '!'])
        .next()
        .unwrap_or(aumid)
        .split('_')
        .next()
        .unwrap_or(aumid);
    let stem = trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".EXE"))
        .unwrap_or(trimmed)
        .trim();
    if stem.is_empty() {
        String::new()
    } else {
        stem.chars().take(16).collect::<String>().to_ascii_uppercase()
    }
}

/// Extract a pleasant vibrant dominant color from an RGBA8 thumbnail,
/// falling back to crisp silver-white if the artwork is dark or grayscale.
fn extract_dominant_accent(rgba: &[u8]) -> (u8, u8, u8) {
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut weight_total = 0.0_f64;

    for chunk in rgba.as_chunks::<4>().0 {
        let a = chunk[3];
        if a < 128 {
            continue;
        }
        let r = chunk[0] as f64;
        let g = chunk[1] as f64;
        let b = chunk[2] as f64;

        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        if luma < 42.0 || luma > 245.0 {
            continue;
        }
        let sat = if max_c > 1.0 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };
        if sat < 0.22 {
            continue;
        }
        let w = sat * sat * (luma / 255.0);
        sum_r += r * w;
        sum_g += g * w;
        sum_b += b * w;
        weight_total += w;
    }

    if weight_total < 1.0 {
        return (226, 232, 240);
    }

    let mut r = (sum_r / weight_total) as f32;
    let mut g = (sum_g / weight_total) as f32;
    let mut b = (sum_b / weight_total) as f32;

    // Ensure high readability against dark #090a0d background
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    if luma < 145.0 && luma > 1.0 {
        let boost = (145.0 / luma).min(1.85);
        r = (r * boost).min(255.0);
        g = (g * boost).min(255.0);
        b = (b * boost).min(255.0);
    }

    (r.round() as u8, g.round() as u8, b.round() as u8)
}

// Windows reports the position at LastUpdatedTime, not necessarily at poll time.
#[cfg(any(windows, test))]
fn timeline_position(pos: f64, duration: f64, elapsed: f64, rate: f64, playing: bool) -> f32 {
    let mut value = pos.max(0.0);
    if playing && duration > 0.0 && rate.is_finite() && rate > 0.0 {
        value += elapsed.max(0.0) * rate;
    }
    if duration > 0.0 {
        value = value.min(duration);
    }
    value as f32
}

#[cfg(windows)]
fn run_media_loop(
    shared: Arc<Mutex<MediaSnapshot>>,
    rev: Arc<AtomicU64>,
    rx: Receiver<MediaCommand>,
) {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };
    use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    type DecodedCover = (Arc<(u32, u32, Vec<u8>)>, (u8, u8, u8));

    fn decode_thumbnail(thumb_ref: &IRandomAccessStreamReference) -> Option<DecodedCover> {
        let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
        let size = stream.Size().ok()? as u32;
        if size == 0 || size > 8 * 1024 * 1024 {
            let _ = stream.Close();
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        let loaded = reader.LoadAsync(size).ok()?.get().ok()?;
        if loaded == 0 {
            let _ = reader.Close();
            let _ = stream.Close();
            return None;
        }
        let mut bytes = vec![0u8; loaded as usize];
        let read_ok = reader.ReadBytes(&mut bytes).is_ok();
        let _ = reader.Close();
        let _ = stream.Close();
        if !read_ok {
            return None;
        }

        let img = image::load_from_memory(&bytes).ok()?;
        drop(bytes);
        let thumb = img
            .resize_to_fill(96, 96, image::imageops::FilterType::Triangle)
            .to_rgba8();
        let (w, h) = thumb.dimensions();
        let raw = thumb.into_raw();
        let accent = extract_dominant_accent(&raw);
        Some((Arc::new((w, h, raw)), accent))
    }

    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

    {
        let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()
            .and_then(|op| op.get().ok());

        if let Some(manager) = manager {
            let mut last_track_key = String::new();
            let mut cached_cover: Option<Arc<(u32, u32, Vec<u8>)>> = None;
            let mut cached_accent: (u8, u8, u8) = (226, 232, 240);
            let mut cover_version: u64 = 0;

            let mut failed_until = None;
            let mut queued = None;
            let mut vol_poll_counter: u32 = 0;
            let init_audio = crate::features::devices::module::audio::query_audio_snapshot();
            let mut cached_vol_pct = init_audio.volume_pct;
            let mut cached_vol_muted = init_audio.volume_muted;

            'media_loop: loop {
                while let Some(cmd) = queued.take().or_else(|| rx.try_recv().ok()) {
                    match cmd {
                        MediaCommand::Shutdown => break 'media_loop,
                        MediaCommand::SetVolume(ratio) => {
                            if let Ok(pct) = crate::features::devices::module::audio::set_master_volume(ratio) {
                                cached_vol_pct = pct;
                                if pct > 0 {
                                    cached_vol_muted = false;
                                }
                            }
                            continue;
                        }
                        MediaCommand::ToggleMute => {
                            if let Ok(muted) = crate::features::devices::module::audio::toggle_master_mute() {
                                cached_vol_muted = muted;
                            }
                            continue;
                        }
                        _ => {}
                    }
                    if let Ok(session) = manager.GetCurrentSession() {
                        match cmd {
                            MediaCommand::TogglePlayPause => {
                                if let Ok(op) = session.TryTogglePlayPauseAsync() {
                                    let _ = op.get();
                                }
                            }
                            MediaCommand::Next | MediaCommand::Previous => {
                                let sent = if matches!(cmd, MediaCommand::Next) {
                                    session.TrySkipNextAsync()
                                } else {
                                    session.TrySkipPreviousAsync()
                                }.and_then(|op| op.get()).unwrap_or(false);
                                failed_until = (!sent).then(|| std::time::Instant::now() + Duration::from_secs(3));
                            }
                            MediaCommand::SeekRatio(ratio) => {
                                if let Ok(tl) = session.GetTimelineProperties() {
                                    let start = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
                                    let end = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
                                    if end > start {
                                        let target = start
                                            + ((end - start) as f64
                                                * ratio.clamp(0.0, 1.0) as f64)
                                                as i64;
                                        if let Ok(op) =
                                            session.TryChangePlaybackPositionAsync(target)
                                        {
                                            let _ = op.get();
                                        }
                                    }
                                }
                            }
                            MediaCommand::SetVolume(_)
                            | MediaCommand::ToggleMute
                            | MediaCommand::Shutdown => {}
                        }
                    }
                }

                vol_poll_counter = vol_poll_counter.wrapping_add(1);
                if vol_poll_counter % 4 == 0 {
                    let a = crate::features::devices::module::audio::query_audio_snapshot();
                    cached_vol_pct = a.volume_pct;
                    cached_vol_muted = a.volume_muted;
                }

                // Poll current SMTC session
                let snapshot = match manager.GetCurrentSession() {
                    Ok(session) => {
                        let info = session.GetPlaybackInfo().ok();
                        let playback_status = info.as_ref().and_then(|p| p.PlaybackStatus().ok());
                        let rate = info.as_ref().and_then(|p| p.PlaybackRate().ok())
                            .and_then(|r| r.Value().ok()).unwrap_or(1.0);
                        let controls = info.as_ref().and_then(|p| p.Controls().ok());
                        let skip = SkipState {
                            previous: controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(false),
                            next: controls.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(false),
                            failed: failed_until.is_some_and(|until| std::time::Instant::now() < until),
                        };
                        let is_playing = matches!(
                            playback_status,
                            Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                        );

                        let source_app = session
                            .SourceAppUserModelId()
                            .map(|s| format_source_app(&s.to_string_lossy()))
                            .unwrap_or_default();

                        let (title, artist, thumb_ref) = session
                            .TryGetMediaPropertiesAsync()
                            .ok()
                            .and_then(|op| op.get().ok())
                            .map(|props| {
                                let t = props
                                    .Title()
                                    .map(|s| s.to_string_lossy())
                                    .unwrap_or_default();
                                let a = props
                                    .Artist()
                                    .map(|s| s.to_string_lossy())
                                    .unwrap_or_default();
                                let album = props
                                    .AlbumTitle()
                                    .map(|s| s.to_string_lossy())
                                    .unwrap_or_default();
                                let subtitle = if !a.is_empty() && !album.is_empty() && album != t {
                                    format!("{} — {}", a, album)
                                } else if !a.is_empty() {
                                    a
                                } else {
                                    album
                                };
                                let th = props.Thumbnail().ok();
                                (t, subtitle, th)
                            })
                            .unwrap_or_default();

                        let track_key = format!("{}||{}", title, artist);
                        if track_key != last_track_key {
                            last_track_key = track_key;
                            cover_version = cover_version.wrapping_add(1);
                            if let Some(tref) = thumb_ref.as_ref() {
                                if let Some((rgba, accent)) = decode_thumbnail(tref) {
                                    cached_cover = Some(rgba);
                                    cached_accent = accent;
                                } else {
                                    cached_cover = None;
                                    cached_accent = (226, 232, 240);
                                }
                            } else {
                                cached_cover = None;
                                cached_accent = (226, 232, 240);
                            }
                        }

                        let (position_sec, duration_sec) = session
                            .GetTimelineProperties()
                            .ok()
                            .map(|tl| {
                                let start = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
                                let end = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
                                let pos = tl.Position().map(|t| t.Duration).unwrap_or(0);
                                let dur_s = end.saturating_sub(start).max(0) as f64 / 10_000_000.0;
                                let pos_s = pos.saturating_sub(start) as f64 / 10_000_000.0;
                                let updated = tl.LastUpdatedTime().map(|t| t.UniversalTime).unwrap_or(0);
                                let elapsed = if updated > 0 {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                                    now.as_secs_f64() + 11_644_473_600.0 - updated as f64 / 10_000_000.0
                                } else {
                                    0.0
                                };
                                (timeline_position(pos_s, dur_s, elapsed, rate, is_playing), dur_s as f32)
                            })
                            .unwrap_or((0.0, 0.0));

                        let has_session = !title.is_empty() || is_playing;

                        MediaSnapshot {
                            has_session,
                            skip,
                            is_playing,
                            source_app,
                            title,
                            artist,
                            position_sec,
                            duration_sec,
                            volume_pct: cached_vol_pct,
                            volume_muted: cached_vol_muted,
                            accent_rgb: cached_accent,
                            cover_version,
                            cover_rgba: cached_cover.clone(),
                        }
                    }
                    Err(_) => {
                        if !last_track_key.is_empty() {
                            last_track_key.clear();
                            cached_cover = None;
                            cached_accent = (255, 255, 255);
                            cover_version = cover_version.wrapping_add(1);
                        }
                        MediaSnapshot {
                            volume_pct: cached_vol_pct,
                            volume_muted: cached_vol_muted,
                            cover_version,
                            ..MediaSnapshot::default()
                        }
                    }
                };

                let is_active = snapshot.is_playing && snapshot.has_session;
                let mut changed = false;
                if let Ok(mut guard) = shared.lock() {
                    if guard.has_session != snapshot.has_session
                        || guard.is_playing != snapshot.is_playing
                        || guard.skip != snapshot.skip
                        || guard.source_app != snapshot.source_app
                        || guard.title != snapshot.title
                        || guard.artist != snapshot.artist
                        || (guard.position_sec as i32) != (snapshot.position_sec as i32)
                        || (guard.duration_sec as i32) != (snapshot.duration_sec as i32)
                        || guard.volume_pct != snapshot.volume_pct
                        || guard.volume_muted != snapshot.volume_muted
                        || guard.cover_version != snapshot.cover_version
                    {
                        *guard = snapshot;
                        changed = true;
                    }
                }
                if changed {
                    rev.fetch_add(1, Ordering::Release);
                }

                // Back off SMTC polling from 350ms to 1000ms when paused or idle
                let poll_wait = if is_active {
                    Duration::from_millis(350)
                } else {
                    Duration::from_millis(1000)
                };
                match rx.recv_timeout(poll_wait) {
                    Ok(MediaCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        break 'media_loop;
                    }
                    Ok(cmd) => queued = Some(cmd),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }

    if com_ok {
        unsafe {
            CoUninitialize();
        }
    }
}

#[cfg(not(windows))]
fn run_media_loop(
    _shared: Arc<Mutex<MediaSnapshot>>,
    _rev: Arc<AtomicU64>,
    _rx: Receiver<MediaCommand>,
) {
}

#[cfg(test)]
mod tests {
    use super::*;


    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows media session"]
    fn observe_windows_media_session() {
        use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let controller = MediaController::start();
        let meter = meter::MediaAudioMeter::start();
        let mut seen = false;
        let mut peaks = [0.0f32; 4];
        for i in 0..16 {
            std::thread::sleep(Duration::from_millis(500));
            let s = controller.snapshot();
            seen |= s.has_session;
            meter.set_active(s.is_playing);
            for (peak, band) in peaks.iter_mut().zip(meter.read_bands()) {
                assert!(band.is_finite() && band >= 0.0);
                *peak = peak.max(band);
            }
            assert!(s.position_sec.is_finite() && s.position_sec >= 0.0);
            assert!(s.duration_sec.is_finite() && s.duration_sec >= 0.0);
            if let Some(cover) = &s.cover_rgba {
                assert_eq!((cover.0, cover.1, cover.2.len()), (96, 96, 96 * 96 * 4));
            }
            if i % 2 == 1 {
                println!("session={} playing={} title={} artist={} cover={} t={:.2}/{:.2} rev={}",
                    s.has_session, s.is_playing, !s.title.is_empty(), !s.artist.is_empty(),
                    s.cover_rgba.is_some(), s.position_sec, s.duration_sec, controller.revision());
            }
        }
        println!("band peaks: {peaks:.3?}");
        controller.stop();
        meter.stop();
        let manager = Manager::RequestAsync().unwrap().get().unwrap();
        if let Ok(session) = manager.GetCurrentSession() {
            let controls = session.GetPlaybackInfo().unwrap().Controls().unwrap();
            println!("allowed: toggle={:?} prev={:?} next={:?} seek={:?}",
                controls.IsPlayPauseToggleEnabled(), controls.IsPreviousEnabled(),
                controls.IsNextEnabled(), controls.IsPlaybackPositionEnabled());
        }
        drop(manager);
        if initialized { unsafe { CoUninitialize() }; }
        assert!(seen, "no active session observed");
    }

    #[test]
    fn sparse_browser_timeline_advances_only_during_playback() {
        assert_eq!(timeline_position(255.1, 678.2, 8.0, 1.0, true), 263.1);
        assert_eq!(timeline_position(255.1, 678.2, 8.0, 1.0, false), 255.1);
        assert_eq!(timeline_position(10.0, 60.0, 5.0, 1.5, true), 17.5);
        assert_eq!(timeline_position(59.0, 60.0, 5.0, 1.0, true), 60.0);
        assert_eq!(timeline_position(10.0, 60.0, -1.0, 1.0, true), 10.0);
    }

    #[test]
    fn formats_mm_ss_correctly() {
        assert_eq!(format_mm_ss(0.0), "0:00");
        assert_eq!(format_mm_ss(65.8), "1:05");
        assert_eq!(format_mm_ss(245.0), "4:05");
    }

    #[test]
    fn extracts_vibrant_accent_or_falls_back_to_silver() {
        // Pure vibrant blue pixels
        let mut blue = Vec::with_capacity(16 * 4);
        for _ in 0..16 {
            blue.extend_from_slice(&[40, 140, 250, 255]);
        }
        let (r, g, b) = extract_dominant_accent(&blue);
        assert!(b > r && b > 180, "expected blue accent, got ({r},{g},{b})");

        // Pure dark gray pixels -> fallback silver
        let mut gray = Vec::with_capacity(16 * 4);
        for _ in 0..16 {
            gray.extend_from_slice(&[20, 20, 20, 255]);
        }
        assert_eq!(extract_dominant_accent(&gray), (226, 232, 240));
    }
}
