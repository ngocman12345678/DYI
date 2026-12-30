# 03. Kiến trúc Hệ thống & Cấu trúc Mã nguồn (Architecture & Source Layout)

---

## 1. Triết lý Kiến trúc (Architectural Pillars)

Hệ thống kết hợp 4 quyết định kiến trúc cốt lõi để đạt đồng thời **nhẹ (WinRust)**, **an toàn bộ nhớ (RustyFiles)** và **bền bỉ/kiểm chứng được (Arke)**:

1. **Đa tiến trình tách biệt theo vai trò (Multi-Process Decoupling):** Kế thừa WinRust — mỗi ứng dụng là 1 binary độc lập với **tên riêng không bao giờ trùng tiến trình hệ thống Windows** (ví dụ `<brand>-explorer.exe`, `<brand>-topbar.exe`, `<brand>-settings.exe`, `<brand>-taskmgr.exe`, `<brand>-indexd.exe`, `<brand>-launcher.exe`, `<brand>-installer.exe`, `<brand>-preview-host.exe`, `<brand>-video-host.exe`). *Lý do bắt buộc:* đặt tên `taskmgr.exe` gây vòng lặp vô hạn với IFEO Debugger; đặt tên `explorer.exe` phá vỡ kiểm tra PID của `Shell_TrayWnd` (`%SystemRoot%\explorer.exe`) và phát hiện phiên đăng nhập trong installer. Một ứng dụng crash không làm sập cả hệ thống.
2. **Cách ly `unsafe` tại ranh giới crate (`platform-win`):** Học theo `rf-win` (RustyFiles) và `crates/platform` (Arke) — **100% lời gọi Win32/COM/WMI/DWM/NTFS FFI** tập trung ở một tầng duy nhất, phơi bày Safe Rust API (RAII handles, typed errors, bounded buffers). Toàn bộ tầng nghiệp vụ phía trên bật `#![forbid(unsafe_code)]`.
3. **Cách ly tiến trình cho Untrusted Workloads (`preview-host` / `video-host`):** Học theo Arke — decode media, PDF, Office, ảnh định dạng lạ và sinh thumbnail chạy trong worker process bị giới hạn RAM/CPU bằng Windows Job Object.
4. **Pure-Core-First & Deep Modules (ADR-0001):** Mọi thuật toán layout, hit-testing, batch rename, copy planning, query parsing, journal ops và state machine nằm ở crate thuần Rust (`core-*`), chạy `cargo test` được không cần cửa sổ Windows, và giữ kích thước file ≤ 300 dòng (hard cap 500 dòng).

---

## 2. Sơ đồ Kiến trúc Phân tầng (6 Layers)

```mermaid
flowchart TB
    subgraph L5["Layer 5 — Automation, Verification & Governance"]
        XTASK["tools/xtask<br/>(build, check, adr, e2e, bench, release)"]
        SC["tests/source_checks<br/>(unsafe boundary, i18n, forbidden APIs)"]
        FUZZ["fuzz/<br/>(archive, mft, ipc, query, formats, rhai)"]
        E2E["tests/e2e/<br/>(VM install/uninstall/rollback, UIA, visual)"]
    end

    subgraph L4["Layer 4 — User-Facing Applications (Apps)"]
        EXP["apps/explorer<br/>(File Manager + Desktop + Recycle Bin)"]
        BAR["apps/topbar + reshell<br/>(Taskbar, Flyouts, Dock, Snip, Watchdog)"]
        SET["apps/settings<br/>(Display, Audio, Net, BT, Apps, Personalize)"]
        TM["apps/taskmgr<br/>(Processes, GPU/NPU, Speed, Startup)"]
        INST["apps/installer<br/>(Transactional Journal + Signed Updater)"]
        TOOLS["apps/launcher & apps/utilities<br/>(Alt+Space, Disk Analyzer, PhotoView, WinTools)"]
    end

    subgraph L3["Layer 3 — Background Services & Sandboxed Workers (IPC)"]
        IDX["services/indexd<br/>(MFT + USN Journal Daemon, unwind)"]
        PREV["workers/preview-host<br/>(PDF, Office, Image, Text, Job Object)"]
        VID["workers/video-host<br/>(Media Decode & Frame Thumbnails)"]
    end

    subgraph L2["Layer 2 — Domain Engines & UI Kit (0% unsafe ở logic thuần)"]
        VFS["crates/vfs<br/>(Local, MTP, SMB, SFTP/WebDAV, Archive VFS)"]
        FMT["crates/formats<br/>(ZIP/7z/TAR, EXIF, Office/Text Extract)"]
        UIKIT["crates/ui-kit<br/>(Theme Tokens, Layout Math, DWrite/Glass Bridge)"]
        IPC["crates/ipc-proto<br/>(Versioned Framed Pipe Protocol + Limits)"]
    end

    subgraph L1["Layer 1 — Safe OS Abstraction (DUY NHẤT CHỨA UNSAFE)"]
        PLAT["crates/platform-win<br/>(RAII Handles, Registry, Services, MFT, Shell COM,<br/>DWM, Elevation/user_fs, Job Object, WinEvent)"]
    end

    subgraph L0["Layer 0 — Pure Core (0% unsafe, Zero OS deps, Linux-fuzzable)"]
        CORE["crates/core-domain<br/>(Journal Model, Query DSL, Copy/Rename Plan,<br/>Shortcuts, i18n, Rules, State Machines)"]
    end

    L4 --> L2
    L4 --> L3
    L4 --> L0
    L3 --> L2
    L3 --> L1
    L2 --> L1
    L2 --> L0
    L1 --> L0
    L5 -. verifies .-> L4
    L5 -. verifies .-> L3
    L5 -. verifies .-> L2
    L5 -. verifies .-> L1
    L5 -. verifies .-> L0
```

