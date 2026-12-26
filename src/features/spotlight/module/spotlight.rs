use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use super::file_index::FileIndex;
use crate::core::platform::{self, TaskbarApp};

pub const SPOTLIGHT_WIDTH: f32 = 732.0;
pub const SPOTLIGHT_HEIGHT: f32 = 468.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassQuickCommand {
    OpenTab(i32),
    OpenSettings,
    OpenTorrentManager,
    OpenTelegramCloud,
    LockScreen,
    SleepPc,
}

#[derive(Debug, Clone)]
pub enum SpotlightAction {
    FocusWindow(isize),
    LaunchShortcut(String),
    LaunchAppId(String),
    LaunchCommand(String),
    OpenFile(String),
    WebSearch(String),
    GlassCommand(GlassQuickCommand),
    CalcResult,
}

#[derive(Debug, Clone)]
pub struct SpotlightItem {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub kind: i32,      // 0=Live, 1=App, 2=Sys/Glass, 3=Calc, 4=Web, 5=File, 6=Folder
    pub icon_kind: i32, // 0=app, 1=globe, 2=file-text, 3=folder, 4=film, 5=music, 6=cpu, 7=qr, 8=click, 9=ocr, 10=shazam, 11=torrent, 12=cloud, 13=settings, 14=lock, 15=moon, 16=bolt, 17=window
    pub reveal_path: Option<String>,
    pub action: SpotlightAction,
}

#[derive(Debug, Clone)]
enum AppLaunchTarget {
    Shortcut(String),
    AppId(String),
}

#[derive(Debug, Clone)]
struct InstalledApp {
    name: String,
    name_lower: String,
    name_compact: String,
    target: AppLaunchTarget,
}

pub struct SpotlightEngine {
    installed_apps: Arc<Mutex<Vec<InstalledApp>>>,
    apps_started: Arc<AtomicBool>,
    apps_scanning: Arc<AtomicBool>,
    apps_rev: Arc<AtomicU64>,
    file_index: FileIndex,
}

impl SpotlightEngine {
    pub fn new() -> Self {
        Self {
            installed_apps: Arc::new(Mutex::new(Vec::new())),
            apps_started: Arc::new(AtomicBool::new(false)),
            apps_scanning: Arc::new(AtomicBool::new(false)),
            apps_rev: Arc::new(AtomicU64::new(0)),
            file_index: FileIndex::new_lazy(),
        }
    }

    /// Lazily triggers Start Menu + Microsoft Store (MSIX/UWP) app discovery and file indexing
    /// the first time Spotlight opens. Keeps app startup at 0 MB RAM and 0 disk I/O until used.
    pub fn ensure_initialized(&self) {
        if !self.apps_started.swap(true, Ordering::SeqCst) {
            self.apps_scanning.store(true, Ordering::Relaxed);
            // Instant (<1ms) warm load from local StartApps cache if available
            let cached = load_start_apps_cache();
            if !cached.is_empty() {
                if let Ok(mut guard) = self.installed_apps.lock() {
                    *guard = cached;
                }
                self.apps_rev.fetch_add(1, Ordering::Relaxed);
            }

            let bg = self.installed_apps.clone();
            let rev = self.apps_rev.clone();
            let scanning = self.apps_scanning.clone();
            std::thread::Builder::new()
                .name("dyi-spotlight-apps".into())
                .spawn(move || {
                    // Stage 1 (<15ms): Start Menu + Desktop shortcuts
                    let mut apps = scan_start_menu_apps();
                    if let Ok(mut guard) = bg.lock() {
                        // Keep cached Store apps while merging fresh shortcuts
                        let mut merged = apps.clone();
                        for existing in guard.iter() {
                            if matches!(existing.target, AppLaunchTarget::AppId(_))
                                && !merged.iter().any(|a| a.name_lower == existing.name_lower)
                            {
                                merged.push(existing.clone());
                            }
                        }
                        merged.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
                        *guard = merged;
                    }
                    rev.fetch_add(1, Ordering::Relaxed);

                    // Stage 2 (background): Windows shell:AppsFolder (Microsoft Store / MSIX / UWP like ChatGPT)
                    let store_apps = scan_windows_start_apps();
                    if !store_apps.is_empty() {
                        save_start_apps_cache(&store_apps);
                        for sa in store_apps {
                            if !apps.iter().any(|a| a.name_lower == sa.name_lower) {
                                apps.push(sa);
                            }
                        }
                        apps.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
                        apps.dedup_by(|a, b| a.name_lower == b.name_lower);
                        if let Ok(mut guard) = bg.lock() {
                            *guard = apps;
                        }
                        rev.fetch_add(1, Ordering::Relaxed);
                    }
                    scanning.store(false, Ordering::Relaxed);
                    rev.fetch_add(1, Ordering::Relaxed);
                })
                .ok();
        }
        self.file_index.ensure_started();
    }

