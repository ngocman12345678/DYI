use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU16, Ordering};
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
};
use slint::platform::{EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, PhysicalSize, PlatformError};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    ScreenToClient, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, ReleaseCapture, SendInput, SetCapture, SetFocus, UnregisterHotKey,
    HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT,
    MOD_NOREPEAT, VIRTUAL_KEY, VK_A, VK_CONTROL, VK_MENU, VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN,
    VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, KillTimer, LoadCursorW, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UnhookWindowsHookEx, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, HHOOK,
    IDC_ARROW, KBDLLHOOKSTRUCT, MSG, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    ULW_ALPHA, WA_INACTIVE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WH_KEYBOARD_LL, WM_ACTIVATE,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DROPFILES, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_TIMER, WM_USER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    GetMessageTime, WindowFromPoint, MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_MBUTTONDOWN, WM_XBUTTONDOWN,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

use super::glass::{
    composite_liquid_glass, BgraPixel, GlassConfig, GlassScratch, GlassWindowShape,
};
use super::{restore_taskbar_if_hidden, WindowAnchor};

const GLASS_CAP_MARGIN: i32 = 24;
/// Global 1.15× (+15%) UI magnification applied uniformly across all layered Slint windows,
/// fonts, SVG icons, popups, Dock, Dynamic Island, and Liquid Glass SDF geometry.
pub const GLOBAL_UI_SCALE: f32 = 1.15;

#[inline]
fn compute_ui_scale_factor(dpi: u32) -> f32 {
    let dpi_scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    dpi_scale * GLOBAL_UI_SCALE
}

const TIMER_ID_TICK: usize = 1;
const HOTKEY_ALT_SPACE_ID: i32 = 101;
const HOTKEY_ALT_T_ID: i32 = 102;
const HOTKEY_ALT_M_ID: i32 = 103;
const WM_SLINT_QUIT: u32 = WM_USER + 1;
const WM_TOGGLE_SPOTLIGHT: u32 = WM_USER + 2;
const WM_TOGGLE_AUTOCLICK: u32 = WM_USER + 3;
const WM_SNIP_SCREENSHOT: u32 = WM_USER + 4;
const WM_SNIP_RECORD: u32 = WM_USER + 5;
const WM_DISMISS_SPOTLIGHT: u32 = WM_USER + 6;
const WM_DISMISS_SETTINGS: u32 = WM_USER + 7;
const WM_TOGGLE_DOCK_WIN_REVEAL: u32 = WM_USER + 8;
const WM_DISMISS_DOCK_WIN_REVEAL: u32 = WM_USER + 9;
const WM_DISMISS_DEVICES: u32 = WM_USER + 10;

static PRIMARY_HWND: AtomicIsize = AtomicIsize::new(0);
static KEYBOARD_HOOK: AtomicIsize = AtomicIsize::new(0);
static WIN_HELD: AtomicBool = AtomicBool::new(false);
static WIN_COMBO_USED: AtomicBool = AtomicBool::new(false);
static DOCK_WIN_ONLY_LOCK: AtomicBool = AtomicBool::new(false);
static DOCK_WIN_REVEALED: AtomicBool = AtomicBool::new(false);
static AUTOCLICK_HOTKEY_VK: AtomicU16 = AtomicU16::new(0x75); // VK_F6

#[derive(Clone, Copy)]
struct PendingSpec {
    logical_w: f32,
    logical_h: f32,
    anchor: WindowAnchor,
}

type DropFilesCallback = Box<dyn Fn(Vec<String>)>;

thread_local! {
    static NEXT_WINDOW_SPEC: RefCell<PendingSpec> = const {
        RefCell::new(PendingSpec {
            logical_w: 680.0,
            logical_h: 468.0,
            anchor: WindowAnchor::TopCenter,
        })
    };
    static REGISTERED_WINDOWS: RefCell<Vec<(Rc<MinimalSoftwareWindow>, PendingSpec)>> =
        const { RefCell::new(Vec::new()) };
    static LAYERED_WINDOWS: RefCell<Vec<LayeredWindowState>> = const { RefCell::new(Vec::new()) };
    // Hooks run on the installing UI thread, even during a window borrow.
    static SPOTLIGHT_TARGET: Cell<Option<HWND>> = const { Cell::new(None) };
    static SETTINGS_TARGET: Cell<Option<HWND>> = const { Cell::new(None) };
    static DEVICES_TARGET: Cell<Option<HWND>> = const { Cell::new(None) };
    static DEVICES_SESSION: Cell<usize> = const { Cell::new(0) };
    static DEVICES_PRESS_TIME: Cell<Option<u32>> = const { Cell::new(None) };
    static DEVICES_DISMISSED: Cell<bool> = const { Cell::new(false) };
    static DOCK_TARGET: Cell<Option<HWND>> = const { Cell::new(None) };
    static DOCK_MENU_TARGET: Cell<Option<HWND>> = const { Cell::new(None) };
    static SETTINGS_SESSION: Cell<usize> = const { Cell::new(0) };
    static FILE_DIALOG_OPEN: Cell<bool> = const { Cell::new(false) };
    static SETTINGS_PRESS_TIME: Cell<Option<u32>> = const { Cell::new(None) };
    static SETTINGS_DISMISSED: Cell<bool> = const { Cell::new(false) };
    static POPUP_MOUSE: Cell<Option<HHOOK>> = const { Cell::new(None) };
    static SPOTLIGHT_SESSION: Cell<usize> = const { Cell::new(0) };
    static WIN_PRESS_SESSION: Cell<Option<usize>> = const { Cell::new(None) };
    static OUTSIDE_PRESS_TIME: Cell<Option<u32>> = const { Cell::new(None) };
    static DISMISSED_ON_PRESS: Cell<bool> = const { Cell::new(false) };
    static SPOTLIGHT_HOTKEY_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static DOCK_WIN_TOGGLE_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static DOCK_WIN_DISMISS_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static AUTOCLICK_HOTKEY_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static OCR_HOTKEY_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static SHAZAM_HOTKEY_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static SCREENSHOT_HOTKEY_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static RECORD_REGION_HOTKEY_CB: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static DROP_FILES_CB: RefCell<Option<DropFilesCallback>> = const { RefCell::new(None) };
    static HIGH_FREQ_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static GLASS_CONFIG: Cell<GlassConfig> = Cell::new(GlassConfig {
        enabled: false,
        style: 0,
        blur_px: 14.0,
        refraction: 0.78,
        frost: 0.42,
        specular: 0.88,
    });
    static PENDING_GLASS_SHAPES: RefCell<Vec<GlassWindowShape>> = const { RefCell::new(Vec::new()) };
}

impl TargetPixel for BgraPixel {
    #[inline]
    fn blend(&mut self, color: PremultipliedRgbaColor) {
        let a = (u8::MAX - color.alpha) as u16;
        self.red = (self.red as u16 * a / 255) as u8 + color.red;
        self.green = (self.green as u16 * a / 255) as u8 + color.green;
        self.blue = (self.blue as u16 * a / 255) as u8 + color.blue;
        self.alpha = (self.alpha as u16 + color.alpha as u16
            - (self.alpha as u16 * color.alpha as u16) / 255) as u8;
    }

    #[inline]
    fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self {
            blue,
            green,
            red,
            alpha: 255,
        }
    }

    #[inline]
    fn background() -> Self {
        Self {
            blue: 0,
            green: 0,
            red: 0,
            alpha: 0,
        }
    }
}

/// Adaptive timer control: engages 1ms system resolution + 8ms (~125Hz) tick only during active
/// animations/hover/waves, then releases `timeEndPeriod(1)` and relaxes to 50ms when idle.
pub fn set_high_freq_mode(active: bool) {
    let changed = HIGH_FREQ_ACTIVE.with(|cell| {
        if cell.get() == active {
            false
        } else {
            cell.set(active);
            true
        }
    });
    if !changed {
        return;
    }
    let raw = PRIMARY_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(raw as *mut _);
        if active {
            let _ = timeBeginPeriod(1);
            SetTimer(hwnd, TIMER_ID_TICK, 8, None);
        } else {
            SetTimer(hwnd, TIMER_ID_TICK, 50, None);
            let _ = timeEndPeriod(1);
        }
    }
}

unsafe fn send_dummy_cancel_start_menu() {
    let dummy = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xFF),
                    wScan: 0,
                    dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xFF),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    SendInput(&dummy, std::mem::size_of::<INPUT>() as i32);
}