---

## 3. Cấu trúc Thư mục Mã nguồn Đề xuất (Workspace Layout)

```text
<repo-root>/
├── Cargo.toml                     # Workspace chính (panic = "abort", opt-level = "s", lints chung)
├── Cargo.lock                     # Bắt buộc commit, kiểm soát <= 550 packages
├── deny.toml                      # Cấu hình cargo-deny (license MIT/Apache-2.0, advisory, bans)
├── rustfmt.toml                   # Chính sách format thống nhất (hoặc hand-formatted như WinRust)
├── payload.txt                    # Danh sách duy nhất các binary được nhúng vào installer
├── AGENTS.md                      # Entry point rule & map cho AI coding agents
│
├── docs/
│   ├── adr/                       # Architecture Decision Records (ADR-0001, ADR-0002...)
│   ├── agents/                    # Hướng dẫn chuyên sâu (gotchas, windows-internals, qa, shortcuts)
│   └── system-blueprint/          # Bộ tài liệu blueprint này
│
├── crates/                        # Thư viện dùng chung trong workspace
│   ├── core-domain/               # [0% unsafe] Pure logic: journal model, query parser, copy/rename plan,
│   │                              #   shortcuts catalog, scrollbar/layout math, i18n macros, rules
│   ├── ipc-proto/                 # [0% unsafe] Framing (length-prefixed + magic + version + max payload),
│   │                              #   request/response codec cho indexd, preview-host, video-host, bar hooks
│   ├── formats/                   # [0% unsafe] Archive (zip/7z/tar/zstd), EXIF, text/code/office/markdown
│   │                              #   parser có giới hạn memory/depth (mọi module đều có fuzz target)
│   ├── vfs/                       # [0% unsafe ở trait/router] Trait VfsProvider + URI parser + cache
│   │                              #   (local, archive, mtp, smb, sftp/webdav adapters)
│   ├── platform-win/              # [DUY NHẤT CHỨA UNSAFE] Safe wrappers cho toàn bộ Win32/COM:
│   │   ├── src/handle.rs          #   RAII OwnedHandle / OwnedHwnd / OwnedHdc / HModule (Drop an toàn)
│   │   ├── src/security.rs        #   trust_env(), as_user(), user_fs, LOAD_LIBRARY_SEARCH_SYSTEM32
│   │   ├── src/reg.rs             #   Typed Registry read/write/snapshot/restore
│   │   ├── src/svc.rs             #   Service Control Manager wrapper + start mode restore
│   │   ├── src/mft/               #   NTFS MFT raw reader + USN journal + ReFS/FAT walk fallback
│   │   ├── src/shell/             #   COM IFileOperation, Context Menu, DragDrop, MTP, ShellTray
│   │   ├── src/window/            #   msg::next (chống GetMessageW > 0), DPI v2, WinEvent, DWM
│   │   ├── src/job_object.rs      #   Sandbox Job Object (RAM/CPU/kill-on-close) cho workers
│   │   └── src/undocumented.rs    #   Cô lập mọi undocumented Win32 API có capability probe + fallback
│   └── ui-kit/                    # [Pure layout + thin render bridge]
│       ├── src/theme/             #   Semantic color/spacing/typography tokens (thay vì 5,875 files)
│       ├── src/layout/            #   Pure geometry, hit-test, virtual list viewport, thumb queue
│       ├── src/dwrite/            #   DirectWrite/Direct2D text & glyph fallback
│       └── src/glass/             #   Bridge tùy chọn sang vendor/rust-glass (có Vulkan crash guard)
│
├── services/                      # Tiến trình dịch vụ nền (workspace `exclude` để giữ panic = "unwind")
│   └── indexd/                    # [Own Cargo.toml: panic = "unwind"] Kế thừa & nâng cấp plugins/rust-search
│       ├── src/daemon/            #   Named pipe server, backpressure, client timeout watchdog
│       ├── src/ntfs/              #   MFT scan (IoPriorityHintVeryLow), USN tailer, incremental snapshot
│       └── src/query/             #   Ranking, folder-scoped search, wildcard, content search cache
│
├── workers/                       # Tiến trình sandbox chịu lỗi (chạy quyền Medium/Low Integrity,
│                                  #   panic = "abort" có chủ đích để crash sạch -> Explorer tự restart)
│   ├── preview-host/              # Render PDF, Office, EXIF/Image, Syntax text -> bitmap/summary qua IPC
│   └── video-host/                # Decode media frame / duration / metadata cách ly khỏi Explorer
│
├── apps/                          # Các ứng dụng người dùng (tên binary <brand>-*.exe, KHÔNG trùng system exe)
│   ├── installer/                 # Kế thừa src/ của WinRust: UI desktop chọn component, CLI, Journal,
│   │                              #   Signed Stable/Dev Updater (`[[bin]] test = false` do admin manifest;
│   │                              #   các module thuần đăng ký `[[test]]` riêng như WinRust hiện tại)
│   ├── explorer/                  # Kế thừa plugins/rust-explorer: File Manager, Quick Look, Desktop, Bin
│   ├── topbar/                    # Kế thừa plugins/topbar + ReShell: Taskbar, Dock, Flyouts, Snip, Watchdog
│   ├── settings/                  # Kế thừa plugins/rust-settings + rs-wallpaper + rust-shortcuts
│   ├── taskmgr/                   # Kế thừa plugins/rtaskmgr-win32: Processes, Speed, Startup, GPU/NPU
│   ├── launcher/                  # Kế thừa rs-launcher: Alt+Space command bar + Sandboxed Rhai Mods Store
│   └── utilities/                 # wiztree (disk treemap), rs-du (cleaner), photoview, wintools, debloat
│
├── vendor/
│   └── rust-glass/                # Renderer hiệu ứng kính tùy chọn (giữ độc lập như WinRust hiện tại)
│
├── mods/                          # Kho Rhai mods được review & ký Ed25519 (index.txt, verified.txt/.sig)
│
├── tools/
│   ├── xtask/                     # CLI trung tâm bằng Rust thay thế tập script rời rạc:
│   │                              #   cargo xtask check | check-fast | adr | source-checks | fuzz-smoke
│   │                              #   cargo xtask build-all | shots | uia-scan | e2e-vm | bench | release
│   └── sign/                      # Kế thừa tools/winrust-sign: Ed25519 manifest & mod signing
│
├── fuzz/                          # Workspace cargo-fuzz độc lập
│   ├── fuzz_targets/
│   │   ├── archive_zip.rs
│   │   ├── archive_7z_tar.rs
│   │   ├── mft_runs.rs
│   │   ├── ipc_frame.rs
│   │   ├── query_dsl.rs
│   │   ├── journal_ops.rs
│   │   ├── preview_formats.rs
│   │   └── rhai_sandbox.rs
│   └── corpus/                    # Seed corpus tối giản được commit để chạy regression trong CI
│
└── tests/
    ├── source_checks/             # Bộ test kiểm toán mã nguồn toàn repo (học từ Arke)
    ├── integration/               # Cross-crate integration tests (IPC roundtrip, journal replay, VFS)
    └── e2e/                       # Harness kiểm thử E2E trên Windows VM + Visual/UIA assertions
        ├── scenarios/             #   install_uninstall, upgrade_swap, watchdog_recovery, explorer_ops...
        ├── vm_driver/             #   Hyper-V / Sandbox / QEMU snapshot controller + system state differ
        └── baselines/             #   Visual & UIA baseline metadata (không commit ảnh rác lớn)
```

