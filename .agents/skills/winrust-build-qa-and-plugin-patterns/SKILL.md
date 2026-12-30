---
name: winrust-build-qa-and-plugin-patterns
description: >-
  Quy chuẩn build, tổ chức Cargo workspace (`panic = "abort"` vs `"unwind"`),
  test target cho binary đòi quyền admin, hiệu năng vẽ ~10ms/frame, đa ngôn ngữ
  trong unit test, checklist QA PR/Release và quy trình 5 bước thêm plugin mới
  từ WinRust. Kích hoạt khi cấu hình build, thêm crate/plugin hoặc chạy QA release.
---

# WinRust Build, QA & Plugin Patterns

Chắt lọc các quy ước build, kiểm thử và mở rộng đã được kiểm chứng trong WinRust. Tài liệu gốc đầy đủ:
- [build-and-test.md](./references/build-and-test.md)
- [qa.md](./references/qa.md)

## 1. Tổ chức Cargo & Testability

- **Tách project khi khác `panic` strategy:** Dịch vụ nền cần giữ sống process khi thread worker lỗi (`indexd` / `rust-search`) dùng `panic = "unwind"` trong Cargo project riêng (`exclude` khỏi workspace chính `panic = "abort"`).
- **Binary đòi quyền Admin:** Đặt `[[bin]] test = false` trong `Cargo.toml` và tách các module logic thuần (chỉ phụ thuộc `std` + i18n) thành các `[[test]]` target riêng để chạy `cargo test` được từ shell thường.
- **Chuẩn i18n trong test:** Code có unit test dùng locale cố định (trong WinRust là `lang!()` / `en!()` trả Russian khi `cfg!(test)`) thay vì `lang()` phụ thuộc môi trường máy. Mọi chuỗi người dùng mới phải qua macro i18n tập trung (`t!`/`tf!`).
- **Tối ưu render frame:** Vẽ toàn bộ shapes trước, gom vẽ text thành **một pass ở cuối** (vì mỗi Direct2D pass copy toàn bộ bề mặt cửa sổ); cache giá trị các dòng đang hiển thị và gọi `stale()` khi dữ liệu đổi; giữ thời gian vẽ ~10 ms ở cửa sổ chuẩn và không chờ compositor.

## 2. Quy trình thêm Plugin / Ứng dụng mới (5 bước)

1. Tạo crate riêng (dưới `apps/` hoặc `plugins/`) và thêm vào `[workspace].members` trong `Cargo.toml` gốc.
2. Thêm tên binary duy nhất (KHÔNG trùng system `.exe`) vào `payload.txt`.
3. Tạo module cài đặt/gỡ bỏ đối xứng (Journal-Before-Mutate, xem skill `transactional-installer-journal`).
4. Đăng ký vào bảng `PLUGINS`, danh sách `targets()` / `plugin_files()` của updater, và vị trí hiển thị trên UI installer (kèm unit test layout).
5. Đưa toàn bộ chuỗi người dùng qua i18n và cập nhật đồng bộ các bản README/tài liệu đa ngôn ngữ.

## 3. Checklist QA trước PR & Release

### Trước khi mở PR chạm UI
- [ ] `clippy -D warnings` + toàn bộ unit tests workspace & sub-project pass.
- [ ] Chụp ảnh Light & Dark ở 100% và 150% DPI (mở rộng ra 200% trước release) và đính kèm ảnh các vùng thay đổi.
- [ ] Ghi chú rõ các cửa sổ không nằm trong script chụp tự động (`topbar`, `indexd`, `wiztree`, `installer`) và chụp tay/preview riêng.
- [ ] Có người (hoặc reviewer độc lập) kiểm tra ảnh thực tế.

### Trước khi phát hành Release (trên Windows 11 VM sạch có checkpoint)
- [ ] Cài đặt từng plugin → `install.log` không có `ERROR`.
- [ ] Tính năng chính hoạt động; chuyển Light → Dark → Light **khi cửa sổ đang mở** không lỗi icon/text.
- [ ] Kiểm tra tỉ lệ hiển thị 100%, 150%, 200%: không cắt chữ, không chồng lấp.
- [ ] Khởi động lại Windows: các tác vụ tự khởi chạy đúng.
- [ ] Gỡ cài đặt: hệ thống quay về nguyên trạng 100% (taskbar, search, Explorer, shortcuts).
- [ ] Kiểm tra nâng cấp từ bản release liền trước lên bản mới.
- [ ] Kiểm tra trên **máy vật lý thật**: touchpad gestures, đa màn hình, sleep & wake.

## Cấm kỵ

- Không chạy `install`, `uninstall`, `rollback` hoặc `update-plugin.ps1` nếu người dùng không yêu cầu trực tiếp.
- Không cập nhật số liệu benchmark trong README nếu chưa chạy đo thực tế mới.
- Không gỡ bỏ cảnh báo SmartScreen khi binary chưa được ký số.
