use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::features::ocr::module::write_clipboard_text;
use crate::{DyiLabWindow, ShazamState};

use super::module::{
    percent_encode_query, AudioSource, ShazamCommand, ShazamController, ShazamSnapshot,
};

pub struct ShazamBridge {
    ctrl: Rc<ShazamController>,
    last_snap: RefCell<Option<ShazamSnapshot>>,
    last_cover_ver: Cell<u64>,
    smooth_bars: RefCell<[f32; 4]>,
    smooth_level: Cell<f32>,
    ripple_phase: Cell<f32>,
    ripple_energy: Cell<f32>,
    silence_secs: Cell<f32>,
    was_listening: Cell<bool>,
    is_listening: Cell<bool>,
    is_matching: Cell<bool>,
}

impl ShazamBridge {
    pub fn init(ui: &DyiLabWindow) -> Rc<Self> {
        let window = ui.as_weak();
        let ctrl = Rc::new(ShazamController::with_result_handler(move || {
            let _ = window.upgrade_in_event_loop(|ui| {
                ui.global::<ShazamState>().invoke_result_ready();
            });
        }));
        let s = ui.global::<ShazamState>();

        {
            let c = ctrl.clone();
            s.on_toggle_listen(move || c.toggle_listen());
        }
        {
            let c = ctrl.clone();
            s.on_set_source(move |idx| {
                c.send(ShazamCommand::SetSource(AudioSource::from_index(idx)));
            });
        }
        {
            let c = ctrl.clone();
            s.on_copy_result(move || {
                let snap = c.snapshot();
                if !snap.title.is_empty() {
                    let text = if snap.artist.is_empty() {
                        snap.title
                    } else {
                        format!("{} - {}", snap.title, snap.artist)
                    };
                    write_clipboard_text(&text);
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_open_youtube(move || {
                let snap = c.snapshot();
                if !snap.title.is_empty() {
                    let q = percent_encode_query(&format!("{} {}", snap.title, snap.artist));
                    open_url(&format!("https://www.youtube.com/results?search_query={}", q));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_open_spotify(move || {
                let snap = c.snapshot();
                if !snap.title.is_empty() {
                    let q = percent_encode_query(&format!("{} {}", snap.title, snap.artist));
                    open_url(&format!("https://open.spotify.com/search/{}", q.replace('+', "%20")));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_open_shazam(move || {
                let snap = c.snapshot();
                if !snap.shazam_url.is_empty() {
                    open_url(&snap.shazam_url);
                } else if !snap.title.is_empty() {
                    let q = percent_encode_query(&format!("{} {}", snap.title, snap.artist));
                    open_url(&format!("https://www.shazam.com/search?term={}", q));
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_select_history(move |idx| {
                if idx >= 0 {
                    c.send(ShazamCommand::SelectHistory(idx as usize));
                }
            });
        }

        let bridge = Rc::new(Self {
            ctrl,
            last_snap: RefCell::new(None),
            last_cover_ver: Cell::new(0),
            smooth_bars: RefCell::new([0.18; 4]),
            smooth_level: Cell::new(0.0),
            ripple_phase: Cell::new(0.0),
            ripple_energy: Cell::new(0.0),
            silence_secs: Cell::new(0.0),
            was_listening: Cell::new(false),
            is_listening: Cell::new(false),
            is_matching: Cell::new(false),
        });
        let weak = Rc::downgrade(&bridge);
        let window = ui.as_weak();
        s.on_result_ready(move || {
            if let (Some(bridge), Some(ui)) = (weak.upgrade(), window.upgrade()) {
                bridge.sync(&ui);
            }
        });
        bridge
    }

    pub fn is_animating(&self) -> bool {
        self.is_listening.get() || self.is_matching.get() || self.was_listening.get()
    }

    pub fn sync(&self, ui: &DyiLabWindow) {
        if !self.ctrl.take_state_dirty() && self.last_snap.borrow().is_some() {
            return;
        }
        let snap = self.ctrl.snapshot();
        self.is_listening.set(snap.is_listening);
        self.is_matching.set(snap.is_matching);

        if self.last_snap.borrow().as_ref() == Some(&snap) {
            return;
        }

        let st = ui.global::<ShazamState>();
        st.set_listening(snap.is_listening);
        st.set_matching(snap.is_matching);
        st.set_source(snap.source.index());
        st.set_progress(snap.progress);
        st.set_status(snap.status_text.clone().into());
        st.set_has_result(snap.has_result);
        st.set_title(snap.title.clone().into());
        st.set_artist(snap.artist.clone().into());
        st.set_genre(snap.genre.clone().into());

        if snap.cover_version != self.last_cover_ver.get() {
            self.last_cover_ver.set(snap.cover_version);
            if !snap.cover_rgba.is_empty() && snap.cover_w > 0 && snap.cover_h > 0 {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &snap.cover_rgba,
                    snap.cover_w,
                    snap.cover_h,
                );
                st.set_cover(Image::from_rgba8(buf));
                st.set_has_cover(true);
            } else {
                st.set_has_cover(false);
            }
        }

        let h0 = snap.history.first().map(|h| h.title.as_str()).unwrap_or("");
        let h1 = snap.history.get(1).map(|h| h.title.as_str()).unwrap_or("");
        let h2 = snap.history.get(2).map(|h| h.title.as_str()).unwrap_or("");
        st.set_hist_0(h0.into());
        st.set_hist_1(h1.into());
        st.set_hist_2(h2.into());

        *self.last_snap.borrow_mut() = Some(snap);
    }

    /// 120Hz beat-reactive Shazam orb pulse + 3 concentric ripples + silence stillness.
    /// Reads live WASAPI level lock-free so beats feel instantaneous, and freezes completely
    /// still (scale = 1.0, ripples = 0.0) whenever no audio is detected.
    pub fn tick_wave(&self, ui: &DyiLabWindow, dt: f32) {
        // Instantly sync UI within 8ms whenever Shazam matches/stops (no 350ms timer wait!)
        self.sync(ui);
        let listening = self.is_listening.get();
        let matching = self.is_matching.get();
        let active = listening || matching;

        if !active {
            if self.was_listening.get() {
                self.was_listening.set(false);
                self.smooth_level.set(0.0);
                self.ripple_energy.set(0.0);
                self.silence_secs.set(0.0);
                *self.smooth_bars.borrow_mut() = [0.18; 4];
                let st = ui.global::<ShazamState>();
                st.set_orb_scale(1.0);
                st.set_hearing_sound(false);
                st.set_silent_hint(false);
                st.set_ripple_a0(0.0);
                st.set_ripple_a1(0.0);
                st.set_ripple_a2(0.0);
                st.set_wave_0(0.18);
                st.set_wave_1(0.18);
                st.set_wave_2(0.18);
                st.set_wave_3(0.18);
            }
            return;
        }

        if !self.was_listening.get() {
            self.was_listening.set(true);
            self.silence_secs.set(0.0);
            self.smooth_level.set(0.0);
            self.ripple_energy.set(0.0);
        }

        let dt = dt.clamp(0.001, 0.05);
        let raw_level = if listening {
            self.ctrl.live_audio_level().clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Fast attack on beats, smooth musical decay back to exact 0.0 on silence
        let cur = self.smooth_level.get();
        let rate = if raw_level > cur { 24.0 } else { 9.0 };
        let mut smoothed = cur + (raw_level - cur) * (1.0 - (-dt * rate).exp());
        if smoothed < 0.008 && raw_level < 0.005 {
            smoothed = 0.0;
        }
        self.smooth_level.set(smoothed);

        // Track silence duration while listening (>1.2s silent -> "Waiting for sound...")
        let hearing = listening && raw_level >= 0.015;
        let sil = if hearing || matching {
            0.0
        } else {
            self.silence_secs.get() + dt
        };
        self.silence_secs.set(sil);
        let silent_hint = listening && sil >= 1.2;

        // Smooth ripple energy envelope: rises when sound is present, fades cleanly to 0 when silent
        let r_target = if hearing { smoothed.max(0.25) } else { 0.0 };
        let r_cur = self.ripple_energy.get();
        let r_rate = if r_target > r_cur { 12.0 } else { 5.5 };
        let mut r_energy = r_cur + (r_target - r_cur) * (1.0 - (-dt * r_rate).exp());
        if r_energy < 0.006 && r_target == 0.0 {
            r_energy = 0.0;
        }
        self.ripple_energy.set(r_energy);

        // Advance ripple expansion phase ONLY while ripple energy > 0 (freezes completely when silent)
        let mut rp = self.ripple_phase.get();
        if r_energy > 0.006 {
            rp = (rp + dt * (0.56 + smoothed * 0.42)) % 1.0;
            self.ripple_phase.set(rp);
        }

        let r0 = rp;
        let r1 = (rp + 0.3333) % 1.0;
        let r2 = (rp + 0.6667) % 1.0;

        let ripple_alpha = |t: f32| -> f32 {
            if r_energy <= 0.006 {
                return 0.0;
            }
            // Soft fade-in at birth (0..0.08), graceful fade-out toward outer edge (0.08..1.0)
            let env = if t < 0.08 {
                t / 0.08
            } else {
                (1.0 - (t - 0.08) / 0.92).powf(1.45)
            };
            (env * (0.35 + r_energy * 0.50)).clamp(0.0, 0.85)
        };

        let st = ui.global::<ShazamState>();
        if listening {
            st.set_progress(self.ctrl.live_progress());
        }
        st.set_hearing_sound(hearing || smoothed > 0.02);
        st.set_silent_hint(silent_hint);

        // Core orb scale: 1.00 when silent/matching, bounces 1.00..1.28 directly with live music beat!
        let orb_scale = if smoothed > 0.008 {
            1.0 + smoothed * 0.28
        } else {
            1.0
        };
        st.set_orb_scale(orb_scale);

        st.set_ripple_0(r0);
        st.set_ripple_1(r1);
        st.set_ripple_2(r2);
        st.set_ripple_a0(ripple_alpha(r0));
        st.set_ripple_a1(ripple_alpha(r1));
        st.set_ripple_a2(ripple_alpha(r2));

        // Drive collapsed-strip 4-bar wave directly from real 4-band audio intensity!
        let raw_bands = if listening {
            self.ctrl.live_bands()
        } else {
            [0.0; 4]
        };
        let mut bars = self.smooth_bars.borrow_mut();
        for i in 0..4 {
            let target = (0.16 + raw_bands[i] * 0.84).clamp(0.16, 1.0);
            let rate = if target > bars[i] { 30.0 } else { 11.0 };
            bars[i] += (target - bars[i]) * (1.0 - (-dt * rate).exp());
        }
        st.set_wave_0(bars[0]);
        st.set_wave_1(bars[1]);
        st.set_wave_2(bars[2]);
        st.set_wave_3(bars[3]);
    }

    pub fn stop(&self) {
        self.ctrl.stop();
    }
}

fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use windows::core::{w, HSTRING, PCWSTR};
        use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        if url.starts_with("https://") {
            let target = HSTRING::from(url);
            unsafe {
                ShellExecuteW(None, w!("open"), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}
