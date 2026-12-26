mod cache;
#[cfg(windows)]
mod cooldown;
#[cfg(windows)]
mod live;
#[cfg(windows)]
mod offline;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod tokenizer;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetLang {
    Vi = 0,
    En = 1,
    Ja = 2,
    Zh = 3,
}

impl TargetLang {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::En,
            2 => Self::Ja,
            3 => Self::Zh,
            _ => Self::Vi,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Vi => "vi",
            Self::En => "en",
            Self::Ja => "ja",
            Self::Zh => "zh-CN",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vi => "VI",
            Self::En => "EN",
            Self::Ja => "JA",
            Self::Zh => "ZH",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Vi => "Tiếng Việt",
            Self::En => "English",
            Self::Ja => "日本語",
            Self::Zh => "中文",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Vi => Self::En,
            Self::En => Self::Ja,
            Self::Ja => Self::Zh,
            Self::Zh => Self::Vi,
        }
    }
}

#[derive(Debug, Clone)]
pub enum OcrCommand {
    ScanRegion,
    StopRegion,
    ToggleOverlayHidden,
    SetTargetLang(TargetLang),
    SetOfflineMode(bool),
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrSnapshot {
    pub is_busy: bool,
    pub live: bool,
    pub paused: bool,
    pub overlay_hidden: bool,
    pub offline_mode: bool,
    pub engine_label: String,
    pub status_text: String,
    pub has_error: bool,
    pub error_title: String,
    pub error_detail: String,
    pub original_text: String,
    pub translated_text: String,
    pub target_lang: TargetLang,
    pub region_w: i32,
    pub region_h: i32,
    pub latency_ms: u32,
    pub block_count: u32,
    pub result_version: u64,
}

impl Default for OcrSnapshot {
    fn default() -> Self {
        Self {
            is_busy: false,
            live: false,
            paused: false,
            overlay_hidden: false,
            offline_mode: false,
            engine_label: "Google".to_string(),
            status_text: "Nhấn Alt + T để quét vùng và dịch realtime".to_string(),
            has_error: false,
            error_title: String::new(),
            error_detail: String::new(),
            original_text: String::new(),
            translated_text: String::new(),
            target_lang: TargetLang::Vi,
            region_w: 0,
            region_h: 0,
            latency_ms: 0,
            block_count: 0,
            result_version: 0,
        }
    }
}

static SHARED_CACHE: OnceLock<Mutex<cache::TranslationCache>> = OnceLock::new();
#[cfg(windows)]
static OFFLINE_ENGINE: OnceLock<Mutex<offline::OfflineTranslator>> = OnceLock::new();

fn shared_cache() -> &'static Mutex<cache::TranslationCache> {
    SHARED_CACHE.get_or_init(|| Mutex::new(cache::TranslationCache::new(1000)))
}

#[cfg(windows)]
fn offline_engine() -> &'static Mutex<offline::OfflineTranslator> {
    OFFLINE_ENGINE.get_or_init(|| Mutex::new(offline::OfflineTranslator::default()))
}

pub(super) fn current_engine_label(offline_mode: bool) -> &'static str {
    if !offline_mode {
        return "Google";
    }
    #[cfg(windows)]
    {
        if let Ok(eng) = offline_engine().lock() {
            return eng.backend_label();
        }
    }
    "Offline"
}

pub(super) fn translate_dispatch(
    text: &str,
    lang: TargetLang,
    offline_mode: bool,
) -> Result<(String, &'static str), String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok((String::new(), current_engine_label(offline_mode)));
    }
    #[cfg(windows)]
    if looks_like_key(trimmed) {
        return Err("API key detected · Translation skipped".into());
    }
    if let Ok(mut c) = shared_cache().lock() {
        if let Some(hit) = c.get(lang, offline_mode, trimmed) {
            return Ok((hit, current_engine_label(offline_mode)));
        }
    }

    let result = if offline_mode {
        #[cfg(windows)]
        {
            let mut eng = offline_engine()
                .lock()
                .map_err(|_| "Offline engine lock poisoned".to_string())?;
            let translated = eng.translate(trimmed, lang)?;
            let label = eng.backend_label();
            Ok((translated, label))
        }
        #[cfg(not(windows))]
        {
            Err("Offline ONNX translation is only supported on Windows".to_string())
        }
    } else {
        match translate_text_native(trimmed, lang.code()) {
            Ok(tr) => Ok((tr, "Google")),
            Err(online_err) => {
                #[cfg(windows)]
                {
                    if offline::find_model_dir(lang).is_some() {
                        if let Ok(mut eng) = offline_engine().lock() {
                            if let Ok(translated) = eng.translate(trimmed, lang) {
                                return Ok((translated, "Offline · CPU (Auto)"));
                            }
                        }
                    }
                }
                Err(online_err)
            }
        }
    };

    if let Ok((ref tr, _)) = result {
        if let Ok(mut c) = shared_cache().lock() {
            c.insert(lang, offline_mode, trimmed.to_string(), tr.clone());
        }
    }
    result
}

pub struct OcrController {
    latest: Arc<Mutex<OcrSnapshot>>,
    revision: Arc<AtomicU64>,
    tx: Sender<OcrCommand>,
}

