use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, GetObjectW, MonitorFromWindow, ReleaseDC,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetClassLongPtrW, GetClassNameW, GetForegroundWindow,
    GetIconInfo, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, LoadIconW, LoadImageW, PostMessageW,
    SendMessageTimeoutW, SetForegroundWindow, SetWindowPos, ShowWindow, GCLP_HICON, GCLP_HICONSM,
    GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HICON, HWND_NOTOPMOST, HWND_TOPMOST, ICONINFO, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, IDI_APPLICATION, IMAGE_ICON, LR_LOADFROMFILE, SMTO_ABORTIFHUNG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CLOSE,
    WM_GETICON, WS_DISABLED, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

use super::{ForegroundAppInfo, TaskbarApp};

#[repr(C)]
struct ShFileInfoW {
    h_icon: HICON,
    i_icon: i32,
    dw_attributes: u32,
    sz_display_name: [u16; 260],
    sz_type_name: [u16; 80],
}

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: HWND,
    h_instance: isize,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: isize,
    lp_template_name: *const u16,
    pv_reserved: *mut core::ffi::c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetFileInfoW(
        psz_path: PCWSTR,
        dw_file_attributes: u32,
        psfi: *mut ShFileInfoW,
        cb_file_info: u32,
        u_flags: u32,
    ) -> usize;
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> BOOL;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *mut std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn SwitchToThisWindow(hwnd: HWND, f_alt_tab: BOOL);
}

const DWMWA_CLOAKED: u32 = 14;
const MAX_ICON_CACHE_ENTRIES: usize = 128;
const MAX_PID_CACHE_ENTRIES: usize = 256;

static LAST_EXTERNAL_FG_HWND: OnceLock<Mutex<isize>> = OnceLock::new();
static ICON_CACHE: OnceLock<Mutex<HashMap<String, Option<SharedPixelBuffer<Rgba8Pixel>>>>> =
    OnceLock::new();
type PidExeCache = HashMap<u32, Option<(String, String)>>;
static PID_EXE_CACHE: OnceLock<Mutex<PidExeCache>> = OnceLock::new();
type FgCacheEntry = (isize, u32, i32, i32, i32, i32, Option<ForegroundAppInfo>);
static LAST_FG_CACHE: OnceLock<Mutex<Option<FgCacheEntry>>> = OnceLock::new();

