---
name: winrust-shell-internals-and-hdd-io
description: >-
  Hướng dẫn chuyên sâu về Windows Shell internals (Windows 10 22H2 → Windows 11 24H2/25H2:
  Raised Desktop `Progman`, `UCPD.sys`, `TaskbarCreated`, UIPI, `WH_KEYBOARD_LL`, scoped
  `SetWinEventHook`, COM apartments) và tối ưu Disk I/O theo từng ổ đĩa vật lý
  (NVMe/SSD/HDD, `$MFT`, `IoPriorityHintVeryLow`, thumbnails). Kích hoạt khi chạm shell,
  desktop overlay, wallpaper, dock/bar, tray, WinEvent hook hoặc quét/đọc ổ đĩa.
---

# WinRust Shell Internals & Physical-Disk I/O

Đúc kết thực chiến từ WinRust cho Windows 10 22H2 (19045) và Windows 11 22H2–25H2 (22621–26200). Tài liệu gốc đầy đủ:
- [windows-internals-and-hdd.md](./references/windows-internals-and-hdd.md)
- [architecture.md](./references/architecture.md)

## Phần 1 — Shell, DWM, UIPI & Windows 11 24H2+

- **Phát hiện theo capability, không hardcode build number** (trừ các bảng IID/vtable undocumented cần `(build, UBR)` qua `ntdll!RtlGetVersion` + `UBR`):
  - **Raised Desktop (`WS_EX_NOREDIRECTIONBITMAP` trên `Progman`):** Cửa sổ wallpaper/overlay dưới desktop phải là `WS_EX_LAYERED` (`LWA_ALPHA = 0xFF`) `WS_CHILD | WS_CLIPSIBLINGS` của `Progman`, đặt ngay dưới `SHELLDLL_DefView`, giữ Z-order bằng `SetWinEventHook` giới hạn đúng PID của Explorer. Giữ nhánh `WorkerW` cũ cho Win10 / Win11 <= 23H2.
- **Kiểm tra `Shell_TrayWnd` đúng PID:** Duyệt `FindWindowExW` và chỉ tin `Shell_TrayWnd` có PID khớp shell (`GetShellWindow()` owner hoặc `%SystemRoot%\explorer.exe`), không dùng `FindWindowW` trần.
- **Khôi phục sau Explorer restart:** Đăng ký `RegisterWindowMessageW("TaskbarCreated")`, cho phép qua UIPI (`ChangeWindowMessageFilterEx` cùng `WM_COPYDATA`, `WM_DROPFILES`, `WM_COPYGLOBALDATA`), và làm mới mọi COM proxy, hook, taskbar state khi nhận sự kiện.
- **Kiểm tra cửa sổ thực sự hiển thị:** Luôn kiểm tra đồng thời `IsWindowVisible` và `DWMWA_CLOAKED == 0`; lọc bỏ lớp cửa sổ tạm `ForegroundStaging`.
- **`WH_KEYBOARD_LL` siêu nhẹ:** Phải trả về rất nhanh dưới `LowLevelHooksTimeout` (~1s). Cấm lock lâu, cấm I/O, cấm COM trong hook — chỉ đẩy sự kiện vào `try_send` channel rồi return.
- **Chờ sự kiện thay vì polling & scope hook:** Dùng `WaitForMultipleObjects`, `MsgWaitForMultipleObjectsEx` (≤ 63 handle), `FindFirstChangeNotificationW`, `SetWinEventHook(..., idProcess = explorer_pid, ..., WINEVENT_OUTOFCONTEXT)` thay vì `idProcess = 0` toàn hệ thống hay `thread::sleep`.

## Phần 2 — I/O theo Ổ đĩa Vật lý (`DiskNumber`)

- **Phân loại theo đĩa vật lý (không theo ký tự ổ):** Mở `\\.\X:` (access `0`) -> `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS` -> với mỗi `\\.\PhysicalDriveN`, gọi `IOCTL_STORAGE_QUERY_PROPERTY`:
  - `BusTypeNvme` → **NVMe** (8 workers)
  - `IncursSeekPenalty == false` → **SSD** (4 workers)
  - `IncursSeekPenalty == true` → **HDD** (1 worker, QD 2 sequential)
  - USB, VHD/VHDX, RAID, Storage Spaces, hoặc query lỗi → **Unknown** (2 workers; lấy lớp chậm nhất nếu volume trải nhiều đĩa).
- **Đọc `$MFT` an toàn trên HDD:** Sắp xếp runs theo LCN (giữ VCN), gộp các gap ≤ 128 KiB, mở với `FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED` và buffer căn lề trang (`VirtualAlloc`).
- **Ưu tiên I/O nền:** Đặt `IoPriorityHintVeryLow` (`SetFileInformationByHandle`) chỉ cho tác vụ nền (indexing, rescan, background scan). Không bao giờ dùng cho thao tác người dùng đang chờ vì có thể starve nhiều phút.
- **Liệt kê thư mục & Thumbnail:** Dùng `FileIdBothDirectoryInfo` (buffer 64 KiB căn lề 8 byte) + icon `SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX` + tải thumbnail theo đúng các dòng đang hiển thị (`SIIGBF_MEMORYONLY` -> `SIIGBF_INCACHEONLY` -> worker, mỗi HDD 1 luồng theo file ID).

## Tuyệt đối KHÔNG LÀM (Hard Prohibitions)

1. **KHÔNG inject DLL** vào `explorer.exe`, `dwm.exe` hay `ShellHost.exe`.
2. **KHÔNG bypass `UCPD.sys`** (không tắt/patch driver hay giả mạo tên image). Giá trị bị chặn (`TaskbarDa`, `UserChoice*`, `SearchboxTaskbarMode`) phải ghi soft warning.
3. **KHÔNG tắt `pagefile.sys`, `DefragSvc`, `DoSvc`, `SysMain` hoặc tắt write-cache flush.**
4. **KHÔNG dùng `IApplicationView::SetCloak` lên cửa sổ app khác** nếu không có tiến trình watchdog bên ngoài tự uncloak và lưu danh sách ra đĩa (vì workspace dùng `panic = "abort"`).
5. **KHÔNG gọi undocumented COM** bằng hardcode IID/vtable slot mà thiếu build/UBR gate và soft-fail.
