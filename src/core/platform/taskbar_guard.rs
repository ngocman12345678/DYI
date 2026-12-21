//! The guard owns the hide request. Closing our pipe also works on an abrupt exit.
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetSystemMetrics, GetWindowRect, IsIconic, IsZoomed, SendNotifyMessageW,
    SystemParametersInfoW,
    SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SPI_SETWORKAREA, WM_SETTINGCHANGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDesktopWindow, GetPropW, IsWindowVisible, RemovePropW, SetPropW, ShowWindow,
    SW_HIDE, SW_SHOWNOACTIVATE,
};

use super::tray;

const GUARD_ARG: &str = "--glass-taskbar-guard";
const OWNER: PCWSTR = w!("GlassIsland.HiddenTaskbar");
static GUARD: Mutex<Option<Child>> = Mutex::new(None);

fn taskbars() -> Vec<HWND> {
    let mut bars = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut previous = HWND::default();
        while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, class, PCWSTR::null()) } {
            bars.push(hwnd);
            previous = hwnd;
        }
    }
    bars
}

// Keep the original bottom on the owned HWND so the last guard can restore it.
// Only reclaim the exact strip reserved by the primary bottom taskbar.
const WORK_BOTTOM: PCWSTR = w!("GlassIsland.WorkBottom");

fn work_area() -> Option<RECT> {
    let mut area = RECT::default();
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(std::ptr::addr_of_mut!(area).cast()), Default::default()).ok()?;
    }
    Some(area)
}

fn covers_work_area_center(rect: RECT, area: &RECT) -> bool {
    let x = area.left + (area.right - area.left) / 2;
    let y = area.top + (area.bottom - area.top) / 2;
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

unsafe extern "system" fn refresh_maximized(hwnd: HWND, param: LPARAM) -> BOOL {
    // EnumWindows is synchronous. The RECT lives through the enumeration only.
    let area = &*(param.0 as *const RECT);
    let mut rect = RECT::default();
    if IsWindowVisible(hwnd).as_bool()
        && IsZoomed(hwnd).as_bool()
        && !IsIconic(hwnd).as_bool()
        && GetWindowRect(hwnd, &mut rect).is_ok()
        && covers_work_area_center(rect, area)
    {
        // Broadcasting to Explorer makes it reserve the hidden taskbar again.
        let _ = SendNotifyMessageW(hwnd, WM_SETTINGCHANGE, WPARAM(SPI_SETWORKAREA.0 as usize), LPARAM(0));
    }
    BOOL(1)
}

fn set_work_area(mut area: RECT) {
    unsafe {
        if SystemParametersInfoW(
            SPI_SETWORKAREA, 0, Some(std::ptr::addr_of_mut!(area).cast()), Default::default(),
        ).is_ok() && work_area().is_some_and(|actual| actual == area) {
            let _ = EnumWindows(Some(refresh_maximized), LPARAM(std::ptr::addr_of!(area) as isize));
        }
    }
}

fn reserved_strip(area: RECT, bar: RECT, width: i32, height: i32) -> bool {
    bar.left == 0 && bar.right == width && bar.bottom == height
        && bar.top == area.bottom && bar.top > area.top && bar.top < height
}

fn reclaim_bottom(hwnd: HWND) {
    let Some(mut area) = work_area() else { return };
    unsafe {
        let mut bar = RECT::default();
        let height = GetSystemMetrics(SM_CYSCREEN);
        if GetWindowRect(hwnd, &mut bar).is_ok()
            && reserved_strip(area, bar, GetSystemMetrics(SM_CXSCREEN), height)
            && SetPropW(hwnd, WORK_BOTTOM, HANDLE(area.bottom as usize as *mut _)).is_ok()
        {
            area.bottom = height;
            set_work_area(area);
        }
    }
}

fn restore_bottom(hwnd: HWND) {
    unsafe {
        let Ok(saved) = RemovePropW(hwnd, WORK_BOTTOM) else { return };
        let Some(mut area) = work_area() else { return };
        let mut bar = RECT::default();
        let height = GetSystemMetrics(SM_CYSCREEN);
        if area.bottom == height && GetWindowRect(hwnd, &mut bar).is_ok() {
            area.bottom = saved.0 as i32;
            if reserved_strip(area, bar, GetSystemMetrics(SM_CXSCREEN), height) {
                set_work_area(area);
            }
        }
    }
}

fn hide_visible_bars() {
    for hwnd in taskbars() {
        unsafe {
            if IsWindowVisible(hwnd).as_bool()
                && SetPropW(hwnd, OWNER, HANDLE(1usize as *mut _)).is_ok()
            {
                let _ = ShowWindow(hwnd, SW_HIDE);
                // The work area is checked below, also for an existing guard.
            }
        }
    }
    refresh_hidden_work_area();
}

// Explorer can reserve the strip again after a display or shell settings change.
// Recheck only the taskbar we own and leave other desktop toolbars alone.
pub fn refresh_hidden_work_area() {
    unsafe {
        if let Ok(hwnd) = FindWindowExW(None, None, w!("Shell_TrayWnd"), PCWSTR::null()) {
            if !GetPropW(hwnd, OWNER).is_invalid() && !IsWindowVisible(hwnd).as_bool() {
                reclaim_bottom(hwnd);
            }
        }
    }
}

fn restore_owned_bars() {
    for hwnd in taskbars() {
        unsafe {
            if !GetPropW(hwnd, OWNER).is_invalid() {
                restore_bottom(hwnd);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = RemovePropW(hwnd, OWNER);
            }
        }
    }
}

fn open_locks() -> io::Result<(File, File)> {
    // Serialize transitions. Each active instance keeps a shared lock until its pipe closes.
    let desktop = unsafe { GetDesktopWindow() }.0 as usize;
    let dir = crate::core::config::data_dir();
    let lock_file = |name: &str| {
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!("taskbar-{desktop}-{name}.lock")))
    };
    Ok((lock_file("transition")?, lock_file("owners")?))
}