unsafe fn get_process_exe_info_fast(pid: u32) -> Option<(String, String)> {
    let cache = PID_EXE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(entry) = map.get(&pid) {
            return entry.clone();
        }
    }

    let resolved = (|| {
        let h_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h_proc,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(h_proc);
        if ok.is_ok() && size > 0 {
            let full_path = String::from_utf16_lossy(&buf[..size as usize]);
            let file_name = full_path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(&full_path)
                .to_string();
            Some((full_path, file_name))
        } else {
            None
        }
    })();

    if let Ok(mut map) = cache.lock() {
        if map.len() >= MAX_PID_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(pid, resolved.clone());
    }
    resolved
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    if hicon.0.is_null() {
        return None;
    }
    let mut icon_info = ICONINFO::default();
    if GetIconInfo(hicon, &mut icon_info).is_err() {
        return None;
    }

    let hbm_color = icon_info.hbmColor;
    let hbm_mask = icon_info.hbmMask;
    if hbm_color.0.is_null() {
        if !hbm_mask.0.is_null() {
            let _ = DeleteObject(hbm_mask);
        }
        return None;
    }

    let mut bmp_info = BITMAP::default();
    let got_info = GetObjectW(
        hbm_color,
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bmp_info as *mut _ as *mut core::ffi::c_void),
    );
    let (src_w, src_h) = if got_info > 0 && bmp_info.bmWidth > 0 && bmp_info.bmHeight != 0 {
        (
            bmp_info.bmWidth.clamp(1, 256),
            bmp_info.bmHeight.abs().clamp(1, 256),
        )
    } else {
        (32, 32)
    };

    let hdc = GetDC(HWND::default());
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: src_w,
            biHeight: -src_h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (src_w * src_h * 4) as u32,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (src_w * src_h * 4) as usize];
    let lines = GetDIBits(
        hdc,
        hbm_color,
        0,
        src_h as u32,
        Some(bgra.as_mut_ptr() as *mut std::ffi::c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    // Legacy HICONs store transparency in a separate AND mask. A black
    // pixel can be opaque, so don't use the RGB value as an alpha channel.
    let has_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
    let mask = if !has_alpha && !hbm_mask.0.is_null() {
        let mut mask = vec![0u8; bgra.len()];
        let read = GetDIBits(
            hdc, hbm_mask, 0, src_h as u32, Some(mask.as_mut_ptr().cast()),
            &mut bmi, DIB_RGB_COLORS,
        );
        (read == src_h).then_some(mask)
    } else {
        None
    };
    let _ = ReleaseDC(HWND::default(), hdc);
    let _ = DeleteObject(hbm_color);
    if !hbm_mask.0.is_null() {
        let _ = DeleteObject(hbm_mask);
    }
    if lines != src_h || (!has_alpha && mask.is_none()) {
        return None;
    }
    for (i, px) in bgra.chunks_exact_mut(4).enumerate() {
        px.swap(0, 2);
        if let Some(mask) = &mask {
            px[3] = 255 - mask[4 * i];
        }
    }
    if !bgra.chunks_exact(4).any(|px| px[3] > 0) {
        return None;
    }
    let img = image::RgbaImage::from_raw(src_w as u32, src_h as u32, bgra)?;
    let img = if src_w > 64 || src_h > 64 {
        image::imageops::resize(&img, 48, 48, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        img.as_raw(), img.width(), img.height(),
    ))
}

unsafe fn extract_shell_icon_from_path(path: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    if path.trim().is_empty() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sfi = ShFileInfoW {
        h_icon: HICON::default(),
        i_icon: 0,
        dw_attributes: 0,
        sz_display_name: [0u16; 260],
        sz_type_name: [0u16; 80],
    };
    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_LARGEICON: u32 = 0x0000_0000;
    let res = SHGetFileInfoW(
        PCWSTR(wide.as_ptr()),
        0,
        &mut sfi,
        std::mem::size_of::<ShFileInfoW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON,
    );
    if res != 0 && !sfi.h_icon.0.is_null() {
        let buf = hicon_to_rgba(sfi.h_icon);
        let _ = DestroyIcon(sfi.h_icon);
        buf
    } else {
        None
    }
}

unsafe fn default_system_app_icon() -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let hicon = LoadIconW(None, IDI_APPLICATION).ok()?;
    hicon_to_rgba(hicon)
}

unsafe fn extract_hicon_rgba(hwnd: HWND, exe_path: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let mut icon_handle: usize = 0;

    for icon_type in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_GETICON,
            WPARAM(icon_type as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            15,
            Some(&mut icon_handle),
        );
        if icon_handle != 0 {
            break;
        }
    }
    if icon_handle == 0 {
        icon_handle = GetClassLongPtrW(hwnd, GCLP_HICON);
    }
    if icon_handle == 0 {
        icon_handle = GetClassLongPtrW(hwnd, GCLP_HICONSM);
    }

    if icon_handle != 0 {
        if let Some(buf) = hicon_to_rgba(HICON(icon_handle as *mut _)) {
            return Some(buf);
        }
    }

    // Fallback 1: Windows Shell icon from the .exe file itself
    if let Some(buf) = extract_shell_icon_from_path(exe_path) {
        return Some(buf);
    }

    // Fallback 2: Default Windows system application icon (IDI_APPLICATION)
    default_system_app_icon()
}

fn insert_icon_cache(
    map: &mut HashMap<String, Option<SharedPixelBuffer<Rgba8Pixel>>>,
    key: String,
    val: Option<SharedPixelBuffer<Rgba8Pixel>>,
) {
    if map.len() >= MAX_ICON_CACHE_ENTRIES {
        map.retain(|k, _| !k.starts_with("hwnd-"));
        if map.len() >= MAX_ICON_CACHE_ENTRIES {
            map.clear();
        }
    }
    map.insert(key, val);
}

unsafe fn get_cached_icon(hwnd: HWND, cache_key: &str, exe_path: &str) -> Image {
    // Never let a pinned file's generic icon mask a live window's own icon.
    let key = if !exe_path.is_empty() {
        format!("hwnd-{}:{}", hwnd.0 as isize, exe_path.to_lowercase())
    } else if !cache_key.is_empty() {
        cache_key.to_string()
    } else {
        format!("hwnd-{}", hwnd.0 as isize)
    };

    let cache = ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(entry) = map.get(&key) {
            return entry
                .as_ref()
                .map(|buf| Image::from_rgba8(buf.clone()))
                .unwrap_or_default();
        }
    }

    let extracted = extract_hicon_rgba(hwnd, exe_path);
    if let Ok(mut map) = cache.lock() {
        insert_icon_cache(&mut map, key, extracted.clone());
    }
    extracted.map(Image::from_rgba8).unwrap_or_default()
}