impl OcrController {
    pub fn start(initial_offline: bool) -> Self {
        let mut init_snap = OcrSnapshot::default();
        init_snap.offline_mode = initial_offline;
        init_snap.engine_label = current_engine_label(initial_offline).to_string();

        let latest = Arc::new(Mutex::new(init_snap));
        let revision = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::channel::<OcrCommand>();
        let shared = latest.clone();
        let rev = revision.clone();

        std::thread::Builder::new()
            .name("dyi-ocr".into())
            .spawn(move || {
                run_ocr_worker(shared, rev, rx, initial_offline);
            })
            .ok();

        Self {
            latest,
            revision,
            tx,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> OcrSnapshot {
        self.latest.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: OcrCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(OcrCommand::Shutdown);
    }

    pub fn copy_to_clipboard(&self, text: &str) {
        if !text.is_empty() {
            write_clipboard_text(text);
        }
    }
}

fn percent_encode_utf8(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Parse Google Translate `translate_a/single` JSON array:
/// `[[["translated chunk","orig chunk",null,null,10],["second","...",...]],null,"en",...]`
fn parse_gtx_json(body: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut i = 0;
    let n = bytes.len();

    let skip_ws = |idx: &mut usize| {
        while *idx < n && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };

    let parse_json_string = |idx: &mut usize| -> Option<String> {
        skip_ws(idx);
        if *idx >= n || bytes[*idx] != b'"' {
            return None;
        }
        *idx += 1;
        let mut s = String::new();
        while *idx < n {
            let b = bytes[*idx];
            *idx += 1;
            if b == b'"' {
                return Some(s);
            }
            if b == b'\\' && *idx < n {
                let esc = bytes[*idx];
                *idx += 1;
                match esc {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' if *idx + 4 <= n => {
                        if let Ok(hex_str) = std::str::from_utf8(&bytes[*idx..*idx + 4]) {
                            if let Ok(code) = u16::from_str_radix(hex_str, 16) {
                                *idx += 4;
                                // Handle UTF-16 surrogate pairs
                                if (0xD800..=0xDBFF).contains(&code)
                                    && *idx + 6 <= n
                                    && bytes[*idx] == b'\\'
                                    && bytes[*idx + 1] == b'u'
                                {
                                    if let Ok(low_hex) =
                                        std::str::from_utf8(&bytes[*idx + 2..*idx + 6])
                                    {
                                        if let Ok(low) = u16::from_str_radix(low_hex, 16) {
                                            *idx += 6;
                                            if let Some(ch) = std::char::decode_utf16([code, low])
                                                .next()
                                                .and_then(|r| r.ok())
                                            {
                                                s.push(ch);
                                                continue;
                                            }
                                        }
                                    }
                                }
                                if let Some(ch) = char::from_u32(code as u32) {
                                    s.push(ch);
                                }
                            }
                        }
                    }
                    other => s.push(other as char),
                }
            } else {
                // Collect contiguous UTF-8 bytes
                let start = *idx - 1;
                while *idx < n && bytes[*idx] != b'"' && bytes[*idx] != b'\\' {
                    *idx += 1;
                }
                if let Ok(chunk) = std::str::from_utf8(&bytes[start..*idx]) {
                    s.push_str(chunk);
                }
            }
        }
        None
    };

    // Expect outer `[` then inner `[`
    skip_ws(&mut i);
    if i >= n || bytes[i] != b'[' {
        return None;
    }
    i += 1;
    skip_ws(&mut i);
    if i >= n || bytes[i] != b'[' {
        return None;
    }
    i += 1;

    let mut result = String::new();
    loop {
        skip_ws(&mut i);
        if i >= n || bytes[i] == b']' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] != b'[' {
            break;
        }
        i += 1; // enter segment `[`
        if let Some(piece) = parse_json_string(&mut i) {
            result.push_str(&piece);
        }
        // Skip to the matching closing `]` of this segment
        let mut depth = 1usize;
        let mut in_str = false;
        while i < n && depth > 0 {
            let b = bytes[i];
            i += 1;
            if in_str {
                if b == b'\\' {
                    i += 1;
                } else if b == b'"' {
                    in_str = false;
                }
            } else {
                match b {
                    b'"' => in_str = true,
                    b'[' => depth += 1,
                    b']' => depth -= 1,
                    _ => {}
                }
            }
        }
    }

    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

fn run_ocr_worker(
    shared: Arc<Mutex<OcrSnapshot>>,
    rev: Arc<AtomicU64>,
    rx: Receiver<OcrCommand>,
    initial_offline: bool,
) {
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }

    let mut target_lang = TargetLang::Vi;
    let mut offline_mode = initial_offline;
    let mut version: u64 = 0;

    #[cfg(windows)]
    let mut session: Option<live::Session> = None;
    loop {
        #[cfg(windows)]
        let cmd = if let Some(active) = session.as_mut() {
            match rx.recv_timeout(std::time::Duration::from_millis(25)) {
                Ok(cmd) => cmd,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    match active.tick(target_lang, offline_mode) {
                        Ok(None) => continue,
                        Ok(Some(update)) => {
                            if let Ok(mut g) = shared.lock() {
                                g.engine_label = current_engine_label(offline_mode).to_string();
                                live::publish(&mut g, update);
                            }
                        }
                        Err(error) => {
                            session = None;
                            if let Ok(mut g) = shared.lock() {
                                g.is_busy = false;
                                g.live = false;
                                g.paused = false;
                                g.overlay_hidden = false;
                                g.region_w = 0;
                                g.region_h = 0;
                                g.has_error = true;
                                g.error_title = "Vùng dịch đã dừng".into();
                                g.error_detail = error.clone();
                                g.status_text = error;
                                version = version.wrapping_add(1);
                                g.result_version = version;
                            }
                        }
                    }
                    rev.fetch_add(1, Ordering::Release);
                    continue;
                }
            }
        } else if let Ok(cmd) = rx.recv() { cmd } else { break };
        #[cfg(not(windows))]
        let Ok(cmd) = rx.recv() else {break};
        match cmd {
            OcrCommand::Shutdown => {
                session.take();
                break;
            }
            OcrCommand::StopRegion => {
                #[cfg(windows)]
                {
                    session.take();
                }
                if let Ok(mut g) = shared.lock() {
                    g.is_busy = false;
                    g.live = false;
                    g.paused = false;
                    g.overlay_hidden = false;
                    g.has_error = false;
                    g.error_title.clear();
                    g.error_detail.clear();
                    g.region_w = 0;
                    g.region_h = 0;
                    g.block_count = 0;
                    g.status_text = "Đã tắt vùng dịch · Nhấn Alt + T để quét lại".into();
                }
                rev.fetch_add(1, Ordering::Release);
            }
            OcrCommand::ToggleOverlayHidden => {
                #[cfg(windows)]
                if let Some(active) = session.as_mut() {
                    if let Ok(mut g) = shared.lock() {
                        g.overlay_hidden = !g.overlay_hidden;
                        active.set_overlay_hidden(g.overlay_hidden);
                        g.status_text = if g.overlay_hidden {
                            "Đang ẩn chữ đè · Vẫn theo dõi ngầm".into()
                        } else {
                            format!("Đang dịch · AUTO → {}", target_lang.label())
                        };
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
            }
            OcrCommand::ScanRegion => {
                #[cfg(windows)]
                {
                    // Stop any previous region cleanly before selecting a new one.
                    session.take();
                    if let Ok(mut g) = shared.lock() {
                        g.is_busy = true;
                        g.live = false;
                        g.paused = false;
                        g.overlay_hidden = false;
                        g.has_error = false;
                        g.error_title.clear();
                        g.error_detail.clear();
                        g.status_text = "Kéo chọn vùng màn hình cần dịch (Esc để hủy)...".into();
                    }
                    rev.fetch_add(1, Ordering::Release);
                    let result = select_screen_region_native()
                        .ok_or_else(|| "Đã hủy chọn vùng".to_string())
                        .and_then(|region| {
                            std::thread::sleep(std::time::Duration::from_millis(55));
                            live::Session::start(region)
                        });
                    if let Ok(mut g) = shared.lock() {
                        match result {
                            Ok(active) => {
                                let (_, _, rw, rh) = active.region();
                                session = Some(active);
                                g.is_busy = true;
                                g.live = true;
                                g.paused = false;
                                g.overlay_hidden = false;
                                g.has_error = false;
                                g.region_w = rw;
                                g.region_h = rh;
                                g.original_text.clear();
                                g.translated_text.clear();
                                g.block_count = 0;
                                g.status_text = "Đang nhận diện chữ (OCR)...".into();
                            }
                            Err(error) => {
                                g.is_busy = false;
                                g.live = false;
                                g.region_w = 0;
                                g.region_h = 0;
                                if error != "Đã hủy chọn vùng" {
                                    g.has_error = true;
                                    g.error_title = "Không thể khởi tạo vùng dịch".into();
                                    g.error_detail = error.clone();
                                    version = version.wrapping_add(1);
                                    g.result_version = version;
                                }
                                g.status_text = error;
                            }
                        }
                    }
                    rev.fetch_add(1, Ordering::Release);
                }
            }
            OcrCommand::SetOfflineMode(enabled) => {
                if offline_mode == enabled {
                    continue;
                }
                offline_mode = enabled;
                let engine_lbl = current_engine_label(offline_mode).to_string();
                #[cfg(windows)]
                if let Some(active) = session.as_mut() {
                    active.reset_language();
                    if let Ok(mut g) = shared.lock() {
                        g.offline_mode = offline_mode;
                        g.engine_label = engine_lbl;
                        g.has_error = false;
                        g.error_title.clear();
                        g.error_detail.clear();
                        g.is_busy = true;
                        g.status_text = format!(
                            "Đã chuyển sang {} · Đang dịch lại...",
                            if offline_mode { "Offline ONNX" } else { "Google Online" }
                        );
                    }
                    rev.fetch_add(1, Ordering::Release);
                    continue;
                }
                if let Ok(mut g) = shared.lock() {
                    g.offline_mode = offline_mode;
                    g.engine_label = engine_lbl;
                    g.has_error = false;
                    g.status_text = if offline_mode {
                        "Chế độ Offline ONNX sẵn sàng".to_string()
                    } else {
                        "Chế độ Google Translate trực tuyến".to_string()
                    };
                }
                rev.fetch_add(1, Ordering::Release);
            }
            OcrCommand::SetTargetLang(lang) => {
                #[cfg(windows)]
                if let Some(active) = session.as_mut() {
                    if target_lang != lang {
                        target_lang = lang;
                        active.reset_language();
                        if let Ok(mut g) = shared.lock() {
                            g.target_lang = lang;
                            g.has_error = false;
                            g.error_title.clear();
                            g.error_detail.clear();
                            g.is_busy = true;
                            g.status_text = format!("Đang dịch lại → {}...", lang.display_name());
                        }
                        rev.fetch_add(1, Ordering::Release);
                    }
                    continue;
                }
                target_lang = lang;
                if let Ok(mut g) = shared.lock() {
                    g.target_lang = lang;
                }
                rev.fetch_add(1, Ordering::Release);
            }
        }
    }

    #[cfg(windows)]
    unsafe {
        windows::Win32::System::Com::CoUninitialize();
    }
}

#[cfg(windows)]
fn select_screen_region_native() -> Option<(i32, i32, i32, i32)> {
    use std::cell::RefCell;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, Rectangle,
        SelectObject, GetStockObject, NULL_BRUSH, PAINTSTRUCT, PS_SOLID,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetSystemMetrics, LoadCursorW, PostQuitMessage, RegisterClassExW, SetCursor,
        SetLayeredWindowAttributes, ShowWindow, TranslateMessage, UnregisterClassW, CS_HREDRAW,
        CS_VREDRAW, IDC_CROSS, LWA_ALPHA, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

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
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, None, false);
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
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, None, false);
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
                        let sel_fill = CreateSolidBrush(COLORREF(0x004A3828));
                        let sel_rect = RECT {
                            left: l,
                            top: t,
                            right: r,
                            bottom: b,
                        };
                        FillRect(hdc, &sel_rect, sel_fill);
                        let _ = DeleteObject(sel_fill);

