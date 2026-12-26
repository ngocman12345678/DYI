//! Zero-dependency HTTP JSON-RPC 2.0 client for local `aria2c` (`127.0.0.1`)
//! plus parser for aria2 task status arrays (supports BitTorrent Magnet, .torrent, and HTTP).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AriaFile {
    pub index: usize,
    pub path: String,
    pub size_bytes: u64,
    pub completed_bytes: u64,
    pub selected: bool,
}

impl AriaFile {
    pub fn progress_ratio(&self) -> f32 {
        if self.size_bytes == 0 {
            return 0.0;
        }
        (self.completed_bytes as f64 / self.size_bytes as f64).clamp(0.0, 1.0) as f32
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AriaTask {
    pub gid: String,
    pub status: String, // "active" | "waiting" | "paused" | "complete" | "error" | "removed"
    pub name: String,
    pub info_hash: String,
    pub save_dir: String,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub upload_bytes: u64,
    pub download_speed: u64,
    pub upload_speed: u64,
    pub peers: u32,
    pub seeders: u32,
    pub is_seeding: bool,
    pub file_path: String,
    pub first_uri: String,
    pub error_message: String,
    pub is_metadata_stub: bool,
    pub followed_by: Option<String>,
    pub files: Vec<AriaFile>,
}

impl AriaTask {
    pub fn progress_ratio(&self) -> f32 {
        if self.status == "complete" || self.is_seeding {
            return 1.0;
        }
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
    }

    pub fn share_ratio(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.upload_bytes as f64 / self.total_bytes as f64) as f32
    }

    pub fn is_active(&self) -> bool {
        self.status == "active"
    }

    pub fn is_downloading(&self) -> bool {
        self.status == "active" && !self.is_seeding
    }

    pub fn is_paused(&self) -> bool {
        self.status == "paused" || self.status == "waiting"
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.status.as_str(), "complete" | "error" | "removed")
    }
}

/// Compact key projection for aria2 `tellActive`/`tellWaiting`/`tellStopped` (omits huge `bitfield`).
pub const ARIA_TASK_KEYS_JSON: &str = r#"["gid","status","totalLength","completedLength","uploadLength","downloadSpeed","uploadSpeed","connections","numSeeders","seeder","dir","infoHash","errorMessage","followedBy","bittorrent","files"]"#;
const MAX_RPC_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// Send a JSON-RPC 2.0 POST request to local `aria2c` on `127.0.0.1:{port}/jsonrpc`.
pub fn rpc_call(
    port: u16,
    secret: &str,
    method: &str,
    extra_params_json: &str,
) -> Result<String, String> {
    let body = if extra_params_json.is_empty() {
        format!(
            r#"{{"jsonrpc":"2.0","id":"1","method":"aria2.{}","params":["token:{}"]}}"#,
            method,
            escape_json_str(secret)
        )
    } else {
        format!(
            r#"{{"jsonrpc":"2.0","id":"1","method":"aria2.{}","params":["token:{}",{}]}}"#,
            method,
            escape_json_str(secret),
            extra_params_json
        )
    };

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800))
        .map_err(|e| format!("aria2 RPC connect failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let req = format!(
        "POST /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        port,
        body.len(),
        body
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("aria2 RPC write failed: {e}"))?;

    let mut raw = Vec::with_capacity(4096);
    let _ = stream.take(MAX_RPC_RESPONSE_BYTES).read_to_end(&mut raw);
    let resp = String::from_utf8_lossy(&raw);

    let Some(split_pos) = resp.find("\r\n\r\n") else {
        return Err("Invalid HTTP response from aria2".to_string());
    };
    let headers = &resp[..split_pos];
    let payload = &resp[split_pos + 4..];

    let decoded = if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(payload)
    } else {
        payload.to_string()
    };

    if let Some(err_obj) = extract_object_for_key(&decoded, "error") {
        let msg = extract_direct_string(err_obj, "message")
            .unwrap_or_else(|| "aria2 RPC error".to_string());
        return Err(msg);
    }

    Ok(decoded)
}

pub fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() * 4) / 3 + 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}

