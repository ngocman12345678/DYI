# WinRust Evolution Blueprint — Kế thừa tinh hoa WinRust, RustyFiles & Arke

> **Mục đích bộ tài liệu:** Cung cấp bản thiết kế kỹ thuật hoàn chỉnh (Source of Truth) để tiến hóa từ nền tảng **WinRust** hoặc xây dựng một hệ thống **Windows Shell & File Suite** thế hệ mới bằng Rust, kế thừa tối đa điểm mạnh của 3 codebase thực chiến (**WinRust**, **RustyFiles**, **Arke**) mà không lặp lại nợ kỹ thuật hay dính bẫy bản quyền.

---

## 1. Câu trả lời thẳng: WinRust CÓ THỂ tiếp nhận điểm tối ưu từ RustyFiles và Arke không?

**CÓ — hoàn toàn khả thi và mang lại giá trị rất lớn, NHƯNG phải chọn lọc theo kiến trúc và tuân thủ chặt kỷ luật Clean-Room.**

Cả 3 dự án đều giải bài toán thay thế/nâng cấp trải nghiệm Windows bằng Rust, nhưng mỗi dự án tối ưu ở một trục khác nhau:

| Trục kỹ thuật | WinRust (Workspace hiện tại) | RustyFiles (`v1.3.6-beta.1`) | Arke (`v0.15.2`) | Kết luận cho hệ thống riêng |
|---|---|---|---|---|
| **Giấy phép (License)** | **MIT OR Apache-2.0** | **MIT** | **AGPL-3.0 (Copyleft mạnh)** | **Cấm copy code Arke.** Chỉ học ý tưởng kiến trúc (Clean-Room). Code tự viết dưới MIT/Apache-2.0. |
| **Quy mô & Độ gọn** | 356.1K dòng Rust (1,619 file), **453** crates | 684.3K dòng Rust + 32.8K Swift, **958** crates | 658.4K Rust + 157.7K `third_party/`, **940** crates | **Giữ lợi thế gọn nhẹ của WinRust** (≤ 550 crates). Không kéo GPUI fork 950+ crates. |
| **Kỷ luật kích thước file** | **Rất tốt** — ADR-0001: **95.6%** file production ≤ 300 dòng (1,466/1,534; median 160, P90 294; toàn bộ 1,619 file kể cả test: median 202, P90 370), chỉ 2 file grandfathered > 500 dòng | **Nợ lớn** — 7 file ≥ 5,000 dòng (max `folder_view.rs` 20,998 dòng) | **Trung bình** — max 5,056 dòng | **Giữ và siết chặt ADR-0001** (target ≤ 300, hard limit ≤ 500, xóa nốt 2 file grandfathered). |
| **Cô lập `unsafe`** | **Điểm yếu lớn nhất** — 7,507 `unsafe`, **90.7% nằm ngoài `common/`** (điểm nóng #1: `topbar` 2,527 [33.7%], #2: `rust-explorer` 1,905 [25.4%]) | **Rất tốt** — 4,144 `unsafe` nhưng **78% gom vào `rf-win`**; **0 `unsafe`** ở `rf-core`, `rf-ui`, `rf-convert` | **Rất tốt** — 2,874 `unsafe`, **71.4% gom vào `crates/platform`** | **TIẾP NHẬN NGAY:** Gom toàn bộ Win32/COM/FFI vào crate `platform-win`, bật `#![forbid(unsafe_code)]` ở lõi pure/UI-model/parser. |
| **Độ phủ & chiều sâu Test** | 23.0% (82.1K dòng, 4,565 `#[test]`), nhiều tính năng ở trạng thái *"built, tests; not run on a live system"* | 26.6% (184.9K dòng, 10,140 `#[test]`) + **5 `cargo-fuzz` targets** | **36.0%** (237.3K dòng, 3,845 `#[test]`) + **`source_checks.rs` (3,173 dòng)** + **14 CI workflows** (UIA, window-shots, perf, VirusTotal) | **TIẾP NHẬN NGAY:** Kết hợp `cargo-fuzz` (RustyFiles) + `source_checks` + UIA/Visual/Perf CI (Arke) + VM Live E2E (vá lỗ hổng lớn nhất của WinRust). |
| **Kiến trúc Tiến trình & UI** | Đa tiến trình độc lập (mỗi plugin 1 `.exe`), Win32 + DirectWrite + `rust-glass`, giao tiếp qua file/named pipe/registry | Fork GPUI (`rf-gpui`) + Swift macOS | Vendored `gpui-pre` (131 `.patch` files) + **`indexd`** daemon + **`video-host`** tách tiến trình | **Giữ đa tiến trình nhẹ của WinRust**, tiếp nhận mô hình **`preview-host` / `video-host`** cách ly crash và **`indexd`** chuẩn hóa giao thức IPC. |
| **Phạm vi sản phẩm** | Full Windows Shell Suite (~18 plugin, **15 ngôn ngữ**, **15 style**, 46 MB cả shell, mở thư mục 60 ms) | File Manager + Dock + Quick Look + Archive/Convert + Nearby (48 locales, ~5,875 theme files) | File Manager + Index Daemon + Remote FS + Office Formats + Video Host | **Lấy WinRust làm khung hệ sinh thái**, nâng cấp chiều sâu File Manager & Preview ngang tầm RustyFiles/Arke mà giữ nguyên lợi thế RAM/tốc độ. |

---

## 2. Ma trận Quyết định: Adopt — Adapt — Reject

### ✅ ADOPT (Tiếp nhận trực tiếp nguyên lý thiết kế)
1. **Cách ly `unsafe` theo ranh giới crate** *(từ RustyFiles `rf-win` & Arke `crates/platform`)*: Tạo lớp bọc an toàn duy nhất cho Win32/COM/MFT/DWM; cấm tuyệt đối `unsafe` trong domain/core/parser/state.
2. **Kiểm tra kiến trúc tự động (`source_checks`)** *(từ Arke)*: Biến các rule trong `AGENTS.md` (cấm `GetMessageW > 0`, cấm `std::env::args()`, cấm `unsafe` rò rỉ, kiểm tra i18n, ADR-0001) thành bài test chạy tự động trong CI.
3. **Fuzzing liên tục cho mọi parser đầu vào không tin cậy** *(từ RustyFiles `cargo-fuzz`)*: Bắt buộc tách các parser (ZIP/7z/tar, MFT data runs, EXIF/ảnh, text preview, IPC framing, journal parser, Rhai sandbox) thành crate thuần độc lập OS để **fuzz liên tục trên Linux CI (`cargo +nightly fuzz` + ASan)** và **replay corpus tất định ngay trên Windows stable CI**.
4. **Cách ly tiến trình cho tác vụ rủi ro cao (`preview-host` / `video-host`)** *(từ Arke)*: Decode video, render PDF/Office, tạo thumbnail định dạng lạ chạy ở worker process riêng — crash hoặc leak RAM không kéo sập File Explorer.
5. **Tự động hóa UIA + Screenshot + Perf + Security CI** *(nâng cấp `scripts/shot-all.ps1` của WinRust bằng mô hình `uia-scan`, `window-shots`, `perf`, `virustotal` của Arke)*.
6. **Thống nhất công cụ dev bằng `tools/xtask`** *(từ Arke)*: Thay dần các script rời rạc (`.ps1` + `.py` + `.mjs`) thành một CLI Rust có kiểu dữ liệu chặt, chạy nhất quán trên local và CI.

### 🔧 ADAPT (Điều chỉnh cho phù hợp đặc thù WinRust)
1. **Remote & Virtual File System** *(ý tưởng từ Arke `remote` + WinRust MTP/LAN)*: Thiết kế trait `VfsProvider` thống nhất cho Local NTFS, MTP (điện thoại), SMB/LAN, SFTP/WebDAV và Archive-as-folder.
2. **Quick Look & Office/Media Preview** *(ý tưởng từ RustyFiles + Arke `formats`)*: Nâng cấp `photoview` + `rust-explorer/src/preview.rs` thành Quick Look bấm `Space` tức thì, chạy trên `preview-host` nhẹ thay vì nhúng engine nặng vào tiến trình chính.
3. **Indexing Daemon `indexd`** *(tiến hóa từ `plugins/rust-search/src/main.rs`)*: Giữ tốc độ đọc MFT + USN Journal cực nhanh và footprint nhỏ của `rs.exe`, chuẩn hóa giao thức IPC có version/framing/backpressure, tách rõ quyền dịch vụ và quyền người dùng.
4. **Hệ thống Theme & i18n**: Học độ rộng locale (RustyFiles) nhưng **KHÔNG** lưu 5,875 file theme tĩnh trong repo; giữ cơ chế semantic token nhỏ gọn như `common/src/style/`.

### ❌ REJECT (Kiên quyết không tiếp nhận)
1. **KHÔNG copy bất kỳ dòng code nào từ Arke (AGPL-3.0)** để tránh nhiễm copyleft sang hệ thống MIT/Apache-2.0.
2. **KHÔNG chuyển toàn bộ UI sang GPUI fork/vendor** (`rf-gpui` hay `gpui-pre` với 131 patch files): Sẽ làm `Cargo.lock` tăng gấp đôi (~950 crates), đội dung lượng binary, tăng RAM nền (mất lợi thế 7–30 MB của WinRust) và tạo gánh nặng bảo trì upstream khổng lồ.
3. **KHÔNG chấp nhận file monolith > 500 dòng** kiểu `folder_view.rs` (20,998 dòng ở RustyFiles).
4. **KHÔNG hỗ trợ đa hệ điều hành (macOS/Linux) ở giai đoạn đầu**: Tập trung 100% độ sâu cho Windows 10/11 (x64 & ARM64) để tối ưu Shell, NTFS MFT, DWM, DirectWrite và UAC/Session token.

---

## 3. Bản đồ Bộ Tài liệu (`docs/system-blueprint/`)

Đọc và vận hành theo đúng thứ tự sau để đi từ chiến lược đến triển khai thực tế:

| Tài liệu | Nội dung cốt lõi | Đối tượng sử dụng chính |
|---|---|---|
| **[01-goals-and-criteria.md](./01-goals-and-criteria.md)** | Tầm nhìn, mục tiêu theo giai đoạn, KPI định lượng, Quality Gates & Definition of Done | Tech Lead, Product Owner, Reviewer |
| **[02-risks-and-mitigation.md](./02-risks-and-mitigation.md)** | Đăng ký rủi ro (Pháp lý AGPL, Windows Internals, Unsafe, Monolith, SmartScreen) + Mitigation & Rollback | Architect, Security, Release Manager |
| **[03-architecture-and-source-layout.md](./03-architecture-and-source-layout.md)** | Kiến trúc phân tầng 6 lớp, sơ đồ tiến trình, cấu trúc thư mục mã nguồn & lộ trình Strangler Fig | Architect, Core Rust Engineers |
| **[04-rules-and-governance.md](./04-rules-and-governance.md)** | 12 bộ luật sắt (ADR-0001, `unsafe` quarantine, Clean-Room, Journal, Elevation, `source_checks`) | Mọi lập trình viên & AI Coding Agents |
| **[05-features-blueprint.md](./05-features-blueprint.md)** | Đặc tả toàn bộ chức năng theo Tier P0–P3 + danh sách Non-Goals chống phình phạm vi | Product, Engineers, QA |
| **[06-testing-and-e2e-strategy.md](./06-testing-and-e2e-strategy.md)** | Kim tự tháp kiểm thử 6 tầng: Unit -> `source_checks` -> Fuzz -> Visual/UIA -> VM Live E2E -> Perf/Sec CI | QA, DevOps, Core Engineers |
| **[07-skills-and-agent-playbook.md](./07-skills-and-agent-playbook.md)** | Ma trận năng lực đội ngũ & 8 định nghĩa Skill chuẩn cho AI Coding Agents | Tech Lead, AI Workflow Engineers |
| **[08-plan-workflow-and-boost.md](./08-plan-workflow-and-boost.md)** | Lộ trình 6 Phase (24 tuần), quy trình giao hàng chuẩn & giao thức tăng tốc `/boost` | Toàn đội & AI Agent Orchestrator |
| **[09-source-code-blueprint.md](./09-source-code-blueprint.md)** | Kiểm kê mã nguồn & điểm nóng `unsafe` WinRust, bản đồ di cư chi tiết + bộ mã nguồn/config khởi tạo mẫu (Edition 2024) | Core Engineers & AI Coding Agents |

---

## 4. Nguyên tắc Sử dụng Nhanh

- **Nếu bạn bắt đầu fork/tiến hóa từ WinRust hôm nay:** Đọc `04-rules-and-governance.md` -> chạy **Phase 0** trong `08-plan-workflow-and-boost.md` (dựng `xtask`, `source_checks`, `cargo-deny` và khung `platform-win` trước khi viết tính năng mới).
- **Nếu bạn dùng AI Agent (Claude/Cursor/Antigravity) để code:** Nạp `04-rules-and-governance.md` làm rule nền, nạp 8 skill trong `07-skills-and-agent-playbook.md`, và điều phối theo giao thức `/boost` trong `08-plan-workflow-and-boost.md`.