                        let pen = CreatePen(PS_SOLID, 2, COLORREF(0x00FFFFFF));
                        let old_pen = SelectObject(hdc, pen);
                        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                        let _ = Rectangle(hdc, l, t, r, b);
                        SelectObject(hdc, old_brush);
                        SelectObject(hdc, old_pen);
                        let _ = DeleteObject(pen);
                    }
                }

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            return None;
        }

        SNIP_STATE.with(|s| {
            *s.borrow_mut() = SnipState {
                origin_x: vx,
                origin_y: vy,
                ..Default::default()
            };
        });

        let hinstance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class_name: Vec<u16> = "DyiOcrSnipOverlay\0".encode_utf16().collect();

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

        let Ok(hwnd) = CreateWindowExW(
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
        ) else {
            let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);
            return None;
        };

        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 96, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinstance);

        SNIP_STATE.with(|s| s.borrow().result)
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq)]
pub(super) struct OcrBlock {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub font_height: i32,
    pub bg_rgb: (u8, u8, u8),
}

#[cfg(windows)]
struct RawOcrLine {
    text: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[cfg(windows)]
fn merge_ocr_lines(mut lines: Vec<RawOcrLine>) -> Vec<OcrBlock> {
    if lines.is_empty() {
        return Vec::new();
    }
    lines.sort_by(|a, b| a.y.cmp(&b.y).then(a.x.cmp(&b.x)));

    struct Acc {
        text: String,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        height_sum: i32,
        line_count: i32,
    }

    let mut groups: Vec<Acc> = Vec::new();
    for line in lines {
        let l_left = line.x;
        let l_top = line.y;
        let l_right = line.x + line.width;
        let l_bottom = line.y + line.height;
        let l_h = line.height.max(8);

        let mut merged = false;
        for g in groups.iter_mut().rev() {
            let avg_h = (g.height_sum / g.line_count).max(8);
            let min_h = avg_h.min(l_h) as f32;
            let max_h = avg_h.max(l_h) as f32;
            if min_h / max_h < 0.65 {
                continue;
            }
            let v_gap = l_top - g.bottom;
            let max_v_gap = ((avg_h as f32) * 0.85).round().max(8.0) as i32;
            if v_gap < -(avg_h / 2) || v_gap > max_v_gap {
                continue;
            }
            let h_tol = (avg_h * 2).max(24);
            let h_overlap = l_left <= g.right + h_tol && l_right >= g.left - h_tol;
            if !h_overlap {
                continue;
            }

            if !g.text.is_empty() {
                g.text.push(' ');
            }
            g.text.push_str(line.text.trim());
            g.left = g.left.min(l_left);
            g.top = g.top.min(l_top);
            g.right = g.right.max(l_right);
            g.bottom = g.bottom.max(l_bottom);
            g.height_sum += l_h;
            g.line_count += 1;
            merged = true;
            break;
        }

        if !merged {
            groups.push(Acc {
                text: line.text.trim().to_string(),
                left: l_left,
                top: l_top,
                right: l_right,
                bottom: l_bottom,
                height_sum: l_h,
                line_count: 1,
            });
        }
    }

    groups
        .into_iter()
        .filter(|g| !g.text.is_empty())
        .map(|g| OcrBlock {
            text: g.text,
            x: g.left,
            y: g.top,
            width: (g.right - g.left).max(1),
            height: (g.bottom - g.top).max(1),
            font_height: (g.height_sum / g.line_count).clamp(10, 48),
            bg_rgb: (16, 20, 26),
        })
        .collect()
}

#[cfg(windows)]
fn sample_block_bg(bgra: &[u8], img_w: i32, img_h: i32, x: i32, y: i32, w: i32, h: i32) -> (u8, u8, u8) {
    if img_w <= 0 || img_h <= 0 || bgra.len() < (img_w as usize) * (img_h as usize) * 4 {
        return (16, 20, 26);
    }
    let mut rs = Vec::with_capacity(64);
    let mut gs = Vec::with_capacity(64);
    let mut bs = Vec::with_capacity(64);

    let mut push_px = |px: i32, py: i32| {
        let cx = px.clamp(0, img_w - 1) as usize;
        let cy = py.clamp(0, img_h - 1) as usize;
        let idx = (cy * (img_w as usize) + cx) * 4;
        if idx + 2 < bgra.len() {
            bs.push(bgra[idx]);
            gs.push(bgra[idx + 1]);
            rs.push(bgra[idx + 2]);
        }
    };

    let pad = 3;
    let x0 = (x - pad).clamp(0, img_w - 1);
    let x1 = (x + w + pad).clamp(0, img_w - 1);
    let y0 = (y - pad).clamp(0, img_h - 1);
    let y1 = (y + h + pad).clamp(0, img_h - 1);

    let step_x = ((x1 - x0) / 16).max(1);
    let mut cx = x0;
    while cx <= x1 {
        push_px(cx, y0);
        push_px(cx, y1);
        cx += step_x;
    }
    let step_y = ((y1 - y0) / 8).max(1);
    let mut cy = y0;
    while cy <= y1 {
        push_px(x0, cy);
        push_px(x1, cy);
        cy += step_y;
    }

    if rs.is_empty() {
        return (16, 20, 26);
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    let mut rgb = (rs[mid], gs[mid], bs[mid]);
    // Avoid colliding with the overlay's transparent colorkey (255, 0, 255).
    if rgb == (255, 0, 255) {
        rgb.2 = 254;
    }
    rgb
}

#[cfg(windows)]
pub(super) fn capture_and_ocr_blocks_native(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<OcrBlock>, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    if w <= 0 || h <= 0 {
        return Err("Invalid capture region".to_string());
    }

    let bgra: Vec<u8> = unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("Failed to access screen DC".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp);

        let blt_ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY).is_ok();

        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        SelectObject(mem_dc, old);
        let copied = blt_ok
            && GetDIBits(
                mem_dc,
                bmp,
                0,
                h as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            ) == h;
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if !copied {
            return Err("Screen capture failed".to_string());
        }
        buf
    };

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(64) as i32;
    let (scale, ocr_w, ocr_h, ocr_bytes) = if w > max_dim || h > max_dim {
        let scale = (max_dim as f64 / w.max(h) as f64).min(1.0);
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, bgra.clone()) {
            let resized =
                image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
            (scale, nw as i32, nh as i32, resized.into_raw())
        } else {
            return Err("OCR image resize failed".to_string());
        }
    } else {
        (1.0, w, h, bgra.clone())
    };

    let writer = DataWriter::new().map_err(|_| "DataWriter init failed".to_string())?;
    let write_res = writer.WriteBytes(&ocr_bytes);
    drop(ocr_bytes);
    write_res.map_err(|_| "Failed to buffer image bytes".to_string())?;
    let ibuf = writer
        .DetachBuffer()
        .map_err(|_| "Failed to detach OCR buffer".to_string())?;
    let _ = writer.Close();
    drop(writer);

    let sw_bmp =
        SoftwareBitmap::CreateCopyFromBuffer(&ibuf, BitmapPixelFormat::Bgra8, ocr_w, ocr_h)
            .map_err(|_| "SoftwareBitmap creation failed".to_string())?;
    drop(ibuf);

    thread_local! {
        static ENGINE: std::cell::OnceCell<OcrEngine> = const { std::cell::OnceCell::new() };
    }
    let engine = ENGINE.with(|slot| {
        if let Some(engine) = slot.get() {
            return Ok(engine.clone());
        }
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|_| "Windows OCR language pack not available".to_string())?;
        let _ = slot.set(engine.clone());
        Ok::<_, String>(engine)
    })?;

    let ocr_res = engine
        .RecognizeAsync(&sw_bmp)
        .map_err(|_| "OCR recognize start failed".to_string())
        .and_then(|op| op.get().map_err(|_| "OCR recognize failed".to_string()));
    let _ = sw_bmp.Close();
    drop(sw_bmp);

    let result = ocr_res?;
    let inv_scale = if scale > 0.0 { 1.0 / scale } else { 1.0 };
    let mut raw_lines = Vec::new();
    if let Ok(lines) = result.Lines() {
        for line in lines {
            let text = line
                .Text()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            if let Ok(words) = line.Words() {
                for word in words {
                    if let Ok(r) = word.BoundingRect() {
                        min_x = min_x.min(r.X as f64);
                        min_y = min_y.min(r.Y as f64);
                        max_x = max_x.max((r.X + r.Width) as f64);
                        max_y = max_y.max((r.Y + r.Height) as f64);
                    }
                }
            }
            if !min_x.is_finite() || !max_x.is_finite() {
                continue;
            }
            let lx = (min_x * inv_scale).floor() as i32;
            let ly = (min_y * inv_scale).floor() as i32;
            let lw = ((max_x - min_x) * inv_scale).ceil().max(1.0) as i32;
            let lh = ((max_y - min_y) * inv_scale).ceil().max(8.0) as i32;
            raw_lines.push(RawOcrLine {
                text: trimmed.to_string(),
                x: lx.clamp(0, w - 1),
                y: ly.clamp(0, h - 1),
                width: lw.min(w),
                height: lh.min(h),
            });
        }
    }

    let mut blocks = merge_ocr_lines(raw_lines);
    for blk in &mut blocks {
        blk.bg_rgb = sample_block_bg(&bgra, w, h, blk.x, blk.y, blk.width, blk.height);
    }
    Ok(blocks)
}

