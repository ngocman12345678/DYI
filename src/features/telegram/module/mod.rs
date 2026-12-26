//! Pure Rust Telegram Bot API client & chunked CloudStore engine.
//!
//! Uses native WinHTTP on Windows (`api.telegram.org`) with zero external HTTP crates.
//! Files larger than `CHUNK_SIZE` (18 MiB) are automatically split into sequential
//! `sendDocument` parts and transparently reassembled on download.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;

/// 18 MiB per chunk: safely under Telegram Bot API's 20 MB `getFile` download limit
/// and 50 MB `sendDocument` upload limit.
pub const CHUNK_SIZE: usize = 18 * 1024 * 1024;
pub const TG_CLOUD_WIDTH: f32 = 680.0;
pub const TG_CLOUD_HEIGHT: f32 = 470.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudChunk {
    pub file_id: String,
    pub message_id: i64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudFileEntry {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub uploaded_at: String,
    pub kind_tag: String,
    pub chunks: Vec<CloudChunk>,
    pub local_path: String,
    pub folder: String,
}

#[derive(Debug, Clone)]
pub struct TgCloudConfig {
    pub enabled: bool,
    pub bot_token: String,
    pub chat_id: String,
    pub bot_username: String,
    pub chat_label: String,
    pub catalog_msg_id: i64,
    pub last_update_id: i64,
}

impl Default for TgCloudConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bot_token: String::new(),
            chat_id: String::new(),
            bot_username: String::new(),
            chat_label: String::new(),
            catalog_msg_id: 0,
            last_update_id: 0,
        }
    }
}

impl TgCloudConfig {
    pub fn is_configured(&self) -> bool {
        !self.bot_token.trim().is_empty() && !self.chat_id.trim().is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct TgCloudSnapshot {
    pub rev: u64,
    pub enabled: bool,
    pub configured: bool,
    pub connected: bool,
    pub busy: bool,
    pub is_uploading: bool,
    pub is_downloading: bool,
    pub progress: f32,
    pub status: String,
    pub bot_token: String,
    pub chat_id: String,
    pub bot_username: String,
    pub chat_label: String,
    pub files: Vec<CloudFileEntry>,
    pub folders: Vec<String>,
    pub deleted_msg_ids: Vec<i64>,
    pub total_bytes: u64,
    pub active_file_name: String,
}

impl Default for TgCloudSnapshot {
    fn default() -> Self {
        Self {
            rev: 0,
            enabled: true,
            configured: false,
            connected: false,
            busy: false,
            is_uploading: false,
            is_downloading: false,
            progress: 0.0,
            status: "Configure Bot Token & Chat ID to use Telegram Cloud".to_string(),
            bot_token: String::new(),
            chat_id: String::new(),
            bot_username: String::new(),
            chat_label: String::new(),
            files: Vec::new(),
            folders: Vec::new(),
            deleted_msg_ids: Vec::new(),
            total_bytes: 0,
            active_file_name: String::new(),
        }
    }
}

pub enum TgCommand {
    ToggleEnabled,
    SaveAndTest { token: String, chat_id: String },
    DetectChatId { token: String },
    UploadFiles { paths: Vec<String>, folder: String },
    DownloadFile { id: String },
    DeleteFile { id: String },
    CreateFolder { parent: String, name: String },
    DeleteFolder { path: String },
    SyncFromTelegram,
}

pub struct TgCloudController {
    tx: Sender<TgCommand>,
    state: Arc<Mutex<TgCloudSnapshot>>,
    cancel_flag: Arc<AtomicBool>,
}

impl TgCloudController {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<TgCommand>();
        let cfg = load_tg_config();
        let (files, folders, deleted_msg_ids) = load_tg_index();
        let total_bytes: u64 = files.iter().map(|f| f.size).sum();
        let configured = cfg.is_configured();

        let initial = TgCloudSnapshot {
            rev: 1,
            enabled: cfg.enabled,
            configured,
            connected: cfg.enabled && configured && !cfg.bot_username.is_empty(),
            busy: false,
            is_uploading: false,
            is_downloading: false,
            progress: 0.0,
            status: if !cfg.enabled {
                "Telegram Cloud · OFF".to_string()
            } else if configured {
                format!("Ready · {} files ({})", files.len(), format_bytes(total_bytes))
            } else {
                "Set Bot Token & Chat ID to start".to_string()
            },
            bot_token: cfg.bot_token,
            chat_id: cfg.chat_id,
            bot_username: cfg.bot_username,
            chat_label: cfg.chat_label,
            files,
            folders,
            deleted_msg_ids,
            total_bytes,
            active_file_name: String::new(),
        };

        let state = Arc::new(Mutex::new(initial));
        let state_bg = state.clone();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel_flag.clone();

        std::thread::Builder::new()
            .name("tg-cloud-worker".into())
            .spawn(move || worker_loop(rx, state_bg, cancel_bg))
            .ok();

        Self {
            tx,
            state,
            cancel_flag,
        }
    }

    pub fn send(&self, cmd: TgCommand) {
        self.cancel_flag.store(false, Ordering::Release);
        let _ = self.tx.send(cmd);
    }

    pub fn cancel_transfer(&self) {
        self.cancel_flag.store(true, Ordering::Release);
    }

    pub fn snapshot(&self) -> TgCloudSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn cloud_downloads_dir() -> PathBuf {
        let base = if let Ok(profile) = std::env::var("USERPROFILE") {
            PathBuf::from(profile).join("Downloads").join("GlassIsland").join("Cloud")
        } else {
            data_dir().join("Cloud")
        };
        let _ = std::fs::create_dir_all(&base);
        base
    }
}

fn data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn config_path() -> PathBuf {
    data_dir().join("tg_cloud_config.ini")
}

fn index_path() -> PathBuf {
    data_dir().join("tg_cloud_index.tsv")
}

pub fn load_tg_config() -> TgCloudConfig {
    let mut cfg = TgCloudConfig::default();
    let Ok(text) = std::fs::read_to_string(config_path()) else {
        return cfg;
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "enabled" => cfg.enabled = !matches!(v.trim(), "false" | "0"),
            "bot_token" => cfg.bot_token = v.trim().to_string(),
            "chat_id" => cfg.chat_id = v.trim().to_string(),
            "bot_username" => cfg.bot_username = v.trim().to_string(),
            "chat_label" => cfg.chat_label = v.trim().to_string(),
            "catalog_msg_id" => {
                if let Ok(n) = v.trim().parse::<i64>() {
                    cfg.catalog_msg_id = n;
                }
            }
            "last_update_id" => {
                if let Ok(n) = v.trim().parse::<i64>() {
                    cfg.last_update_id = n;
                }
            }
            _ => {}
        }
    }
    cfg
}

