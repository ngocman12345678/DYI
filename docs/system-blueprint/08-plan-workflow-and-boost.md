# 08. Lộ trình Phát triển, Quy trình & Giao thức Tăng tốc (`/boost`)

> Tài liệu này trả lời câu hỏi quan trọng nhất để biến bản thiết kế thành sản phẩm thật: **Làm cái gì trước, cái gì sau (Thứ tự phụ thuộc)? Quy trình làm mỗi tính năng thế nào? Và làm sao tăng tốc độ phát triển (`/boost`) gấp 3–5 lần bằng AI + tự động hóa mà KHÔNG tạo ra đống nợ kỹ thuật 20,000 dòng/file?**

---

## 1. Thứ tự Phát triển Chuẩn (Dependency-Driven Build Order — 6 Phases)

Nguyên tắc vàng: **Rào chắn trước → Móng an toàn trước → Kiểm thử E2E trước → Tính năng mới sau.** Tuyệt đối không xây thêm tính năng mới lên trên nền `unsafe` rải rác và vùng mù E2E.

```mermaid
flowchart LR
    P0["Phase 0 (W1-2)<br/>Guardrails & xtask"] --> P1["Phase 1 (W3-6)<br/>Unsafe Quarantine &<br/>Pure Core + Fuzz"]
    P1 --> P2["Phase 2 (W7-10)<br/>VM E2E Harness &<br/>Visual/UIA/Perf CI"]
    P2 --> P3["Phase 3 (W11-16)<br/>Explorer Next +<br/>indexd + preview-host"]
    P3 --> P4["Phase 4 (W17-20)<br/>Shell Suite Hardening<br/>(Topbar/Settings/TM)"]
    P4 --> P5["Phase 5 (W21-24+)<br/>Ecosystem, Signing &<br/>Public Release"]
```

### Phase 0 — Khởi tạo Nền móng & Rào chắn (Tuần 1–2)
**Mục tiêu:** Mọi dòng code viết từ tuần 3 trở đi đều nằm trong đường ray kiểm soát tự động.
- **Việc cần làm:**
  1. Thiết lập `tools/xtask` với các lệnh lõi: `check-fast`, `check`, `adr`, `source-checks`, `check-deps`.
  2. Cấu hình `deny.toml` (`cargo-deny`: chỉ cho phép MIT/Apache-2.0/BSD/ISC, chặn tuyệt đối GPL/AGPL) và chạy trong CI.
  3. Tạo `tests/source_checks/` phiên bản v1: ADR-0001 check, cấm `GetMessageW > 0`, cấm `std::env::args()`, kiểm tra `// SAFETY:` trên code mới, kiểm tra i18n parity.
  4. Tạo khung khởi tạo cho `crates/core-domain`, `crates/ipc-proto`, `crates/formats`, `crates/platform-win`, `crates/ui-kit` theo mẫu tại [09-source-code-blueprint.md](./09-source-code-blueprint.md).
  5. Nạp `04-rules-and-governance.md` vào `AGENTS.md` và cài 8 skill từ `07-skills-and-agent-playbook.md` vào `.agents/skills/`.
- **Exit Gate (Tiêu chí qua pha):** `cargo xtask check-fast` chạy < 15 giây; CI chặn được PR thử nghiệm cố tình vi phạm ADR-0001, rò rỉ `unsafe`, hoặc thêm crate GPL.

### Phase 1 — Cô lập `unsafe`, Trích xuất Pure Core & Dựng Fuzzing (Tuần 3–6)
**Mục tiêu:** Áp dụng Strangler Fig rút `unsafe` ra khỏi tầng nghiệp vụ (bắt đầu từ `common/` và `rust-explorer`) và dựng hàng rào fuzzing.
- **Việc cần làm:**
  1. Di cư các primitive Win32 cốt lõi (`handle`, `security/trust_env/user_fs/as_user`, `reg`, `svc`, `mft`, `msg`, `dpi`, `job_object`) vào `crates/platform-win`; giữ re-export ở `common/` để không vỡ plugin hiện có.
  2. Trích xuất logic thuần của `installer` (journal ops, selection, update manifest/swap) và `explorer` (`zipx`, `batch_rename/plan`, `thumbq`, `copy/plan`, `exact.rs` path rules) sang `crates/core-domain` & `crates/formats` với `#![forbid(unsafe_code)]` (độc lập Windows để fuzz được trên Linux).
  3. Dựng `fuzz/` với 6 fuzz targets đầu tiên (`archive_zip`, `mft_runs`, `ipc_frame`, `query_dsl`, `journal_ops`, `rhai_sandbox`) chạy `cargo +nightly fuzz` trên Linux CI + seed corpus replay chạy trực tiếp trên Windows stable CI.
  4. Tấn công đồng thời **2 điểm nóng `unsafe` lớn nhất** (`plugins/topbar`: 2,527 [33.7%] và `plugins/rust-explorer`: 1,905 [25.4%]): giảm tối thiểu 50% số lượng `unsafe` nội bộ của 2 crate này về `platform-win`.