#[cfg(windows)]
#[allow(dead_code)]
fn capture_and_ocr_native(x: i32, y: i32, w: i32, h: i32) -> Result<String, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    if w <= 0 || h <= 0 {
        return Err("Invalid capture region".to_string());
    }

    let bgra: Vec<u8> = unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("Failed to access screen DC".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp);

        let blt_ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY).is_ok();

        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        SelectObject(mem_dc, old);
        let copied = blt_ok && GetDIBits(
                mem_dc,
                bmp,
                0,
                h as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            ) == h;
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if !copied {
            return Err("Screen capture failed".to_string());
        }
        buf
    };

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(64) as i32;
    let (ocr_w, ocr_h, bgra) = if w > max_dim || h > max_dim {
        let scale = (max_dim as f64 / w.max(h) as f64).min(1.0);
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, bgra) {
            let resized =
                image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
            (nw as i32, nh as i32, resized.into_raw())
        } else {
            return Err("OCR image resize failed".to_string());
        }
    } else {
        (w, h, bgra)
    };

    // Drop each intermediate buffer immediately to avoid 3x peak bitmap RAM on 4K snips
    let writer = DataWriter::new().map_err(|_| "DataWriter init failed".to_string())?;
    let write_res = writer.WriteBytes(&bgra);
    drop(bgra);
    write_res.map_err(|_| "Failed to buffer image bytes".to_string())?;
    let ibuf = writer
        .DetachBuffer()
        .map_err(|_| "Failed to detach OCR buffer".to_string())?;
    let _ = writer.Close();
    drop(writer);

    let sw_bmp =
        SoftwareBitmap::CreateCopyFromBuffer(&ibuf, BitmapPixelFormat::Bgra8, ocr_w, ocr_h)
            .map_err(|_| "SoftwareBitmap creation failed".to_string())?;
    drop(ibuf);

    thread_local! {
        static ENGINE: std::cell::OnceCell<OcrEngine> = const { std::cell::OnceCell::new() };
    }
    let engine = ENGINE.with(|slot| {
        if let Some(engine) = slot.get() { return Ok(engine.clone()); }
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|_| "Windows OCR language pack not available".to_string())?;
        let _ = slot.set(engine.clone());
        Ok::<_,String>(engine)
    })?;

    let ocr_res = engine
        .RecognizeAsync(&sw_bmp)
        .map_err(|_| "OCR recognize start failed".to_string())
        .and_then(|op| op.get().map_err(|_| "OCR recognize failed".to_string()));
    let _ = sw_bmp.Close();
    drop(sw_bmp);

    let result = ocr_res?;
    let text = result
        .Text()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    Ok(text)
}