pub(super) fn with_file_dialog<T>(show: impl FnOnce() -> T) -> T {
    let previous = FILE_DIALOG_OPEN.replace(true);
    let result = show();
    FILE_DIALOG_OPEN.set(previous);
    result
}

pub fn dismissed_settings_on_press() -> bool {
    SETTINGS_DISMISSED.get()
}

pub fn dismissed_devices_on_press() -> bool {
    DEVICES_DISMISSED.get()
}

fn sync_popup_mouse_hook() {
    let need_hook = SETTINGS_TARGET.get().is_some()
        || SPOTLIGHT_TARGET.get().is_some()
        || DEVICES_TARGET.get().is_some()
        || DOCK_WIN_REVEALED.load(Ordering::Relaxed);
    unsafe {
        if !need_hook {
            if let Some(hook) = POPUP_MOUSE.take() {
                let _ = UnhookWindowsHookEx(hook);
            }
        } else if POPUP_MOUSE.get().is_none() {
            let module = GetModuleHandleW(None).unwrap_or_default();
            match SetWindowsHookExW(WH_MOUSE_LL, Some(popup_mouse_proc), module, 0) {
                Ok(hook) => POPUP_MOUSE.set(Some(hook)),
                Err(err) => eprintln!("Popup mouse hook failed: {err}"),
            }
        }
    }
}

fn watch_popup(idx: usize, target: Option<HWND>) {
    match idx {
        crate::WIN_SETTINGS => {
            SETTINGS_TARGET.set(target);
            SETTINGS_SESSION.set(SETTINGS_SESSION.get().wrapping_add(1));
        }
        crate::WIN_SPOTLIGHT => {
            SPOTLIGHT_TARGET.set(target);
            SPOTLIGHT_SESSION.set(SPOTLIGHT_SESSION.get().wrapping_add(1));
        }
        crate::WIN_DEVICES => {
            DEVICES_TARGET.set(target);
            DEVICES_SESSION.set(DEVICES_SESSION.get().wrapping_add(1));
        }
        crate::WIN_DOCK => {
            DOCK_TARGET.set(target);
        }
        crate::WIN_DOCK_MENU => {
            DOCK_MENU_TARGET.set(target);
        }
        _ => return,
    }
    sync_popup_mouse_hook();
}

fn spotlight_session() -> Option<usize> {
    SPOTLIGHT_TARGET.get().map(|_| SPOTLIGHT_SESSION.get())
}

fn post_spotlight(session: Option<usize>) -> bool {
    let msg = if session.is_some() { WM_DISMISS_SPOTLIGHT } else { WM_TOGGLE_SPOTLIGHT };
    post_popup_message(msg, session.unwrap_or_default())
}

fn post_popup_message(msg: u32, session: usize) -> bool {
    let raw = PRIMARY_HWND.load(Ordering::Relaxed);
    raw != 0 && unsafe {
        PostMessageW(HWND(raw as *mut _), msg, WPARAM(session), LPARAM(0)).is_ok()
    }
}

// The dock's search button fires on release. Don't reopen on the same click.
pub fn dismissed_spotlight_on_press() -> bool {
    DISMISSED_ON_PRESS.get()
}