fn recover_after_guard_exit() {
    // Other GlassIsland instances may still own the hidden taskbars.
    if let Ok((transition, owners)) = open_locks() {
        if transition.lock().is_ok() && owners.try_lock().is_ok() {
            restore_owned_bars();
        }
    }
}

fn run_guard() -> io::Result<()> {
    let mut request = [0u8];
    io::stdin().read_exact(&mut request)?;
    if request != *b"H" {
        return Ok(());
    }
    let (transition, owners) = open_locks()?;
    transition.lock()?;
    owners.lock_shared()?;
    hide_visible_bars();
    transition.unlock()?;

    // A failed handshake means the main process already exited.
    let mut output = io::stdout().lock();
    if output.write_all(b"1").and_then(|_| output.flush()).is_ok() {
        let _ = io::stdin().read_exact(&mut [0u8]);
    }
    transition.lock()?;
    owners.unlock()?;
    if owners.try_lock().is_ok() {
        restore_owned_bars();
    }
    Ok(())
}

pub fn run_taskbar_guard_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(GUARD_ARG)) {
        return false;
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if run_guard().is_err() {
        std::process::exit(1);
    }
    true
}

fn start_guard() -> io::Result<Child> {
    tray::prepare_for_hide();
    let mut child = Command::new(std::env::current_exe()?)
        .arg(GUARD_ARG)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.as_mut().unwrap().write_all(b"H")?;
    let mut ready = [0u8];
    child.stdout.take().unwrap().read_exact(&mut ready)?;
    Ok(child)
}

pub fn set_native_taskbar_visible(visible: bool) {
    let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    if visible {
        if let Some(mut child) = guard.take() {
            drop(child.stdin.take());
            if !child.wait().is_ok_and(|s| s.success()) {
                recover_after_guard_exit();
            }
        }
    } else if guard.is_none() {
        *guard = start_guard().ok();
    }
}

pub fn taskbar_guard_active() -> bool {
    let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(child) = guard.as_mut() {
        if matches!(child.try_wait(), Ok(Some(_))) {
            *guard = None;
            recover_after_guard_exit();
        }
    }
    guard.is_some()
}

pub fn restore_taskbar_if_hidden() {
    set_native_taskbar_visible(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_primary_maximized_windows_with_invisible_resize_borders() {
        let area = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let before = RECT { left: -8, top: -8, right: 2568, bottom: 1400 };
        assert!(covers_work_area_center(before, &area));
        assert!(covers_work_area_center(RECT { bottom: 1448, ..before }, &area));
        assert!(!covers_work_area_center(RECT { left: 2552, right: 5128, ..before }, &area));
    }

    #[test]
    fn only_reclaim_the_reserved_primary_bottom_strip() {
        let area = RECT { left: 0, top: 20, right: 1920, bottom: 1032 };
        let bar = RECT { left: 0, top: 1032, right: 1920, bottom: 1080 };
        assert!(reserved_strip(area, bar, 1920, 1080));
        assert!(!reserved_strip(RECT { bottom: 1000, ..area }, bar, 1920, 1080));
        assert!(!reserved_strip(RECT { bottom: 1080, ..area }, bar, 1920, 1080));
        assert!(!reserved_strip(area, RECT { left: 1920, right: 3840, ..bar }, 1920, 1080));
    }
}