#[cfg(windows)]
fn looks_like_key(text:&str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c=='_' || c=='-'))
        .any(|s|s.starts_with("AIza") && s.len() >= 20)
}

#[cfg(windows)]
#[allow(dead_code)]
pub(super) fn web_translation_url(text: &str, lang: TargetLang) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || looks_like_key(text) { return None; }
    let clipped: String = text.chars().take(1500).collect();
    Some(format!("https://translate.google.com/?sl=auto&tl={}&text={}&op=translate",
        lang.code(), percent_encode_utf8(&clipped)))
}

#[cfg(windows)]
const RATE_LIMIT: &str = "Google Translate (429)";

#[cfg(windows)]
static GTX_SKIP_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

fn parse_json_string_at(bytes: &[u8], idx: &mut usize) -> Option<String> {
    let n = bytes.len();
    while *idx < n && bytes[*idx].is_ascii_whitespace() {
        *idx += 1;
    }
    if *idx >= n || bytes[*idx] != b'"' {
        return None;
    }
    *idx += 1;
    let mut s = String::new();
    while *idx < n {
        let b = bytes[*idx];
        *idx += 1;
        if b == b'"' {
            return Some(s);
        }
        if b == b'\\' && *idx < n {
            let esc = bytes[*idx];
            *idx += 1;
            match esc {
                b'"' => s.push('"'),
                b'\\' => s.push('\\'),
                b'/' => s.push('/'),
                b'n' => s.push('\n'),
                b'r' => s.push('\r'),
                b't' => s.push('\t'),
                b'u' if *idx + 4 <= n => {
                    if let Ok(hex_str) = std::str::from_utf8(&bytes[*idx..*idx + 4]) {
                        if let Ok(code) = u16::from_str_radix(hex_str, 16) {
                            *idx += 4;
                            if (0xD800..=0xDBFF).contains(&code)
                                && *idx + 6 <= n
                                && bytes[*idx] == b'\\'
                                && bytes[*idx + 1] == b'u'
                            {
                                if let Ok(low_hex) =
                                    std::str::from_utf8(&bytes[*idx + 2..*idx + 6])
                                {
                                    if let Ok(low) = u16::from_str_radix(low_hex, 16) {
                                        *idx += 6;
                                        if let Some(ch) = std::char::decode_utf16([code, low])
                                            .next()
                                            .and_then(|r| r.ok())
                                        {
                                            s.push(ch);
                                            continue;
                                        }
                                    }
                                }
                            }
                            if let Some(ch) = char::from_u32(code as u32) {
                                s.push(ch);
                            }
                        }
                    }
                }
                other => s.push(other as char),
            }
        } else {
            let start = *idx - 1;
            while *idx < n && bytes[*idx] != b'"' && bytes[*idx] != b'\\' {
                *idx += 1;
            }
            if let Ok(chunk) = std::str::from_utf8(&bytes[start..*idx]) {
                s.push_str(chunk);
            }
        }
    }
    None
}

