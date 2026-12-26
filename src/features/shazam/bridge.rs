use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::core::config::{save_dyi_config, DyiConfig};
use crate::features::ocr::module::write_clipboard_text;
use crate::{DyiLabWindow, ShazamHistoryRowModel, ShazamState};

use super::module::{
    percent_encode_query, AudioSource, ShazamCommand, ShazamController, ShazamHistoryItem,
    ShazamSnapshot,
};

fn sync_vec_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, next: &[T]) {
    let cur_len = model.row_count();
    let new_len = next.len();
    let common = cur_len.min(new_len);
    for (i, item) in next.iter().take(common).enumerate() {
        if model.row_data(i).as_ref() != Some(item) {
            model.set_row_data(i, item.clone());
        }
    }
    if new_len > cur_len {
        for item in &next[cur_len..] {
            model.push(item.clone());
        }
    } else if cur_len > new_len {
        for i in (new_len..cur_len).rev() {
            model.remove(i);
        }
    }
}

fn build_history_rows(items: &[ShazamHistoryItem], query: &str) -> Vec<ShazamHistoryRowModel> {
    let q = query.trim().to_ascii_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, h)| {
            q.is_empty()
                || h.title.to_ascii_lowercase().contains(&q)
                || h.artist.to_ascii_lowercase().contains(&q)
                || h.album.to_ascii_lowercase().contains(&q)
        })
        .map(|(idx, h)| {
            let label = if h.artist.is_empty() {
                h.title.clone()
            } else {
                format!("{} · {}", h.title, h.artist)
            };
            let meta = format!("{} · {}", h.time_label, h.source_label);
            ShazamHistoryRowModel {
                index: idx as i32,
                label: label.into(),
                meta: meta.into(),
            }
        })
        .collect()
}

pub struct ShazamBridge {
    ctrl: Rc<ShazamController>,
    config: Rc<RefCell<DyiConfig>>,
    last_snap: RefCell<Option<ShazamSnapshot>>,
    last_cover_ver: Cell<u64>,
    history_model: Rc<VecModel<ShazamHistoryRowModel>>,
    history_query: RefCell<String>,
    smooth_bars: RefCell<[f32; 6]>,
    smooth_level: Cell<f32>,
    ripple_phase: Cell<f32>,
    ripple_energy: Cell<f32>,
    silence_secs: Cell<f32>,
    was_listening: Cell<bool>,
    is_listening: Cell<bool>,
    is_matching: Cell<bool>,
    copied_timer: Cell<f32>,
    auto_collapse_countdown: Cell<f32>,
    pending_auto_collapse: Cell<bool>,
    probe_timer: Cell<f32>,
}

