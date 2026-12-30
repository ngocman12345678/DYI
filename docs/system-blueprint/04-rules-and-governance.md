# 04. Bộ Quy tắc Kỹ thuật & Quản trị (Engineering Rules)

> **Hướng dẫn sử dụng:** Đây là **12 bộ luật sắt** áp dụng bắt buộc cho cả lập trình viên lẫn AI Coding Agents. Bạn có thể nhúng trực tiếp file này vào `AGENTS.md` hoặc system rules của dự án riêng. Mọi ngoại lệ đều phải có **ADR (Architecture Decision Record)** được phê duyệt.

---

## Rule 1 — Kỷ luật Kích thước Module (ADR-0001 Strict)
- **MUST:** Mọi file `.rs` sản xuất (không tính khối `#[cfg(test)]`) phải hướng tới **≤ 300 dòng** và **KHÔNG BAO GIỜ vượt 500 dòng**.
- **MUST:** Khi một file vượt 300 dòng, phải tìm *seam trách nhiệm thật* (deep module: gom state + hành vi đi cùng nhau) để tách thành thư mục con (`feature/mod.rs` + các submodule nhỏ).
- **MUST NOT:** Không ép dòng, xóa dòng trống, hoặc cắt cơ học một hàm dài thành nhiều wrapper rỗng chỉ để lách bộ đếm dòng.
- **Ngoại lệ duy nhất (phải khai báo tường minh trong config CI):** Bảng dữ liệu tĩnh/sinh tự động (`emoji_data.rs`, `tables.rs`) hoặc FFI struct bindings nguyên khối mà việc tách sẽ làm rộng `pub(crate)` không cần thiết.

## Rule 2 — Cách ly Tuyệt đối `unsafe` (`unsafe` Quarantine)
- **MUST:** Bật `#![forbid(unsafe_code)]` ở đầu `lib.rs` của mọi crate thuần logic (`core-domain`, `ipc-proto`, `formats`, `vfs` core, `ui-kit::layout`, `ui-kit::theme`).
- **MUST:** Toàn bộ lời gọi Win32/COM/FFI mới PHẢI đặt trong `crates/platform-win` và phơi bày API Rust an toàn (dùng RAII `Drop` cho `HANDLE`/`HWND`/`HDC`/`HGDIOBJ`).
- **MUST:** Mọi khối `unsafe { ... }` đều bắt buộc có dòng comment `// SAFETY: ...` ngay phía trên giải thích *bất biến (invariant)* nào đảm bảo đoạn code không gây Undefined Behavior.
- **MUST NOT:** Không thêm `unsafe` mới vào `apps/*` trừ khi là entry point WndProc mỏng và đã được allowlist trong `source_checks`.

## Rule 3 — Bản quyền & Clean-Room tuyệt đối (License Hygiene)
- **MUST:** Toàn bộ mã nguồn mới phát hành dưới giấy phép nhất quán (`MIT OR Apache-2.0`).
- **MUST NOT:** **CẤM TUYỆT ĐỐI** sao chép, dịch sát dòng, hoặc tái sử dụng mã nguồn từ **Arke (AGPL-3.0)** hay bất kỳ repo GPL/AGPL nào khác.
- **MUST:** Khi học một ý tưởng kiến trúc từ dự án tham khảo, phải viết **Clean-Room Spec** (chỉ mô tả yêu cầu chức năng & hợp đồng giao diện), đóng mã nguồn tham khảo lại, rồi tự triển khai mới hoàn toàn.
- **MUST:** Mọi crate bên thứ ba thêm vào `Cargo.toml` phải vượt qua `cargo deny check licenses` (chỉ chấp nhận permissive licenses: MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0).

## Rule 4 — Pure-Core-First (Tách Logic khỏi Windows UI)
- **MUST:** Mọi tính toán không cần Win32 handle (layout, hit-test, ranking, đường dẫn, batch rename plan, copy schedule, journal ops, shortcut conflict, theme contrast, gesture math) PHẢI viết dưới dạng hàm thuần có unit test chạy độc lập.
- **MUST:** Tách rõ *State/Reducer* (thuần, dễ test) và *Win32 Effect/Paint* (mỏng, gọi `platform-win`).
- **MUST NOT:** Không viết logic nghiệp vụ trực tiếp trong nhánh `match msg` của `WndProc`.