    pub fn revision(&self) -> u64 {
        self.apps_rev
            .load(Ordering::Relaxed)
            .wrapping_add(self.file_index.revision())
    }

    pub fn is_indexing(&self) -> bool {
        self.file_index.stats().1 || self.apps_scanning.load(Ordering::Relaxed)
    }

    pub fn index_status_text(&self, last_search_ms: f32) -> String {
        let (count, file_indexing) = self.file_index.stats();
        let apps_scanning = self.apps_scanning.load(Ordering::Relaxed);
        if file_indexing || apps_scanning {
            format!("Đang lập chỉ mục ({count} tệp)...")
        } else if last_search_ms > 0.0 {
            format!("{count} tệp · {:.2} ms", last_search_ms)
        } else {
            format!("{count} tệp đã lập chỉ mục")
        }
    }

    #[cfg(test)]
    pub fn search(
        &self,
        raw_query: &str,
        live_windows: &[TaskbarApp],
    ) -> (Vec<SpotlightItem>, f32) {
        self.search_filtered(raw_query, live_windows, 0)
    }

    /// Filter-aware instant search matching `r3_5s` (`srch_44`):
    /// `filter_mode`: 0=Tất cả, 1=Ứng dụng, 2=Tệp & Thư mục, 3=Lệnh nhanh
    pub fn search_filtered(
        &self,
        raw_query: &str,
        live_windows: &[TaskbarApp],
        filter_mode: i32,
    ) -> (Vec<SpotlightItem>, f32) {
        let query = raw_query.trim();
        let q_lower = query.to_lowercase();
        let max_total: usize = 8;
        let mut results: Vec<SpotlightItem> = Vec::with_capacity(max_total);
        let mut file_search_ms = 0.0_f32;

        let include_apps = filter_mode == 0 || filter_mode == 1;
        let include_files = filter_mode == 0 || filter_mode == 2;
        let include_cmds = filter_mode == 0 || filter_mode == 3;

        // 1. Instant Calculator (All or Quick Commands)
        if include_cmds && !query.is_empty() {
            if let Some(val) = evaluate_math_expr(query) {
                let formatted = format_number(val);
                let display_expr = query.strip_prefix('=').unwrap_or(query).trim();
                results.push(SpotlightItem {
                    title: format!("= {formatted}"),
                    subtitle: format!("Tính nhanh · {display_expr}"),
                    badge: "CALC".into(),
                    kind: 3,
                    icon_kind: 16,
                    reveal_path: None,
                    action: SpotlightAction::CalcResult,
                });
            }
        }

        // 2. Live Running Windows
        if include_apps {
            let max_live = match (filter_mode, q_lower.is_empty()) {
                (1, true) => 5,
                (1, false) => 4,
                (_, true) => 3,
                (_, false) => 2,
            };
            let mut live_added = 0;
            for win in live_windows {
                if live_added >= max_live || results.len() >= max_total {
                    break;
                }
                let app_l = win.app_name.to_lowercase();
                let title_l = win.title.to_lowercase();
                if q_lower.is_empty() || app_l.contains(&q_lower) || title_l.contains(&q_lower) {
                    let subtitle = if !win.title.is_empty()
                        && !win.title.eq_ignore_ascii_case(&win.app_name)
                    {
                        format!("Ứng dụng · Đang mở · {}", win.title)
                    } else {
                        "Ứng dụng · Đang chạy".to_string()
                    };
                    let icon_kind = if is_browser_name(&app_l) { 1 } else { 17 };
                    results.push(SpotlightItem {
                        title: win.app_name.clone(),
                        subtitle,
                        badge: if win.is_focused {
                            "ACTIVE".into()
                        } else {
                            "LIVE".into()
                        },
                        kind: 0,
                        icon_kind,
                        reveal_path: if win.exe_path.is_empty() {
                            None
                        } else {
                            Some(win.exe_path.clone())
                        },
                        action: SpotlightAction::FocusWindow(win.hwnd),
                    });
                    live_added += 1;
                }
            }
        }

        // 3. Installed Start Menu, Desktop & Microsoft Store / MSIX Apps
        if include_apps && (!q_lower.is_empty() || filter_mode == 1) {
            let q_compact: String = q_lower.chars().filter(|c| !c.is_whitespace()).collect();
            let q_tokens: Vec<&str> = q_lower.split_whitespace().collect();
            let max_apps = if filter_mode == 1 { max_total } else { 3 };
            let cap_total = if filter_mode == 1 { max_total } else { 6 };
            if let Ok(apps) = self.installed_apps.lock() {
                let mut exact_hits = Vec::new();
                let mut prefix_hits = Vec::new();
                let mut sub_hits = Vec::new();
                if q_lower.is_empty() {
                    prefix_hits.extend(apps.iter().take(max_total));
                } else {
                    for app in apps.iter() {
                        if app.name_lower == q_lower || app.name_compact == q_compact {
                            exact_hits.push(app);
                        } else if app.name_lower.starts_with(&q_lower)
                            || (!q_compact.is_empty() && app.name_compact.starts_with(&q_compact))
                        {
                            prefix_hits.push(app);
                        } else if app.name_lower.contains(&q_lower)
                            || (!q_compact.is_empty() && app.name_compact.contains(&q_compact))
                            || (q_tokens.len() > 1
                                && q_tokens.iter().all(|t| app.name_lower.contains(t)))
                        {
                            sub_hits.push(app);
                        }
                    }
                }
                let mut app_added = 0;
                for app in exact_hits
                    .into_iter()
                    .chain(prefix_hits)
                    .chain(sub_hits)
                {
                    if app_added >= max_apps || results.len() >= cap_total {
                        break;
                    }
                    let dup = results
                        .iter()
                        .any(|r| r.title.eq_ignore_ascii_case(&app.name));
                    if !dup {
                        let (subtitle, reveal_path, action) = match &app.target {
                            AppLaunchTarget::Shortcut(p) => {
                                let parent = parent_dir_label(p);
                                (
                                    format!("Ứng dụng · {parent}"),
                                    Some(p.clone()),
                                    SpotlightAction::LaunchShortcut(p.clone()),
                                )
                            }
                            AppLaunchTarget::AppId(id) => (
                                "Ứng dụng · Windows Store".to_string(),
                                None,
                                SpotlightAction::LaunchAppId(id.clone()),
                            ),
                        };
                        let icon_kind = if is_browser_name(&app.name_lower) { 1 } else { 0 };
                        results.push(SpotlightItem {
                            title: app.name.clone(),
                            subtitle,
                            badge: "APP".into(),
                            kind: 1,
                            icon_kind,
                            reveal_path,
                            action,
                        });
                        app_added += 1;
                    }
                }
            }
        }

        // 4. Instant File & Folder Search
        if include_files {
            if filter_mode == 2 && q_lower.is_empty() {
                for (name, path) in quick_user_folders() {
                    if results.len() >= max_total {
                        break;
                    }
                    results.push(SpotlightItem {
                        title: name,
                        subtitle: format!("Thư mục · {path}"),
                        badge: "DIR".into(),
                        kind: 6,
                        icon_kind: 3,
                        reveal_path: Some(path.clone()),
                        action: SpotlightAction::OpenFile(path),
                    });
                }
            } else if q_lower.len() >= 2 || (filter_mode == 2 && !q_lower.is_empty()) {
                let room = if filter_mode == 2 {
                    max_total.saturating_sub(results.len())
                } else {
                    6usize.saturating_sub(results.len()).clamp(2, 3)
                };
                let (file_hits, ms) = self.file_index.search(query, room);
                file_search_ms = ms;
                let cap_total = if filter_mode == 2 { max_total } else { 6 };
                for hit in file_hits {
                    if results.len() >= cap_total {
                        break;
                    }
                    let subtitle = format_path_subtitle(&hit.full_path, hit.is_dir);
                    results.push(SpotlightItem {
                        title: hit.name,
                        subtitle,
                        badge: if hit.is_dir { "DIR".into() } else { "FILE".into() },
                        kind: if hit.is_dir { 6 } else { 5 },
                        icon_kind: if hit.is_dir { 3 } else { 2 },
                        reveal_path: Some(hit.full_path.clone()),
                        action: SpotlightAction::OpenFile(hit.full_path),
                    });
                }
            }
        }

        // 5. GlassIsland Quick Commands (matches r3_5s `FFmpeg: Đổi sang MP4` etc.)
        if include_cmds {
            let glass_cmds: &[(&str, &str, &str, i32, GlassQuickCommand)] = &[
                (
                    "FFmpeg: Đổi sang MP4",
                    "Lệnh GlassIsland · Xử lý nhanh video & âm thanh",
                    "ffmpeg mp4 doi sang video nen gif mp3 convert",
                    4,
                    GlassQuickCommand::OpenTab(6),
                ),
                (
                    "Scan & Dịch màn hình (OCR)",
                    "Lệnh GlassIsland · Quét vùng & dịch tức thì",
                    "scan dich ocr man hinh translate chup",
                    9,
                    GlassQuickCommand::OpenTab(3),
                ),
                (
                    "Nhận diện bài hát (Shazam)",
                    "Lệnh GlassIsland · Nghe & tìm tên bài hát đang phát",
                    "shazam nhan dien nhac bai hat audio music",
                    10,
                    GlassQuickCommand::OpenTab(7),
                ),
                (
                    "Gửi File qua LAN (QR)",
                    "Lệnh GlassIsland · Chia sẻ tệp nhanh cùng mạng Wi-Fi",
                    "lan qr gui file share chia se tep",
                    7,
                    GlassQuickCommand::OpenTab(4),
                ),
                (
                    "Auto Click",
                    "Lệnh GlassIsland · Tự động nhấp chuột theo tốc độ CPS",
                    "auto click autoclick cps chuot",
                    8,
                    GlassQuickCommand::OpenTab(2),
                ),
                (
                    "Điều khiển Media",
                    "Lệnh GlassIsland · Phát nhạc, đổi bài & thiết bị âm thanh",
                    "media nhac am thanh play pause spotify",
                    5,
                    GlassQuickCommand::OpenTab(1),
                ),
                (
                    "Giám sát Hệ thống",
                    "Lệnh GlassIsland · CPU, GPU, RAM, ổ đĩa & công suất",
                    "he thong sysmon cpu gpu ram disk hieu nang",
                    6,
                    GlassQuickCommand::OpenTab(0),
                ),
                (
                    "Quản lý Torrent",
                    "Lệnh GlassIsland · Mở cửa sổ tải xuống Torrent",
                    "torrent magnet aria2 tai xuong download",
                    11,
                    GlassQuickCommand::OpenTorrentManager,
                ),
                (
                    "Kho Telegram Cloud (Vault)",
                    "Lệnh GlassIsland · Duyệt & tải tệp lên Telegram",
                    "telegram cloud vault tg kho tep",
                    12,
                    GlassQuickCommand::OpenTelegramCloud,
                ),
                (
                    "Cài đặt GlassIsland",
                    "Lệnh GlassIsland · Giao diện, Thanh Dock & Phím tắt",
                    "cai dat settings glassisland dock theme",
                    13,
                    GlassQuickCommand::OpenSettings,
                ),
                (
                    "Khóa màn hình (Win + L)",
                    "Lệnh hệ thống · Khóa phiên Windows ngay lập tức",
                    "khoa man hinh lock win l bao mat",
                    14,
                    GlassQuickCommand::LockScreen,
                ),
                (
                    "Ngủ (Sleep)",
                    "Lệnh hệ thống · Chuyển máy tính sang chế độ ngủ",
                    "ngu sleep tam nghi power",
                    15,
                    GlassQuickCommand::SleepPc,
                ),
            ];
            let glass_limit = if filter_mode == 3 { max_total } else { 7 };
            for (name, desc, keywords, icon_kind, cmd) in glass_cmds {
                if results.len() >= glass_limit {
                    break;
                }
                let name_l = name.to_lowercase();
                let desc_l = desc.to_lowercase();
                let matched = if q_lower.is_empty() {
                    true
                } else {
                    name_l.contains(&q_lower)
                        || desc_l.contains(&q_lower)
                        || keywords.contains(&q_lower)
                        || q_lower
                            .split_whitespace()
                            .all(|t| name_l.contains(t) || keywords.contains(t))
                };
                if matched {
                    results.push(SpotlightItem {
                        title: (*name).into(),
                        subtitle: (*desc).into(),
                        badge: "LỆNH".into(),
                        kind: 2,
                        icon_kind: *icon_kind,
                        reveal_path: None,
                        action: SpotlightAction::GlassCommand(*cmd),
                    });
                }
            }

            // 6. Quick Windows System Commands (fill remaining slots)
            let sys_cmds = [
                ("Cài đặt Windows", "Hệ thống · Mở Windows Settings", "ms-settings:", 13),
                ("Task Manager", "Hệ thống · Theo dõi CPU, RAM & tiến trình", "taskmgr", 6),
                ("File Explorer", "Hệ thống · Duyệt tệp & thư mục trên máy", "explorer", 3),
                ("PowerShell", "Hệ thống · Mở cửa sổ dòng lệnh PowerShell", "powershell", 16),
                ("Command Prompt", "Hệ thống · Mở dòng lệnh cmd cổ điển", "cmd", 16),
                ("Máy tính (Calculator)", "Hệ thống · Mở ứng dụng Calculator", "calc", 16),
                ("Notepad", "Hệ thống · Mở trình soạn thảo văn bản", "notepad", 2),
                ("Control Panel", "Hệ thống · Bảng điều khiển Windows", "control", 13),
            ];
            let sys_cap = if filter_mode == 3 { max_total } else { 7 };
            for (name, desc, cmd, icon_kind) in sys_cmds {
                if results.len() >= sys_cap {
                    break;
                }
                let name_l = name.to_lowercase();
                let desc_l = desc.to_lowercase();
                if q_lower.is_empty()
                    || name_l.contains(&q_lower)
                    || desc_l.contains(&q_lower)
                    || cmd.contains(&q_lower)
                {
                    results.push(SpotlightItem {
                        title: name.into(),
                        subtitle: desc.into(),
                        badge: "SYS".into(),
                        kind: 2,
                        icon_kind,
                        reveal_path: None,
                        action: SpotlightAction::LaunchCommand(cmd.into()),
                    });
                }
            }
        }

        // 7. Web Search fallback (All or Quick Commands when query non-empty)
        if include_cmds && !query.is_empty() && results.len() < max_total {
            results.push(SpotlightItem {
                title: format!("Tìm Google cho \"{query}\""),
                subtitle: "Tìm kiếm web · Mở bằng trình duyệt mặc định".into(),
                badge: "WEB".into(),
                kind: 4,
                icon_kind: 1,
                reveal_path: None,
                action: SpotlightAction::WebSearch(query.to_string()),
            });
        }

        results.truncate(max_total);
        (results, file_search_ms)
    }

