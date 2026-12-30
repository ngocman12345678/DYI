---
name: transactional-installer-journal
description: >-
  Thiết kế và sửa đổi mã cài đặt, cập nhật, gỡ bỏ và khôi phục hệ thống Windows
  (Registry, Services, Scheduled Tasks, IFEO, Shell, File Associations) theo nguyên tắc
  Journal-Before-Mutate, hoàn tác đối xứng và đổi tên `.old`. Kích hoạt khi làm việc
  với installer/updater hoặc bất kỳ thao tác thay đổi trạng thái hệ thống nào.
---

# Transactional Installer & Reversible Journal

Đảm bảo mọi thay đổi lên Windows đều có thể hoàn tác 100%, không để rác hệ thống, không đệ quy IFEO và không làm hỏng phiên đăng nhập người dùng.

## Quy trình bắt buộc

1. **Liệt kê toàn bộ system mutation:**
   - Registry (`HKLM`, `HKU\<SID>` của user thật — không dùng `HKCU` ảo hóa từ MSIX).
   - Services & StartMode, Scheduled Tasks, IFEO Debugger, File Associations, Startup entries, Files trong `%ProgramFiles%` / `%ProgramData%` / Start Menu.
2. **Kiểm tra va chạm tên binary hệ thống:**
   - Xác nhận tên `.exe` xuất ra KHÔNG trùng với binary Windows (`explorer.exe`, `taskmgr.exe`, `searchhost.exe`, `svchost.exe`, `cmd.exe`, `powershell.exe`).
   - Đặt theo tiền tố riêng (ví dụ `<brand>-explorer.exe`, `<brand>-taskmgr.exe`) để tránh vòng lặp IFEO vô hạn và phá vỡ kiểm tra PID của `Shell_TrayWnd`.
3. **Journal-Before-Mutate:**
   - Ghi giá trị gốc (hoặc đánh dấu "vốn không tồn tại") vào journal trên đĩa (trong vùng admin-only `%ProgramFiles%`, không đặt ở temp user có thể sửa) **trước** mỗi thao tác ghi.
   - Các khóa bị `UCPD.sys` chặn (`SearchboxTaskbarMode`, `TaskbarDa`, `UserChoice`, `UserChoiceLatest`) phải xử lý soft warning và cắt mục forward write thất bại khỏi journal.
4. **Cài đặt/Cập nhật/Gỡ bỏ đối xứng:**
   - Lần cài đầu thất bại ở bất kỳ bước nào PHẢI tự rollback ngay theo thứ tự ngược lại.
   - Khi update, lỗi phải giữ nguyên bản đang chạy ổn định.
   - Thay thế `.exe` đang chạy bằng cơ chế đổi tên sang `.old`, đặt bản mới vào và dọn `.old` ở lần chạy kế tiếp (tuyệt đối không xóa đè trực tiếp).
5. **Tách logic thuần để kiểm thử không cần UAC:**
   - Với binary installer có manifest `requireAdministrator`, đặt `[[bin]] test = false` và tách logic thuần (journal ops, selection, manifest, swap, sweep) ra file chỉ dùng `std` + i18n để đăng ký `[[test]]` riêng.
6. **Xử lý thứ tự rollback:** Đảm bảo thứ tự gỡ/rollback đảo ngược đúng phụ thuộc (ví dụ thành phần thay thế `explorer.exe` khôi phục trước `topbar`).

## Kiểm tra & Xác minh

- Viết pure unit test mô phỏng `install -> fail tại bước k -> rollback` và `install -> uninstall -> clean diff` (kể cả xóa item vốn tồn tại trước).
- Kiểm chứng thực tế trên Windows VM snapshot theo `E2E-01`, `E2E-02`, `E2E-03` trong [06-testing-and-e2e-strategy.md](../../../docs/system-blueprint/06-testing-and-e2e-strategy.md).

## Cấm kỵ

- **KHÔNG** tự ý chạy `install`, `uninstall`, `update`, hoặc `rollback` trên máy thật của người dùng nếu chưa được yêu cầu rõ ràng.
- **KHÔNG** đọc/ghi `HKCU` thật từ shell chạy bên trong app MSIX ảo hóa (phải chạy qua `explorer.exe` hoặc xác định SID thật).
- **KHÔNG** bỏ qua kiểm tra chữ ký Ed25519 / SHA-256 trên manifest cập nhật tự động.
