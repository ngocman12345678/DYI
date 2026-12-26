//! Native WinHTTP client for Shazam's discovery v5 recognition endpoint
//! plus a zero-dependency JSON parser for track metadata and album art downloader.

use std::time::{SystemTime, UNIX_EPOCH};

use super::fingerprint::DecodedSignature;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecognizedTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub release_year: String,
    pub genre: String,
    pub lyrics_snippet: String,
    pub lyrics_time_label: String,
    pub shazam_url: String,
    pub apple_music_url: String,
    pub cover_url: String,
    pub cover_rgba: Vec<u8>,
    pub cover_w: u32,
    pub cover_h: u32,
}

#[derive(Debug, Clone)]
pub enum RecognizeOutcome {
    Matched(RecognizedTrack),
    NoMatch { retry_ms: u32 },
}

#[derive(Debug, Clone)]
pub enum RecognizeError {
    RateLimited,
    Message(String),
}

impl std::fmt::Display for RecognizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RateLimited => write!(f, "Shazam busy (429) — wait ~10s & try again"),
            Self::Message(m) => write!(f, "{m}"),
        }
    }
}

/// Persistent UUID pair for a single Shazam listen session (reusing the same tag UUID on
/// Check 2 matches official Shazam app behavior and avoids triggering edge 429 rate limits).
pub struct ShazamSessionIds {
    pub device_uuid: String,
    pub tag_uuid: String,
    pub user_agent: &'static str,
}

impl ShazamSessionIds {
    pub fn new_random() -> Self {
        let now_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1_730_000_000_000);
        let device_uuid = random_uuid_v4_upper(now_ns ^ 0x9e37_79b9_7f4a_7c15);
        let tag_uuid = random_uuid_v4_upper(
            now_ns.wrapping_mul(6364136223846793005) ^ 0x517c_c1b7_2722_0a95,
        )
        .to_lowercase();
        let ua_idx = ((now_ns >> 8) as usize) % DALVIK_USER_AGENTS.len();
        Self {
            device_uuid,
            tag_uuid,
            user_agent: DALVIK_USER_AGENTS[ua_idx],
        }
    }
}

const DALVIK_USER_AGENTS: [&str; 12] = [
    "Dalvik/2.1.0 (Linux; U; Android 13; Pixel 7 Build/TQ3A.230901.001)",
    "Dalvik/2.1.0 (Linux; U; Android 12; SM-G991B Build/SP1A.210812.016)",
    "Dalvik/2.1.0 (Linux; U; Android 11; Redmi Note 10 Pro Build/RKQ1.200826.002)",
    "Dalvik/2.1.0 (Linux; U; Android 13; SM-S918B Build/TP1A.220624.014)",
    "Dalvik/2.1.0 (Linux; U; Android 10; SM-G973F Build/QP1A.190711.020)",
    "Dalvik/2.1.0 (Linux; U; Android 12; Pixel 6 Build/SQ3A.220705.004)",
    "Dalvik/2.1.0 (Linux; U; Android 11; OnePlus 8T Build/RP1A.201005.001)",
    "Dalvik/2.1.0 (Linux; U; Android 13; 2211133G Build/TKQ1.220905.001)",
    "Dalvik/2.1.0 (Linux; U; Android 12; CPH2305 Build/SKQ1.210216.001)",
    "Dalvik/2.1.0 (Linux; U; Android 11; SM-A525F Build/RP1A.200720.012)",
    "Dalvik/2.1.0 (Linux; U; Android 10; Mi 9T Pro Build/QKQ1.190825.002)",
    "Dalvik/2.1.0 (Linux; U; Android 13; V2250 Build/TP1A.220624.014)",
];

/// Send a generated Shazam signature to `amp.shazam.com/discovery/v5` via native WinHTTP.
#[cfg(test)]
pub fn recognize_signature(sig: &DecodedSignature) -> Result<RecognizeOutcome, RecognizeError> {
    let ids = ShazamSessionIds::new_random();
    recognize_signature_with_session(sig, &ids)
}