pub fn save_tg_config(cfg: &TgCloudConfig) {
    let body = format!(
        "enabled={}\nbot_token={}\nchat_id={}\nbot_username={}\nchat_label={}\ncatalog_msg_id={}\nlast_update_id={}\n",
        cfg.enabled,
        cfg.bot_token.trim(),
        cfg.chat_id.trim(),
        cfg.bot_username.trim(),
        cfg.chat_label.trim(),
        cfg.catalog_msg_id,
        cfg.last_update_id
    );
    let _ = std::fs::write(config_path(), body);
}

pub fn normalize_folder_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = trimmed
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

pub fn parent_folder_path(folder: &str) -> String {
    let norm = normalize_folder_path(folder);
    if norm == "/" {
        return "/".to_string();
    }
    match norm.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => norm[..idx].to_string(),
    }
}

fn sanitize_field(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

pub fn serialize_index(
    entries: &[CloudFileEntry],
    folders: &[String],
    deleted_msg_ids: &[i64],
) -> String {
    let mut out = String::new();
    for f in folders {
        let norm = normalize_folder_path(f);
        if norm != "/" {
            out.push_str(&format!("#FOLDER\t{}\n", sanitize_field(&norm)));
        }
    }
    for mid in deleted_msg_ids {
        if *mid > 0 {
            out.push_str(&format!("#DELETED\t{}\n", mid));
        }
    }
    for e in entries {
        let chunks_str: Vec<String> = e
            .chunks
            .iter()
            .map(|c| format!("{}:{}:{}", c.file_id, c.message_id, c.size))
            .collect();
        let folder = normalize_folder_path(&e.folder);
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            sanitize_field(&e.id),
            sanitize_field(&e.name),
            e.size,
            sanitize_field(&e.uploaded_at),
            sanitize_field(&e.kind_tag),
            sanitize_field(&e.local_path),
            chunks_str.join(";"),
            sanitize_field(&folder),
        ));
    }
    out
}

pub fn parse_index(text: &str) -> (Vec<CloudFileEntry>, Vec<String>, Vec<i64>) {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut deleted_msg_ids = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#FOLDER\t") {
            let norm = normalize_folder_path(rest);
            if norm != "/" && !folders.contains(&norm) {
                folders.push(norm);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#DELETED\t") {
            if let Ok(mid) = rest.trim().parse::<i64>() {
                if mid > 0 && !deleted_msg_ids.contains(&mid) {
                    deleted_msg_ids.push(mid);
                }
            }
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 7 {
            continue;
        }
        let Ok(size) = cols[2].parse::<u64>() else {
            continue;
        };
        let mut chunks = Vec::new();
        for part in cols[6].split(';') {
            if part.trim().is_empty() {
                continue;
            }
            let sub: Vec<&str> = part.split(':').collect();
            if sub.len() >= 3 {
                if let (Ok(mid), Ok(csz)) = (sub[1].parse::<i64>(), sub[2].parse::<u64>()) {
                    chunks.push(CloudChunk {
                        file_id: sub[0].to_string(),
                        message_id: mid,
                        size: csz,
                    });
                }
            }
        }
        if chunks.is_empty() {
            continue;
        }
        let folder = cols
            .get(7)
            .map(|s| normalize_folder_path(s))
            .unwrap_or_else(|| "/".to_string());
        if folder != "/" && !folders.contains(&folder) {
            folders.push(folder.clone());
        }
        files.push(CloudFileEntry {
            id: cols[0].to_string(),
            name: cols[1].to_string(),
            size,
            uploaded_at: cols[3].to_string(),
            kind_tag: cols[4].to_string(),
            local_path: cols[5].to_string(),
            chunks,
            folder,
        });
    }
    (files, folders, deleted_msg_ids)
}

pub fn load_tg_index() -> (Vec<CloudFileEntry>, Vec<String>, Vec<i64>) {
    let Ok(text) = std::fs::read_to_string(index_path()) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    parse_index(&text)
}

pub fn save_tg_index(entries: &[CloudFileEntry], folders: &[String], deleted_msg_ids: &[i64]) {
    let _ = std::fs::write(index_path(), serialize_index(entries, folders, deleted_msg_ids));
}

fn is_entry_deleted(entry: &CloudFileEntry, deleted_msg_ids: &[i64]) -> bool {
    entry
        .chunks
        .iter()
        .any(|c| c.message_id > 0 && deleted_msg_ids.contains(&c.message_id))
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn kind_tag_for_name(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" => "IMG",
        "mp4" | "mkv" | "mov" | "avi" | "webm" => "VID",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => "AUD",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" => "ZIP",
        "pdf" | "doc" | "docx" | "txt" | "md" | "xlsx" | "pptx" | "csv" => "DOC",
        _ => "BIN",
    }
}

fn update_state(state: &Arc<Mutex<TgCloudSnapshot>>, f: impl FnOnce(&mut TgCloudSnapshot)) {
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut s);
    s.rev += 1;
}

fn worker_loop(
    rx: Receiver<TgCommand>,
    state: Arc<Mutex<TgCloudSnapshot>>,
    cancel_flag: Arc<AtomicBool>,
) {
    while let Ok(cmd) = rx.recv() {
        cancel_flag.store(false, Ordering::Release);
        match cmd {
            TgCommand::ToggleEnabled => {
                handle_toggle_enabled(&state);
            }
            TgCommand::SaveAndTest { token, chat_id } => {
                handle_save_and_test(&state, token.trim().to_string(), chat_id.trim().to_string());
            }
            TgCommand::DetectChatId { token } => {
                handle_detect_chat_id(&state, token.trim().to_string());
            }
            TgCommand::UploadFiles { paths, folder } => {
                let target_folder = normalize_folder_path(&folder);
                for path in paths {
                    if cancel_flag.load(Ordering::Acquire) {
                        break;
                    }
                    handle_upload(&state, &path, &target_folder, &cancel_flag);
                }
            }
            TgCommand::DownloadFile { id } => {
                handle_download(&state, &id, &cancel_flag);
            }
            TgCommand::DeleteFile { id } => {
                handle_delete(&state, &id);
            }
            TgCommand::CreateFolder { parent, name } => {
                handle_create_folder(&state, &parent, &name);
            }
            TgCommand::DeleteFolder { path } => {
                handle_delete_folder(&state, &path);
            }
            TgCommand::SyncFromTelegram => {
                handle_sync_from_telegram(&state);
            }
        }
    }
}