    pub fn execute(action: &SpotlightAction) {
        match action {
            SpotlightAction::FocusWindow(hwnd) => {
                platform::toggle_or_focus_window_native(*hwnd);
            }
            SpotlightAction::LaunchShortcut(path) | SpotlightAction::OpenFile(path) => {
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/C", "start", "", path]);
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);
                let _ = cmd.spawn();
            }
            SpotlightAction::LaunchAppId(app_id) => {
                let target = format!("shell:AppsFolder\\{}", app_id);
                let mut cmd = std::process::Command::new("explorer.exe");
                cmd.arg(target);
                let _ = cmd.spawn();
            }
            SpotlightAction::LaunchCommand(cmd_str) => {
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/C", "start", "", cmd_str]);
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);
                let _ = cmd.spawn();
            }
            SpotlightAction::WebSearch(query) => {
                let encoded = url_encode(query);
                let url = format!("https://www.google.com/search?q={encoded}");
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/C", "start", "", &url]);
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);
                let _ = cmd.spawn();
            }
            SpotlightAction::GlassCommand(GlassQuickCommand::LockScreen) => {
                platform::lock_workstation_native();
            }
            SpotlightAction::GlassCommand(GlassQuickCommand::SleepPc) => {
                platform::sleep_pc_native();
            }
            SpotlightAction::GlassCommand(_) | SpotlightAction::CalcResult => {}
        }
    }
}

