# 02. Quản trị Rủi ro & Kế hoạch Dự phòng (Risk Register)

> Tài liệu này nhận diện trước các rủi ro chí mạng có thể làm đổ vỡ dự án khi kết hợp tinh hoa của **WinRust**, **RustyFiles** và **Arke**, kèm dấu hiệu cảnh báo sớm, biện pháp phòng ngừa và phương án rollback.

---

## 1. Ma trận Tổng quan Rủi ro

| ID | Nhóm rủi ro | Rủi ro cụ thể | Xác suất | Tác động | Mức độ |
|---|---|---|:---:|:---:|:---:|
| **R-01** | Pháp lý | Nhiễm giấy phép **AGPL-3.0** từ Arke vào codebase MIT/Apache-2.0 | Trung bình | **Chí mạng** | 🔴 P0 |
| **R-02** | Kiến trúc UI | Bị cám dỗ chuyển sang fork GPUI (950+ crates, 131 patches) làm mất bản sắc gọn nhẹ | Cao | **Rất cao** | 🔴 P0 |
| **R-03** | Hệ thống Windows | Thay đổi Shell/Registry làm hỏng máy người dùng (mất taskbar, không mở được Settings, hỏng HKCU do MSIX) | Trung bình | **Chí mạng** | 🔴 P0 |
| **R-04** | Bảo mật | Leo thang đặc quyền (EoP) qua junction/symlink, DLL hijacking hoặc env injection trong tiến trình elevated | Trung bình | **Chí mạng** | 🔴 P0 |
| **R-05** | Bộ nhớ & Input | 7,507 khối `unsafe` rải rác + parser file/video/archive untrusted gây UB, crash hoặc RCE | Cao | **Rất cao** | 🔴 P0 |
| **R-06** | Nợ kỹ thuật | Phình file monolith khi thêm tính năng (vết xe đổ `folder_view.rs` 20,998 dòng của RustyFiles) | Cao | Cao | 🟠 P1 |
| **R-07** | Kiểm thử | Tiếp tục sa vào vùng mù *"built, tests; not run on a live system"* dẫn đến bug nghiêm trọng khi release | Rất cao | Cao | 🟠 P1 |
| **R-08** | Windows Internals | Microsoft đổi hành vi undocumented (Win11 24H2/25H2 UCPD, Raised Desktop `Progman`, CloudStore, `Shell_TrayWnd`) | Cao | Cao | 🟠 P1 |
| **R-09** | Phân phối & Trust | Windows SmartScreen / Defender chặn exe chưa ký hoặc báo nhầm malware (đặc biệt vì can thiệp IFEO/Shell/MFT) | Rất cao | Cao | 🟠 P1 |
| **R-10** | Tiến độ & Scope | Tham lam làm mọi thứ cùng lúc (Rewrite từ đầu + thêm mọi tính năng của cả 3 dự án) dẫn đến bỏ dở | Cao | Rất cao | 🟠 P1 |

---

## 2. Phân tích Chi tiết & Phương án Ứng phó

### 🔴 R-01: Nhiễm bản quyền AGPL-3.0 (Legal Contamination)
- **Bối cảnh:** WinRust dùng `MIT OR Apache-2.0` (`LICENSE-MIT` / `LICENSE-APACHE`, kèm thông báo `ANTHROPIC-AI-TRAINING-REFUSAL.md` cần lưu ý về chính sách quản trị nếu fork trực tiếp), RustyFiles dùng `MIT`, nhưng **Arke dùng `AGPL-3.0`**. Nếu bất kỳ lập trình viên hoặc AI Agent nào sao chép trực tiếp file, hàm, hoặc dịch sát từng dòng từ Arke vào dự án, toàn bộ hệ thống có nguy cơ bị ràng buộc pháp lý phải mở nguồn theo AGPL-3.0.
- **Dấu hiệu sớm:** PR chứa cấu trúc hàm, tên biến hoặc comment giống hệt mã nguồn Arke; hoặc `Cargo.toml` kéo vào crate phụ thuộc GPL/AGPL.
- **Phòng ngừa (Preventive):**
  1. Áp dụng quy trình **Clean-Room Specification** (xem `04-rules-and-governance.md` và skill `clean-room-adaptation`): chỉ ghi lại *yêu cầu hành vi & giao diện* bằng ngôn ngữ tự nhiên, sau đó tự thiết kế và viết mã mới hoàn toàn.
  2. Chặn tự động trong CI bằng `cargo deny check licenses` (allowlist chỉ cho `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`).
  3. Cấm mở repo Arke làm nguồn copy-paste trong cùng phiên AI coding.
- **Ứng phó (Contingency):** Nếu phát hiện vi phạm, `git revert` ngay commit vi phạm, viết lại hoàn toàn từ spec sạch bởi người/phiên khác, và ghi log kiểm toán vào lịch sử repo.

