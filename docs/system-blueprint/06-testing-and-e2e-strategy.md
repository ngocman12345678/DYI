# 06. Cơ chế Kiểm thử Toàn diện & E2E (Testing, Fuzzing & CI Strategy)

> **Vấn đề lớn nhất cần giải quyết:** WinRust hiện có nền tảng unit test tốt (4,565 `#[test]`, 23%) nhưng **thiếu dây chuyền E2E tự động trên hệ thống thật**, khiến nhiều tính năng trong `ROADMAP.md` dừng ở *"built, tests; not run on a live system"*. Tài liệu này thiết kế **Kim tự tháp Kiểm thử 6 tầng**, kết hợp điểm mạnh nhất của **WinRust** (`shot-all.ps1`, pure modules), **RustyFiles** (`cargo-fuzz`, test density cao) và **Arke** (`source_checks`, `uia-scan`, `window-shots`, `perf`, `virustotal`).

---

## 1. Kiến trúc Kim tự tháp Kiểm thử 6 Tầng

```text
                    /\
                   /T6\  Perf, Binary Budget & Security CI (Release / Weekly)
                  /----\
                 /  T5  \  Live Windows VM E2E Harness (Install/Uninstall/Shell/Faults)
                /--------\
               /    T4    \  Headless UI, Visual Screenshot & UIA Accessibility Scan
              /------------\
             /      T3      \  Fuzzing & Adversarial Input Testing (cargo-fuzz)
            /----------------\
           /        T2        \  Architectural source_checks & Dependency/License Gate
          /--------------------\
         /          T1          \  Pure Unit, Property & Cross-Crate Integration Tests
        /------------------------\
```

| Tầng | Mục tiêu bắt lỗi | Thời gian chạy | Tần suất chạy | Chặn Merge? |
|---|---|---:|---|:---:|
| **T1 — Pure Unit & Property** | Lỗi logic, biên, state machine, IPC roundtrip | < 15 giây | Mọi lần save / commit | **CÓ** |
| **T2 — `source_checks` & Policy** | Rò rỉ `unsafe`, vi phạm ADR-0001, API cấm, license, i18n | < 5 giây | Mọi commit & PR | **CÓ** |
| **T3 — Fuzzing (`cargo-fuzz`)** | Crash/panic/OOM/zip-bomb từ dữ liệu độc hại | 1–2 phút (corpus CI) / 2 giờ (nightly) | Corpus trên PR; Fuzz mới hàng đêm | **CÓ** (corpus) |
| **T4 — Visual + UIA Scan** | Màn hình đen, vỡ layout DPI, thiếu contrast, hỏng keyboard/UIA | 2–4 phút | Mọi PR chạm UI / `apps/*` | **CÓ** |
| **T5 — Live Windows VM E2E** | Lỗi cài đặt, sót registry, update `.old` swap, shell crash, quyền UAC | 10–20 phút | Nightly + Pre-release + PR chạm `installer`/`shell` | **CÓ** (Release & Installer PR) |
| **T6 — Perf & Security CI** | Tăng RAM/CPU nền, chậm search/load, phình binary, AV false positive | 10–15 phút | Push `main` + Pre-release | **CÓ** (nếu vượt ngưỡng) |

---

## 2. Chi tiết Từng Tầng Kiểm thử