fn handle_toggle_enabled(state: &Arc<Mutex<TgCloudSnapshot>>) {
    let mut cfg = load_tg_config();
    cfg.enabled = !cfg.enabled;
    save_tg_config(&cfg);
    update_state(state, |s| {
        s.enabled = cfg.enabled;
        if !cfg.enabled {
            s.connected = false;
            s.status = "Telegram Cloud · OFF".to_string();
        } else {
            s.connected = s.configured && !s.bot_username.is_empty();
            s.status = if s.configured {
                format!(
                    "Ready · {} files ({})",
                    s.files.len(),
                    format_bytes(s.total_bytes)
                )
            } else {
                "Set Bot Token & Chat ID to start".to_string()
            };
        }
    });
}

fn handle_save_and_test(state: &Arc<Mutex<TgCloudSnapshot>>, token: String, chat_id: String) {
    if token.is_empty() {
        update_state(state, |s| {
            s.status = "Bot Token cannot be empty".to_string();
        });
        return;
    }
    update_state(state, |s| {
        s.busy = true;
        s.progress = 0.0;
        s.status = "Verifying Bot Token with api.telegram.org...".to_string();
    });

    match tg_get_me(&token) {
        Ok(username) => {
            let prev_cfg = load_tg_config();
            let mut cfg = TgCloudConfig {
                enabled: true,
                bot_token: token,
                chat_id,
                bot_username: username.clone(),
                chat_label: String::new(),
                catalog_msg_id: prev_cfg.catalog_msg_id,
                last_update_id: prev_cfg.last_update_id,
            };
            if !cfg.chat_id.is_empty() {
                if let Ok(label) = tg_get_chat_title(&cfg.bot_token, &cfg.chat_id) {
                    cfg.chat_label = label;
                }
            }
            save_tg_config(&cfg);
            update_state(state, |s| {
                s.busy = false;
                s.bot_token = cfg.bot_token;
                s.chat_id = cfg.chat_id;
                s.bot_username = cfg.bot_username.clone();
                s.chat_label = cfg.chat_label.clone();
                s.configured = s.bot_token != "" && s.chat_id != "";
                s.connected = s.configured;
                s.status = if s.configured {
                    format!("Connected as @{}", username)
                } else {
                    format!("Bot @{} OK — now enter or Detect Chat ID", username)
                };
            });
        }
        Err(e) => {
            update_state(state, |s| {
                s.busy = false;
                s.connected = false;
                s.status = format!("Bot check failed: {}", e);
            });
        }
    }
}

fn handle_detect_chat_id(state: &Arc<Mutex<TgCloudSnapshot>>, token: String) {
    if token.is_empty() {
        update_state(state, |s| {
            s.status = "Paste your Bot Token first, then click Detect".to_string();
        });
        return;
    }
    update_state(state, |s| {
        s.busy = true;
        s.progress = 0.0;
        s.status = "Checking recent messages to detect Chat ID...".to_string();
    });

    match tg_detect_latest_chat(&token) {
        Ok((cid, label)) => {
            let mut cfg = load_tg_config();
            cfg.bot_token = token;
            cfg.chat_id = cid.clone();
            cfg.chat_label = label.clone();
            if cfg.bot_username.is_empty() {
                if let Ok(u) = tg_get_me(&cfg.bot_token) {
                    cfg.bot_username = u;
                }
            }
            save_tg_config(&cfg);
            update_state(state, |s| {
                s.busy = false;
                s.bot_token = cfg.bot_token;
                s.chat_id = cid.clone();
                s.bot_username = cfg.bot_username;
                s.chat_label = label.clone();
                s.configured = true;
                s.connected = true;
                s.status = if label.is_empty() {
                    format!("Detected Chat ID: {}", cid)
                } else {
                    format!("Detected {} ({})", label, cid)
                };
            });
        }
        Err(e) => {
            update_state(state, |s| {
                s.busy = false;
                s.status = e;
            });
        }
    }
}

