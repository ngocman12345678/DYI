---
name: winrust-shortcuts-and-hotkeys
description: >-
  Thiết kế, đăng ký và kiểm thử phím tắt cấu hình được qua registry tập trung
  (thay vì hardcode `VK_*`), bao gồm 3 mẫu xử lý trên Windows: window-local
  `WM_KEYDOWN`/`WM_SYSKEYDOWN`, global `RegisterHotKey` và non-blocking
  `WH_KEYBOARD_LL` hook. Kích hoạt khi thêm, đổi hoặc debug hotkey/phím tắt.
---

# Centralized Shortcuts & Hotkeys

Giữ toàn bộ phím tắt cấu hình được ở một nguồn sự thật duy nhất (như `common/src/shortcuts.rs` của WinRust backed by `shortcuts.txt`) để UI cài đặt tự cập nhật và tự phát hiện xung đột. Tài liệu gốc đầy đủ: [shortcuts.md](./references/shortcuts.md).

## 1. Phân loại: nên đưa vào registry hay không

- **Đưa vào registry:** Mọi hành động cấu hình được của ứng dụng (global hotkey hoặc lệnh window-local).
- **Giữ ngoài registry:** Phím chuẩn Windows (`Ctrl+C/X/V/A`, `Esc`, `Enter`, `Tab`, mũi tên, `PgUp`/`PgDn`, `Home`/`End`, `Shift+F10`, `Shift+Delete`), họ phím shell hệ thống (`Win`, `Alt+Tab`, `Win+1..9`), fallback phụ đã guard, và hotkey riêng trong script/mod người dùng.

## 2. Đăng ký action

- Khai báo `id` duy nhất (dạng `tool.id`), phạm vi (`global: true/false`), tổ hợp mặc định `(mods, vk)` và nhãn đa ngôn ngữ.
- Với `global: true`: `valid_global()` bắt buộc có modifier (`Win`/`Ctrl`/`Alt`/`Shift`) hoặc `PrtSc` / `F1..F24` để không cướp phím chữ đơn từ ứng dụng khác.
- Kiểm tra tự động không trùng `id` và không xung đột phím mặc định trong cùng phạm vi.

## 3. Ba mẫu xử lý phím trên Windows

1. **Window-local (`WM_KEYDOWN | WM_SYSKEYDOWN`):**
   - Xử lý cả `WM_SYSKEYDOWN` để tổ hợp `Alt+...` do người dùng remap vẫn hoạt động.
   - Chặn phím chữ đơn khi focus đang nằm trong ô nhập text (`address bar`, `search`, `rename`).
   - Kiểm tra `lParam & (1 << 30) == 0` với hành động không muốn lặp khi giữ phím (toggle, close tab, undo/redo, fullscreen).
2. **Global `RegisterHotKey`:**
   - Cho phép message reload đi qua UIPI bằng `allow_broadcast(hwnd)` khi cửa sổ chạy elevated.
   - Đăng ký với `mods | MOD_NOREPEAT`; chỉ hủy/đăng ký lại khi `pack()` thực sự thay đổi.
3. **Low-level keyboard hook (`WH_KEYBOARD_LL`):**
   - **Cấm tuyệt đối chạm filesystem trong hook:** chỉ đọc bảng cached trong bộ nhớ.
   - Gọi `reload()` trên UI thread khi khởi động, khi nhận broadcast message reload, và trên timer dự phòng.
   - Với phím mặc định thuộc Explorer, nhường cho Explorer khi Explorer đang chạy và người dùng chưa remap.
   - Guard `WIN_HELD` và gọi `eat_win()` để tránh bật Start menu ngoài ý muốn khi nhả phím `Win`.

## 4. Guarded fallbacks & Kiểm thử

- Fallback phụ phải tự nhường nếu phím chính bị tắt (`none`), bị remap, hoặc đã có action khác cùng phạm vi gán tổ hợp đó.
- Tách hàm matching/guard thuần nhận `&Table` (không gọi Win32) và kiểm thử 4 nhóm case: mặc định (có/không Explorer), remap tùy chỉnh (phím cũ ngừng khớp), `none` (tắt cả fallback), và context guard (focus input / desktop shortcut hệ thống).
