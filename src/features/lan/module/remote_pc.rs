use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Monotonic generation token: ensures at most ONE active MJPEG stream runs at a time.
/// Connecting a new phone/tab cleanly ends any previous orphaned stream immediately.
static ACTIVE_STREAM_GEN: AtomicU64 = AtomicU64::new(0);

pub fn generate_pin_4() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(4829);
    let mixed = nanos.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let code = (mixed % 9000) + 1000;
    format!("{:04}", code)
}

/// Stream live MJPEG frames over an already-accepted HTTP TcpStream until client disconnects,
/// a newer stream replaces it, or `remote_enabled` becomes false.
/// Reuses GDI DC/bitmap + BGRA/RGB/JPEG buffers across frames (~0 allocation churn).
pub fn stream_mjpeg(
    mut stream: TcpStream,
    remote_enabled: Arc<AtomicBool>,
    server_running: Arc<AtomicBool>,
    max_w: u32,
    quality: u8,
) {
    let my_gen = ACTIVE_STREAM_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let hdr = "HTTP/1.1 200 OK\r\n\
               Content-Type: multipart/x-mixed-replace; boundary=frame\r\n\
               Cache-Control: no-cache, no-store, must-revalidate\r\n\
               Pragma: no-cache\r\n\
               Connection: close\r\n\r\n";
    if stream.write_all(hdr.as_bytes()).is_err() {
        return;
    }

    let target_frame_time = Duration::from_millis(55); // ~18 FPS active
    let keepalive_interval = Duration::from_millis(500); // ~2 FPS when static
    let mut capturer = ScreenCapturer::new(max_w, quality);
    let mut last_hash: u64 = 0;
    let mut last_sent = Instant::now() - keepalive_interval;

    while remote_enabled.load(Ordering::Acquire)
        && server_running.load(Ordering::Acquire)
        && ACTIVE_STREAM_GEN.load(Ordering::Acquire) == my_gen
    {
        let t0 = Instant::now();
        if let Some((jpeg, hash)) = capturer.capture_if_changed(last_hash, last_sent.elapsed() >= keepalive_interval) {
            last_hash = hash;
            last_sent = Instant::now();
            let part_hdr = format!(
                "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                jpeg.len()
            );
            if stream.write_all(part_hdr.as_bytes()).is_err()
                || stream.write_all(jpeg).is_err()
                || stream.write_all(b"\r\n").is_err()
            {
                break;
            }
            let _ = stream.flush();
        }
        let elapsed = t0.elapsed();
        if elapsed < target_frame_time {
            std::thread::sleep(target_frame_time - elapsed);
        }
    }
}

#[cfg(windows)]
struct ScreenCapturer {
    max_w: u32,
    quality: u8,
    target_w: i32,
    target_h: i32,
    mem_dc: windows::Win32::Graphics::Gdi::HDC,
    bmp: windows::Win32::Graphics::Gdi::HBITMAP,
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bgra: Vec<u8>,
    rgb: Vec<u8>,
    out: Vec<u8>,
}

#[cfg(windows)]
impl ScreenCapturer {
    fn new(max_w: u32, quality: u8) -> Self {
        Self {
            max_w: max_w.clamp(480, 1280),
            quality: quality.clamp(35, 88),
            target_w: 0,
            target_h: 0,
            mem_dc: windows::Win32::Graphics::Gdi::HDC::default(),
            bmp: windows::Win32::Graphics::Gdi::HBITMAP::default(),
            old: windows::Win32::Graphics::Gdi::HGDIOBJ::default(),
            bgra: Vec::new(),
            rgb: Vec::new(),
            out: Vec::with_capacity(64 * 1024),
        }
    }

    fn release_gdi(&mut self) {
        use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        unsafe {
            if !self.mem_dc.0.is_null() {
                if !self.old.0.is_null() {
                    SelectObject(self.mem_dc, self.old);
                    self.old = windows::Win32::Graphics::Gdi::HGDIOBJ::default();
                }
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = windows::Win32::Graphics::Gdi::HDC::default();
            }
            if !self.bmp.0.is_null() {
                let _ = DeleteObject(self.bmp);
                self.bmp = windows::Win32::Graphics::Gdi::HBITMAP::default();
            }
        }
    }

