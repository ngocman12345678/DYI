# 09. Blueprint Mã nguồn, Mẫu Khởi tạo & Bản đồ Di cư (Source Code Blueprint)

> Tài liệu này trả lời trực tiếp phần **`mã nguồn`** để lập trình viên và AI Agent có thể **bắt tay viết code ngay** theo đúng chuẩn kiến trúc trong [03-architecture-and-source-layout.md](./03-architecture-and-source-layout.md) và [04-rules-and-governance.md](./04-rules-and-governance.md). Toàn bộ số liệu về WinRust bên dưới được đo trực tiếp từ workspace `/Users/mn20/Projects/WinRust`.

---

## 1. Kiểm kê Mã nguồn Hiện tại của WinRust & Bản đồ Điểm nóng `unsafe`

### 1.1. Phân bố thực tế của 7,507 token `unsafe` (đo trên 1,619 file `.rs`)

| Khu vực trong WinRust | Số `unsafe` | Tỉ lệ | Vai trò hiện tại | Hướng di cư sang hệ thống mới |
|---|---:|---:|---|---|
| `plugins/topbar` | **2,527** | **33.7%** | Taskbar, flyouts, snip/rec, hooks, DWM | Rút Win32/DWM/Audio/Hook về `crates/platform-win`; giữ `apps/topbar` mỏng |
| `plugins/rust-explorer` | **1,905** | **25.4%** | File manager, desktop, Shell COM, MTP | Rút `sh/*` (COM/MTP/Drop/Menu) về `platform-win::shell`; rút `zipx`/`jobs`/`thumbq`/`batch_rename` về `core-domain`/`formats` |
| `common` | **701** | **9.3%** | `reg`, `svc`, `proc`, `mft`, `user_fs`, `dwrite`, `bt`, `launch` | Đóng vai trò hạt nhân đầu tiên để tách thành `crates/platform-win` (FFI) và `crates/core-domain` (pure) |
| `plugins/rust-settings` | **628** | **8.4%** | Display, WLAN, BT, Core Audio, WU, NightLight | Rút Win32/WMI/WLAN/COM wrappers về `platform-win::sys` |
| `plugins/wintools` | **546** | **7.3%** | Notepad, Calc, Regedit, EventViewer, DevMgr | Gom Win32 control & reg/event wrappers về `platform-win` + `ui-kit` |
| `plugins/rtaskmgr-win32` | **309** | **4.1%** | Process/GPU/NPU/ETW/EventLog/EcoQoS | Rút `EvtQuery`, PDH/DXGI/Job/Priority wrappers về `platform-win::diag` |
| `plugins/rust-search` | **255** | **3.4%** | `rs.exe` (MFT/USN/pipe) + `rs-launcher` | Nâng cấp thành `services/indexd` (`panic = "unwind"`) + `apps/launcher` |
| `plugins/view-bar-spotify` | **173** | **2.3%** | Media widget (`widget.rs` 733L, `scene.rs` 708L) | Cắt 2 file grandfathered > 500 dòng; rút Win32 windowing vào `ui-kit` |
| `src/` (Installer) | **158** | **2.1%** | `plugin-launcher` UI, CLI, `install/*`, `update/*` | Tách `journal/ops.rs`, `selection.rs`, `manifest.rs`, `swap` vào `core-domain`; tách Win32/SID/TaskScheduler vào `platform-win` |
| Các plugin còn lại (`photoview`, `rusty-lyrics`, `rs-shell`, `rust-shortcuts`, `rs-wallpaper`, `wiztree`, `ReShell`, `purge`, `rs-du`, `vendor/rust-glass`, `oxid-settings`) | **305** | **4.1%** | Tiện ích vệ tinh & renderer kính | Rút FFI lặp lại về `platform-win`; giữ `vendor/rust-glass` (chỉ 3 `unsafe`) độc lập |
| **Tổng cộng** | **7,507** | **100%** | **90.7% nằm ngoài `common/`** | Mục tiêu: **0 `unsafe`** ở `core-domain`, `ipc-proto`, `formats`, `ui-kit::layout`; gom FFI về `platform-win` |

> **Nhận xét quan trọng từ dữ liệu đo thực tế:** `plugins/topbar` (2,527 — 33.7%) và `plugins/rust-explorer` (1,905 — 25.4%) cộng lại chiếm tới **59.1%** tổng `unsafe` toàn repo. Hai crate này là mục tiêu ưu tiên số 1 khi chạy Strangler Fig.