## Rule 5 — Journal-Before-Mutate & Khả năng Hoàn tác (Reversibility)
- **MUST:** Trước mọi thay đổi lên hệ thống Windows (Registry, Service, Scheduled Task, IFEO, Shell, File Association, Startup), trình cài đặt PHẢI ghi giá trị gốc (hoặc trạng thái "vốn không tồn tại") vào journal trên đĩa trước.
- **MUST:** Mỗi thao tác `install_*` phải có hàm `uninstall_*` đối xứng kiểm thử được; cài đặt thất bại giữa chừng trên lần cài mới PHẢI tự rollback ngay.
- **MUST NOT:** Không bao giờ dùng chiến lược "xóa đè `.exe` đang chạy". Phải giữ cơ chế đổi tên sang `.old`, đặt bản mới vào và dọn `.old` ở lần chạy kế tiếp.

## Rule 6 — Vệ sinh Đặc quyền & Bảo mật Tiến trình Elevated
- **MUST:** Mọi binary chạy elevated (`installer`, `topbar`, `taskmgr`) PHẢI gọi `platform_win::security::trust_env()` ngay đầu `main()`.
- **MUST:** Mọi thao tác đọc/ghi/xóa trong user profile (`%APPDATA%`, `%LOCALAPPDATA%`, Desktop, Documents) từ tiến trình elevated PHẢI đi qua `user_fs` hoặc `launch::as_user` để chống tấn công Junction/Symlink leo thang đặc quyền. **Không bao giờ gọi COM hoặc load DLL bên trong closure `user_fs::run`.**
- **MUST:** Tải DLL hệ thống tùy chọn bằng `LOAD_LIBRARY_SEARCH_SYSTEM32` (không tải tên trần theo `PATH`); gọi PowerShell với `PSModulePath = launch::system_modules()`; gọi `curl.exe` luôn đặt `-q` đầu tiên để không đọc `.curlrc` của người dùng.
- **MUST:** Khởi chạy ứng dụng người dùng từ tiến trình elevated bằng token phiên người dùng đăng nhập (không thừa kế quyền admin); `runas` phải luôn hiển thị hộp thoại UAC thật.
- **MUST NOT:** Không bao giờ bypass UAC, không tin biến môi trường user (`SystemRoot`, `ProgramFiles`, `COR_PROFILER`), và không đọc/ghi HKCU thật từ tiến trình bị ảo hóa trong MSIX sandbox.

