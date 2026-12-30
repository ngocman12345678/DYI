---
name: pure-core-tdd
description: >-
  Phát triển logic nghiệp vụ, thuật toán, parser, layout, rule engine và state machine
  theo hướng Pure-Core-First và TDD (Red-Green-Refactor) trong module `#![forbid(unsafe_code)]`
  không phụ thuộc Win32/UI. Kích hoạt khi thêm tính năng mới, sửa lỗi logic, hoặc tách
  thuật toán ra khỏi mã nguồn Win32/Slint.
---

# Pure-Core-First TDD

Tách tối đa logic khỏi Win32 và UI (`Slint` / `Direct2D`) để kiểm thử tức thì trên mọi máy (macOS/Linux/Windows) mà không cần cửa sổ hay quyền admin.

## Quy trình Red-Green-Refactor

1. **Xác định ranh giới thuần (pure boundary):**
   - Đặt logic mới tại `src/core/` (không phải `platform/`) hoặc các crate thuần như `crates/core-domain`, `crates/ipc-proto`, `crates/formats`.
   - Khai báo `#![forbid(unsafe_code)]` ở đầu crate/module thuần.
   - Không nhận `HWND`, không gọi `std::fs` / registry trực tiếp nếu có thể truyền dữ liệu hoặc trait trừu tượng.
2. **Thiết kế kiểu dữ liệu & state transition rõ ràng:**
   - Biểu diễn *State/Reducer* và *Plan* thuần (ví dụ: `Input -> Plan -> Effect`, tách rời hoàn toàn với bước thực thi Win32/Slint).
   - Trong DYI, các module chuyển động/hình học như `spring.rs`, `shapes.rs`, `config.rs`, `app_rules` đều ưu tiên mẫu này.
3. **Viết test trước (Red):**
   - Bao phủ: happy path, input rỗng/zero, biên cực trị (đường dẫn > 260 ký tự, `foo.`, `nul`, 0 mục, 100K mục, Unicode/RTL/unpaired surrogate, lỗi I/O).
   - Dùng property-based testing (`proptest`) cho biến đổi phức tạp (chuẩn hóa đường dẫn, lập lịch đổi tên vòng tròn, codec khung nhị phân, replay journal).
4. **Triển khai tối giản (Green) & làm sạch (Refactor):**
   - Viết lượng code vừa đủ để pass toàn bộ test.
   - Loại bỏ trùng lặp, giữ hàm/file theo chuẩn ADR-0001 (`<= 300` dòng).
5. **Nối vào tầng hiệu ứng mỏng:** Chỉ gọi hàm thuần từ `platform/` hoặc UI callbacks (`ui/*.slint`, `WndProc`).

## Kiểm tra & Xác minh

- Chạy `cargo test` trên module/crate thuần (vòng lặp nhanh `cargo xtask check-fast` khi đã có `xtask`).
- Đảm bảo test không phụ thuộc locale hệ thống (cố định ngôn ngữ kiểm thử nếu liên quan i18n) và không ghi vào registry/hệ thống live.
- Gắn nhãn trung thực `[pure-tested]` (xem Rule 12 trong [04-rules-and-governance.md](../../../docs/system-blueprint/04-rules-and-governance.md)).

## Cấm kỵ

- Không viết logic nghiệp vụ trực tiếp trong nhánh `match msg` của `WndProc` hoặc callback UI dày.
- Không sửa hoặc xóa test cũ chỉ để làm code mới "pass".