fn handle_upload(
    state: &Arc<Mutex<TgCloudSnapshot>>,
    path_str: &str,
    folder: &str,
    cancel_flag: &AtomicBool,
) {
    let path = Path::new(path_str);
    let Ok(meta) = std::fs::metadata(path) else {
        update_state(state, |s| {
            s.status = "Selected file does not exist".to_string();
        });
        return;
    };
    if !meta.is_file() {
        update_state(state, |s| {
            s.status = "Folders are not supported directly (zip first)".to_string();
        });
        return;
    }

    let (token, chat_id) = {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        (s.bot_token.clone(), s.chat_id.clone())
    };
    if token.is_empty() || chat_id.is_empty() {
        update_state(state, |s| {
            s.status = "Configure Bot Token & Chat ID before uploading".to_string();
        });
        return;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.bin")
        .to_string();
    let total_size = meta.len();
    if total_size == 0 {
        update_state(state, |s| {
            s.status = "Cannot upload empty 0-byte file".to_string();
        });
        return;
    }

    let total_chunks = ((total_size as usize + CHUNK_SIZE - 1) / CHUNK_SIZE).max(1);
    update_state(state, |s| {
        s.busy = true;
        s.is_uploading = true;
        s.is_downloading = false;
        s.progress = 0.02;
        s.active_file_name = file_name.clone();
        s.status = format!("Uploading {} ({})...", file_name, format_bytes(total_size));
    });

    let Ok(mut file) = File::open(path) else {
        update_state(state, |s| {
            s.busy = false;
            s.is_uploading = false;
            s.status = format!("Cannot open {}", file_name);
        });
        return;
    };

    let mut chunks: Vec<CloudChunk> = Vec::with_capacity(total_chunks);
    let mut buf = vec![0_u8; CHUNK_SIZE.min(total_size as usize)];

    for idx in 0..total_chunks {
        if cancel_flag.load(Ordering::Acquire) {
            for c in &chunks {
                let _ = tg_delete_message(&token, &chat_id, c.message_id);
            }
            update_state(state, |s| {
                s.busy = false;
                s.is_uploading = false;
                s.progress = 0.0;
                s.status = format!("Cancelled upload ({})", file_name);
            });
            return;
        }
        let mut read_total = 0usize;
        while read_total < buf.len() {
            match file.read(&mut buf[read_total..]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(e) => {
                    update_state(state, |s| {
                        s.busy = false;
                        s.is_uploading = false;
                        s.status = format!("Read error: {}", e);
                    });
                    return;
                }
            }
        }
        if read_total == 0 {
            break;
        }

        let part_name = if total_chunks == 1 {
            file_name.clone()
        } else {
            format!("{}.part{:03}", file_name, idx + 1)
        };
        let caption = if total_chunks == 1 {
            format!("☁️ {} ({})", file_name, format_bytes(total_size))
        } else {
            format!(
                "☁️ {} [{}/{}] ({})",
                file_name,
                idx + 1,
                total_chunks,
                format_bytes(total_size)
            )
        };

        update_state(state, |s| {
            s.progress = ((idx as f32) + 0.15) / (total_chunks as f32);
            s.status = if total_chunks == 1 {
                format!("Uploading {}...", file_name)
            } else {
                format!("Uploading {} ({}/{})...", file_name, idx + 1, total_chunks)
            };
        });

        match tg_send_document(&token, &chat_id, &part_name, &caption, &buf[..read_total]) {
            Ok((file_id, message_id)) => {
                chunks.push(CloudChunk {
                    file_id,
                    message_id,
                    size: read_total as u64,
                });
                update_state(state, |s| {
                    s.progress = ((idx + 1) as f32) / (total_chunks as f32);
                });
            }
            Err(e) => {
                update_state(state, |s| {
                    s.busy = false;
                    s.is_uploading = false;
                    s.progress = 0.0;
                    s.status = format!("Upload failed: {}", e);
                });
                return;
            }
        }
    }

    let now_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let entry = CloudFileEntry {
        id: format!("{}_{}", now_id, chunks[0].message_id),
        name: file_name.clone(),
        size: total_size,
        uploaded_at: Local::now().format("%d/%m %H:%M").to_string(),
        kind_tag: kind_tag_for_name(&file_name).to_string(),
        chunks,
        local_path: path_str.to_string(),
        folder: normalize_folder_path(folder),
    };

    let (token_sync, chat_sync, files_sync, folders_sync, deleted_sync) = {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.files.insert(0, entry);
        if folder != "/" && !s.folders.contains(&folder.to_string()) {
            s.folders.push(folder.to_string());
        }
        s.total_bytes = s.files.iter().map(|f| f.size).sum();
        save_tg_index(&s.files, &s.folders, &s.deleted_msg_ids);
        s.connected = true;
        s.progress = 0.96;
        s.status = format!("Syncing {} to Telegram catalog...", file_name);
        s.rev += 1;
        (
            s.bot_token.clone(),
            s.chat_id.clone(),
            s.files.clone(),
            s.folders.clone(),
            s.deleted_msg_ids.clone(),
        )
    };
    push_pinned_catalog(&token_sync, &chat_sync, &files_sync, &folders_sync, &deleted_sync);
    update_state(state, |s| {
        s.busy = false;
        s.is_uploading = false;
        s.progress = 1.0;
        s.status = format!("Uploaded {} to Telegram Cloud", file_name);
    });
}

fn unique_dest_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = Path::new(name).extension().and_then(|e| e.to_str());
    for i in 1..1000 {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{} ({}).{}", stem, i, e),
            _ => format!("{} ({})", stem, i),
        };
        let p = dir.join(next_name);
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{}_{}", stem, Local::now().timestamp()))
}

fn handle_download(
    state: &Arc<Mutex<TgCloudSnapshot>>,
    id: &str,
    cancel_flag: &AtomicBool,
) {
    let (token, entry_opt) = {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        (
            s.bot_token.clone(),
            s.files.iter().find(|f| f.id == id).cloned(),
        )
    };
    let Some(entry) = entry_opt else {
        return;
    };
    if token.is_empty() {
        update_state(state, |s| {
            s.status = "Bot Token missing".to_string();
        });
        return;
    }

    let dest_dir = TgCloudController::cloud_downloads_dir();
    let dest_path = unique_dest_path(&dest_dir, &entry.name);
    let total_chunks = entry.chunks.len().max(1);

    update_state(state, |s| {
        s.busy = true;
        s.is_uploading = false;
        s.is_downloading = true;
        s.progress = 0.05;
        s.active_file_name = entry.name.clone();
        s.status = format!("Downloading {}...", entry.name);
    });

    let Ok(mut out_file) = File::create(&dest_path) else {
        update_state(state, |s| {
            s.busy = false;
            s.is_downloading = false;
            s.status = "Cannot create destination file".to_string();
        });
        return;
    };

    for (idx, chunk) in entry.chunks.iter().enumerate() {
        if cancel_flag.load(Ordering::Acquire) {
            drop(out_file);
            let _ = std::fs::remove_file(&dest_path);
            update_state(state, |s| {
                s.busy = false;
                s.is_downloading = false;
                s.progress = 0.0;
                s.status = format!("Cancelled download ({})", entry.name);
            });
            return;
        }
        update_state(state, |s| {
            s.progress = ((idx as f32) + 0.2) / (total_chunks as f32);
            s.status = if total_chunks == 1 {
                format!("Downloading {}...", entry.name)
            } else {
                format!("Downloading {} ({}/{})...", entry.name, idx + 1, total_chunks)
            };
        });

        let bytes = match tg_get_file_bytes(&token, &chunk.file_id) {
            Ok(b) => b,
            Err(e) => {
                drop(out_file);
                let _ = std::fs::remove_file(&dest_path);
                update_state(state, |s| {
                    s.busy = false;
                    s.is_downloading = false;
                    s.progress = 0.0;
                    s.status = format!("Download failed: {}", e);
                });
                return;
            }
        };

        if let Err(e) = out_file.write_all(&bytes) {
            drop(out_file);
            let _ = std::fs::remove_file(&dest_path);
            update_state(state, |s| {
                s.busy = false;
                s.is_downloading = false;
                s.status = format!("Write error: {}", e);
            });
            return;
        }
    }

    let saved_str = dest_path.to_string_lossy().to_string();
    update_state(state, |s| {
        if let Some(item) = s.files.iter_mut().find(|f| f.id == id) {
            item.local_path = saved_str.clone();
        }
        save_tg_index(&s.files, &s.folders, &s.deleted_msg_ids);
        s.busy = false;
        s.is_downloading = false;
        s.progress = 1.0;
        s.status = format!("Saved {}", entry.name);
    });
}

