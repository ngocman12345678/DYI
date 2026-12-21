use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use crate::core::platform;

/// Everything-inspired compact in-memory file index with lazy initialization & single string arena.
///
/// Memory optimizations:
/// - **Lazy startup**: 0 bytes RAM & 0 disk I/O until the user opens Spotlight for the first time.
/// - **Contiguous string arena**: all directory & file names live in one flat `String` buffer,
///   with `FileEntry` storing only `(dir_idx, name_off, name_len, is_dir)` (12 bytes/entry,
///   0 per-file heap allocations, no duplicate `name_lower` copy).
/// - **Two-phase publish**: user profile & custom `C:\` folders are published first (~1s),
///   then secondary fixed drives (`D:\..Z:\`) merge in without blocking search.
const MAX_INDEXED_FILES: usize = 400_000;
const MAX_SCAN_DEPTH: usize = 10;
const MAX_SCAN_THREADS: usize = 3;

struct DirNode {
    parent: Option<u32>,
    name_off: u32,
    name_len: u16,
}

struct FileEntry {
    dir_idx: u32,
    name_off: u32,
    name_len: u16,
    is_dir: bool,
}

#[derive(Default)]
struct IndexData {
    arena: String,
    dirs: Vec<DirNode>,
    entries: Vec<FileEntry>,
}

impl IndexData {
    #[inline]
    fn push_str(&mut self, s: &str) -> Option<(u32, u16)> {
        let len = s.len();
        if len > u16::MAX as usize {
            return None;
        }
        let off = u32::try_from(self.arena.len()).ok()?;
        self.arena.push_str(s);
        Some((off, len as u16))
    }

    #[inline]
    fn slice(&self, off: u32, len: u16) -> &str {
        let start = off as usize;
        let end = start + len as usize;
        self.arena.get(start..end).unwrap_or("")
    }

    fn push_dir(&mut self, parent: Option<u32>, name: &str) -> Option<u32> {
        let (name_off, name_len) = self.push_str(name)?;
        let idx = u32::try_from(self.dirs.len()).ok()?;
        self.dirs.push(DirNode {
            parent,
            name_off,
            name_len,
        });
        Some(idx)
    }

    fn push_entry(&mut self, dir_idx: u32, name: &str, is_dir: bool) -> bool {
        let Some((name_off, name_len)) = self.push_str(name) else {
            return false;
        };
        self.entries.push(FileEntry {
            dir_idx,
            name_off,
            name_len,
            is_dir,
        });
        true
    }

    fn shrink_to_fit(&mut self) {
        self.arena.shrink_to_fit();
        self.dirs.shrink_to_fit();
        self.entries.shrink_to_fit();
    }

    fn reconstruct_path(&self, dir_idx: u32, file_name: &str) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(8);
        if !file_name.is_empty() {
            parts.push(file_name);
        }
        let mut cur = Some(dir_idx);
        let mut guard = 0;
        while let Some(idx) = cur {
            if guard > 64 {
                break;
            }
            guard += 1;
            if let Some(node) = self.dirs.get(idx as usize) {
                parts.push(self.slice(node.name_off, node.name_len));
                cur = node.parent;
            } else {
                break;
            }
        }
        parts.reverse();
        let mut out = String::with_capacity(96);
        for (i, p) in parts.iter().enumerate() {
            if i > 0 && !out.ends_with('\\') && !out.ends_with('/') {
                out.push(std::path::MAIN_SEPARATOR);
            }
            out.push_str(p);
        }
        out
    }
}

