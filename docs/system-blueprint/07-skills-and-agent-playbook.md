# 07. Bộ Skill & Năng lực Phát triển (Human Matrix + AI Agent Skills)

> Để xây dựng hệ thống Windows bằng Rust ở cấp độ Shell & File Suite mà vẫn giữ kỷ luật mã nguồn sạch, đội ngũ (và các AI Coding Agents) cần bộ năng lực chuyên biệt. Tài liệu này gồm 2 phần: **(A) Ma trận kỹ năng kỹ thuật** và **(B) 8 AI Agent Skills chuẩn hóa** sẵn sàng đưa vào thư mục `.agents/skills/` của dự án riêng.

---

## Phần A — Ma trận Kỹ năng Kỹ thuật (Engineering Skill Matrix)

| Miền năng lực | Kỹ năng cụ thể cần nắm vững | Áp dụng trực tiếp ở đâu | Mức độ yêu cầu |
|---|---|---|:---:|
| **1. Core Systems Rust** | Ownership/RAII cho tài nguyên OS, Zero-cost abstractions, `panic = "abort"` vs `"unwind"`, Workspace & Feature gating, `cargo-deny`, `xtask` | Toàn bộ workspace, `core-domain`, `tools/xtask` | Bắt buộc (Lõi) |
| **2. Win32 / COM / Windows Internals** | Message loop (`msg::next`), Per-Monitor DPI v2, Shell COM (`IFileOperation`, `IShellItem`, `IContextMenu`, DragDrop), WMI, WinEvent hooks, Job Objects, UCPD, Raised Desktop (`Progman`), Session SID & Impersonation (`user_fs`, `as_user`) | `crates/platform-win`, `apps/topbar`, `apps/explorer`, `apps/installer` | Bắt buộc (Lõi) |
| **3. Safe FFI & Memory Safety** | Thiết kế ranh giới `unsafe`, viết `// SAFETY:` bất biến chặt chẽ, RAII wrapper chống leak handle, `#![forbid(unsafe_code)]`, Audit UB | `crates/platform-win` vs toàn bộ tầng trên | Bắt buộc (Lõi) |
| **4. Storage, NTFS & High-Perf I/O** | NTFS MFT raw parsing, USN Change Journal, `IoPriorityHintVeryLow`, `COPY_FILE_NO_BUFFERING`, HDD seek-penalty detection, Virtualized list & demand-paced caching | `services/indexd`, `crates/vfs`, `apps/explorer`, `wiztree` | Cao |
| **5. Native Graphics, DWM & UI Architecture** | Direct2D/DirectWrite text & glyph fallback, GDI+ smooth primitives, DWM backdrop/rounded corners, `rust-glass` GPU surface recovery, UI Automation (UIA) providers | `crates/ui-kit`, `vendor/rust-glass`, `apps/*` | Cao |
| **6. Security, Fuzzing & Sandboxing** | `cargo-fuzz` (LibFuzzer), chống Zip Bomb / Path Traversal / Junction EoP / DLL Hijacking, Ed25519 signing, Rhai sandbox limits, Windows Credential Manager | `fuzz/`, `workers/*`, `apps/installer`, `apps/launcher` | Bắt buộc |
| **7. Test Engineering & Windows E2E Automation** | Property testing (`proptest`), AST/regex `source_checks`, Visual screenshot regression, UIA tree automation, Hyper-V/QEMU VM snapshot orchestration, Criterion benchmarking | `tests/source_checks`, `tests/e2e`, `tools/xtask`, `.github/workflows` | Bắt buộc |

---

## Phần B — 8 AI Agent Skills Chuẩn hóa (`.agents/skills/`)

Khi xây dựng hệ thống riêng, hãy tạo 8 file `SKILL.md` tương ứng với đặc tả dưới đây để AI Agent luôn tuân thủ chuẩn kiến trúc thay vì code tự phát.

