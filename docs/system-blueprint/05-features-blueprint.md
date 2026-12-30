# 05. Bản thiết kế Chức năng (Feature Specification & Matrix)

> Mục tiêu của tài liệu này là định nghĩa rõ **cái gì cần xây dựng**, **kế thừa tinh hoa từ đâu**, **thứ tự ưu tiên (P0 → P3)**, và đặc biệt là **Non-Goals (những thứ kiên quyết không làm)** để hệ thống sắc bén và không bị phình vô kiểm soát.

---

## 1. Bản đồ Phân tầng Chức năng & Nguồn gốc Ý tưởng

| Phân hệ | Kế thừa từ WinRust | Tinh hoa từ RustyFiles (MIT) | Tinh hoa từ Arke (Clean-Room Concept) | Tier |
|---|---|---|---|:---:|
| **Installer, Journal & Updater** | Single-exe nhúng payload, Journal hoàn tác, Ed25519 Stable/Dev channel, Trial mode | — | Release CI + VirusTotal check | **P0** |
| **Core File Manager (`apps/explorer`, binary `<brand>-explorer.exe`)** | **Đã có:** Tabs kéo tách, Desktop (+ native desktop mode + `rust-explorer-app`), Recycle Bin, Copy engine NVMe/SSD/HDD, `zipx` (nén ZIP + giải nén ZIP/7z + mở `.zip` như thư mục), MTP, SMB `\\server`, BitLocker, Batch rename, Undo/Redo, Long path | **Tiếp nhận mới:** Quick Look tức thì (`Space`), mở rộng archive ghi/đọc `7z`/`tar`/`zstd`, Quick Convert gọn | **Tiếp nhận mới:** Dual-pane, Remote VFS (`SFTP`/`WebDAV`), Office/PDF preview tách tiến trình | **P0–P1** |
| **Indexing Daemon (`indexd`)** | NTFS MFT + USN Journal (`rs.exe`), `IoPriorityHintVeryLow`, content search | Fuzzy/smart matching | Kiến trúc daemon chuẩn hóa giao thức IPC tách biệt hẳn với UI | **P0–P1** |
| **Sandboxed Preview & Media Workers** | `photoview` (WIC), hover preview | Quick Look decoder đa định dạng, fuzzing parser | `preview-host` + `video-host` tách process, cách ly crash & OOM | **P1** |
| **Taskbar & Desktop Shell (`topbar`)** | Multi-monitor bar, Oxid Glass, Flyouts (Start/Wi-Fi/Volume Mixer/Calendar/Notif), Snip+OCR+Video, Clipboard Win+V, Dynamic Island, `reshell` watchdog | Windows dock UX mượt mà | UIA accessibility compliance cho toàn bộ thanh & flyout | **P1–P2** |
| **System Settings (`settings`)** | Display (multi-monitor drag, HDR, scale, night light), Audio, Network/Wi-Fi/VPN, Bluetooth, Apps, Windows Update, Live Wallpaper | — | — | **P2** |
| **Task Manager & Disk Tools** | `rtaskmgr` (IFEO, Speed/Game profile, Startup impact, GPU/NPU), `wiztree` (MFT treemap), `rs-du` (cleaner + quarantine) | — | — | **P2** |
| **Extensibility, Mods & Ecosystem** | Rhai sandboxed mods (permissions, verified Ed25519), Command bar launcher, Semantic styles | — *(tránh 5,875 file theme)* | — | **P3** |

---

## 2. Đặc tả Chi tiết theo Phân hệ

### 2.1. Phân hệ A — Installer, Transactional Journal & Auto-Updater (`P0`)
- **Cài đặt chọn lọc theo component:** Giao diện trực quan + CLI hoàn chỉnh (`list`, `install <comp>|all --yes`, `update`, `uninstall`, `rollback --yes`, `--dry-run --json`, `try [minutes]`).
- **Transactional Journal:** Mọi thao tác Registry/Service/Task/Shell ghi giá trị cũ trước vào `%ProgramFiles%\<App>\journal\<comp>.txt`. Lỗi giữa chừng tự rollback ngay; gỡ cài đặt khôi phục nguyên trạng.
- **Session-Aware Elevation:** Xác định đúng SID người dùng đăng nhập thật (kể cả khi UAC được xác nhận bằng tài khoản admin khác) để ghi đúng `HKU\<SID>`.
- **Signed Dual-Channel Updater:**
  - Kênh **Stable**: Xác thực manifest bằng `stable-update-key.pub` (Ed25519), chỉ tải file `.exe` thay đổi, đổi tên `.old` an toàn, chạy qua Scheduled Task 1 giờ/lần (0 MB RAM thường trú).
  - Kênh **Dev**: Tách khóa `dev-update-key.pub`, hỗ trợ tự kiểm tra và nhắc khi kết nối metered.

