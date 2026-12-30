---
name: e2e-vm-harness-author
description: >-
  Thiết kế, viết và chạy các kịch bản kiểm thử E2E trên máy ảo Windows sạch có snapshot
  (cài đặt/cập nhật/gỡ bỏ, rollback lỗi giữa chừng, watchdog khôi phục shell, thao tác
  file, indexd IPC, cách ly crash worker, đổi theme/DPI/token). Kích hoạt khi viết
  harness hoặc kịch bản kiểm chứng live OS.
---

# Live Windows VM E2E Harness Author

Xóa bỏ vùng mù *"built, tests; not run on a live system"* mà vẫn an toàn tuyệt đối cho máy lập trình viên. Chi tiết 8 kịch bản chuẩn `E2E-01`–`E2E-08` nằm tại [06-testing-and-e2e-strategy.md](../../../docs/system-blueprint/06-testing-and-e2e-strategy.md).

## Quy trình bắt buộc

1. **Quản lý vòng đời VM sạch:**
   - Mọi kịch bản E2E thay đổi Registry, Service, Scheduled Task, IFEO hoặc Shell **CHỈ** chạy trên Windows 10/11 VM có checkpoint sạch (Hyper-V hoặc QEMU/KVM).
   - Luôn khôi phục checkpoint sau khi test kết thúc (dù pass hay fail).
2. **Chụp & so sánh trạng thái hai chiều (`SystemStateSnapshot` / `StateDiff`):**
   - Trước và sau chu trình `install -> smoke -> uninstall`, chụp ảnh: `registry_values` (`Option<String>`), `services` (`StartType`, trạng thái), `scheduled_tasks`, `managed_paths`.
   - Kiểm tra **cả hai chiều** (không chỉ item còn sót lại `leftover_*`, mà cả item vốn có bị xóa nhầm `missing_*`). Tham khảo mẫu `state_diff.rs` tại [09-source-code-blueprint.md](../../../docs/system-blueprint/09-source-code-blueprint.md).
   - Điều kiện đạt cho `install -> uninstall`: `diff.is_clean() == true` (100% nguyên trạng).
3. **Tránh flaky test:**
   - Dùng polling theo sự kiện/pipe/trạng thái tiến trình kèm timeout rõ ràng.
   - Không dùng `thread::sleep` mù quá dài để "chờ xong".
4. **Thu thập artifact khi fail:**
   - Tự động lưu `install.log` (UTF-8), `*-crash.log`, screenshot màn hình VM và kết quả `StateDiff` để chẩn đoán ngay.
5. **Bao phủ fault injection:**
   - `E2E-02`: Tiêm lỗi giữa quá trình cài đặt lần đầu -> xác nhận rollback sạch.
   - `E2E-03`: Cập nhật khi `.exe` cũ đang chạy -> đổi tên `.old`, xác thực từ chối manifest sửa 1 byte.
   - `E2E-04`: Ép crash `topbar` lặp lại -> watchdog khôi phục `Shell_TrayWnd` thuộc `%SystemRoot%\explorer.exe` trong tổng SLA **≤ 12 giây** (phát hiện ≤ 10s, restore ≤ 2s).
   - `E2E-07`: Kill worker `preview-host` -> UI Explorer vẫn sống và worker tự khởi động lại `< 500 ms`.
   - `E2E-08`: Spawn app từ tiến trình elevated -> kiểm tra tiến trình con chạy ở **Medium Integrity**.

## Kiểm tra & Xác minh

- Xác nhận kịch bản E2E mới pass ổn định **3 lần liên tiếp** từ checkpoint sạch.
- Chỉ gắn nhãn `[e2e-vm-passed]` cho tính năng sau khi có bằng chứng chạy VM thật.

## Cấm kỵ

- **KHÔNG BAO GIỜ** chạy kịch bản E2E thay đổi Shell/Registry/IFEO trên máy phát triển chính.
- Không coi `diff` một chiều (`after.difference(&before)`) là đủ — phải bắt cả trường hợp gỡ bỏ làm mất key/file vốn có.