/// Extract Windows system icon for a pinned/closed `.exe` path (with `IDI_APPLICATION` fallback).
pub fn get_icon_for_exe_native(exe_path: &str) -> Image {
    unsafe {
        let key = exe_path.to_lowercase();
        let cache = ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(map) = cache.lock() {
            // Negative-cache `None` too so missing/unreadable icons don't hammer shell I/O every 350ms
            if let Some(entry) = map.get(&key) {
                return entry
                    .as_ref()
                    .map(|buf| Image::from_rgba8(buf.clone()))
                    .unwrap_or_default();
            }
        }

        let extracted =
            extract_shell_icon_from_path(exe_path).or_else(|| default_system_app_icon());
        if let Ok(mut map) = cache.lock() {
            insert_icon_cache(&mut map, key, extracted.clone());
        }
        extracted.map(Image::from_rgba8).unwrap_or_default()
    }
}

/// Load a user-chosen custom icon image (`.png`, `.jpg`, `.webp`, `.ico`, `.bmp`),
/// automatically downscaling to max 96x96 so 4K PNGs never occupy 16-64 MB of uncompressed RAM.
pub fn load_custom_icon_image(path: &str) -> Option<Image> {
    let p = std::path::Path::new(path);
    if !p.is_file() {
        return None;
    }
    if let Ok(dyn_img) = image::open(p) {
        let scaled = if dyn_img.width() > 96 || dyn_img.height() > 96 {
            dyn_img.thumbnail(96, 96)
        } else {
            dyn_img
        };
        let rgba = scaled.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w > 0 && h > 0 && rgba.pixels().any(|pixel| pixel[3] > 0) {
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), w, h);
            return Some(Image::from_rgba8(buf));
        }
    }
    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
        if ext.eq_ignore_ascii_case("ico") {
            unsafe {
                let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                if let Ok(handle) =
                    LoadImageW(None, PCWSTR(wide.as_ptr()), IMAGE_ICON, 48, 48, LR_LOADFROMFILE)
                {
                    let hicon = HICON(handle.0);
                    let img = hicon_to_rgba(hicon).map(Image::from_rgba8);
                    let _ = DestroyIcon(hicon);
                    return img;
                }
            }
        }
    }
    None
}

fn open_file_dialog_native(title: &str, filter_pairs: &[(&str, &str)]) -> Option<String> {
    let mut filter_w: Vec<u16> = Vec::new();
    for (desc, pat) in filter_pairs {
        filter_w.extend(desc.encode_utf16());
        filter_w.push(0);
        filter_w.extend(pat.encode_utf16());
        filter_w.push(0);
    }
    filter_w.push(0);

    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut file_buf = vec![0u16; 1024];

    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: HWND::default(),
        h_instance: 0,
        lpstr_filter: filter_w.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title_w.as_ptr(),
        flags: OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: 0,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };

    unsafe {
        if super::windows::with_file_dialog(|| GetOpenFileNameW(&mut ofn).as_bool()) {
            let end = file_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(file_buf.len());
            let selected = String::from_utf16_lossy(&file_buf[..end]);
            if !selected.is_empty() {
                return Some(selected);
            }
        }
    }
    None
}

pub fn pick_image_file_dialog() -> Option<String> {
    open_file_dialog_native(
        "Choose Custom Icon",
        &[
            ("Icon Images (*.png;*.ico;*.jpg;*.webp)", "*.png;*.ico;*.jpg;*.jpeg;*.webp"),
            ("All Files (*.*)", "*.*"),
        ],
    )
}

pub fn pick_exe_file_dialog() -> Option<String> {
    open_file_dialog_native(
        "Add Application to Dock",
        &[("Applications (*.exe)", "*.exe"), ("All Files (*.*)", "*.*")],
    )
}

struct EnumTaskbarCtx {
    list: Vec<TaskbarApp>,
    fg_hwnd: HWND,
    seen_pids: Vec<u32>,
}

