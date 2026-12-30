---
name: winrust-windows-gotchas-and-elevation
description: >-
  Checklist phòng tránh các bẫy Win32 thực chiến và bảo mật tiến trình chạy quyền
  cao (Administrator/SYSTEM) đúc kết từ WinRust: MSIX HKCU ảo hóa, `trust_env()`,
  `user_fs`/`as_user`, `LOAD_LIBRARY_SEARCH_SYSTEM32`, `PSModulePath`, `curl.exe -q`,
  `GetMessageW`, `std::env::args()` UTF-16, `FreeConsole()`, `\\?\` paths và `hold_mta()`.
  Kích hoạt khi viết code Win32, tiến trình elevated, spawn process hoặc xử lý file path.
---

# WinRust Windows Gotchas & Elevation Hygiene

Tập hợp các lỗi thực tế đắt giá từng xảy ra trên Windows production trong WinRust. Chi tiết đầy đủ nằm tại [gotchas.md](./references/gotchas.md).

## 1. Bảo mật tiến trình Elevated (Admin / SYSTEM)

Mọi binary chạy quyền cao (`installer`, `topbar`, `taskmgr`, hoặc helper elevated) PHẢI tuân thủ:

- **Làm sạch môi trường đầu `main()`:** Gọi `trust_env()` ngay khi khởi động — nếu không, `SystemRoot`, `ProgramFiles` hoặc `COR_PROFILER` của user có thể điều hướng code chạy dưới quyền admin.
- **PowerShell & `curl.exe`:**
  - Khi gọi PowerShell cho tác vụ nội bộ, luôn ép `PSModulePath` về `system_modules()`.
  - Khi gọi `curl.exe`, luôn đặt `-q` làm đối số đầu tiên để nó không đọc `.curlrc` của người dùng.
- **Tải DLL an toàn:** Mọi DLL tùy chọn phải nạp với cờ `LOAD_LIBRARY_SEARCH_SYSTEM32` (không nạp tên trần theo `PATH` của user).
- **Ghi vào User Profile:** Không dùng `std::fs` trực tiếp lên `%APPDATA%` / `%LOCALAPPDATA%` / Desktop / Documents (nguy cơ junction/symlink leo thang đặc quyền). Dùng `user_fs` hoặc `launch::as_user`; **không bao giờ gọi COM hoặc load DLL bên trong closure `user_fs::run`**. Vùng `%ProgramData%` mới dùng `std::fs`.
- **Mở app người dùng từ elevated:** Không gọi `runas` trần lên file user có thể ghi; dùng copy có token user để UAC luôn hỏi thật.

## 2. MSIX HKCU Registry Virtualization

Nếu shell chạy bên trong một app đóng gói (MSIX), mọi thao tác ghi/đọc `HKCU` (kể cả qua UAC) đi vào **bản sao riêng tư** mà phiên đăng nhập thật không bao giờ thấy (`HKLM` vẫn là thật):

- Khởi chạy installer (`install`, `update`) qua `explorer.exe` (hoặc shortcut/`.bat` qua `explorer.exe`).
- Khi installer chạy elevated bởi tài khoản admin khác, xác định đúng SID người dùng thật để ghi `HKU\<SID>`.

## 3. Bảy bẫy Win32 bắt buộc tránh

1. **Không viết `GetMessageW(..) > 0`:** Hộp thoại UAC có thể làm một lần gọi trả `-1` và kết thúc đột ngột vòng lặp thông điệp. Luôn bọc qua helper `msg::next()`.
2. **Không dùng `std::env::args()`:** Tên file Windows chứa unpaired UTF-16 surrogate sẽ gây panic. Luôn dùng `launch::args()` dựa trên `OsString`.
3. **Không dùng `SetTimer(15/16ms)` cho animation:** Đồng bộ theo khung hình màn hình (`frames::next`) để tránh ngốn pin và CPU nền.
4. **Dọn stdio sau `FreeConsole()`:** Tiến trình console gọi `FreeConsole()` sẽ giữ handle đã đóng làm std handle, khiến mọi `Command::spawn()` con lỗi `os error 6 (Invalid handle)`. Gọi `detach_console()` một lần hoặc gán `Stdio::null()`. Không nuốt lỗi bằng `let _ =`.
5. **Đường dẫn dài & tên dị biệt:** Không dùng `dir.join(name)` cho thao tác file có thể gặp tên `foo.`, `nul`, hoặc dài > 260 ký tự — dùng đường dẫn chuẩn hóa `\\?\` (`exact.rs` pattern).
6. **COM/WinRT trên worker thread:** Giữ apartment bằng `hold_mta()` thay vì gọi cặp `CoInitializeEx`/`CoUninitialize` ngắn hạn (tránh unload DLL chứa WinRT factory đang được luồng khác dùng).
7. **Thay thế `.exe` đang chạy:** Không xóa đè trực tiếp; đổi tên file đang chạy sang `<name>.exe.old`, chép bản mới vào và dọn `.old` ở lần chạy kế tiếp.

## Kiểm tra & Xác minh

- Rà soát code mới theo từng mục trong [gotchas.md](./references/gotchas.md) trước khi merge.
- Khi dự án có `tests/source_checks`, đảm bảo các rule (`GetMessageW > 0`, `std::env::args(`, `LOAD_LIBRARY_SEARCH_SYSTEM32`) được kiểm tra tự động.