- **Exit Gate:** 0 `unsafe` trong `core-domain`, `ipc-proto`, `formats`; tỉ lệ `unsafe` ngoài `platform-win` giảm từ 100% xuống ≤ 40%; 6 fuzz targets chạy sạch ≥ 30 phút trên Linux CI không crash; toàn bộ test workspace & `rust-search` pass 100%.

### Phase 2 — Dựng Dây chuyền Kiểm thử E2E, Visual/UIA & Perf CI (Tuần 7–10)
**Mục tiêu:** Xóa bỏ hoàn toàn điểm yếu *"built, tests; not run on a live system"*.
- **Việc cần làm:**
  1. Nâng cấp `scripts/shot-all.ps1` thành `cargo xtask shots` (Light/Dark/Oxid × DPI 100%/150%) + diff baseline.
  2. Xây dựng `cargo xtask uia-scan` quét cây Windows UI Automation cho mọi cửa sổ chính, gắn vào PR CI.
  3. Xây dựng **Windows 11 VM E2E Harness** (`tests/e2e/vm_driver`) có snapshot rollback và System State Differ (Registry/Services/Tasks/Files).
  4. Triển khai đủ **8 kịch bản E2E lõi** (`E2E-01` đến `E2E-08` trong `06-testing-and-e2e-strategy.md`).
  5. Dựng `perf.yml` ghi nhận baseline RAM idle, CPU idle, cold start, search latency và kích thước binary.
- **Exit Gate:** Chu trình `install -> smoke -> uninstall` trên VM sạch đạt **System State Diff == 0**; 8/8 kịch bản E2E pass ổn định 3 lần liên tiếp (0 flaky).

### Phase 3 — Nâng cấp Lõi File Explorer, `indexd` & Sandboxed Preview (Tuần 11–16)
**Mục tiêu:** Đưa năng lực File Management & Preview lên tầm RustyFiles + Arke trên nền tảng nhẹ của WinRust.
- **Việc cần làm:**
  1. Chuẩn hóa `services/indexd` (từ `plugins/rust-search`) dùng `crates/ipc-proto` (framing, version, cancel token, streaming paging, pipe ACL theo SID) và Query DSL mở rộng (`in:`, `ext:`, `size:`, `dm:`, `text:`).
  2. Xây dựng `workers/preview-host` và `workers/video-host` chạy dưới Windows Job Object (RAM cap 256 MB, timeout 3–5s, tự restart khi crash).
  3. Nâng cấp `apps/explorer`:
     - Quick Look tức thì (`Space`) gọi `preview-host`/`video-host` (ảnh, PDF, Markdown/Code, text lớn streamed, Office extract, video/audio).
     - Archive Engine đa định dạng (`zip`/`7z`/`tar`/`zstd`) + duyệt Archive như thư mục ảo (Archive VFS).
     - Dual-pane / Split View tùy chọn.
     - Trừu tượng hóa `crates/vfs` cho Local, MTP, SMB và bước đầu SFTP/WebDAV (credential lưu Windows Credential Manager).
  4. Thêm fuzz target `archive_7z_tar` và `preview_formats` + kịch bản E2E fault-injection (`E2E-07`).
- **Exit Gate:** Thư mục 100K file mở tương tác ≤ 400 ms; RAM idle Explorer ≤ 25 MB; kill `preview-host` giữa chừng không làm crash Explorer; fuzz + E2E xanh 100%.