### 🔴 R-02: Bẫy Kiến trúc GPUI Fork & Dependency Bloat
- **Bối cảnh:** RustyFiles và Arke có UI đẹp nhờ GPUI nhưng trả giá rất đắt: ~940–958 crates trong `Cargo.lock`, hàng trăm KB–MB code vendored/patch (`131 .patch` files ở Arke), thời gian biên dịch dài và RAM tiêu thụ lớn.
- **Dấu hiệu sớm:** `Cargo.lock` vượt 550 packages; thời gian clean build tăng gấp đôi; RAM nền của Explorer vượt 80 MB.
- **Phòng ngừa:**
  1. Giữ kiến trúc **Native Win32 + Direct2D/DirectWrite + `rust-glass` (tùy chọn)** của WinRust, chỉ trừu tượng hóa lại tầng `ui-kit` cho sạch và dễ test.
  2. Đặt ngân sách dependency cứng trong CI (`xtask check-deps`: cảnh báo > 500 crates, chặn > 550 crates trừ khi có ADR phê duyệt).
- **Ứng phó:** Nếu cần rich custom rendering cho một component đặc thù (như Quick Look hoặc Canvas), dùng GPU pipeline nhỏ gọn (`wgpu`/`d2d`) trong tiến trình/module cô lập thay vì thay cả UI framework toàn dự án.

### 🔴 R-03: Hỏng Hệ thống Windows khi Cài đặt / Thay thế Shell
- **Bối cảnh:** WinRust can thiệp sâu vào `Winlogon\Shell`, IFEO Debugger (`taskmgr.exe`), dịch vụ `WSearch`, `HKCU`/`HKLM` và ẩn taskbar. Lỗi trong `src/install/` hoặc shell chạy trong sandbox MSIX (ghi nhầm HKCU ảo) có thể khiến người dùng mất desktop/taskbar sau khi reboot.
- **Dấu hiệu sớm:** `install.log` xuất hiện warning không giải thích được; E2E uninstall để sót key registry hoặc service chưa trả trạng thái cũ.
- **Phòng ngừa:**
  1. Bắt buộc **Journal-Before-Mutate**: ghi giá trị cũ vào `%ProgramFiles%\<App>\journal\<plugin>.txt` trước mọi ghi nhận hệ thống.
  2. Mọi chế độ thay thế Shell PHẢI đi kèm **Watchdog khôi phục** (tương tự `reshell` + `topbar --restore`): nếu shell/bar crash 3 lần liên tiếp hoặc mất quá **10 giây**, tự thực thi restore trong **≤ 2 giây** (tổng SLA khôi phục **≤ 12 giây**) để trả lại `explorer.exe` và taskbar mặc định.
  3. **Cấm tuyệt đối đặt tên binary trùng tiến trình hệ thống Windows** (`explorer.exe`, `taskmgr.exe`, `searchhost.exe`, `svchost.exe`): đặt trùng `taskmgr.exe` sẽ gây vòng lặp đệ quy vô hạn với IFEO Debugger; đặt trùng `explorer.exe` phá vỡ kiểm tra PID của `Shell_TrayWnd` và `session.rs`.
  4. Chế độ **Try Mode (Trial)** chạy thử không ghi registry cho người dùng mới.
  5. Kiểm thử E2E trên VM snapshot kiểm chứng **System State Diff == 0** sau chu trình `install -> uninstall`.
- **Rollback khẩn cấp:** Cung cấp lệnh CLI độc lập `app-launcher rollback --yes` và `emergency-restore.cmd` chạy được từ Safe Mode / WinRE để trả nguyên trạng `Shell = explorer.exe`, xóa IFEO và bật lại dịch vụ chuẩn.

### 🔴 R-04: Leo thang Đặc quyền (Elevation & Security Boundaries)
- **Bối cảnh:** Một số tiến trình (`installer`, `topbar`, `taskmgr`, `indexd`) chạy quyền Administrator hoặc SYSTEM nhưng tương tác với file/môi trường của user thường.
- **Dấu hiệu sớm:** Code trong crate elevated gọi thẳng `std::fs::write` vào `%APPDATA%` / `%LOCALAPPDATA%`, gọi `ShellExecute("runas")`, hoặc gọi `LoadLibraryW` không có cờ `LOAD_LIBRARY_SEARCH_SYSTEM32`.
- **Phòng ngừa:**
  1. Tự động kiểm tra trong `source_checks`: cấm gọi `std::fs` trực tiếp trên đường dẫn user profile trong các crate elevated; bắt buộc đi qua `platform_win::user_fs` và `launch::as_user`.
  2. Gọi `platform_win::security::trust_env()` ở dòng đầu tiên của `main()` mọi binary elevated; gán `PSModulePath = launch::system_modules()` khi gọi PowerShell, truyền `-q` đầu tiên cho `curl.exe` (chống đọc `.curlrc` của user), và **không bao giờ gọi COM hay load DLL bên trong closure `user_fs::run`**.
  3. Phân tách đặc quyền (Privilege Separation): chỉ `indexd` (đọc raw NTFS MFT) và `installer` cần quyền cao; **File Explorer, Preview Host, Settings, PhotoView luôn chạy quyền User thường (Medium Integrity)**.
- **Ứng phó:** Thu hồi ngay bản dev/release bị phát hiện lỗ hổng qua cơ chế signed update và phát hành bản vá khẩn.

