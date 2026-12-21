use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use super::file_index::FileIndex;
use crate::core::platform::{self, TaskbarApp};

pub const SPOTLIGHT_WIDTH: f32 = 640.0;
pub const SPOTLIGHT_HEIGHT: f32 = 460.0;

#[derive(Debug, Clone)]
pub enum SpotlightAction {
    FocusWindow(isize),
    LaunchShortcut(String),
    LaunchAppId(String),
    LaunchCommand(String),
    OpenFile(String),
    WebSearch(String),
    CalcResult,
}

#[derive(Debug, Clone)]
pub struct SpotlightItem {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub kind: i32, // 0=Live, 1=App, 2=Sys, 3=Calc, 4=Web, 5=File, 6=Folder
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
            format!("Indexing ({count} files)...")
        } else if last_search_ms > 0.0 {
            format!("{count} files · {:.2} ms", last_search_ms)
        } else {
            format!("{count} files indexed")
        }
    }

    pub fn search(
        &self,
        raw_query: &str,
        live_windows: &[TaskbarApp],
    ) -> (Vec<SpotlightItem>, f32) {
        let query = raw_query.trim();
        let mut results: Vec<SpotlightItem> = Vec::with_capacity(8);
        let mut file_search_ms = 0.0_f32;

        // 1. Instant Calculator
        if !query.is_empty() {
            if let Some(val) = evaluate_math_expr(query) {
                let formatted = format_number(val);
                results.push(SpotlightItem {
                    title: format!("= {formatted}"),
                    subtitle: format!("Calculator · {query}"),
                    badge: "CALC".into(),
                    kind: 3,
                    reveal_path: None,
                    action: SpotlightAction::CalcResult,
                });
            }
        }

        let q_lower = query.to_lowercase();

        // 2. Live Running Windows (max 3 when searching so files have plenty of room)
        let max_live = if q_lower.is_empty() { 4 } else { 2 };
        let mut live_added = 0;
        for win in live_windows {
            if live_added >= max_live || results.len() >= 8 {
                break;
            }
            let app_l = win.app_name.to_lowercase();
            let title_l = win.title.to_lowercase();
            if q_lower.is_empty() || app_l.contains(&q_lower) || title_l.contains(&q_lower) {
                results.push(SpotlightItem {
                    title: win.app_name.clone(),
                    subtitle: win.title.clone(),
                    badge: if win.is_focused {
                        "ACTIVE".into()
                    } else {
                        "LIVE".into()
                    },
                    kind: 0,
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

        // 3. Installed Start Menu, Desktop & Microsoft Store / MSIX Apps (max 4)
        if !q_lower.is_empty() {
            let q_compact: String = q_lower.chars().filter(|c| !c.is_whitespace()).collect();
            let q_tokens: Vec<&str> = q_lower.split_whitespace().collect();
            if let Ok(apps) = self.installed_apps.lock() {
                let mut exact_hits = Vec::new();
                let mut prefix_hits = Vec::new();
                let mut sub_hits = Vec::new();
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
                let mut app_added = 0;
                for app in exact_hits
                    .into_iter()
                    .chain(prefix_hits)
                    .chain(sub_hits)
                {
                    if app_added >= 4 || results.len() >= 7 {
                        break;
                    }
                    let dup = results
                        .iter()
                        .any(|r| r.title.eq_ignore_ascii_case(&app.name));
                    if !dup {
                        let (subtitle, reveal_path, action) = match &app.target {
                            AppLaunchTarget::Shortcut(p) => (
                                p.clone(),
                                Some(p.clone()),
                                SpotlightAction::LaunchShortcut(p.clone()),
                            ),
                            AppLaunchTarget::AppId(id) => (
                                "Windows App".to_string(),
                                None,
                                SpotlightAction::LaunchAppId(id.clone()),
                            ),
                        };
                        results.push(SpotlightItem {
                            title: app.name.clone(),
                            subtitle,
                            badge: "APP".into(),
                            kind: 1,
                            reveal_path,
                            action,
                        });
                        app_added += 1;
                    }
                }
            }
        }

        // 4. Everything-style Instant File & Folder Search!
        if q_lower.len() >= 2 {
            let room = 7usize.saturating_sub(results.len()).max(3);
            let (file_hits, ms) = self.file_index.search(query, room);
            file_search_ms = ms;
            for hit in file_hits {
                if results.len() >= 7 {
                    break;
                }
                results.push(SpotlightItem {
                    title: hit.name,
                    subtitle: hit.full_path.clone(),
                    badge: if hit.is_dir { "DIR".into() } else { "FILE".into() },
                    kind: if hit.is_dir { 6 } else { 5 },
                    reveal_path: Some(hit.full_path.clone()),
                    action: SpotlightAction::OpenFile(hit.full_path),
                });
            }
        }

        // 5. Quick System Commands (fill remaining slots)
        let sys_cmds = [
            ("Windows Settings", "Open system settings", "ms-settings:"),
            ("Task Manager", "Monitor CPU, RAM & processes", "taskmgr"),
            ("File Explorer", "Browse local files & folders", "explorer"),
            ("PowerShell", "Open Windows PowerShell terminal", "powershell"),
            ("Command Prompt", "Open classic cmd terminal", "cmd"),
            ("Calculator", "Open Windows Calculator", "calc"),
            ("Notepad", "Open Windows Notepad", "notepad"),
            ("Control Panel", "Open classic Control Panel", "control"),
        ];
        for (name, desc, cmd) in sys_cmds {
            if results.len() >= 7 {
                break;
            }
            let name_l = name.to_lowercase();
            if q_lower.is_empty() || name_l.contains(&q_lower) || cmd.contains(&q_lower) {
                results.push(SpotlightItem {
                    title: name.into(),
                    subtitle: desc.into(),
                    badge: "SYS".into(),
                    kind: 2,
                    reveal_path: None,
                    action: SpotlightAction::LaunchCommand(cmd.into()),
                });
            }
        }

        // 6. Web Search fallback
        if !query.is_empty() {
            results.push(SpotlightItem {
                title: format!("Search Google for \"{query}\""),
                subtitle: "Open in default web browser".into(),
                badge: "WEB".into(),
                kind: 4,
                reveal_path: None,
                action: SpotlightAction::WebSearch(query.to_string()),
            });
        }

        results.truncate(8);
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
            SpotlightAction::CalcResult => {}
        }
    }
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
    let bytes: Vec<u8> = input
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
        assert_eq!(evaluate_math_expr("(150 + 50) / 4"), Some(50.0));
        assert_eq!(evaluate_math_expr("10 - 3 * 2"), Some(4.0));
        assert_eq!(evaluate_math_expr("chrome"), None);
        assert_eq!(evaluate_math_expr("2026"), None);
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