#[inline]
fn contains_case_insensitive(haystack: &str, needle_lower: &str, needle_is_ascii: bool) -> bool {
    if needle_is_ascii && haystack.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.is_empty() {
            return true;
        }
        if n.len() > h.len() {
            return false;
        }
        let first = n[0];
        let last_start = h.len() - n.len();
        let mut i = 0;
        while i <= last_start {
            if h[i].to_ascii_lowercase() == first {
                let mut matched = true;
                let mut j = 1;
                while j < n.len() {
                    if h[i + j].to_ascii_lowercase() != n[j] {
                        matched = false;
                        break;
                    }
                    j += 1;
                }
                if matched {
                    return true;
                }
            }
            i += 1;
        }
        false
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

#[inline]
fn starts_with_case_insensitive(haystack: &str, needle_lower: &str, needle_is_ascii: bool) -> bool {
    if needle_is_ascii && haystack.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        h[..n.len()]
            .iter()
            .zip(n.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    } else {
        haystack.to_lowercase().starts_with(needle_lower)
    }
}

#[inline]
fn eq_case_insensitive(haystack: &str, needle_lower: &str, needle_is_ascii: bool) -> bool {
    if needle_is_ascii && haystack.is_ascii() {
        haystack.eq_ignore_ascii_case(needle_lower)
    } else {
        haystack.to_lowercase() == needle_lower
    }
}

#[derive(Debug, Clone)]
pub struct FileHit {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
}

pub struct FileIndex {
    data: Arc<RwLock<IndexData>>,
    indexed_count: Arc<AtomicUsize>,
    indexing: Arc<AtomicBool>,
    started: Arc<AtomicBool>,
    rev: Arc<AtomicU64>,
}

impl FileIndex {
    /// Creates an empty lazy index consuming 0 bytes and performing 0 disk I/O at app startup.
    /// Call `ensure_started()` when the user opens Spotlight for the first time.
    pub fn new_lazy() -> Self {
        Self {
            data: Arc::new(RwLock::new(IndexData::default())),
            indexed_count: Arc::new(AtomicUsize::new(0)),
            indexing: Arc::new(AtomicBool::new(false)),
            started: Arc::new(AtomicBool::new(false)),
            rev: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn ensure_started(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.indexing.store(true, Ordering::Relaxed);

        let d = self.data.clone();
        let c = self.indexed_count.clone();
        let f = self.indexing.clone();
        let r = self.rev.clone();

        std::thread::Builder::new()
            .name("dyi-spotlight-index".into())
            .spawn(move || {
                let (fast_roots, drive_roots) = collect_scan_roots();

                // Phase 1: Scan user profile & custom C:\ roots first so personal files appear fast
                let phase1 = build_index_for_roots(fast_roots, &c);
                let p1_count = phase1.entries.len();
                if p1_count > 0 {
                    if let Ok(mut guard) = d.write() {
                        *guard = phase1;
                    }
                    c.store(p1_count, Ordering::Relaxed);
                    r.fetch_add(1, Ordering::Relaxed);
                }

                // Phase 2: Scan secondary fixed drives (D:\..Z:\) and merge into the live index
                if !drive_roots.is_empty() && c.load(Ordering::Relaxed) < MAX_INDEXED_FILES {
                    let phase2 = build_index_for_roots(drive_roots, &c);
                    if !phase2.entries.is_empty() {
                        if let Ok(mut guard) = d.write() {
                            merge_into(&mut guard, phase2);
                            guard.shrink_to_fit();
                            c.store(guard.entries.len(), Ordering::Relaxed);
                        }
                        r.fetch_add(1, Ordering::Relaxed);
                    }
                } else if let Ok(mut guard) = d.write() {
                    guard.shrink_to_fit();
                    c.store(guard.entries.len(), Ordering::Relaxed);
                }

                f.store(false, Ordering::Relaxed);
                r.fetch_add(1, Ordering::Relaxed);
            })
            .ok();
    }

    pub fn revision(&self) -> u64 {
        self.rev.load(Ordering::Relaxed)
    }

    pub fn stats(&self) -> (usize, bool) {
        (
            self.indexed_count.load(Ordering::Relaxed),
            self.indexing.load(Ordering::Relaxed),
        )
    }

    /// Everything-style multi-token search (e.g. "dyi slint" or "icon.svg").
    /// Returns `(hits, elapsed_ms)`.
    pub fn search(&self, query: &str, limit: usize) -> (Vec<FileHit>, f32) {
        let start = Instant::now();
        let q = query.trim();
        if q.len() < 2 {
            return (Vec::new(), 0.0);
        }

        let q_lower = q.to_lowercase();
        let q_is_ascii = q_lower.is_ascii();
        let tokens: Vec<(&str, bool)> = q_lower
            .split_whitespace()
            .map(|t| (t, t.is_ascii()))
            .collect();
        if tokens.is_empty() {
            return (Vec::new(), 0.0);
        }
        let (first_tok, first_ascii) = tokens[0];

        let Ok(guard) = self.data.read() else {
            return (Vec::new(), 0.0);
        };

        // Keep top scored candidate indices (score, entry_idx)
        let mut best: Vec<(i32, usize)> = Vec::with_capacity(limit * 4);
        let mut min_score_in_best = i32::MIN;

        for (idx, entry) in guard.entries.iter().enumerate() {
            let name = guard.slice(entry.name_off, entry.name_len);
            if !contains_case_insensitive(name, first_tok, first_ascii) {
                continue;
            }
            if tokens.len() > 1
                && !tokens[1..]
                    .iter()
                    .all(|(t, ascii)| contains_case_insensitive(name, t, *ascii))
            {
                continue;
            }

            let mut score: i32 = 300;
            if eq_case_insensitive(name, &q_lower, q_is_ascii) {
                score = 1000;
            } else if starts_with_case_insensitive(name, first_tok, first_ascii) {
                score = 760;
            }
            score -= (name.len() as i32).min(120);
            if !entry.is_dir {
                score += 20;
            }

            if best.len() < limit * 3 {
                best.push((score, idx));
                if best.len() == limit * 3 {
                    best.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
                    min_score_in_best = best.last().map(|x| x.0).unwrap_or(i32::MIN);
                }
            } else if score > min_score_in_best {
                best.pop();
                best.push((score, idx));
                best.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
                min_score_in_best = best.last().map(|x| x.0).unwrap_or(i32::MIN);
            }
        }

        best.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        best.truncate(limit);

        let hits = best
            .into_iter()
            .map(|(_, idx)| {
                let e = &guard.entries[idx];
                let name = guard.slice(e.name_off, e.name_len);
                let full_path = guard.reconstruct_path(e.dir_idx, name);
                FileHit {
                    name: name.to_string(),
                    full_path,
                    is_dir: e.is_dir,
                }
            })
            .collect();

        let ms = start.elapsed().as_secs_f32() * 1000.0;
        (hits, ms)
    }
}

fn should_skip_dir_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower.starts_with('.') || lower.starts_with('$') {
        return true;
    }
    matches!(
        lower.as_str(),
        "node_modules"
            | "target"
            | "venv"
            | "__pycache__"
            | "appdata"
            | "windows"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "system volume information"
            | "recovery"
            | "msocache"
            | "perflogs"
            | "dist"
            | "build"
            | "obj"
            | "packages"
            | "windowsapps"
            | "wpsystem"
    )
}

fn push_unique_dir(list: &mut Vec<PathBuf>, p: PathBuf) {
    if p.is_dir() && !list.iter().any(|existing| existing.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
        list.push(p);
    }
}

fn collect_scan_roots() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut fast_roots = Vec::new();
    let mut drive_roots = Vec::new();

    if let Ok(profile) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let base = PathBuf::from(&profile);
        for sub in [
            "Desktop",
            "Downloads",
            "Documents",
            "Projects",
            "Pictures",
            "Videos",
            "Music",
            "OneDrive",
        ] {
            push_unique_dir(&mut fast_roots, base.join(sub));
        }
        // Any other non-hidden/non-system user folders directly under %USERPROFILE%
        if let Ok(entries) = std::fs::read_dir(&base) {
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                if should_skip_dir_name(name_str)
                    || matches!(
                        name_str.to_lowercase().as_str(),
                        "contacts" | "favorites" | "links" | "searches" | "intelgraphicsprofiles"
                    )
                {
                    continue;
                }
                push_unique_dir(&mut fast_roots, entry.path());
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(public) = std::env::var("PUBLIC") {
            let pub_base = PathBuf::from(public);
            push_unique_dir(&mut fast_roots, pub_base.join("Desktop"));
            push_unique_dir(&mut fast_roots, pub_base.join("Documents"));
        }
        if let Ok(entries) = std::fs::read_dir("C:\\") {
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                let lower = name_str.to_lowercase();
                if should_skip_dir_name(name_str)
                    || matches!(
                        lower.as_str(),
                        "users" | "intel" | "amd" | "nvidia" | "drivers" | "inetpub" | "temp" | "onedrivetemp"
                    )
                {
                    continue;
                }
                push_unique_dir(&mut fast_roots, entry.path());
            }
        }

        // Secondary internal fixed drives only (skip USB, mapped network shares, virtual cloud drives)
        for drive in 'D'..='Z' {
            let root = format!("{drive}:\\");
            if platform::is_fixed_drive(&root) {
                let p = PathBuf::from(&root);
                if p.is_dir() {
                    drive_roots.push(p);
                }
            }
        }
    }

    (fast_roots, drive_roots)
}