/// Send a Shazam signature reusing `session` UUIDs and User-Agent across Check 1 & Check 2.
pub fn recognize_signature_with_session(
    sig: &DecodedSignature,
    session: &ShazamSessionIds,
) -> Result<RecognizeOutcome, RecognizeError> {
    let uri = sig.encode_to_uri();
    let sample_ms = sig.sample_ms().max(1000);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1_730_000_000_000);

    let path = format!(
        "/discovery/v5/en/US/android/-/tag/{}/{}?sync=true&webv3=true&sampling=true&connected=&shazamapiversion=v3&sharehub=true&video=v3",
        session.device_uuid, session.tag_uuid
    );

    let payload = format!(
        r#"{{"geolocation":{{"altitude":300,"latitude":45,"longitude":2}},"signature":{{"samplems":{},"timestamp":{},"uri":"{}"}},"timestamp":{},"timezone":"Europe/Paris"}}"#,
        sample_ms, now_ms, uri, now_ms
    );

    let resp_bytes = winhttp_post_json("amp.shazam.com", &path, session.user_agent, payload.as_bytes())?;
    let body = String::from_utf8_lossy(&resp_bytes);
    let preview: String = body.chars().take(240).collect();
    println!("[Shazam] HTTP 200 ({} bytes): {}", resp_bytes.len(), preview);

    match parse_shazam_track_json(&body) {
        Some(track) => Ok(RecognizeOutcome::Matched(track)),
        None => {
            let retry_ms = extract_retry_ms(&body).unwrap_or(5000);
            Ok(RecognizeOutcome::NoMatch { retry_ms })
        }
    }
}

fn extract_retry_ms(json: &str) -> Option<u32> {
    let idx = json.find("\"retryms\"")?;
    let rest = &json[idx + "\"retryms\"".len()..];
    let colon = rest.find(':')?;
    let digits: String = rest[colon + 1..]
        .chars()
        .skip_while(|c| c.is_ascii_whitespace())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok()
}

pub fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn random_uuid_v4_upper(seed: u64) -> String {
    let mut x = seed ^ (std::process::id() as u64).wrapping_mul(0x2545_f491_4f6c_dd1d);
    let mut next_u8 = || -> u8 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x & 0xff) as u8
    };
    let mut b = [0_u8; 16];
    for slot in &mut b {
        *slot = next_u8();
    }
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant RFC 4122
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn winhttp_post_json(
    host: &str,
    path: &str,
    user_agent: &str,
    body: &[u8],
) -> Result<Vec<u8>, RecognizeError> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    };

    let ua_w = wide(user_agent);
    let host_w = wide(host);
    let verb_w = wide("POST");
    let path_w = wide(path);
    let headers_w: Vec<u16> = "Content-Type: application/json\r\nAccept: application/json\r\nContent-Language: en_US\r\n"
        .encode_utf16()
        .collect();

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err(RecognizeError::Message("WinHTTP session init failed".to_string()));
        }
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 8000, 10000);

        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err(RecognizeError::Message("Could not connect to Shazam".to_string()));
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
            return Err(RecognizeError::Message("Shazam request open failed".to_string()));
        }

        let ok = WinHttpSendRequest(
            req,
            Some(&headers_w),
            Some(body.as_ptr() as *const _),
            body.len() as u32,
            body.len() as u32,
            0,
        )
        .is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();

        let mut status_code: u32 = 0;
        let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
        if ok {
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut _),
                &mut status_size,
                std::ptr::null_mut(),
            );
        }

        let mut resp = Vec::new();
        if ok {
            loop {
                let mut avail = 0_u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let mut chunk = vec![0_u8; avail as usize];
                let mut read = 0_u32;
                if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                    || read == 0
                {
                    break;
                }
                resp.extend_from_slice(&chunk[..read as usize]);
                if resp.len() > 512 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        if !ok {
            return Err(RecognizeError::Message(
                "Shazam network request failed (check internet)".to_string(),
            ));
        }
        if status_code == 429 {
            return Err(RecognizeError::RateLimited);
        }
        if status_code != 200 {
            return Err(RecognizeError::Message(format!(
                "Shazam server returned HTTP {}",
                status_code
            )));
        }
        if resp.is_empty() {
            return Err(RecognizeError::Message("Shazam returned empty response".to_string()));
        }
        Ok(resp)
    }
}