### Phase 4 — Củng cố Hệ sinh thái Shell (Topbar, Settings, TaskMgr, Installer) (Tuần 17–20)
**Mục tiêu:** Hoàn thiện đồng bộ chất lượng, độ bền và accessibility cho toàn bộ suite.
- **Việc cần làm:**
  1. Chuyển toàn bộ cửa sổ sang dùng chung `crates/ui-kit` (semantic theme tokens, DirectWrite/D2D thống nhất, DPI v2 đồng đều).
  2. Hoàn tất di cư `unsafe` còn lại từ `topbar`, `settings`, `wintools`, `taskmgr` vào `platform-win`; cắt 2 file grandfathered (`view-bar-spotify/src/{widget,scene}.rs`); đẩy tỉ lệ test toàn repo ≥ 33%.
  3. Gia cố `reshell` Watchdog (phát hiện ≤ 10s, restore ≤ 2s -> tổng SLA khôi phục taskbar/shell **≤ 12 giây**, kiểm chứng bằng `E2E-04`).
  4. Mở rộng bộ E2E phủ đủ Settings, Task Manager (IFEO install/uninstall), Disk Analyzer (`wiztree`/`rs-du` quarantine) và Multi-monitor/Live theme switch.
- **Exit Gate:** 0 file > 500 dòng toàn repo (xóa sạch danh sách grandfathered); 100% plugin có E2E install/uninstall/clean-diff pass; UIA scan 0 lỗi nghiêm trọng.

### Phase 5 — Ecosystem, Release Hardening & Distribution (Tuần 21–24+)
**Mục tiêu:** Đưa hệ thống lên chuẩn sẵn sàng phát hành rộng rãi và tin cậy.
- **Việc cần làm:**
  1. Tích hợp `security-release.yml`: Ed25519 signing (tách khóa Stable/Dev), SBOM, VirusTotal scan, Code Signing certificate pipeline.
  2. Hoàn thiện Mod SDK v2 (Rhai sandbox permissions, validator CLI `--check`, chữ ký duyệt cộng đồng).
  3. Chạy kiểm thử máy thật (Hardware QA matrix: multi-monitor khác DPI, touchpad gestures, sleep/wake, HDR, HDD thật).
  4. Phát hành Beta có kênh phản hồi lỗi & crash-log collector (opt-in, không telemetry ẩn).
- **Exit Gate:** Đạt đủ 100% **Release DoD** trong `01-goals-and-criteria.md`.

---

## 2. Quy trình Phát triển Chuẩn cho Từng Tính năng (Standard 8-Step Feature Flow)

Mọi tính năng hoặc sửa lỗi lớn đi qua đúng 8 bước khép kín:

1. **Micro-Spec (15 phút):** Viết 1 trang ngắn: mục tiêu, ranh giới pure vs `platform-win`, rủi ro (registry/elevation/untrusted input), tiêu chí nghiệm thu & danh sách test sẽ viết. *(Nếu học ý tưởng từ ngoài -> áp dụng Clean-Room Spec).*
2. **Design Seams (ADR-0001):** Chốt trước cây file/submodule đảm bảo mỗi file dự kiến ≤ 300 dòng.
3. **Red Tests First:** Viết unit/property tests (và fuzz target nếu có parser) ở `core-domain`/`formats` trước khi viết logic.
4. **Implement Pure Core:** Viết mã thuần `#![forbid(unsafe_code)]` cho đến khi `cargo xtask check-fast` xanh.
5. **Implement Thin Platform / UI Bridge:** Chỉ bọc Win32/COM trong `platform-win` (kèm `// SAFETY:`), nối vào `apps/*` gọn nhẹ.
6. **Automated Quality Gates:** Chạy `cargo xtask check` + `shots` + `uia-scan` (nếu có UI).
7. **Live / VM E2E Verification:** Chạy kịch bản E2E tương ứng trên VM nếu chạm installer/shell/IPC/file-ops; cập nhật nhãn kiểm chứng thật (`[pure-tested]` / `[visual-uia-verified]` / `[e2e-vm-passed]`).
8. **Adversarial Review & Merge:** Người hoặc Agent độc lập review theo checklist rủi ro (`unsafe`, rollback, elevation, perf, ADR-0001) -> Merge.