fn merge_into(target: &mut IndexData, chunk: IndexData) {
    if target.entries.len() >= MAX_INDEXED_FILES || chunk.entries.is_empty() {
        return;
    }
    let remaining = MAX_INDEXED_FILES - target.entries.len();
    let dir_offset = target.dirs.len() as u32;
    let arena_offset = target.arena.len() as u32;
    target.arena.push_str(&chunk.arena);

    for d in chunk.dirs {
        target.dirs.push(DirNode {
            parent: d.parent.map(|p| p + dir_offset),
            name_off: d.name_off + arena_offset,
            name_len: d.name_len,
        });
    }
    for e in chunk.entries.into_iter().take(remaining) {
        target.entries.push(FileEntry {
            dir_idx: e.dir_idx + dir_offset,
            name_off: e.name_off + arena_offset,
            name_len: e.name_len,
            is_dir: e.is_dir,
        });
    }
}

fn build_index_for_roots(roots: Vec<PathBuf>, counter: &AtomicUsize) -> IndexData {
    if roots.is_empty() {
        return IndexData::default();
    }

    // Bounded worker pool (max 3 threads) popping from FRONT so high-priority roots scan first
    let worker_count = roots.len().min(MAX_SCAN_THREADS);
    let queue = Mutex::new(VecDeque::from(roots));
    let mut chunks: Vec<IndexData> = Vec::with_capacity(worker_count);

    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..worker_count)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = IndexData::default();
                    loop {
                        if counter.load(Ordering::Relaxed) >= MAX_INDEXED_FILES {
                            break;
                        }
                        let next_root = queue.lock().ok().and_then(|mut q| q.pop_front());
                        let Some(root) = next_root else {
                            break;
                        };
                        // Also index the root folder itself (e.g. C:\Projects or Desktop)
                        if let (Some(parent), Some(fname)) = (
                            root.parent().and_then(|p| p.to_str()),
                            root.file_name().and_then(|n| n.to_str()),
                        ) {
                            if !parent.is_empty() && !fname.is_empty() {
                                if let Some(p_idx) = local.push_dir(None, parent) {
                                    if local.push_entry(p_idx, fname, true) {
                                        counter.fetch_add(1, Ordering::Relaxed);
                                    }
                                    if let Some(root_idx) = local.push_dir(Some(p_idx), fname) {
                                        scan_dir_recursive(&root, root_idx, 0, &mut local, counter);
                                    }
                                    continue;
                                }
                            }
                        }
                        let root_str = root.to_string_lossy();
                        if let Some(root_idx) = local.push_dir(None, &root_str) {
                            scan_dir_recursive(&root, root_idx, 0, &mut local, counter);
                        }
                    }
                    local
                })
            })
            .collect();

        for h in handles {
            if let Ok(chunk) = h.join() {
                chunks.push(chunk);
            }
        }
    });

    let total_entries = chunks
        .iter()
        .map(|c| c.entries.len())
        .sum::<usize>()
        .min(MAX_INDEXED_FILES);
    let total_dirs: usize = chunks.iter().map(|c| c.dirs.len()).sum();
    let total_arena: usize = chunks.iter().map(|c| c.arena.len()).sum();

    let mut merged = IndexData {
        arena: String::with_capacity(total_arena),
        dirs: Vec::with_capacity(total_dirs),
        entries: Vec::with_capacity(total_entries),
    };

    for chunk in chunks {
        merge_into(&mut merged, chunk);
    }

    merged
}

