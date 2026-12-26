use std::cell::RefCell;
use windows::core::w;
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

pub(super) type Region = (i32, i32, i32, i32);
pub(super) struct Overlay {
    hwnd: HWND,
    hidden: bool,
}

const TRANSPARENT_KEY: COLORREF = COLORREF(0x00FF00FF);

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CaptionBox {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub font_height: i32,
    pub bg_rgb: (u8, u8, u8),
}

thread_local! {
    static CAPTION: RefCell<String> = const { RefCell::new(String::new()) };
    static BOXES: RefCell<Vec<CaptionBox>> = const { RefCell::new(Vec::new()) };
}

fn rgb_to_colorref((r, g, b): (u8, u8, u8)) -> COLORREF {
    // Win32 COLORREF is 0x00BBGGRR
    let mut b_safe = b;
    if r == 255 && g == 0 && b == 255 {
        b_safe = 254;
    }
    COLORREF((r as u32) | ((g as u32) << 8) | ((b_safe as u32) << 16))
}

fn contrast_text_color((r, g, b): (u8, u8, u8)) -> COLORREF {
    let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
    if lum > 140.0 {
        COLORREF(0x00141414)
    } else {
        COLORREF(0x00FFFFFF)
    }
}

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut bounds = RECT::default();
            let _ = GetClientRect(hwnd, &mut bounds);
            // Fill entire region with transparent colorkey so non-text areas are see-through.
            let key_brush = CreateSolidBrush(TRANSPARENT_KEY);
            FillRect(dc, &bounds, key_brush);
            let _ = DeleteObject(key_brush);
            SetBkMode(dc, TRANSPARENT);
            BOXES.with(|list| {
                let items = list.borrow();
                for item in items.iter() {
                    draw_caption_box(dc, bounds, item);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn draw_caption_box(dc: HDC, region: RECT, item: &CaptionBox) {
    let mut units: Vec<u16> = item.text.encode_utf16().collect();
    if units.is_empty() {
        return;
    }

    let pad_x = 4;
    let pad_y = 2;
    let orig_left = (item.x - pad_x).clamp(0, region.right.saturating_sub(1));
    let orig_top = (item.y - pad_y).clamp(0, region.bottom.saturating_sub(1));
    let orig_right = (item.x + item.width + pad_x).clamp(orig_left + 1, region.right);
    let orig_bottom = (item.y + item.height + pad_y).clamp(orig_top + 1, region.bottom);

    let target_font = ((item.font_height as f32) * 1.05).round().clamp(10.0, 48.0) as i32;
    let min_font = ((target_font as f32) * 0.70).round().max(10.0) as i32;

    let flags = DT_LEFT | DT_WORDBREAK | DT_NOPREFIX;

    // Candidate box dimensions: first try original width, then allow expanding within region bounds.
    let base_w = (orig_right - orig_left).max(16);
    let base_h = (orig_bottom - orig_top).max(target_font + pad_y * 2);
    let max_expand_w = ((base_w as f32) * 1.45)
        .round()
        .max((base_w + target_font * 4) as f32) as i32;
    let avail_right = (orig_left + max_expand_w).min(region.right);
    let expanded_left = if avail_right - orig_left < max_expand_w {
        (avail_right - max_expand_w).max(0).min(orig_left)
    } else {
        orig_left
    };
    let expanded_w = (avail_right - expanded_left).max(base_w);
    let expanded_bottom = (orig_bottom + target_font + pad_y * 2).min(region.bottom);
    let expanded_h = (expanded_bottom - orig_top).max(base_h);

    let mut chosen_font = min_font;
    let mut chosen_rect = RECT {
        left: orig_left,
        top: orig_top,
        right: orig_right,
        bottom: orig_bottom,
    };
    let mut chosen_text_h = base_h;

    let measure = |size: i32, width: i32| -> Option<(i32, i32)> {
        let font = CreateFontW(-size, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 4, 0, w!("Segoe UI"));
        if font.is_invalid() {
            return None;
        }
        let prev = SelectObject(dc, font);
        let mut r = RECT {
            left: 0,
            top: 0,
            right: (width - pad_x * 2).max(8),
            bottom: 0,
        };
        let mut buf = units.clone();
        let h = DrawTextW(dc, &mut buf, &mut r, flags | DT_CALCRECT);
        SelectObject(dc, prev);
        let _ = DeleteObject(font);
        Some((r.right, h))
    };

    // 1) Try target_font inside original box.
    let mut placed = false;
    if let Some((tw, th)) = measure(target_font, base_w) {
        if th <= base_h && tw <= base_w - pad_x * 2 {
            chosen_font = target_font;
            chosen_text_h = th;
            placed = true;
        }
    }

    // 2) Try target_font inside gently expanded box (still inside user's selected region).
    if !placed {
        if let Some((tw, th)) = measure(target_font, expanded_w) {
            if th <= expanded_h && tw <= expanded_w - pad_x * 2 {
                chosen_font = target_font;
                chosen_text_h = th;
                let final_right = (expanded_left + tw + pad_x * 2)
                    .max(orig_right)
                    .min(region.right);
                let final_bottom = (orig_top + th + pad_y * 2)
                    .max(orig_bottom)
                    .min(region.bottom);
                chosen_rect = RECT {
                    left: expanded_left,
                    top: orig_top,
                    right: final_right,
                    bottom: final_bottom,
                };
                placed = true;
            }
        }
    }

    // 3) Step down font size inside expanded box if still overflowing.
    if !placed {
        chosen_rect = RECT {
            left: expanded_left,
            top: orig_top,
            right: avail_right.max(orig_right),
            bottom: expanded_bottom.max(orig_bottom),
        };
        let box_w = (chosen_rect.right - chosen_rect.left).max(16);
        let box_h = (chosen_rect.bottom - chosen_rect.top).max(12);
        for size in (min_font..target_font).rev() {
            if let Some((tw, th)) = measure(size, box_w) {
                chosen_font = size;
                chosen_text_h = th;
                if th <= box_h && tw <= box_w - pad_x * 2 {
                    chosen_rect.right = (chosen_rect.left + tw + pad_x * 2)
                        .max(orig_right)
                        .min(region.right);
                    chosen_rect.bottom = (chosen_rect.top + th + pad_y * 2)
                        .max(orig_bottom)
                        .min(region.bottom);
                    break;
                }
            }
        }
    }

    // Draw opaque sampled background covering original text.
    let bg_color = rgb_to_colorref(item.bg_rgb);
    let brush = CreateSolidBrush(bg_color);
    let pen = CreatePen(PS_SOLID, 1, bg_color);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, pen);
    let radius = (chosen_font / 3).clamp(4, 10);
    let _ = RoundRect(
        dc,
        chosen_rect.left,
        chosen_rect.top,
        chosen_rect.right,
        chosen_rect.bottom,
        radius,
        radius,
    );
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    let _ = DeleteObject(pen);
    let _ = DeleteObject(brush);

    // Draw high-contrast translated text inside the box.
    let font = CreateFontW(
        -chosen_font,
        0,
        0,
        0,
        600,
        0,
        0,
        0,
        1,
        0,
        0,
        4,
        0,
        w!("Segoe UI"),
    );
    if !font.is_invalid() {
        let prev = SelectObject(dc, font);
        SetTextColor(dc, contrast_text_color(item.bg_rgb));
        let box_h = chosen_rect.bottom - chosen_rect.top;
        let v_off = ((box_h - chosen_text_h) / 2).max(pad_y);
        let mut text_rect = RECT {
            left: chosen_rect.left + pad_x,
            top: chosen_rect.top + v_off,
            right: chosen_rect.right - pad_x,
            bottom: chosen_rect.bottom - pad_y,
        };
        DrawTextW(dc, &mut units, &mut text_rect, flags | DT_END_ELLIPSIS);
        SelectObject(dc, prev);
        let _ = DeleteObject(font);
    }
}

pub(super) fn source_at((x, y, width, height): Region) -> HWND {
    unsafe {
        let point = windows::Win32::Foundation::POINT {
            x: x + width / 2,
            y: y + height / 2,
        };
        GetAncestor(WindowFromPoint(point), GA_ROOT)
    }
}

impl Overlay {
    pub(super) fn new((x, y, width, height): Region) -> Result<Self, String> {
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
            let class = w!("GlassIslandLiveCaption");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                hInstance: instance,
                lpfnWndProc: Some(paint),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                class,
                w!(""),
                WS_POPUP,
                x,
                y,
                width,
                height,
                None,
                None,
                instance,
                None,
            )
            .map_err(|e| e.to_string())?;
            let window = Self {
                hwnd,
                hidden: false,
            };
            SetLayeredWindowAttributes(hwnd, TRANSPARENT_KEY, 0, LWA_COLORKEY)
                .map_err(|e| e.to_string())?;
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
                .map_err(|_| "Windows could not exclude the translation from capture".to_owned())?;
            Ok(window)
        }
    }

    pub(super) fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
        unsafe {
            if hidden {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                let has_content = BOXES.with(|l| !l.borrow().is_empty());
                if has_content {
                    let _ = InvalidateRect(self.hwnd, None, false);
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    let _ = UpdateWindow(self.hwnd);
                }
            }
        }
    }

    pub(super) fn show(&mut self, text: &str) {
        if text.is_empty() {
            self.show_boxes(&[]);
            return;
        }
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let fallback = CaptionBox {
            text: text.to_string(),
            x: 4,
            y: 4,
            width: (rect.right - 8).max(16),
            height: (rect.bottom - 8).max(16),
            font_height: 18,
            bg_rgb: (16, 20, 26),
        };
        self.show_boxes(&[fallback]);
    }

    pub(super) fn show_boxes(&mut self, boxes: &[CaptionBox]) {
        unsafe {
            let joined = boxes
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            CAPTION.with(|s| *s.borrow_mut() = joined);
            BOXES.with(|list| {
                let mut v = list.borrow_mut();
                v.clear();
                v.extend_from_slice(boxes);
            });
            if boxes.is_empty() || self.hidden {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                let _ = InvalidateRect(self.hwnd, None, false);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(self.hwnd);
            }
        }
    }

    pub(super) fn pump(&self) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
        CAPTION.with(|s| s.borrow_mut().clear());
        BOXES.with(|list| list.borrow_mut().clear());
    }
}