### 1.2. Bản đồ Ánh xạ Chi tiết (WinRust → Kiến trúc Đích)

| Mã nguồn hiện có trong WinRust | Đích trong Hệ thống mới | Ràng buộc `unsafe` | Ghi chú Di cư |
|---|---|---|---|
| `common/src/{journal,scrollbar,window_list,bar_displays,numbers,utf16,shortcuts/*}.rs` | `crates/core-domain` | `#![forbid(unsafe_code)]` | Không phụ thuộc Windows -> test & fuzz chạy cả trên Linux CI |
| `common/src/mft_runs.rs`, `src/install/journal/ops.rs`, `plugins/rust-explorer/src/{batch_rename/plan,thumbq,exact}.rs` | `crates/core-domain` | `#![forbid(unsafe_code)]` | Tách dữ liệu/kế hoạch khỏi I/O thực thi |
| `plugins/rust-explorer/src/zipx/*`, `common/src/extract.rs` | `crates/formats` | `#![forbid(unsafe_code)]` | Thêm giới hạn chống zip bomb, bổ sung 7z/tar/zstd + fuzz targets |
| `common/src/search/*`, `plugins/rust-search/src/{search,watch}.rs` (phần giao thức) | `crates/ipc-proto` | `#![forbid(unsafe_code)]` | Thay chuỗi `\u{2}` bằng frame nhị phân có Magic + Version + Max 4 MiB |
| `common/src/{reg,svc,proc,mft,user_fs,msg,dpi,frames,launch/*,bt/*,storage/*,shell_block/*,vulkan}.rs` | `crates/platform-win` | **Có `unsafe` + `// SAFETY:`** | Bọc RAII handle, re-export tạm qua `common/` để không vỡ plugin đang chạy |
| `common/src/{style/*,dwrite/*,dialog/*}` | `crates/ui-kit` | Pure ở `theme`/`layout`; FFI qua `platform-win` | Thống nhất semantic tokens (15 styles hiện có -> token gọn, không phình 5,875 files) |
| `plugins/rust-search` (`rs.exe`) | `services/indexd` | `panic = "unwind"` (workspace `exclude`) | Giữ slot 10 bytes + `IoPriorityHintVeryLow`; nâng cấp IPC chuẩn hóa |
| `plugins/rust-explorer/src/preview.rs` + video/PDF/Office preview mới | `workers/preview-host` & `workers/video-host` | Chạy dưới Job Object (RAM ≤ 256 MiB) | Crash hoặc OOM ở worker không bao giờ kéo sập `<brand>-explorer.exe` |
| `scripts/{check-adr-lines.py,check.ps1,shot-all.ps1,bench.ps1,check-zh-*.py}` | `tools/xtask` + `tests/source_checks` | `#![forbid(unsafe_code)]` | Hợp nhất thành 1 CLI Rust (`cargo xtask ...`), có self-test |

---

## 2. Mẫu Cấu hình Gốc (Workspace `Cargo.toml` & `deny.toml`)

### 2.1. Root `Cargo.toml` (Rust 1.95+, Edition 2024)

```toml
[workspace]
resolver = "3"
members = [
    "crates/core-domain",
    "crates/ipc-proto",
    "crates/formats",
    "crates/vfs",
    "crates/platform-win",
    "crates/ui-kit",
    "workers/preview-host",
    "workers/video-host",
    "apps/installer",
    "apps/explorer",
    "apps/topbar",
    "apps/settings",
    "apps/taskmgr",
    "apps/launcher",
    "tools/xtask",
    "tools/sign",
    "tests/source_checks",
    "tests/integration",
    "tests/e2e",
]
# Tách riêng các project cần panic = "unwind" hoặc độc lập như WinRust hiện tại:
exclude = ["services/indexd", "vendor/rust-glass", "fuzz"]

[workspace.package]
edition = "2024"
rust-version = "1.95"
license = "MIT OR Apache-2.0"

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
# Giữ kỷ luật chặt cho code mới; không allow bừa bãi toàn cục các lint an toàn bộ nhớ.
undocumented_unsafe_blocks = "deny"

[profile.release]
opt-level = "s"
lto = "thin"
panic = "abort"
strip = true

# Hot paths ưu tiên tốc độ hơn kích thước (kế thừa pattern của rs-du trong WinRust)
[profile.release.package.formats]
opt-level = 3
[profile.release.package.core-domain]
opt-level = 3
```