    fn capture_if_changed(&mut self, prev_hash: u64, force_encode: bool) -> Option<(&[u8], u64)> {
        use image::codecs::jpeg::JpegEncoder;
        use image::ColorType;
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, GetDC, GetDIBits, ReleaseDC, SelectObject,
            SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
            HALFTONE, SRCCOPY,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

        unsafe {
            let src_w = GetSystemMetrics(SM_CXSCREEN);
            let src_h = GetSystemMetrics(SM_CYSCREEN);
            if src_w <= 0 || src_h <= 0 {
                return None;
            }
            let tw = (src_w as u32).min(self.max_w) as i32;
            let th = ((src_h as f64) * (tw as f64 / src_w as f64)).round() as i32;
            if tw <= 0 || th <= 0 {
                return None;
            }

            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return None;
            }

            if self.mem_dc.0.is_null() || self.target_w != tw || self.target_h != th {
                self.release_gdi();
                self.mem_dc = CreateCompatibleDC(screen_dc);
                self.bmp = CreateCompatibleBitmap(screen_dc, tw, th);
                self.old = SelectObject(self.mem_dc, self.bmp);
                SetStretchBltMode(self.mem_dc, HALFTONE);
                self.target_w = tw;
                self.target_h = th;
                self.bgra.resize((tw as usize) * (th as usize) * 4, 0);
                self.rgb.resize((tw as usize) * (th as usize) * 3, 0);
            }

            let ok = StretchBlt(
                self.mem_dc,
                0,
                0,
                tw,
                th,
                screen_dc,
                0,
                0,
                src_w,
                src_h,
                SRCCOPY,
            )
            .as_bool();

            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: tw,
                    biHeight: -th,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            if ok {
                GetDIBits(
                    self.mem_dc,
                    self.bmp,
                    0,
                    th as u32,
                    Some(self.bgra.as_mut_ptr() as *mut _),
                    &mut bi,
                    DIB_RGB_COLORS,
                );
            }
            ReleaseDC(None, screen_dc);

            if !ok {
                return None;
            }

            // Fast strided FNV-1a hash across frame: skip expensive JPEG encode on static desktop
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for chunk in self.bgra.as_chunks::<64>().0 {
                let sample = u64::from_le_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[16], chunk[17], chunk[18], chunk[32],
                    chunk[48],
                ]);
                hash ^= sample;
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            if hash == prev_hash && !force_encode {
                return None;
            }
            if hash == prev_hash && !self.out.is_empty() {
                return Some((&self.out, hash));
            }

            for (dst, px) in self
                .rgb
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(self.bgra.as_chunks::<4>().0)
            {
                dst[0] = px[2];
                dst[1] = px[1];
                dst[2] = px[0];
            }

            self.out.clear();
            let mut enc = JpegEncoder::new_with_quality(&mut self.out, self.quality);
            enc.encode(&self.rgb, tw as u32, th as u32, ColorType::Rgb8.into())
                .ok()?;
            Some((&self.out, hash))
        }
    }
}

#[cfg(windows)]
impl Drop for ScreenCapturer {
    fn drop(&mut self) {
        self.release_gdi();
    }
}

#[cfg(not(windows))]
struct ScreenCapturer;

#[cfg(not(windows))]
impl ScreenCapturer {
    fn new(_max_w: u32, _quality: u8) -> Self {
        Self
    }
    fn capture_if_changed(&mut self, _prev_hash: u64, _force_encode: bool) -> Option<(&[u8], u64)> {
        None
    }
}

pub fn parse_query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

