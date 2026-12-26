use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::core::platform;

use super::remote_pc;

const MAX_LAN_CLIENTS: usize = 12;
const MAX_LAN_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GB upload safety cap
const MIN_UPLOAD_FREE_HEADROOM: u64 = 256 * 1024 * 1024; // 256 MB free disk headroom

#[derive(Debug, Clone)]
pub struct SharedFile {
    pub id: usize,
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanSnapshot {
    pub running: bool,
    pub peer_connected: bool,
    pub remote_enabled: bool,
    pub remote_pin: String,
    pub url: String,
    pub status_text: String,
    pub received_count: u32,
    pub shared_count: u32,
    pub last_received_text: String,
    pub last_received_file: String,
    // 5 PC Async States (matches mc_8 / r1_6c / r2_6d):
    // 0=Offline, 1=WaitingQR, 2=VerifyingPin, 3=Transferring, 4=Done, 5=Error
    pub async_state: i32,
    pub peer_name: String,
    pub peer_ip: String,
    pub xfer_title: String,
    pub xfer_collapsed_text: String,
    pub xfer_speed_text: String,
    pub xfer_speed_eta_text: String,
    pub xfer_size_text: String,
    pub xfer_pct: i32,
    pub done_title: String,
    pub done_sub: String,
    pub done_collapsed_text: String,
    pub error_title: String,
    pub error_sub: String,
}

impl Default for LanSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            peer_connected: false,
            remote_enabled: false,
            remote_pin: String::new(),
            url: String::new(),
            status_text: "Bật máy chủ LAN để truyền file & điều khiển từ xa".to_string(),
            received_count: 0,
            shared_count: 0,
            last_received_text: String::new(),
            last_received_file: String::new(),
            async_state: 0,
            peer_name: "Thiết bị di động".to_string(),
            peer_ip: String::new(),
            xfer_title: String::new(),
            xfer_collapsed_text: String::new(),
            xfer_speed_text: String::new(),
            xfer_speed_eta_text: String::new(),
            xfer_size_text: String::new(),
            xfer_pct: 0,
            done_title: String::new(),
            done_sub: String::new(),
            done_collapsed_text: String::new(),
            error_title: String::new(),
            error_sub: String::new(),
        }
    }
}

struct SharedState {
    snapshot: LanSnapshot,
    shared_files: Vec<SharedFile>,
    shared_text: String,
    next_id: usize,
    denied_ips: HashSet<String>,
    pin_attempts: HashMap<String, u8>,
    pending_peer_ip: String,
}

pub struct LanTransferServer {
    running: Arc<AtomicBool>,
    remote_enabled: Arc<AtomicBool>,
    transfer_cancel: Arc<AtomicBool>,
    state: Arc<Mutex<SharedState>>,
    revision: Arc<AtomicU64>,
    active_clients: Arc<AtomicUsize>,
    port: Arc<Mutex<u16>>,
    server_thread: Mutex<Option<JoinHandle<()>>>,
}