/// Parse `clients5.google.com/translate_a/t?client=dict-chrome-ex`:
/// returns either `[["translated","en"]]` or `["translated"]`.
fn parse_clients5_json(body: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    while i < n && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= n || bytes[i] != b'[' {
        return None;
    }
    i += 1;
    while i < n && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < n && bytes[i] == b'[' {
        i += 1;
    }
    let text = parse_json_string_at(bytes, &mut i)?;
    (!text.trim().is_empty()).then_some(text)
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[1..semi];
            let decoded = match ent {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" | "#39" | "#x27" => Some("'".to_string()),
                "nbsp" => Some(" ".to_string()),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if ent.starts_with('#') => ent[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push_str(&ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// Parse `translate.google.com/m` lightweight HTML response (`<div class="result-container">...</div>`).
fn parse_google_mobile_html(body: &str) -> Option<String> {
    let marker = "class=\"result-container\">";
    let start = body.find(marker)? + marker.len();
    let end = body[start..].find("</div>")?;
    let raw = &body[start..start + end];
    let decoded = decode_html_entities(raw);
    (!decoded.trim().is_empty()).then_some(decoded)
}

/// Parse `api.mymemory.translated.net/get` JSON (`"translatedText":"..."`).
fn parse_mymemory_json(body: &str) -> Option<String> {
    let marker = "\"translatedText\"";
    let pos = body.find(marker)? + marker.len();
    let bytes = body.as_bytes();
    let mut i = pos;
    while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b':') {
        i += 1;
    }
    let text = parse_json_string_at(bytes, &mut i)?;
    if text.trim().is_empty() || text.contains("MYMEMORY WARNING") {
        return None;
    }
    Some(text)
}

#[cfg(windows)]
fn winhttp_get_https(host: &str, path: &str) -> Result<(u32, String, String), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RETRY_AFTER,
        WINHTTP_QUERY_STATUS_CODE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let ua_w = wide("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36");
    let host_w = wide(host);
    let verb_w = wide("GET");
    let path_w = wide(path);

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("Network init failed".to_string());
        }
        let _ = WinHttpSetTimeouts(session, 4000, 4000, 6000, 8000);

        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("Could not connect to translator".to_string());
        }

        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("HTTP request open failed".to_string());
        }

        let ok = WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();

        let mut status = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        if ok {
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_FLAG_NUMBER | WINHTTP_QUERY_STATUS_CODE,
                PCWSTR::null(),
                Some(std::ptr::addr_of_mut!(status).cast()),
                &mut len,
                std::ptr::null_mut(),
            );
        }

        let mut retry_after = String::new();
        if status == 429 {
            let mut raw = [0u16; 128];
            let mut bytes = std::mem::size_of_val(&raw) as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_RETRY_AFTER,
                PCWSTR::null(),
                Some(raw.as_mut_ptr().cast()),
                &mut bytes,
                std::ptr::null_mut(),
            );
            let end = raw.iter().position(|&v| v == 0).unwrap_or(raw.len());
            retry_after = String::from_utf16_lossy(&raw[..end]);
        }

        let mut resp_bytes = Vec::new();
        if ok && status == 200 {
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read = 0u32;
                if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                    || read == 0
                {
                    break;
                }
                resp_bytes.extend_from_slice(&chunk[..read as usize]);
                if resp_bytes.len() > 256 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        if !ok {
            return Err("Không thể kết nối máy chủ dịch (kiểm tra mạng)".to_string());
        }
        Ok((status, retry_after, String::from_utf8_lossy(&resp_bytes).into_owned()))
    }
}

