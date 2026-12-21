//! Reusable Win32 screen-region selector overlay, clipboard image capture (CF_DIB),
//! and click-through red recording border frame.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

static SNIP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Open a fullscreen translucent crosshair overlay across all monitors and let the user
/// drag-select a rectangle `(x, y, width, height)` in virtual-screen physical pixels.
/// Press `Esc` or right-click to cancel. Returns `None` if cancelled or already open.
pub fn select_screen_region_native() -> Option<(i32, i32, i32, i32)> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetStockObject,
        InvalidateRect, Rectangle, SelectObject, SetBkMode, SetTextColor, TextOutW, NULL_BRUSH,
        PAINTSTRUCT, PS_SOLID, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetSystemMetrics, LoadCursorW, PostQuitMessage, RegisterClassExW, SetCursor,
        SetForegroundWindow, SetLayeredWindowAttributes, ShowWindow, TranslateMessage,
        UnregisterClassW, CS_HREDRAW, CS_VREDRAW, IDC_CROSS, LWA_ALPHA, MSG, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WM_KEYDOWN,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR,
        WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

    if SNIP_ACTIVE.swap(true, Ordering::SeqCst) {
        return None;
    }

    #[derive(Default)]
    struct SnipState {
        origin_x: i32,
        origin_y: i32,
        dragging: bool,
        start_x: i32,
        start_y: i32,
        curr_x: i32,
        curr_y: i32,
        result: Option<(i32, i32, i32, i32)>,
    }

    thread_local! {
        static SNIP_STATE: RefCell<SnipState> = RefCell::new(SnipState::default());
    }

    unsafe extern "system" fn snip_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SETCURSOR => {
                if let Ok(c) = LoadCursorW(None, IDC_CROSS) {
                    SetCursor(c);
                }
                LRESULT(1)
            }
            WM_KEYDOWN => {
                if wparam.0 as u16 == VK_ESCAPE.0 {
                    SNIP_STATE.with(|s| s.borrow_mut().result = None);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                SNIP_STATE.with(|s| s.borrow_mut().result = None);
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                SetCapture(hwnd);
                SNIP_STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.dragging = true;
                    st.start_x = x;
                    st.start_y = y;
                    st.curr_x = x;
                    st.curr_y = y;
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let is_drag = SNIP_STATE.with(|s| s.borrow().dragging);
                if is_drag {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    SNIP_STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        st.curr_x = x;
                        st.curr_y = y;
                    });
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                SNIP_STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    if st.dragging {
                        st.dragging = false;
                        let left = st.start_x.min(x);
                        let top = st.start_y.min(y);
                        let w = (st.start_x - x).abs();
                        let h = (st.start_y - y).abs();
                        if w >= 12 && h >= 12 {
                            st.result = Some((st.origin_x + left, st.origin_y + top, w, h));
                        }
                    }
                });
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let bg = CreateSolidBrush(COLORREF(0x00120E0B));
                FillRect(hdc, &ps.rcPaint, bg);
                let _ = DeleteObject(bg);

                let rect_opt = SNIP_STATE.with(|s| {
                    let st = s.borrow();
                    if st.dragging {
                        Some((
                            st.start_x.min(st.curr_x),
                            st.start_y.min(st.curr_y),
                            st.start_x.max(st.curr_x),
                            st.start_y.max(st.curr_y),
                        ))
                    } else {
                        None
                    }
                });

                if let Some((l, t, r, b)) = rect_opt {
                    if r > l && b > t {
                        let sel_fill = CreateSolidBrush(COLORREF(0x00523A24));
                        let sel_rect = RECT {
                            left: l,
                            top: t,
                            right: r,
                            bottom: b,
                        };
                        FillRect(hdc, &sel_rect, sel_fill);
                        let _ = DeleteObject(sel_fill);

                        let pen = CreatePen(PS_SOLID, 2, COLORREF(0x00F8E8D8));
                        let old_pen = SelectObject(hdc, pen);
                        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                        let _ = Rectangle(hdc, l, t, r, b);
                        SelectObject(hdc, old_brush);
                        SelectObject(hdc, old_pen);
                        let _ = DeleteObject(pen);

                        // Live pixel dimensions label above selection box
                        let dim = format!("{} x {}", r - l, b - t);
                        let dim_w: Vec<u16> = dim.encode_utf16().collect();
                        SetBkMode(hdc, TRANSPARENT);
                        SetTextColor(hdc, COLORREF(0x00FFFFFF));
                        let label_y = if t >= 22 { t - 20 } else { b + 6 };
                        let _ = TextOutW(hdc, l + 2, label_y, &dim_w);
                    }
                }

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    let res = unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            SNIP_ACTIVE.store(false, Ordering::SeqCst);
            return None;
        }

        SNIP_STATE.with(|s| {
            *s.borrow_mut() = SnipState {
                origin_x: vx,
                origin_y: vy,
                ..Default::default()
            };
        });

        let Some(hmodule) = GetModuleHandleW(None).ok() else {
            SNIP_ACTIVE.store(false, Ordering::SeqCst);
            return None;
        };
        let hinstance: HINSTANCE = hmodule.into();
        let class_name: Vec<u16> = "DyiRegionSnipOverlay\0".encode_utf16().collect();

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(snip_wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let hwnd = match CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WS_POPUP | WS_VISIBLE,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            hinstance,
            None,
        ) {
            Ok(h) => h,
            Err(_) => {
                let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);
                SNIP_ACTIVE.store(false, Ordering::SeqCst);
                return None;
            }
        };

        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 96, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);

        SNIP_STATE.with(|s| s.borrow().result)
    };

    SNIP_ACTIVE.store(false, Ordering::SeqCst);
    // Brief pause so Desktop Window Manager removes the translucent overlay before BitBlt/FFmpeg
    if res.is_some() {
        std::thread::sleep(Duration::from_millis(55));
    }
    res
}