#[cfg(not(windows))]
fn winhttp_post_json(
    _host: &str,
    _path: &str,
    _user_agent: &str,
    _body: &[u8],
) -> Result<Vec<u8>, RecognizeError> {
    Err(RecognizeError::Message(
        "Shazam WinHTTP client is only supported on Windows".to_string(),
    ))
}

#[cfg(windows)]
pub fn fetch_cover_rgba(url: &str) -> Option<(Vec<u8>, u32, u32)> {
    let stripped = url.strip_prefix("https://")?;
    let slash = stripped.find('/')?;
    let host = &stripped[..slash];
    let path = &stripped[slash..];

    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    };

    let ua_w = wide("GlassIsland-DYI/1.0");
    let host_w = wide(host);
    let verb_w = wide("GET");
    let path_w = wide(path);

    let bytes = unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 8000, 10000);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return None;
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
            return None;
        }
        let ok = WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        let mut out = Vec::new();
        if ok {
            loop {
                let mut avail = 0_u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let mut chunk = vec![0_u8; avail as usize];
                let mut read = 0_u32;
                if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                    || read == 0
                {
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
                if out.len() > 2 * 1024 * 1024 {
                    break;
                }
            }
        }
        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        if !ok || out.is_empty() {
            return None;
        }
        out
    };

    let img = image::load_from_memory(&bytes).ok()?;
    let resized = img.resize_to_fill(96, 96, image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    Some((rgba.as_raw().clone(), rgba.width(), rgba.height()))
}

#[cfg(not(windows))]
pub fn fetch_cover_rgba(_url: &str) -> Option<(Vec<u8>, u32, u32)> {
    None
}