fn is_browser_name(lower: &str) -> bool {
    const BROWSERS: &[&str] = &[
        "brave", "chrome", "edge", "firefox", "opera", "vivaldi", "arc", "zen", "coccoc",
        "waterfox", "librewolf", "tor browser",
    ];
    BROWSERS.iter().any(|b| lower.contains(b))
}

fn parent_dir_label(path: &str) -> String {
    Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

fn format_path_subtitle(full_path: &str, is_dir: bool) -> String {
    let parent = parent_dir_label(full_path);
    if is_dir {
        return format!("Thư mục · {parent}");
    }
    let ext = Path::new(full_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let kind_label = match ext.as_str() {
        "html" | "htm" | "pdf" | "doc" | "docx" | "txt" | "md" | "xls" | "xlsx" | "ppt"
        | "pptx" | "csv" | "json" | "xml" | "rtf" => "Tài liệu",
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "wmv" => "Video",
        "mp3" | "wav" | "flac" | "m4a" | "ogg" | "aac" => "Âm thanh",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "ico" => "Hình ảnh",
        "zip" | "rar" | "7z" | "tar" | "gz" => "Tệp nén",
        _ => "Tệp",
    };
    format!("{kind_label} · {parent}")
}

fn quick_user_folders() -> Vec<(String, String)> {
    let Ok(profile) = std::env::var("USERPROFILE") else {
        return Vec::new();
    };
    let candidates = [
        ("Desktop", "Desktop"),
        ("Documents", "Documents"),
        ("Downloads", "Downloads"),
        ("Pictures", "Pictures"),
        ("Videos", "Videos"),
        ("Music", "Music"),
    ];
    candidates
        .into_iter()
        .filter_map(|(label, sub)| {
            let p = PathBuf::from(&profile).join(sub);
            if p.exists() {
                Some((label.to_string(), p.to_string_lossy().to_string()))
            } else {
                None
            }
        })
        .collect()
}

fn make_installed_app(name: String, target: AppLaunchTarget) -> InstalledApp {
    let name_lower = name.to_lowercase();
    let name_compact = name_lower.chars().filter(|c| !c.is_whitespace()).collect();
    InstalledApp {
        name,
        name_lower,
        name_compact,
        target,
    }
}

fn start_apps_cache_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("spotlight_apps_cache.tsv");
    }
    PathBuf::from("spotlight_apps_cache.tsv")
}

