# AGENTS.md — DYI Engineering Rules, Skills & Blueprint

Dự án **DYI** (`dyi-lab`: Rust + Slint + Windows APIs) kế thừa bộ quy tắc kỹ thuật, tri thức thực chiến từ **WinRust** và bộ thiết kế tiến hóa từ **WinRust + RustyFiles + Arke** (xem [docs/system-blueprint/README.md](./docs/system-blueprint/README.md)).

## Cấu trúc DYI hiện tại

- `Cargo.toml`, `build.rs`: package `dyi-lab` (Slint standalone software renderer trên Windows, `winit`/`femtovg` ngoài Windows; `windows` 0.58 + `ort` DirectML trên Windows).
- `src/main.rs`: entry point.
- `src/core/`: lõi dùng chung (`config.rs`, `shapes.rs`, `spring.rs`, `platform/`).
- `src/features/`: các module tính năng (`android`, `app_rules`, `autoclick`, `devices`, `dock`, `ffmpeg`, `lan`, `media`, `ocr`, `shazam`, `spotlight`, `sysmon`, `telegram`, `torrent`).
- `ui/`: giao diện Slint (`dyi_lab.slint`, `settings.slint`, `shared/{components,icons,theme}.slint`, `icons/`).
- `assets/`, `pc-dynamic-island.pen`: tài nguyên đồ họa và file thiết kế.
- `docs/adr/`: quyết định kiến trúc ([0001-module-size-and-structure.md](./docs/adr/0001-module-size-and-structure.md)).
- `docs/system-blueprint/`: bộ blueprint đầy đủ (`README.md`, `01`–`09`).
- `.agents/skills/`: **12 skills chuẩn hóa** (8 blueprint skills + 4 skill chắt lọc từ WinRust).

## Định tuyến Skill (Đọc `SKILL.md` liên quan trước khi làm)

| Tình huống công việc | Skill cần kích hoạt |
|---|---|
| Gọi Win32 / COM / WMI / DWM / NTFS / WinRT hoặc bọc `unsafe` | [win-platform-ffi-wrapper](./.agents/skills/win-platform-ffi-wrapper/SKILL.md) |
| Tạo module mới, tách file dài > 300 dòng, xử lý ADR-0001 | [adr-module-slicer](./.agents/skills/adr-module-slicer/SKILL.md) |
| Viết logic thuần, thuật toán, state machine, TDD | [pure-core-tdd](./.agents/skills/pure-core-tdd/SKILL.md) |
| Installer, updater, journal hoàn tác, đổi registry/service/task | [transactional-installer-journal](./.agents/skills/transactional-installer-journal/SKILL.md) |
| Parser dữ liệu ngoài (archive, EXIF, PDF, Office, MFT, IPC, FFmpeg, Rhai) & fuzzing | [untrusted-parser-fuzz](./.agents/skills/untrusted-parser-fuzz/SKILL.md) |
| Kiểm tra giao diện Light/Dark, DPI 100/150/200%, UIA accessibility | [win-ui-visual-uia-qa](./.agents/skills/win-ui-visual-uia-qa/SKILL.md) |
| Viết/chạy E2E trên Windows VM sạch & System State Diff | [e2e-vm-harness-author](./.agents/skills/e2e-vm-harness-author/SKILL.md) |
| Học ý tưởng từ dự án ngoài (đặc biệt AGPL-3.0 như Arke) & license check | [clean-room-adaptation](./.agents/skills/clean-room-adaptation/SKILL.md) |
| Bẫy Win32 thực chiến, MSIX HKCU, bảo mật tiến trình elevated | [winrust-windows-gotchas-and-elevation](./.agents/skills/winrust-windows-gotchas-and-elevation/SKILL.md) |
| Shell internals Win11 24H2/25H2, `UCPD.sys`, hooks, tối ưu NVMe/SSD/HDD | [winrust-shell-internals-and-hdd-io](./.agents/skills/winrust-shell-internals-and-hdd-io/SKILL.md) |
| Phím tắt cấu hình được, `RegisterHotKey`, `WH_KEYBOARD_LL` | [winrust-shortcuts-and-hotkeys](./.agents/skills/winrust-shortcuts-and-hotkeys/SKILL.md) |
| Cấu trúc build (`panic = "abort"` vs `"unwind"`), QA checklist, thêm plugin | [winrust-build-qa-and-plugin-patterns](./.agents/skills/winrust-build-qa-and-plugin-patterns/SKILL.md) |

## 12 Bộ Luật Sắt (tóm tắt — bản đầy đủ: [04-rules-and-governance.md](./docs/system-blueprint/04-rules-and-governance.md))