/// Parse an aria2 `tellActive` / `tellWaiting` / `tellStopped` JSON-RPC response into `Vec<AriaTask>`.
pub fn parse_aria_task_list(json: &str) -> Vec<AriaTask> {
    let Some(arr) = extract_array_for_key(json, "result") else {
        return Vec::new();
    };
    let mut tasks = Vec::new();
    for obj in split_top_level_objects(arr) {
        if let Some(task) = parse_aria_task_object(obj) {
            tasks.push(task);
        }
    }
    tasks
}

/// Parse an aria2 `tellStatus` JSON-RPC response into a single `AriaTask`.
pub fn parse_aria_single_task(json: &str) -> Option<AriaTask> {
    let obj = extract_object_for_key(json, "result")?;
    parse_aria_task_object(obj)
}

/// Parse the string `result` returned by `addUri` / `addTorrent` (the new GID).
pub fn parse_aria_result_string(json: &str) -> Option<String> {
    extract_direct_string(json, "result")
}

/// Parse an aria2 `getFiles` JSON-RPC response into `Vec<AriaFile>`.
pub fn parse_aria_files_response(json: &str, save_dir: &str) -> Vec<AriaFile> {
    let Some(arr) = extract_array_for_key(json, "result") else {
        return Vec::new();
    };
    parse_files_array(arr, save_dir)
}

fn parse_files_array(arr: &str, save_dir: &str) -> Vec<AriaFile> {
    let mut out = Vec::new();
    let norm_dir = save_dir.replace('\\', "/");
    let norm_dir_trim = norm_dir.trim_end_matches('/');

    for (pos, fobj) in split_top_level_objects(arr).into_iter().enumerate() {
        let index = extract_direct_string(fobj, "index")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(pos + 1);
        let raw_path = extract_direct_string(fobj, "path").unwrap_or_default();
        let size_bytes = extract_direct_string(fobj, "length")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let completed_bytes = extract_direct_string(fobj, "completedLength")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let selected = extract_direct_string(fobj, "selected")
            .map(|s| s != "false")
            .unwrap_or(true);

        let norm_path = raw_path.replace('\\', "/");
        let display = if !norm_dir_trim.is_empty() {
            norm_path
                .strip_prefix(norm_dir_trim)
                .map(|s| s.trim_start_matches('/').to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    Path::new(&raw_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&raw_path)
                        .to_string()
                })
        } else {
            Path::new(&raw_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&raw_path)
                .to_string()
        };

        out.push(AriaFile {
            index,
            path: display,
            size_bytes,
            completed_bytes,
            selected,
        });
    }
    out
}