fn handle_delete(state: &Arc<Mutex<TgCloudSnapshot>>, id: &str) {
    let (token, chat_id, entry_opt) = {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        (
            s.bot_token.clone(),
            s.chat_id.clone(),
            s.files.iter().find(|f| f.id == id).cloned(),
        )
    };
    let Some(entry) = entry_opt else {
        return;
    };

    let total_chunks = entry.chunks.len().max(1);
    update_state(state, |s| {
        s.busy = true;
        s.is_uploading = false;
        s.is_downloading = false;
        s.progress = 0.0;
        s.status = format!("Deleting {}...", entry.name);
    });

    if !token.is_empty() && !chat_id.is_empty() {
        for (idx, chunk) in entry.chunks.iter().enumerate() {
            if total_chunks > 1 {
                update_state(state, |s| {
                    s.progress = ((idx as f32) + 0.3) / (total_chunks as f32) * 0.9;
                    s.status = format!("Deleting {} ({}/{})...", entry.name, idx + 1, total_chunks);
                });
            }
            let _ = tg_delete_message(&token, &chat_id, chunk.message_id);
        }
    }

    let (files_sync, folders_sync, deleted_sync) = {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        for c in &entry.chunks {
            if c.message_id > 0 && !s.deleted_msg_ids.contains(&c.message_id) {
                s.deleted_msg_ids.push(c.message_id);
            }
        }
        s.files.retain(|f| f.id != id);
        s.total_bytes = s.files.iter().map(|f| f.size).sum();
        save_tg_index(&s.files, &s.folders, &s.deleted_msg_ids);
        s.progress = if !token.is_empty() && !chat_id.is_empty() { 0.95 } else { 1.0 };
        s.status = if !token.is_empty() && !chat_id.is_empty() {
            "Updating Telegram catalog...".to_string()
        } else {
            format!("Removed {}", entry.name)
        };
        s.rev += 1;
        (
            s.files.clone(),
            s.folders.clone(),
            s.deleted_msg_ids.clone(),
        )
    };
    if !token.is_empty() && !chat_id.is_empty() {
        push_pinned_catalog(&token, &chat_id, &files_sync, &folders_sync, &deleted_sync);
    }
    update_state(state, |s| {
        s.busy = false;
        s.progress = 1.0;
        s.status = format!("Removed {}", entry.name);
    });
}

fn handle_create_folder(state: &Arc<Mutex<TgCloudSnapshot>>, parent: &str, name: &str) {
    let clean = name.trim().replace(['/', '\\', '\t', '\r', '\n'], "");
    if clean.is_empty() || clean == "." || clean == ".." {
        return;
    }
    let parent_norm = normalize_folder_path(parent);
    let new_path = if parent_norm == "/" {
        format!("/{}", clean)
    } else {
        format!("{}/{}", parent_norm, clean)
    };
    let (token, chat_id, files, folders, deleted) = {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if !s.folders.contains(&new_path) {
            s.folders.push(new_path.clone());
            save_tg_index(&s.files, &s.folders, &s.deleted_msg_ids);
        }
        let has_remote = !s.bot_token.is_empty() && !s.chat_id.is_empty();
        if has_remote {
            s.busy = true;
            s.progress = 0.0;
            s.status = format!("Syncing folder {}...", new_path);
        } else {
            s.status = format!("Created folder {}", new_path);
        }
        s.rev += 1;
        (
            s.bot_token.clone(),
            s.chat_id.clone(),
            s.files.clone(),
            s.folders.clone(),
            s.deleted_msg_ids.clone(),
        )
    };
    if !token.is_empty() && !chat_id.is_empty() {
        push_pinned_catalog(&token, &chat_id, &files, &folders, &deleted);
        update_state(state, |s| {
            s.busy = false;
            s.progress = 1.0;
            s.status = format!("Created folder {}", new_path);
        });
    }
}

fn handle_delete_folder(state: &Arc<Mutex<TgCloudSnapshot>>, path: &str) {
    let norm = normalize_folder_path(path);
    if norm == "/" {
        return;
    }
    let parent = parent_folder_path(&norm);
    let prefix = format!("{}/", norm);
    let (token, chat_id, files, folders, deleted) = {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.folders.retain(|f| f != &norm && !f.starts_with(&prefix));
        for f in &mut s.files {
            if f.folder == norm || f.folder.starts_with(&prefix) {
                f.folder = parent.clone();
            }
        }
        save_tg_index(&s.files, &s.folders, &s.deleted_msg_ids);
        let has_remote = !s.bot_token.is_empty() && !s.chat_id.is_empty();
        if has_remote {
            s.busy = true;
            s.progress = 0.0;
            s.status = format!("Syncing removed folder {}...", norm);
        } else {
            s.status = format!("Removed folder {} (files moved to {})", norm, parent);
        }
        s.rev += 1;
        (
            s.bot_token.clone(),
            s.chat_id.clone(),
            s.files.clone(),
            s.folders.clone(),
            s.deleted_msg_ids.clone(),
        )
    };
    if !token.is_empty() && !chat_id.is_empty() {
        push_pinned_catalog(&token, &chat_id, &files, &folders, &deleted);
        update_state(state, |s| {
            s.busy = false;
            s.progress = 1.0;
            s.status = format!("Removed folder {} (files moved to {})", norm, parent);
        });
    }
}