/// Capture screen rectangle `(x, y, w, h)` and copy it directly to Windows Clipboard (`CF_DIB`)
/// with zero files saved to disk. Ready for instant Ctrl+V anywhere.
pub fn capture_region_to_clipboard_native(x: i32, y: i32, w: i32, h: i32) -> Result<(i32, i32), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_DIB: u32 = 8;

    if w <= 0 || h <= 0 {
        return Err("Invalid screenshot dimensions".to_string());
    }

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("Failed to acquire screen DC".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp);

        let blt_ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY).is_ok();

        let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
        // Standard bottom-up 32-bit BI_RGB DIB (universal compatibility with Ctrl+V in every app)
        let img_bytes = (w as usize) * (h as usize) * 4;
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: header_size as u32,
                biWidth: w,
                biHeight: h, // positive = standard bottom-up CF_DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: img_bytes as u32,
                ..Default::default()
            },
            ..Default::default()
        };

        let total_size = header_size + img_bytes;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, total_size).map_err(|e| {
            SelectObject(mem_dc, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            format!("Clipboard GlobalAlloc failed: {e}")
        })?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            SelectObject(mem_dc, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return Err("Clipboard GlobalLock failed".to_string());
        }

        // Write DIB pixels directly into clipboard `GlobalAlloc` buffer (saves 33+ MB peak RAM on 4K)
        let lines = if blt_ok {
            GetDIBits(
                mem_dc,
                bmp,
                0,
                h as u32,
                Some(ptr.add(header_size) as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        if lines == 0 {
            let _ = GlobalUnlock(hmem);
            let _ = GlobalFree(hmem);
            return Err("Screen BitBlt failed".to_string());
        }

        std::ptr::copy_nonoverlapping(
            &bi.bmiHeader as *const BITMAPINFOHEADER as *const u8,
            ptr,
            header_size,
        );
        let _ = GlobalUnlock(hmem);

        if OpenClipboard(None).is_err() {
            let _ = GlobalFree(hmem);
            return Err("Failed to open clipboard".to_string());
        }
        let _ = EmptyClipboard();
        let set_res = SetClipboardData(CF_DIB, HANDLE(hmem.0));
        let _ = CloseClipboard();

        if set_res.is_err() {
            let _ = GlobalFree(hmem);
            return Err("Failed to write DIB image to clipboard".to_string());
        }

        Ok((w, h))
    }
}

/// Click-through, topmost 2px red outline frame drawn **outside** `(x, y, w, h)` while recording
/// so the user sees the active capture bounds clearly without interfering with clicks or FFmpeg video.
pub struct RecordingBorderHandle {
    hwnd_raw: Arc<AtomicIsize>,
    closed: Arc<std::sync::atomic::AtomicBool>,
}

impl RecordingBorderHandle {
    pub fn show(x: i32, y: i32, w: i32, h: i32) -> Self {
        let hwnd_raw = Arc::new(AtomicIsize::new(0));
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let slot = hwnd_raw.clone();
        let closed_flag = closed.clone();

        std::thread::Builder::new()
            .name("dyi-rec-border".into())
            .spawn(move || {
                run_recording_border_window(x, y, w, h, slot, closed_flag);
            })
            .ok();

        Self { hwnd_raw, closed }
    }

    pub fn close(&self) {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

        self.closed.store(true, Ordering::SeqCst);
        let raw = self.hwnd_raw.swap(0, Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for RecordingBorderHandle {
    fn drop(&mut self) {
        self.close();
    }
}

fn run_recording_border_window(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    slot: Arc<AtomicIsize>,
    closed: Arc<std::sync::atomic::AtomicBool>,
) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, PostQuitMessage, RegisterClassExW, SetLayeredWindowAttributes, ShowWindow,
        TranslateMessage, UnregisterClassW, CS_HREDRAW, CS_VREDRAW, LWA_COLORKEY, MSG,
        SW_SHOWNOACTIVATE, WM_CLOSE, WM_DESTROY, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    // Pure magenta colorkey (0x00FF00FF) makes the entire interior 100% invisible & click-through
    const COLORKEY_BGR: u32 = 0x00FF_00FF;
    // Crisp Apple/Tailwind red (#EF4444 -> BGR 0x004444EF)
    const BORDER_RED_BGR: u32 = 0x0044_44EF;
    const THICKNESS: i32 = 2;

    unsafe extern "system" fn border_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);

                // Fill entire surface with red border color
                let red_brush = CreateSolidBrush(COLORREF(BORDER_RED_BGR));
                FillRect(hdc, &rc, red_brush);
                let _ = DeleteObject(red_brush);

                // Punch out interior with colorkey so only the outer 2px red frame remains
                let inner = RECT {
                    left: rc.left + THICKNESS,
                    top: rc.top + THICKNESS,
                    right: (rc.right - THICKNESS).max(rc.left + THICKNESS),
                    bottom: (rc.bottom - THICKNESS).max(rc.top + THICKNESS),
                };
                let key_brush = CreateSolidBrush(COLORREF(COLORKEY_BGR));
                FillRect(hdc, &inner, key_brush);
                let _ = DeleteObject(key_brush);

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        if closed.load(Ordering::SeqCst) {
            return;
        }
        let Ok(hmod) = GetModuleHandleW(None) else {
            return;
        };
        let hinstance: HINSTANCE = hmod.into();
        let class_name: Vec<u16> = "DyiRecBorderOverlay\0".encode_utf16().collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(border_wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        // Place frame 2px OUTSIDE capture box so FFmpeg gdigrab never records the red border!
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE,
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            x - THICKNESS,
            y - THICKNESS,
            w + THICKNESS * 2,
            h + THICKNESS * 2,
            None,
            None,
            hinstance,
            None,
        ) else {
            let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);
            return;
        };

        slot.store(hwnd.0 as isize, Ordering::SeqCst);
        if closed.load(Ordering::SeqCst) {
            slot.store(0, Ordering::SeqCst);
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);
            return;
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(COLORKEY_BGR), 0, LWA_COLORKEY);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        slot.store(0, Ordering::SeqCst);
        let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);
    }
}