fn parse_start_apps_tsv(text: &str) -> Vec<InstalledApp> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, app_id)) = line.split_once('\t') else {
            continue;
        };
        let name = name.trim();
        let app_id = app_id.trim();
        if name.is_empty() || app_id.is_empty() {
            continue;
        }
        let lower = name.to_lowercase();
        if lower.contains("uninstall") || lower.contains("readme") {
            continue;
        }
        out.push(make_installed_app(
            name.to_string(),
            AppLaunchTarget::AppId(app_id.to_string()),
        ));
    }
    out.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
    out.dedup_by(|a, b| a.name_lower == b.name_lower);
    out
}

fn load_start_apps_cache() -> Vec<InstalledApp> {
    let Ok(text) = std::fs::read_to_string(start_apps_cache_path()) else {
        return Vec::new();
    };
    parse_start_apps_tsv(&text)
}

fn save_start_apps_cache(apps: &[InstalledApp]) {
    let mut buf = String::new();
    for app in apps {
        if let AppLaunchTarget::AppId(ref id) = app.target {
            buf.push_str(&app.name.replace(['\t', '\r', '\n'], " "));
            buf.push('\t');
            buf.push_str(&id.replace(['\t', '\r', '\n'], ""));
            buf.push('\n');
        }
    }
    let _ = std::fs::write(start_apps_cache_path(), buf);
}