fn handle_sync_from_telegram(state: &Arc<Mutex<TgCloudSnapshot>>) {
    let (token, chat_id) = {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        (s.bot_token.clone(), s.chat_id.clone())
    };
    if token.is_empty() || chat_id.is_empty() {
        update_state(state, |s| {
            s.status = "Configure Bot Token & Chat ID before syncing".to_string();
        });
        return;
    }

    update_state(state, |s| {
        s.busy = true;
        s.progress = 0.0;
        s.status = "Syncing catalog & incoming files from Telegram...".to_string();
    });

    let mut imported_count = 0usize;
    let mut new_from_updates = false;
    let (mut merged_files, mut merged_folders, mut merged_deleted) = {
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        (s.files.clone(), s.folders.clone(), s.deleted_msg_ids.clone())
    };

    // 1. Pull pinned catalog index from getChat (preserves all historical uploads, folders & deletions)
    if let Ok(Some(pinned_file_id)) = tg_get_pinned_catalog_file_id(&token, &chat_id) {
        if let Ok(bytes) = tg_get_file_bytes(&token, &pinned_file_id) {
            let text = String::from_utf8_lossy(&bytes);
            let (cloud_files, cloud_folders, cloud_deleted) = parse_index(&text);
            for mid in cloud_deleted {
                if !merged_deleted.contains(&mid) {
                    merged_deleted.push(mid);
                }
            }
            // Propagate deletions recorded in cloud catalog
            merged_files.retain(|f| !is_entry_deleted(f, &merged_deleted));

            for folder in cloud_folders {
                if !merged_folders.contains(&folder) {
                    merged_folders.push(folder);
                }
            }
            for cf in cloud_files {
                if is_entry_deleted(&cf, &merged_deleted) {
                    continue;
                }
                if !merged_files.iter().any(|f| f.id == cf.id) {
                    merged_files.push(cf);
                    imported_count += 1;
                }
            }
        }
    }

    update_state(state, |s| {
        s.progress = 0.65;
    });

    // 2. Scan NEW incoming messages from phone/other devices via getUpdates (with offset acknowledgment)
    let mut cfg = load_tg_config();
    if let Ok((incoming, max_update_id)) =
        tg_fetch_recent_incoming_files(&token, &chat_id, cfg.last_update_id)
    {
        for inc in incoming {
            if is_entry_deleted(&inc, &merged_deleted) {
                continue;
            }
            let already_has_msg = merged_files
                .iter()
                .any(|f| f.chunks.iter().any(|c| c.message_id == inc.chunks[0].message_id));
            if !already_has_msg {
                merged_files.insert(0, inc);
                imported_count += 1;
                new_from_updates = true;
            }
        }
        if let Some(max_uid) = max_update_id {
            if max_uid > cfg.last_update_id {
                cfg.last_update_id = max_uid;
                save_tg_config(&cfg);
                // Confirm offset on Telegram so consumed updates are purged and never re-imported
                let _ = tg_ack_updates(&token, max_uid + 1);
            }
        }
    }

    save_tg_index(&merged_files, &merged_folders, &merged_deleted);
    if new_from_updates {
        update_state(state, |s| {
            s.progress = 0.9;
            s.status = "Updating Telegram catalog...".to_string();
        });
        push_pinned_catalog(&token, &chat_id, &merged_files, &merged_folders, &merged_deleted);
    }
    let total_bytes: u64 = merged_files.iter().map(|f| f.size).sum();

    update_state(state, |s| {
        s.files = merged_files;
        s.folders = merged_folders;
        s.deleted_msg_ids = merged_deleted;
        s.total_bytes = total_bytes;
        s.busy = false;
        s.connected = true;
        s.progress = 1.0;
        s.status = if imported_count > 0 {
            format!("Synced {} item(s) from Telegram", imported_count)
        } else {
            format!("Up to date · {} files ({})", s.files.len(), format_bytes(total_bytes))
        };
    });
}

fn push_pinned_catalog(
    token: &str,
    chat_id: &str,
    files: &[CloudFileEntry],
    folders: &[String],
    deleted_msg_ids: &[i64],
) {
    let data = serialize_index(files, folders, deleted_msg_ids);
    let prev_msg_id = load_tg_config().catalog_msg_id;
    if let Ok((_fid, new_msg_id)) = tg_send_document(
        token,
        chat_id,
        "_glassisland_index.tsv",
        "🗂 GlassIsland CloudStore Catalog (Pinned)",
        data.as_bytes(),
    ) {
        let _ = tg_pin_chat_message(token, chat_id, new_msg_id);
        if prev_msg_id > 0 && prev_msg_id != new_msg_id {
            let _ = tg_delete_message(token, chat_id, prev_msg_id);
        }
        let mut cfg = load_tg_config();
        cfg.catalog_msg_id = new_msg_id;
        save_tg_config(&cfg);
    }
}

// ─── Minimal Zero-Dependency JSON Helpers for Telegram Bot API ───

fn json_extract_bool(json: &str, key: &str) -> Option<bool> {
    let pat = format!("\"{}\":", key);
    let idx = json.find(&pat)?;
    let rest = json[idx + pat.len()..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn json_extract_string_after(slice: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\":", key);
    let idx = slice.find(&pat)?;
    let rest = slice[idx + pat.len()..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            return Some(out);
        }
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                }
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    None
}

fn json_extract_i64_after(slice: &str, key: &str) -> Option<i64> {
    let pat = format!("\"{}\":", key);
    let idx = slice.find(&pat)?;
    let rest = slice[idx + pat.len()..].trim_start();
    let mut num = String::new();
    for (i, ch) in rest.chars().enumerate() {
        if (i == 0 && ch == '-') || ch.is_ascii_digit() {
            num.push(ch);
        } else {
            break;
        }
    }
    num.parse::<i64>().ok()
}

pub fn parse_tg_error(json: &str) -> String {
    json_extract_string_after(json, "description")
        .unwrap_or_else(|| "Telegram API returned an error".to_string())
}

pub fn parse_send_document_response(json: &str) -> Result<(String, i64), String> {
    if json_extract_bool(json, "ok") != Some(true) {
        return Err(parse_tg_error(json));
    }
    let message_id = json_extract_i64_after(json, "message_id")
        .ok_or_else(|| "Missing message_id in Telegram response".to_string())?;
    let file_id = json_extract_string_after(json, "file_id")
        .ok_or_else(|| "Missing file_id in Telegram response".to_string())?;
    Ok((file_id, message_id))
}

pub fn parse_get_updates_chat(json: &str) -> Result<(String, String), String> {
    if json_extract_bool(json, "ok") != Some(true) {
        return Err(parse_tg_error(json));
    }
    // Scan from the last "chat":{...} block so the most recent message wins
    let Some(pos) = json.rfind("\"chat\":{") else {
        return Err("No recent chat found — send /start to your bot first!".to_string());
    };
    let tail = &json[pos..];
    let chat_id = json_extract_i64_after(tail, "id")
        .ok_or_else(|| "Could not parse chat.id from updates".to_string())?;
    let title = json_extract_string_after(tail, "title")
        .or_else(|| json_extract_string_after(tail, "username"))
        .or_else(|| json_extract_string_after(tail, "first_name"))
        .unwrap_or_default();
    Ok((chat_id.to_string(), title))
}

// ─── Telegram Bot API Calls ───

fn tg_get_me(token: &str) -> Result<String, String> {
    let path = format!("/bot{}/getMe", token);
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    if json_extract_bool(&body, "ok") != Some(true) {
        return Err(parse_tg_error(&body));
    }
    json_extract_string_after(&body, "username")
        .ok_or_else(|| "Bot username not found".to_string())
}

