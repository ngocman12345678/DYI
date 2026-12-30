---
name: win-ui-visual-uia-qa
description: >-
  Kiểm tra chất lượng giao diện người dùng (Light/Dark themes, 100%/150%/200% DPI,
  không đen màn hình, không cắt chữ/tràn khung) và khả năng tiếp cận Windows UI Automation
  (UIA tree, Name, ControlType, Tab-order). Kích hoạt sau mọi thay đổi giao diện Slint
  hoặc Win32/Direct2D, theme, font, DPI, flyout hoặc điều hướng bàn phím.
---

# UI Visual Regression & UIA Accessibility QA

Đảm bảo giao diện hoạt động sắc nét, đồng nhất theme/DPI và điều hướng được bằng bàn phím/UIA trước khi merge PR.

## Quy trình kiểm tra

1. **Xây dựng & chạy kiểm tra cơ bản:**
   - Đảm bảo code build sạch (`cargo clippy --all-targets -- -D warnings` và unit test layout/theme thuần pass).
   - Với cửa sổ Slint (`ui/*.slint`) của DYI, kiểm tra thêm các asset SVG icon và token trong `ui/shared/theme.slint`.
2. **Chụp ảnh ma trận giao diện:**
   - Khi dự án có `xtask`: `cargo xtask shots --styles win11-light,win11-dark,oxid --dpi 100,150` (200% trên nightly).
   - Khi chạy thủ công trên Windows: chụp từng cửa sổ/panel an toàn (chế độ preview/headless, không ẩn taskbar thật) cho cả **Light** và **Dark**.
   - Kiểm tra tự động/trực quan:
     - Ảnh không bị đen toàn phần hoặc trong suốt lỗi.
     - Không có văn bản cắt cụt, chồng lấp, hay tràn khung.
     - Đủ độ tương phản (icon, text, nút disabled/hover/focus).
3. **Quét cây Windows UI Automation (`uia-scan`):**
   - Kiểm tra mọi control tương tác đều có `Name` khác rỗng và `ControlType` hợp lệ.
   - Xác nhận `Tab` / `Shift+Tab` di chuyển vòng quanh các control chính mà không kẹt focus.
   - Đảm bảo không có lớp phủ (overlay) vô hình nuốt click chuột.
   - Bounding rect của control con phải nằm trong cửa sổ cha.
4. **Kiểm tra chuyển theme nóng (live switch):**
   - Chuyển Light → Dark → Light **trong khi cửa sổ đang mở** và xác nhận icon, chữ, viền, DWM titlebar cập nhật đồng bộ không cần khởi động lại.
5. **Gắn nhãn kiểm chứng trung thực:**
   - Chỉ gắn `[visual-uia-verified]` khi đã kiểm tra cả ảnh thực tế Light/Dark/DPI và UIA.
   - Xem thêm tiêu chí tầng 4 tại [06-testing-and-e2e-strategy.md](../../../docs/system-blueprint/06-testing-and-e2e-strategy.md).

## Cấm kỵ

- Không chạy các chương trình ẩn taskbar hoặc chiếm desktop trên máy làm việc thật chỉ để chụp ảnh.
- Không đánh dấu hoàn thành UI nếu chỉ biên dịch pass (`[built]`).
- Không bỏ qua DPI 150% (rất nhiều lỗi tràn chữ và lệch icon chỉ lộ trên màn hình HiDPI).