> **Lưu ý đặc thù cho `apps/installer/Cargo.toml`:** Vì binary installer nhúng manifest yêu cầu Administrator (`requireAdministrator`), `[[bin]]` PHẢI đặt `test = false` giống root `Cargo.toml` của WinRust, còn các module logic thuần đăng ký bằng `[[test]]` riêng (chỉ phụ thuộc `core-domain`/`std`) để chạy được từ shell thường không cần UAC.

### 2.2. `deny.toml` (Khóa bản quyền Clean-Room — Chặn tuyệt đối GPL/AGPL)

```toml
[graph]
targets = [
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu", # Dùng để chạy test & cargo-fuzz cho pure crates
]

[licenses]
version = 2
confidence-threshold = 0.8
allow = [
    "MIT",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Unicode-3.0",
    "Zlib",
]
# Mọi crate GPL / LGPL / AGPL / MPL không nằm trong allowlist sẽ bị CI chặn cứng.

[advisories]
version = 2
yanked = "deny"
ignore = []

[bans]
multiple-versions = "warn"
wildcards = "deny"
# Chặn vô tình kéo UI stack nặng hoặc WebView vào workspace
deny = [
    { name = "gpui", reason = "ADR: Giữ Native Win32/DirectWrite + rust-glass, không kéo GPUI (~950 crates)" },
    { name = "webview2-com", reason = "Non-Goal: Không nhúng WebView2/Electron vào cửa sổ lõi" },
]
```

---

## 3. Mẫu Mã nguồn Cốt lõi (Reference Starter Blueprints)

### 3.1. `crates/platform-win/src/handle.rs` — Mẫu RAII bọc Win32 Handle + `// SAFETY:`

```rust
use std::num::NonZeroIsize;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};

/// RAII wrapper duy nhất cho Win32 kernel `HANDLE`.
/// Không bao giờ rò rỉ raw `HANDLE` ra ngoài `platform-win` nếu không qua `as_raw()`.
#[derive(Debug)]
pub struct OwnedHandle(NonZeroIsize);

impl OwnedHandle {
    /// # Safety
    /// `raw` phải là một Win32 handle hợp lệ do caller sở hữu độc quyền và chưa bị đóng.
    pub unsafe fn from_raw(raw: HANDLE) -> Option<Self> {
        let addr = raw as isize;
        if addr == 0 || raw == INVALID_HANDLE_VALUE {
            return None;
        }
        NonZeroIsize::new(addr).map(Self)
    }

    pub fn as_raw(&self) -> HANDLE {
        self.0.get() as HANDLE
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` được kiểm chứng khác null và khác INVALID_HANDLE_VALUE lúc khởi tạo,
        // đồng thời `OwnedHandle` nắm quyền sở hữu duy nhất nên `CloseHandle` chỉ gọi đúng 1 lần.
        unsafe {
            CloseHandle(self.as_raw());
        }
    }
}
```

### 3.2. `crates/ipc-proto/src/frame.rs` — Giao thức IPC Có Giới hạn (0% `unsafe`, Cross-OS Fuzzable)

```rust
#![forbid(unsafe_code)]

pub const MAGIC: [u8; 4] = *b"WRPC";
pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024; // 4 MiB hard cap
pub const HEADER_LEN: usize = 12; // 4B magic + 2B ver + 2B flags + 4B len

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    Truncated,
    BadMagic([u8; 4]),
    UnsupportedVersion(u16),
    PayloadTooLarge(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame<'a> {
    pub version: u16,
    pub flags: u16,
    pub payload: &'a [u8],
}