### 🔴 R-05: Rủi ro `unsafe` rải rác & Đầu vào Không tin cậy (Untrusted Files)
- **Bối cảnh:** WinRust hiện có 7,507 khối `unsafe` (riêng `rust-explorer` có 1,905). Đồng thời khi mở rộng tính năng đọc ZIP/7z/tar, EXIF, Office, PDF, video thumbnail, bề mặt tấn công từ file tải trên mạng tăng mạnh.
- **Dấu hiệu sớm:** Xuất hiện `unsafe` mới trong crate logic/parser; crash không giải thích được khi mở thư mục chứa file lỗi/lạ.
- **Phòng ngừa:**
  1. **Cô lập 2 lớp:**
     - *Cô lập biên dịch:* Cấm `unsafe` (`#![forbid(unsafe_code)]`) trong `core-*`, `formats`, `archive`, `ui-model`; mọi Win32 FFI gom về `platform-win` với comment `// SAFETY:` bắt buộc.
     - *Cô lập tiến trình:* Mọi decode media/PDF/Office/thumbnail lạ chạy trong `preview-host` / `video-host` với Job Object giới hạn RAM (ví dụ 256 MB), CPU và timeout (3–5 giây).
  2. **Fuzzing bắt buộc (Cross-OS):** Mọi parser nhị phân/văn bản mới phải nằm ở crate pure không phụ thuộc Windows để chạy **`cargo +nightly fuzz` (LibFuzzer + ASan) trên Linux CI** (vì `cargo-fuzz` không ổn định trên Windows MSVC) VÀ có bài test **corpus replay tất định chạy thẳng trên Windows stable CI**.

### 🟠 R-06: Nợ cấu trúc & Monolith Regression
- **Bối cảnh:** Khi phát triển nhanh (đặc biệt với AI Agent), rất dễ nhồi thêm hàm vào file sẵn có thay vì tách seam sạch, dẫn đến file nhiều nghìn dòng như `folder_view.rs` (20,998 dòng).
- **Phòng ngừa:** Giữ nguyên và tự động hóa **ADR-0001** (warn > 300 dòng, fail PR > 500 dòng). Áp dụng nguyên tắc *Deep Modules* (tách theo seam trách nhiệm thật, không cắt cơ học thành wrapper rỗng).

### 🟠 R-07: Vùng mù Kiểm thử ("Compiled ≠ Works")
- **Bối cảnh:** Trong `ROADMAP.md` của WinRust, phần lớn tính năng mới chỉ được đánh dấu *"built, tests; not run on a live system"*. Khi hệ thống phình lớn, bug tích tụ sẽ bùng nổ ở máy người dùng.
- **Phòng ngừa:** Thiết lập 6 tầng kiểm thử (xem `06-testing-and-e2e-strategy.md`), đặc biệt là tầng **Visual/UIA CI** cho mọi PR giao diện và **VM Live E2E** cho mỗi milestone/release.

### 🟠 R-08: Microsoft Thay đổi Windows Internals (24H2 / 25H2+)
- **Bối cảnh:** Windows 11 24H2+ đã thay đổi UCPD (chặn sửa file association trực tiếp), Raised Desktop (`WS_EX_NOREDIRECTIONBITMAP` trên `Progman`), và định dạng CloudStore.
- **Phòng ngừa:**
  1. Phát hiện hành vi theo **capability / window style** (như cách `rs-wallpaper` kiểm tra `WS_EX_NOREDIRECTIONBITMAP` thay vì hardcode số build Windows).
  2. Cô lập mọi undocumented API vào module `platform_win::undocumented` có feature flag, fallback an toàn và probe test riêng chạy trên Windows Insider VM.

### 🟠 R-09: SmartScreen & Antivirus False Positives
- **Bối cảnh:** Phần mềm tự thay thế Task Manager (IFEO), ẩn Taskbar, đọc raw NTFS volume (`\\.\C:`) và đóng gói nhiều `.exe` trong 1 installer rất dễ bị AV heuristic gắn cờ nhầm.
- **Phòng ngừa:**
  1. Không dùng packer/obfuscator mờ ám; biên dịch sạch, reproducible build, kèm PDB/manifest minh bạch.
  2. Tích hợp `virustotal.yml` (học từ Arke) quét artifact trước khi công bố release; gửi mẫu false-positive cho Microsoft Security Intelligence trước khi đẩy stable.
  3. Lập kế hoạch mua Code Signing Certificate (OV/EV hoặc SignPath miễn phí cho OSS) trước khi ra bản v1.0.

### 🟠 R-10: Rewrite Syndrome & Scope Creep
- **Bối cảnh:** Đập toàn bộ 356K dòng WinRust đi viết lại từ trang giấy trắng sẽ mất 12–18 tháng trước khi có sản phẩm dùng được.
- **Phòng ngừa:** Áp dụng chiến lược **Strangler Fig (Cải tạo từng phần có kiểm soát)**: giữ sản phẩm luôn build & chạy được ở mọi tuần; xây rào chắn (`Phase 0`) -> trích xuất `platform-win` + `core-*` từng module (`Phase 1`) -> dựng E2E (`Phase 2`) -> mở rộng tính năng (`Phase 3–5`).