unsafe extern "system" fn popup_mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let msg = wp.0 as u32;
    if code >= 0 && matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
        let event = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let hit = WindowFromPoint(event.pt);
        if let Some(hwnd) = SPOTLIGHT_TARGET.get() {
            if hit != hwnd {
                if msg == WM_LBUTTONDOWN {
                    OUTSIDE_PRESS_TIME.set(Some(event.time));
                }
                post_spotlight(Some(SPOTLIGHT_SESSION.get()));
            }
        }
        if let Some(hwnd) = SETTINGS_TARGET.get() {
            if hit != hwnd && !FILE_DIALOG_OPEN.get() {
                if msg == WM_LBUTTONDOWN {
                    SETTINGS_PRESS_TIME.set(Some(event.time));
                }
                post_popup_message(WM_DISMISS_SETTINGS, SETTINGS_SESSION.get());
            }
        }
        if let Some(hwnd) = DEVICES_TARGET.get() {
            if hit != hwnd {
                if msg == WM_LBUTTONDOWN {
                    DEVICES_PRESS_TIME.set(Some(event.time));
                }
                post_popup_message(WM_DISMISS_DEVICES, DEVICES_SESSION.get());
            }
        }
        if DOCK_WIN_REVEALED.load(Ordering::Relaxed)
            && SPOTLIGHT_TARGET.get().is_none()
            && SETTINGS_TARGET.get().is_none()
            && DEVICES_TARGET.get().is_none()
        {
            let on_dock = DOCK_TARGET.get() == Some(hit) || DOCK_MENU_TARGET.get() == Some(hit);
            if !on_dock {
                post_popup_message(WM_DISMISS_DOCK_WIN_REVEAL, 0);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Low-level keyboard hook:
/// - Standalone `Win` key tap (press + release with no other key) -> opens/closes Spotlight
///   instead of the Windows Start Menu.
/// - `Win + S` -> opens/closes Spotlight instead of Windows Search.
/// - All other `Win + <key>` combos (`Win+D`, `Win+E`, `Win+L`, `Win+V`, etc.) work normally!
unsafe extern "system" fn low_level_keyboard_proc(
    n_code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if n_code >= 0 {
        let msg = wparam.0 as u32;
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode as u16;

        // Ignore our own dummy 0xFF key event
        if vk != 0xFF && kb.dwExtraInfo != QUICK_SETTINGS_TAG {
            let is_win_key = vk == VK_LWIN.0 || vk == VK_RWIN.0;

            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                if vk == VK_ESCAPE.0 && !WIN_HELD.load(Ordering::Relaxed) {
                    if let Some(session) = spotlight_session() {
                        if post_spotlight(Some(session)) {
                            return LRESULT(1);
                        }
                    } else if SETTINGS_TARGET.get().is_some()
                        && !FILE_DIALOG_OPEN.get()
                        && post_popup_message(WM_DISMISS_SETTINGS, SETTINGS_SESSION.get())
                    {
                        return LRESULT(1);
                    } else if DEVICES_TARGET.get().is_some()
                        && post_popup_message(WM_DISMISS_DEVICES, DEVICES_SESSION.get())
                    {
                        return LRESULT(1);
                    } else if DOCK_WIN_REVEALED.load(Ordering::Relaxed)
                        && post_popup_message(WM_DISMISS_DOCK_WIN_REVEAL, 0)
                    {
                        return LRESULT(1);
                    }
                }
                if is_win_key {
                    if !WIN_HELD.swap(true, Ordering::Relaxed) {
                        WIN_PRESS_SESSION.set(spotlight_session());
                        WIN_COMBO_USED.store(false, Ordering::Relaxed);
                    }
                } else if WIN_HELD.load(Ordering::Relaxed) {
                    WIN_COMBO_USED.store(true, Ordering::Relaxed);
                    let shift_held = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                    if shift_held && vk == 0x53 {
                        // Win + Shift + S -> Region Screenshot to Clipboard
                        send_dummy_cancel_start_menu();
                        let raw = PRIMARY_HWND.load(Ordering::Relaxed);
                        if raw != 0 {
                            let _ = PostMessageW(
                                HWND(raw as *mut _),
                                WM_SNIP_SCREENSHOT,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        return LRESULT(1);
                    } else if shift_held && vk == 0x52 {
                        // Win + Shift + R -> Region Screen Record toggle
                        send_dummy_cancel_start_menu();
                        let raw = PRIMARY_HWND.load(Ordering::Relaxed);
                        if raw != 0 {
                            let _ = PostMessageW(
                                HWND(raw as *mut _),
                                WM_SNIP_RECORD,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        return LRESULT(1);
                    } else if !shift_held && vk == 0x53 {
                        // Win + S -> Spotlight
                        send_dummy_cancel_start_menu();
                        let raw = PRIMARY_HWND.load(Ordering::Relaxed);
                        if raw != 0 {
                            let _ = PostMessageW(
                                HWND(raw as *mut _),
                                WM_TOGGLE_SPOTLIGHT,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        return LRESULT(1);
                    }
                } else {
                    let ac_vk = AUTOCLICK_HOTKEY_VK.load(Ordering::Relaxed);
                    if ac_vk != 0 && vk == ac_vk {
                        let raw = PRIMARY_HWND.load(Ordering::Relaxed);
                        if raw != 0 {
                            let _ = PostMessageW(
                                HWND(raw as *mut _),
                                WM_TOGGLE_AUTOCLICK,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        return LRESULT(1);
                    }
                }
            } else if (msg == WM_KEYUP || msg == WM_SYSKEYUP) && is_win_key {
                let was_held = WIN_HELD.swap(false, Ordering::Relaxed);
                let combo_used = WIN_COMBO_USED.swap(false, Ordering::Relaxed);
                if was_held && !combo_used {
                    // Focus can change between Win down and up.
                    send_dummy_cancel_start_menu();
                    let press_spot = WIN_PRESS_SESSION.take();
                    if DOCK_WIN_ONLY_LOCK.load(Ordering::Relaxed) && press_spot.is_none() {
                        post_popup_message(WM_TOGGLE_DOCK_WIN_REVEAL, 0);
                    } else {
                        post_spotlight(press_spot);
                    }
                }
            }
        }
    }
    let hook = HHOOK(KEYBOARD_HOOK.load(Ordering::Relaxed) as *mut _);
    CallNextHookEx(hook, n_code, wparam, lparam)
}

struct WindowDib {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    dib_bits: *mut BgraPixel,
    width: i32,
    height: i32,
}

impl WindowDib {
    unsafe fn create(phys_w: i32, phys_h: i32) -> Result<Self, PlatformError> {
        let screen_dc = GetDC(HWND::default());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        if mem_dc.0.is_null() {
            return Err(PlatformError::Other("CreateCompatibleDC failed".into()));
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: phys_w,
                biHeight: -phys_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
            Ok(b) => b,
            Err(e) => {
                let _ = DeleteDC(mem_dc);
                return Err(PlatformError::Other(format!("CreateDIBSection failed: {e}")));
            }
        };
        let old_obj = SelectObject(mem_dc, bitmap);
        Ok(Self {
            mem_dc,
            bitmap,
            old_obj,
            dib_bits: bits_ptr as *mut BgraPixel,
            width: phys_w,
            height: phys_h,
        })
    }
}

impl Drop for WindowDib {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.0.is_null() {
                if !self.old_obj.0.is_null() {
                    SelectObject(self.mem_dc, self.old_obj);
                }
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.0.is_null() {
                let _ = DeleteObject(self.bitmap);
            }
        }
    }
}

struct LayeredWindowState {
    window: Rc<MinimalSoftwareWindow>,
    hwnd: HWND,
    scale_factor: f32,
    phys_w: i32,
    phys_h: i32,
    pos_x: i32,
    pos_y: i32,
    visible: bool,
    lazy_release_on_hide: bool,
    reused_buffer: bool,
    dib: Option<WindowDib>,
    capture_excluded: bool,
    has_live_raw_cap: bool,
    ui_buf: Vec<BgraPixel>,
    capture_dib: Option<WindowDib>,
    glass_scratch: GlassScratch,
    glass_shape: GlassWindowShape,
    glass_dirty: bool,
    backdrop_dirty: bool,
    last_backdrop_capture: Instant,
    cursor_logical: Option<(f32, f32)>,
}

impl LayeredWindowState {
    fn ensure_dib(&mut self) -> bool {
        if self.dib.is_some() {
            return true;
        }
        unsafe {
            if let Ok(d) = WindowDib::create(self.phys_w, self.phys_h) {
                self.dib = Some(d);
                return true;
            }
        }
        false
    }

    fn ensure_capture_dib(&mut self) -> bool {
        if self.capture_dib.is_some() {
            return true;
        }
        let cap_w = self.phys_w + GLASS_CAP_MARGIN * 2;
        let cap_h = self.phys_h + GLASS_CAP_MARGIN * 2;
        unsafe {
            if let Ok(d) = WindowDib::create(cap_w, cap_h) {
                self.capture_dib = Some(d);
                return true;
            }
        }
        false
    }

    fn sync_display_affinity(&mut self, want_exclude: bool) {
        if want_exclude == self.capture_excluded {
            return;
        }
        unsafe {
            if want_exclude {
                self.capture_excluded =
                    SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok();
            } else {
                let _ = SetWindowDisplayAffinity(self.hwnd, WDA_NONE);
                self.capture_excluded = false;
            }
        }
    }

    fn force_full_slint_repaint(&self) {
        // Invalidates MinimalSoftwareWindow's ReusedBuffer damage tracker without altering HWND size.
        self.window
            .set_size(PhysicalSize::new((self.phys_w + 1) as u32, self.phys_h as u32));
        self.window
            .set_size(PhysicalSize::new(self.phys_w as u32, self.phys_h as u32));
        self.window.request_redraw();
    }

    fn release_glass_resources(&mut self) {
        self.ui_buf.clear();
        self.ui_buf.shrink_to_fit();
        self.capture_dib = None;
        self.has_live_raw_cap = false;
        self.glass_scratch.release();
        self.glass_dirty = false;
        self.backdrop_dirty = true;
    }

    fn release_dib_if_lazy(&mut self) {
        if self.lazy_release_on_hide {
            self.dib = None;
            self.release_glass_resources();
        }
    }

    /// Captures the live desktop region directly behind this window (with `GLASS_CAP_MARGIN`
    /// edge padding) into `self.capture_dib`. Safe only when `self.capture_excluded == true`
    /// (`WDA_EXCLUDEFROMCAPTURE`) so DWM omits this window with zero feedback loop.
    fn capture_desktop_behind(&mut self) -> bool {
        if !self.capture_excluded || !self.ensure_capture_dib() {
            return false;
        }
        let Some(ref cap) = self.capture_dib else {
            return false;
        };
        let cap_w = cap.width;
        let cap_h = cap.height;
        let desired_x = self.pos_x - GLASS_CAP_MARGIN;
        let desired_y = self.pos_y - GLASS_CAP_MARGIN;

        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);

            let src_x0 = desired_x.max(vx);
            let src_y0 = desired_y.max(vy);
            let src_x1 = (desired_x + cap_w).min(vx + vw);
            let src_y1 = (desired_y + cap_h).min(vy + vh);
            let copy_w = src_x1 - src_x0;
            let copy_h = src_y1 - src_y0;
            if copy_w <= 0 || copy_h <= 0 {
                return false;
            }

            let dst_x0 = src_x0 - desired_x;
            let dst_y0 = src_y0 - desired_y;

            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return false;
            }
            let ok = BitBlt(
                cap.mem_dc,
                dst_x0,
                dst_y0,
                copy_w,
                copy_h,
                screen_dc,
                src_x0,
                src_y0,
                SRCCOPY,
            )
            .is_ok();
            let _ = ReleaseDC(HWND::default(), screen_dc);
            if !ok {
                return false;
            }

            // Replicate nearest valid edge pixels into any out-of-screen margin strips
            // (prevents dark bleed at top of Dynamic Island y=0 or bottom of Dock)
            let cw = cap_w as usize;
            let ch = cap_h as usize;
            let buf = std::slice::from_raw_parts_mut(cap.dib_bits, cw * ch);
            let x0 = dst_x0 as usize;
            let x1 = (dst_x0 + copy_w) as usize;
            let y0 = dst_y0 as usize;
            let y1 = (dst_y0 + copy_h) as usize;

            if x0 > 0 || x1 < cw {
                for y in y0..y1 {
                    let row = y * cw;
                    if x0 > 0 {
                        let left_px = buf[row + x0];
                        buf[row..row + x0].fill(left_px);
                    }
                    if x1 < cw {
                        let right_px = buf[row + x1 - 1];
                        buf[row + x1..row + cw].fill(right_px);
                    }
                }
            }
            for y in 0..y0 {
                let src_start = y0 * cw;
                let dst_start = y * cw;
                buf.copy_within(src_start..src_start + cw, dst_start);
            }
            for y in y1..ch {
                let src_start = (y1 - 1) * cw;
                let dst_start = y * cw;
                buf.copy_within(src_start..src_start + cw, dst_start);
            }
        }
        true
    }

    fn update_cursor_presence(&mut self) {
        if self.cursor_logical.is_none() {
            return;
        }
        unsafe {
            let mut pt = POINT::default();
            let mut rect = RECT::default();
            if GetCursorPos(&mut pt).is_ok() && GetWindowRect(self.hwnd, &mut rect).is_ok() {
                if pt.x < rect.left
                    || pt.x > rect.right
                    || pt.y < rect.top
                    || pt.y > rect.bottom
                {
                    self.cursor_logical = None;
                    self.glass_dirty = true;
                }
            }
        }
    }

    fn render_if_needed(&mut self) {
        if !self.visible {
            return;
        }
        let cfg = GLASS_CONFIG.with(|c| c.get());
        if !cfg.enabled {
            self.render_classic_if_needed();
            return;
        }
        self.render_liquid_glass_if_needed(&cfg);
    }

    fn render_classic_if_needed(&mut self) {
        if !self.ensure_dib() {
            return;
        }
        let phys_w = self.phys_w;
        let phys_h = self.phys_h;
        let hwnd = self.hwnd;
        let pos_x = self.pos_x;
        let pos_y = self.pos_y;
        let reused_buffer = self.reused_buffer;
        let (dib_bits, mem_dc) = match self.dib.as_ref() {
            Some(d) => (d.dib_bits, d.mem_dc),
            None => return,
        };

        self.window.draw_if_needed(|renderer| {
            unsafe {
                let total = (phys_w * phys_h) as usize;
                let dst = std::slice::from_raw_parts_mut(dib_bits, total);
                if !reused_buffer {
                    dst.fill(BgraPixel::default());
                }
                renderer.render(dst, phys_w as usize);

                let screen_dc = GetDC(HWND::default());
                let dst_pt = POINT { x: pos_x, y: pos_y };
                let src_pt = POINT { x: 0, y: 0 };
                let size = SIZE {
                    cx: phys_w,
                    cy: phys_h,
                };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };

                let _ = UpdateLayeredWindow(
                    hwnd,
                    screen_dc,
                    Some(&dst_pt),
                    Some(&size),
                    mem_dc,
                    Some(&src_pt),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                let _ = ReleaseDC(HWND::default(), screen_dc);
            }
        });
    }

    fn render_liquid_glass_if_needed(&mut self, cfg: &GlassConfig) {
        self.sync_display_affinity(true);
        if !self.ensure_dib() {
            return;
        }

        let phys_w = self.phys_w as usize;
        let phys_h = self.phys_h as usize;
        let total = phys_w * phys_h;

        // Allocate clean offscreen Slint staging buffer so ReusedBuffer dirty rects never corrupt baked glass
        if self.ui_buf.len() != total {
            self.ui_buf.resize(total, BgraPixel::default());
            self.ui_buf.fill(BgraPixel::default());
            self.force_full_slint_repaint();
            self.glass_dirty = true;
            self.backdrop_dirty = true;
        }

        let reused_buffer = self.reused_buffer;
        let mut ui_redrawn = false;
        self.window.draw_if_needed(|renderer| {
            if !reused_buffer {
                self.ui_buf.fill(BgraPixel::default());
            }
            renderer.render(&mut self.ui_buf, phys_w);
            ui_redrawn = true;
        });

        self.update_cursor_presence();

        let now = Instant::now();
        let interval = if HIGH_FREQ_ACTIVE.with(|c| c.get()) {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(140)
        };
        let want_capture = self.backdrop_dirty
            || !self.glass_scratch.has_valid_blur
            || now.duration_since(self.last_backdrop_capture) >= interval;

        let mut backdrop_changed = false;
        if want_capture {
            self.last_backdrop_capture = now;
            self.backdrop_dirty = false;
            let blur_r_half =
                ((cfg.blur_px * self.scale_factor * 0.5) / 1.73).round().clamp(1.0, 22.0) as usize;

            if self.capture_desktop_behind() {
                self.has_live_raw_cap = true;
                if let Some(ref cap) = self.capture_dib {
                    let cw = cap.width as usize;
                    let ch = cap.height as usize;
                    let raw = unsafe { std::slice::from_raw_parts(cap.dib_bits, cw * ch) };
                    let hash = GlassScratch::compute_capture_hash(raw, cw, ch);
                    if !self.glass_scratch.has_valid_blur
                        || hash != self.glass_scratch.last_capture_hash
                        || blur_r_half != self.glass_scratch.last_blur_r
                    {
                        self.glass_scratch.build_blur_from_raw(raw, cw, ch, blur_r_half);
                        self.glass_scratch.last_capture_hash = hash;
                        backdrop_changed = true;
                    }
                }
            } else {
                self.has_live_raw_cap = false;
                let fallback_key = 10_000 + (cfg.style.max(0) as usize);
                if !self.glass_scratch.has_valid_blur
                    || self.glass_scratch.last_blur_r != fallback_key
                {
                    let cw = (self.phys_w + GLASS_CAP_MARGIN * 2) as usize;
                    let ch = (self.phys_h + GLASS_CAP_MARGIN * 2) as usize;
                    self.glass_scratch.build_fallback_backdrop(cw, ch, cfg.style);
                    self.glass_scratch.last_blur_r = fallback_key;
                    backdrop_changed = true;
                }
            }
        }

        if ui_redrawn || backdrop_changed || self.glass_dirty {
            self.glass_dirty = false;
            if let Some(ref dib) = self.dib {
                let dst_dib = unsafe { std::slice::from_raw_parts_mut(dib.dib_bits, total) };
                let raw_cap = if self.has_live_raw_cap {
                    self.capture_dib.as_ref().map(|cap| {
                        let cw = cap.width as usize;
                        let ch = cap.height as usize;
                        let slice = unsafe { std::slice::from_raw_parts(cap.dib_bits, cw * ch) };
                        (slice, cw, ch, GLASS_CAP_MARGIN)
                    })
                } else {
                    None
                };
                composite_liquid_glass(
                    dst_dib,
                    &self.ui_buf,
                    phys_w,
                    phys_h,
                    self.scale_factor,
                    &self.glass_shape,
                    cfg,
                    &self.glass_scratch,
                    raw_cap,
                    self.cursor_logical,
                );
            }
            self.present_current_buffer();
        }
    }

    fn present_current_buffer(&self) {
        if !self.visible {
            return;
        }
        let Some(ref dib) = self.dib else {
            return;
        };
        unsafe {
            let screen_dc = GetDC(HWND::default());
            let dst_pt = POINT {
                x: self.pos_x,
                y: self.pos_y,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: self.phys_w,
                cy: self.phys_h,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                Some(&dst_pt),
                Some(&size),
                dib.mem_dc,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            let _ = ReleaseDC(HWND::default(), screen_dc);
        }
    }
}

impl Drop for LayeredWindowState {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_ID_TICK);
        }
        self.dib = None;
        self.release_glass_resources();
    }
}

struct Win32LayeredProxy;

impl EventLoopProxy for Win32LayeredProxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        let raw = PRIMARY_HWND.load(Ordering::Relaxed);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_SLINT_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    fn invoke_from_event_loop(
        &self,
        _event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
}

struct Win32LayeredPlatform {
    start_time: Instant,
}

impl Platform for Win32LayeredPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let is_persistent = REGISTERED_WINDOWS.with(|list| list.borrow().len() < 2);
        let buf_type = if is_persistent {
            RepaintBufferType::ReusedBuffer
        } else {
            RepaintBufferType::NewBuffer
        };
        let win = MinimalSoftwareWindow::new(buf_type);
        let spec = NEXT_WINDOW_SPEC.with(|s| *s.borrow());
        REGISTERED_WINDOWS.with(|list| {
            list.borrow_mut().push((win.clone(), spec));
        });
        Ok(win)
    }

    fn duration_since_start(&self) -> Duration {
        self.start_time.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Win32LayeredProxy))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let pending = REGISTERED_WINDOWS.with(|list| list.borrow().clone());
        if pending.is_empty() {
            return Ok(());
        }

        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let class_name: Vec<u16> = "DyiLabLayeredWindow\0".encode_utf16().collect();

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);

            let mut states = Vec::with_capacity(pending.len());
            for (idx, (window, spec)) in pending.into_iter().enumerate() {
                let title_str = match spec.anchor {
                    WindowAnchor::TopCenter => "Dynamic Island\0",
                    WindowAnchor::TopOffset(_) => match idx {
                        2 => "Dock Context Menu\0",
                        3 => "Spotlight Search\0",
                        4 => "GlassIsland Settings\0",
                        5 => "GlassIsland Torrent Manager\0",
                        6 => "Telegram CloudStore\0",
                        _ => "GlassIsland Popup\0",
                    },
                    WindowAnchor::BottomCenter => "Glass Dock\0",
                };
                let title: Vec<u16> = title_str.encode_utf16().collect();
                let start_visible = idx < 2;
                let style_flags = if start_visible {
                    WS_POPUP | WS_VISIBLE
                } else {
                    WS_POPUP
                };

                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    style_flags,
                    0,
                    0,
                    spec.logical_w as i32,
                    spec.logical_h as i32,
                    None,
                    None,
                    hinstance,
                    None,
                )
                .map_err(|e| PlatformError::Other(format!("CreateWindowExW failed: {e}")))?;

                if idx == 0 {
                    PRIMARY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
                }
                if idx == 0 || idx == 5 || idx == 6 {
                    // Accept drag-and-drop (.torrent / cloud upload files) directly onto DYI, Torrent Manager, and Telegram Cloud
                    DragAcceptFiles(hwnd, true);
                }

                let dpi = GetDpiForWindow(hwnd);
                let scale_factor = compute_ui_scale_factor(dpi);
                let phys_w = (spec.logical_w * scale_factor).round() as i32;
                let phys_h = (spec.logical_h * scale_factor).round() as i32;
                let pos_x = ((screen_w - phys_w) / 2).max(0);
                let pos_y = match spec.anchor {
                    WindowAnchor::TopCenter => 0,
                    WindowAnchor::TopOffset(logical_y) => {
                        let desired = (logical_y as f32 * scale_factor).round() as i32;
                        desired.min((screen_h - phys_h).max(0))
                    }
                    WindowAnchor::BottomCenter => (screen_h - phys_h).max(0),
                };

                window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
                window.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));

                // Only allocate offscreen DIBs eagerly for always-visible windows (DYI & Dock).
                // Popup/dialog windows (DockMenu, Spotlight, Settings, TorrentManager) allocate
                // lazily on show and immediately free their DIB on hide (~89% less idle RAM).
                let dib = if start_visible {
                    Some(WindowDib::create(phys_w, phys_h)?)
                } else {
                    None
                };

                let glass_enabled = GLASS_CONFIG.with(|c| c.get().enabled);
                let capture_excluded = if glass_enabled {
                    SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok()
                } else {
                    false
                };
                let initial_shape = PENDING_GLASS_SHAPES.with(|cell| {
                    cell.borrow()
                        .get(idx)
                        .copied()
                        .unwrap_or(GlassWindowShape::None)
                });

                states.push(LayeredWindowState {
                    window,
                    hwnd,
                    scale_factor,
                    phys_w,
                    phys_h,
                    pos_x,
                    pos_y,
                    visible: start_visible,
                    lazy_release_on_hide: !start_visible,
                    reused_buffer: start_visible,
                    dib,
                    capture_excluded,
                    has_live_raw_cap: false,
                    ui_buf: Vec::new(),
                    capture_dib: None,
                    glass_scratch: GlassScratch::default(),
                    glass_shape: initial_shape,
                    glass_dirty: true,
                    backdrop_dirty: true,
                    last_backdrop_capture: Instant::now() - Duration::from_secs(1),
                    cursor_logical: None,
                });
            }

            slint::platform::update_timers_and_animations();
            for st in &mut states {
                st.render_if_needed();
            }

            let primary_hwnd = states[0].hwnd;
            LAYERED_WINDOWS.with(|cell| {
                *cell.borrow_mut() = states;
            });

            // Start in relaxed 50ms idle tick; `set_high_freq_mode(true)` boosts to 8ms (~125Hz)
            // + `timeBeginPeriod(1)` on hover, animations, or active visualizers.
            HIGH_FREQ_ACTIVE.with(|c| c.set(false));
            SetTimer(primary_hwnd, TIMER_ID_TICK, 50, None);

            // Register global Alt+Space (Spotlight) and Alt+T (live translation) hotkeys
            let _ = RegisterHotKey(
                primary_hwnd,
                HOTKEY_ALT_SPACE_ID,
                HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
                VK_SPACE.0 as u32,
            );
            let _ = RegisterHotKey(
                primary_hwnd,
                HOTKEY_ALT_T_ID,
                HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
                0x54, // 'T'
            );
            let _ = RegisterHotKey(
                primary_hwnd,
                HOTKEY_ALT_M_ID,
                HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
                0x4D, // 'M' (Shazam music recognition)
            );
            if let Ok(hook) = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                hinstance,
                0,
            ) {
                KEYBOARD_HOOK.store(hook.0 as isize, Ordering::Relaxed);
            }

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            watch_popup(crate::WIN_SETTINGS, None);
            watch_popup(crate::WIN_SPOTLIGHT, None);
            let hook_raw = KEYBOARD_HOOK.swap(0, Ordering::Relaxed);
            if hook_raw != 0 {
                let _ = UnhookWindowsHookEx(HHOOK(hook_raw as *mut _));
            }
            let _ = UnregisterHotKey(primary_hwnd, HOTKEY_ALT_SPACE_ID);
            let _ = UnregisterHotKey(primary_hwnd, HOTKEY_ALT_T_ID);
            let _ = UnregisterHotKey(primary_hwnd, HOTKEY_ALT_M_ID);
            set_high_freq_mode(false);
            restore_taskbar_if_hidden();

            LAYERED_WINDOWS.with(|cell| {
                cell.borrow_mut().clear();
            });
            PRIMARY_HWND.store(0, Ordering::Relaxed);
        }

        Ok(())
    }
}