unsafe extern "system" fn enum_taskbar_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    let mut cloaked: u32 = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut _ as *mut std::ffi::c_void,
        std::mem::size_of::<u32>() as u32,
    );
    if hr == 0 && cloaked != 0 {
        return BOOL(1);
    }

    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
    if (style & WS_DISABLED.0) != 0 {
        return BOOL(1);
    }

    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
    if ((ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_NOACTIVATE.0) != 0)
        && !is_app_window
    {
        return BOOL(1);
    }

    if !is_app_window {
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if !owner.0.is_null() {
                return BOOL(1);
            }
        }
    }

    let is_minimized = IsIconic(hwnd).as_bool();
    if !is_minimized {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok()
            && ((rect.right - rect.left) < 60 || (rect.bottom - rect.top) < 40)
        {
            return BOOL(1);
        }
    }

    let mut buffer = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut buffer);
    if len <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buffer[..len as usize])
        .trim()
        .to_string();
    if title.is_empty() {
        return BOOL(1);
    }

    let ignored_titles = [
        "DYI Motion Lab",
        "Glass Dock",
        "Glass Island",
        "Program Manager",
        "Windows Input Experience",
        "Microsoft Text Input Application",
        "Default IME",
        "MSCTFIME UI",
        "Windows Shell Experience Host",
    ];
    if ignored_titles.iter().any(|&ig| title.eq_ignore_ascii_case(ig)) {
        return BOOL(1);
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == std::process::id() || pid == 0 {
        return BOOL(1);
    }

    let (exe_path, proc_name) = get_process_exe_info_fast(pid).unwrap_or_default();
    let lower_proc = proc_name.to_lowercase();
    let ignored_procs = [
        "textinputhost.exe",
        "searchhost.exe",
        "startmenuexperiencehost.exe",
        "shellexperiencehost.exe",
        "applicationframehost.exe",
        "systemsettings.exe",
        "lockapp.exe",
        "widgetservice.exe",
        "widgets.exe",
        "securityhealthsystray.exe",
        "dyi-lab.exe",
        "glass-island.exe",
    ];
    if ignored_procs.iter().any(|&ig| lower_proc == ig) {
        return BOOL(1);
    }

    let app_name = if !proc_name.is_empty() {
        let trimmed = proc_name
            .trim_end_matches(".exe")
            .trim_end_matches(".EXE");
        // Capitalize first letter for cleaner Dock tooltip display
        let mut chars = trimmed.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => title.clone(),
        }
    } else {
        title
            .rsplit(['-', '—', '–'])
            .next()
            .unwrap_or(&title)
            .trim()
            .to_string()
    };

    let ctx = &mut *(lparam.0 as *mut EnumTaskbarCtx);
    ctx.seen_pids.push(pid);

    let is_focused = ctx.fg_hwnd == hwnd;
    if is_focused {
        let fg_lock = LAST_EXTERNAL_FG_HWND.get_or_init(|| Mutex::new(0));
        if let Ok(mut last_fg) = fg_lock.lock() {
            *last_fg = hwnd.0 as isize;
        }
    }

    let is_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
    let icon = get_cached_icon(hwnd, &lower_proc, &exe_path);
    ctx.list.push(TaskbarApp {
        hwnd: hwnd.0 as isize,
        title,
        app_name,
        exe_path,
        icon,
        is_focused,
        is_minimized,
        is_topmost,
    });

    BOOL(1)
}

pub fn list_native_taskbar_windows() -> Vec<TaskbarApp> {
    unsafe {
        let mut ctx = EnumTaskbarCtx {
            list: Vec::new(),
            fg_hwnd: GetForegroundWindow(),
            seen_pids: Vec::new(),
        };
        let lparam = LPARAM(&mut ctx as *mut _ as isize);
        let _ = EnumWindows(Some(enum_taskbar_windows_proc), lparam);

        // Prune exited PIDs so Windows PID reuse can never return stale executable metadata
        if let Some(cache) = PID_EXE_CACHE.get() {
            if let Ok(mut map) = cache.lock() {
                if !map.is_empty() {
                    map.retain(|pid, _| ctx.seen_pids.contains(pid));
                }
            }
        }

        let mut results = ctx.list;
        if !results.iter().any(|w| w.is_focused) {
            let fg_lock = LAST_EXTERNAL_FG_HWND.get_or_init(|| Mutex::new(0));
            if let Ok(last_fg) = fg_lock.lock() {
                if *last_fg != 0 {
                    if let Some(w) = results
                        .iter_mut()
                        .find(|w| w.hwnd == *last_fg && !w.is_minimized)
                    {
                        w.is_focused = true;
                    }
                }
            }
        }

        // Stable order by HWND so icons don't jump around when switching focus
        results.sort_by_key(|w| w.hwnd);
        results
    }
}