fn scan_dir_recursive(
    dir: &Path,
    dir_idx: u32,
    depth: usize,
    out: &mut IndexData,
    counter: &AtomicUsize,
) {
    if depth > MAX_SCAN_DEPTH || counter.load(Ordering::Relaxed) >= MAX_INDEXED_FILES {
        return;
    }

    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in read_dir.flatten() {
        if counter.load(Ordering::Relaxed) >= MAX_INDEXED_FILES {
            break;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }

        let name_os = entry.file_name();
        let Some(name_str) = name_os.to_str() else {
            continue;
        };

        let is_dir = ft.is_dir();
        if is_dir && should_skip_dir_name(name_str) {
            continue;
        }

        if !out.push_entry(dir_idx, name_str, is_dir) {
            continue;
        }
        counter.fetch_add(1, Ordering::Relaxed);

        if is_dir && depth < MAX_SCAN_DEPTH {
            if let Some(sub_idx) = out.push_dir(Some(dir_idx), name_str) {
                scan_dir_recursive(&entry.path(), sub_idx, depth + 1, out, counter);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_token_search_and_path_reconstruction() {
        let mut data = IndexData::default();
        let root_idx = data.push_dir(None, "C:\\Projects").unwrap();
        let sub_idx = data.push_dir(Some(root_idx), "GlassIsland").unwrap();
        data.push_entry(sub_idx, "dyi_lab.slint", false);
        data.push_entry(sub_idx, "README.md", false);
        data.push_entry(sub_idx, "Tài Liệu Tiếng Việt.pdf", false);

        let index = FileIndex {
            data: Arc::new(RwLock::new(data)),
            indexed_count: Arc::new(AtomicUsize::new(3)),
            indexing: Arc::new(AtomicBool::new(false)),
            started: Arc::new(AtomicBool::new(true)),
            rev: Arc::new(AtomicU64::new(1)),
        };

        let (hits, _ms) = index.search("dyi slint", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "dyi_lab.slint");
        assert!(hits[0].full_path.ends_with("GlassIsland\\dyi_lab.slint"));

        // Verify Unicode case-insensitive search works without a separate name_lower arena
        let (vn_hits, _) = index.search("tiếng việt", 5);
        assert_eq!(vn_hits.len(), 1);
        assert_eq!(vn_hits[0].name, "Tài Liệu Tiếng Việt.pdf");
    }
}