pub fn encode_frame(flags: u16, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(FrameError::PayloadTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn decode_frame(buf: &[u8]) -> Result<(Frame<'_>, usize), FrameError> {
    if buf.len() < HEADER_LEN {
        return Err(FrameError::Truncated);
    }
    let magic = [buf[0], buf[1], buf[2], buf[3]];
    if magic != MAGIC {
        return Err(FrameError::BadMagic(magic));
    }
    let version = u16::from_le_bytes([buf[4], buf[5]]);
    if version != PROTOCOL_VERSION {
        return Err(FrameError::UnsupportedVersion(version));
    }
    let flags = u16::from_le_bytes([buf[6], buf[7]]);
    let len = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    if len > MAX_PAYLOAD_BYTES {
        return Err(FrameError::PayloadTooLarge(len));
    }
    let total = HEADER_LEN.checked_add(len).ok_or(FrameError::PayloadTooLarge(len))?;
    if buf.len() < total {
        return Err(FrameError::Truncated);
    }
    Ok((Frame { version, flags, payload: &buf[HEADER_LEN..total] }, total))
}
```

### 3.3. `fuzz/fuzz_targets/ipc_frame.rs` + Regression Replay chạy được trên Windows MSVC

```rust
// --- File 1: fuzz/fuzz_targets/ipc_frame.rs (Chạy trên Linux CI: cargo +nightly fuzz run ipc_frame) ---
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((frame, consumed)) = ipc_proto::frame::decode_frame(data) {
        assert!(consumed <= data.len());
        let reencoded = ipc_proto::frame::encode_frame(frame.flags, frame.payload)
            .expect("decoded frame must satisfy MAX_PAYLOAD_BYTES");
        assert_eq!(&reencoded[..], &data[..consumed]);
    }
});

// --- File 2: crates/ipc-proto/tests/fuzz_corpus_replay.rs (Chạy trực tiếp trên Windows stable!) ---
// Đảm bảo mọi file reproducer trong fuzz/corpus/ipc_frame/ luôn được kiểm lại trên Windows PR CI.
#[test]
fn replay_ipc_frame_corpus_without_panic() {
    let corpus_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/ipc_frame");
    if !corpus_dir.exists() {
        return;
    }
    for entry in std::fs::read_dir(corpus_dir).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let _ = ipc_proto::frame::decode_frame(&bytes);
    }
}
```

### 3.4. `tests/source_checks/src/lib.rs` — Khung Khởi tạo Tự động hóa 11 Luật Kiến trúc (Học ý tưởng từ Arke)

> Mẫu khởi tạo dưới đây hiện thực trước các kiểm tra cốt lõi (Luật 2, 3, 10, 11 trong [06-testing-and-e2e-strategy.md](./06-testing-and-e2e-strategy.md)); các luật còn lại (ADR-0001, `user_fs`, i18n parity, shortcuts, `cargo-deny`) được bổ sung theo cùng cấu trúc test trong Phase 0–1.

```rust
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

const FORBIDDEN_SYSTEM_BIN_NAMES: &[&str] = &[
    "explorer.exe",
    "taskmgr.exe",
    "searchhost.exe",
    "svchost.exe",
    "cmd.exe",
    "powershell.exe",
];

const ZERO_UNSAFE_CRATES: &[&str] = &[
    "crates/core-domain",
    "crates/ipc-proto",
    "crates/formats",
];

#[test]
fn pure_crates_must_forbid_unsafe() {
    let root = repo_root();
    for rel in ZERO_UNSAFE_CRATES {
        let lib_rs = root.join(rel).join("src/lib.rs");
        let text = std::fs::read_to_string(&lib_rs)
            .unwrap_or_else(|_| panic!("missing {}", lib_rs.display()));
        assert!(
            text.contains("#![forbid(unsafe_code)]"),
            "{} MUST declare `#![forbid(unsafe_code)]`",
            lib_rs.display()
        );
    }
}

#[test]
fn no_forbidden_win32_antipatterns_or_agpl_headers() {
    let root = repo_root();
    for path in collect_rs_files(&root) {
        let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        if rel.starts_with("tests/source_checks/") || rel.starts_with("vendor/") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("AGPL-3.0") && !text.contains("GNU Affero General Public License"),
            "License violation: AGPL marker found in {rel}"
        );
        if !rel.starts_with("crates/platform-win/") {
            assert!(
                !text.lines().any(|line| line.contains("GetMessageW(") && line.contains("> 0")),
                "Rule 7 violation in {rel}: use platform_win::window::msg::next()"
            );
            assert!(
                !text.contains("std::env::args("),
                "Rule 7 violation in {rel}: use platform_win::launch::args()"
            );
        }
    }
}

