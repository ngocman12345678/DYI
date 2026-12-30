---
name: clean-room-adaptation
description: >-
  Tiếp nhận ý tưởng kiến trúc, luồng UX hoặc mẫu kiểm thử từ các dự án mã nguồn mở
  bên ngoài (đặc biệt là dự án copyleft như Arke AGPL-3.0) vào hệ thống giấy phép
  permissive (MIT OR Apache-2.0) theo quy trình Clean-Room. Kích hoạt khi học/phân tích
  tính năng từ repo tham khảo hoặc thêm crate phụ thuộc mới.
---

# Clean-Room Adaptation & License Hygiene

Giữ codebase hoàn toàn sạch pháp lý (`MIT OR Apache-2.0`) và tránh nhiễm copyleft (`GPL`/`LGPL`/`AGPL`). Đọc thêm rủi ro `R-01` tại [02-risks-and-mitigation.md](../../../docs/system-blueprint/02-risks-and-mitigation.md).

## Quy trình 4 bước bắt buộc

1. **Giai đoạn Phân tích (Spec only):**
   - Chỉ ghi lại *vấn đề cần giải quyết*, *hành vi người dùng mong đợi*, *hợp đồng dữ liệu mức khái niệm* và *tiêu chí kiểm thử* dưới dạng đặc tả ngắn bằng văn bản.
   - Tuyệt đối không ghi chép tên hàm nội bộ, cấu trúc file đặc thù hay comment từ mã nguồn tham khảo AGPL/GPL.
2. **Ngắt kết nối nguồn tham khảo:**
   - Đóng hoàn toàn repo AGPL/GPL khỏi ngữ cảnh làm việc (không mở song song để copy hoặc dịch sát dòng) trước khi bắt đầu bước viết code.
3. **Giai đoạn Triển khai Sạch:**
   - Tự thiết kế API, cấu trúc module và viết mã mới hoàn toàn theo kiến trúc trong [03-architecture-and-source-layout.md](../../../docs/system-blueprint/03-architecture-and-source-layout.md) và luật tại [04-rules-and-governance.md](../../../docs/system-blueprint/04-rules-and-governance.md).
   - Phát hành mã mới dưới `MIT OR Apache-2.0`.
4. **Kiểm toán Tự động trước Merge:**
   - Chạy `cargo deny check licenses` (allowlist chỉ cho `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`).
   - Chạy `source_checks` xác nhận không xuất hiện marker/header `AGPL-3.0` hay `GNU Affero General Public License`.
   - Kiểm tra ngân sách dependency (`Cargo.lock` theo mục tiêu dự án, tránh kéo framework nặng như GPUI ~950 crates hay WebView2).

## Cấm kỵ

- **CẤM TUYỆT ĐỐI** sao chép, chép sửa nhỏ, hoặc dịch sát từng dòng từ Arke (`AGPL-3.0`) hay bất kỳ repo GPL/AGPL nào.
- Không thêm dependency mới nếu chưa kiểm tra license và số lượng transitive crates đi kèm.
- Nếu lỡ phát hiện code vi phạm bản quyền đã commit: `git revert` ngay lập tức, viết lại từ spec sạch trong phiên/bởi người khác, và ghi chú kiểm toán rõ ràng.