fn parse_aria_task_object(obj: &str) -> Option<AriaTask> {
    let gid = extract_direct_string(obj, "gid")?;
    let status = extract_direct_string(obj, "status").unwrap_or_else(|| "waiting".to_string());
    let info_hash = extract_direct_string(obj, "infoHash").unwrap_or_default();
    let save_dir = extract_direct_string(obj, "dir").unwrap_or_default();
    let total_bytes = extract_direct_string(obj, "totalLength")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let completed_bytes = extract_direct_string(obj, "completedLength")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let upload_bytes = extract_direct_string(obj, "uploadLength")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let download_speed = extract_direct_string(obj, "downloadSpeed")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let upload_speed = extract_direct_string(obj, "uploadSpeed")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let peers = extract_direct_string(obj, "connections")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let seeders = extract_direct_string(obj, "numSeeders")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let is_seeding = extract_direct_string(obj, "seeder")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let error_message = extract_direct_string(obj, "errorMessage").unwrap_or_default();

    // If a stopped magnet-metadata download has `followedBy`, capture its child GID & hide stub
    let followed_by = extract_array_for_key(obj, "followedBy").and_then(|arr| {
        let bytes = arr.as_bytes();
        let mut i = 1;
        skip_ws(bytes, &mut i);
        parse_json_string(bytes, &mut i)
    });
    let is_metadata_stub = followed_by.is_some();

    let bt_name = extract_object_for_key(obj, "bittorrent")
        .and_then(|bt| extract_object_for_key(bt, "info"))
        .and_then(|info| extract_direct_string(info, "name"))
        .filter(|s| !s.trim().is_empty());

    let files_arr = extract_array_for_key(obj, "files");
    let files = files_arr
        .map(|a| parse_files_array(a, &save_dir))
        .unwrap_or_default();

    let (file_path, first_uri) = files_arr
        .and_then(|fa| split_top_level_objects(fa).into_iter().next())
        .map(|fobj| {
            let p = extract_direct_string(fobj, "path").unwrap_or_default();
            let u = extract_array_for_key(fobj, "uris")
                .and_then(|uris| split_top_level_objects(uris).into_iter().next())
                .and_then(|uobj| extract_direct_string(uobj, "uri"))
                .unwrap_or_default();
            (p, u)
        })
        .unwrap_or_default();

    let name = bt_name
        .or_else(|| {
            if file_path.is_empty() || file_path.starts_with("[METADATA]") {
                None
            } else {
                Path::new(&file_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string())
            }
        })
        .or_else(|| extract_magnet_dn(&first_uri))
        .or_else(|| {
            if file_path.starts_with("[METADATA]") {
                Some(file_path.trim_start_matches("[METADATA]").to_string())
            } else if !first_uri.is_empty() {
                first_uri
                    .rsplit('/')
                    .next()
                    .map(|s| s.split('?').next().unwrap_or(s).to_string())
                    .filter(|s| !s.is_empty())
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            if status == "active" && total_bytes == 0 {
                "Fetching torrent metadata...".to_string()
            } else {
                format!("Torrent {}", &gid[..gid.len().min(8)])
            }
        });

    Some(AriaTask {
        gid,
        status,
        name,
        info_hash,
        save_dir,
        total_bytes,
        completed_bytes,
        upload_bytes,
        download_speed,
        upload_speed,
        peers,
        seeders,
        is_seeding,
        file_path,
        first_uri,
        error_message,
        is_metadata_stub,
        followed_by,
        files,
    })
}

pub fn extract_magnet_dn(uri: &str) -> Option<String> {
    if !uri.starts_with("magnet:?") {
        return None;
    }
    let query = uri.strip_prefix("magnet:?")?;
    for pair in query.split('&') {
        if let Some(val) = pair.strip_prefix("dn=") {
            let decoded = percent_decode(val);
            let trimmed = decoded.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_chunked(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(crlf) = rest.find("\r\n") {
        let size_hex = rest[..crlf].trim().split(';').next().unwrap_or("");
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let body_start = crlf + 2;
        if body_start + size > rest.len() {
            out.push_str(&rest[body_start..]);
            break;
        }
        out.push_str(&rest[body_start..body_start + size]);
        rest = &rest[body_start + size..];
        if let Some(stripped) = rest.strip_prefix("\r\n") {
            rest = stripped;
        }
    }
    out
}

fn split_top_level_objects(arr: &str) -> Vec<&str> {
    let bytes = arr.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i) != Some(&b'[') {
        return out;
    }
    i += 1;

    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b']') {
            break;
        }
        let start = i;
        if skip_json_value(bytes, &mut i).is_none() {
            break;
        }
        if bytes.get(start) == Some(&b'{') {
            out.push(&arr[start..i]);
        }
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    out
}

fn extract_object_for_key<'a>(obj: &'a str, target_key: &str) -> Option<&'a str> {
    extract_delimited_for_key(obj, target_key, b'{')
}

fn extract_array_for_key<'a>(obj: &'a str, target_key: &str) -> Option<&'a str> {
    extract_delimited_for_key(obj, target_key, b'[')
}

fn extract_delimited_for_key<'a>(obj: &'a str, target_key: &str, open_ch: u8) -> Option<&'a str> {
    let bytes = obj.as_bytes();
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;

    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b'}') {
            return None;
        }
        let key = parse_json_string(bytes, &mut i)?;
        skip_ws(bytes, &mut i);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        skip_ws(bytes, &mut i);

        let val_start = i;
        skip_json_value(bytes, &mut i)?;
        if key == target_key && bytes.get(val_start) == Some(&open_ch) {
            return Some(&obj[val_start..i]);
        }
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

