use std::sync::{mpsc, OnceLock};
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationInvokePattern, TreeScope_Descendants,
    UIA_InvokePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowRect, IsWindowVisible, MessageBoxW, SetWindowPos, ShowWindow,
    MB_ICONINFORMATION, MB_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE,
};

enum Request {
    Prepare(mpsc::Sender<()>),
    Open(i32, i32),
}

// UI Automation objects stay on a single MTA thread, separate from Slint.
fn worker() -> &'static mpsc::SyncSender<Request> {
    static SENDER: OnceLock<mpsc::SyncSender<Request>> = OnceLock::new();
    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            let mut cached = None;
            for request in rx {
                match request {
                    Request::Prepare(done) => {
                        cached = find_chevron();
                        let _ = done.send(());
                    }
                    Request::Open(x, y) => {
                        if !open_tray(&mut cached, x, y) {
                            MessageBoxW(
                                None,
                                w!("Windows could not open hidden icons. Show the Windows taskbar and check that the hidden icon menu is enabled."),
                                w!("GlassIsland · System tray"),
                                MB_ICONINFORMATION | MB_TOPMOST,
                            );
                        }
                    }
                }
            }
            drop(cached);
            CoUninitialize();
        });
        tx
    })
}

// Explorer removes the taskbar's children from the accessibility tree on SW_HIDE.
// An existing Invoke pattern can still open the native overflow while it is hidden.
pub fn prepare_for_hide() {
    let (done, ready) = mpsc::channel();
    if worker().try_send(Request::Prepare(done)).is_ok() {
        let _ = ready.recv_timeout(Duration::from_millis(500));
    }
}

pub fn open(x: i32, y: i32) {
    let _ = worker().try_send(Request::Open(x, y));
}

unsafe fn find_chevron() -> Option<IUIAutomationInvokePattern> {
    let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
    let automation: IUIAutomation =
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
    let root = automation.ElementFromHandle(taskbar).ok()?;
    let all = automation.CreateTrueCondition().ok()?;
    let items = root.FindAll(TreeScope_Descendants, &all).ok()?;
    let mut fallback: Option<IUIAutomationInvokePattern> = None;
    for i in 0..items.Length().ok()? {
        let Ok(item) = items.GetElement(i) else {
            continue;
        };
        let auto_id = item.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default();
        let cls = item.CurrentClassName().map(|s| s.to_string()).unwrap_or_default();
        // Primary match: Windows 11 XAML SystemTray chevron button
        if auto_id == "SystemTrayIcon" && cls == "SystemTray.NormalButton" {
            if let Ok(pat) = item.GetCurrentPatternAs(UIA_InvokePatternId) {
                return Some(pat);
            }
        }
        // Fallback match across Windows 11 23H2/24H2 & Windows 10 variants
        if fallback.is_none() {
            let name = item.CurrentName().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
            if auto_id == "SystemTrayIcon"
                || auto_id == "NotifyIconOverflowChevron"
                || name.contains("hidden icon")
                || name.contains("biểu tượng ẩn")
            {
                if let Ok(pat) = item.GetCurrentPatternAs(UIA_InvokePatternId) {
                    fallback = Some(pat);
                }
            }
        }
    }
    fallback
}

unsafe fn popup() -> Option<HWND> {
    let hwnd = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
        .or_else(|_| FindWindowW(w!("NotifyIconOverflowWindow"), PCWSTR::null()))
        .ok()?;
    IsWindowVisible(hwnd).as_bool().then_some(hwnd)
}

unsafe fn open_tray(cached: &mut Option<IUIAutomationInvokePattern>, x: i32, y: i32) -> bool {
    let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
    let mut temp_unhid = false;

    if popup().is_none() {
        let mut invoked = cached
            .as_ref()
            .is_some_and(|button| button.Invoke().is_ok());

        if !invoked {
            // If taskbar is hidden (`SW_HIDE`), Explorer strips its UIA children.
            // Briefly show it without activating so UIA can locate & invoke the chevron,
            // then immediately re-hide it once the overflow popup opens.
            if let Some(tb) = taskbar {
                if !IsWindowVisible(tb).as_bool() {
                    let _ = ShowWindow(tb, SW_SHOWNOACTIVATE);
                    temp_unhid = true;
                    for _ in 0..8 {
                        std::thread::sleep(Duration::from_millis(25));
                        *cached = find_chevron();
                        if cached.is_some() {
                            break;
                        }
                    }
                }
            }
            if cached.is_none() {
                *cached = find_chevron();
            }
            invoked = cached
                .as_ref()
                .is_some_and(|button| button.Invoke().is_ok());
        }

        if !invoked {
            if temp_unhid {
                if let Some(tb) = taskbar {
                    let _ = ShowWindow(tb, SW_HIDE);
                }
            }
            return false;
        }
    }

    let mut positioned = false;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(20));
        if let Some(hwnd) = popup() {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() && rect.right > rect.left {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    (x - (rect.right - rect.left) / 2).max(0),
                    (y - (rect.bottom - rect.top)).max(0),
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                );
                positioned = true;
                break;
            }
        }
    }
    if temp_unhid {
        if let Some(tb) = taskbar {
            let _ = ShowWindow(tb, SW_HIDE);
        }
    }
    positioned
}
