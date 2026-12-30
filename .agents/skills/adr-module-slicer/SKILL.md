---
name: adr-module-slicer
description: >-
  Tách và tái cấu trúc các tệp Rust vượt ngưỡng kích thước ADR-0001 (mục tiêu <= 300 dòng,
  giới hạn cứng <= 500 dòng không tính `#[cfg(test)]` và bảng dữ liệu tĩnh) theo các seam
  trách nhiệm thực sự (deep modules). Kích hoạt khi tạo module mới, refactor file dài,
  hoặc xử lý cảnh báo ADR-0001.
---

# ADR-0001 Module Slicer

Giữ mã nguồn dễ đọc, dễ review và dễ `git bisect` theo quy chuẩn [0001-module-size-and-structure.md](./references/0001-module-size-and-structure.md).

## Ngưỡng áp dụng

- **Mục tiêu:** `<= 300` dòng code sản xuất (không tính khối `#[cfg(test)]` nội tuyến).
- **Giới hạn cứng:** `<= 500` dòng code sản xuất.
- **Ngoại lệ duy nhất:** Bảng dữ liệu tĩnh/sinh tự động (`emoji_data.rs`, `tables.rs`), bảng tra cứu gắn kết, định nghĩa struct FFI/Win32 hoặc cặp cấp phát-giải phóng `unsafe` nguyên khối mà việc tách sẽ làm rộng `pub(crate)` không cần thiết.

## Quy trình tách module

1. **Đọc toàn bộ file** và lập bản đồ trách nhiệm: state, thuật toán thuần, layout/geometry, painting/UI, input/event, persistence/IPC.
2. **Tìm seam trách nhiệm thật (deep modules):**
   - Nhóm logic gắn kết kèm state riêng thành thư mục con `<feature>/`:
     - `mod.rs`: wiring mỏng, public facade, điều phối state.
     - `plan.rs` / `model.rs` / `state.rs`: logic thuần (không phụ thuộc Win32/UI).
     - `layout.rs`: tính toán hình học, hit-testing thuần.
     - `paint.rs` / `view.rs`: lớp vẽ hoặc cầu nối UI (`Slint` / `D2D`).
     - `input.rs` / `handlers.rs`: xử lý sự kiện chuột/phím/command.
     - `ipc.rs` / `io.rs`: giao tiếp tiến trình hoặc lưu trữ.
3. **Giữ `main.rs` gọn nhẹ:** Chỉ khai báo module, shared types/state và entry point khởi động.
4. **Tách dần từng bước:** Khi chạm file cũ đang > 500 dòng, chỉ tách nếu PR của bạn làm nó dài thêm hoặc có nhiệm vụ refactor rõ ràng; tránh trộn refactor lớn không liên quan vào bugfix nhỏ.

## Kiểm tra & Xác minh

- Chạy kiểm tra số dòng ADR-0001 (hoặc `cargo xtask adr` / `scripts/check-adr-lines.py` nếu đã thiết lập).
- Chạy `cargo clippy --all-targets -- -D warnings` và `cargo test` trên toàn bộ package bị chạm để bảo đảm không vỡ API hoặc test.

## Cấm kỵ

- Không ép nhiều câu lệnh vào một dòng hay xóa dòng trống chỉ để lách bộ đếm dòng.
- Không cắt cơ học một hàm dài thành chuỗi wrapper rỗng chỉ chuyển tiếp tham số (shallow modules).
- Không rải hàng loạt file phẳng mới dưới `src/` khi tính năng có từ 2 file trở lên — hãy gom vào thư mục con.