1. **ADR-0001:** File `.rs` sản xuất hướng tới **≤ 300 dòng**, không vượt **500 dòng** (trừ bảng dữ liệu tĩnh hoặc FFI glue được duyệt); tách tại seam thật vào thư mục con.
2. **Cô lập `unsafe`:** Bật `#![forbid(unsafe_code)]` ở lõi thuần/parser/layout; mọi `unsafe` gom về tầng `platform` kèm comment `// SAFETY:`.
3. **Clean-Room & License:** Cấm tuyệt đối copy code từ AGPL-3.0 / GPL; giữ license permissive (`MIT OR Apache-2.0`).
4. **Pure-Core-First:** Tách thuật toán/state/plan thuần khỏi Win32 và UI (`Slint`/`Direct2D`).
5. **Journal-Before-Mutate:** Ghi giá trị gốc trước mọi thay đổi hệ thống; rollback khi cài mới thất bại; đổi tên `.old` thay vì xóa đè `.exe` đang chạy.
6. **Bảo mật Elevated:** Gọi `trust_env()`, dùng `user_fs`/`as_user` trong user profile (không gọi COM/load DLL trong `user_fs::run`), `LOAD_LIBRARY_SEARCH_SYSTEM32`, `PSModulePath = system_modules()`, `curl.exe -q`.
7. **Bẫy Win32:** Cấm `GetMessageW(..) > 0`, cấm `std::env::args()`, cấm `SetTimer(15/16ms)` cho animation, dọn stdio sau `FreeConsole()`, dùng `\\?\` cho path dài/dị biệt, không hardcode Windows build thay cho capability probe, **cấm đặt tên binary trùng system `.exe`** (`explorer.exe`, `taskmgr.exe`, `searchhost.exe`, `svchost.exe`).
8. **Untrusted Input:** Giới hạn cứng RAM/depth/timeout, cấm `.unwrap()` trên dữ liệu ngoài, Cross-OS fuzzing (`cargo +nightly fuzz` trên Linux CI + corpus replay trên Windows stable), cách ly decode nặng bằng Job Object worker.
9. **`source_checks`:** Mã hóa các quy tắc quan trọng thành test tự động chạy trên CI.
10. **i18n, Shortcuts & UI:** Hỗ trợ đa ngôn ngữ có kiểm tra parity, phím tắt qua registry tập trung, DPI v2, đổi Light/Dark nóng và tương thích UIA.
11. **Ngân sách Dependency:** Kiểm tra trước khi thêm crate mới; tránh kéo framework nặng như GPUI fork (~950 crates) hoặc WebView2.
12. **Verification Honesty:** Gắn nhãn kiểm chứng chính xác theo thang: `[built]` → `[pure-tested]` → `[visual-uia-verified]` → `[e2e-vm-passed]` → `[hardware-verified]`.

## Không bao giờ tự ý chạy nếu người dùng chưa yêu cầu rõ

- Lệnh thay đổi hệ thống live: `install`, `uninstall`, `update`, `rollback`.
- Chạy chương trình ẩn taskbar, chiếm desktop hoặc thay thế Windows Search / Explorer trên máy thật.
- Mọi thao tác bypass UAC hoặc `UCPD.sys`, inject DLL vào `explorer.exe`/`dwm.exe`, hoặc tắt `pagefile.sys`/`SysMain`/`DefragSvc`.

## Bản đồ Tài liệu Blueprint

- [README.md](./docs/system-blueprint/README.md) — Tổng quan, ma trận Adopt / Adapt / Reject.
- [01-goals-and-criteria.md](./docs/system-blueprint/01-goals-and-criteria.md) — Mục tiêu, KPI/SLO, PR & Release DoD.
- [02-risks-and-mitigation.md](./docs/system-blueprint/02-risks-and-mitigation.md) — Đăng ký 10 rủi ro P0–P1 & phương án ứng phó.
- [03-architecture-and-source-layout.md](./docs/system-blueprint/03-architecture-and-source-layout.md) — Kiến trúc 6 tầng, IPC & cấu trúc workspace đích.
- [04-rules-and-governance.md](./docs/system-blueprint/04-rules-and-governance.md) — Chi tiết 12 bộ luật sắt.
- [05-features-blueprint.md](./docs/system-blueprint/05-features-blueprint.md) — Đặc tả chức năng P0–P3 & Non-Goals.
- [06-testing-and-e2e-strategy.md](./docs/system-blueprint/06-testing-and-e2e-strategy.md) — Kim tự tháp kiểm thử 6 tầng & `E2E-01`–`E2E-08`.
- [07-skills-and-agent-playbook.md](./docs/system-blueprint/07-skills-and-agent-playbook.md) — Ma trận năng lực & đặc tả 8 skill nền.
- [08-plan-workflow-and-boost.md](./docs/system-blueprint/08-plan-workflow-and-boost.md) — Lộ trình 6 Phase, quy trình 8 bước & giao thức `/boost`.
- [09-source-code-blueprint.md](./docs/system-blueprint/09-source-code-blueprint.md) — Kiểm kê `unsafe` WinRust, bản đồ di cư & mẫu Rust khởi tạo (Edition 2024).
