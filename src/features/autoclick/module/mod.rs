use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButtonKind {
    Left = 0,
    Right = 1,
    Middle = 2,
}

impl MouseButtonKind {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Right,
            2 => Self::Middle,
            _ => Self::Left,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyKind {
    F6 = 0,
    F7 = 1,
    F8 = 2,
}

impl HotkeyKind {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::F7,
            2 => Self::F8,
            _ => Self::F6,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn vk_code(self) -> u16 {
        match self {
            Self::F6 => 0x75, // VK_F6
            Self::F7 => 0x76, // VK_F7
            Self::F8 => 0x77, // VK_F8
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickMode {
    Single = 0,
    Double = 1,
    Hold = 2,
}

impl ClickMode {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Double,
            2 => Self::Hold,
            _ => Self::Single,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }
}

pub struct AutoclickEngine {
    running: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    click_count: Arc<AtomicU32>,
    interval_ms: Arc<AtomicU32>,
    button_kind: Arc<AtomicU8>,
    click_mode: Arc<AtomicU8>,
    repeat_limit: Arc<AtomicU32>,
    jitter_enabled: Arc<AtomicBool>,
    hotkey_kind: HotkeyKind,
}

impl AutoclickEngine {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
            click_count: Arc::new(AtomicU32::new(0)),
            interval_ms: Arc::new(AtomicU32::new(100)),
            button_kind: Arc::new(AtomicU8::new(MouseButtonKind::Left as u8)),
            click_mode: Arc::new(AtomicU8::new(ClickMode::Single as u8)),
            repeat_limit: Arc::new(AtomicU32::new(0)),
            jitter_enabled: Arc::new(AtomicBool::new(true)),
            hotkey_kind: HotkeyKind::F6,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn click_count(&self) -> u32 {
        self.click_count.load(Ordering::Relaxed)
    }

    pub fn interval_ms(&self) -> u32 {
        self.interval_ms.load(Ordering::Relaxed)
    }

    pub fn set_interval_ms(&self, ms: u32) {
        self.interval_ms.store(ms.clamp(10, 1000), Ordering::Relaxed);
    }

    #[allow(dead_code)]
    pub fn button_kind(&self) -> MouseButtonKind {
        MouseButtonKind::from_index(self.button_kind.load(Ordering::Relaxed) as i32)
    }

    pub fn set_button_kind(&self, btn: MouseButtonKind) {
        self.button_kind.store(btn as u8, Ordering::Relaxed);
    }

    pub fn set_click_mode(&self, mode: ClickMode) {
        self.click_mode.store(mode as u8, Ordering::Relaxed);
    }

    pub fn set_repeat_limit(&self, limit: u32) {
        self.repeat_limit.store(limit, Ordering::Relaxed);
    }

    pub fn repeat_limit(&self) -> u32 {
        self.repeat_limit.load(Ordering::Relaxed)
    }

    pub fn jitter_enabled(&self) -> bool {
        self.jitter_enabled.load(Ordering::Relaxed)
    }

    pub fn set_jitter_enabled(&self, enabled: bool) {
        self.jitter_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn hotkey_kind(&self) -> HotkeyKind {
        self.hotkey_kind
    }

    pub fn set_hotkey_kind(&mut self, hk: HotkeyKind) {
        self.hotkey_kind = hk;
    }

    pub fn cps_estimate(&self) -> f32 {
        let ms = self.interval_ms().max(10) as f32;
        1000.0 / ms
    }

    pub fn toggle(&self) -> bool {
        if self.is_running() {
            self.stop();
            false
        } else {
            self.start();
            true
        }
    }

    pub fn start(&self) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        self.click_count.store(0, Ordering::Relaxed);
        let my_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;

        let running = self.running.clone();
        let generation = self.generation.clone();
        let counter = self.click_count.clone();
        let interval = self.interval_ms.clone();
        let button = self.button_kind.clone();
        let mode = self.click_mode.clone();
        let limit = self.repeat_limit.clone();
        let jitter = self.jitter_enabled.clone();

        std::thread::Builder::new()
            .name("dyi-autoclick".into())
            .spawn(move || {
                let mut rng_state = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0x9E37_79B9_7F4A_7C15)
                    | 1;

                // Tiny 120ms grace delay when starting from UI button so user releases mouse
                std::thread::sleep(Duration::from_millis(120));

                let initial_mode = ClickMode::from_index(mode.load(Ordering::Relaxed) as i32);
                let initial_btn = MouseButtonKind::from_index(button.load(Ordering::Relaxed) as i32);
                if initial_mode == ClickMode::Hold {
                    if running.load(Ordering::Acquire)
                        && generation.load(Ordering::Acquire) == my_gen
                    {
                        send_mouse_edge(initial_btn, true);
                        counter.fetch_add(1, Ordering::Relaxed);
                        while running.load(Ordering::Acquire)
                            && generation.load(Ordering::Acquire) == my_gen
                        {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        send_mouse_edge(initial_btn, false);
                    }
                    return;
                }

                while running.load(Ordering::Acquire)
                    && generation.load(Ordering::Acquire) == my_gen
                {
                    let btn = MouseButtonKind::from_index(button.load(Ordering::Relaxed) as i32);
                    let cur_mode = ClickMode::from_index(mode.load(Ordering::Relaxed) as i32);
                    send_mouse_click(btn);
                    if cur_mode == ClickMode::Double {
                        std::thread::sleep(Duration::from_millis(18));
                        send_mouse_click(btn);
                    }
                    let total = counter.fetch_add(1, Ordering::Relaxed) + 1;
                    let max_n = limit.load(Ordering::Relaxed);
                    if max_n > 0 && total >= max_n {
                        running.store(false, Ordering::Release);
                        break;
                    }

                    let base_ms = interval.load(Ordering::Relaxed).clamp(10, 1000) as i64;
                    let wait_ms = if jitter.load(Ordering::Relaxed) {
                        rng_state ^= rng_state << 13;
                        rng_state ^= rng_state >> 7;
                        rng_state ^= rng_state << 17;
                        let max_j = (base_ms / 5).clamp(2, 24);
                        let span = (max_j * 2 + 1) as u64;
                        let delta = (rng_state % span) as i64 - max_j;
                        (base_ms + delta).clamp(8, 1200) as u64
                    } else {
                        base_ms as u64
                    };

                    // Sleep in short slices when interval is large so stopping feels instant
                    let mut remaining = wait_ms;
                    while remaining > 0
                        && running.load(Ordering::Acquire)
                        && generation.load(Ordering::Acquire) == my_gen
                    {
                        let step = remaining.min(25);
                        std::thread::sleep(Duration::from_millis(step));
                        remaining -= step;
                    }
                }
            })
            .ok();
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(windows)]
fn send_mouse_edge(button: MouseButtonKind, down: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        MOUSEINPUT,
    };

    let flag = match (button, down) {
        (MouseButtonKind::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseButtonKind::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseButtonKind::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButtonKind::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseButtonKind::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButtonKind::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };

    let input = [INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flag,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }];

    unsafe {
        SendInput(&input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn send_mouse_edge(_button: MouseButtonKind, _down: bool) {}

#[cfg(windows)]
fn send_mouse_click(button: MouseButtonKind) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        MOUSEINPUT,
    };

    let (down_flag, up_flag) = match button {
        MouseButtonKind::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButtonKind::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButtonKind::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    };

    let inputs = [
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: down_flag,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: up_flag,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];

    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn send_mouse_click(_button: MouseButtonKind) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_interval_and_maps_hotkeys() {
        let engine = AutoclickEngine::new();
        engine.set_interval_ms(1);
        assert_eq!(engine.interval_ms(), 10);
        engine.set_interval_ms(9999);
        assert_eq!(engine.interval_ms(), 1000);
        assert_eq!(HotkeyKind::F6.vk_code(), 0x75);
        assert_eq!(HotkeyKind::F7.vk_code(), 0x76);
        assert_eq!(HotkeyKind::F8.vk_code(), 0x77);
    }
}