### 2.2. Phân hệ B — File Manager thế hệ mới (`apps/explorer`, `P0 → P1`)
#### Tier P0 (Lõi đã có ở WinRust — Củng cố, tách Pure Core & kiểm chứng E2E)
- **Điều hướng & Tabs:** Multi-tab (kéo thả, tách tab, middle-click mở nền, `Ctrl+Shift+T` khôi phục tab, nhớ scroll & sort/view theo từng thư mục), Breadcrumb + thanh địa chỉ hỗ trợ `shell:*`, biến môi trường, đường dẫn dài > 260 ký tự (`\\?\`) và tên file đặc biệt (`exact.rs`). Hỗ trợ cả chế độ thay thế Shell, chế độ tương thích desktop gốc (`native-desktop`), và chế độ app độc lập (`rust-explorer-app`).
- **Hiển thị hiệu năng cao:** Virtualized list xử lý ≥ 100,000 mục mượt; đọc thư mục bất đồng bộ khỏi UI thread; tải icon/thumbnail theo vùng nhìn thấy (`thumbq` + giới hạn bộ nhớ cache 128 MB + warm cache 48 MB).
- **Tác vụ File tin cậy:**
  - Bộ copy/move riêng nhận diện loại ổ đĩa (`NVMe`/`SSD`/`HDD` qua `storage/`) để chọn độ song song hợp lý, `COPY_FILE_NO_BUFFERING` cho file lớn ≥ 256 MB, hỗ trợ **Pause / Resume / Verify SHA-256 / Conflict resolution**.
  - **ZIP/7z nền tảng đã có:** Kế thừa engine `zipx` (nén ZIP đa nhân, giải nén ZIP & 7z, duyệt `.zip` như thư mục), MTP điện thoại, `\\server` SMB, BitLocker unlock.
  - **Batch Rename** (xem trước kết quả, phát hiện trùng tên, hoán đổi vòng tròn an toàn).
  - **Undo / Redo stack** (`Ctrl+Z` / `Ctrl+Y`) và cửa sổ **Recycle Bin** độc lập.
  - Đích kéo thả, Shell Context Menu tích hợp, Details Pane, Checksum SHA-256.

#### Tier P1 (Mở rộng mới — Tiếp nhận tinh hoa RustyFiles & Arke)
- **Dual-Pane / Split View:** Xem song song 2 thư mục để so sánh và chuyển file nhanh (phím `F3`/split toggle).
- **Quick Look tức thì (`Space`):** Xem nhanh ảnh (PNG/JPG/WebP/SVG/RAW/HEIC), PDF, Markdown/Code có highlight, văn bản lớn (streamed, không load hết file vào RAM), tài liệu Office (DOCX/XLSX/PPTX trích xuất sạch), âm thanh/video — **toàn bộ chạy qua `<brand>-preview-host.exe` / `<brand>-video-host.exe`**.
- **Archive Engine mở rộng (`crates/formats`):** Nâng cấp từ `zipx` để nén/giải nén đa luồng đầy đủ cho **ZIP, 7z, TAR, GZ, ZSTD** và duyệt mọi định dạng nén như thư mục ảo (Archive VFS); bổ sung lớp cứng chống Zip Bomb & Path Traversal (`../`) có fuzzing liên tục.
- **Virtual & Remote File System (`crates/vfs`):** Thống nhất Local NTFS/ReFS, MTP, SMB/LAN hiện có với kết nối từ xa mới (**SFTP / WebDAV**) dùng Windows Credential Manager (không lưu mật khẩu plain-text).
- **Quick File Convert (gọn nhẹ, tùy chọn):** Chuyển đổi nhanh định dạng phổ biến (ảnh PNG/WebP/JPG/ICO, trích xuất audio cơ bản) trong worker tách biệt.

### 2.3. Phân hệ C — Indexing Daemon (`services/indexd`, `P0 → P1`)
- **MFT + USN Journal Engine:** Quét NTFS MFT trực tiếp khi có quyền dịch vụ, tự fallback sang directory walk cho ReFS/FAT/exFAT; theo dõi USN Journal theo thời gian thực; đặt `IoPriorityHintVeryLow` cho tác vụ nền để không gây giật HDD.
- **Snapshot tăng dần thông minh:** Lưu snapshot khi journal dịch chuyển vượt ngưỡng (ví dụ 16 MB) bằng atomic write, không ghi đĩa liên tục gây mòn SSD.
- **Query DSL mạnh mẽ:** Hỗ trợ wildcard (`*`, `?`), lọc theo phạm vi thư mục (`in:`), phần mở rộng (`ext:`), kích thước (`size:>100mb`), thời gian sửa (`dm:today`), tìm nội dung tệp (`text:`) có cache & giới hạn dung lượng đọc.
- **Giao thức IPC chuẩn (`ipc-proto`):** Phản hồi phân trang (streaming/cursor), hủy truy vấn cũ khi người dùng gõ tiếp, timeout client treo.

### 2.4. Phân hệ D — Desktop Shell & Taskbar (`apps/topbar` + `reshell`, `P1 → P2`)
- **Taskbar & Multi-Monitor:** Hỗ trợ đặt 4 cạnh hoặc Floating Dock, thanh phụ trên mọi màn hình, gom nhóm cửa sổ theo AppUserModelID, nhảy kéo thả sắp xếp nút, tự ẩn thông minh khi fullscreen game/video.
- **Flyouts tích hợp không cần Explorer:** Start menu (ghim nhóm, tìm kiếm tức thì qua `indexd`), Quick Settings (Wi-Fi, Bluetooth, Brightness, Night Light, Airplane, Energy Saver, VPN), Volume Mixer theo từng app + chọn thiết bị Output/Input, Calendar + Reminders + Notifications.
- **Productivity Overlays:** Snipping tool (`Win+Shift+S`: annotation, OCR, pin lên màn hình), Screen Recorder (`Win+Shift+R`: Desktop Duplication GPU + Media Foundation MP4 + WASAPI loopback), Clipboard History (`Win+V`: text + ảnh nén + ghim mã hóa), Emoji Picker (`Win+.`), Window Snapping & Tiling.
- **Shell Watchdog (`reshell`):** Giám sát tiến trình `topbar` & desktop; nếu crash lặp lại hoặc bị treo quá 10 giây, tự động gọi `--restore` khôi phục Windows taskbar gốc để người dùng không bao giờ bị kẹt.

### 2.5. Phân hệ E — System Utilities (`P2`)
- **Settings độc lập Explorer (`apps/settings`):** Display (đa màn hình kéo thả sắp xếp, tần số quét, scale, HDR), Sound, Network (Wi-Fi/Ethernet/802.1X/Proxy/VPN), Bluetooth, Power & Storage, Personalization (Theme, Accent, Live Wallpaper), Apps, Windows Update.
- **Task Manager (`apps/taskmgr`):** Thay thế tùy chọn qua IFEO, giám sát CPU/RAM/Disk/Network/GPU/NPU, Startup Impact (Event Log 100/101/103), Game/Work Speed Profile (EcoQoS có hoàn tác).
- **Disk Analyzer & Cleaner (`wiztree`, `rs-du`):** Treemap dung lượng trực quan từ MFT; dọn cache/build artifacts (`target`, `node_modules`) có vùng cách ly 30 ngày (quarantine) trước khi xóa vĩnh viễn.

### 2.6. Phân hệ F — Extensibility, Command Bar & Mods (`P3`)
- **Command Bar (`Alt+Space` / `Win+S`):** Kết hợp tìm file `indexd`, mở app, máy tính nhanh, chuyển đổi đơn vị, lệnh hệ thống (`kill`, `settings`, `mods`), mở rộng text expansion.
- **Sandboxed Rhai Mods:** Khai báo quyền rõ ở đầu script (`clipboard`, `windows`, `system`, `keyboard`, `net:<host>`), giới hạn số phép toán (anti-infinite-loop), phân biệt rõ mod cộng đồng và mod đã ký duyệt Ed25519.
- **Semantic Theme & i18n Engine:** Kế thừa nền **15 style** chất lượng cao (Win11 Light/Dark, Oxid Glass, Terminal, Tiling, Win7/Win7Dark, Classic, Sakura, Lagoon, Caelestia...) và **15 ngôn ngữ** sẵn có của WinRust, chuẩn hóa bằng semantic tokens gọn nhẹ, hỗ trợ import/export JSON/TOML.

---

## 3. Danh sách Non-Goals (Kiên quyết KHÔNG làm để tránh vỡ dự án)

1. **KHÔNG hỗ trợ macOS hay Linux** trong giai đoạn v1.x (dồn 100% chất lượng vào Windows 10/11 x64 & ARM64).
2. **KHÔNG nhúng trình duyệt web / Electron / WebView2** cho bất kỳ cửa sổ lõi nào.
3. **KHÔNG fork hoặc vendor GPUI** hay kéo 900+ crates UI bên thứ ba.
4. **KHÔNG đưa hàng nghìn file theme tĩnh vào Git** (như 5,875 file ở RustyFiles); dùng token + user preset file nhẹ.
5. **KHÔNG thêm tính năng "Nearby Share / P2P LAN transfer"** ở giai đoạn đầu (ưu tiên hoàn thiện SMB/SFTP/MTP thật chắc trước).
6. **KHÔNG bật mặc định các hành động phá hủy không thể hoàn tác** (như gỡ ứng dụng hệ thống kiểu `purge`); mọi thao tác phá hủy phải tách lệnh riêng và yêu cầu xác nhận kép.
