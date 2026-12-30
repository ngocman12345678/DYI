---
name: win-platform-ffi-wrapper
description: >-
  Thiết kế và bọc an toàn các API Win32, COM, WMI, DWM, NTFS và WinRT vào lớp
  trừu tượng Rust an toàn (RAII handles, `// SAFETY:` invariants, `PlatformError`).
  Kích hoạt khi cần gọi API Windows mới, sửa `src/core/platform/` hoặc `crates/platform-win`,
  hay di cư các khối `unsafe` ra khỏi tầng ứng dụng/feature.
---

# Safe Win32/COM FFI Wrapper

Cô lập 100% lời gọi hệ điều hành và `unsafe` vào một ranh giới duy nhất (`src/core/platform/` hiện tại của DYI hoặc `crates/platform-win` khi tách workspace), phơi bày Safe Rust API cho mọi tầng phía trên.

## Quy trình bắt buộc

1. **Tái sử dụng trước khi viết mới:** Kiểm tra wrapper đã có trong `src/core/platform/` (hoặc `crates/platform-win`) trước khi tạo lời gọi Win32/COM mới.
2. **Bọc RAII cho mọi tài nguyên OS:**
   - Raw handles (`HANDLE`, `HWND`, `HDC`, `HGDIOBJ`, `HMODULE`, `HKEY`) phải được gói trong struct có `Drop` (kiểm tra cả `0` và `INVALID_HANDLE_VALUE`).
   - Xem mẫu `OwnedHandle` tại [09-source-code-blueprint.md](../../../docs/system-blueprint/09-source-code-blueprint.md).
3. **Bắt buộc `// SAFETY:` cho mọi khối `unsafe`:**
   - Ghi rõ tiền điều kiện pointer, độ dài buffer, UTF-16 null-termination, lifetime, và mô hình luồng (STA vs MTA).
   - Bật `unsafe_op_in_unsafe_fn = "deny"` và `undocumented_unsafe_blocks = "deny"`.
4. **Chuẩn hóa lỗi có kiểu:**
   - Không trả mã lỗi trần `BOOL` / `i32` / raw `HRESULT` ra ngoài tầng platform.
   - Ánh xạ sang `PlatformError` có ngữ cảnh thao tác và `GetLastError()` / `HRESULT`.
5. **Tuân thủ quy tắc COM apartment:**
   - Luồng sở hữu cửa sổ dùng `COINIT_APARTMENTTHREADED`.
   - Worker thread gọi COM/WinRT dùng pattern `hold_mta()` (giữ MTA cố định cho vòng đời process, tránh gọi `CoInitializeEx`/`RoInitialize` rồi `Uninitialize` lặp lại khiến COM unload DLL chứa WinRT factory đang dùng ở luồng khác).
   - Không gọi outgoing COM trực tiếp bên trong sent message (`InSendMessage()`) — post message tự gửi lại cho chính mình trước.
6. **Không rò rỉ kiểu raw:** Tránh phơi bày kiểu `windows` / `windows-sys` ra public API của tầng platform trừ khi thực sự cần ở entry point `WndProc` mỏng.

## Kiểm tra & Xác minh

- Tách phần chuyển đổi buffer/UTF-16/flags thành hàm thuần có unit test chạy được trên mọi host.
- Xác nhận không có `unsafe` mới lọt sang `src/core/` (trừ `platform/`), `core-domain`, `ipc-proto`, hoặc `formats`.
- Đối chiếu thêm với [03-architecture-and-source-layout.md](../../../docs/system-blueprint/03-architecture-and-source-layout.md) và [04-rules-and-governance.md](../../../docs/system-blueprint/04-rules-and-governance.md).

## Cấm kỵ

- Không bỏ qua `// SAFETY:` hoặc dùng `#[allow(unsafe_code)]` tùy tiện trong feature/app.
- Không nạp DLL tùy chọn bằng tên trần theo `PATH` (dùng `LOAD_LIBRARY_SEARCH_SYSTEM32`).
- Không hardcode vtable slot/IID của undocumented COM mà không có capability probe hoặc build/UBR gate và fallback an toàn.