#[cfg(windows)]
fn scan_windows_start_apps() -> Vec<InstalledApp> {
    let mut cmd = std::process::Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | ForEach-Object { ($_.Name -replace '[\\t\\r\\n]',' ') + [char]9 + $_.AppID }",
    ]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_start_apps_tsv(&text)
}

#[cfg(not(windows))]
fn scan_windows_start_apps() -> Vec<InstalledApp> {
    Vec::new()
}

fn scan_start_menu_apps() -> Vec<InstalledApp> {
    let mut dirs = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Desktop"));
    }
    if let Ok(public) = std::env::var("PUBLIC") {
        dirs.push(PathBuf::from(public).join("Desktop"));
    }

    let mut out = Vec::new();
    for root in dirs {
        walk_lnk_dir(&root, 0, &mut out);
    }
    out.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
    out.dedup_by(|a, b| a.name_lower == b.name_lower);
    out
}

fn walk_lnk_dir(dir: &Path, depth: usize, out: &mut Vec<InstalledApp>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_lnk_dir(&path, depth + 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let lower = stem.to_lowercase();
                    if lower.contains("uninstall")
                        || lower.contains("readme")
                        || lower.contains("help")
                    {
                        continue;
                    }
                    out.push(make_installed_app(
                        stem.to_string(),
                        AppLaunchTarget::Shortcut(path.to_string_lossy().to_string()),
                    ));
                }
            }
        }
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn format_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{:.6}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub fn evaluate_math_expr(input: &str) -> Option<f64> {
    let trimmed = input.trim().strip_prefix('=').unwrap_or(input);
    let bytes: Vec<u8> = trimmed
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() {
        return None;
    }
    let has_op = bytes
        .iter()
        .any(|&b| matches!(b, b'+' | b'-' | b'*' | b'/'));
    if !has_op {
        return None;
    }
    if !bytes
        .iter()
        .all(|&b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'*' | b'/' | b'(' | b')' | b'.'))
    {
        return None;
    }
    let mut pos = 0;
    let val = parse_expr(&bytes, &mut pos)?;
    if pos == bytes.len() && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