/// Dispatch a remote input action sent from the Android browser.
#[cfg(windows)]
pub fn execute_remote_input(query: &str, body_text: &str) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY,
        VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN, VK_MEDIA_PLAY_PAUSE, VK_MENU,
        VK_RETURN, VK_RIGHT, VK_TAB, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
    };

    let send_mouse = |dx: i32, dy: i32, data: u32, flags| {
        let inp = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }];
        unsafe {
            SendInput(&inp, std::mem::size_of::<INPUT>() as i32);
        }
    };

    let send_vk = |vk: VIRTUAL_KEY| {
        let inp = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        unsafe {
            SendInput(&inp, std::mem::size_of::<INPUT>() as i32);
        }
    };

    let send_combo = |mod_vk: VIRTUAL_KEY, key_vk: VIRTUAL_KEY| {
        let inp = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: mod_vk,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key_vk,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key_vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: mod_vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        unsafe {
            SendInput(&inp, std::mem::size_of::<INPUT>() as i32);
        }
    };

    let act = parse_query_param(query, "act").unwrap_or("");
    match act {
        "move_abs" => {
            let x = parse_query_param(query, "x")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let y = parse_query_param(query, "y")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            send_mouse(
                (x * 65535.0) as i32,
                (y * 65535.0) as i32,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
            );
        }
        "tap" => {
            let x = parse_query_param(query, "x")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let y = parse_query_param(query, "y")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let ax = (x * 65535.0) as i32;
            let ay = (y * 65535.0) as i32;
            send_mouse(ax, ay, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE);
            send_mouse(0, 0, 0, MOUSEEVENTF_LEFTDOWN);
            send_mouse(0, 0, 0, MOUSEEVENTF_LEFTUP);
        }
        "rtap" => {
            let x = parse_query_param(query, "x")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let y = parse_query_param(query, "y")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let ax = (x * 65535.0) as i32;
            let ay = (y * 65535.0) as i32;
            send_mouse(ax, ay, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE);
            send_mouse(0, 0, 0, MOUSEEVENTF_RIGHTDOWN);
            send_mouse(0, 0, 0, MOUSEEVENTF_RIGHTUP);
        }
        "move_rel" => {
            let dx = parse_query_param(query, "dx")
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(0)
                .clamp(-400, 400);
            let dy = parse_query_param(query, "dy")
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(0)
                .clamp(-400, 400);
            send_mouse(dx, dy, 0, MOUSEEVENTF_MOVE);
        }
        "click" => {
            let btn = parse_query_param(query, "btn").unwrap_or("left");
            match btn {
                "right" => {
                    send_mouse(0, 0, 0, MOUSEEVENTF_RIGHTDOWN);
                    send_mouse(0, 0, 0, MOUSEEVENTF_RIGHTUP);
                }
                "middle" => {
                    send_mouse(0, 0, 0, MOUSEEVENTF_MIDDLEDOWN);
                    send_mouse(0, 0, 0, MOUSEEVENTF_MIDDLEUP);
                }
                _ => {
                    send_mouse(0, 0, 0, MOUSEEVENTF_LEFTDOWN);
                    send_mouse(0, 0, 0, MOUSEEVENTF_LEFTUP);
                }
            }
        }
        "scroll" => {
            let dy = parse_query_param(query, "dy")
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(0)
                .clamp(-12, 12);
            send_mouse(0, 0, (dy * 120) as u32, MOUSEEVENTF_WHEEL);
        }
        "key" => {
            let k = parse_query_param(query, "k").unwrap_or("");
            match k {
                "enter" => send_vk(VK_RETURN),
                "back" => send_vk(VK_BACK),
                "esc" => send_vk(VK_ESCAPE),
                "tab" => send_vk(VK_TAB),
                "win" => send_vk(VK_LWIN),
                "alttab" => send_combo(VK_MENU, VK_TAB),
                "copy" => send_combo(VK_CONTROL, VIRTUAL_KEY(0x43)),
                "paste" => send_combo(VK_CONTROL, VIRTUAL_KEY(0x56)),
                "volup" => send_vk(VK_VOLUME_UP),
                "voldown" => send_vk(VK_VOLUME_DOWN),
                "mute" => send_vk(VK_VOLUME_MUTE),
                "play" => send_vk(VK_MEDIA_PLAY_PAUSE),
                "prev" => send_vk(VIRTUAL_KEY(0xB1)),
                "next" => send_vk(VIRTUAL_KEY(0xB0)),
                "screenshot" => send_vk(VIRTUAL_KEY(0x2C)),
                "up" => send_vk(VK_UP),
                "down" => send_vk(VK_DOWN),
                "left" => send_vk(VK_LEFT),
                "right" => send_vk(VK_RIGHT),
                _ => {}
            }
        }
        "vol" => {
            if let Some(v) = parse_query_param(query, "v").and_then(|s| s.parse::<f32>().ok()) {
                let _ = crate::features::devices::module::audio::set_master_volume(
                    (v / 100.0).clamp(0.0, 1.0),
                );
            }
        }
        "power" => {
            let op = parse_query_param(query, "op").unwrap_or("");
            match op {
                "lock" => {
                    let _ = std::process::Command::new("rundll32.exe")
                        .args(["user32.dll,LockWorkStation"])
                        .spawn();
                }
                "sleep" => {
                    let _ = std::process::Command::new("rundll32.exe")
                        .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                        .spawn();
                }
                "shutdown" => {
                    let _ = std::process::Command::new("shutdown")
                        .args(["/s", "/t", "0"])
                        .spawn();
                }
                _ => {}
            }
        }
        "text" => {
            for unit in body_text.encode_utf16() {
                let inp = [
                    INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VIRTUAL_KEY(0),
                                wScan: unit,
                                dwFlags: KEYEVENTF_UNICODE,
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    },
                    INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VIRTUAL_KEY(0),
                                wScan: unit,
                                dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    },
                ];
                unsafe {
                    SendInput(&inp, std::mem::size_of::<INPUT>() as i32);
                }
            }
        }
        _ => {}
    }
}