---

## 4. Thiết kế Giao tiếp Liên tiến trình (IPC) & Cách ly Lỗi

### 4.1. Giao thức IPC Thống nhất (`crates/ipc-proto`)
Thay vì mỗi cặp tiến trình tự chế chuỗi phân cách thủ công (như `\u{2}folder\u{2}\u{2}text` hiện tại ở `rust-search`), chuẩn hóa một giao thức nhị phân gọn trên Windows Named Pipe:

```text
+------------+------------+------------+----------------+------------------+
| Magic (4B) | Ver (2B)   | Flags (2B) | Length (4B LE) | Payload (<= 4MB) |
+------------+------------+------------+----------------+------------------+
```
- **Chống treo (Watchdog):** Mọi kết nối pipe đều có read/write timeout (ví dụ 2–5 giây); client im lặng bị ngắt để không khóa worker của `indexd`.
- **Phân quyền Pipe ACL:** Pipe của `indexd` (chạy SYSTEM) cấp quyền theo SID của user đăng nhập hiện tại (kế thừa cơ chế đúng của WinRust `src/install/sid.rs`), không mở `Everyone` ghi bừa bãi.
- **Tương thích ngược (Versioning):** Khi giao thức nâng version, client phát hiện `ProtocolMismatch` và fallback an toàn (ví dụ Explorer fallback sang directory walk khi `indexd` chưa nâng cấp).

