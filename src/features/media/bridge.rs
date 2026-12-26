use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{Color, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::core::platform;
use crate::{DyiLabWindow, MediaState, WIN_DYI};

use super::module::meter::MediaAudioMeter;
use super::module::{format_mm_ss, MediaCommand, MediaController};

type MediaUiKey = (bool, bool, String, String, String, i32, i32, i32, bool, u64);

pub struct MediaBridge {
    ctrl: Rc<MediaController>,
    meter: MediaAudioMeter,
    is_playing: Cell<bool>,
    last_rev: Cell<u64>,
    cover_ver: Cell<u64>,
    last_key: RefCell<MediaUiKey>,
    smooth_bars: RefCell<[f32; 4]>,
    last_sent_bars: RefCell<[f32; 4]>,
    wave_accum: Cell<f32>,
    meter_was_active: Cell<bool>,
}

impl MediaBridge {
    pub fn init(ui: &DyiLabWindow) -> Self {
        let ctrl = Rc::new(MediaController::start());
        let meter = MediaAudioMeter::start();
        let s = ui.global::<MediaState>();
        {
            let c = ctrl.clone();
            s.on_prev(move || c.send(MediaCommand::Previous));
        }
        {
            let c = ctrl.clone();
            s.on_play_pause(move || c.send(MediaCommand::TogglePlayPause));
        }
        {
            let c = ctrl.clone();
            s.on_next(move || c.send(MediaCommand::Next));
        }
        {
            let c = ctrl.clone();
            s.on_seek(move |r| c.send(MediaCommand::SeekRatio(r)));
        }
        {
            let c = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_set_volume(move |r| {
                let pct = (r.clamp(0.0, 1.0) * 100.0).round() as i32;
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<MediaState>();
                    st.set_volume_pct(pct);
                    if pct > 0 {
                        st.set_volume_muted(false);
                    }
                }
                c.send(MediaCommand::SetVolume(r));
            });
        }
        {
            let c = ctrl.clone();
            let ui_weak = ui.as_weak();
            s.on_toggle_mute(move || {
                if let Some(u) = ui_weak.upgrade() {
                    let st = u.global::<MediaState>();
                    st.set_volume_muted(!st.get_volume_muted());
                }
                c.send(MediaCommand::ToggleMute);
            });
        }

        Self {
            ctrl,
            meter,
            is_playing: Cell::new(false),
            last_rev: Cell::new(0),
            cover_ver: Cell::new(u64::MAX),
            last_key: RefCell::new((
                false,
                false,
                String::new(),
                String::new(),
                String::new(),
                -1,
                -1,
                -1,
                false,
                u64::MAX,
            )),
            smooth_bars: RefCell::new([0.18; 4]),
            last_sent_bars: RefCell::new([0.18; 4]),
            wave_accum: Cell::new(0.0),
            meter_was_active: Cell::new(false),
        }
    }

    pub fn is_animating(&self) -> bool {
        self.meter_was_active.get()
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        let rev = self.ctrl.revision();
        if rev == self.last_rev.get() {
            return;
        }
        self.last_rev.set(rev);

        let snap = self.ctrl.snapshot();
        let prev_playing = self.is_playing.get();
        let now_playing = snap.is_playing && snap.has_session;
        self.is_playing.set(now_playing);

        let s = ui.global::<MediaState>();
        // Some players change the queue without changing the song or playback position.
        s.set_can_prev(snap.skip.previous);
        s.set_can_next(snap.skip.next);
        s.set_skip_failed(snap.skip.failed);
        let key = (
            snap.has_session,
            snap.is_playing,
            snap.source_app.clone(),
            snap.title.clone(),
            snap.artist.clone(),
            snap.position_sec as i32,
            snap.duration_sec as i32,
            snap.volume_pct,
            snap.volume_muted,
            snap.cover_version,
        );
        if *self.last_key.borrow() != key {
            *self.last_key.borrow_mut() = key;
            s.set_has_session(snap.has_session);
            s.set_playing(snap.is_playing);
            s.set_source_app(snap.source_app.into());
            s.set_title(snap.title.into());
            s.set_artist(snap.artist.into());
            s.set_volume_pct(snap.volume_pct);
            s.set_volume_muted(snap.volume_muted);
            let (r, g, b) = snap.accent_rgb;
            s.set_accent(Color::from_rgb_u8(r, g, b));
            let progress = if snap.duration_sec > 0.5 {
                (snap.position_sec / snap.duration_sec).clamp(0.0, 1.0)
            } else {
                0.0
            };
            s.set_progress(progress);
            s.set_pos_text(format_mm_ss(snap.position_sec).into());
            s.set_dur_text(format_mm_ss(snap.duration_sec).into());

            if snap.cover_version != self.cover_ver.get() {
                self.cover_ver.set(snap.cover_version);
                if let Some(ref arc_cover) = snap.cover_rgba {
                    let (w, h, ref bytes) = **arc_cover;
                    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(bytes, w, h);
                    s.set_cover(Image::from_rgba8(buf));
                    s.set_has_cover(true);
                } else {
                    s.set_has_cover(false);
                }
            }
        }

        if !now_playing && prev_playing {
            *self.last_sent_bars.borrow_mut() = [0.22; 4];
            s.set_wave_0(0.22);
            s.set_wave_1(0.22);
            s.set_wave_2(0.22);
            s.set_wave_3(0.22);
        }
    }

    pub fn tick_wave(&self, ui: &DyiLabWindow, dt: f32) {
        let should_meter = self.is_playing.get()
            && ui.get_active_tab() == 1
            && platform::is_window_visible_for(WIN_DYI);
        if should_meter != self.meter_was_active.get() {
            self.meter_was_active.set(should_meter);
            self.meter.set_active(should_meter);
            self.wave_accum.set(0.0);
            if !should_meter {
                *self.smooth_bars.borrow_mut() = [0.18; 4];
                *self.last_sent_bars.borrow_mut() = [0.18; 4];
                let s = ui.global::<MediaState>();
                s.set_wave_0(0.18);
                s.set_wave_1(0.18);
                s.set_wave_2(0.18);
                s.set_wave_3(0.18);
            }
        }
        if !should_meter {
            return;
        }

        // Throttle equalizer UI repaints to ~30Hz with delta hysteresis (0.015)
        let dt = dt.clamp(0.001, 0.05);
        let acc = self.wave_accum.get() + dt;
        if acc < 0.033 {
            self.wave_accum.set(acc);
            return;
        }
        self.wave_accum.set(0.0);

        let raw = self.meter.read_bands();
        let mut bars = self.smooth_bars.borrow_mut();
        for i in 0..4 {
            let target = (0.16 + raw[i] * 0.84).clamp(0.16, 1.0);
            let rate = if target > bars[i] { 26.0 } else { 10.0 };
            bars[i] += (target - bars[i]) * (1.0 - (-acc * rate).exp());
        }

        let mut sent = self.last_sent_bars.borrow_mut();
        let changed = (0..4).any(|i| (bars[i] - sent[i]).abs() >= 0.015);
        if changed {
            *sent = *bars;
            let s = ui.global::<MediaState>();
            s.set_wave_0(bars[0]);
            s.set_wave_1(bars[1]);
            s.set_wave_2(bars[2]);
            s.set_wave_3(bars[3]);
        }
    }

    pub fn stop(&self) {
        self.meter.stop();
        self.ctrl.stop();
    }
}
