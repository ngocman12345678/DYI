use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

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
}

impl Default for LanSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            peer_connected: false,
            remote_enabled: false,
            remote_pin: String::new(),
            url: String::new(),
            status_text: "Start server to transfer files/text over Wi-Fi".to_string(),
            received_count: 0,
            shared_count: 0,
            last_received_text: String::new(),
            last_received_file: String::new(),
        }
    }
}

struct SharedState {
    snapshot: LanSnapshot,
    shared_files: Vec<SharedFile>,
    shared_text: String,
    next_id: usize,
}

pub struct LanTransferServer {
    running: Arc<AtomicBool>,
    remote_enabled: Arc<AtomicBool>,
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
            state: Arc::new(Mutex::new(SharedState {
                snapshot: LanSnapshot::default(),
                shared_files: Vec::new(),
                shared_text: String::new(),
                next_id: 1,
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

    pub fn toggle_remote(&self) -> bool {
        if self.remote_enabled.load(Ordering::Acquire) {
            self.remote_enabled.store(false, Ordering::Release);
            if let Ok(mut st) = self.state.lock() {
                st.snapshot.remote_enabled = false;
                st.snapshot.status_text = "Remote PC OFF (0% CPU)".to_string();
            }
            self.revision.fetch_add(1, Ordering::Release);
            false
        } else {
            if !self.is_running() && !self.start() {
                return false;
            }
            let pin = remote_pc::generate_pin_4();
            self.remote_enabled.store(true, Ordering::Release);
            if let Ok(mut st) = self.state.lock() {
                st.snapshot.remote_enabled = true;
                st.snapshot.remote_pin = pin.clone();
                st.snapshot.status_text = format!("Remote PC ON · PIN {} · /remote", pin);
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

        if let Ok(mut st) = self.state.lock() {
            st.snapshot.running = true;
            st.snapshot.peer_connected = false;
            st.snapshot.url = url.clone();
            st.snapshot.status_text = format!("Open {} on phone/PC", url);
        }
        self.revision.fetch_add(1, Ordering::Release);

        let running = self.running.clone();
        let remote_enabled = self.remote_enabled.clone();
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
                                stream, st_clone, rev_clone, rem_clone, run_clone,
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
            st.snapshot.status_text = "LAN server stopped".to_string();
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

fn handle_http_client(
    mut stream: TcpStream,
    state: Arc<Mutex<SharedState>>,
    revision: Arc<AtomicU64>,
    remote_enabled: Arc<AtomicBool>,
    server_running: Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    // Read HTTP headers up to \r\n\r\n
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 32 * 1024 {
                    return;
                }
            }
            Err(_) => return,
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_str.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/");

    let mut content_length: usize = 0;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }

    let already_body = &buf[header_end..];

    if server_running.load(Ordering::Acquire) && target != "/favicon.ico" {
        let mut changed = false;
        if let Ok(mut st) = state.lock() {
            if !st.snapshot.peer_connected {
                st.snapshot.peer_connected = true;
                changed = true;
            }
        }
        if changed {
            revision.fetch_add(1, Ordering::Release);
        }
    }

    if method == "GET" && (target == "/" || target.starts_with("/?")) {
        let html = build_lan_html(&state);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "GET" && (target == "/remote" || target.starts_with("/remote?")) {
        let html = remote_pc::build_remote_html();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if method == "GET" && target.starts_with("/remote/stream") {
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let req_pin = remote_pc::parse_query_param(query, "pin").unwrap_or("");
        let pin_ok = remote_enabled.load(Ordering::Acquire)
            && state
                .lock()
                .map(|s| !s.snapshot.remote_pin.is_empty() && s.snapshot.remote_pin == req_pin)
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
                .map(|s| !s.snapshot.remote_pin.is_empty() && s.snapshot.remote_pin == req_pin)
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
                    let _ = std::io::copy(&mut file, &mut stream);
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
        let raw_name = target
            .split_once("name=")
            .map(|(_, r)| r.split('&').next().unwrap_or("file.bin"))
            .unwrap_or("file.bin");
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
            let mut remaining = content_length;
            let mut write_ok = true;
            let init_take = already_body.len().min(remaining);
            if init_take > 0 {
                if file.write_all(&already_body[..init_take]).is_err() {
                    write_ok = false;
                } else {
                    remaining -= init_take;
                }
            }
            let mut chunk = [0u8; 65536];
            while write_ok && remaining > 0 {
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
                    }
                }
            }
            if write_ok {
                write_ok = file.flush().is_ok();
            }
            drop(file);

            // Delete truncated or failed uploads so partial files never accumulate on disk
            if !write_ok || remaining > 0 {
                let _ = std::fs::remove_file(&dest_path);
                let _ = stream.write_all(
                    b"HTTP/1.1 507 Insufficient Storage\r\nContent-Length: 13\r\nConnection: close\r\n\r\nUpload failed",
                );
                return;
            }

            if let Ok(mut st) = state.lock() {
                st.snapshot.received_count += 1;
                st.snapshot.last_received_file = safe_name.clone();
                st.snapshot.status_text = format!("Received file: {}", safe_name);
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

fn build_lan_html(state: &Arc<Mutex<SharedState>>) -> String {
    let (files, shared_text) = state
        .lock()
        .map(|s| (s.shared_files.clone(), s.shared_text.clone()))
        .unwrap_or_default();

    let mut files_html = String::new();
    if files.is_empty() {
        files_html.push_str("<p class='muted'>No files shared from PC yet.</p>");
    } else {
        for f in &files {
            files_html.push_str(&format!(
                "<a class='item' href='/download/{}'><span>{}</span><span class='sz'>{}</span></a>",
                f.id,
                html_escape(&f.name),
                format_size(f.size_bytes)
            ));
        }
    }

    let clip_html = if shared_text.is_empty() {
        String::new()
    } else {
        format!(
            "<div class='card'><h3>From PC Clipboard</h3><pre id='pcclip'>{}</pre><button onclick=\"navigator.clipboard.writeText(document.getElementById('pcclip').innerText)\">Copy Text</button></div>",
            html_escape(&shared_text)
        )
    };

    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>GlassIsland LAN Transfer</title>
<style>body{{font-family:-apple-system,Segoe UI,sans-serif;background:#090a0d;color:#f8fafc;max-width:520px;margin:24px auto;padding:0 16px}}
h2{{font-size:20px;margin-bottom:14px}}h3{{font-size:13px;color:#94a3b8;text-transform:uppercase;margin:0 0 10px}}
.card{{background:#12151e;border:1px solid #ffffff1a;border-radius:14px;padding:14px;margin-bottom:14px}}
input[type=file],textarea{{width:100%;box-sizing:border-box;background:#090b10;color:#f8fafc;border:1px solid #ffffff22;border-radius:10px;padding:10px;margin-bottom:10px;font-size:14px}}
button{{background:#e2e8f0;color:#090a0d;border:0;border-radius:10px;padding:10px 16px;font-weight:700;cursor:pointer;width:100%;font-size:14px}}
.item{{display:flex;justify-content:space-between;padding:10px;border-radius:10px;background:#181c28;color:#f8fafc;text-decoration:none;margin-bottom:8px}}
.sz,.muted{{color:#94a3b8;font-size:13px}}pre{{white-space:pre-wrap;word-break:break-word;background:#090b10;padding:10px;border-radius:8px;font-size:13px}}
#st{{color:#34d399;font-size:13px;margin-top:8px;min-height:18px}}</style></head><body>
<h2>GlassIsland LAN Transfer</h2>
<div class="card"><a class="item" href="/remote" style="background:#3b82f626;border:1px solid #60a5fa55;margin-bottom:0"><span style="font-weight:700">Live &amp; Remote Control PC</span><span style="color:#93c5fd;font-weight:700">Open &rarr;</span></a></div>
<div class="card"><h3>Send File to PC</h3><input id="f" type="file"><button onclick="up()">Upload File</button><div id="st"></div></div>
<div class="card"><h3>Send Text to PC</h3><textarea id="t" rows="3" placeholder="Paste link or message..."></textarea><button onclick="sendTxt()">Send Text</button></div>
{}
<div class="card"><h3>Files Shared from PC</h3>{}</div>
<script>
async function up(){{const i=document.getElementById('f');if(!i.files.length)return;const f=i.files[0];document.getElementById('st').innerText='Uploading '+f.name+'...';
const r=await fetch('/upload?name='+encodeURIComponent(f.name),{{method:'POST',body:f}});document.getElementById('st').innerText=r.ok?'Sent '+f.name+'!':'Failed';}}
async function sendTxt(){{const v=document.getElementById('t').value.trim();if(!v)return;const r=await fetch('/text',{{method:'POST',body:v}});
if(r.ok){{document.getElementById('t').value='';document.getElementById('st').innerText='Text sent to PC!';}}}}
</script></body></html>"#,
        clip_html, files_html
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