pub fn toggle_or_focus_window_native(hwnd_ptr: isize) {
    unsafe {
        let hwnd = HWND(hwnd_ptr as _);
        let is_min = IsIconic(hwnd).as_bool();
        let fg_lock = LAST_EXTERNAL_FG_HWND.get_or_init(|| Mutex::new(0));
        let last_fg = fg_lock.lock().map(|g| *g).unwrap_or(0);

        let should_minimize = !is_min && (GetForegroundWindow() == hwnd || last_fg == hwnd_ptr);
        if should_minimize {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            if let Ok(mut g) = fg_lock.lock() {
                if *g == hwnd_ptr {
                    *g = 0;
                }
            }
        } else {
            if is_min {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            SwitchToThisWindow(hwnd, BOOL(1));
            let _ = SetForegroundWindow(hwnd);
            if let Ok(mut g) = fg_lock.lock() {
                *g = hwnd_ptr;
            }
        }
    }
}

pub fn focus_window_native(hwnd_ptr: isize) {
    unsafe {
        let hwnd = HWND(hwnd_ptr as _);
        let is_min = IsIconic(hwnd).as_bool();
        if is_min {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        SwitchToThisWindow(hwnd, BOOL(1));
        let _ = SetForegroundWindow(hwnd);
        let fg_lock = LAST_EXTERNAL_FG_HWND.get_or_init(|| Mutex::new(0));
        if let Ok(mut g) = fg_lock.lock() {
            *g = hwnd_ptr;
        }
    }
}

pub fn close_window_native(hwnd_ptr: isize) {
    unsafe {
        let hwnd = HWND(hwnd_ptr as _);
        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Force-terminate the process owning `hwnd_ptr` (Windows 11 style End Task).
pub fn end_task_native(hwnd_ptr: isize) {
    unsafe {
        let hwnd = HWND(hwnd_ptr as _);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return;
        }
        if let Ok(h_proc) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h_proc, 1);
            let _ = CloseHandle(h_proc);
        }
    }
}

pub fn toggle_window_topmost_native(hwnd_ptr: isize) -> bool {
    unsafe {
        let hwnd = HWND(hwnd_ptr as _);
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let currently_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
        let next_topmost = !currently_topmost;
        let insert_after = if next_topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            hwnd,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        next_topmost
    }
}

pub fn launch_exe_native(exe_path: &str) {
    if exe_path.trim().is_empty() {
        return;
    }
    let _ = std::process::Command::new(exe_path).spawn();
}

pub fn pick_any_file_dialog() -> Option<String> {
    pick_file_with_filter("All Files (*.*)\0*.*\0\0", "Select File\0")
}

/// Open the modern Windows multi-file picker dialog for video/audio media files.
pub fn pick_media_files_dialog() -> Vec<String> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
        FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
    };

    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Vec<String> {
            let Ok(dialog) =
                CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            else {
                return Vec::new();
            };
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(
                    opts | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST,
                );
            }
            let title: Vec<u16> = "Chọn video hoặc audio (FFmpeg)\0".encode_utf16().collect();
            let _ = dialog.SetTitle(windows::core::PCWSTR(title.as_ptr()));
            if dialog.Show(None).is_err() {
                return Vec::new();
            }
            let Ok(items) = dialog.GetResults() else {
                return Vec::new();
            };
            let count = items.GetCount().unwrap_or(0);
            let mut out = Vec::with_capacity(count as usize);
            for idx in 0..count {
                if let Ok(item) = items.GetItemAt(idx) {
                    if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                        if let Ok(path) = pwstr.to_string() {
                            if !path.is_empty() {
                                out.push(path);
                            }
                        }
                        CoTaskMemFree(Some(pwstr.0 as *const _));
                    }
                }
            }
            out
        })();
        if com_ok {
            CoUninitialize();
        }
        res
    }
}

pub fn pick_torrent_file_dialog() -> Option<String> {
    pick_file_with_filter(
        "Torrent Files (*.torrent)\0*.torrent\0All Files (*.*)\0*.*\0\0",
        "Select .torrent File\0",
    )
}