fn mouse_logical_pos(lparam: LPARAM, scale_factor: f32) -> LogicalPosition {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    LogicalPosition::new(x / scale_factor, y / scale_factor)
}

fn find_window_for_hwnd(hwnd: HWND) -> Option<(Rc<MinimalSoftwareWindow>, f32)> {
    LAYERED_WINDOWS.with(|cell| {
        cell.borrow()
            .iter()
            .find(|s| s.hwnd == hwnd)
            .map(|s| (s.window.clone(), s.scale_factor))
    })
}

fn render_window_for_hwnd(hwnd: HWND) {
    LAYERED_WINDOWS.with(|cell| {
        if let Ok(mut list) = cell.try_borrow_mut() {
            if let Some(state) = list.iter_mut().find(|s| s.hwnd == hwnd) {
                state.render_if_needed();
            }
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            // Auto-hide floating popups (Window 2 = Dock Menu, Window 3 = Spotlight) on click outside
            let active_state = (wparam.0 & 0xFFFF) as u32;
            if active_state == WA_INACTIVE {
                let should_hide = LAYERED_WINDOWS.with(|cell| {
                    if let Ok(mut list) = cell.try_borrow_mut() {
                        for popup_idx in [2usize, 3usize] {
                            if let Some(popup) = list.get_mut(popup_idx) {
                                if popup.hwnd == hwnd && popup.visible {
                                    popup.visible = false;
                                    popup.release_dib_if_lazy();
                                    return true;
                                }
                            }
                        }
                    }
                    false
                });
                if should_hide {
                    if SPOTLIGHT_TARGET.get() == Some(hwnd) {
                        watch_popup(crate::WIN_SPOTLIGHT, None);
                    }
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            // Let Windows assign keyboard focus on activation.
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SETCURSOR => {
            if let Ok(cursor) = LoadCursorW(None, IDC_ARROW) {
                SetCursor(cursor);
            }
            LRESULT(1)
        }
        WM_TIMER if wparam.0 == TIMER_ID_TICK => {
            slint::platform::update_timers_and_animations();
            LAYERED_WINDOWS.with(|cell| {
                if let Ok(mut list) = cell.try_borrow_mut() {
                    for state in list.iter_mut() {
                        state.render_if_needed();
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            set_high_freq_mode(true);
            if let Some((window, sf)) = find_window_for_hwnd(hwnd) {
                let position = mouse_logical_pos(lparam, sf);
                if GLASS_CONFIG.with(|c| c.get().enabled) {
                    LAYERED_WINDOWS.with(|cell| {
                        if let Ok(mut list) = cell.try_borrow_mut() {
                            if let Some(st) = list.iter_mut().find(|s| s.hwnd == hwnd) {
                                let next = Some((position.x, position.y));
                                if st.cursor_logical != next {
                                    st.cursor_logical = next;
                                    st.glass_dirty = true;
                                }
                            }
                        }
                    });
                }
                window.dispatch_event(WindowEvent::PointerMoved { position });
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            if let Some((window, scale_factor)) = find_window_for_hwnd(hwnd) {
                let mut point = POINT {
                    x: lparam.0 as i16 as i32,
                    y: (lparam.0 >> 16) as i16 as i32,
                };
                if ScreenToClient(hwnd, &mut point).as_bool() {
                    // Windows sends 120 wheel units per detent. Use 48 logical pixels per detent.
                    let delta = (wparam.0 >> 16) as i16 as f32 * (48.0 / 120.0);
                    let (delta_x, delta_y) = if msg == WM_MOUSEHWHEEL {
                        (-delta, 0.0)
                    } else {
                        (0.0, delta)
                    };
                    window.dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(
                            point.x as f32 / scale_factor,
                            point.y as f32 / scale_factor,
                        ),
                        delta_x,
                        delta_y,
                    });
                    render_window_for_hwnd(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let time = Some(GetMessageTime() as u32);
            DISMISSED_ON_PRESS.set(OUTSIDE_PRESS_TIME.take() == time);
            SETTINGS_DISMISSED.set(SETTINGS_PRESS_TIME.take() == time);
            DEVICES_DISMISSED.set(DEVICES_PRESS_TIME.take() == time);
            SetCapture(hwnd);
            if let Some((window, sf)) = find_window_for_hwnd(hwnd) {
                let position = mouse_logical_pos(lparam, sf);
                window.dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                });
                render_window_for_hwnd(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            if let Some((window, sf)) = find_window_for_hwnd(hwnd) {
                let position = mouse_logical_pos(lparam, sf);
                window.dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                });
                render_window_for_hwnd(hwnd);
            }
            DISMISSED_ON_PRESS.set(false);
            SETTINGS_DISMISSED.set(false);
            DEVICES_DISMISSED.set(false);
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if let Some((window, sf)) = find_window_for_hwnd(hwnd) {
                let position = mouse_logical_pos(lparam, sf);
                window.dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Right,
                });
                render_window_for_hwnd(hwnd);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some((window, sf)) = find_window_for_hwnd(hwnd) {
                let position = mouse_logical_pos(lparam, sf);
                window.dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Right,
                });
                render_window_for_hwnd(hwnd);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    if let Some((window, _)) = find_window_for_hwnd(hwnd) {
                        let text: slint::SharedString = ch.to_string().into();
                        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                        window.dispatch_event(WindowEvent::KeyReleased { text });
                        render_window_for_hwnd(hwnd);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let mapped: Option<slint::SharedString> = if vk == VK_ESCAPE.0 {
                Some(Key::Escape.into())
            } else if vk == VK_BACK.0 {
                Some(Key::Backspace.into())
            } else if vk == VK_RETURN.0 {
                Some(Key::Return.into())
            } else if vk == VK_UP.0 {
                Some(Key::UpArrow.into())
            } else if vk == VK_DOWN.0 {
                Some(Key::DownArrow.into())
            } else if vk == VK_LEFT.0 {
                Some(Key::LeftArrow.into())
            } else if vk == VK_RIGHT.0 {
                Some(Key::RightArrow.into())
            } else if vk == VK_DELETE.0 {
                Some(Key::Delete.into())
            } else if vk == VK_TAB.0 {
                Some(Key::Tab.into())
            } else {
                None
            };
            if let Some(text) = mapped {
                if let Some((window, _)) = find_window_for_hwnd(hwnd) {
                    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                    window.dispatch_event(WindowEvent::KeyReleased { text });
                    render_window_for_hwnd(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ALT_SPACE_ID => {
            SPOTLIGHT_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ALT_T_ID => {
            OCR_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ALT_M_ID => {
            SHAZAM_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_DISMISS_SETTINGS => {
            if SETTINGS_TARGET.get().is_some() && SETTINGS_SESSION.get() == wparam.0
                && !FILE_DIALOG_OPEN.get()
            {
                set_window_visible_for(crate::WIN_SETTINGS, false);
            }
            LRESULT(0)
        }
        WM_DISMISS_DEVICES => {
            if DEVICES_TARGET.get().is_some() && DEVICES_SESSION.get() == wparam.0 {
                set_window_visible_for(crate::WIN_DEVICES, false);
            }
            LRESULT(0)
        }
        WM_TOGGLE_SPOTLIGHT | WM_DISMISS_SPOTLIGHT => {
            // A delayed close must never toggle a hidden or newly reopened panel.
            if msg == WM_DISMISS_SPOTLIGHT && spotlight_session() != Some(wparam.0) {
                return LRESULT(0);
            }
            SPOTLIGHT_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_TOGGLE_DOCK_WIN_REVEAL => {
            DOCK_WIN_TOGGLE_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_DISMISS_DOCK_WIN_REVEAL => {
            DOCK_WIN_DISMISS_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_TOGGLE_AUTOCLICK => {
            AUTOCLICK_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_SNIP_SCREENSHOT => {
            SCREENSHOT_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_SNIP_RECORD => {
            RECORD_REGION_HOTKEY_CB.with(|cell| {
                if let Some(cb) = cell.borrow().as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0_u16; (len as usize) + 1];
                    let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if got > 0 {
                        paths.push(String::from_utf16_lossy(&buf[..got as usize]));
                    }
                }
            }
            DragFinish(hdrop);
            if !paths.is_empty() {
                DROP_FILES_CB.with(|cell| {
                    if let Some(cb) = cell.borrow().as_ref() {
                        cb(paths);
                    }
                });
            }
            LRESULT(0)
        }
        WM_SLINT_QUIT | WM_CLOSE | WM_DESTROY => {
            restore_taskbar_if_hidden();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn init_platform() -> Result<(), PlatformError> {
    slint::platform::set_platform(Box::new(Win32LayeredPlatform {
        start_time: Instant::now(),
    }))
    .map_err(|e| PlatformError::Other(format!("set_platform failed: {e}")))
}

pub fn set_spotlight_hotkey_callback(cb: Box<dyn Fn()>) {
    SPOTLIGHT_HOTKEY_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_dock_win_only_lock(locked: bool) {
    DOCK_WIN_ONLY_LOCK.store(locked, Ordering::Relaxed);
}

pub fn set_dock_win_revealed(revealed: bool) {
    if DOCK_WIN_REVEALED.swap(revealed, Ordering::Relaxed) != revealed {
        sync_popup_mouse_hook();
    }
}

pub fn set_dock_win_toggle_callback(cb: Box<dyn Fn()>) {
    DOCK_WIN_TOGGLE_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_dock_win_dismiss_callback(cb: Box<dyn Fn()>) {
    DOCK_WIN_DISMISS_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_autoclick_hotkey_callback(cb: Box<dyn Fn()>) {
    AUTOCLICK_HOTKEY_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_autoclick_hotkey_vk(vk: u16) {
    AUTOCLICK_HOTKEY_VK.store(vk, Ordering::Relaxed);
}

pub fn set_ocr_hotkey_callback(cb: Box<dyn Fn()>) {
    OCR_HOTKEY_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_shazam_hotkey_callback(cb: Box<dyn Fn()>) {
    SHAZAM_HOTKEY_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_screenshot_hotkey_callback(cb: Box<dyn Fn()>) {
    SCREENSHOT_HOTKEY_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_record_region_hotkey_callback(cb: Box<dyn Fn()>) {
    RECORD_REGION_HOTKEY_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn set_drop_files_callback(cb: Box<dyn Fn(Vec<String>)>) {
    DROP_FILES_CB.with(|cell| {
        *cell.borrow_mut() = Some(cb);
    });
}

pub fn is_left_mouse_down() -> bool {
    unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 }
}

pub fn set_next_window_spec(logical_w: f32, logical_h: f32, anchor: WindowAnchor) {
    NEXT_WINDOW_SPEC.with(|s| {
        *s.borrow_mut() = PendingSpec {
            logical_w,
            logical_h,
            anchor,
        };
    });
}

pub fn overlay_has_focus() -> bool {
    let active = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    LAYERED_WINDOWS.with(|cell| {
        let list = cell.borrow();
        [crate::WIN_DYI, crate::WIN_DOCK, crate::WIN_DOCK_MENU, crate::WIN_SPOTLIGHT, crate::WIN_SETTINGS, crate::WIN_DEVICES]
            .iter()
            .any(|&idx| list.get(idx).is_some_and(|w| w.visible && w.hwnd == active))
    })
}

pub fn is_window_visible_for(window_idx: usize) -> bool {
    LAYERED_WINDOWS.with(|cell| {
        cell.borrow()
            .get(window_idx)
            .map(|s| s.visible)
            .unwrap_or(false)
    })
}

pub fn get_cursor_screen_x() -> Option<f32> {
    let sf = LAYERED_WINDOWS.with(|cell| {
        cell.borrow()
            .first()
            .map(|s| s.scale_factor)
            .unwrap_or(1.0)
    });
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() {
            return Some(pt.x as f32 / sf);
        }
    }
    None
}

pub fn set_window_top_offset_x_for(window_idx: usize, offset_x: f32) -> f32 {
    let mut clamped_logical = offset_x;
    LAYERED_WINDOWS.with(|cell| {
        if let Ok(mut list) = cell.try_borrow_mut() {
            if let Some(state) = list.get_mut(window_idx) {
                let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
                let max_x = (screen_w - state.phys_w).max(0);
                let center_x = max_x / 2;
                let target_x = center_x + (offset_x * state.scale_factor).round() as i32;
                let clamped_x = target_x.clamp(0, max_x);
                clamped_logical = (clamped_x - center_x) as f32 / state.scale_factor;
                if clamped_x != state.pos_x {
                    state.pos_x = clamped_x;
                    if GLASS_CONFIG.with(|c| c.get().enabled) {
                        state.backdrop_dirty = true;
                        state.glass_dirty = true;
                        state.render_if_needed();
                    } else {
                        state.present_current_buffer();
                    }
                }
            }
        }
    });
    clamped_logical
}

pub fn set_window_click_through_for(window_idx: usize, enabled: bool) {
    let target_hwnd = LAYERED_WINDOWS.with(|cell| {
        cell.borrow().get(window_idx).map(|s| s.hwnd)
    });
    if let Some(hwnd) = target_hwnd {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let next_ex = if enabled {
                ex | WS_EX_TRANSPARENT.0
            } else {
                ex & !WS_EX_TRANSPARENT.0
            };
            if next_ex != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex as isize);
            }
        }
    }
}

pub fn open_system_tray(x: f32, y: f32) {
    LAYERED_WINDOWS.with(|cell| {
        if let Some(dock) = cell.borrow().get(crate::WIN_DOCK) {
            super::tray::open(
                dock.pos_x + (x * dock.scale_factor).round() as i32,
                dock.pos_y + ((y - 8.0) * dock.scale_factor).round() as i32,
            );
        }
    });
}

// Tag Win+A so the standalone Win hook never toggles Spotlight.
const QUICK_SETTINGS_TAG: usize = 0x47495153;

fn quick_settings_keys() -> [INPUT; 4] {
    [(VK_LWIN, false), (VK_A, false), (VK_A, true), (VK_LWIN, true)].map(|(key, up)| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                dwExtraInfo: QUICK_SETTINGS_TAG,
                ..Default::default()
            },
        },
    })
}

pub fn open_quick_settings() {
    unsafe {
        // Avoid releasing a physical key or sending an unintended chord.
        if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_A]
            .iter().any(|k| GetAsyncKeyState(k.0 as i32) < 0)
        {
            return;
        }
        let keys = quick_settings_keys();
        let size = std::mem::size_of::<INPUT>() as i32;
        let sent = SendInput(&keys, size);
        if sent > 0 && sent < 4 {
            let first_release = if sent == 2 { 2 } else { 3 };
            SendInput(&keys[first_release..], size);
        }
    }
}

#[test]
fn quick_settings_chord_is_balanced_and_tagged() {
    let keys = quick_settings_keys().map(|input| unsafe { input.Anonymous.ki });
    assert_eq!(keys.map(|k| k.wVk), [VK_LWIN, VK_A, VK_A, VK_LWIN]);
    assert_eq!(keys.map(|k| k.dwFlags == KEYEVENTF_KEYUP), [false, false, true, true]);
    assert!(keys.iter().all(|k| k.dwExtraInfo == QUICK_SETTINGS_TAG));
}

pub fn lock_workstation_native() {
    extern "system" {
        fn LockWorkStation() -> i32;
    }
    unsafe {
        let _ = LockWorkStation();
    }
}

pub fn sleep_pc_native() {
    #[link(name = "powrprof")]
    extern "system" {
        fn SetSuspendState(bHibernate: u8, bForce: u8, bWakeupEventsDisabled: u8) -> u8;
    }
    std::thread::spawn(|| unsafe {
        let _ = SetSuspendState(0, 0, 0);
    });
}

pub fn confirm_power_action(restart: bool) {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;
    use windows::core::w;
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_TOPMOST, MB_YESNO,
    };

    // Keep the native modal message loop separate from Slint's event handlers.
    static PROMPT_OPEN: AtomicBool = AtomicBool::new(false);
    if PROMPT_OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        let title = w!("GlassIsland · Nguồn");
        let question = if restart {
            w!("Khởi động lại máy tính ngay bây giờ? Hãy lưu công việc trước khi tiếp tục.")
        } else {
            w!("Tắt máy tính ngay bây giờ? Hãy lưu công việc trước khi tiếp tục.")
        };
        let answer = unsafe {
            MessageBoxW(None, question, title, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_TOPMOST)
        };
        if answer == IDYES {
            let mut dir = [0u16; 260];
            let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
            let success = len > 0 && len < dir.len() && {
                let system = std::path::PathBuf::from(std::ffi::OsString::from_wide(&dir[..len]));
                std::process::Command::new(system.join("shutdown.exe"))
                    .args([if restart { "/r" } else { "/s" }, "/t", "0"])
                    .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                    .status()
                    .is_ok_and(|status| status.success())
            };
            if !success {
                unsafe {
                    MessageBoxW(None, w!("Windows không thể thực hiện lệnh nguồn này."), title, MB_ICONERROR | MB_TOPMOST);
                }
            }
        }
        PROMPT_OPEN.store(false, Ordering::Release);
    });
}

pub fn set_window_visible_for(window_idx: usize, visible: bool) {
    let target_hwnd = LAYERED_WINDOWS.with(|cell| {
        let mut list = cell.borrow_mut();
        let state = list.get_mut(window_idx)?;
        state.visible = visible;
        Some(state.hwnd)
    });
    if let Some(hwnd) = target_hwnd {
        watch_popup(window_idx, visible.then_some(hwnd));
        if visible {
            LAYERED_WINDOWS.with(|cell| {
                if let Some(state) = cell.borrow_mut().get_mut(window_idx) {
                    state.backdrop_dirty = true;
                    state.glass_dirty = true;
                    state.window.request_redraw();
                    state.render_if_needed();
                }
            });
            unsafe {
                let activate = matches!(window_idx, crate::WIN_SPOTLIGHT | 4..=7);
                let _ = ShowWindow(hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
                if activate {
                    let _ = SetForegroundWindow(hwnd);
                    if window_idx == crate::WIN_SPOTLIGHT {
                        let _ = SetFocus(hwnd);
                    }
                }
            }
        } else {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LAYERED_WINDOWS.with(|cell| {
                if let Some(state) = cell.borrow_mut().get_mut(window_idx) {
                    state.release_dib_if_lazy();
                }
            });
        }
    }
}

/// Position a layered popup window (e.g., Dock context menu) relative to a reference window
/// (e.g., Dock window_idx = 1) at logical `(rel_x, rel_y)` and show/focus it cleanly.
pub fn set_window_pos_and_visible_for(
    window_idx: usize,
    ref_window_idx: usize,
    rel_x: f32,
    rel_y: f32,
    visible: bool,
) {
    let target_hwnd = LAYERED_WINDOWS.with(|cell| {
        let mut list = cell.borrow_mut();
        let ref_origin = list
            .get(ref_window_idx)
            .map(|r| (r.pos_x, r.pos_y, r.scale_factor));
        let state = list.get_mut(window_idx)?;
        if visible {
            if let Some((rx, ry, rsf)) = ref_origin {
                unsafe {
                    let screen_w = GetSystemMetrics(SM_CXSCREEN);
                    let screen_h = GetSystemMetrics(SM_CYSCREEN);
                    let target_x = rx + (rel_x * rsf).round() as i32;
                    let target_y = ry + (rel_y * rsf).round() as i32;
                    state.pos_x = target_x.clamp(8, (screen_w - state.phys_w - 8).max(8));
                    state.pos_y = target_y.clamp(8, (screen_h - state.phys_h - 8).max(8));
                }
            }
            state.visible = true;
        } else {
            state.visible = false;
        }
        Some(state.hwnd)
    });

    if let Some(hwnd) = target_hwnd {
        watch_popup(window_idx, visible.then_some(hwnd));
        if visible {
            // Render pixel buffer BEFORE showing/activating so the popup appears crisp at its new coords
            LAYERED_WINDOWS.with(|cell| {
                if let Some(state) = cell.borrow_mut().get_mut(window_idx) {
                    state.backdrop_dirty = true;
                    state.glass_dirty = true;
                    state.window.request_redraw();
                    state.render_if_needed();
                }
            });
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        } else {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LAYERED_WINDOWS.with(|cell| {
                if let Some(state) = cell.borrow_mut().get_mut(window_idx) {
                    state.release_dib_if_lazy();
                }
            });
        }
    }
}

// The Dock uses the primary monitor. Query screen coordinates even when its HWND is hidden.
pub fn cursor_at_bottom_edge() -> bool {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).is_ok()
            && (0..GetSystemMetrics(SM_CXSCREEN)).contains(&pt.x)
            && (0..3).contains(&(GetSystemMetrics(SM_CYSCREEN) - 1 - pt.y))
    }
}

pub fn get_cursor_logical_pos_for(window_idx: usize) -> Option<(f32, f32)> {
    LAYERED_WINDOWS.with(|cell| {
        let list = cell.borrow();
        let state = list.get(window_idx)?;
        if !state.visible {
            return None;
        }
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return None;
            }
            let mut win_rect = RECT::default();
            if GetWindowRect(state.hwnd, &mut win_rect).is_err() {
                return None;
            }
            if pt.x < win_rect.left
                || pt.x > win_rect.right
                || pt.y < win_rect.top
                || pt.y > win_rect.bottom
            {
                return None;
            }
            let sf = state.scale_factor.max(1.0);
            Some((
                (pt.x - win_rect.left) as f32 / sf,
                (pt.y - win_rect.top) as f32 / sf,
            ))
        }
    })
}

pub fn set_liquid_glass_config(cfg: GlassConfig) {
    let prev = GLASS_CONFIG.with(|c| {
        let old = c.get();
        c.set(cfg);
        old
    });
    let toggled_off = prev.enabled && !cfg.enabled;
    let toggled_on = !prev.enabled && cfg.enabled;
    let blur_changed = (prev.blur_px - cfg.blur_px).abs() > 0.05 || prev.style != cfg.style;

    LAYERED_WINDOWS.with(|cell| {
        if let Ok(mut list) = cell.try_borrow_mut() {
            for state in list.iter_mut() {
                if cfg.enabled {
                    state.sync_display_affinity(true);
                    if toggled_on {
                        state.force_full_slint_repaint();
                        state.backdrop_dirty = true;
                    } else if blur_changed {
                        state.backdrop_dirty = true;
                    }
                    state.glass_dirty = true;
                    if state.visible {
                        state.render_if_needed();
                    }
                } else {
                    state.sync_display_affinity(false);
                    state.release_glass_resources();
                    if toggled_off {
                        if let Some(ref dib) = state.dib {
                            let total = (state.phys_w * state.phys_h) as usize;
                            unsafe {
                                std::slice::from_raw_parts_mut(dib.dib_bits, total)
                                    .fill(BgraPixel::default());
                            }
                        }
                        state.force_full_slint_repaint();
                        if state.visible {
                            state.render_if_needed();
                        }
                    }
                }
            }
        }
    });
}

pub fn set_glass_shape_for(window_idx: usize, shape: GlassWindowShape) {
    PENDING_GLASS_SHAPES.with(|cell| {
        let mut list = cell.borrow_mut();
        if list.len() <= window_idx {
            list.resize(window_idx + 1, GlassWindowShape::None);
        }
        list[window_idx] = shape;
    });
    LAYERED_WINDOWS.with(|cell| {
        if let Ok(mut list) = cell.try_borrow_mut() {
            if let Some(state) = list.get_mut(window_idx) {
                if state.glass_shape != shape {
                    state.glass_shape = shape;
                    state.glass_dirty = true;
                }
            }
        }
    });
}

pub fn is_live_glass_capture_active() -> bool {
    LAYERED_WINDOWS.with(|cell| {
        cell.borrow()
            .first()
            .map(|s| s.capture_excluded && GLASS_CONFIG.with(|c| c.get().enabled))
            .unwrap_or(false)
    })
}

pub fn get_process_memory_mb() -> f32 {
    unsafe {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            cb,
        )
        .is_ok()
        {
            (counters.PrivateUsage as f32) / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod spotlight_tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, PeekMessageW, HWND_MESSAGE, PM_REMOVE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    #[test]
    fn escape_without_focus_and_outside_click_post_close_for_current_session() {
        unsafe {
            // A message-only window cannot receive focus. Invoke the hooks locally
            // so no simulated keyboard or mouse input reaches the desktop.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(), windows::core::w!("STATIC"), None,
                WINDOW_STYLE::default(), 0, 0, 0, 0, HWND_MESSAGE, None, None, None,
            ).unwrap();
            let old = PRIMARY_HWND.swap(hwnd.0 as isize, Ordering::Relaxed);
            SPOTLIGHT_TARGET.set(Some(hwnd));
            SPOTLIGHT_SESSION.set(42);
            let key = KBDLLHOOKSTRUCT { vkCode: VK_ESCAPE.0 as u32, ..Default::default() };
            let result = low_level_keyboard_proc(
                0, WPARAM(WM_KEYDOWN as usize), LPARAM(&key as *const _ as isize),
            );
            let mouse = MSLLHOOKSTRUCT::default();
            popup_mouse_proc(
                0, WPARAM(WM_RBUTTONDOWN as usize), LPARAM(&mouse as *const _ as isize),
            );
            SPOTLIGHT_TARGET.set(None);
            SETTINGS_TARGET.set(Some(hwnd));
            SETTINGS_SESSION.set(43);
            let esc = || low_level_keyboard_proc(
                0, WPARAM(WM_KEYDOWN as usize), LPARAM(&key as *const _ as isize),
            );
            let outside = || popup_mouse_proc(
                0, WPARAM(WM_RBUTTONDOWN as usize), LPARAM(&mouse as *const _ as isize),
            );
            with_file_dialog(|| {
                esc();
                outside();
            });
            let settings_result = esc();
            outside();
            SETTINGS_TARGET.set(None);
            PRIMARY_HWND.store(old, Ordering::Relaxed);
            let mut messages = Vec::new();
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, hwnd, WM_USER, WM_USER + 10, PM_REMOVE).as_bool() {
                messages.push((msg.message, msg.wParam.0));
            }
            DestroyWindow(hwnd).unwrap();
            assert_eq!(result.0, 1);
            assert_eq!(settings_result.0, 1);
            assert_eq!(messages, vec![
                (WM_DISMISS_SPOTLIGHT, 42), (WM_DISMISS_SPOTLIGHT, 42),
                (WM_DISMISS_SETTINGS, 43), (WM_DISMISS_SETTINGS, 43),
            ]);
        }
    }

    #[test]
    fn stale_dismiss_never_toggles_a_hidden_or_reopened_panel() {
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        set_spotlight_hotkey_callback(Box::new(move || count.set(count.get() + 1)));
        let hwnd = HWND::default();
        let dismiss = |id| unsafe {
            wnd_proc(hwnd, WM_DISMISS_SPOTLIGHT, WPARAM(id), LPARAM(0))
        };
        SPOTLIGHT_SESSION.set(1);
        SPOTLIGHT_TARGET.set(None);
        dismiss(1);
        SPOTLIGHT_TARGET.set(Some(hwnd));
        SPOTLIGHT_SESSION.set(2);
        dismiss(1);
        assert_eq!(calls.get(), 0);
        dismiss(2);
        assert_eq!(calls.get(), 1);
        SPOTLIGHT_TARGET.set(None);
        SPOTLIGHT_HOTKEY_CB.with(|cb| cb.take());
    }
}