### Skill 1: `win-platform-ffi-wrapper`
- **Khi nào kích hoạt:** Bất cứ khi nào cần gọi API Win32, COM, WMI, DWM, NTFS, hoặc di cư `unsafe` từ `apps/*` vào `crates/platform-win`.
- **Input:** Tên Win32/COM capability cần dùng và hợp đồng Safe Rust mong muốn.
- **Quy trình bắt buộc:**
  1. Kiểm tra `crates/platform-win` đã có wrapper chưa trước khi viết mới.
  2. Bọc mọi raw handle (`HANDLE`, `HWND`, `HDC`, `HMODULE`, `HKEY`) bằng struct RAII có `Drop` (kiểm tra null / `INVALID_HANDLE_VALUE`).
  3. Mọi khối `unsafe` PHẢI có comment `// SAFETY:` nêu rõ tiền điều kiện pointer/buffer/lifetime/threading (ví dụ STA/MTA cho COM).
  4. Không trả mã lỗi raw `i32`/`BOOL` trần ra ngoài; ánh xạ sang `PlatformError` có ngữ cảnh.
  5. Bổ sung unit test cho phần chuyển đổi buffer/UTF-16/flags (pure) và smoke test trên Windows.
- **Cấm kỵ:** Không rò rỉ `windows_sys` types ra public API của `platform-win` trừ khi thực sự cần cho `WndProc`.

### Skill 2: `adr-module-slicer`
- **Khi nào kích hoạt:** Khi một file `.rs` sắp vượt 300 dòng, hoặc đang refactor monolith cũ về chuẩn ADR-0001 (≤ 300 target, ≤ 500 hard cap).
- **Quy trình bắt buộc:**
  1. Đọc toàn bộ file để tìm **seam trách nhiệm thật** (state + hành vi gắn kết), ví dụ tách `plan.rs` (pure), `layout.rs` (pure), `paint.rs`, `input.rs`, `ipc.rs`.
  2. Nhóm thành thư mục con `<feature>/mod.rs` thay vì rải file phẳng ở `src/`.
  3. Giữ `mod.rs` mỏng (chỉ wiring, public facade và state điều phối).
  4. Chạy `cargo xtask check-fast` để xác nhận không vi phạm ADR-0001 và không phá vỡ test.
- **Cấm kỵ:** Cấm gộp dòng/xóa dòng trống để ăn gian số dòng; cấm tạo shallow pass-through wrapper chỉ gọi lại 1 hàm khác.

### Skill 3: `pure-core-tdd`
- **Khi nào kích hoạt:** Khi thiết kế bất kỳ thuật toán, parser, rule engine, layout, state machine hoặc kế hoạch thao tác file nào.
- **Quy trình bắt buộc:**
  1. Đặt module mới trong `crates/core-domain`, `crates/formats` hoặc submodule pure với `#![forbid(unsafe_code)]`.
  2. Định nghĩa struct Input/Output và State transitions thuần (không nhận `HWND`, không gọi `std::fs` nếu có thể trừu tượng hóa).
  3. Viết trước test cho: happy path, rỗng, biên cực trị (path > 260 ký tự, 0 item, 100K items, Unicode/RTL, lỗi I/O).
  4. Triển khai code tối giản cho pass test -> refactor sạch -> nối với tầng `platform-win` mỏng.
- **Cấm kỵ:** Không sửa hoặc xóa test cũ để làm cho code mới "pass".

### Skill 4: `transactional-installer-journal`
- **Khi nào kích hoạt:** Khi sửa trình cài đặt (`src/install/` trong WinRust hiện tại → `apps/installer/` ở kiến trúc đích) hoặc thêm/sửa bất kỳ plugin nào tác động vào Registry, Services, Scheduled Tasks, Shell hay File Associations.
- **Quy trình bắt buộc:**
  1. Liệt kê toàn bộ mutation lên hệ thống (HKLM, HKU\<SID>, Services, Files, Tasks).
  2. Đảm bảo **ghi giá trị cũ vào Journal trước** mỗi mutation (ghi rõ trường hợp key vốn không tồn tại để uninstall xóa sạch thay vì để rác).
  3. Xác nhận tên binary trong `payload.txt` KHÔNG trùng system `.exe` (`explorer.exe`, `taskmgr.exe`, `searchhost.exe`, `svchost.exe`).
  4. Viết hàm `uninstall` đối xứng + logic rollback nếu cài đặt lần đầu thất bại ở bước bất kỳ.
  5. Viết pure unit test cho mô phỏng `install -> fail -> rollback` và `install -> uninstall` trên `JournalOps` (đăng ký `[[test]]` riêng vì installer có `test = false`).
  6. Cập nhật kịch bản E2E `E2E-01` & `E2E-02` cho plugin đó.
- **Cấm kỵ:** Tuyệt đối không chạy `install`/`uninstall` trên máy live của người dùng nếu không được yêu cầu rõ ràng; không ghi HKCU từ shell MSIX ảo hóa.