### 4.2. Cơ chế Cách ly Worker (`<brand>-preview-host.exe` / `<brand>-video-host.exe`)
```text
<brand>-explorer.exe (Medium Integrity)
   │  spawn với Job Object:
   │  - JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
   │  - ProcessMemoryLimit = 256 MiB
   │  - ActiveProcessLimit = 1
   ▼
<brand>-preview-host.exe --pipe <unique-guid>
   │  nhận yêu cầu: PreviewRequest { path, kind, max_px, timeout_ms }
   │  nếu file lỗi -> panic / OOM / timeout -> worker bị kill sạch
   ▼
<brand>-explorer.exe nhận BrokenPipe -> trả fallback Icon + ghi log chẩn đoán -> UI KHÔNG BAO GIỜ CRASH
```

---

## 5. Chiến lược Di cư từ WinRust Hiện tại (Strangler Fig — Không Đập đi Viết lại)

Nếu bạn phát triển trực tiếp từ repo `/Users/mn20/Projects/WinRust` hiện có, **tuyệt đối không tạo nhánh rewrite toàn bộ**. Thực hiện 4 bước chuyển dịch liên tục mà main branch luôn build xanh (xem bảng kiểm kê từng file và mã nguồn khởi tạo chi tiết trong [09-source-code-blueprint.md](./09-source-code-blueprint.md)):

1. **Bước 1 — Dựng khung song song:** Tạo `crates/platform-win`, `crates/core-domain`, `crates/ipc-proto`, `crates/formats`, `tools/xtask`, `tests/source_checks` bên cạnh `common/`, `src/`, `plugins/` hiện tại.
2. **Bước 2 — Hút `unsafe` từ `common/` trước (701 `unsafe`):** Chuyển dần `reg.rs`, `svc.rs`, `proc.rs`, `mft.rs`, `user_fs.rs`, `msg.rs`, `launch/`, `bt/`, `storage/`, `shell_block/` từ `common/` sang `crates/platform-win`, để `common/` re-export lại nhằm giữ tương thích 100% cho 18 plugin đang chạy.
3. **Bước 3 — Xử lý 2 điểm nóng `unsafe` lớn nhất (`topbar` 2,527 [33.7%] & `rust-explorer` 1,905 [25.4%]):** Tách `zipx/`, `jobs/`, `thumbq.rs`, `batch_rename/plan.rs`, `exact.rs` sang `core-domain`/`formats`; rút `sh/*` (COM/MTP/Drop) và tầng Win32/DWM/Hook của `topbar` vào `crates/platform-win`.
4. **Bước 4 — Chuẩn hóa `indexd` và tách `preview-host`:** Nâng cấp `plugins/rust-search` dùng `ipc-proto` (giữ `panic = "unwind"` độc lập ngoài workspace chính); tách `preview.rs` + video/Office/PDF preview khỏi tiến trình `<brand>-explorer.exe` sang `workers/preview-host` & `workers/video-host`.