### Tầng 1 — Pure Unit, Property & Integration Tests
- **Nguyên tắc:** Mọi crate trong `crates/core-domain`, `crates/ipc-proto`, `crates/formats`, `crates/vfs` (pure part), `crates/ui-kit::layout` phải chạy được bằng `cargo xtask check-fast` mà **không mở cửa sổ, không ghi registry thật, không cần admin**.
- **Property-Based Testing (`proptest`):** Áp dụng cho các module nhạy cảm với tổ hợp biên:
  - Chuẩn hóa đường dẫn Windows (`\\?\`, ký tự đặc biệt, trailing dot/space, Unicode surrogate).
  - Kế hoạch đổi tên hàng loạt (`batch_rename::plan`: vòng hoán đổi A→B→A, trùng tên không phân biệt hoa thường).
  - Mô phỏng journal install/rollback với điểm lỗi ngẫu nhiên ở bước `k` trên `N` bước.
  - Bộ giải mã/mã hóa khung gói tin `ipc-proto`.
- **Cross-Crate Integration Tests (`tests/integration/`):**
  - Chạy `indexd` ở chế độ thư mục tạm (temp volume/walk mode) -> kết nối Named Pipe thật -> truy vấn -> xác nhận timeout và đóng pipe sạch.
  - Chạy `preview-host` thật dưới Job Object -> gửi ảnh/PDF/text hợp lệ + file hỏng cố ý -> xác nhận worker chịu lỗi và tự phục hồi.

### Tầng 2 — Architectural `source_checks` (Học từ Arke `source_checks.rs`)
Thay vì chỉ nhắc nhở bằng văn bản trong `AGENTS.md`, `tests/source_checks/` là một bộ Rust test quét toàn bộ cây mã nguồn để thực thi **11 quy tắc tự động**:
1. **ADR-0001 Line Budget:** Mọi file production `.rs` ≤ 500 dòng (warn > 300), ngoại trừ danh sách bảng dữ liệu tĩnh được duyệt.
2. **`unsafe` Boundary Audit:** Cấm `unsafe` xuất hiện trong `crates/core-domain`, `crates/ipc-proto`, `crates/formats`, `crates/ui-kit/src/layout`, `crates/ui-kit/src/theme`. Mọi `unsafe {` trong `platform-win` PHẢI có `// SAFETY:` trong 3 dòng liền trước.
3. **Forbidden Win32 Anti-Patterns:**
   - Cấm `GetMessageW(` so sánh `> 0` (phải dùng `msg::next`).
   - Cấm `std::env::args(` trong `apps/*`, `services/*`, `workers/*` (phải dùng `launch::args()`).
   - Cấm `LoadLibraryW` / `LoadLibraryExW` thiếu `LOAD_LIBRARY_SEARCH_SYSTEM32` cho DLL tùy chọn.
4. **Elevation Safety Audit:** Trong các crate elevated (`installer`, `topbar`, `taskmgr`), cảnh báo/chặn mọi lệnh `std::fs::write`/`remove_*`/`rename` nếu không đi qua `user_fs` hoặc hàm đã đánh dấu `ProgramData`-only.
5. **Installer Manifest Testability:** Đảm bảo `apps/installer` không đưa logic thuần vào file đòi admin manifest mà chưa đăng ký test target độc lập.
6. **i18n Parity & Placeholder Check:** So khớp placeholder (`{}`, `{0}`) giữa tất cả ngôn ngữ (mở rộng `scripts/check-zh-cn.py` và `check-zh-tw.py` của WinRust ra mọi locale).
7. **Shortcut Registry Check:** Cấm hardcode `VK_*` cho hành động người dùng ngoài `shortcuts` registry.
8. **Payload & Target Consistency:** Mọi binary trong `payload.txt` khớp với `PLUGINS` table, `targets()`, và layout installer.
9. **Dependency & License Gate:** Chạy `cargo deny check` (cấm GPL/AGPL, cấm lỗ hổng mức High/Critical, kiểm soát trùng phiên bản crate nặng).
10. **Clean-Room Marker Check:** Chặn bất kỳ header bản quyền `AGPL` / `GPL` nào lọt vào repo.
11. **System Binary Name Collision Check:** Xác nhận `payload.txt` và `Cargo.toml` KHÔNG BAO GIỜ tạo binary trùng tên tiến trình hệ thống Windows (`explorer.exe`, `taskmgr.exe`, `searchhost.exe`, `svchost.exe`).

### Tầng 3 — Fuzzing & Adversarial Testing (Học từ RustyFiles `cargo-fuzz`, Kiến trúc Cross-OS)
> **Lưu ý kỹ thuật sống còn về Toolchain:** `cargo-fuzz` (LibFuzzer + AddressSanitizer) yêu cầu **Rust nightly trên Linux (hoặc macOS)** và **KHÔNG ổn định trên Windows MSVC stable**. Vì vậy mọi parser untrusted BẮT BUỘC đặt trong crate thuần độc lập OS (`core-domain`, `ipc-proto`, `formats`) để chạy 2 chế độ bổ trợ:
> 1. **Windows stable PR CI (`cargo xtask fuzz-corpus`):** Bài test Rust tất định đọc & replay toàn bộ tệp hạt giống/reproducer trong `fuzz/corpus/*` (chạy < 20 giây ngay trên Windows MSVC).
> 2. **Linux CI (`ubuntu-latest` + `rustup toolchain install nightly`):** Chạy `cargo +nightly fuzz run <target>` với LibFuzzer + ASan liên tục mỗi đêm để săn crash/OOM mới.

Thư mục `fuzz/` chứa các target bắt buộc sau:
| Fuzz Target | Bề mặt tấn công | Bất biến bắt buộc (Invariant) |
|---|---|---|
| `archive_zip` | File ZIP lỗi, nested zip, zip bomb, `../../evil` | Không panic, RAM ≤ 64 MB, không thoát thư mục đích |
| `archive_7z_tar` | File 7z/tar/zstd bị cắt cụt hoặc header sai | Không panic, không vòng lặp vô hạn |
| `mft_runs` | NTFS MFT data runs & attribute list biến dạng | Không tràn số học (overflow), không đọc ngoài biên |
| `ipc_frame` | Chuỗi byte ngẫu nhiên gửi vào Named Pipe | Từ chối frame > 4 MB, không panic, đóng kết nối sạch |
| `query_dsl` | Chuỗi tìm kiếm dài/lồng nhau/wildcard dị biệt | Thời gian parse < 1 ms, không ReDoS |
| `journal_ops` | File journal hỏng/thiếu dòng/ký tự điều khiển | Trả `Err` rõ ràng, không xóa nhầm đường dẫn hệ thống |
| `preview_formats` | EXIF, ảnh hỏng, văn bản nhị phân, file Office lỗi | Không panic, tôn trọng giới hạn kích thước & thời gian |
| `rhai_sandbox` | Script Rhai cố gắng vòng lặp vô hạn hoặc vượt quyền | Dừng ngay khi chạm `max_operations`, từ chối mọi quyền chưa khai báo |

- **Trên PR (Windows stable & Linux):** Chạy nhanh toàn bộ `fuzz/corpus/*` qua bài test replay tất định (`cargo xtask fuzz-corpus`, mất < 20 giây) để đảm bảo không tái phát crash cũ ngay trên Windows MSVC.
- **Hàng đêm (Linux Nightly CI — `ubuntu-latest`):** Chạy `cargo +nightly fuzz` mỗi target 15–30 phút với ASan/UBSan, tự tạo issue kèm file reproducer (và thêm vào `fuzz/corpus/`) nếu phát hiện crash mới.

### Tầng 4 — Headless UI, Visual Screenshot & UIA Accessibility Scan
Kết hợp `scripts/shot-all.ps1` (WinRust) + `window-shots.yml` & `uia-scan.yml` (Arke):
1. **Ma trận chụp ảnh tự động (`cargo xtask shots`):**
   - Cửa sổ: `explorer`, `settings`, `taskmgr`, `photoview`, `installer` (chế độ `--preview`), `topbar --preview quick|wifi|start`, `launcher --preview`.
   - Biến thể: Style `win11-light`, `win11-dark`, `oxid` × DPI `100%`, `150%` (và `200%` trên nightly).
   - Kiểm tra tự động:
     - Ảnh không bị đen toàn phần hoặc trong suốt lỗi (nâng cấp `Test-Black` của WinRust).
     - Không có nội dung tràn ra ngoài khung cửa sổ.
     - Tính perceptual diff (SSIM / pixel delta) so với baseline; nếu lệch > ngưỡng cho phép thì gắn báo cáo ảnh trước/sau trực tiếp vào PR để reviewer duyệt.
2. **Windows UI Automation Scan (`cargo xtask uia-scan`):**
   - Kết nối vào cây UIA của từng cửa sổ đang mở.
   - Kiểm tra: (a) Mọi nút tương tác đều có `Name` khác rỗng và `ControlType` hợp lệ; (b) `Tab` / `Shift+Tab` đi vòng qua các control chính mà không kẹt focus; (c) Không có overlay vô hình nuốt toàn bộ vùng click; (d) Bounding rect của control con nằm gọn trong cửa sổ cha.

### Tầng 5 — Live Windows VM E2E Harness (Vá lỗ hổng lớn nhất của WinRust!)
> **Nguyên tắc sống còn:** KHÔNG BAO GIỜ chạy E2E thay đổi Shell/Registry trên máy phát triển chính. Toàn bộ chạy trong **Windows 11 VM sạch có Snapshot/Checkpoint** (Hyper-V hoặc QEMU/KVM trên self-hosted runner; các test không cần thay Shell chạy trực tiếp trên GitHub Actions `windows-latest`).

#### 8 Kịch bản E2E Bắt buộc (`tests/e2e/scenarios/`)
1. **`E2E-01` Full Install -> Smoke -> Uninstall -> Clean State Diff:**
   - Chụp ảnh trạng thái hệ thống trước cài đặt (`HKLM`/`HKCU` keys liên quan, danh sách Services & StartMode, Scheduled Tasks, `%ProgramFiles%`, `%ProgramData%`, Shell value).
   - Chạy `installer.exe install <plugin> --yes`.
   - Assert: exit code == 0, `install.log` không chứa `ERROR`, các tiến trình khởi chạy bình thường.
   - Chạy `installer.exe uninstall <plugin> --yes`.
   - **Assert cốt lõi:** Diff trạng thái hệ thống sau gỡ bỏ so với trước khi cài == **Rỗng (Clean 100%)**.
2. **`E2E-02` Mid-Install Failure -> Atomic Rollback:**
   - Tiêm lỗi (fault injection qua biến môi trường test chỉ bật ở build e2e) tại bước giữa quá trình cài đặt lần đầu.
   - Assert: Installer tự động replay journal rollback, trả hệ thống về nguyên trạng 100%.
3. **`E2E-03` Live Update & Running `.exe` Swap (`.old`):**
   - Cài bản `vN-1` (đang chạy thật), phục vụ bản `vN` đã ký bằng test Ed25519 key trên local HTTP server.
   - Chạy `updater` -> Assert: đổi tên `.old` thành công không lỗi `Access Denied`, xác thực chữ ký reject bản sửa 1 byte, phiên mới khởi chạy đúng version `vN`, lần chạy sau dọn sạch `.old`.
4. **`E2E-04` Shell / Topbar Crash Watchdog Recovery:**
   - Chạy `<brand>-topbar.exe` + `reshell.exe` trong VM -> ép `taskkill /F /IM <brand>-topbar.exe` lặp lại vượt ngưỡng retry.
   - Assert: phát hiện mất bar ≤ 10s, bước khôi phục ≤ 2s (**tổng SLA ≤ 12 giây**), `reshell` tự phục hồi Windows taskbar gốc (`Shell_TrayWnd` thuộc `%SystemRoot%\explorer.exe` hiển thị trở lại, work area trở về bình thường).
5. **`E2E-05` Explorer File Operations End-to-End:**
   - Tạo cây thư mục test (gồm đường dẫn dài > 300 ký tự, tên Unicode tiếng Việt/Nhật/Emoji, tên có dấu chấm cuối `foo.`, file lớn 300 MB).
   - Thực hiện qua UI/CLI tự động: Copy + Pause/Resume + Verify SHA-256 -> Batch Rename vòng tròn -> Compress ZIP/7z -> Extract -> Delete to Recycle Bin -> `Ctrl+Z` Undo -> Empty Recycle Bin.
   - Assert: Nội dung và hash khớp 100%, không rò rỉ handle, không treo UI thread.
6. **`E2E-06` `indexd` Real-Time NTFS + USN Consistency:**
   - Khởi động `indexd` trên volume NTFS test -> tạo/đổi tên/xóa 1,000 file liên tiếp -> truy vấn qua Named Pipe ngay lập tức.
   - Assert: kết quả phản ánh đúng thay đổi trong ≤ 1 giây, độ trễ truy vấn P95 ≤ 50 ms.
7. **`E2E-07` Preview/Video Worker Fault Isolation:**
   - Mở thư mục chứa file video/PDF/ảnh cố tình làm hỏng + file gây OOM.
   - Kích hoạt Quick Look (`Space`) và thumbnail -> tiêm `kill` vào `<brand>-preview-host.exe`.
   - Assert: `<brand>-explorer.exe` vẫn sống và phản hồi mượt, worker tự khởi động lại (< 500 ms) cho file hợp lệ kế tiếp.
8. **`E2E-08` Live Theme Switch, Multi-DPI & Token Boundary:**
   - Khi cửa sổ `explorer`, `settings`, `taskmgr` đang mở -> phát broadcast đổi Light -> Dark -> Light -> đổi DPI -> kiểm tra không crash, không lệch layout.
   - Mở app thường từ tiến trình elevated (`topbar`) -> kiểm tra token của tiến trình con là **Medium Integrity (Non-Elevated)**, không phải Admin.

### Tầng 6 — Performance Regression & Security CI
- **`perf.yml`:**
  - Microbenchmarks (`criterion`) cho: MFT parsing, query matching, ZIP deflate/inflate, batch rename planner, layout solver.
  - Macrobenchmarks (nâng cấp `scripts/bench.ps1`): đo RAM Private Working Set, Idle CPU (ms/s trong 30 giây), thời gian mở thư mục 100K file, kích thước binary từng `.exe` và installer tổng.
  - So sánh với baseline của `main`; báo đỏ nếu regression > +15%.
- **`security-release.yml`:**
  - `cargo audit` + `cargo deny check`.
  - Tạo SBOM (`cargo-cyclonedx` hoặc `cargo-sbom`).
  - Quét VirusTotal API tự động cho các bản release candidate (học từ Arke `virustotal.yml`) và đính kèm báo cáo vào Release Notes.

---

## 3. Giao diện Thống nhất `tools/xtask`

Thay vì nhớ hàng chục lệnh `.ps1` và `.py` rời rạc, mọi kiểm thử đi qua **1 cổng lệnh duy nhất**:

```powershell
# Vòng lặp nhanh khi đang code (< 15 giây)
cargo xtask check-fast                 # pure unit tests + source_checks + ADR-0001 check

# Kiểm tra đầy đủ trước khi mở PR (Windows stable)
cargo xtask check                      # clippy -D warnings + toàn bộ tests + cargo-deny + fuzz corpus replay

# Chạy LibFuzzer thật trên Linux CI / WSL2 (nightly Rust + ASan)
cargo +nightly fuzz run ipc_frame -- -max_total_time=120

# Kiểm tra giao diện & accessibility
cargo xtask shots --styles win11-light,win11-dark,oxid --dpi 100,150
cargo xtask uia-scan

# Chạy bộ E2E trên Windows VM sạch (checkpoint -> run -> revert)
cargo xtask e2e-vm --suite all         # hoặc --suite explorer,installer

# Đo hiệu năng & so sánh baseline
cargo xtask bench --compare main
```