/// Open the modern Windows folder picker dialog (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
pub fn pick_folder_dialog() -> Option<String> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<String> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                .ok()?;
            let title: Vec<u16> = "Select Download Folder\0".encode_utf16().collect();
            let _ = dialog.SetTitle(windows::core::PCWSTR(title.as_ptr()));
            if dialog.Show(None).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const _));
            path
        })();
        if com_ok {
            CoUninitialize();
        }
        res
    }
}

fn pick_file_with_filter(filter_str: &str, title_str: &str) -> Option<String> {
    let filter: Vec<u16> = filter_str.encode_utf16().collect();
    let title: Vec<u16> = title_str.encode_utf16().collect();
    let mut file_buf = vec![0u16; 512];
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: HWND::default(),
        h_instance: 0,
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: 0x0000_1800, // OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: 0,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = file_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(file_buf.len());
            let s = String::from_utf16_lossy(&file_buf[..end]);
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

pub fn open_file_location_native(exe_path: &str) {
    if exe_path.trim().is_empty() {
        return;
    }
    let _ = std::process::Command::new("explorer")
        .arg(format!("/select,{}", exe_path))
        .spawn();
}

pub fn open_file_default_native(file_path: &str) {
    if file_path.trim().is_empty() {
        return;
    }
    let _ = std::process::Command::new("explorer")
        .arg(file_path)
        .spawn();
}

pub fn get_foreground_app_info() -> Option<ForegroundAppInfo> {
    const MONITORINFOF_PRIMARY: u32 = 1;
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }

        let mut win_rect = RECT::default();
        let has_rect = GetWindowRect(hwnd, &mut win_rect).is_ok();
        let (rl, rt, rr, rb) = if has_rect {
            (win_rect.left, win_rect.top, win_rect.right, win_rect.bottom)
        } else {
            (0, 0, 0, 0)
        };

        let is_d3d_fullscreen = SHQueryUserNotificationState()
            .map(|st| st == QUNS_RUNNING_D3D_FULL_SCREEN)
            .unwrap_or(false);

        // Fast-path: when foreground HWND + PID + window rect haven't changed since last tick,
        // skip `GetClassNameW` + `OpenProcess` + `GetMonitorInfoW` syscalls completely.
        let fg_cache = LAST_FG_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = fg_cache.lock() {
            if let Some((ch, cp, cl, ct, cr, cb, ref cached)) = *guard {
                if ch == hwnd.0 as isize && cp == pid && cl == rl && ct == rt && cr == rr && cb == rb
                {
                    if let Some(ref info) = cached {
                        if info.is_d3d_fullscreen == is_d3d_fullscreen {
                            return Some(info.clone());
                        }
                    } else {
                        return None;
                    }
                }
            }
        }

        // Ignore Windows desktop & shell tray classes
        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let cls = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                if let Ok(mut guard) = fg_cache.lock() {
                    *guard = Some((hwnd.0 as isize, pid, rl, rt, rr, rb, None));
                }
                return None;
            }
        }

        // Resolve executable path (uses bounded PID cache)
        let Some((exe_path, process_name)) = get_process_exe_info_fast(pid) else {
            if let Ok(mut guard) = fg_cache.lock() {
                *guard = Some((hwnd.0 as isize, pid, rl, rt, rr, rb, None));
            }
            return None;
        };

        if process_name.is_empty() {
            if let Ok(mut guard) = fg_cache.lock() {
                *guard = Some((hwnd.0 as isize, pid, rl, rt, rr, rb, None));
            }
            return None;
        }

        // Check if foreground window covers the entire primary monitor
        let mut is_fullscreen = false;
        let mut is_maximized = false;
        if has_rect {
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mon_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mon_info).as_bool()
                && (mon_info.dwFlags & MONITORINFOF_PRIMARY) != 0
            {
                is_maximized = windows::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd).as_bool();
                let mr = mon_info.rcMonitor;
                let w = win_rect.right - win_rect.left;
                let h = win_rect.bottom - win_rect.top;
                let mw = mr.right - mr.left;
                let mh = mr.bottom - mr.top;
                if w >= mw && h >= mh && win_rect.left <= mr.left + 2 && win_rect.top <= mr.top + 2
                {
                    is_fullscreen = !is_maximized;
                }
            }
        }

        let info = Some(ForegroundAppInfo {
            process_name,
            exe_path,
            is_fullscreen,
            is_maximized,
            is_d3d_fullscreen,
        });
        if let Ok(mut guard) = fg_cache.lock() {
            *guard = Some((hwnd.0 as isize, pid, rl, rt, rr, rb, info.clone()));
        }
        info
    }
}
