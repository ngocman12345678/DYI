use std::collections::HashMap;
use std::path::PathBuf;

use crate::core::platform::{self, TaskbarApp};
use crate::core::spring::{Spring, SpringParams};

pub const DOCK_WINDOW_WIDTH: f32 = 980.0;
pub const DOCK_WINDOW_HEIGHT: f32 = 128.0;
pub const DOCK_MENU_WIDTH: f32 = 232.0;
pub const DOCK_MENU_HEIGHT: f32 = 304.0;

pub const BASE_ICON_SIZE: f32 = 40.0;
pub const ICON_GAP: f32 = 8.0;
pub const DIVIDER_GAP: f32 = 22.0;
pub const DOCK_BAR_HEIGHT: f32 = 62.0;
pub const MAX_DOCK_APPS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockStyle {
    Floating = 0,
    EdgeFlush = 1,
    Cut = 2,
}

impl DockStyle {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Floating,
            1 => Self::EdgeFlush,
            2 => Self::Cut,
            _ => Self::Floating,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Clone)]
pub struct PinnedApp {
    pub exe_path: String,
    pub app_name: String,
    pub icon: slint::Image,
}

#[derive(Debug, Clone)]
pub struct DockIconFrame {
    pub index: usize,
    pub hwnd: isize,
    pub app_name: String,
    pub exe_path: String,
    pub icon: slint::Image,
    pub has_icon: bool,
    pub is_running: bool,
    pub is_pinned: bool,
    pub is_focused: bool,
    pub is_minimized: bool,
    pub is_topmost: bool,
    pub has_custom_icon: bool,
    pub window_count: usize,
    pub active_win_idx: i32,
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

#[derive(Debug, Clone)]
pub struct DockFrame {
    pub style_kind: i32,
    pub bar_x: f32,
    pub bar_y: f32,
    pub bar_w: f32,
    pub bar_h: f32,
    pub radius_top: f32,
    pub radius_bottom: f32,
    pub chamfer: f32,
    pub tray_x: f32,
    pub tray_width: f32,
    pub tooltip_visible: bool,
    pub tooltip_text: String,
    pub tooltip_x: f32,
    pub tooltip_y: f32,
    pub items: Vec<DockIconFrame>,
}

struct DockSlot {
    group_key: String,
    app: TaskbarApp,
    windows: Vec<TaskbarApp>,
    last_active_hwnd: isize,
    is_running: bool,
    is_pinned: bool,
    has_custom_icon: bool,
    scale: Spring,
}

fn group_key_for(exe_path: &str, app_name: &str, hwnd: isize) -> String {
    let exe = exe_path.trim();
    if !exe.is_empty() {
        exe.to_lowercase()
    } else {
        let name = app_name.trim();
        if !name.is_empty() {
            format!("name:{}", name.to_lowercase())
        } else {
            format!("hwnd:{}", hwnd)
        }
    }
}

fn data_dir_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn pinned_storage_path() -> PathBuf {
    data_dir_path().join("pinned_apps.tsv")
}

fn custom_icons_storage_path() -> PathBuf {
    data_dir_path().join("custom_icons.tsv")
}

fn load_custom_icons() -> HashMap<String, (String, slint::Image)> {
    let mut map = HashMap::new();
    let Ok(content) = std::fs::read_to_string(custom_icons_storage_path()) else {
        return map;
    };
    for line in content.lines() {
        let mut parts = line.splitn(2, '\t');
        let Some(exe_lower) = parts.next().map(|s| s.trim().to_lowercase()) else {
            continue;
        };
        let Some(icon_path) = parts.next().map(|s| s.trim().to_string()) else {
            continue;
        };
        if !exe_lower.is_empty() && !icon_path.is_empty() {
            if let Some(img) = platform::load_custom_icon_image(&icon_path) {
                map.insert(exe_lower, (icon_path, img));
            }
        }
    }
    map
}

fn save_custom_icons(map: &HashMap<String, (String, slint::Image)>) {
    let mut out = String::new();
    for (exe_lower, (icon_path, _)) in map {
        out.push_str(exe_lower);
        out.push('\t');
        out.push_str(icon_path);
        out.push('\n');
    }
    let _ = std::fs::write(custom_icons_storage_path(), out);
}

fn load_pinned_apps() -> Vec<PinnedApp> {
    let path = pinned_storage_path();
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    content
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(2, '\t');
            let exe_path = parts.next()?.trim().to_string();
            let app_name = parts.next()?.trim().to_string();
            if exe_path.is_empty() || app_name.is_empty() {
                None
            } else {
                Some(PinnedApp {
                    exe_path,
                    app_name,
                    icon: slint::Image::default(),
                })
            }
        })
        .collect()
}