/// Extract track metadata from Shazam's JSON response (`track.title`, `track.subtitle`,
/// `track.url`, `track.images.coverart`, `track.genres.primary`, `track.sections` SONG/LYRICS,
/// `track.hub` Apple Music link, and `matches[0].offset`).
pub fn parse_shazam_track_json(json: &str) -> Option<RecognizedTrack> {
    let track_obj = extract_object_for_key(json, "track")?;
    let title = extract_direct_string(track_obj, "title")?;
    if title.trim().is_empty() {
        return None;
    }
    let artist = extract_direct_string(track_obj, "subtitle").unwrap_or_default();
    let shazam_url = extract_direct_string(track_obj, "url").unwrap_or_default();
    let cover_url = extract_object_for_key(track_obj, "images")
        .and_then(|imgs| {
            extract_direct_string(imgs, "coverart")
                .or_else(|| extract_direct_string(imgs, "coverarthq"))
                .or_else(|| extract_direct_string(imgs, "background"))
        })
        .unwrap_or_default();
    let genre = extract_object_for_key(track_obj, "genres")
        .and_then(|g| extract_direct_string(g, "primary"))
        .unwrap_or_default();

    let match_offset_secs = extract_array_for_key(json, "matches")
        .and_then(|arr| split_top_level_objects(arr).into_iter().next())
        .and_then(|m| extract_direct_number(m, "offset"))
        .unwrap_or(0.0);
    let lyrics_time_label = if match_offset_secs >= 1.0 {
        let total = match_offset_secs.round() as u32;
        format!("{:02}:{:02}", total / 60, total % 60)
    } else {
        String::new()
    };

    let mut album = String::new();
    let mut release_year = String::new();
    let mut lyrics_snippet = String::new();
    if let Some(sections_arr) = extract_array_for_key(track_obj, "sections") {
        for sec in split_top_level_objects(sections_arr) {
            let sec_type = extract_direct_string(sec, "type").unwrap_or_default();
            if sec_type.eq_ignore_ascii_case("SONG") {
                if let Some(meta_arr) = extract_array_for_key(sec, "metadata") {
                    for entry in split_top_level_objects(meta_arr) {
                        let k = extract_direct_string(entry, "title").unwrap_or_default();
                        let v = extract_direct_string(entry, "text").unwrap_or_default();
                        if k.eq_ignore_ascii_case("Album") && album.is_empty() {
                            album = v;
                        } else if k.eq_ignore_ascii_case("Released") && release_year.is_empty() {
                            release_year = v;
                        }
                    }
                }
            } else if sec_type.eq_ignore_ascii_case("LYRICS") && lyrics_snippet.is_empty() {
                if let Some(text_arr) = extract_array_for_key(sec, "text") {
                    let lines = extract_string_array(text_arr);
                    let mut picked = Vec::new();
                    for line in lines {
                        let t = line.trim();
                        if !t.is_empty() {
                            picked.push(t.to_string());
                            if picked.len() >= 2 || picked.iter().map(|s| s.len()).sum::<usize>() >= 52 {
                                break;
                            }
                        }
                    }
                    if !picked.is_empty() {
                        lyrics_snippet = picked.join(", ");
                    }
                }
            }
        }
    }

    let mut apple_music_url = String::new();
    if let Some(hub) = extract_object_for_key(track_obj, "hub") {
        if let Some(opts) = extract_array_for_key(hub, "options") {
            for opt in split_top_level_objects(opts) {
                if let Some(actions) = extract_array_for_key(opt, "actions") {
                    for act in split_top_level_objects(actions) {
                        if let Some(uri) = extract_direct_string(act, "uri") {
                            if uri.starts_with("https://music.apple.com") {
                                apple_music_url = uri;
                                break;
                            }
                        }
                    }
                }
                if !apple_music_url.is_empty() {
                    break;
                }
            }
        }
    }

    Some(RecognizedTrack {
        title,
        artist,
        album,
        release_year,
        genre,
        lyrics_snippet,
        lyrics_time_label,
        shazam_url,
        apple_music_url,
        cover_url,
        cover_rgba: Vec::new(),
        cover_w: 0,
        cover_h: 0,
    })
}

/// Find `"key": [ ... ]` at depth 1 inside a JSON object slice and return the `[ ... ]`.
fn extract_array_for_key<'a>(obj: &'a str, target_key: &str) -> Option<&'a str> {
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
        let val_end = i;

        if key == target_key && bytes.get(val_start) == Some(&b'[') {
            return Some(&obj[val_start..val_end]);
        }

        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

fn split_top_level_objects(arr: &str) -> Vec<&str> {
    let bytes = arr.as_bytes();
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i) != Some(&b'[') {
        return Vec::new();
    }
    i += 1;
    let mut out = Vec::new();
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

fn extract_string_array(arr: &str) -> Vec<String> {
    let bytes = arr.as_bytes();
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i) != Some(&b'[') {
        return Vec::new();
    }
    i += 1;
    let mut out = Vec::new();
    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b']') {
            break;
        }
        if bytes.get(i) == Some(&b'"') {
            if let Some(s) = parse_json_string(bytes, &mut i) {
                out.push(s);
            } else {
                break;
            }
        } else if skip_json_value(bytes, &mut i).is_none() {
            break;
        }
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    out
}

fn extract_direct_number(obj: &str, target_key: &str) -> Option<f64> {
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

        let start = i;
        skip_json_value(bytes, &mut i)?;
        if key == target_key {
            return obj[start..i].trim().parse::<f64>().ok();
        }
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

/// Find `"key": { ... }` at depth 1 inside a JSON object slice and return the inner `{ ... }`.
fn extract_object_for_key<'a>(obj: &'a str, target_key: &str) -> Option<&'a str> {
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
        let val_end = i;

        if key == target_key && bytes.get(val_start) == Some(&b'{') {
            return Some(&obj[val_start..val_end]);
        }

        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