fn tg_get_chat_title(token: &str, chat_id: &str) -> Result<String, String> {
    let path = format!("/bot{}/getChat?chat_id={}", token, chat_id);
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    if json_extract_bool(&body, "ok") != Some(true) {
        return Err(parse_tg_error(&body));
    }
    Ok(json_extract_string_after(&body, "title")
        .or_else(|| json_extract_string_after(&body, "username"))
        .or_else(|| json_extract_string_after(&body, "first_name"))
        .unwrap_or_default())
}

fn tg_detect_latest_chat(token: &str) -> Result<(String, String), String> {
    let path = format!("/bot{}/getUpdates?limit=20", token);
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    parse_get_updates_chat(&body)
}

fn tg_send_document(
    token: &str,
    chat_id: &str,
    filename: &str,
    caption: &str,
    data: &[u8],
) -> Result<(String, i64), String> {
    let boundary = format!(
        "----GlassIslandTgBoundary{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(123456)
    );
    let safe_name = filename.replace('"', "_");
    let mut body = Vec::with_capacity(data.len() + 1024);

    let fields: HashMap<&str, &str> =
        HashMap::from([("chat_id", chat_id), ("caption", caption)]);
    for (k, v) in fields {
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                boundary, k, v
            )
            .as_bytes(),
        );
    }

    body.extend_from_slice(
        format!(
            "--{}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n",
            boundary, safe_name
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());

    let content_type = format!("Content-Type: multipart/form-data; boundary={}\r\n", boundary);
    let path = format!("/bot{}/sendDocument", token);
    let resp = winhttp_request("POST", "api.telegram.org", &path, Some(&content_type), &body)?;
    let resp_str = String::from_utf8_lossy(&resp);
    parse_send_document_response(&resp_str)
}

fn tg_get_file_bytes(token: &str, file_id: &str) -> Result<Vec<u8>, String> {
    let path = format!("/bot{}/getFile?file_id={}", token, file_id);
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    if json_extract_bool(&body, "ok") != Some(true) {
        return Err(parse_tg_error(&body));
    }
    let file_path = json_extract_string_after(&body, "file_path")
        .ok_or_else(|| "Missing file_path in getFile response".to_string())?;
    let dl_path = format!("/file/bot{}/{}", token, file_path);
    winhttp_request("GET", "api.telegram.org", &dl_path, None, &[])
}

fn tg_delete_message(token: &str, chat_id: &str, message_id: i64) -> Result<(), String> {
    let path = format!(
        "/bot{}/deleteMessage?chat_id={}&message_id={}",
        token, chat_id, message_id
    );
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    if json_extract_bool(&body, "ok") != Some(true) {
        return Err(parse_tg_error(&body));
    }
    Ok(())
}

fn tg_pin_chat_message(token: &str, chat_id: &str, message_id: i64) -> Result<(), String> {
    let path = format!(
        "/bot{}/pinChatMessage?chat_id={}&message_id={}&disable_notification=true",
        token, chat_id, message_id
    );
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    if json_extract_bool(&body, "ok") != Some(true) {
        return Err(parse_tg_error(&body));
    }
    Ok(())
}

fn tg_get_pinned_catalog_file_id(token: &str, chat_id: &str) -> Result<Option<String>, String> {
    let path = format!("/bot{}/getChat?chat_id={}", token, chat_id);
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    if json_extract_bool(&body, "ok") != Some(true) {
        return Err(parse_tg_error(&body));
    }
    let Some(pin_pos) = body.find("\"pinned_message\":") else {
        return Ok(None);
    };
    let tail = &body[pin_pos..];
    let fname = json_extract_string_after(tail, "file_name").unwrap_or_default();
    if fname == "_glassisland_index.tsv" {
        Ok(json_extract_string_after(tail, "file_id"))
    } else {
        Ok(None)
    }
}

fn tg_fetch_recent_incoming_files(
    token: &str,
    chat_id: &str,
    last_update_id: i64,
) -> Result<(Vec<CloudFileEntry>, Option<i64>), String> {
    let path = if last_update_id > 0 {
        format!("/bot{}/getUpdates?limit=50&offset={}", token, last_update_id + 1)
    } else {
        format!("/bot{}/getUpdates?limit=50", token)
    };
    let resp = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    let body = String::from_utf8_lossy(&resp);
    let max_uid = parse_max_update_id(&body);
    Ok((parse_incoming_files_from_updates(&body, chat_id), max_uid))
}

fn tg_ack_updates(token: &str, next_offset: i64) -> Result<(), String> {
    let path = format!("/bot{}/getUpdates?offset={}&limit=1", token, next_offset);
    let _ = winhttp_request("GET", "api.telegram.org", &path, None, &[])?;
    Ok(())
}

pub fn parse_max_update_id(json: &str) -> Option<i64> {
    let mut max_id: Option<i64> = None;
    let mut pos = 0usize;
    while let Some(rel) = json[pos..].find("\"update_id\":") {
        let start = pos + rel;
        if let Some(id) = json_extract_i64_after(&json[start..], "update_id") {
            max_id = Some(max_id.map_or(id, |m| m.max(id)));
        }
        pos = start + 12;
    }
    max_id
}

pub fn parse_incoming_files_from_updates(json: &str, target_chat_id: &str) -> Vec<CloudFileEntry> {
    let mut out = Vec::new();
    let mut search_from = 0usize;
    while let Some(rel) = json[search_from..].find("\"message_id\":") {
        let start = search_from + rel;
        search_from = start + 13;
        let end = json[search_from..]
            .find("\"message_id\":")
            .map(|e| search_from + e)
            .unwrap_or(json.len());
        let block = &json[start..end];

        let Some(mid) = json_extract_i64_after(block, "message_id") else {
            continue;
        };
        let Some(chat_pos) = block.find("\"chat\":{") else {
            continue;
        };
        let Some(cid) = json_extract_i64_after(&block[chat_pos..], "id") else {
            continue;
        };
        if cid.to_string() != target_chat_id.trim() {
            continue;
        }

        // Check document, video, audio, or photo
        let media_section = block
            .find("\"document\":{")
            .or_else(|| block.find("\"video\":{"))
            .or_else(|| block.find("\"audio\":{"));

        if let Some(mpos) = media_section {
            let mslice = &block[mpos..];
            let Some(file_id) = json_extract_string_after(mslice, "file_id") else {
                continue;
            };
            let name = json_extract_string_after(mslice, "file_name")
                .unwrap_or_else(|| format!("tg_media_{}", mid));
            if name == "_glassisland_index.tsv" {
                continue;
            }
            let size = json_extract_i64_after(mslice, "file_size").unwrap_or(0).max(0) as u64;
            out.push(CloudFileEntry {
                id: format!("tg_{}", mid),
                name: name.clone(),
                size,
                uploaded_at: Local::now().format("%d/%m %H:%M").to_string(),
                kind_tag: kind_tag_for_name(&name).to_string(),
                chunks: vec![CloudChunk {
                    file_id,
                    message_id: mid,
                    size,
                }],
                local_path: String::new(),
                folder: "/".to_string(),
            });
        } else if let Some(ppos) = block.find("\"photo\":[") {
            let pslice = &block[ppos..];
            // Pick the last (highest-resolution) photo object in the array
            if let Some(arr_end) = pslice.find(']') {
                let arr = &pslice[..arr_end];
                if let Some(last_fid_pos) = arr.rfind("\"file_id\":") {
                    let tail = &arr[last_fid_pos..];
                    if let Some(file_id) = json_extract_string_after(tail, "file_id") {
                        let size = json_extract_i64_after(tail, "file_size")
                            .unwrap_or(0)
                            .max(0) as u64;
                        let name = format!("photo_{}.jpg", mid);
                        out.push(CloudFileEntry {
                            id: format!("tg_{}", mid),
                            name,
                            size,
                            uploaded_at: Local::now().format("%d/%m %H:%M").to_string(),
                            kind_tag: "IMG".to_string(),
                            chunks: vec![CloudChunk {
                                file_id,
                                message_id: mid,
                                size,
                            }],
                            local_path: String::new(),
                            folder: "/".to_string(),
                        });
                    }
                }
            }
        }
    }
    out
}