#[cfg(not(windows))]
pub fn execute_remote_input(_query: &str, _body_text: &str) {}

pub fn build_remote_html() -> &'static str {
    r#"<!doctype html>
<html><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<title>GlassIsland Remote PC</title>
<style>
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;user-select:none}
body{margin:0;background:#090a0d;color:#f8fafc;font-family:-apple-system,Segoe UI,sans-serif;height:100dvh;display:flex;flex-direction:column;overflow:hidden}
#lock{position:fixed;inset:0;background:#090a0d;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:14px;z-index:20;padding:20px}
#lock h2{margin:0;font-size:20px}#lock p{margin:0;color:#94a3b8;font-size:13px;text-align:center}
#pin{width:170px;font-size:28px;letter-spacing:10px;text-align:center;padding:10px;border-radius:12px;border:1px solid #ffffff28;background:#12151e;color:#fff;outline:none}
.btn{background:#e2e8f0;color:#090a0d;border:0;border-radius:10px;padding:10px 18px;font-weight:700;font-size:14px;cursor:pointer}
.top{display:flex;align-items:center;gap:6px;padding:8px 10px;background:#0e1017;border-bottom:1px solid #ffffff14;flex-shrink:0}
.chip{background:#181c28;color:#cbd5e1;border:1px solid #ffffff1a;border-radius:8px;padding:6px 10px;font-size:12px;font-weight:650;cursor:pointer}
.chip.on{background:#e2e8f0;color:#090a0d;border-color:#fff}
.sp{flex:1}
#stage{flex:1;position:relative;display:flex;align-items:center;justify-content:center;background:#050608;overflow:hidden;touch-action:none}
#live{max-width:100%;max-height:100%;object-fit:contain;display:block}
#pad{display:none;width:100%;height:100%;flex-direction:column;padding:10px;gap:8px}
#padArea{flex:1;background:#12151e;border:1px solid #ffffff1a;border-radius:16px;display:flex;align-items:center;justify-content:center;color:#475569;font-size:13px;font-weight:600;touch-action:none}
.mbtns{display:flex;gap:8px;height:46px}
.mbtns button{flex:1;background:#181c28;color:#e2e8f0;border:1px solid #ffffff1a;border-radius:12px;font-weight:700;font-size:13px}
.bar{display:flex;gap:6px;padding:8px 10px;background:#0e1017;border-top:1px solid #ffffff14;overflow-x:auto;flex-shrink:0}
.krow{display:none;gap:6px;padding:8px 10px;background:#11141d;border-top:1px solid #ffffff14}
.krow input{flex:1;background:#090a0d;color:#fff;border:1px solid #ffffff22;border-radius:9px;padding:8px 10px;font-size:14px;outline:none}
</style>
</head><body>
<div id="lock">
  <h2>GlassIsland Remote PC</h2>
  <p>Enter the 4-digit PIN shown on DYI (LAN tab)</p>
  <input id="pin" type="tel" maxlength="4" placeholder="••••" autofocus>
  <button class="btn" onclick="unlock()">Connect</button>
  <p id="err" style="color:#f87171"></p>
</div>

<div class="top">
  <button id="mScreen" class="chip on" onclick="setMode('screen')">Screen</button>
  <button id="mPad" class="chip" onclick="setMode('pad')">Trackpad</button>
  <div class="sp"></div>
  <button class="chip" onclick="toggleKb()">Keyboard</button>
  <button class="chip" onclick="toggleQual()" id="qBtn">900p</button>
  <a class="chip" href="/" style="text-decoration:none">Files</a>
</div>

<div id="stage">
  <img id="live" alt="PC Live Stream">
  <div id="pad">
    <div id="padArea">1 finger: Move / Tap = Left · 2 fingers: Scroll / Tap = Right</div>
    <div class="mbtns">
      <button onclick="send('act=click&btn=left')">Left Click</button>
      <button onclick="send('act=click&btn=right')">Right Click</button>
    </div>
  </div>
</div>

<div class="krow" id="krow">
  <input id="txt" type="text" placeholder="Type text to send to PC...">
  <button class="btn" style="padding:8px 14px" onclick="sendText()">Send</button>
</div>

<div class="bar">
  <button class="chip" onclick="send('act=key&k=esc')">Esc</button>
  <button class="chip" onclick="send('act=key&k=alttab')">Alt+Tab</button>
  <button class="chip" onclick="send('act=key&k=win')">Win</button>
  <button class="chip" onclick="send('act=key&k=enter')">Enter</button>
  <button class="chip" onclick="send('act=key&k=back')">⌫</button>
  <button class="chip" onclick="send('act=scroll&dy=3')">Scr↑</button>
  <button class="chip" onclick="send('act=scroll&dy=-3')">Scr↓</button>
  <button class="chip" onclick="send('act=key&k=voldown')">Vol-</button>
  <button class="chip" onclick="send('act=key&k=volup')">Vol+</button>
  <button class="chip" onclick="send('act=key&k=play')">⏯</button>
</div>

<script>
let PIN = sessionStorage.getItem('gi_pin') || '';
let mode = 'screen';
let sharp = true;
const live = document.getElementById('live');
const pad = document.getElementById('pad');
const padArea = document.getElementById('padArea');

async function unlock(){
  const v = document.getElementById('pin').value.trim();
  if(v.length !== 4){ document.getElementById('err').innerText='Enter 4 digits'; return; }
  const r = await fetch('/remote/input?pin='+encodeURIComponent(v)+'&act=ping', {method:'POST'});
  if(r.ok){
    PIN = v;
    sessionStorage.setItem('gi_pin', v);
    document.getElementById('lock').style.display='none';
    startStream();
  } else {
    document.getElementById('err').innerText='Wrong PIN or Remote PC is OFF on DYI';
  }
}
if(PIN.length === 4){ document.getElementById('pin').value = PIN; unlock(); }

function startStream(){
  if(mode !== 'screen' || !PIN) return;
  const w = sharp ? 900 : 640;
  const q = sharp ? 64 : 50;
  live.src = '/remote/stream?pin='+encodeURIComponent(PIN)+'&w='+w+'&q='+q+'&t='+Date.now();
}
function stopStream(){ live.removeAttribute('src'); }

function setMode(m){
  mode = m;
  document.getElementById('mScreen').classList.toggle('on', m==='screen');
  document.getElementById('mPad').classList.toggle('on', m==='pad');
  live.style.display = m==='screen' ? 'block' : 'none';
  pad.style.display = m==='pad' ? 'flex' : 'none';
  if(m==='screen') startStream(); else stopStream();
}

function toggleQual(){
  sharp = !sharp;
  document.getElementById('qBtn').innerText = sharp ? '900p' : '640p';
  if(mode==='screen') startStream();
}

function toggleKb(){
  const kr = document.getElementById('krow');
  kr.style.display = kr.style.display==='flex' ? 'none' : 'flex';
  if(kr.style.display==='flex') document.getElementById('txt').focus();
}

function send(qs, body){
  if(!PIN) return;
  fetch('/remote/input?pin='+encodeURIComponent(PIN)+'&'+qs, {method:'POST', body: body || ''});
}

function sendText(){
  const inp = document.getElementById('txt');
  if(!inp.value) return;
  send('act=text', inp.value);
  inp.value='';
}

// Direct Screen touch handling (tap=left click, long-press=right click, drag=move)
let sTimer=null, sMoved=false, sLast=0;
function normPos(touch){
  const r = live.getBoundingClientRect();
  const x = Math.min(1, Math.max(0, (touch.clientX - r.left) / Math.max(1, r.width)));
  const y = Math.min(1, Math.max(0, (touch.clientY - r.top) / Math.max(1, r.height)));
  return [x.toFixed(4), y.toFixed(4)];
}
live.addEventListener('touchstart', e => {
  if(e.touches.length !== 1) return;
  e.preventDefault();
  sMoved = false;
  const [x,y] = normPos(e.touches[0]);
  sTimer = setTimeout(()=>{ sMoved = true; send('act=rtap&x='+x+'&y='+y); }, 450);
}, {passive:false});
live.addEventListener('touchmove', e => {
  if(e.touches.length !== 1) return;
  e.preventDefault();
  clearTimeout(sTimer);
  sMoved = true;
  const now = Date.now();
  if(now - sLast > 35){
    sLast = now;
    const [x,y] = normPos(e.touches[0]);
    send('act=move_abs&x='+x+'&y='+y);
  }
}, {passive:false});
live.addEventListener('touchend', e => {
  clearTimeout(sTimer);
  if(!sMoved && e.changedTouches.length === 1){
    const [x,y] = normPos(e.changedTouches[0]);
    send('act=tap&x='+x+'&y='+y);
  }
});

// Trackpad touch handling (1 finger move/tap, 2 finger scroll/right-tap)
let px=0, py=0, pMoved=false, pFingers=0, pLast=0;
padArea.addEventListener('touchstart', e => {
  e.preventDefault();
  pFingers = e.touches.length;
  pMoved = false;
  px = e.touches[0].clientX;
  py = e.touches[0].clientY;
}, {passive:false});
padArea.addEventListener('touchmove', e => {
  e.preventDefault();
  const tx = e.touches[0].clientX, ty = e.touches[0].clientY;
  const dx = Math.round((tx - px) * 1.7);
  const dy = Math.round((ty - py) * 1.7);
  if(Math.abs(dx) > 1 || Math.abs(dy) > 1) pMoved = true;
  const now = Date.now();
  if(now - pLast > 24 && (dx !== 0 || dy !== 0)){
    pLast = now;
    px = tx; py = ty;
    if(e.touches.length >= 2){
      send('act=scroll&dy=' + (dy > 0 ? -1 : 1));
    } else {
      send('act=move_rel&dx=' + dx + '&dy=' + dy);
    }
  }
}, {passive:false});
padArea.addEventListener('touchend', e => {
  if(!pMoved && e.touches.length === 0){
    send(pFingers >= 2 ? 'act=click&btn=right' : 'act=click&btn=left');
  }
});
</script>
</body></html>"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_four_digit_pin_and_parses_query() {
        let pin = generate_pin_4();
        assert_eq!(pin.len(), 4);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(parse_query_param("pin=1234&act=tap&x=0.5", "pin"), Some("1234"));
        assert_eq!(parse_query_param("pin=1234&act=tap&x=0.5", "act"), Some("tap"));
    }
}