fn save_pinned_apps(pinned: &[PinnedApp]) {
    let path = pinned_storage_path();
    let mut out = String::new();
    for p in pinned {
        out.push_str(&p.exe_path);
        out.push('\t');
        out.push_str(&p.app_name);
        out.push('\n');
    }
    let _ = std::fs::write(path, out);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockVisibility {
    #[default]
    Shown,
    AutoHide,
    WinOnly,
    Hidden,
}

impl DockVisibility {
    pub fn for_window(mode: i32, maximized: bool, fullscreen: bool, game_lock: bool) -> Self {
        match mode {
            2 => {
                if game_lock {
                    Self::WinOnly
                } else {
                    Self::AutoHide
                }
            }
            1 if maximized || fullscreen => {
                if game_lock {
                    Self::WinOnly
                } else {
                    Self::AutoHide
                }
            }
            _ => Self::Shown,
        }
    }
}

#[derive(Default)]
pub struct EdgeReveal {
    until: Option<std::time::Instant>,
    win_revealed: bool,
}

impl EdgeReveal {
    pub fn toggle_win_reveal(&mut self) -> bool {
        self.win_revealed = !self.win_revealed;
        self.win_revealed
    }

    pub fn dismiss_win_reveal(&mut self) {
        self.win_revealed = false;
    }

    pub fn is_win_revealed(&self) -> bool {
        self.win_revealed
    }

    pub fn update(&mut self, mode: DockVisibility, edge: bool, over: bool, menu: bool, now: std::time::Instant) -> bool {
        if mode == DockVisibility::WinOnly {
            self.until = None;
            return self.win_revealed || menu;
        }
        self.win_revealed = false;
        if mode != DockVisibility::AutoHide {
            self.until = None;
            return mode == DockVisibility::Shown;
        }
        if edge || over || menu {
            self.until = Some(now + std::time::Duration::from_millis(450));
        }
        self.until.is_some_and(|until| now < until)
    }
}

pub struct DockSpringRig {
    pub style: DockStyle,
    pub visible: bool,
    pub visibility: DockVisibility,
    pub reveal: EdgeReveal,
    pub magnify_enabled: bool,
    pub show_tray: bool,
    pub show_clock: bool,
    pub show_power: bool,
    pinned_apps: Vec<PinnedApp>,
    custom_icons: HashMap<String, (String, slint::Image)>,
    slots: Vec<DockSlot>,
    bar_width: Spring,
    bar_bottom_margin: Spring,
    bar_radius_top: Spring,
    bar_radius_bottom: Spring,
    bar_chamfer: Spring,
    hovered_idx: Option<usize>,
}

impl DockSpringRig {
    pub fn new() -> Self {
        Self {
            style: DockStyle::Floating,
            visible: true,
            visibility: DockVisibility::Shown,
            reveal: EdgeReveal::default(),
            magnify_enabled: true,
            show_tray: true,
            show_clock: true,
            show_power: true,
            pinned_apps: load_pinned_apps(),
            custom_icons: load_custom_icons(),
            slots: Vec::new(),
            bar_width: Spring::new(240.0),
            bar_bottom_margin: Spring::new(10.0),
            bar_radius_top: Spring::new(20.0),
            bar_radius_bottom: Spring::new(20.0),
            bar_chamfer: Spring::new(0.0),
            hovered_idx: None,
        }
    }

    pub fn set_style(&mut self, style: DockStyle) {
        self.style = style;
        match style {
            DockStyle::Floating => {
                self.bar_bottom_margin.set_target(10.0);
                self.bar_radius_top.set_target(20.0);
                self.bar_radius_bottom.set_target(20.0);
                self.bar_chamfer.set_target(0.0);
            }
            DockStyle::EdgeFlush => {
                self.bar_bottom_margin.set_target(0.0);
                self.bar_radius_top.set_target(18.0);
                self.bar_radius_bottom.set_target(0.0);
                self.bar_chamfer.set_target(0.0);
            }
            DockStyle::Cut => {
                self.bar_bottom_margin.set_target(10.0);
                self.bar_radius_top.set_target(0.0);
                self.bar_radius_bottom.set_target(0.0);
                self.bar_chamfer.set_target(14.0);
            }
        }
        let target_w = self.compute_target_bar_width();
        self.bar_width.set_target(target_w);
    }

    pub fn toggle_pin_app(&mut self, exe_path: &str, app_name: &str, icon: slint::Image) -> bool {
        if exe_path.trim().is_empty() {
            return false;
        }
        let lower = exe_path.to_lowercase();
        if let Some(pos) = self
            .pinned_apps
            .iter()
            .position(|p| p.exe_path.to_lowercase() == lower)
        {
            self.pinned_apps.remove(pos);
            save_pinned_apps(&self.pinned_apps);
            false
        } else {
            self.pinned_apps.push(PinnedApp {
                exe_path: exe_path.to_string(),
                app_name: app_name.to_string(),
                icon,
            });
            save_pinned_apps(&self.pinned_apps);
            true
        }
    }

    pub fn add_pinned_exe(&mut self, exe_path: &str) -> bool {
        if exe_path.trim().is_empty() {
            return false;
        }
        let lower = exe_path.to_lowercase();
        if self
            .pinned_apps
            .iter()
            .any(|p| p.exe_path.to_lowercase() == lower)
        {
            return false;
        }
        let file_stem = std::path::Path::new(exe_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("App");
        let mut chars = file_stem.chars();
        let app_name = match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => "App".to_string(),
        };
        let icon = platform::get_icon_for_exe_native(exe_path);
        self.pinned_apps.push(PinnedApp {
            exe_path: exe_path.to_string(),
            app_name,
            icon,
        });
        save_pinned_apps(&self.pinned_apps);
        true
    }

    pub fn set_custom_icon(&mut self, exe_path: &str, icon_file_path: &str) -> bool {
        if exe_path.trim().is_empty() || icon_file_path.trim().is_empty() {
            return false;
        }
        let Some(img) = platform::load_custom_icon_image(icon_file_path) else {
            return false;
        };
        self.custom_icons
            .insert(exe_path.to_lowercase(), (icon_file_path.to_string(), img));
        save_custom_icons(&self.custom_icons);
        true
    }

    pub fn reset_custom_icon(&mut self, exe_path: &str) {
        if self.custom_icons.remove(&exe_path.to_lowercase()).is_some() {
            save_custom_icons(&self.custom_icons);
        }
    }

    pub fn get_slot_info(&self, idx: usize) -> Option<DockIconFrame> {
        self.frame().items.into_iter().nth(idx)
    }

    /// Pick which window HWND to activate when the user left-clicks a Dock icon.
    /// - Single-window app -> `(hwnd, true)` (toggle focus/minimize).
    /// - Multi-window app -> `(hwnd, false)` (cycle smoothly through open windows 1 → 2 → ...).
    /// - Closed pinned app -> `None` (caller launches `exe_path`).
    pub fn next_window_to_activate(&mut self, idx: usize) -> Option<(isize, bool)> {
        let slot = self.slots.get_mut(idx)?;
        if !slot.is_running || slot.windows.is_empty() {
            return None;
        }
        if slot.windows.len() == 1 {
            return Some((slot.windows[0].hwnd, true));
        }

        let focused_pos = slot.windows.iter().position(|w| w.is_focused);
        let next_pos = match focused_pos {
            Some(cur) => (cur + 1) % slot.windows.len(),
            None => slot
                .windows
                .iter()
                .position(|w| w.hwnd == slot.last_active_hwnd)
                .unwrap_or(0),
        };

        let target_hwnd = slot.windows[next_pos].hwnd;
        slot.last_active_hwnd = target_hwnd;
        for (i, w) in slot.windows.iter_mut().enumerate() {
            w.is_focused = i == next_pos;
        }
        slot.app.hwnd = target_hwnd;
        slot.app.is_focused = true;
        slot.app.is_minimized = false;
        Some((target_hwnd, false))
    }

    fn slot_signature(slot: &DockSlot) -> (String, usize, i32, bool, bool, bool, isize, bool, bool) {
        let active_idx = if slot.is_running {
            slot.windows
                .iter()
                .position(|w| w.is_focused)
                .map(|i| i.min(3) as i32)
                .unwrap_or(-1)
        } else {
            -1
        };
        (
            slot.group_key.clone(),
            slot.windows.len(),
            active_idx,
            slot.is_running,
            slot.app.is_minimized,
            slot.is_pinned,
            slot.app.hwnd,
            slot.app.icon.size().width > 0,
            slot.has_custom_icon,
        )
    }

    pub fn effective_tray_width(&self) -> f32 {
        #[cfg(windows)]
        {
            let mut w = 0.0_f32;
            let mut groups = 0_u32;
            if self.show_tray {
                // hidden(30) + gap(5) + search(30) + gap(5) + unified control pill(90) = 160
                w += 160.0;
                groups += 1;
            }
            if self.show_clock {
                w += 82.0;
                groups += 1;
            }
            if self.show_power {
                w += 34.0;
                groups += 1;
            }
            if groups > 1 {
                w += (groups - 1) as f32 * 5.0;
            }
            w
        }
        #[cfg(not(windows))]
        {
            let mut w = 0.0_f32;
            let mut groups = 0_u32;
            if self.show_tray {
                w += 36.0;
                groups += 1;
            }
            if self.show_clock {
                w += 90.0;
                groups += 1;
            }
            if groups > 1 {
                w += 9.0;
            }
            w
        }
    }

    pub fn refresh_bar_target(&mut self) {
        let target_w = self.compute_target_bar_width();
        self.bar_width.set_target(target_w);
    }

    fn icon_pitch(&self) -> f32 {
        let gaps = self.slots.len().saturating_sub(1).max(1) as f32;
        let tray_w = self.effective_tray_width();
        let div_gap = if tray_w > 0.5 { DIVIDER_GAP } else { 0.0 };
        let available = DOCK_WINDOW_WIDTH - 24.0 - 2.0 * self.safe_pad_x()
            - div_gap - tray_w - BASE_ICON_SIZE;
        (available / gaps).min(BASE_ICON_SIZE + ICON_GAP)
    }

    fn compute_target_bar_width(&self) -> f32 {
        let slot_count = self.slots.len();
        let icons_total_w = if slot_count == 0 {
            0.0
        } else {
            (slot_count as f32) * BASE_ICON_SIZE + ((slot_count - 1) as f32) * ICON_GAP
        };
        let pad_x = self.safe_pad_x();
        let tray_w = self.effective_tray_width();
        let divider_gap = if slot_count == 0 || tray_w <= 0.5 {
            0.0
        } else {
            DIVIDER_GAP
        };
        (pad_x * 2.0 + icons_total_w + divider_gap + tray_w)
            .clamp(120.0, DOCK_WINDOW_WIDTH - 24.0)
    }

    fn resolve_custom_icon(&self, exe_path: &str) -> Option<slint::Image> {
        if exe_path.is_empty() {
            return None;
        }
        self.custom_icons
            .get(&exe_path.to_lowercase())
            .map(|(_, img)| img.clone())
    }

    /// Merge pinned apps (always shown first) with live running Windows apps, grouping
    /// multiple windows of the same executable (e.g. 2 Explorer windows) into one icon.
    /// Returns `true` if the visible slot list, window counts, or focus indicators changed.
    pub fn sync_apps(&mut self, live_apps: Vec<TaskbarApp>) -> bool {
        let prev_sigs: Vec<_> = self.slots.iter().map(Self::slot_signature).collect();

        // Group all live windows by normalized executable/app key
        let mut group_order: Vec<String> = Vec::new();
        let mut grouped: HashMap<String, Vec<TaskbarApp>> = HashMap::new();
        for app in live_apps {
            let key = group_key_for(&app.exe_path, &app.app_name, app.hwnd);
            if !grouped.contains_key(&key) {
                group_order.push(key.clone());
            }
            grouped.entry(key).or_default().push(app);
        }

        let mut next_slots = Vec::with_capacity(MAX_DOCK_APPS);

        // Helper: preserve stable per-window order & last_active_hwnd from any previous slot
        let build_running_slot = |prev_slots: &[DockSlot],
                                  group_key: String,
                                  mut raw_windows: Vec<TaskbarApp>,
                                  is_pinned: bool,
                                  custom_icon: Option<slint::Image>|
         -> DockSlot {
            let prev = prev_slots.iter().find(|s| s.group_key == group_key);

            // Preserve existing HWND order so indicator dots never jump when switching windows
            let mut ordered: Vec<TaskbarApp> = Vec::with_capacity(raw_windows.len());
            if let Some(prev_slot) = prev {
                for pw in &prev_slot.windows {
                    if let Some(pos) = raw_windows.iter().position(|w| w.hwnd == pw.hwnd) {
                        ordered.push(raw_windows.remove(pos));
                    }
                }
            }
            ordered.extend(raw_windows);

            let prev_last_hwnd = prev.map(|s| s.last_active_hwnd).unwrap_or(0);
            let focused_win = ordered.iter().find(|w| w.is_focused);
            let primary_idx = ordered
                .iter()
                .position(|w| w.is_focused)
                .or_else(|| ordered.iter().position(|w| w.hwnd == prev_last_hwnd))
                .unwrap_or(0);

            let last_active_hwnd = focused_win
                .map(|w| w.hwnd)
                .or_else(|| {
                    if ordered.iter().any(|w| w.hwnd == prev_last_hwnd) {
                        Some(prev_last_hwnd)
                    } else {
                        ordered.first().map(|w| w.hwnd)
                    }
                })
                .unwrap_or(0);

            let mut rep = ordered[primary_idx].clone();
            rep.is_focused = ordered.iter().any(|w| w.is_focused);
            rep.is_minimized = !ordered.is_empty() && ordered.iter().all(|w| w.is_minimized);
            rep.is_topmost = ordered.iter().any(|w| w.is_topmost);
            if rep.icon.size().width == 0 {
                if let Some(with_icon) = ordered.iter().find(|w| w.icon.size().width > 0) {
                    rep.icon = with_icon.icon.clone();
                }
            }

            let has_custom_icon = custom_icon.is_some();
            if let Some(img) = custom_icon {
                rep.icon = img;
            }

            let mut scale = prev
                .map(|s| s.scale)
                .unwrap_or_else(|| Spring::new(if is_pinned { 0.75 } else { 0.65 }));
            scale.set_target(1.0);

            DockSlot {
                group_key,
                app: rep,
                windows: ordered,
                last_active_hwnd,
                is_running: true,
                is_pinned,
                has_custom_icon,
                scale,
            }
        };

        // 1. Pinned apps first (claim ALL running windows belonging to each pinned exe)
        for pin in &mut self.pinned_apps {
            if next_slots.len() >= MAX_DOCK_APPS {
                break;
            }
            let pin_key = group_key_for(&pin.exe_path, &pin.app_name, 0);
            let custom = if pin.exe_path.is_empty() {
                None
            } else {
                self.custom_icons
                    .get(&pin.exe_path.to_lowercase())
                    .map(|(_, img)| img.clone())
            };

            if let Some(live_windows) = grouped.remove(&pin_key) {
                if let Some(w) = live_windows.iter().find(|w| w.icon.size().width > 0) {
                    pin.icon = w.icon.clone();
                }
                next_slots.push(build_running_slot(
                    &self.slots,
                    pin_key,
                    live_windows,
                    true,
                    custom,
                ));
            } else {
                if pin.icon.size().width == 0 {
                    pin.icon = platform::get_icon_for_exe_native(&pin.exe_path);
                }
                let has_custom_icon = custom.is_some();
                let icon = custom.unwrap_or_else(|| pin.icon.clone());
                let prev_scale = self
                    .slots
                    .iter()
                    .find(|s| s.group_key == pin_key)
                    .map(|s| s.scale)
                    .unwrap_or_else(|| Spring::new(0.75));
                let mut scale = prev_scale;
                scale.set_target(1.0);

                next_slots.push(DockSlot {
                    group_key: pin_key,
                    app: TaskbarApp {
                        hwnd: 0,
                        title: pin.app_name.clone(),
                        app_name: pin.app_name.clone(),
                        exe_path: pin.exe_path.clone(),
                        icon,
                        is_focused: false,
                        is_minimized: false,
                        is_topmost: false,
                    },
                    windows: Vec::new(),
                    last_active_hwnd: 0,
                    is_running: false,
                    is_pinned: true,
                    has_custom_icon,
                    scale,
                });
            }
        }

        // 2. Remaining non-pinned running app groups (preserve existing order, then append new)
        let prev_unpinned_keys: Vec<String> = self
            .slots
            .iter()
            .filter(|s| !s.is_pinned)
            .map(|s| s.group_key.clone())
            .collect();

        for key in prev_unpinned_keys {
            if next_slots.len() >= MAX_DOCK_APPS {
                break;
            }
            if let Some(live_windows) = grouped.remove(&key) {
                let custom = live_windows
                    .first()
                    .and_then(|w| self.resolve_custom_icon(&w.exe_path));
                next_slots.push(build_running_slot(
                    &self.slots,
                    key,
                    live_windows,
                    false,
                    custom,
                ));
            }
        }

        for key in group_order {
            if next_slots.len() >= MAX_DOCK_APPS {
                break;
            }
            if let Some(live_windows) = grouped.remove(&key) {
                let custom = live_windows
                    .first()
                    .and_then(|w| self.resolve_custom_icon(&w.exe_path));
                next_slots.push(build_running_slot(
                    &self.slots,
                    key,
                    live_windows,
                    false,
                    custom,
                ));
            }
        }

        self.slots = next_slots;
        if let Some(h) = self.hovered_idx {
            if h >= self.slots.len() {
                self.hovered_idx = None;
            }
        }

        // CRITICAL: Immediately update bar_width spring target so closing/opening apps
        // triggers smooth 120Hz Dock resizing right away without waiting for mouse hover!
        let target_w = self.compute_target_bar_width();
        self.bar_width.set_target(target_w);

        let next_sigs: Vec<_> = self.slots.iter().map(Self::slot_signature).collect();
        next_sigs != prev_sigs
    }

    fn safe_pad_x(&self) -> f32 {
        match self.style {
            DockStyle::Cut => 22.0,
            _ => 16.0,
        }
    }

    pub fn update_cursor(&mut self, cursor: Option<(f32, f32)>) {
        let bar_h = DOCK_BAR_HEIGHT;
        let bar_y = DOCK_WINDOW_HEIGHT - self.bar_bottom_margin.value - bar_h;
        let bar_w = self.bar_width.value;
        let bar_x = (DOCK_WINDOW_WIDTH - bar_w) * 0.5;
        let pad_x = self.safe_pad_x();

        let in_dock_band = match cursor {
            Some((cx, cy)) => {
                cx >= bar_x - 8.0
                    && cx <= bar_x + bar_w + 8.0
                    && cy >= bar_y - 24.0
                    && cy <= DOCK_WINDOW_HEIGHT
            }
            None => false,
        };

        if !in_dock_band || self.slots.is_empty() {
            self.hovered_idx = None;
            for slot in &mut self.slots {
                slot.scale.set_target(1.0);
            }
            return;
        }

        let Some((cx, _)) = cursor else { return; };
        let pitch = self.icon_pitch();
        let mut closest_idx = None;
        let mut closest_dist = f32::MAX;

        for i in 0..self.slots.len() {
            let slot_center_x = bar_x + pad_x + (i as f32) * pitch + BASE_ICON_SIZE * 0.5;
            let dist = (cx - slot_center_x).abs();
            if dist <= pitch * 0.52 && dist < closest_dist {
                closest_dist = dist;
                closest_idx = Some(i);
            }
        }

        self.hovered_idx = closest_idx;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if Some(i) == closest_idx && self.magnify_enabled {
                slot.scale.set_target(1.28);
            } else {
                slot.scale.set_target(1.0);
            }
        }
    }

    pub fn is_active(&self) -> bool {
        !self.bar_width.is_settled(0.08, 0.4)
            || !self.bar_bottom_margin.is_settled(0.05, 0.25)
            || !self.bar_radius_top.is_settled(0.05, 0.25)
            || !self.bar_radius_bottom.is_settled(0.05, 0.25)
            || !self.bar_chamfer.is_settled(0.05, 0.25)
            || self
                .slots
                .iter()
                .any(|s| !s.scale.is_settled(0.004, 0.02))
    }

    pub fn step(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.min(0.05);
        let icon_spring = SpringParams {
            stiffness: 360.0,
            damping: 26.0,
            mass: 0.70,
        };
        let bar_spring = SpringParams {
            stiffness: 280.0,
            damping: 27.0,
            mass: 0.80,
        };

        for slot in &mut self.slots {
            slot.scale.step(dt, icon_spring);
        }

        // Fixed bar width based on icon count (never wobbles when hovering individual icons)
        let target_w = self.compute_target_bar_width();
        self.bar_width.set_target(target_w);

        self.bar_width.step(dt, bar_spring);
        self.bar_bottom_margin.step(dt, bar_spring);
        self.bar_radius_top.step(dt, bar_spring);
        self.bar_radius_bottom.step(dt, bar_spring);
        self.bar_chamfer.step(dt, bar_spring);
    }

    pub fn frame(&self) -> DockFrame {
        let bar_h = DOCK_BAR_HEIGHT;
        let bar_w = self.bar_width.value.clamp(220.0, DOCK_WINDOW_WIDTH - 24.0);
        let bar_x = (DOCK_WINDOW_WIDTH - bar_w) * 0.5;
        let bar_y = DOCK_WINDOW_HEIGHT - self.bar_bottom_margin.value.max(0.0) - bar_h;
        let pad_x = self.safe_pad_x();
        let pitch = self.icon_pitch();

        let mut items = Vec::with_capacity(self.slots.len());

        let mut tooltip_visible = false;
        let mut tooltip_text = String::new();
        let mut tooltip_x = DOCK_WINDOW_WIDTH * 0.5;
        let mut tooltip_y = bar_y - 38.0;

        for (i, slot) in self.slots.iter().enumerate() {
            let scale = slot.scale.value.clamp(0.5, 1.6);
            let size = BASE_ICON_SIZE * scale;
            // Anchor each icon horizontally on its own fixed slot center
            let slot_center_x = bar_x + pad_x + (i as f32) * pitch + BASE_ICON_SIZE * 0.5;
            let x = slot_center_x - size * 0.5;
            // Symmetrical resting vertical padding (9.5px top, 12.5px bottom with indicator dot centered)
            let rest_bottom = bar_y + (bar_h + BASE_ICON_SIZE) * 0.5 - 1.5;
            let lift = (scale - 1.0).max(0.0) * 24.0;
            let y = rest_bottom - size - lift;

            let window_count = if slot.is_running {
                slot.windows.len()
            } else {
                0
            };
            let active_win_idx = if slot.is_running {
                slot.windows
                    .iter()
                    .position(|w| w.is_focused)
                    .map(|idx| idx.min(3) as i32)
                    .unwrap_or(-1)
            } else {
                -1
            };

            if Some(i) == self.hovered_idx {
                tooltip_visible = true;
                tooltip_text = if window_count > 1 {
                    format!("{} ({})", slot.app.app_name, window_count)
                } else {
                    slot.app.app_name.clone()
                };
                tooltip_x = slot_center_x;
                tooltip_y = (y - 30.0).max(4.0);
            }

            let has_icon = slot.app.icon.size().width > 0;
            items.push(DockIconFrame {
                index: i,
                hwnd: slot.app.hwnd,
                app_name: slot.app.app_name.clone(),
                exe_path: slot.app.exe_path.clone(),
                icon: slot.app.icon.clone(),
                has_icon,
                is_running: slot.is_running,
                is_pinned: slot.is_pinned,
                is_focused: slot.app.is_focused,
                is_minimized: slot.app.is_minimized,
                is_topmost: slot.app.is_topmost,
                has_custom_icon: slot.has_custom_icon,
                window_count,
                active_win_idx,
                x,
                y,
                size,
            });
        }

        let tray_width = self.effective_tray_width();
        let tray_x = bar_x + bar_w - pad_x - tray_width;

        DockFrame {
            style_kind: self.style.index(),
            bar_x,
            bar_y,
            bar_w,
            bar_h,
            radius_top: self.bar_radius_top.value.max(0.0),
            radius_bottom: self.bar_radius_bottom.value.max(0.0),
            chamfer: self.bar_chamfer.value.max(0.0),
            tray_x,
            tray_width,
            tooltip_visible,
            tooltip_text,
            tooltip_x,
            tooltip_y,
            items,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_magnifies_hovered_icon() {
        let mut rig = DockSpringRig::new();
        rig.pinned_apps.clear();
        rig.sync_apps(vec![
            TaskbarApp {
                hwnd: 1,
                title: "Chrome".into(),
                app_name: "Chrome".into(),
                exe_path: "C:\\chrome.exe".into(),
                icon: slint::Image::default(),
                is_focused: true,
                is_minimized: false,
                is_topmost: false,
            },
            TaskbarApp {
                hwnd: 2,
                title: "Code".into(),
                app_name: "Code".into(),
                exe_path: "C:\\code.exe".into(),
                icon: slint::Image::default(),
                is_focused: false,
                is_minimized: false,
                is_topmost: false,
            },
        ]);
        for _ in 0..120 {
            rig.step(1.0 / 120.0);
        }
        let base = rig.frame();
        let first = &base.items[0];
        let hover_x = first.x + first.size * 0.5;
        let hover_y = base.bar_y + 20.0;

        for _ in 0..120 {
            rig.update_cursor(Some((hover_x, hover_y)));
            rig.step(1.0 / 120.0);
        }
        let mag = rig.frame();
        assert!(
            mag.items[0].size > BASE_ICON_SIZE * 1.24,
            "expected hovered icon magnified, got {}",
            mag.items[0].size
        );
        assert!(
            (mag.items[1].size - BASE_ICON_SIZE).abs() < 0.2,
            "expected neighbor icon unchanged, got {}",
            mag.items[1].size
        );
        assert!(mag.tooltip_visible);
    }

    #[test]
    fn dock_groups_multi_window_apps_cycles_active_dot_and_wakes_on_close() {
        let mut rig = DockSpringRig::new();
        rig.pinned_apps.clear();
        let w1 = TaskbarApp {
            hwnd: 101,
            title: "Downloads".into(),
            app_name: "File Explorer".into(),
            exe_path: "C:\\Windows\\explorer.exe".into(),
            icon: slint::Image::default(),
            is_focused: true,
            is_minimized: false,
            is_topmost: false,
        };
        let w2 = TaskbarApp {
            hwnd: 202,
            title: "Documents".into(),
            app_name: "File Explorer".into(),
            exe_path: "C:\\Windows\\explorer.exe".into(),
            icon: slint::Image::default(),
            is_focused: false,
            is_minimized: false,
            is_topmost: false,
        };
        let code = TaskbarApp {
            hwnd: 303,
            title: "VS Code".into(),
            app_name: "Code".into(),
            exe_path: "C:\\Code.exe".into(),
            icon: slint::Image::default(),
            is_focused: false,
            is_minimized: false,
            is_topmost: false,
        };

        assert!(rig.sync_apps(vec![w1.clone(), w2.clone(), code]));
        // 2 Explorer windows grouped into 1 icon + 1 Code icon = 2 slots total
        let f = rig.frame();
        assert_eq!(f.items.len(), 2);
        assert_eq!(f.items[0].window_count, 2);
        assert_eq!(f.items[0].active_win_idx, 0);

        // Clicking grouped Explorer icon cycles focus from window 0 (101) -> window 1 (202)
        let (target_hwnd, allow_min) = rig.next_window_to_activate(0).expect("should pick window");
        assert_eq!(target_hwnd, 202);
        assert!(!allow_min);
        assert_eq!(rig.frame().items[0].active_win_idx, 1);

        // Settle springs completely (simulating idle Dock with no mouse hover)
        for _ in 0..240 {
            rig.step(1.0 / 120.0);
        }
        assert!(!rig.is_active(), "expected settled dock before close");

        // Close VS Code without hovering Dock -> sync_apps must immediately wake bar_width spring!
        assert!(rig.sync_apps(vec![w1, w2]));
        assert_eq!(rig.frame().items.len(), 1);
        assert!(
            rig.is_active(),
            "closing an app must immediately activate bar_width spring without hover"
        );
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::{DockVisibility::*, EdgeReveal};
    use std::time::{Duration, Instant};

    #[test]
    fn bottom_edge_reveals_until_pointer_leaves_and_grace_expires() {
        let mut reveal = EdgeReveal::default();
        let t = Instant::now();
        let later = |ms| t + Duration::from_millis(ms);
        assert!(!reveal.update(AutoHide, false, false, false, t));
        assert!(reveal.update(AutoHide, true, false, false, t));
        assert!(reveal.update(AutoHide, false, false, false, later(200)));
        assert!(reveal.update(AutoHide, false, true, false, later(300)));
        assert!(reveal.update(AutoHide, false, false, true, later(700)));
        assert!(reveal.update(AutoHide, false, false, false, later(1100)));
        assert!(!reveal.update(AutoHide, false, false, false, later(1200)));
    }

    #[test]
    fn only_dock_preferences_and_window_size_control_auto_hide() {
        for (maximized, fullscreen) in [(false, false), (true, false), (false, true)] {
            assert_eq!(Shown, super::DockVisibility::for_window(0, maximized, fullscreen, false));
            assert_eq!(Shown, super::DockVisibility::for_window(0, maximized, fullscreen, true));
            assert_eq!(AutoHide, super::DockVisibility::for_window(2, maximized, fullscreen, false));
            assert_eq!(WinOnly, super::DockVisibility::for_window(2, maximized, fullscreen, true));
            assert_eq!(
                if maximized || fullscreen { AutoHide } else { Shown },
                super::DockVisibility::for_window(1, maximized, fullscreen, false),
            );
            assert_eq!(
                if maximized || fullscreen { WinOnly } else { Shown },
                super::DockVisibility::for_window(1, maximized, fullscreen, true),
            );
        }
    }

    #[test]
    fn win_only_ignores_bottom_edge_hover_and_reveals_only_via_win() {
        let mut reveal = EdgeReveal::default();
        let t = Instant::now();
        // Hovering at bottom edge does NOT reveal Dock during a game
        assert!(!reveal.update(WinOnly, true, false, false, t));
        assert!(!reveal.update(WinOnly, true, true, false, t));
        // Pressing Win toggles reveal ON
        assert!(reveal.toggle_win_reveal());
        assert!(reveal.update(WinOnly, false, false, false, t));
        // Pressing Win again or dismissing hides Dock immediately
        reveal.dismiss_win_reveal();
        assert!(!reveal.update(WinOnly, true, false, false, t));
        // Leaving WinOnly resets reveal state cleanly
        assert!(reveal.toggle_win_reveal());
        assert!(reveal.update(Shown, false, false, false, t));
        assert!(!reveal.is_win_revealed());
    }

    #[test]
    fn forced_visibility_overrides_hover_and_clears_reveal() {
        let mut reveal = EdgeReveal::default();
        let t = Instant::now();
        assert!(reveal.update(AutoHide, true, false, false, t));
        assert!(!reveal.update(Hidden, true, true, true, t));
        assert!(!reveal.update(AutoHide, false, false, false, t));
        assert!(reveal.update(Shown, false, false, false, t));
    }
}