fn extract_direct_string(obj: &str, target_key: &str) -> Option<String> {
    let bytes = obj.as_bytes();
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;

    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b'}') {
            return None;
        }
        let key = parse_json_string(bytes, &mut i)?;
        skip_ws(bytes, &mut i);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        skip_ws(bytes, &mut i);

        if key == target_key && bytes.get(i) == Some(&b'"') {
            return parse_json_string(bytes, &mut i);
        }
        skip_json_value(bytes, &mut i)?;
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn parse_json_string(b: &[u8], i: &mut usize) -> Option<String> {
    if b.get(*i) != Some(&b'"') {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while *i < b.len() {
        let ch = b[*i];
        *i += 1;
        if ch == b'"' {
            return Some(out);
        }
        if ch == b'\\' && *i < b.len() {
            let esc = b[*i];
            *i += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' if *i + 4 <= b.len() => {
                    let hex = std::str::from_utf8(&b[*i..*i + 4]).ok()?;
                    let code = u16::from_str_radix(hex, 16).ok()?;
                    *i += 4;
                    if let Some(c) = char::from_u32(code as u32) {
                        out.push(c);
                    }
                }
                other => out.push(other as char),
            }
        } else {
            let start = *i - 1;
            let width = if ch < 0x80 {
                1
            } else if ch & 0xE0 == 0xC0 {
                2
            } else if ch & 0xF0 == 0xE0 {
                3
            } else if ch & 0xF8 == 0xF0 {
                4
            } else {
                1
            };
            let end = (start + width).min(b.len());
            if let Ok(s) = std::str::from_utf8(&b[start..end]) {
                out.push_str(s);
            }
            *i = end;
        }
    }
    None
}

fn skip_json_value(b: &[u8], i: &mut usize) -> Option<()> {
    skip_ws(b, i);
    let first = *b.get(*i)?;
    match first {
        b'"' => {
            let _ = parse_json_string(b, i)?;
            Some(())
        }
        b'{' | b'[' => {
            let mut depth = 0_i32;
            while *i < b.len() {
                match b[*i] {
                    b'"' => {
                        let _ = parse_json_string(b, i)?;
                    }
                    b'{' | b'[' => {
                        depth += 1;
                        *i += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        *i += 1;
                        if depth == 0 {
                            return Some(());
                        }
                    }
                    _ => *i += 1,
                }
            }
            None
        }
        _ => {
            while *i < b.len()
                && !matches!(b[*i], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t')
            {
                *i += 1;
            }
            Some(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_aria2_bittorrent_status_and_metadata_stub() {
        let json = r#"{
            "id":"1","jsonrpc":"2.0",
            "result":[
                {
                    "gid":"2089b05ecca3d829",
                    "status":"active",
                    "totalLength":"1073741824",
                    "completedLength":"536870912",
                    "downloadSpeed":"5242880",
                    "uploadSpeed":"102400",
                    "connections":"18",
                    "numSeeders":"12",
                    "bittorrent":{"info":{"name":"Ubuntu 24.04 LTS.iso"}},
                    "files":[{"path":"C:/Downloads/Ubuntu 24.04 LTS.iso","uris":[]}]
                },
                {
                    "gid":"0000000000000001",
                    "status":"complete",
                    "totalLength":"12000",
                    "completedLength":"12000",
                    "followedBy":["2089b05ecca3d829"],
                    "files":[{"path":"[METADATA]Ubuntu","uris":[]}]
                }
            ]
        }"#;

        let tasks = parse_aria_task_list(json);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].name, "Ubuntu 24.04 LTS.iso");
        assert_eq!(tasks[0].peers, 18);
        assert_eq!(tasks[0].seeders, 12);
        assert!((tasks[0].progress_ratio() - 0.5).abs() < 0.001);
        assert!(!tasks[0].is_metadata_stub);
        assert!(tasks[1].is_metadata_stub);
    }

    #[test]
    fn decodes_magnet_display_name() {
        let magnet = "magnet:?xt=urn:btih:123456&dn=Big+Buck+Bunny+%281080p%29&tr=udp://a";
        assert_eq!(
            extract_magnet_dn(magnet).as_deref(),
            Some("Big Buck Bunny (1080p)")
        );
    }
}