impl LanTransferServer {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            remote_enabled: Arc::new(AtomicBool::new(false)),
            transfer_cancel: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(SharedState {
                snapshot: LanSnapshot::default(),
                shared_files: Vec::new(),
                shared_text: String::new(),
                next_id: 1,
                denied_ips: HashSet::new(),
                pin_attempts: HashMap::new(),
                pending_peer_ip: String::new(),
            })),
            revision: Arc::new(AtomicU64::new(1)),
            active_clients: Arc::new(AtomicUsize::new(0)),
            port: Arc::new(Mutex::new(8787)),
            server_thread: Mutex::new(None),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn deny_pending_peer(&self) {
        if let Ok(mut st) = self.state.lock() {
            let ip = st.pending_peer_ip.clone();
            if !ip.is_empty() {
                st.denied_ips.insert(ip);
            }
            st.pending_peer_ip.clear();
            if st.snapshot.async_state == 2 {
                st.snapshot.async_state = if st.snapshot.running { 1 } else { 0 };
            }
            st.snapshot.status_text = "Đã từ chối kết nối từ thiết bị".to_string();
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn cancel_transfer(&self) {
        self.transfer_cancel.store(true, Ordering::Release);
        if let Ok(mut st) = self.state.lock() {
            if st.snapshot.async_state == 3 {
                st.snapshot.async_state = if st.snapshot.running { 1 } else { 0 };
            }
            st.snapshot.status_text = "Đã hủy truyền tệp".to_string();
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn dismiss_async_state(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.snapshot.async_state = if st.snapshot.running { 1 } else { 0 };
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn retry_connection(&self) {
        self.transfer_cancel.store(false, Ordering::Release);
        if !self.is_running() {
            self.start();
            return;
        }
        if let Ok(mut st) = self.state.lock() {
            st.denied_ips.clear();
            st.pin_attempts.clear();
            st.snapshot.async_state = 1;
            st.snapshot.status_text = format!("Sẵn sàng kết nối · {}", st.snapshot.url);
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn toggle_remote(&self) -> bool {
        if self.remote_enabled.load(Ordering::Acquire) {
            self.remote_enabled.store(false, Ordering::Release);
            if let Ok(mut st) = self.state.lock() {
                st.snapshot.remote_enabled = false;
                if st.snapshot.async_state == 2 {
                    st.snapshot.async_state = if st.snapshot.running { 1 } else { 0 };
                }
                st.snapshot.status_text = "Remote PC đang tắt (0% CPU)".to_string();
            }
            self.revision.fetch_add(1, Ordering::Release);
            false
        } else {
            if !self.is_running() && !self.start() {
                return false;
            }
            let pin = {
                let existing = self
                    .state
                    .lock()
                    .ok()
                    .map(|s| s.snapshot.remote_pin.clone())
                    .unwrap_or_default();
                if existing.len() == 4 {
                    existing
                } else {
                    remote_pc::generate_pin_4()
                }
            };
            self.remote_enabled.store(true, Ordering::Release);
            if let Ok(mut st) = self.state.lock() {
                st.denied_ips.clear();
                st.pin_attempts.clear();
                st.snapshot.remote_enabled = true;
                st.snapshot.remote_pin = pin.clone();
                st.snapshot.status_text = format!("Remote PC bật · PIN {}", pin);
            }
            self.revision.fetch_add(1, Ordering::Release);
            true
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> LanSnapshot {
        self.state
            .lock()
            .map(|s| s.snapshot.clone())
            .unwrap_or_default()
    }

    pub fn downloads_dir() -> PathBuf {
        let base = std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        let dir = base.join("Downloads").join("GlassIsland");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn toggle(&self) -> bool {
        if self.is_running() {
            self.stop();
            false
        } else {
            self.start()
        }
    }

    pub fn start(&self) -> bool {
        if self.running.swap(true, Ordering::AcqRel) {
            return true;
        }

        // Bind first available port in 8787..=8799 (blocking accept = 0 idle CPU wakeups)
        let mut bound = None;
        for p in 8787u16..=8799 {
            if let Ok(listener) = TcpListener::bind(("0.0.0.0", p)) {
                bound = Some((listener, p));
                break;
            }
        }

        let Some((listener, port)) = bound else {
            self.running.store(false, Ordering::Release);
            if let Ok(mut st) = self.state.lock() {
                st.snapshot.running = false;
                st.snapshot.status_text = "Could not bind LAN port (8787-8799)".to_string();
            }
            self.revision.fetch_add(1, Ordering::Release);
            return false;
        };

        if let Ok(mut p) = self.port.lock() {
            *p = port;
        }

        let ip = detect_local_ipv4().unwrap_or_else(|| "127.0.0.1".to_string());
        let url = format!("http://{}:{}", ip, port);
        let pin = remote_pc::generate_pin_4();
        self.transfer_cancel.store(false, Ordering::Release);

        if let Ok(mut st) = self.state.lock() {
            st.denied_ips.clear();
            st.pin_attempts.clear();
            st.pending_peer_ip.clear();
            st.snapshot.running = true;
            st.snapshot.peer_connected = false;
            st.snapshot.remote_pin = pin;
            st.snapshot.url = url.clone();
            st.snapshot.async_state = 1; // State 1: Chờ quét QR (mc_8)
            st.snapshot.status_text = format!("Mở {} trên điện thoại/PC", url);
        }
        self.revision.fetch_add(1, Ordering::Release);

        let running = self.running.clone();
        let remote_enabled = self.remote_enabled.clone();
        let transfer_cancel = self.transfer_cancel.clone();
        let state = self.state.clone();
        let rev = self.revision.clone();
        let active_clients = self.active_clients.clone();

        let handle = std::thread::Builder::new()
            .name("dyi-lan-server".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    if let Ok(mut stream) = incoming {
                        let prev = active_clients.fetch_add(1, Ordering::AcqRel);
                        if prev >= MAX_LAN_CLIENTS {
                            active_clients.fetch_sub(1, Ordering::AcqRel);
                            let _ = stream.write_all(
                                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\nBusy",
                            );
                            continue;
                        }
                        let st_clone = state.clone();
                        let rev_clone = rev.clone();
                        let rem_clone = remote_enabled.clone();
                        let run_clone = running.clone();
                        let cancel_clone = transfer_cancel.clone();
                        let clients_clone = active_clients.clone();
                        std::thread::spawn(move || {
                            struct ClientGuard(Arc<AtomicUsize>);
                            impl Drop for ClientGuard {
                                fn drop(&mut self) {
                                    self.0.fetch_sub(1, Ordering::AcqRel);
                                }
                            }
                            let _guard = ClientGuard(clients_clone);
                            handle_http_client(
                                stream,
                                st_clone,
                                rev_clone,
                                rem_clone,
                                run_clone,
                                cancel_clone,
                            );
                        });
                    }
                }
            })
            .ok();

        if let Ok(mut guard) = self.server_thread.lock() {
            *guard = handle;
        }

        true
    }

    pub fn stop(&self) {
        self.remote_enabled.store(false, Ordering::Release);
        self.transfer_cancel.store(true, Ordering::Release);
        let was_running = self.running.swap(false, Ordering::AcqRel);
        if was_running {
            if let Ok(p) = self.port.lock() {
                let addr = SocketAddr::from(([127, 0, 0, 1], *p));
                let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(120));
            }
        }
        if let Ok(mut guard) = self.server_thread.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
        if let Ok(mut st) = self.state.lock() {
            st.snapshot.running = false;
            st.snapshot.peer_connected = false;
            st.snapshot.remote_enabled = false;
            st.snapshot.async_state = 0;
            st.snapshot.status_text = "Máy chủ LAN đã dừng".to_string();
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn add_shared_file(&self, path: &str) {
        let p = PathBuf::from(path);
        let Ok(meta) = std::fs::metadata(&p) else {
            return;
        };
        if !meta.is_file() {
            return;
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let size_bytes = meta.len();

        if let Ok(mut st) = self.state.lock() {
            if !st.shared_files.iter().any(|f| f.path == p) {
                let id = st.next_id;
                st.next_id += 1;
                st.shared_files.push(SharedFile {
                    id,
                    name: name.clone(),
                    path: p,
                    size_bytes,
                });
                st.snapshot.shared_count = st.shared_files.len() as u32;
                st.snapshot.status_text = format!("Sharing: {}", name);
            }
        }
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub fn set_shared_text(&self, text: String) {
        if let Ok(mut st) = self.state.lock() {
            st.shared_text = text;
            st.snapshot.status_text = "Shared PC clipboard to LAN page".to_string();
        }
        self.revision.fetch_add(1, Ordering::Release);
    }
}

#[derive(Debug, Clone)]
struct Ipv4Candidate {
    iface_name: String,
    ip: std::net::Ipv4Addr,
    has_gateway: bool,
    is_slash_32: bool,
    dhcp_enabled: bool,
}

fn score_ipv4_candidate(c: &Ipv4Candidate) -> i32 {
    let oct = c.ip.octets();
    if c.ip.is_loopback() || (oct[0] == 169 && oct[1] == 254) || c.ip.is_unspecified() {
        return i32::MIN;
    }

    let mut score = 0i32;
    let name = c.iface_name.to_ascii_lowercase();
    let is_virtual_or_vpn = [
        "warp",
        "cloudflare",
        "vpn",
        "wireguard",
        "tailscale",
        "zerotier",
        "vethernet",
        "wsl",
        "hyper-v",
        "vmware",
        "virtualbox",
        "vbox",
        "docker",
        "loopback",
        "hamachi",
        "radmin",
        "bluetooth",
        "tun",
        "tap",
    ]
    .iter()
    .any(|kw| name.contains(kw));

    if is_virtual_or_vpn {
        score -= 500;
    }
    if c.is_slash_32 {
        score -= 300;
    }
    if c.has_gateway {
        score += 200;
    }
    if name.contains("wi-fi")
        || name.contains("wifi")
        || name.contains("wlan")
        || name.contains("wireless")
        || name.contains("ethernet")
    {
        score += 100;
    }
    if oct[0] == 192 && oct[1] == 168 {
        score += 80;
    } else if oct[0] == 10 {
        score += 50;
    } else if oct[0] == 172 && (16..=31).contains(&oct[1]) {
        score += 30;
    }
    if c.dhcp_enabled {
        score += 40;
    }
    score
}

fn parse_netsh_ipv4_candidates(output: &str) -> Vec<Ipv4Candidate> {
    let mut out = Vec::new();
    let mut cur_name = String::new();
    let mut cur_ip: Option<std::net::Ipv4Addr> = None;
    let mut cur_gw = false;
    let mut cur_slash_32 = false;
    let mut cur_dhcp = false;

    let flush = |out: &mut Vec<Ipv4Candidate>,
                 name: &str,
                 ip: &mut Option<std::net::Ipv4Addr>,
                 gw: &mut bool,
                 s32: &mut bool,
                 dhcp: &mut bool| {
        if let Some(addr) = ip.take() {
            out.push(Ipv4Candidate {
                iface_name: name.to_string(),
                ip: addr,
                has_gateway: *gw,
                is_slash_32: *s32,
                dhcp_enabled: *dhcp,
            });
        }
        *gw = false;
        *s32 = false;
        *dhcp = false;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            flush(
                &mut out,
                &cur_name,
                &mut cur_ip,
                &mut cur_gw,
                &mut cur_slash_32,
                &mut cur_dhcp,
            );
            continue;
        }
        if let Some(q1) = line.find('"') {
            if let Some(q2) = line[q1 + 1..].find('"') {
                flush(
                    &mut out,
                    &cur_name,
                    &mut cur_ip,
                    &mut cur_gw,
                    &mut cur_slash_32,
                    &mut cur_dhcp,
                );
                cur_name = line[q1 + 1..q1 + 1 + q2].to_string();
                continue;
            }
        }
        if let Some((_, val)) = line.split_once(':') {
            let v = val.trim();
            if line.starts_with("IP Address") {
                if let Ok(addr) = v.parse::<std::net::Ipv4Addr>() {
                    cur_ip = Some(addr);
                }
            } else if line.starts_with("Subnet Prefix") {
                if v.contains("/32") {
                    cur_slash_32 = true;
                }
            } else if line.starts_with("Default Gateway") {
                if v.parse::<std::net::Ipv4Addr>().is_ok() {
                    cur_gw = true;
                }
            } else if line.starts_with("DHCP enabled") {
                cur_dhcp = v.eq_ignore_ascii_case("yes");
            }
        }
    }
    flush(
        &mut out,
        &cur_name,
        &mut cur_ip,
        &mut cur_gw,
        &mut cur_slash_32,
        &mut cur_dhcp,
    );
    out
}

fn pick_best_lan_ipv4(netsh_output: &str) -> Option<String> {
    let candidates = parse_netsh_ipv4_candidates(netsh_output);
    candidates
        .into_iter()
        .filter_map(|c| {
            let s = score_ipv4_candidate(&c);
            if s > i32::MIN {
                Some((s, c.ip.to_string()))
            } else {
                None
            }
        })
        .max_by_key(|(s, _)| *s)
        .map(|(_, ip)| ip)
}

fn detect_local_ipv4() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = std::process::Command::new("netsh")
            .args(["interface", "ipv4", "show", "addresses"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(best) = pick_best_lan_ipv4(&text) {
                    return Some(best);
                }
            }
        }
    }

    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let addr = sock.local_addr().ok()?;
    Some(addr.ip().to_string())
}

fn sanitize_filename(raw: &str) -> String {
    let decoded = percent_decode(raw);
    let base = std::path::Path::new(&decoded)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload.bin");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cleaned.trim().is_empty() {
        "upload.bin".to_string()
    } else {
        cleaned
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}

fn parse_device_name(ua: &str) -> String {
    let low = ua.to_ascii_lowercase();
    if low.contains("iphone") {
        "iPhone".to_string()
    } else if low.contains("ipad") {
        "iPad".to_string()
    } else if low.contains("pixel") {
        "Google Pixel".to_string()
    } else if low.contains("samsung") || low.contains("sm-") {
        "Samsung Galaxy".to_string()
    } else if low.contains("xiaomi") || low.contains("redmi") || low.contains("poco") {
        "Xiaomi".to_string()
    } else if low.contains("oppo") || low.contains("cph") {
        "OPPO".to_string()
    } else if low.contains("android") {
        "Android".to_string()
    } else if low.contains("macintosh") {
        "MacBook".to_string()
    } else if low.contains("windows") {
        "PC Windows".to_string()
    } else {
        "Thiết bị LAN".to_string()
    }
}

fn format_speed(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 MB/s".to_string();
    }
    let mbs = bytes_per_sec / 1_048_576.0;
    if mbs >= 10.0 {
        format!("{:.0} MB/s", mbs)
    } else if mbs >= 0.1 {
        format!("{:.1} MB/s", mbs)
    } else {
        format!("{:.0} KB/s", (bytes_per_sec / 1024.0).max(1.0))
    }
}

fn format_eta(remaining_bytes: u64, bytes_per_sec: f64) -> String {
    if bytes_per_sec < 1024.0 || remaining_bytes == 0 {
        return "~1s".to_string();
    }
    let secs = (remaining_bytes as f64 / bytes_per_sec).ceil().max(1.0) as u64;
    if secs >= 60 {
        format!("~{}m{}s", secs / 60, secs % 60)
    } else {
        format!("~{}s", secs)
    }
}

fn handle_http_client(
    mut stream: TcpStream,
    state: Arc<Mutex<SharedState>>,
    revision: Arc<AtomicU64>,
    remote_enabled: Arc<AtomicBool>,
    server_running: Arc<AtomicBool>,
    transfer_cancel: Arc<AtomicBool>,
) {
    let peer_ip = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "LAN".to_string());
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut carry = Vec::<u8>::new();
    let mut tmp = [0u8; 4096];

    loop {
        if !server_running.load(Ordering::Acquire) {
            return;
        }

        // Read HTTP headers up to \r\n\r\n (reusing any pipelined bytes in `carry`)
        let mut buf = std::mem::take(&mut carry);
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            if buf.len() > 32 * 1024 {
                return;
            }
            match stream.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        };

        let header_str = String::from_utf8_lossy(&buf[..header_end]);
        let mut lines = header_str.lines();
        let Some(req_line) = lines.next() else {
            return;
        };
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("GET").to_string();
        let target = parts.next().unwrap_or("/").to_string();

        let mut content_length: usize = 0;
        let mut want_close = false;
        let mut user_agent = String::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim();
                let vl = v.trim();
                if kl.eq_ignore_ascii_case("content-length") {
                    content_length = vl.parse::<usize>().unwrap_or(0);
                } else if kl.eq_ignore_ascii_case("connection")
                    && vl.eq_ignore_ascii_case("close")
                {
                    want_close = true;
                } else if kl.eq_ignore_ascii_case("user-agent") {
                    user_agent = vl.to_string();
                }
            }
        }
        let peer_name = parse_device_name(&user_agent);
        let already_body = &buf[header_end..];

        if server_running.load(Ordering::Acquire) && target != "/favicon.ico" {
            let mut changed = false;
            if let Ok(mut st) = state.lock() {
                if !st.snapshot.peer_connected {
                    st.snapshot.peer_connected = true;
                    changed = true;
                }
                if st.snapshot.peer_name != peer_name && !user_agent.is_empty() {
                    st.snapshot.peer_name = peer_name.clone();
                    changed = true;
                }
                if st.snapshot.peer_ip != peer_ip {
                    st.snapshot.peer_ip = peer_ip.clone();
                    changed = true;
                }
            }
            if changed {
                revision.fetch_add(1, Ordering::Release);
            }
        }

        // Fast-path Keep-Alive endpoints (zero TCP handshake / thread spawn per touch event)
        if method == "POST" && target.starts_with("/remote/input") {
            let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
            let req_pin = remote_pc::parse_query_param(query, "pin").unwrap_or("");
            let pin_ok = remote_enabled.load(Ordering::Acquire)
                && state
                    .lock()
                    .map(|s| {
                        !s.denied_ips.contains(&peer_ip)
                            && !s.snapshot.remote_pin.is_empty()
                            && s.snapshot.remote_pin == req_pin
                    })
                    .unwrap_or(false);

            let cap = content_length.min(16 * 1024);
            let mut body = Vec::with_capacity(cap);
            let init_take = already_body.len().min(cap);
            body.extend_from_slice(&already_body[..init_take]);
            if already_body.len() > cap {
                carry.extend_from_slice(&already_body[cap..]);
            }
            let mut remaining = cap.saturating_sub(init_take);
            while remaining > 0 {
                let to_read = remaining.min(tmp.len());
                match stream.read(&mut tmp[..to_read]) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        body.extend_from_slice(&tmp[..n]);
                        remaining -= n;
                    }
                }
            }

            if !pin_ok {
                let _ = stream.write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden",
                );
                return;
            }

            let body_text = String::from_utf8_lossy(&body);
            remote_pc::execute_remote_input(query, &body_text);
            let resp: &[u8] = if want_close {
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK"
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: keep-alive\r\nKeep-Alive: timeout=15, max=1000\r\n\r\nOK"
            };
            if stream.write_all(resp).is_err() || want_close {
                return;
            }
            continue;
        }

        handle_http_once(
            stream,
            &method,
            &target,
            content_length,
            already_body,
            &peer_ip,
            &peer_name,
            state,
            revision,
            remote_enabled,
            server_running,
            transfer_cancel,
        );
        return;
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_http_once(
    mut stream: TcpStream,
    method: &str,
    target: &str,
    content_length: usize,
    already_body: &[u8],
    peer_ip: &str,
    peer_name: &str,
    state: Arc<Mutex<SharedState>>,
    revision: Arc<AtomicU64>,
    remote_enabled: Arc<AtomicBool>,
    server_running: Arc<AtomicBool>,
    transfer_cancel: Arc<AtomicBool>,
) {
    if method == "GET" && (target == "/api/ping" || target.starts_with("/api/ping?")) {
        let mut recovered = false;
        if let Ok(mut st) = state.lock() {
            if st.snapshot.async_state == 5 {
                st.snapshot.async_state = 1;
                recovered = true;
            }
        }
        if recovered {
            revision.fetch_add(1, Ordering::Release);
        }
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
        );
        return;
    }

    if method == "GET" && (target == "/remote/pin-focus" || target.starts_with("/remote/pin-focus?")) {
        let denied = state
            .lock()
            .map(|mut st| {
                if st.denied_ips.contains(peer_ip) {
                    return true;
                }
                if st.snapshot.async_state != 3 {
                    st.pending_peer_ip = peer_ip.to_string();
                    st.snapshot.peer_name = peer_name.to_string();
                    st.snapshot.peer_ip = peer_ip.to_string();
                    st.snapshot.async_state = 2; // State 2: Đang xác thực PIN (mc_13 / exp_46)
                }
                false
            })
            .unwrap_or(false);
        revision.fetch_add(1, Ordering::Release);
        let (status_line, body) = if denied {
            (
                "HTTP/1.1 403 Forbidden",
                "{\"ok\":false,\"denied\":true,\"err\":\"PC đã từ chối kết nối từ thiết bị này\"}",
            )
        } else {
            ("HTTP/1.1 200 OK", "{\"ok\":true,\"denied\":false}")
        };
        let resp = format!(
            "{status_line}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "GET" && (target == "/" || target.starts_with("/?")) {
        let html = build_lan_html(&state, false);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "GET" && (target == "/remote" || target.starts_with("/remote?")) {
        let html = build_lan_html(&state, true);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "GET" && (target == "/remote/live" || target.starts_with("/remote/live?")) {
        let html = remote_pc::build_remote_html();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "GET" && target.starts_with("/remote/verify") {
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let req_pin = remote_pc::parse_query_param(query, "pin").unwrap_or("");
        let enabled = remote_enabled.load(Ordering::Acquire);

        enum VerifyOutcome {
            Ok,
            Denied,
            RemoteOff,
            WrongPin(u8),
        }

        let outcome = if !enabled {
            VerifyOutcome::RemoteOff
        } else if let Ok(mut st) = state.lock() {
            if st.denied_ips.contains(peer_ip) {
                VerifyOutcome::Denied
            } else if !st.snapshot.remote_pin.is_empty() && st.snapshot.remote_pin == req_pin {
                st.pin_attempts.remove(peer_ip);
                st.pending_peer_ip.clear();
                st.snapshot.peer_connected = true;
                st.snapshot.peer_name = peer_name.to_string();
                st.snapshot.peer_ip = peer_ip.to_string();
                if st.snapshot.async_state == 2 {
                    st.snapshot.async_state = 1;
                }
                VerifyOutcome::Ok
            } else {
                let entry = st.pin_attempts.entry(peer_ip.to_string()).or_insert(0);
                *entry = entry.saturating_add(1).min(5);
                let tries = *entry;
                st.pending_peer_ip = peer_ip.to_string();
                st.snapshot.peer_name = peer_name.to_string();
                st.snapshot.peer_ip = peer_ip.to_string();
                st.snapshot.async_state = 2; // Keep State 2 active while user retries PIN
                VerifyOutcome::WrongPin(tries)
            }
        } else {
            VerifyOutcome::WrongPin(1)
        };
        revision.fetch_add(1, Ordering::Release);

        match outcome {
            VerifyOutcome::Ok => {
                let vol = crate::features::devices::module::audio::query_audio_snapshot().volume_pct;
                let body = format!("{{\"ok\":true,\"vol\":{vol}}}");
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
            VerifyOutcome::Denied => {
                let body = "{\"ok\":false,\"denied\":true,\"err\":\"PC đã từ chối kết nối từ thiết bị này\"}";
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
            VerifyOutcome::RemoteOff => {
                let body = "{\"ok\":false,\"err\":\"Remote PC đang tắt trên Dynamic Island\"}";
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
            VerifyOutcome::WrongPin(attempt) => {
                let body = format!(
                    "{{\"ok\":false,\"attempt\":{attempt},\"max\":5,\"err\":\"Mã PIN không đúng · Thử lại (lần {attempt}/5)\"}}"
                );
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
        return;
    }

    if method == "GET" && target.starts_with("/remote/stream") {
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let req_pin = remote_pc::parse_query_param(query, "pin").unwrap_or("");
        let pin_ok = remote_enabled.load(Ordering::Acquire)
            && state
                .lock()
                .map(|s| {
                    !s.denied_ips.contains(peer_ip)
                        && !s.snapshot.remote_pin.is_empty()
                        && s.snapshot.remote_pin == req_pin
                })
                .unwrap_or(false);
        if !pin_ok {
            let _ = stream.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden",
            );
            return;
        }
        let max_w = remote_pc::parse_query_param(query, "w")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(900);
        let quality = remote_pc::parse_query_param(query, "q")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(62);
        remote_pc::stream_mjpeg(stream, remote_enabled, server_running, max_w, quality);
        return;
    }

    if method == "POST" && target.starts_with("/remote/input") {
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let req_pin = remote_pc::parse_query_param(query, "pin").unwrap_or("");
        let pin_ok = remote_enabled.load(Ordering::Acquire)
            && state
                .lock()
                .map(|s| {
                    !s.denied_ips.contains(peer_ip)
                        && !s.snapshot.remote_pin.is_empty()
                        && s.snapshot.remote_pin == req_pin
                })
                .unwrap_or(false);
        if !pin_ok {
            let _ = stream.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden",
            );
            return;
        }

        let cap = content_length.min(16 * 1024);
        let mut body = Vec::with_capacity(cap);
        let init_take = already_body.len().min(cap);
        body.extend_from_slice(&already_body[..init_take]);
        let mut remaining = cap.saturating_sub(init_take);
        let mut chunk = [0u8; 2048];
        while remaining > 0 {
            let to_read = remaining.min(chunk.len());
            match stream.read(&mut chunk[..to_read]) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    body.extend_from_slice(&chunk[..n]);
                    remaining -= n;
                }
            }
        }
        let body_text = String::from_utf8_lossy(&body);
        remote_pc::execute_remote_input(query, &body_text);
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
        );
        return;
    }

    if method == "GET" && target.starts_with("/download/") {
        let id = target
            .trim_start_matches("/download/")
            .split('?')
            .next()
            .unwrap_or("")
            .parse::<usize>()
            .unwrap_or(0);
        let file_opt = state
            .lock()
            .ok()
            .and_then(|s| s.shared_files.iter().find(|f| f.id == id).cloned());

        if let Some(sf) = file_opt {
            if let Ok(mut file) = std::fs::File::open(&sf.path) {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sf.name.replace('"', "_"),
                    sf.size_bytes
                );
                if stream.write_all(hdr.as_bytes()).is_ok() {
                    transfer_cancel.store(false, Ordering::Release);
                    let t0 = Instant::now();
                    let mut last_ui = Instant::now() - Duration::from_millis(200);
                    let mut sent: u64 = 0;
                    let total = sf.size_bytes.max(1);
                    let mut buf = [0u8; 65536];
                    let mut failed = false;
                    let mut cancelled = false;

                    loop {
                        if transfer_cancel.load(Ordering::Acquire)
                            || !server_running.load(Ordering::Acquire)
                        {
                            cancelled = true;
                            break;
                        }
                        match file.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                if stream.write_all(&buf[..n]).is_err() {
                                    failed = true;
                                    break;
                                }
                                sent += n as u64;
                                if last_ui.elapsed() >= Duration::from_millis(80) || sent >= total {
                                    last_ui = Instant::now();
                                    let pct = ((sent * 100) / total).min(100) as i32;
                                    let dt = t0.elapsed().as_secs_f64().max(0.05);
                                    let bps = sent as f64 / dt;
                                    let spd = format_speed(bps);
                                    let eta = format_eta(total.saturating_sub(sent), bps);
                                    if let Ok(mut st) = state.lock() {
                                        st.snapshot.async_state = 3;
                                        st.snapshot.xfer_pct = pct;
                                        st.snapshot.xfer_title = format!("{} · {}%", sf.name, pct);
                                        st.snapshot.xfer_collapsed_text =
                                            format!("Đang gửi 1 tệp · {}%", pct);
                                        st.snapshot.xfer_speed_text = spd.clone();
                                        st.snapshot.xfer_speed_eta_text = format!("{spd} · {eta}");
                                        st.snapshot.xfer_size_text = format!(
                                            "{} / {}",
                                            format_size(sent),
                                            format_size(sf.size_bytes)
                                        );
                                    }
                                    revision.fetch_add(1, Ordering::Release);
                                }
                            }
                            Err(_) => {
                                failed = true;
                                break;
                            }
                        }
                    }

                    if let Ok(mut st) = state.lock() {
                        if cancelled {
                            st.snapshot.async_state = if st.snapshot.running { 1 } else { 0 };
                        } else if failed {
                            st.snapshot.async_state = 5;
                            st.snapshot.error_title = format!("Mất kết nối với {peer_name}");
                            st.snapshot.error_sub = format!(
                                "Gián đoạn khi gửi {} · Kiểm tra Wi-Fi",
                                sf.name
                            );
                        } else {
                            let sz = format_size(sf.size_bytes);
                            st.snapshot.async_state = 4;
                            st.snapshot.done_title = "Đã truyền hoàn tất 1 tệp".to_string();
                            st.snapshot.done_sub = format!("{sz} · Tới {peer_name}");
                            st.snapshot.done_collapsed_text = format!("Đã gửi xong 1 tệp ({sz})");
                        }
                    }
                    revision.fetch_add(1, Ordering::Release);
                }
                return;
            }
        }
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found");
        return;
    }

    if method == "POST" && target.starts_with("/upload") {
        let content_len_u64 = content_length as u64;
        if content_len_u64 > MAX_LAN_UPLOAD_BYTES {
            let _ = stream.write_all(
                b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 16\r\nConnection: close\r\n\r\nFile exceeds 4GB",
            );
            return;
        }
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let raw_name = remote_pc::parse_query_param(query, "name").unwrap_or("file.bin");
        let file_idx = remote_pc::parse_query_param(query, "idx")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        let file_total = remote_pc::parse_query_param(query, "total")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1)
            .max(file_idx);

        let safe_name = sanitize_filename(raw_name);
        let dest_dir = LanTransferServer::downloads_dir();
        if let Some(free) = platform::available_disk_space_bytes(&dest_dir) {
            if free < content_len_u64.saturating_add(MIN_UPLOAD_FREE_HEADROOM) {
                let _ = stream.write_all(
                    b"HTTP/1.1 507 Insufficient Storage\r\nContent-Length: 14\r\nConnection: close\r\n\r\nLow disk space",
                );
                return;
            }
        }

        let mut dest_path = dest_dir.join(&safe_name);
        if dest_path.exists() {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            dest_path = dest_dir.join(format!("{}_{}", ts, safe_name));
        }

        if let Ok(mut file) = std::fs::File::create(&dest_path) {
            transfer_cancel.store(false, Ordering::Release);
            let t0 = Instant::now();
            let mut last_ui = Instant::now() - Duration::from_millis(200);
            let mut received: u64 = 0;
            let total_u64 = content_len_u64.max(1);
            let mut remaining = content_length;
            let mut write_ok = true;
            let mut cancelled = false;

            let mut update_xfer = |done: u64, force: bool, last: &mut Instant| {
                if !force && last.elapsed() < Duration::from_millis(80) {
                    return;
                }
                *last = Instant::now();
                let pct = ((done * 100) / total_u64).min(100) as i32;
                let dt = t0.elapsed().as_secs_f64().max(0.05);
                let bps = done as f64 / dt;
                let spd = format_speed(bps);
                let eta = format_eta(total_u64.saturating_sub(done), bps);
                let batch_lbl = if file_total > 1 {
                    format!(" ({file_idx}/{file_total} tệp)")
                } else {
                    String::new()
                };
                if let Ok(mut st) = state.lock() {
                    st.snapshot.async_state = 3;
                    st.snapshot.xfer_pct = pct;
                    st.snapshot.xfer_title = format!("{safe_name}{batch_lbl} · {pct}%");
                    st.snapshot.xfer_collapsed_text = if file_total > 1 {
                        format!("Đang nhận {file_idx}/{file_total} tệp · {pct}%")
                    } else {
                        format!("Đang nhận {safe_name} · {pct}%")
                    };
                    st.snapshot.xfer_speed_text = spd.clone();
                    st.snapshot.xfer_speed_eta_text = format!("{spd} · {eta}");
                    st.snapshot.xfer_size_text =
                        format!("{} / {}", format_size(done), format_size(content_len_u64));
                }
                revision.fetch_add(1, Ordering::Release);
            };

            let init_take = already_body.len().min(remaining);
            if init_take > 0 {
                if file.write_all(&already_body[..init_take]).is_err() {
                    write_ok = false;
                } else {
                    remaining -= init_take;
                    received += init_take as u64;
                    update_xfer(received, true, &mut last_ui);
                }
            }
            let mut chunk = [0u8; 65536];
            while write_ok && remaining > 0 {
                if transfer_cancel.load(Ordering::Acquire)
                    || !server_running.load(Ordering::Acquire)
                {
                    cancelled = true;
                    break;
                }
                let to_read = remaining.min(chunk.len());
                match stream.read(&mut chunk[..to_read]) {
                    Ok(0) | Err(_) => {
                        write_ok = false;
                        break;
                    }
                    Ok(n) => {
                        if file.write_all(&chunk[..n]).is_err() {
                            write_ok = false;
                            break;
                        }
                        remaining -= n;
                        received += n as u64;
                        update_xfer(received, false, &mut last_ui);
                    }
                }
            }
            if write_ok && !cancelled {
                write_ok = file.flush().is_ok();
            }
            drop(file);

            if cancelled {
                let _ = std::fs::remove_file(&dest_path);
                if let Ok(mut st) = state.lock() {
                    st.snapshot.async_state = if st.snapshot.running { 1 } else { 0 };
                }
                revision.fetch_add(1, Ordering::Release);
                let _ = stream.write_all(
                    b"HTTP/1.1 499 Cancelled\r\nContent-Length: 9\r\nConnection: close\r\n\r\nCancelled",
                );
                return;
            }

            // Delete truncated or failed uploads so partial files never accumulate on disk
            if !write_ok || remaining > 0 {
                let _ = std::fs::remove_file(&dest_path);
                if let Ok(mut st) = state.lock() {
                    st.snapshot.async_state = 5; // State 5: Mất kết nối / Lỗi truyền (mc_5z / exp_68)
                    st.snapshot.error_title = format!("Mất kết nối với {peer_name}");
                    st.snapshot.error_sub = format!(
                        "Gián đoạn khi nhận {safe_name} · Kiểm tra Wi-Fi"
                    );
                }
                revision.fetch_add(1, Ordering::Release);
                let _ = stream.write_all(
                    b"HTTP/1.1 507 Insufficient Storage\r\nContent-Length: 13\r\nConnection: close\r\n\r\nUpload failed",
                );
                return;
            }

            if let Ok(mut st) = state.lock() {
                st.snapshot.received_count += 1;
                st.snapshot.last_received_file = safe_name.clone();
                st.snapshot.status_text = format!("Đã nhận tệp: {}", safe_name);
                if file_idx >= file_total {
                    let sz = format_size(content_len_u64);
                    st.snapshot.async_state = 4; // State 4: Truyền hoàn tất (mc_5c / exp_5n)
                    st.snapshot.done_title = format!("Đã truyền hoàn tất {file_total} tệp");
                    st.snapshot.done_sub = format!("{sz} · Từ {peer_name}");
                    st.snapshot.done_collapsed_text =
                        format!("Đã nhận xong {file_total} tệp ({sz})");
                }
            }
            revision.fetch_add(1, Ordering::Release);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK");
            return;
        }
        let _ = stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\nConnection: close\r\n\r\nError");
        return;
    }

    if method == "POST" && target == "/text" {
        let cap = content_length.min(128 * 1024);
        let mut body = Vec::with_capacity(cap);
        let init_take = already_body.len().min(cap);
        body.extend_from_slice(&already_body[..init_take]);
        let mut remaining = cap.saturating_sub(init_take);
        let mut chunk = [0u8; 4096];
        while remaining > 0 {
            let to_read = remaining.min(chunk.len());
            match stream.read(&mut chunk[..to_read]) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    body.extend_from_slice(&chunk[..n]);
                    remaining -= n;
                }
            }
        }
        let text = String::from_utf8_lossy(&body).trim().to_string();
        if !text.is_empty() {
            if let Ok(mut st) = state.lock() {
                st.snapshot.received_count += 1;
                st.snapshot.last_received_text = text;
                st.snapshot.status_text = "Received text from LAN device".to_string();
            }
            revision.fetch_add(1, Ordering::Release);
        }
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK");
        return;
    }

    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found");
}