---

## 3. Giao thức Tăng tốc `/boost` (High-Velocity AI-Assisted Engineering)

> **Triết lý của `/boost`:** Tăng tốc độ phát triển lên **3–5x** KHÔNG phải bằng cách bỏ qua kiểm thử hay để AI sinh file 5,000 dòng, mà bằng cách **tách bài toán thành các lát cắt độc lập có rào chắn máy chạy trong vài giây để song song hóa tối đa**.

### 3.1. Năm Đòn bẩy Cốt lõi của `/boost`

| Đòn bẩy | Cơ chế vận hành | Tác động tăng tốc |
|---|---|---|
| **B1. Spec-First Micro-Slices** | Chia mỗi tính năng thành 3–5 lát cắt nhỏ (mỗi lát ≤ 300 dòng, 1 trách nhiệm duy nhất, 1 hợp đồng trait/struct cố định). | Triệt tiêu refactor dây chuyền và lỗi hiểu nhầm ngữ cảnh của AI. |
| **B2. Parallel Multi-Agent Lanes** | Khi hợp đồng (trait/IPC struct) đã chốt ở bước đầu, tách **4 luồng chạy song song** không đụng file nhau (xem sơ đồ bên dưới). | Rút ngắn thời gian hoàn thành tính năng từ nhiều ngày xuống vài giờ. |
| **B3. Sub-15s Inner Loop (`check-fast`)** | Tách vòng lặp phát triển hàng ngày chỉ biên dịch crate pure + `source_checks` (< 15 giây) thay vì rebuild toàn bộ 18 plugin + nhúng `payload.txt`. | Giảm 80% thời gian chờ biên dịch. |
| **B4. Machine Gatekeepers** | Chuyển 90% việc bắt lỗi vặt (line limit, `unsafe` leak, `GetMessageW`, i18n, license, UIA, fuzz corpus) sang `source_checks` & CI. | Người review chỉ tập trung vào kiến trúc, trải nghiệm và edge cases sâu. |
| **B5. Verified Progress Ledger** | Duy trì bảng trạng thái tự cập nhật theo từng module (`Spec -> Pure -> Fuzz -> Visual/UIA -> VM E2E`). Không bao giờ mất dấu phần nào mới chỉ biên dịch. | Loại bỏ hoàn toàn "nợ kiểm chứng" tích tụ cuối dự án. |

### 3.2. Mô hình Chạy Song song 4 Luồng khi Kích hoạt `/boost <feature>`

```text
                ┌─────────────────────────────────────────────┐
                │  BƯỚC 0 — CONTRACT LOCK (10-15 phút)        │
                │  Chốt Trait / IPC Schema / Error Types /    │
                │  File Layout (<= 300 dòng) / Acceptance     │
                └──────────────────────┬──────────────────────┘
                                       │
        ┌──────────────┬───────────────┼───────────────┬──────────────┐
        ▼              ▼               ▼               ▼              │
   [Lane A]       [Lane B]        [Lane C]        [Lane D]            │
   Pure Core      Platform-Win    Fuzz & Test     Docs & E2E          │
   & State        Safe FFI        Harness         Scenario            │
   (0% unsafe)    (// SAFETY:)    (proptest +     (VM test +          │
   crates/core-*  crates/         fuzz_targets/   UIA spec +          │
   crates/formats platform-win    source_checks)  i18n keys)          │
        └──────────────┴───────────────┼───────────────┴──────────────┘
                                       ▼
                ┌─────────────────────────────────────────────┐
                │  BƯỚC 2 — INTEGRATION & WIRE-UP             │
                │  Nối vào apps/* mỏng + chạy `xtask check`   │
                └──────────────────────┬──────────────────────┘
                                       ▼
                ┌─────────────────────────────────────────────┐
                │  BƯỚC 3 — ADVERSARIAL QA & VERIFY GATE      │
                │  Agent Reviewer độc lập tấn công edge case  │
                │  -> `shots` + `uia-scan` + `e2e-vm`         │
                └─────────────────────────────────────────────┘
```

### 3.3. Playbook Vận hành Lệnh `/boost` (Copy-Paste Checklist)

Mỗi khi bắt đầu một hạng mục mới bằng chế độ `/boost`:

1. **Khởi tạo (`/boost init <ten-tinh-nang>`):**
   - Xác định hạng mục thuộc Phase nào (0–5) và Tier nào (P0–P3).
   - Kiểm tra `02-risks-and-mitigation.md`: có chạm bản quyền/Clean-Room, elevation, untrusted input, hay Windows Shell không?
   - Chốt **Contract Lock** (struct/trait/IPC message + danh sách file mới ≤ 300 dòng).
2. **Thực thi song song (`/boost exec`):**
   - **Lane A (Pure Core):** Dùng skill `pure-core-tdd` -> viết code `#![forbid(unsafe_code)]` + unit/proptest -> `cargo xtask check-fast`.
   - **Lane B (Platform FFI — nếu cần):** Dùng skill `win-platform-ffi-wrapper` -> viết RAII safe wrapper + `// SAFETY:` trong `platform-win`.
   - **Lane C (Security/Fuzz — nếu có parser/IPC):** Dùng skill `untrusted-parser-fuzz` -> thêm fuzz target + corpus -> chạy smoke fuzz.
   - **Lane D (E2E/UI Spec — nếu chạm UI/Installer):** Dùng skill `e2e-vm-harness-author` hoặc `win-ui-visual-uia-qa` -> viết sẵn kịch bản kiểm chứng.
3. **Hợp nhất & Xác minh (`/boost verify`):**
   - Nối các lane vào `apps/*` (kiểm tra file nào > 300 dòng thì áp dụng skill `adr-module-slicer` ngay).
   - Chạy lần lượt:
     ```powershell
     cargo xtask check-fast
     cargo xtask check
     cargo xtask shots && cargo xtask uia-scan   # nếu chạm UI
     cargo xtask e2e-vm --suite <target>         # nếu chạm installer/shell/explorer/indexd
     ```
4. **Phản biện Độc lập (`/boost redteam`):**
   - Giao diff cho một phiên AI Reviewer độc lập (không cùng ngữ cảnh viết code) soi riêng 5 điểm:
     1. Có `unsafe` hoặc `.unwrap()` nào nổ được trước dữ liệu bẩn không?
     2. Nếu crash hoặc mất điện giữa chừng thì hệ thống có hoàn tác sạch không?
     3. Có đường dẫn leo thang đặc quyền / junction / DLL hijack không?
     4. Có vi phạm Clean-Room / License hay ngân sách dependency không?
     5. Mức kiểm chứng thực tế đã đúng với nhãn báo cáo chưa?
5. **Chốt sổ (`/boost ship`):**
   - Chỉ merge khi toàn bộ Quality Gates xanh và bảng Verified Progress Ledger được cập nhật trung thực.

---

## 4. Điểm Bắt đầu Ngay Hôm nay (First 48 Hours Action Plan)

Nếu bạn muốn khởi động hệ thống ngay sau khi đọc bộ tài liệu này, làm đúng **5 việc đầu tiên** theo thứ tự:

1. **Giờ 1–4:** Chốt tên dự án, giữ giấy phép `MIT OR Apache-2.0`, tạo `deny.toml` và kiểm tra sạch license toàn workspace hiện tại.
2. **Giờ 5–12:** Dựng `tools/xtask` (tích hợp logic của `scripts/check-adr-lines.py` và `scripts/check.ps1`) + `tests/source_checks/` bản v1.
3. **Giờ 13–24:** Tạo `crates/platform-win` và `crates/core-domain` (`#![forbid(unsafe_code)]`), di cư module thí điểm đầu tiên (`journal` sang `core-domain`, `reg` + `user_fs` sang `platform-win`).
4. **Giờ 25–36:** Dựng `fuzz/` với 2 target thí điểm (`archive_zip` cho `zipx` và `journal_ops`), chạy `cargo +nightly fuzz` trên Linux CI/WSL2 và lưu seed corpus + test `fuzz_corpus_replay` chạy trên Windows stable CI.
5. **Giờ 37–48:** Thiết lập 1 Windows 11 VM checkpoint sạch và chạy xanh kịch bản E2E đầu tiên (`E2E-01`: `install -> uninstall -> clean system state diff`). Khi mốc này xanh, guồng máy `/boost` chính thức vận hành ở tốc độ tối đa.