/// Extract a direct string property `"key": "value"` at depth 1 inside a JSON object slice.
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
                    if (0xD800..=0xDBFF).contains(&code)
                        && *i + 6 <= b.len()
                        && b[*i] == b'\\'
                        && b[*i + 1] == b'u'
                    {
                        let low_hex = std::str::from_utf8(&b[*i + 2..*i + 6]).ok()?;
                        if let Ok(low) = u16::from_str_radix(low_hex, 16) {
                            if (0xDC00..=0xDFFF).contains(&low) {
                                *i += 6;
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(c) = char::from_u32(cp) {
                                    out.push(c);
                                }
                                continue;
                            }
                        }
                    }
                    if let Some(c) = char::from_u32(code as u32) {
                        out.push(c);
                    }
                }
                other => out.push(other as char),
            }
        } else {
            // Decode UTF-8 multi-byte sequences cleanly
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
            while *i < b.len() && !matches!(b[*i], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t') {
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
    fn parses_shazam_track_response_with_unicode_and_nested_images() {
        let sample = r#"{
            "matches": [{"id": "123", "offset": 74.2}],
            "track": {
                "layout": "5",
                "title": "N\u01a1i N\u00e0y C\u00f3 Anh",
                "subtitle": "S\u01a1n T\u00f9ng M-TP",
                "images": {
                    "background": "https://example.com/bg.jpg",
                    "coverart": "https://example.com/cover.jpg"
                },
                "genres": { "primary": "V-Pop" },
                "hub": {
                    "options": [{
                        "actions": [{"uri": "https://music.apple.com/us/album/test/123"}]
                    }]
                },
                "sections": [
                    {
                        "type": "SONG",
                        "metadata": [
                            {"title": "Album", "text": "m-tp M-TP"},
                            {"title": "Released", "text": "2017"}
                        ]
                    },
                    {
                        "type": "LYRICS",
                        "text": ["", "Em là ai từ đâu bước đến nơi đây", "Dịu dàng pha sắc nắng"]
                    }
                ],
                "url": "https://www.shazam.com/track/123"
            }
        }"#;
        let track = parse_shazam_track_json(sample).expect("should parse track");
        assert_eq!(track.title, "Nơi Này Có Anh");
        assert_eq!(track.artist, "Sơn Tùng M-TP");
        assert_eq!(track.album, "m-tp M-TP");
        assert_eq!(track.release_year, "2017");
        assert_eq!(track.genre, "V-Pop");
        assert_eq!(track.lyrics_time_label, "01:14");
        assert!(track.lyrics_snippet.contains("Em là ai"));
        assert_eq!(track.apple_music_url, "https://music.apple.com/us/album/test/123");
        assert_eq!(track.cover_url, "https://example.com/cover.jpg");
        assert_eq!(track.shazam_url, "https://www.shazam.com/track/123");
    }

    #[test]
    fn returns_none_when_no_track_match() {
        let no_match = r#"{"matches":[],"tagid":"ABC","retryms":5000}"#;
        assert!(parse_shazam_track_json(no_match).is_none());
    }

    #[test]
    #[ignore]
    fn live_shazam_endpoint_accepts_valid_signature() {
        let Ok(pcm_path) = std::env::var("DYI_SHAZAM_TEST_PCM") else {
            return;
        };
        let raw = std::fs::read(&pcm_path).expect("read DYI_SHAZAM_TEST_PCM");
        let all_pcm: Vec<i16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect();
        let slice = if all_pcm.len() > 16_000 * 12 {
            let mid = all_pcm.len() / 2;
            &all_pcm[mid - 16_000 * 6..mid + 16_000 * 6]
        } else {
            &all_pcm
        };
        let sig = super::super::fingerprint::fingerprint_pcm_16k(slice);
        let res = recognize_signature(&sig).expect("Shazam HTTP call failed");
        match res {
            RecognizeOutcome::Matched(t) => {
                println!("MATCHED REAL SONG: {} - {} ({})", t.title, t.artist, t.genre);
            }
            RecognizeOutcome::NoMatch { .. } => panic!("Expected real song match, got NoMatch"),
        }
    }
}