### Skill 5: `untrusted-parser-fuzz`
- **Khi nào kích hoạt:** Khi viết hoặc sửa bất kỳ parser/decoder nào xử lý dữ liệu đến từ file đĩa, mạng, pipe hoặc script người dùng (archive, image/EXIF, Office/PDF, MFT runs, IPC, Rhai).
- **Quy trình bắt buộc:**
  1. Đặt parser trong crate thuần `#![forbid(unsafe_code)]` và **không phụ thuộc Win32** (để biên dịch & fuzz được trên Linux).
  2. Đặt giới hạn tài nguyên tường minh: `max_bytes`, `max_depth`, `max_entries`, `max_expansion_ratio`, `timeout`.
  3. Dùng phép toán checked (`checked_add`, `checked_mul`, `try_reserve`) — cấm `.unwrap()` trên dữ liệu ngoài.
  4. Nếu decode nặng/dùng thư viện C/media phức tạp -> đặt trong `workers/preview-host` hoặc `workers/video-host` dưới Job Object.
  5. Tạo fuzz target trong `fuzz/fuzz_targets/` (chạy `cargo +nightly fuzz` trên Linux/WSL2) + thêm hạt giống vào `fuzz/corpus/` + bài test `fuzz_corpus_replay` chạy trên Windows stable (xem mẫu tại [09-source-code-blueprint.md](./09-source-code-blueprint.md)).
  6. Chạy fuzzing tối thiểu 2–5 phút trên Linux/WSL2 kiểm tra không crash/OOM trước khi mở PR.

### Skill 6: `win-ui-visual-uia-qa`
- **Khi nào kích hoạt:** Sau mọi thay đổi về giao diện, theme, font, DPI, cửa sổ, flyout, hoặc điều hướng bàn phím.
- **Quy trình bắt buộc:**
  1. Chạy `cargo xtask shots --styles win11-light,win11-dark,oxid --dpi 100,150`.
  2. Chạy `cargo xtask uia-scan` xác nhận mọi control tương tác có `Name`, `ControlType` hợp lệ và Tab-order không bị kẹt.
  3. Kiểm tra live theme switch (Light → Dark → Light khi cửa sổ đang mở) và trạng thái Focus/Hover/Disabled.
  4. Đính kèm ảnh kiểm chứng và kết quả scan vào PR.

### Skill 7: `e2e-vm-harness-author`
- **Khi nào kích hoạt:** Khi cần kiểm chứng luồng người dùng thật (install/update/uninstall/rollback/shell watchdog/explorer file ops/indexd) trên Windows VM.
- **Quy trình bắt buộc:**
  1. Đảm bảo test luôn bắt đầu từ VM clean checkpoint và trả VM về checkpoint sau khi xong.
  2. Ghi nhận System State Snapshot trước và sau test (Registry, Services, Tasks, Files, Processes).
  3. Dùng điều kiện chờ tường minh có timeout (polling theo event/pipe/state) — cấm `sleep` mù quá dài gây flaky test.
  4. Khi fail, tự động gom log (`install.log`, `*-crash.log`, screenshot màn hình VM, state diff) xuất ra artifact.

### Skill 8: `clean-room-adaptation`
- **Khi nào kích hoạt:** Khi muốn tiếp nhận ý tưởng tính năng hoặc mô hình thiết kế từ các dự án tham khảo (đặc biệt là Arke AGPL-3.0 hoặc bất kỳ repo ngoài nào).
- **Quy trình bắt buộc:**
  1. **Giai đoạn Phân tích (Spec only):** Chỉ ghi lại *vấn đề cần giải quyết, hành vi người dùng mong đợi, cấu trúc dữ liệu mức khái niệm và tiêu chí kiểm thử* vào file spec bằng tiếng Việt/Anh.
  2. **Ngắt kết nối nguồn tham khảo:** Không mở, không trích dẫn, không copy mã nguồn từ dự án AGPL-3.0 vào ngữ cảnh viết code.
  3. **Giai đoạn Triển khai Sạch:** Tự thiết kế và viết mã mới hoàn toàn theo chuẩn `03-architecture` và `04-rules` dưới giấy phép `MIT OR Apache-2.0`.
  4. Chạy `cargo deny check licenses` và `source_checks` xác nhận sạch bản quyền.