#[cfg(test)]
mod tests {
    use super::super::capture_and_ocr_native;
    use super::*;
    use std::{thread::sleep, time::Duration};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    #[test]
    #[ignore = "uses an interactive Windows desktop with two simulated translations"]
    fn reads_game_text_under_clickthrough_translation() {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).unwrap();
            let region = (160, 200, 600, 110);
            let (x, y, width, height) = region;
            let source = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("BUTTON"),
                w!("Open the door"),
                WS_POPUP,
                x,
                y,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let font = CreateFontW(-36, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 4, 0, w!("Segoe UI"));
            SendMessageW(source, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            let _ = ShowWindow(source, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(source);
            sleep(Duration::from_millis(100));
            let before = GetForegroundWindow();
            let mut panel = Overlay::new(region).unwrap();
            assert_eq!(source_at(region), source);
            for (sentence, wide) in [
                ("Open the door", w!("Open the door")),
                ("Follow the river", w!("Follow the river")),
            ] {
                SetWindowTextW(source, wide).unwrap();
                let _ = UpdateWindow(source);
                sleep(Duration::from_millis(160));
                let read = capture_and_ocr_native(x, y, width, height).unwrap();
                assert!(
                    read.trim().eq_ignore_ascii_case(sentence),
                    "OCR mismatch in test area"
                );
                let translated = if sentence.starts_with("Open") {
                    "Mở cửa"
                } else {
                    "Đi dọc theo dòng sông"
                };
                assert!(!translated.is_empty() && translated != sentence);
                panel.show(translated);
                panel.pump();
                sleep(Duration::from_millis(180));
                println!("{sentence} -> {translated}");
                assert!(IsWindowVisible(panel.hwnd).as_bool());
                assert_eq!(source_at(region), source);
                assert!(GetForegroundWindow() != panel.hwnd && before != panel.hwnd);
                assert_eq!(
                    GetWindowLongW(panel.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0,
                    WS_EX_TRANSPARENT.0
                );
                assert_eq!(
                    capture_and_ocr_native(x, y, width, height).unwrap(),
                    read,
                    "self capture"
                );
            }
            panel.show("");
            assert!(!IsWindowVisible(panel.hwnd).as_bool());
            drop(panel);
            // Drive the real polling loop with cached translations, without contacting a service.
            let mut session = super::super::live::Session::start(region).unwrap();
            for (sentence, wide, wanted) in [
                ("Open the door", w!("Open the door"), "Mở cửa"),
                (
                    "Follow the river",
                    w!("Follow the river"),
                    "Đi dọc theo dòng sông",
                ),
            ] {
                SetWindowTextW(source, wide).unwrap();
                let _ = UpdateWindow(source);
                session.seed(sentence, wanted);
                let end = std::time::Instant::now() + Duration::from_secs(3);
                loop {
                    sleep(Duration::from_millis(35));
                    if let Some(upd) =
                        session.tick(super::super::TargetLang::Vi, false).unwrap()
                    {
                        if upd.translated == wanted {
                            break;
                        }
                    }
                    assert!(
                        std::time::Instant::now() < end,
                        "No automatic caption update"
                    );
                }
                assert_eq!(CAPTION.with(|s| s.borrow().clone()), wanted);
            }
            // Simulate a server rejection, then change dialogue while waiting.
            use super::super::{cooldown, TargetLang, RATE_LIMIT};
            use std::sync::atomic::{AtomicUsize, Ordering};
            static CALLS: AtomicUsize = AtomicUsize::new(0);
            session.translate = |text, _, _| match CALLS.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    assert_eq!(text, "Wait here");
                    cooldown::reject("2");
                    Err(RATE_LIMIT.into())
                }
                1 => {
                    assert_eq!(text, "Go now");
                    assert_eq!(cooldown::remaining(), None);
                    Ok("Đi ngay".into())
                }
                _ => panic!("Unexpected extra request"),
            };
            SetWindowTextW(source, w!("Wait here")).unwrap();
            let _ = UpdateWindow(source);
            let end = std::time::Instant::now() + Duration::from_secs(7);
            let mut waiting = false;
            loop {
                sleep(Duration::from_millis(35));
                if let Some(upd) = session.tick(TargetLang::Vi, false).unwrap() {
                    if !waiting && upd.status.contains("429") {
                        waiting = true;
                        SetWindowTextW(source, w!("Go now")).unwrap();
                        let _ = UpdateWindow(source);
                    }
                    if upd.translated == "Đi ngay" {
                        break;
                    }
                }
                assert!(
                    std::time::Instant::now() < end,
                    "Retry did not deliver the new caption"
                );
            }
            assert!(waiting);
            assert_eq!(CALLS.load(Ordering::SeqCst), 2);
            assert_eq!(CAPTION.with(|s| s.borrow().clone()), "Đi ngay");
            cooldown::success();
            drop(session);
            assert!(CAPTION.with(|s| s.borrow().is_empty()));
            let _ = DestroyWindow(source);
            let _ = DeleteObject(font);
        }
    }
}