#[test]
fn payload_never_collides_with_windows_system_binaries() {
    let payload = std::fs::read_to_string(repo_root().join("payload.txt")).unwrap();
    for line in payload.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        for side in line.split('=') {
            let exe = side
                .trim()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            assert!(
                !FORBIDDEN_SYSTEM_BIN_NAMES.contains(&exe.as_str()),
                "Fatal Windows collision: payload.txt must NEVER reference system binary `{exe}` (line: `{line}`)"
            );
        }
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn collect_rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        for entry in std::fs::read_dir(&cur).into_iter().flatten().flatten() {
            let p = entry.path();
            let name = entry.file_name();
            if p.is_dir() {
                if !matches!(name.to_str(), Some("target" | ".git" | "node_modules")) {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    out
}
```

### 3.5. `tools/xtask/src/main.rs` — Cổng Lệnh Dev & CI Thống nhất

```rust
#![forbid(unsafe_code)]

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let sub = args.next().and_then(|s| s.into_string().ok()).unwrap_or_default();
    let res = match sub.as_str() {
        "check-fast" => run_check_fast(),
        "check" => run_check_full(),
        "adr" => run_cmd("python", &["-X", "utf8", "scripts/check-adr-lines.py", "--base", "origin/main"]),
        "source-checks" => run_cmd("cargo", &["test", "-p", "source-checks"]),
        "fuzz-corpus" => run_cmd("cargo", &["test", "--workspace", "--test", "fuzz_corpus_replay"]),
        "check-deps" => run_cmd("cargo", &["deny", "check", "licenses", "advisories", "bans"]),
        _ => {
            eprintln!("Usage: cargo xtask <check-fast|check|adr|source-checks|fuzz-corpus|check-deps>");
            return ExitCode::from(2);
        }
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_check_fast() -> Result<(), String> {
    run_cmd("cargo", &["test", "-p", "core-domain", "-p", "ipc-proto", "-p", "formats", "-p", "source-checks"])?;
    run_cmd("python", &["-X", "utf8", "scripts/check-adr-lines.py", "--base", "origin/main"])
}

fn run_check_full() -> Result<(), String> {
    run_check_fast()?;
    run_cmd("cargo", &["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])?;
    run_cmd("cargo", &["test", "--workspace"])?;
    run_cmd("cargo", &["test", "--manifest-path", "services/indexd/Cargo.toml"])?;
    run_cmd("cargo", &["deny", "check", "licenses", "advisories", "bans"])
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(bin).args(args).status().map_err(|e| format!("{bin}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{bin} exited with {status}")) }
}
```

### 3.6. `tests/e2e/src/state_diff.rs` — Cơ chế Chụp & So sánh Trạng thái Hệ thống VM (Clean Diff == 0)

```rust
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemStateSnapshot {
    pub registry_values: BTreeMap<String, Option<String>>, // Key\Value -> dữ liệu gốc (None nếu chưa tồn tại)
    pub services: BTreeMap<String, (u32, String)>,         // ServiceName -> (StartType, Running/Stopped)
    pub scheduled_tasks: BTreeSet<String>,                 // Danh sách task thuộc ứng dụng
    pub managed_paths: BTreeSet<String>,                   // File/folder trong ProgramFiles & Start Menu
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct StateDiff {
    pub drifted_registry: Vec<String>,
    pub drifted_services: Vec<String>,
    pub leftover_tasks: Vec<String>,
    pub missing_tasks: Vec<String>,
    pub leftover_paths: Vec<String>,
    pub missing_paths: Vec<String>,
}

impl StateDiff {
    pub fn is_clean(&self) -> bool {
        self.drifted_registry.is_empty()
            && self.drifted_services.is_empty()
            && self.leftover_tasks.is_empty()
            && self.missing_tasks.is_empty()
            && self.leftover_paths.is_empty()
            && self.missing_paths.is_empty()
    }
}

pub fn diff_snapshots(before: &SystemStateSnapshot, after: &SystemStateSnapshot) -> StateDiff {
    let mut diff = StateDiff::default();
    for key in before.registry_values.keys().chain(after.registry_values.keys()).collect::<BTreeSet<_>>() {
        if before.registry_values.get(key) != after.registry_values.get(key) {
            diff.drifted_registry.push(key.clone());
        }
    }
    for svc in before.services.keys().chain(after.services.keys()).collect::<BTreeSet<_>>() {
        if before.services.get(svc) != after.services.get(svc) {
            diff.drifted_services.push(svc.clone());
        }
    }
    for task in after.scheduled_tasks.difference(&before.scheduled_tasks) {
        diff.leftover_tasks.push(task.clone());
    }
    for task in before.scheduled_tasks.difference(&after.scheduled_tasks) {
        diff.missing_tasks.push(task.clone());
    }
    for path in after.managed_paths.difference(&before.managed_paths) {
        diff.leftover_paths.push(path.clone());
    }
    for path in before.managed_paths.difference(&after.managed_paths) {
        diff.missing_paths.push(path.clone());
    }
    diff
}
```