#[cfg(windows)]
fn translate_text_native(text: &str, target_lang_code: &str) -> Result<String, String> {
    if let Some(seconds) = cooldown::remaining() {
        return Err(format!("{RATE_LIMIT} · Tự thử lại sau {seconds}s"));
    }
    let clipped: String = text.chars().take(1500).collect();
    if !clipped.chars().any(|c| c.is_alphabetic()) {
        return Ok(clipped);
    }
    if looks_like_key(text) {
        return Err("Phát hiện API key · Bỏ qua dịch".into());
    }

    let encoded = percent_encode_utf8(&clipped);
    let mut last_429_retry: Option<String> = None;
    let mut last_err: Option<String> = None;

    // 1) Primary: Google Translate GTX (skip for 90s if it recently returned 429)
    let skip_gtx = GTX_SKIP_UNTIL
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|until| std::time::Instant::now() < until);
    if !skip_gtx {
        let path = format!(
            "/translate_a/single?client=gtx&sl=auto&tl={}&dt=t&q={}",
            target_lang_code, encoded
        );
        match winhttp_get_https("translate.googleapis.com", &path) {
            Ok((200, _, body)) => {
                if let Some(tr) = parse_gtx_json(&body) {
                    cooldown::success();
                    return Ok(tr);
                }
            }
            Ok((429, retry, _)) => {
                if let Ok(mut g) = GTX_SKIP_UNTIL.lock() {
                    *g = Some(std::time::Instant::now() + std::time::Duration::from_secs(90));
                }
                last_429_retry = Some(retry);
            }
            Ok((code, _, _)) => last_err = Some(format!("Google Translate HTTP {code}")),
            Err(e) => last_err = Some(e),
        }
    }

    // 2) Fallback 1: clients5.google.com (Chrome Dictionary extension endpoint, higher quota)
    {
        let path = format!(
            "/translate_a/t?client=dict-chrome-ex&sl=auto&tl={}&q={}",
            target_lang_code, encoded
        );
        match winhttp_get_https("clients5.google.com", &path) {
            Ok((200, _, body)) => {
                if let Some(tr) = parse_clients5_json(&body) {
                    cooldown::success();
                    return Ok(tr);
                }
            }
            Ok((429, retry, _)) => last_429_retry = Some(retry),
            Ok((code, _, _)) => last_err = Some(format!("Google Clients5 HTTP {code}")),
            Err(e) => last_err = Some(e),
        }
    }

    // 3) Fallback 2: translate.google.com/m (mobile HTML endpoint)
    {
        let path = format!("/m?sl=auto&tl={}&q={}", target_lang_code, encoded);
        match winhttp_get_https("translate.google.com", &path) {
            Ok((200, _, body)) => {
                if let Some(tr) = parse_google_mobile_html(&body) {
                    cooldown::success();
                    return Ok(tr);
                }
            }
            Ok((429, retry, _)) => last_429_retry = Some(retry),
            Ok((code, _, _)) => last_err = Some(format!("Google Mobile HTTP {code}")),
            Err(e) => last_err = Some(e),
        }
    }

    // 4) Fallback 3: MyMemory free public API (when all Google endpoints rate-limit this IP)
    if target_lang_code != "en" {
        let mm_target = if target_lang_code == "zh-CN" {
            "zh"
        } else {
            target_lang_code
        };
        let short_q: String = clipped.chars().take(480).collect();
        let path = format!(
            "/get?q={}&langpair=en%7C{}",
            percent_encode_utf8(&short_q),
            mm_target
        );
        if let Ok((200, _, body)) = winhttp_get_https("api.mymemory.translated.net", &path) {
            if let Some(tr) = parse_mymemory_json(&body) {
                cooldown::success();
                return Ok(tr);
            }
        }
    }

    if let Some(retry) = last_429_retry {
        cooldown::reject(&retry);
        return Err(format!(
            "{RATE_LIMIT} · Tự thử lại sau {}s",
            cooldown::remaining().unwrap_or(1)
        ));
    }

    Err(last_err.unwrap_or_else(|| "Không nhận được phản hồi dịch (kiểm tra mạng)".to_string()))
}