impl ShazamBridge {
    pub fn init(ui: &DyiLabWindow, config: Rc<RefCell<DyiConfig>>) -> Rc<Self> {
        let window = ui.as_weak();
        let ctrl = Rc::new(ShazamController::with_result_handler(move || {
            let _ = window.upgrade_in_event_loop(|ui| {
                ui.global::<ShazamState>().invoke_result_ready();
            });
        }));
        let history_model = Rc::new(VecModel::<ShazamHistoryRowModel>::default());
        let s = ui.global::<ShazamState>();
        s.set_history_rows(ModelRc::from(history_model.clone()));

        let (initial_source, auto_save, auto_collapse) = {
            let cfg = config.borrow();
            (
                AudioSource::from_index(cfg.shazam_source),
                cfg.shazam_auto_save_history,
                cfg.shazam_auto_collapse,
            )
        };
        ctrl.send(ShazamCommand::SetSource(initial_source));
        ctrl.send(ShazamCommand::SetAutoSaveHistory(auto_save));
        ctrl.send(ShazamCommand::ProbeDevices);
        s.set_source(initial_source.index());
        s.set_auto_save_history(auto_save);
        s.set_auto_collapse_6s(auto_collapse);

        let bridge = Rc::new(Self {
            ctrl: ctrl.clone(),
            config: config.clone(),
            last_snap: RefCell::new(None),
            last_cover_ver: Cell::new(0),
            history_model: history_model.clone(),
            history_query: RefCell::new(String::new()),
            smooth_bars: RefCell::new([0.18; 6]),
            smooth_level: Cell::new(0.0),
            ripple_phase: Cell::new(0.0),
            ripple_energy: Cell::new(0.0),
            silence_secs: Cell::new(0.0),
            was_listening: Cell::new(false),
            is_listening: Cell::new(false),
            is_matching: Cell::new(false),
            copied_timer: Cell::new(0.0),
            auto_collapse_countdown: Cell::new(0.0),
            pending_auto_collapse: Cell::new(false),
            probe_timer: Cell::new(0.0),
        });

        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_toggle_listen(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.global::<ShazamState>().set_subview(0);
                }
                c.toggle_listen();
            });
        }
        {
            let c = ctrl.clone();
            s.on_stop_listen(move || c.send(ShazamCommand::StopListen));
        }
        {
            let c = ctrl.clone();
            let cfg = config.clone();
            s.on_set_source(move |idx| {
                let src = AudioSource::from_index(idx);
                {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.shazam_source = src.index();
                    save_dyi_config(&cfg_mut);
                }
                c.send(ShazamCommand::SetSource(src));
                c.send(ShazamCommand::ProbeDevices);
            });
        }
        {
            let c = ctrl.clone();
            let cfg = config.clone();
            let ui_w = ui.as_weak();
            s.on_toggle_auto_save(move || {
                let next = {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.shazam_auto_save_history = !cfg_mut.shazam_auto_save_history;
                    save_dyi_config(&cfg_mut);
                    cfg_mut.shazam_auto_save_history
                };
                if let Some(u) = ui_w.upgrade() {
                    u.global::<ShazamState>().set_auto_save_history(next);
                }
                c.send(ShazamCommand::SetAutoSaveHistory(next));
            });
        }
        {
            let cfg = config.clone();
            let ui_w = ui.as_weak();
            s.on_toggle_auto_collapse(move || {
                let next = {
                    let mut cfg_mut = cfg.borrow_mut();
                    cfg_mut.shazam_auto_collapse = !cfg_mut.shazam_auto_collapse;
                    save_dyi_config(&cfg_mut);
                    cfg_mut.shazam_auto_collapse
                };
                if let Some(u) = ui_w.upgrade() {
                    u.global::<ShazamState>().set_auto_collapse_6s(next);
                }
            });
        }
        {
            let c = ctrl.clone();
            let b_weak = Rc::downgrade(&bridge);
            let ui_w = ui.as_weak();
            s.on_copy_result(move || {
                let snap = c.snapshot();
                if !snap.title.is_empty() {
                    let text = if snap.artist.is_empty() {
                        snap.title
                    } else {
                        format!("{} - {}", snap.artist, snap.title)
                    };
                    write_clipboard_text(&text);
                    if let Some(b) = b_weak.upgrade() {
                        b.copied_timer.set(2.4);
                    }
                    if let Some(u) = ui_w.upgrade() {
                        u.global::<ShazamState>().set_share_copied(true);
                    }
                }
            });
        }
        {
            let c = ctrl.clone();
            let b_weak = Rc::downgrade(&bridge);
            let ui_w = ui.as_weak();
            s.on_copy_share_text(move || {
                let snap = c.snapshot();
                if !snap.title.is_empty() {
                    let text = if snap.artist.is_empty() {
                        format!("{} (Official Audio)", snap.title)
                    } else {
                        format!("{} - {} (Official Audio)", snap.artist, snap.title)
                    };
                    write_clipboard_text(&text);
                    if let Some(b) = b_weak.upgrade() {
                        b.copied_timer.set(2.4);
                    }
                    if let Some(u) = ui_w.upgrade() {
                        u.global::<ShazamState>().set_share_copied(true);
                    }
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
            s.on_open_apple_music(move || {
                let snap = c.snapshot();
                if !snap.apple_music_url.is_empty() {
                    open_url(&snap.apple_music_url);
                } else if !snap.title.is_empty() {
                    let q = percent_encode_query(&format!("{} {}", snap.title, snap.artist));
                    open_url(&format!("https://music.apple.com/search?term={}", q));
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
            let ui_w = ui.as_weak();
            s.on_select_history(move |idx| {
                if idx >= 0 {
                    c.send(ShazamCommand::SelectHistory(idx as usize));
                    if let Some(u) = ui_w.upgrade() {
                        let st = u.global::<ShazamState>();
                        st.set_share_copied(false);
                        st.set_subview(1);
                    }
                }
            });
        }
        {
            let c = ctrl.clone();
            s.on_clear_history(move || c.send(ShazamCommand::ClearHistory));
        }
        {
            let b_weak = Rc::downgrade(&bridge);
            s.on_set_history_query(move |q| {
                if let Some(b) = b_weak.upgrade() {
                    *b.history_query.borrow_mut() = q.to_string();
                    let snap = b.ctrl.snapshot();
                    let rows = build_history_rows(&snap.history, &b.history_query.borrow());
                    sync_vec_model(&b.history_model, &rows);
                }
            });
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_open_subview(move |sv| {
                if let Some(u) = ui_w.upgrade() {
                    let st = u.global::<ShazamState>();
                    st.set_subview(sv);
                    st.set_share_copied(false);
                }
                if sv == 2 || sv == 3 {
                    c.send(ShazamCommand::ProbeDevices);
                }
            });
        }
        {
            let c = ctrl.clone();
            let ui_w = ui.as_weak();
            s.on_dismiss_status(move || {
                if let Some(u) = ui_w.upgrade() {
                    u.global::<ShazamState>().set_subview(0);
                }
                c.send(ShazamCommand::DismissStatus);
            });
        }

        let weak = Rc::downgrade(&bridge);
        let window = ui.as_weak();
        s.on_result_ready(move || {
            if let (Some(b), Some(ui)) = (weak.upgrade(), window.upgrade()) {
                b.sync(&ui);
                let st = ui.global::<ShazamState>();
                if st.get_has_result() {
                    st.set_subview(1);
                    if b.config.borrow().shazam_auto_collapse {
                        b.auto_collapse_countdown.set(6.0);
                    }
                }
            }
        });
        bridge
    }

    pub fn toggle_listen_hotkey(&self, ui: &DyiLabWindow) {
        ui.global::<ShazamState>().set_subview(0);
        self.ctrl.toggle_listen();
    }

    pub fn take_auto_collapse_request(&self) -> bool {
        self.pending_auto_collapse.replace(false)
    }

    pub fn is_animating(&self) -> bool {
        self.is_listening.get()
            || self.is_matching.get()
            || self.was_listening.get()
            || self.copied_timer.get() > 0.0
            || self.auto_collapse_countdown.get() > 0.0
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
        st.set_elapsed_secs(snap.elapsed_secs as i32);
        st.set_remaining_secs(snap.remaining_secs as i32);
        st.set_live_db_text(snap.live_db_text.clone().into());
        st.set_input_meter_level(snap.audio_level.clamp(0.0, 1.0));
        st.set_device_loopback_name(snap.device_loopback_name.clone().into());
        st.set_device_mic_name(snap.device_mic_name.clone().into());
        st.set_status(snap.status_text.clone().into());
        st.set_has_result(snap.has_result);
        st.set_not_found(snap.not_found);
        st.set_has_error(snap.has_error);
        st.set_error_title(snap.error_title.clone().into());
        st.set_error_detail(snap.error_detail.clone().into());
        st.set_title(snap.title.clone().into());
        st.set_artist(snap.artist.clone().into());
        st.set_genre(snap.genre.clone().into());

        // Format "Artist · Album (Year)" subtitle cleanly
        let mut meta_parts: Vec<String> = Vec::new();
        if !snap.artist.is_empty() {
            meta_parts.push(snap.artist.clone());
        }
        if !snap.album.is_empty() {
            if !snap.release_year.is_empty() {
                meta_parts.push(format!("{} ({})", snap.album, snap.release_year));
            } else {
                meta_parts.push(snap.album.clone());
            }
        } else if !snap.release_year.is_empty() {
            meta_parts.push(snap.release_year.clone());
        } else if !snap.genre.is_empty() {
            meta_parts.push(snap.genre.clone());
        }
        st.set_track_meta(meta_parts.join(" · ").into());
        st.set_lyrics_snippet(snap.lyrics_snippet.clone().into());
        st.set_lyrics_time(snap.lyrics_time_label.clone().into());

        let share_text = if snap.title.is_empty() {
            String::new()
        } else if snap.artist.is_empty() {
            format!("{} (Official Audio)", snap.title)
        } else {
            format!("{} - {} (Official Audio)", snap.artist, snap.title)
        };
        st.set_share_text(share_text.into());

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

        let fmt_hist = |item: Option<&ShazamHistoryItem>| -> (String, String) {
            match item {
                Some(h) => {
                    let label = if h.artist.is_empty() {
                        h.title.clone()
                    } else {
                        format!("{} · {}", h.title, h.artist)
                    };
                    let meta = format!("{} · {}", h.time_label, h.source_label);
                    (label, meta)
                }
                None => (String::new(), String::new()),
            }
        };
        let (h0, m0) = fmt_hist(snap.history.first());
        let (h1, m1) = fmt_hist(snap.history.get(1));
        st.set_hist_count(snap.history.len() as i32);
        st.set_hist_0(h0.into());
        st.set_hist_0_meta(m0.into());
        st.set_hist_1(h1.into());
        st.set_hist_1_meta(m1.into());

        let rows = build_history_rows(&snap.history, &self.history_query.borrow());
        sync_vec_model(&self.history_model, &rows);

        *self.last_snap.borrow_mut() = Some(snap);
    }

    /// 120Hz beat-reactive Shazam orb pulse + 3 concentric ripples + 6-bar waveform + Subview 3 meter.
    pub fn tick_wave(&self, ui: &DyiLabWindow, dt: f32) {
        self.sync(ui);
        let dt = dt.clamp(0.001, 0.05);

        // Transient "Đã chép" reset
        if self.copied_timer.get() > 0.0 {
            let rem = (self.copied_timer.get() - dt).max(0.0);
            self.copied_timer.set(rem);
            if rem == 0.0 {
                ui.global::<ShazamState>().set_share_copied(false);
            }
        }

        // 6-second auto-collapse after match if enabled
        if self.auto_collapse_countdown.get() > 0.0 {
            let rem = (self.auto_collapse_countdown.get() - dt).max(0.0);
            self.auto_collapse_countdown.set(rem);
            if rem == 0.0 {
                self.pending_auto_collapse.set(true);
            }
        }

        // Periodic live dB probe while Subview 3 (Audio Source & Options) is visible on screen
        if ui.get_active_tab() == 7 && ui.global::<ShazamState>().get_subview() == 3 {
            let pt = self.probe_timer.get() + dt;
            if pt >= 0.25 {
                self.probe_timer.set(0.0);
                if !self.is_listening.get() && !self.is_matching.get() {
                    self.ctrl.send(ShazamCommand::ProbeDevices);
                }
            } else {
                self.probe_timer.set(pt);
            }
        }

        let listening = self.is_listening.get();
        let matching = self.is_matching.get();
        let active = listening || matching;

        if !active {
            if self.was_listening.get() {
                self.was_listening.set(false);
                self.smooth_level.set(0.0);
                self.ripple_energy.set(0.0);
                self.silence_secs.set(0.0);
                *self.smooth_bars.borrow_mut() = [0.18; 6];
                let st = ui.global::<ShazamState>();
                st.set_orb_scale(1.0);
                st.set_hearing_sound(false);
                st.set_silent_hint(false);
                st.set_ripple_a0(0.0);
                st.set_ripple_a1(0.0);
                st.set_ripple_a2(0.0);
                st.set_wave_0(0.26);
                st.set_wave_1(0.68);
                st.set_wave_2(0.42);
                st.set_wave_3(0.88);
                st.set_wave_4(0.36);
                st.set_wave_5(0.58);
            }
            return;
        }

        if !self.was_listening.get() {
            self.was_listening.set(true);
            self.silence_secs.set(0.0);
            self.smooth_level.set(0.0);
            self.ripple_energy.set(0.0);
        }

        let raw_level = if listening {
            self.ctrl.live_audio_level().clamp(0.0, 1.0)
        } else {
            0.0
        };

        let cur = self.smooth_level.get();
        let rate = if raw_level > cur { 24.0 } else { 9.0 };
        let mut smoothed = cur + (raw_level - cur) * (1.0 - (-dt * rate).exp());
        if smoothed < 0.008 && raw_level < 0.005 {
            smoothed = 0.0;
        }
        self.smooth_level.set(smoothed);

        let hearing = listening && raw_level >= 0.015;
        let sil = if hearing || matching {
            0.0
        } else {
            self.silence_secs.get() + dt
        };
        self.silence_secs.set(sil);
        let silent_hint = listening && sil >= 1.2;

        let r_target = if hearing { smoothed.max(0.25) } else { 0.0 };
        let r_cur = self.ripple_energy.get();
        let r_rate = if r_target > r_cur { 12.0 } else { 5.5 };
        let mut r_energy = r_cur + (r_target - r_cur) * (1.0 - (-dt * r_rate).exp());
        if r_energy < 0.006 && r_target == 0.0 {
            r_energy = 0.0;
        }
        self.ripple_energy.set(r_energy);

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
            st.set_elapsed_secs(self.ctrl.live_elapsed_secs() as i32);
            st.set_input_meter_level(smoothed);
            st.set_live_db_text(format!("{:.0} dB", self.ctrl.live_db()).into());
        }
        st.set_hearing_sound(hearing || smoothed > 0.02);
        st.set_silent_hint(silent_hint);

        let orb_scale = if smoothed > 0.008 {
            1.0 + smoothed * 0.24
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

        let raw_bands = if listening {
            self.ctrl.live_bands()
        } else {
            [0.0; 6]
        };
        let mut bars = self.smooth_bars.borrow_mut();
        for i in 0..6 {
            let target = (0.18 + raw_bands[i] * 0.82).clamp(0.18, 1.0);
            let rate = if target > bars[i] { 30.0 } else { 11.0 };
            bars[i] += (target - bars[i]) * (1.0 - (-dt * rate).exp());
        }
        st.set_wave_0(bars[0]);
        st.set_wave_1(bars[1]);
        st.set_wave_2(bars[2]);
        st.set_wave_3(bars[3]);
        st.set_wave_4(bars[4]);
        st.set_wave_5(bars[5]);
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