## Rule 7 — Bẫy Win32 Bắt buộc Tránh (WinRust Proven Gotchas)
Các quy tắc này được kiểm tra tự động bởi `tests/source_checks`:
1. **Cấm `GetMessageW(..) > 0`:** Phải dùng `platform_win::window::msg::next()`, vì UAC prompt có thể làm `GetMessageW` trả `-1` và kết thúc đột ngột vòng lặp thông điệp.
2. **Cấm `std::env::args()`:** Phải dùng `platform_win::launch::args()` (dùng `OsString`/UTF-16), vì tên file Windows chứa unpaired UTF-16 surrogate sẽ làm `std::env::args()` panic.
3. **Cấm `SetTimer(15/16ms)` cho animation:** Phải đồng bộ theo khung hình màn hình (`frames::next`) để tránh tốn pin/CPU nền.
4. **Cấm `FreeConsole()` mà không dọn std handles:** Phải gọi `detach_console()` hoặc gán null stdio cho tiến trình con để tránh lỗi `os error 6 (Invalid handle)`.
5. **Không dùng `dir.join(name)` cho thao tác file tên dị biệt:** Phải dùng đường dẫn chuẩn hóa `\\?\` (extended-length / verbatim path) cho file dài > 260 ký tự hoặc kết thúc bằng dấu chấm/tên thiết bị (`nul`, `foo.`).
6. **Không hardcode Windows build number cho hành vi Shell:** Phải thăm dò theo capability / window style (ví dụ kiểm tra `WS_EX_NOREDIRECTIONBITMAP` trên `Progman`).
7. **Cấm đặt tên binary trùng tiến trình hệ thống Windows:** Tuyệt đối không xuất binary mang tên `explorer.exe`, `taskmgr.exe`, `searchhost.exe`, `svchost.exe` (tránh vòng lặp IFEO Debugger trên `taskmgr.exe` và xung đột nhận diện `Shell_TrayWnd` PID trên `explorer.exe`).

## Rule 8 — Đầu vào Không tin cậy & Cách ly Tiến trình (Untrusted Input)
- **MUST:** Mọi parser đọc file từ đĩa/mạng (archive, image, EXIF, PDF, Office, text preview, IPC packet, Rhai script) PHẢI đặt giới hạn cứng: max depth, max decompressed ratio (chống zip bomb), max memory, max timeout.
- **MUST:** Mọi parser untrusted mới PHẢI nằm ở crate thuần không phụ thuộc Win32 để chạy **`cargo +nightly fuzz` (LibFuzzer + ASan) trên Linux CI**, kèm seed corpus trong `fuzz/corpus/` và bài test replay corpus chạy trực tiếp trên Windows stable CI.
- **MUST:** Decode media nặng / định dạng phức tạp PHẢI chạy trong worker process (`<brand>-preview-host.exe` / `<brand>-video-host.exe`) có Job Object giới hạn RAM.

## Rule 9 — Kiểm tra Kiến trúc Tự động (`source_checks`)
- **MUST:** Bất kỳ quy tắc kỹ thuật nào đã từng gây bug thực tế hoặc mang tính sống còn PHẢI được mã hóa thành test trong `tests/source_checks/` ngay trong PR sửa lỗi đó.
- **MUST NOT:** Không tắt, comment-out, hoặc thêm ngoại lệ tùy tiện vào `source_checks` hay `clippy` để "cho qua CI".

## Rule 10 — Đa ngôn ngữ, Phím tắt & Thẩm mỹ Giao diện
- **MUST:** Mọi chuỗi hiển thị cho người dùng đi qua hệ thống i18n tập trung (`t!`/`tf!` kế thừa nền 15 ngôn ngữ & 15 style của WinRust, có kiểm tra placeholder/parity trên CI); trong unit test dùng locale cố định (`lang!()`/`en!()`) để test tất định.
- **MUST:** Mọi phím tắt cấu hình được phải đăng ký qua `shortcuts` registry trung tâm, có kiểm tra xung đột (không hardcode `VK_*` rải rác).
- **MUST:** Mọi cửa sổ phải khai báo Per-Monitor DPI Awareness V2, hỗ trợ đổi theme Light/Dark nóng (live broadcast) không cần khởi động lại, và điều hướng được bằng bàn phím + đọc được bởi Windows UI Automation (UIA).

## Rule 11 — Ngân sách Dependency & Binary
- **MUST:** Trước khi thêm một crate mới vào `Cargo.toml`, phải kiểm tra: (a) `core-domain` hoặc `platform-win` đã có chưa? (b) Win32 API chuẩn có làm được với < 50 dòng code an toàn không? (c) Crate kéo theo bao nhiêu transitive dependencies?
- **MUST:** Tổng số package trong `Cargo.lock` giữ **≤ 550**. Mọi thay đổi làm tăng > 20 crates hoặc tăng binary > 1 MB phải giải trình trong PR.

## Rule 12 — Kỷ luật Kiểm chứng & Trung thực (Verification Honesty)
- **MUST:** Không bao giờ đánh dấu một tính năng là "Hoàn thành / Production-ready" nếu chưa chạy kiểm thử tương ứng. Mọi PR và Roadmap bắt buộc gắn trạng thái chính xác:
  - `[built]`: Chỉ biên dịch pass.
  - `[pure-tested]`: Chỉ chạy unit/property test logic thuần.
  - `[visual-uia-verified]`: Đã chụp ảnh Light/Dark + DPI + quét UIA pass.
  - `[e2e-vm-passed]`: Đã chạy kịch bản E2E đầy đủ trên Windows VM sạch.
  - `[hardware-verified]`: Đã xác minh trên máy thật (multi-monitor, touchpad, sleep/wake, GPU).
- **MUST NOT:** AI Agent tuyệt đối KHÔNG được tự chạy lệnh thay đổi hệ thống live của lập trình viên (`install`, `uninstall`, `topbar`, `rs --serve`, `explorer --desktop`) nếu người dùng không yêu cầu tường minh.