#[cfg(windows)]
pub fn read_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 65536 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(HGLOBAL(handle.0));
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(windows)]
pub fn write_clipboard_text(text: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;

    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let ok = (|| {
            let _ = EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len).ok()?;
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                let _ = GlobalFree(hmem);
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_err() {
                let _ = GlobalFree(hmem);
                return None;
            }
            Some(())
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(not(windows))]
fn select_screen_region_native() -> Option<(i32, i32, i32, i32)> {
    None
}

#[cfg(not(windows))]
fn capture_and_ocr_native(_x: i32, _y: i32, _w: i32, _h: i32) -> Result<String, String> {
    Err("Windows OCR is only supported on Windows".to_string())
}

#[cfg(not(windows))]
fn translate_text_native(text: &str, _target_lang_code: &str) -> Result<String, String> {
    Ok(text.to_string())
}

#[cfg(not(windows))]
pub fn read_clipboard_text() -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn write_clipboard_text(_text: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "sends one fixed test sentence to Google Translate"]
    fn live_google_translation() {
        let text = translate_text_native("Open the door","vi").unwrap();
        println!("Translation: {text}");
        assert!(!text.is_empty() && text != "Open the door");
    }

    #[cfg(windows)]
    #[test]
    fn google_web_encodes_selected_text_and_rejects_keys() {
        let url = web_translation_url("A & B #1", TargetLang::Vi).unwrap();
        assert_eq!(url, "https://translate.google.com/?sl=auto&tl=vi&text=A%20%26%20B%20%231&op=translate");
        assert!(web_translation_url("AIza12345678901234567890", TargetLang::En).is_none());
        assert!(web_translation_url(" ", TargetLang::Vi).is_none());
    }

    #[test]
    fn encodes_utf8_for_translate_url() {
        assert_eq!(percent_encode_utf8("Hello world!"), "Hello%20world%21");
        assert!(percent_encode_utf8("Xin chào").contains("%C3%A0"));
    }

    #[test]
    fn parses_google_translate_gtx_response() {
        let sample = r#"[[["Xin chào thế giới. ","Hello world. ",null,null,10],["Hôm nay trời đẹp.","Today is nice.",null,null,10]],null,"en"]"#;
        assert_eq!(
            parse_gtx_json(sample).as_deref(),
            Some("Xin chào thế giới. Hôm nay trời đẹp.")
        );
    }

    #[test]
    fn parses_online_fallback_responses() {
        assert_eq!(
            parse_clients5_json(r#"[["Mở cửa ra","en"]]"#).as_deref(),
            Some("Mở cửa ra")
        );
        assert_eq!(
            parse_clients5_json(r#"["Xin chào"]"#).as_deref(),
            Some("Xin chào")
        );
        assert_eq!(
            parse_google_mobile_html(
                r#"<html><body><div class="result-container">Xin ch&#224;o &amp; t&#7841;m bi&#7879;t</div></body></html>"#
            )
            .as_deref(),
            Some("Xin chào & tạm biệt")
        );
        assert_eq!(
            parse_mymemory_json(r#"{"responseData":{"translatedText":"Mở cửa"}}"#).as_deref(),
            Some("Mở cửa")
        );
    }
}