fn parse_expr(s: &[u8], pos: &mut usize) -> Option<f64> {
    let mut left = parse_term(s, pos)?;
    while *pos < s.len() {
        match s[*pos] {
            b'+' => {
                *pos += 1;
                left += parse_term(s, pos)?;
            }
            b'-' => {
                *pos += 1;
                left -= parse_term(s, pos)?;
            }
            _ => break,
        }
    }
    Some(left)
}

fn parse_term(s: &[u8], pos: &mut usize) -> Option<f64> {
    let mut left = parse_factor(s, pos)?;
    while *pos < s.len() {
        match s[*pos] {
            b'*' => {
                *pos += 1;
                left *= parse_factor(s, pos)?;
            }
            b'/' => {
                *pos += 1;
                let right = parse_factor(s, pos)?;
                if right.abs() < 1e-12 {
                    return None;
                }
                left /= right;
            }
            _ => break,
        }
    }
    Some(left)
}

fn parse_factor(s: &[u8], pos: &mut usize) -> Option<f64> {
    if *pos >= s.len() {
        return None;
    }
    if s[*pos] == b'-' {
        *pos += 1;
        return Some(-parse_factor(s, pos)?);
    }
    if s[*pos] == b'+' {
        *pos += 1;
        return parse_factor(s, pos);
    }
    if s[*pos] == b'(' {
        *pos += 1;
        let v = parse_expr(s, pos)?;
        if *pos < s.len() && s[*pos] == b')' {
            *pos += 1;
            return Some(v);
        }
        return None;
    }
    let start = *pos;
    while *pos < s.len() && (s[*pos].is_ascii_digit() || s[*pos] == b'.') {
        *pos += 1;
    }
    if start == *pos {
        return None;
    }
    std::str::from_utf8(&s[start..*pos]).ok()?.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_spotlight_math() {
        assert_eq!(evaluate_math_expr("24 * 12"), Some(288.0));
        assert_eq!(evaluate_math_expr("= 25 * 4"), Some(100.0));
        assert_eq!(evaluate_math_expr("(150 + 50) / 4"), Some(50.0));
        assert_eq!(evaluate_math_expr("10 - 3 * 2"), Some(4.0));
        assert_eq!(evaluate_math_expr("chrome"), None);
        assert_eq!(evaluate_math_expr("2026"), None);
    }

    #[test]
    fn search_filtered_matches_glass_commands_and_categories() {
        let engine = SpotlightEngine::new();
        let (cmds, _) = engine.search_filtered("mp4", &[], 3);
        assert!(cmds
            .iter()
            .any(|h| h.title == "FFmpeg: Đổi sang MP4" && h.icon_kind == 4));
        assert!(cmds.iter().all(|h| h.kind == 2 || h.kind == 3 || h.kind == 4));

        assert!(is_browser_name("brave browser"));
        assert!(!is_browser_name("notepad"));
        assert_eq!(
            format_path_subtitle(r"C:\Users\Kiet\Documents\brave_bookmarks_2026.html", false),
            r"Tài liệu · C:\Users\Kiet\Documents"
        );
    }

    #[test]
    fn parses_store_start_apps_and_matches_chatgpt() {
        let tsv = "ChatGPT\tOpenAI.Codex_2p2nqsd0c76g0!App\nUninstall Foo\tFoo!App\nMicrosoft Store\tMicrosoft.WindowsStore_8wekyb3d8bbwe!App\n";
        let apps = parse_start_apps_tsv(tsv);
        assert_eq!(apps.len(), 2);
        let engine = SpotlightEngine::new();
        *engine.installed_apps.lock().unwrap() = apps;

        let (hits, _) = engine.search("chatgpt", &[]);
        assert!(hits.iter().any(|h| h.title == "ChatGPT" && h.badge == "APP"));
        // Also matches spaced query "chat gpt"
        let (hits2, _) = engine.search("chat gpt", &[]);
        assert!(hits2.iter().any(|h| h.title == "ChatGPT" && h.badge == "APP"));
    }
}