fn build_lan_html(state: &Arc<Mutex<SharedState>>, start_remote: bool) -> String {
    let (files, shared_text, url_display, remote_on) = state
        .lock()
        .map(|s| {
            (
                s.shared_files.clone(),
                s.shared_text.clone(),
                s.snapshot.url.clone(),
                s.snapshot.remote_enabled,
            )
        })
        .unwrap_or_default();

    let pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".to_string());
    let host_label = url_display
        .strip_prefix("http://")
        .unwrap_or(&url_display)
        .to_string();

    let mut files_html = String::new();
    let mut download_urls = String::new();
    if files.is_empty() {
        files_html.push_str(
            "<div class='empty-row'>Chưa có tệp nào được chia sẻ từ PC</div>",
        );
    } else {
        for f in &files {
            files_html.push_str(&format!(
                "<div class='fitem'><div class='ftop'><div class='fl'><div class='fico'><svg viewBox='0 0 24 24'><path d='M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z'/><polyline points='14 2 14 8 20 8'/></svg></div><div class='fmeta'><div class='fname'>{}</div><div class='fsub'>PC &rarr; ĐT &middot; {}</div></div></div><a class='dl-btn' href='/download/{}' download>Tải về</a></div></div>",
                html_escape(&f.name),
                format_size(f.size_bytes),
                f.id
            ));
            download_urls.push_str(&format!("'/download/{}',", f.id));
        }
    }

    let clip_html = if shared_text.is_empty() {
        String::new()
    } else {
        format!(
            "<div class='card'><div class='sec-hdr'><span>CLIPBOARD TỪ PC</span><button class='pill-sm' onclick='copyPcClip()'>Copy</button></div><pre id='pcclip'>{}</pre></div>",
            html_escape(&shared_text)
        )
    };

    let init_tab = if start_remote { "remote" } else { "files" };
    let remote_flag = if remote_on { "true" } else { "false" };

    format!(
        r##"<!doctype html><html lang="vi"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no"><title>GlassIsland · {pc_name}</title>
<style>
:root{{--bg:#040405;--card:#121215;--b1:rgba(255,255,255,.08);--b2:rgba(255,255,255,.14);--t1:#ffffff;--t2:#a1a1aa;--t3:#71717a}}
*{{box-sizing:border-box;-webkit-tap-highlight-color:transparent}}
html,body{{margin:0;padding:0;background:var(--bg);color:var(--t1);font-family:-apple-system,BlinkMacSystemFont,'Inter','Segoe UI',sans-serif;min-height:100vh}}
.app{{max-width:430px;margin:0 auto;padding:14px 16px 28px;display:flex;flex-direction:column;gap:14px}}
.topbar{{height:34px;padding:0 12px;border-radius:999px;background:var(--card);border:1px solid var(--b1);display:flex;align-items:center;justify-content:space-between;font-size:11px}}
.topbar-l{{display:flex;align-items:center;gap:6px;color:var(--t2);font-weight:500}}
.dot{{width:6px;height:6px;border-radius:50%;background:#fff;display:inline-block}}
.topbar-r{{color:var(--t3);font-weight:600;font-size:10px}}
.seg{{display:flex;gap:4px;padding:4px;border-radius:999px;background:var(--card);border:1px solid var(--b1)}}
.seg button{{flex:1;height:34px;border-radius:999px;border:0;background:transparent;color:var(--t2);font-size:12px;font-weight:600;display:flex;align-items:center;justify-content:center;gap:6px;cursor:pointer;transition:.15s}}
.seg button.active{{background:#fff;color:#040405;font-weight:700}}
.seg svg{{width:14px;height:14px;stroke:currentColor;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}}
.hidden{{display:none!important}}
/* Upload Zone */
.upzone{{padding:18px 16px;border-radius:18px;background:rgba(255,255,255,.03);border:1px dashed rgba(255,255,255,.22);display:flex;flex-direction:column;align-items:center;gap:10px;text-align:center}}
.up-ico{{width:42px;height:42px;border-radius:999px;background:rgba(255,255,255,.08);display:flex;align-items:center;justify-content:center}}
.up-ico svg{{width:18px;height:18px;stroke:#fff;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}}
.up-title{{font-size:13px;font-weight:600}}
.cta-white{{width:100%;height:38px;border-radius:999px;border:0;background:#fff;color:#040405;font-size:12.5px;font-weight:700;cursor:pointer;display:flex;align-items:center;justify-content:center;gap:6px}}
.cta-white:active{{opacity:.85}}
/* Section & Cards */
.sec-hdr{{display:flex;align-items:center;justify-content:space-between;font-size:10px;font-weight:600;color:var(--t2);letter-spacing:.4px;margin-bottom:6px}}
.card{{background:var(--card);border:1px solid var(--b1);border-radius:16px;padding:12px}}
.fitem{{background:var(--card);border:1px solid var(--b1);border-radius:14px;padding:11px;display:flex;flex-direction:column;gap:8px;margin-bottom:8px}}
.ftop{{display:flex;align-items:center;justify-content:space-between;gap:10px}}
.fl{{display:flex;align-items:center;gap:10px;min-width:0;flex:1}}
.fico{{width:34px;height:34px;border-radius:10px;background:rgba(255,255,255,.07);display:flex;align-items:center;justify-content:center;flex-shrink:0}}
.fico svg{{width:16px;height:16px;stroke:#fff;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}}
.fmeta{{min-width:0;flex:1}}
.fname{{font-size:12px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.fsub{{font-size:10px;color:var(--t3);margin-top:2px}}
.dl-btn{{padding:6px 12px;border-radius:999px;background:#fff;color:#040405;font-size:10.5px;font-weight:700;text-decoration:none;flex-shrink:0}}
.pct-pill{{padding:5px 10px;border-radius:999px;background:rgba(255,255,255,.09);color:#fff;font-size:10px;font-weight:700}}
.ptrack{{width:100%;height:4px;border-radius:999px;background:rgba(255,255,255,.12);overflow:hidden}}
.pfill{{height:100%;border-radius:999px;background:#fff;width:0%;transition:width .12s}}
.empty-row{{padding:16px;text-align:center;color:var(--t3);font-size:12px;background:var(--card);border:1px solid var(--b1);border-radius:14px}}
.clip-row{{display:flex;gap:8px}}
.clip-in{{flex:1;height:36px;border-radius:10px;border:1px solid var(--b2);background:#09090b;color:#fff;padding:0 12px;font-size:12.5px;outline:none}}
.clip-send{{height:36px;padding:0 14px;border-radius:10px;border:0;background:rgba(255,255,255,.12);color:#fff;font-size:12px;font-weight:600;cursor:pointer}}
.pill-sm{{padding:4px 10px;border-radius:999px;border:0;background:rgba(255,255,255,.12);color:#fff;font-size:10px;font-weight:600;cursor:pointer}}
pre{{margin:6px 0 0;padding:10px;border-radius:10px;background:#09090b;color:var(--t1);font-size:12px;white-space:pre-wrap;word-break:break-word}}
.save-bar{{padding:10px 12px;border-radius:12px;background:var(--card);border:1px solid var(--b1);display:flex;align-items:center;justify-content:space-between;font-size:10.5px;color:var(--t3)}}
.save-bar button{{background:none;border:0;color:#fff;font-size:11px;font-weight:600;cursor:pointer}}
/* PIN Auth Screen */
.pin-wrap{{display:flex;flex-direction:column;align-items:center;gap:18px;padding:12px 0}}
.pin-ico{{width:52px;height:52px;border-radius:16px;background:rgba(255,255,255,.08);border:1px solid var(--b2);display:flex;align-items:center;justify-content:center}}
.pin-ico svg{{width:24px;height:24px;stroke:#fff;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}}
.pin-title{{font-size:19px;font-weight:700;text-align:center}}
.pin-desc{{font-size:12px;color:var(--t2);text-align:center;margin-top:-10px}}
.pin-boxes{{display:flex;gap:10px;justify-content:center}}
.pbox{{width:56px;height:62px;border-radius:16px;background:var(--card);border:1.5px solid var(--b2);display:flex;align-items:center;justify-content:center;font-size:24px;font-weight:700;transition:.12s}}
.pbox.filled{{border-color:#fff}}
.pbox.err{{border:1.5px dashed rgba(255,255,255,.35)}}
@keyframes shake{{0%,100%{{transform:translateX(0)}}20%,60%{{transform:translateX(-6px)}}40%,80%{{transform:translateX(6px)}}}}
.pin-boxes.shake{{animation:shake .28s ease-in-out}}
.pin-notice{{width:100%;padding:8px 10px;border-radius:10px;background:rgba(255,255,255,.05);border:1px solid rgba(255,255,255,.14);display:flex;align-items:center;gap:8px;font-size:11px;font-weight:500;color:#fff}}
.pin-notice svg{{width:14px;height:14px;stroke:#fff;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round;flex-shrink:0}}
.fitem.failed{{border:1px dashed rgba(255,255,255,.22)}}
.done-pill{{padding:5px 11px;border-radius:999px;background:#fff;color:#040405;font-size:10px;font-weight:700;flex-shrink:0}}
.retry-pill{{padding:5px 11px;border-radius:999px;border:0;background:rgba(255,255,255,.14);color:#fff;font-size:10px;font-weight:600;cursor:pointer;flex-shrink:0}}
.retry-pill:active{{background:rgba(255,255,255,.24)}}
.kpad{{width:100%;display:grid;grid-template-columns:repeat(3,1fr);gap:8px}}
.kbtn{{height:48px;border-radius:14px;background:var(--card);border:1px solid var(--b1);color:#fff;font-size:18px;font-weight:600;cursor:pointer}}
.kbtn:active{{background:rgba(255,255,255,.15)}}
/* Remote PC Screen + Disconnected Lock Overlay (asMob_7n mac_7j) */
.tp-wrap{{position:relative}}
.touchpad{{height:220px;border-radius:20px;background:var(--card);border:1px solid var(--b2);padding:14px 16px;display:flex;flex-direction:column;justify-content:space-between;align-items:center;touch-action:none;user-select:none}}
.tp-overlay{{position:absolute;inset:0;border-radius:20px;background:rgba(9,9,11,.92);border:1.2px dashed rgba(255,255,255,.24);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;padding:16px;text-align:center;z-index:20}}
.tp-overlay svg{{width:22px;height:22px;stroke:#fff;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}}
.tp-ov-t1{{font-size:12px;font-weight:600;color:#fff}}
.tp-ov-t2{{font-size:10px;color:var(--t3)}}
.tp-ov-btn{{margin-top:2px;padding:6px 14px;border-radius:999px;border:0;background:#fff;color:#040405;font-size:11px;font-weight:700;cursor:pointer}}
.tp-ov-btn:active{{opacity:.85}}
.tp-top{{width:100%;display:flex;justify-content:space-between;font-size:10px;color:var(--t2);font-weight:600}}
.tp-mid{{display:flex;flex-direction:column;align-items:center;gap:6px;color:var(--t3);font-size:11px;pointer-events:none}}
.tp-mid svg{{width:24px;height:24px;stroke:var(--t2);fill:none;stroke-width:1.8}}
.mbtns{{display:flex;gap:8px}}
.mbtn{{flex:1;height:40px;border-radius:12px;background:rgba(255,255,255,.08);border:1px solid var(--b2);color:#fff;font-size:12px;font-weight:600;cursor:pointer}}
.mbtn:active{{background:rgba(255,255,255,.18)}}
.med-card{{background:var(--card);border:1px solid var(--b1);border-radius:16px;padding:12px;display:flex;flex-direction:column;gap:10px}}
.med-top{{display:flex;align-items:center;justify-content:space-between}}
.med-ctrls{{display:flex;align-items:center;gap:12px}}
.ic-btn{{width:28px;height:28px;border-radius:999px;border:0;background:transparent;color:#fff;display:flex;align-items:center;justify-content:center;cursor:pointer}}
.ic-btn.play{{background:#fff;color:#040405}}
.ic-btn svg{{width:14px;height:14px;stroke:currentColor;fill:none;stroke-width:2.2;stroke-linecap:round;stroke-linejoin:round}}
.vol-row{{display:flex;align-items:center;gap:8px}}
.vol-row input[type=range]{{flex:1;accent-color:#fff;height:4px}}
.qgrid{{display:grid;grid-template-columns:repeat(3,1fr);gap:8px}}
.qbtn{{height:48px;border-radius:12px;background:var(--card);border:1px solid var(--b1);color:var(--t2);font-size:10px;font-weight:600;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;cursor:pointer}}
.qbtn:active{{background:rgba(255,255,255,.12);color:#fff}}
.qbtn.danger{{border-color:rgba(255,255,255,.22)}}
.qbtn svg{{width:14px;height:14px;stroke:#fff;fill:none;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}}
.toast{{position:fixed;bottom:18px;left:50%;transform:translateX(-50%);background:#fff;color:#040405;padding:8px 16px;border-radius:999px;font-size:12px;font-weight:700;opacity:0;pointer-events:none;transition:.2s}}
.toast.show{{opacity:1}}
</style></head><body>
<div class="app">
  <div class="topbar">
    <div class="topbar-l"><span class="dot"></span><span>{host_label}</span></div>
    <div class="topbar-r">{pc_name} &middot; LAN</div>
  </div>

  <div class="seg">
    <button id="tab-files" class="active" onclick="switchTab('files')">
      <svg viewBox="0 0 24 24"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>
      Gửi File
    </button>
    <button id="tab-remote" onclick="switchTab('remote')">
      <svg viewBox="0 0 24 24"><rect x="5" y="2" width="14" height="20" rx="7"/><line x1="12" y1="6" x2="12" y2="10"/></svg>
      Remote PC
    </button>
  </div>

  <!-- TAB 1: GỬI & NHẬN FILE -->
  <div id="view-files" style="display:flex;flex-direction:column;gap:12px">
    <div class="upzone">
      <div class="up-ico"><svg viewBox="0 0 24 24"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg></div>
      <div class="up-title">Gửi ảnh, video hoặc tệp lên PC</div>
      <input id="file-in" type="file" multiple class="hidden" onchange="uploadFiles(this.files)">
      <button class="cta-white" onclick="document.getElementById('file-in').click()">+ Chọn tệp từ điện thoại</button>
    </div>

    <div class="card">
      <div class="sec-hdr"><span>GỬI VĂN BẢN / LINK LÊN PC</span></div>
      <div class="clip-row">
        <input id="txt-in" class="clip-in" placeholder="Dán liên kết hoặc ghi chú...">
        <button class="clip-send" onclick="sendTxt()">Gửi</button>
      </div>
    </div>

    {clip_html}

    <div>
      <div class="sec-hdr"><span>TRUYỀN 2 CHIỀU (LAN)</span><span id="spd-txt">Wi-Fi LAN</span></div>
      <div id="up-list"></div>
      <div id="pc-files">{files_html}</div>
    </div>

    <div class="save-bar">
      <span>Lưu trên PC: Downloads\GlassIsland</span>
      <button onclick="downloadAll()">Tải tất cả</button>
    </div>
  </div>

  <!-- TAB 2A: XÁC THỰC PIN LAN -->
  <div id="view-pin" class="pin-wrap hidden">
    <div class="pin-ico"><svg viewBox="0 0 24 24"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg></div>
    <div class="pin-title">Kết nối với {pc_name}</div>
    <div class="pin-desc" id="pin-desc">Nhập mã PIN 4 số hiển thị dưới mã QR trên Dynamic Island</div>
    <div class="pin-boxes" id="pin-boxes">
      <div class="pbox" id="pb0"></div>
      <div class="pbox" id="pb1"></div>
      <div class="pbox" id="pb2"></div>
      <div class="pbox" id="pb3"></div>
    </div>
    <div class="pin-notice hidden" id="pin-notice">
      <svg viewBox="0 0 24 24"><path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>
      <span id="pin-err"></span>
    </div>
    <div class="kpad">
      <button class="kbtn" onclick="pinKey('1')">1</button>
      <button class="kbtn" onclick="pinKey('2')">2</button>
      <button class="kbtn" onclick="pinKey('3')">3</button>
      <button class="kbtn" onclick="pinKey('4')">4</button>
      <button class="kbtn" onclick="pinKey('5')">5</button>
      <button class="kbtn" onclick="pinKey('6')">6</button>
      <button class="kbtn" onclick="pinKey('7')">7</button>
      <button class="kbtn" onclick="pinKey('8')">8</button>
      <button class="kbtn" onclick="pinKey('9')">9</button>
      <button class="kbtn" onclick="pinClr()">C</button>
      <button class="kbtn" onclick="pinKey('0')">0</button>
      <button class="kbtn" onclick="pinBk()">⌫</button>
    </div>
    <button class="cta-white" onclick="verifyPin()">Xác nhận kết nối</button>
  </div>

  <!-- TAB 2B: REMOTE PC -->
  <div id="view-remote" class="hidden" style="display:flex;flex-direction:column;gap:10px">
    <div class="tp-wrap">
      <div class="touchpad" id="tp">
        <div class="tp-top"><span id="tp-lat">TOUCHPAD · Sẵn sàng</span><span>2 ngón: Cuộn</span></div>
        <div class="tp-mid">
          <svg viewBox="0 0 24 24"><path d="M3 3l7.07 16.97 2.51-7.39 7.39-2.51L3 3z"/></svg>
          <span>Vuốt để di chuyển · Chạm để click</span>
        </div>
        <div style="height:1px"></div>
      </div>
      <div class="tp-overlay hidden" id="tp-overlay">
        <svg viewBox="0 0 24 24"><path d="M12 20h.01"/><path d="M8.5 16.429a5 5 0 0 1 7 0"/><path d="M5 12.859a10 10 0 0 1 5.17-2.69"/><path d="M19 12.859a10 10 0 0 0-2.007-1.523"/><path d="M2 8.82a15 15 0 0 1 4.177-2.643"/><path d="M22 8.82a15 15 0 0 0-11.288-3.764"/><path d="m2 2 20 20"/></svg>
        <div class="tp-ov-t1" id="tp-ov-title">Đang kết nối lại {pc_name}... (1/5)</div>
        <div class="tp-ov-t2">Đã khóa Touchpad để tránh chạm nhầm</div>
        <button class="tp-ov-btn" onclick="manualReconnect()">Thử lại ngay</button>
      </div>
    </div>

    <div class="mbtns">
      <button class="mbtn" onclick="sendInput('act=click&btn=left')">Chuột trái</button>
      <button class="mbtn" onclick="sendInput('act=click&btn=right')">Chuột phải</button>
    </div>

    <div id="kb-box" class="card hidden">
      <div class="clip-row">
        <input id="kb-in" class="clip-in" placeholder="Nhập chữ gõ thẳng lên PC...">
        <button class="clip-send" onclick="sendKbText()">Gõ</button>
        <button class="clip-send" onclick="sendInput('act=key&k=enter')">↵</button>
      </div>
    </div>

    <div class="med-card">
      <div class="med-top">
        <span style="font-size:11.5px;font-weight:600">Media &amp; Âm lượng</span>
        <div class="med-ctrls">
          <button class="ic-btn" onclick="sendInput('act=key&k=prev')"><svg viewBox="0 0 24 24"><polygon points="19 20 9 12 19 4 19 20"/><line x1="5" y1="19" x2="5" y2="5"/></svg></button>
          <button class="ic-btn play" onclick="sendInput('act=key&k=play')"><svg viewBox="0 0 24 24"><polygon points="6 4 20 12 6 20 6 4"/></svg></button>
          <button class="ic-btn" onclick="sendInput('act=key&k=next')"><svg viewBox="0 0 24 24"><polygon points="5 4 15 12 5 20 5 4"/><line x1="19" y1="5" x2="19" y2="19"/></svg></button>
        </div>
      </div>
      <div class="vol-row">
        <button class="ic-btn" onclick="sendInput('act=key&k=mute')" style="width:22px;height:22px;color:var(--t2)"><svg viewBox="0 0 24 24"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg></button>
        <input id="vol-sl" type="range" min="0" max="100" value="50" oninput="onVol(this.value)">
        <span id="vol-lbl" style="font-size:10.5px;color:var(--t2);font-weight:600;width:30px;text-align:right">50%</span>
      </div>
    </div>

    <div class="qgrid">
      <button class="qbtn" onclick="toggleKb()"><svg viewBox="0 0 24 24"><rect x="2" y="4" width="20" height="16" rx="2"/><path d="M6 8h.01M10 8h.01M14 8h.01M18 8h.01M8 16h8"/></svg>Bàn phím</button>
      <button class="qbtn" onclick="sendInput('act=key&k=alttab')"><svg viewBox="0 0 24 24"><polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/></svg>Alt + Tab</button>
      <button class="qbtn" onclick="sendInput('act=key&k=screenshot')"><svg viewBox="0 0 24 24"><path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"/><circle cx="12" cy="13" r="4"/></svg>Chụp MH</button>
      <button class="qbtn" onclick="confirmPower('lock','Khóa màn hình PC?')"><svg viewBox="0 0 24 24"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>Khóa máy</button>
      <button class="qbtn" onclick="confirmPower('sleep','Đưa PC vào chế độ ngủ?')"><svg viewBox="0 0 24 24"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>Ngủ PC</button>
      <button class="qbtn danger" onclick="confirmPower('shutdown','Tắt nguồn PC ngay lập tức?')"><svg viewBox="0 0 24 24"><path d="M18.36 6.64a9 9 0 1 1-12.73 0"/><line x1="12" y1="2" x2="12" y2="12"/></svg>Tắt nguồn</button>
    </div>

    <a class="save-bar" href="/remote/live" style="text-decoration:none;color:var(--t2)">
      <span>Xem màn hình PC trực tiếp (MJPEG)</span>
      <span style="color:#fff;font-weight:600">Mở &rarr;</span>
    </a>
  </div>
</div>
<div class="toast" id="toast"></div>

<script>
const DL_URLS=[{download_urls}];
const PC_NAME='{pc_name}';
let activeTab='{init_tab}', pinBuf='', verifiedPin=sessionStorage.getItem('dyi_pin')||'', remoteOn={remote_flag};
let pinErrorState=false, wsLocked=false, reconnectTries=0, hbTimer=0;
function toast(m){{const t=document.getElementById('toast');t.textContent=m;t.classList.add('show');setTimeout(()=>t.classList.remove('show'),2000);}}
function showPinNotice(msg,isErr){{
  const box=document.getElementById('pin-notice'), txt=document.getElementById('pin-err');
  if(!msg){{box.classList.add('hidden');pinErrorState=false;renderPin();return;}}
  txt.textContent=msg;box.classList.remove('hidden');pinErrorState=!!isErr;renderPin();
  if(isErr){{const pb=document.getElementById('pin-boxes');pb.classList.remove('shake');void pb.offsetWidth;pb.classList.add('shake');}}
}}
function switchTab(tab){{
  activeTab=tab;
  document.getElementById('tab-files').classList.toggle('active',tab==='files');
  document.getElementById('tab-remote').classList.toggle('active',tab==='remote');
  document.getElementById('view-files').classList.toggle('hidden',tab!=='files');
  const showPin=(tab==='remote'&&!verifiedPin);
  const showRem=(tab==='remote'&&!!verifiedPin);
  document.getElementById('view-pin').classList.toggle('hidden',!showPin);
  document.getElementById('view-remote').classList.toggle('hidden',!showRem);
  if(showPin){{
    fetch('/remote/pin-focus').then(r=>r.json()).then(j=>{{if(j&&j.denied)showPinNotice(j.err||'PC đã từ chối kết nối',true);}}).catch(()=>{{}});
    if(!remoteOn)showPinNotice('Hãy bật "Remote PC: Bật" trên Dynamic Island để lấy mã PIN',false);
  }}
  if(showRem)startHeartbeat(); else stopHeartbeat();
}}
function renderPin(){{for(let i=0;i<4;i++){{const b=document.getElementById('pb'+i);b.textContent=pinBuf[i]||'';b.classList.toggle('filled',!!pinBuf[i]&&!pinErrorState);b.classList.toggle('err',pinErrorState);}}}}
function pinKey(d){{if(pinErrorState){{pinErrorState=false;pinBuf='';}}if(pinBuf.length<4){{pinBuf+=d;renderPin();if(pinBuf.length===4)verifyPin();}}}}
function pinBk(){{pinErrorState=false;pinBuf=pinBuf.slice(0,-1);renderPin();}}
function pinClr(){{pinBuf='';showPinNotice('',false);}}
async function verifyPin(){{
  if(pinBuf.length<4)return;
  showPinNotice('Đang kiểm tra mã PIN...',false);
  try{{
    const r=await fetch('/remote/verify?pin='+encodeURIComponent(pinBuf));
    const j=await r.json().catch(()=>({{ok:false,err:'Lỗi kết nối LAN'}}));
    if(r.ok&&j.ok){{
      verifiedPin=pinBuf;sessionStorage.setItem('dyi_pin',verifiedPin);
      if(typeof j.vol==='number'){{document.getElementById('vol-sl').value=j.vol;document.getElementById('vol-lbl').textContent=j.vol+'%';}}
      showPinNotice('',false);setDisconnected(false);
      switchTab('remote');toast('Đã kết nối Remote PC');
    }}else{{
      showPinNotice(j.err||'Mã PIN không đúng',true);
    }}
  }}catch(_e){{
    showPinNotice('Không thể liên hệ '+PC_NAME+' · Kiểm tra Wi-Fi',true);
  }}
}}
function fmtSz(b){{return b>=1048576?(b/1048576).toFixed(1)+' MB':Math.max(1,Math.round(b/1024))+' KB';}}
function uploadSingleFile(f,row,idx,total){{
  let lastPct=0;
  row.className='fitem';
  row.innerHTML=`<div class="ftop"><div class="fl"><div class="fico"><svg viewBox="0 0 24 24"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg></div><div class="fmeta"><div class="fname"></div><div class="fsub">ĐT &rarr; PC &middot; ${{fmtSz(f.size)}}</div></div></div><div class="pct-pill">0%</div></div><div class="ptrack"><div class="pfill"></div></div>`;
  row.querySelector('.fname').textContent=f.name;
  const pill=row.querySelector('.pct-pill'), bar=row.querySelector('.pfill'), sub=row.querySelector('.fsub'), top=row.querySelector('.ftop'), trk=row.querySelector('.ptrack');
  const xhr=new XMLHttpRequest(), t0=performance.now();
  xhr.open('POST','/upload?name='+encodeURIComponent(f.name)+'&idx='+idx+'&total='+total);
  const markFail=(msg)=>{{
    row.className='fitem failed';
    sub.textContent=msg||('Mất kết nối ở '+lastPct+'% · Nhấn để tiếp tục');
    sub.style.color='var(--t2)';
    if(trk)trk.remove();
    const btn=document.createElement('button');btn.className='retry-pill';btn.textContent='Thử lại';
    btn.onclick=()=>uploadSingleFile(f,row,idx,total);
    pill.replaceWith(btn);
  }};
  xhr.upload.onprogress=e=>{{
    if(!e.lengthComputable)return;
    lastPct=Math.round(e.loaded*100/e.total);
    pill.textContent=lastPct+'%';bar.style.width=lastPct+'%';
    const dt=(performance.now()-t0)/1000;
    if(dt>0.1)document.getElementById('spd-txt').textContent=((e.loaded/1048576)/dt).toFixed(1)+' MB/s';
  }};
  xhr.onload=()=>{{
    if(xhr.status===200){{
      sub.textContent=fmtSz(f.size)+' · Đã lưu vào Tệp';
      if(trk)trk.remove();
      const done=document.createElement('span');done.className='done-pill';done.textContent='Đã xong';
      pill.replaceWith(done);
      toast('Đã gửi '+f.name);
    }}else if(xhr.status===499){{
      markFail('Đã hủy truyền ở '+lastPct+'% · Nhấn để gửi lại');
    }}else{{
      markFail('Lỗi truyền ở '+lastPct+'% · Nhấn để thử lại');
    }}
  }};
  xhr.onerror=()=>markFail();
  xhr.onabort=()=>markFail('Đã gián đoạn ở '+lastPct+'% · Nhấn để tiếp tục');
  xhr.send(f);
}}
function uploadFiles(list){{
  if(!list||!list.length)return;
  const arr=Array.from(list);
  arr.forEach((f,i)=>{{
    const row=document.createElement('div');
    document.getElementById('up-list').prepend(row);
    uploadSingleFile(f,row,i+1,arr.length);
  }});
}}
async function sendTxt(){{
  const el=document.getElementById('txt-in'),v=el.value.trim();if(!v)return;
  try{{
    const r=await fetch('/text',{{method:'POST',body:v}});
    if(r.ok){{el.value='';toast('Đã gửi văn bản lên PC');}}
  }}catch(_e){{toast('Mất kết nối LAN');}}
}}
function copyPcClip(){{navigator.clipboard.writeText(document.getElementById('pcclip').innerText);toast('Đã sao chép');}}
function downloadAll(){{DL_URLS.forEach((u,i)=>setTimeout(()=>{{const a=document.createElement('a');a.href=u;a.download='';a.click();}},i*350));}}
function setDisconnected(lost){{
  wsLocked=lost;
  const ov=document.getElementById('tp-overlay');
  if(!ov)return;
  ov.classList.toggle('hidden',!lost);
  if(lost){{
    reconnectTries=Math.min(5,reconnectTries+1);
    document.getElementById('tp-ov-title').textContent='Đang kết nối lại '+PC_NAME+'... ('+reconnectTries+'/5)';
    const lbl=document.getElementById('tp-lat');if(lbl)lbl.textContent='TOUCHPAD · Mất kết nối';
  }}else{{
    reconnectTries=0;
  }}
}}
async function pingHost(){{
  const ctrl=new AbortController();
  const tid=setTimeout(()=>ctrl.abort(),1800);
  try{{
    const r=await fetch('/api/ping',{{cache:'no-store',signal:ctrl.signal}});
    clearTimeout(tid);
    if(r.ok){{if(wsLocked){{setDisconnected(false);toast('Đã kết nối lại '+PC_NAME);}}return true;}}
  }}catch(_e){{clearTimeout(tid);}}
  setDisconnected(true);
  return false;
}}
function manualReconnect(){{reconnectTries=0;pingHost();}}
function startHeartbeat(){{stopHeartbeat();hbTimer=setInterval(()=>{{if(activeTab==='remote'&&verifiedPin)pingHost();}},2500);}}
function stopHeartbeat(){{if(hbTimer){{clearInterval(hbTimer);hbTimer=0;}}}}
async function sendInput(qs,body=''){{
  if(!verifiedPin||wsLocked)return;
  const t0=performance.now();
  try{{
    const r=await fetch('/remote/input?pin='+encodeURIComponent(verifiedPin)+'&'+qs,{{method:'POST',body}});
    if(r.status===403){{verifiedPin='';sessionStorage.removeItem('dyi_pin');switchTab('remote');return;}}
    const ms=Math.max(1,Math.round(performance.now()-t0));
    const lbl=document.getElementById('tp-lat');if(lbl)lbl.textContent='TOUCHPAD · '+ms+' ms';
  }}catch(_e){{
    setDisconnected(true);
  }}
}}
let volT=0;
function onVol(v){{document.getElementById('vol-lbl').textContent=v+'%';clearTimeout(volT);volT=setTimeout(()=>sendInput('act=vol&v='+v),60);}}
function toggleKb(){{const b=document.getElementById('kb-box');b.classList.toggle('hidden');if(!b.classList.contains('hidden'))document.getElementById('kb-in').focus();}}
function sendKbText(){{const i=document.getElementById('kb-in'),v=i.value;if(!v)return;sendInput('act=text',v);i.value='';}}
function confirmPower(op,msg){{if(confirm(msg))sendInput('act=power&op='+op);}}
// Touchpad gesture handling (coalesced single-in-flight pipeline for zero Wi-Fi queue lag)
(()=>{{
  const tp=document.getElementById('tp');
  let lx=0,ly=0,moved=false,tStart=0,twoFinger=false,accX=0,accY=0,inFlight=false;
  async function flushMove(){{
    if(inFlight||!verifiedPin)return;
    if(twoFinger){{
      const s=Math.round(-accY/10);
      if(s===0)return;
      accY=0;inFlight=true;
      await sendInput('act=scroll&dy='+s);
      inFlight=false;
      if(Math.abs(accY)>=10)flushMove();
    }}else{{
      const mx=Math.round(accX*1.85),my=Math.round(accY*1.85);
      if(!mx&&!my)return;
      accX=0;accY=0;inFlight=true;
      await sendInput('act=move_rel&dx='+mx+'&dy='+my);
      inFlight=false;
      if(Math.abs(accX)>=1||Math.abs(accY)>=1)flushMove();
    }}
  }}
  tp.addEventListener('touchstart',e=>{{
    e.preventDefault();moved=false;tStart=performance.now();
    twoFinger=e.touches.length>=2;
    lx=e.touches[0].clientX;ly=e.touches[0].clientY;accX=0;accY=0;
  }},{{passive:false}});
  tp.addEventListener('touchmove',e=>{{
    e.preventDefault();
    const x=e.touches[0].clientX,y=e.touches[0].clientY;
    const dx=x-lx,dy=y-ly;lx=x;ly=y;
    if(Math.abs(dx)>1||Math.abs(dy)>1)moved=true;
    accX+=dx;accY+=dy;
    flushMove();
  }},{{passive:false}});
  tp.addEventListener('touchend',e=>{{
    if(!moved&&performance.now()-tStart<260){{sendInput(twoFinger?'act=click&btn=right':'act=click&btn=left');}}
  }});
}})();
switchTab(activeTab);
</script></body></html>"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_uploaded_filenames() {
        assert_eq!(sanitize_filename("../../evil:file?.txt"), "evil_file_.txt");
        assert_eq!(sanitize_filename("photo%201.png"), "photo 1.png");
    }

    #[test]
    fn formats_file_sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn parses_mobile_device_names_and_speeds() {
        assert_eq!(parse_device_name("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0)"), "iPhone");
        assert_eq!(parse_device_name("Mozilla/5.0 (Linux; Android 14; SM-S928B)"), "Samsung Galaxy");
        assert_eq!(parse_device_name("Mozilla/5.0 (Linux; Android 14; Pixel 9)"), "Google Pixel");
        assert_eq!(format_speed(84.0 * 1_048_576.0), "84 MB/s");
        assert_eq!(format_eta(10 * 1_048_576, 5.0 * 1_048_576.0), "~2s");
    }

    #[test]
    fn prefers_physical_wifi_over_warp_vpn_adapter() {
        let sample = r#"
Configuration for interface "CloudflareWARP"
    DHCP enabled:                         No
    IP Address:                           172.16.0.2
    Subnet Prefix:                        172.16.0.2/32 (mask 255.255.255.255)
    InterfaceMetric:                      5

Configuration for interface "WiFi 3"
    DHCP enabled:                         Yes
    IP Address:                           192.168.1.185
    Subnet Prefix:                        192.168.1.0/24 (mask 255.255.255.0)
    Default Gateway:                      192.168.1.1
    InterfaceMetric:                      35

Configuration for interface "Loopback Pseudo-Interface 1"
    DHCP enabled:                         No
    IP Address:                           127.0.0.1
    Subnet Prefix:                        127.0.0.0/8 (mask 255.0.0.0)
"#;
        assert_eq!(
            pick_best_lan_ipv4(sample).as_deref(),
            Some("192.168.1.185")
        );
    }
}