// ─── Native WinHTTP Transport ───

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn winhttp_request(
    method: &str,
    host: &str,
    path: &str,
    extra_header: Option<&str>,
    body: &[u8],
) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    };

    let ua_w = wide("GlassIsland-TgCloud/1.0");
    let host_w = wide(host);
    let verb_w = wide(method);
    let path_w = wide(path);
    let hdr_w: Option<Vec<u16>> = extra_header.map(|h| h.encode_utf16().collect());

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHTTP session init failed".to_string());
        }
        let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 60_000, 120_000);

        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("Could not connect to api.telegram.org".to_string());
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
            return Err("WinHTTP request open failed".to_string());
        }

        let body_ptr = if body.is_empty() {
            None
        } else {
            Some(body.as_ptr() as *const _)
        };
        let send_ok = WinHttpSendRequest(
            req,
            hdr_w.as_deref(),
            body_ptr,
            body.len() as u32,
            body.len() as u32,
            0,
        )
        .is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();

        let mut resp = Vec::new();
        if send_ok {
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
                if resp.len() > 25 * 1024 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        if !send_ok {
            return Err("Network error talking to Telegram (check internet)".to_string());
        }
        if resp.is_empty() {
            return Err("Empty response from Telegram".to_string());
        }
        Ok(resp)
    }
}

#[cfg(not(windows))]
fn winhttp_request(
    _method: &str,
    _host: &str,
    _path: &str,
    _extra_header: Option<&str>,
    _body: &[u8],
) -> Result<Vec<u8>, String> {
    Err("Telegram CloudStore HTTP client requires Windows WinHTTP".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_send_document_and_get_updates_json() {
        let doc_json = r#"{"ok":true,"result":{"message_id":421,"chat":{"id":987654,"type":"private"},"document":{"file_name":"demo.zip","file_id":"BQACAgUAAxkBAAIB","file_size":1024}}}"#;
        let (fid, mid) = parse_send_document_response(doc_json).unwrap();
        assert_eq!(fid, "BQACAgUAAxkBAAIB");
        assert_eq!(mid, 421);

        let upd_json = r#"{"ok":true,"result":[{"update_id":1,"message":{"message_id":1,"chat":{"id":111,"first_name":"Old"}}},{"update_id":2,"message":{"message_id":2,"chat":{"id":-100222333444,"title":"My Cloud Vault","type":"channel"}}}]}"#;
        let (cid, title) = parse_get_updates_chat(upd_json).unwrap();
        assert_eq!(cid, "-100222333444");
        assert_eq!(title, "My Cloud Vault");
    }

    #[test]
    fn roundtrips_cloud_index_tsv() {
        let entries = vec![CloudFileEntry {
            id: "1700_42".into(),
            name: "archive.7z".into(),
            size: 38_000_000,
            uploaded_at: "10/12 01:30".into(),
            kind_tag: "ZIP".into(),
            local_path: "C:\\Users\\Demo\\archive.7z".into(),
            chunks: vec![
                CloudChunk {
                    file_id: "FID_1".into(),
                    message_id: 42,
                    size: 18_874_368,
                },
                CloudChunk {
                    file_id: "FID_2".into(),
                    message_id: 43,
                    size: 19_125_632,
                },
            ],
            folder: "/Backups".into(),
        }];
        let folders = vec!["/Backups".to_string(), "/Photos".to_string()];
        let deleted = vec![18, 99];
        let tsv = serialize_index(&entries, &folders, &deleted);
        let (parsed_files, parsed_folders, parsed_deleted) = parse_index(&tsv);
        assert_eq!(parsed_files, entries);
        assert_eq!(parsed_folders, folders);
        assert_eq!(parsed_deleted, deleted);
        assert!(!is_entry_deleted(&parsed_files[0], &parsed_deleted));
        assert!(is_entry_deleted(&parsed_files[0], &[42]));
    }

    #[test]
    fn parses_incoming_files_from_updates_json() {
        let upd = r#"{"ok":true,"result":[{"update_id":10,"message":{"message_id":77,"chat":{"id":-100999},"document":{"file_name":"notes.pdf","file_id":"DOC_77","file_size":4096}}},{"update_id":11,"message":{"message_id":78,"chat":{"id":-100999},"photo":[{"file_id":"P_SM","file_size":500},{"file_id":"P_LG","file_size":95000}]}}]}"#;
        let items = parse_incoming_files_from_updates(upd, "-100999");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "notes.pdf");
        assert_eq!(items[0].chunks[0].file_id, "DOC_77");
        assert_eq!(items[1].name, "photo_78.jpg");
        assert_eq!(items[1].chunks[0].file_id, "P_LG");
        assert_eq!(parse_max_update_id(upd), Some(11));
    }

    #[test]
    fn formats_sizes_and_kind_tags() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(kind_tag_for_name("photo.WEBP"), "IMG");
        assert_eq!(kind_tag_for_name("backup.tar.gz"), "ZIP");
        assert_eq!(kind_tag_for_name("movie.mkv"), "VID");
    }
}
