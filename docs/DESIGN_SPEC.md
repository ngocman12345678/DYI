# DYI — Tài liệu Đặc tả Thiết kế Hệ thống & Giao diện (`DESIGN_SPEC.md`)

> Tài liệu tổng hợp toàn bộ kiến trúc giao diện, Design System, thông số vật lý/hình thái, 8 cửa sổ layered, 14 module tính năng thực tế trong mã nguồn (`src/`, `ui/`) và định hướng tiến hóa theo [docs/system-blueprint/README.md](./system-blueprint/README.md).
> **Cập nhật đối chiếu với:** [pc-dynamic-island.pen](../pc-dynamic-island.pen) (bổ sung tab dựng thử `12 · DYI Suite — Tổng quan & Dựng thử` và `13 · DYI v2 — WinRust × Smooth`).

---

## 1. Tổng quan Dự án & Tầm nhìn Sản phẩm

### 1.1. Hiện trạng kỹ thuật (`dyi-lab` — `Cargo.toml`)
- **Tên gói:** `dyi-lab` v0.1.0 (`edition = "2021"`) — *Pure Rust + Slint Dynamic Island Motion & Shape Laboratory*.
- **Stack UI & Render:**
  - **Windows:** `slint` 1.9 (`renderer-software` standalone) + `i-slint-core =1.19.1` (`svg`, `image-decoders`) kết hợp compositor quang học per-pixel bằng Win32 layered windows.
  - **Ngoài Windows:** `slint` 1.9 (`backend-winit`, `renderer-femtovg`).
  - **Nền tảng Windows:** `windows` 0.58 (`Media_Control`, `Media_Ocr`, `Graphics_Imaging`, `Networking_Connectivity`, `Win32_UI_Shell`, `Win32_UI_Accessibility`, `Win32_UI_HiDpi`, `Win32_System_Performance`...).
  - **AI / ML tăng tốc phần cứng (Windows):** `ort =2.0.0-rc.15` (`directml`).
  - **Tiện ích lõi:** `chrono` 0.4, `image` 0.25 (`png`, `jpeg`, `webp`, `ico`, `bmp`).

### 1.2. Tầm nhìn tiến hóa (theo `docs/system-blueprint/`)
Kết hợp có chọn lọc theo nguyên tắc **Clean-Room** (giữ license permissive `MIT OR Apache-2.0`, tuyệt đối không sao chép code copyleft AGPL-3.0/GPL):
- **Từ WinRust:** Gọn nhẹ, đa tiến trình độc lập, kỷ luật file ADR-0001, RAM nền thấp.
- **Từ RustyFiles (MIT):** Cô lập `unsafe` ở ranh giới crate (`platform-win`), fuzzing liên tục các parser không tin cậy (`cargo-fuzz` + corpus replay), UX Quick Look / Archive.
- **Từ Arke (chỉ học khái niệm Clean-Room):** Kiểm toán kiến trúc tự động (`source_checks`), cách ly worker process (`preview-host` / `video-host`), chuẩn hóa IPC daemon (`indexd`), tự động hóa UIA & visual regression CI.

---

## 2. Hệ thống Design Tokens & Bề mặt Quang học

### 2.1. Biến nền trong `pc-dynamic-island.pen` (Monochrome Design System v1.1)

| Variable | Type | Value | Vai trò |
|---|---|---|---|
| `$surface-canvas` | `color` | `#09090B` | Nền artboard / canvas chính |
| `$surface-card` | `color` | `#121215` | Thẻ nội dung, bảng specs |
| `$island-bg` | `color` | `#040405` | Thân Dynamic Island, Dock, popup đen sâu |
| `$border-subtle` | `color` | `#27272A` | Viền card, vạch phân tách |
| `$text-primary` | `color` | `#FFFFFF` | Tiêu đề, giá trị chính, trạng thái active |
| `$text-secondary` | `color` | `#A1A1AA` | Mô tả phụ, label chưa chọn |
| `$text-muted` | `color` | `#71717A` | Metadata, thông số nhỏ, nhãn dim |
| `$accent-media` / `$accent-system` | `color` | `#FFFFFF` | Nhấn đơn sắc độ tương phản cao |
| `$accent-gpu` | `color` | `#D4D4D8` | Phân tầng dữ liệu phụ (GPU) |
| `$accent-ram` | `color` | `#A1A1AA` | Phân tầng dữ liệu phụ (RAM) |
| `$accent-power` | `color` | `#E4E4E7` | Phân tầng năng lượng / nguồn |
| `$radius-collapsed` | `number` | `999` | Bo tròn pill khi thu gọn |
| `$radius-expanded` | `number` | `28` | Bo góc thân Island khi mở rộng |
| `$radius-card` | `number` | `20` | Bo góc thẻ lớn bên ngoài |

### 2.2. Token thực tế trong mã nguồn (`ui/shared/theme.slint`)

Hệ thống hỗ trợ 2 chế độ bề mặt chuyển đổi nóng:
- `mode = 0`: **Obsidian Dark** (nền đặc tối sâu, viền mảnh bán trong suốt).
- `mode = 1`: **Liquid Glass** (vỏ cửa sổ `transparent` để compositor quang học Win32 render kính trực tiếp phía dưới) với 3 `glass-style`: **`0 = Crystal`**, **`1 = Smoked`**, **`2 = Aurora`**.

| Token | Obsidian Dark (`mode = 0`) | Liquid Glass (`mode = 1`) |
|---|---|---|
| `island-bg` | `#090a0d` | `transparent` *(optical compositor)* |
| `island-border` | `#ffffff24` | `transparent` |
| `island-border-cut` | `#ffffff26` | `transparent` |
| `island-border-sat` | `#ffffff22` | `transparent` |
| `island-border-pinned` | `#38bdf8a8` | `#7dd3fccc` |
| `dock-bg` | `#0a0b0fe8` | `transparent` |
| `dock-tooltip-bg` | `#0d0f15f0` | Smoked `#0f1626dc` · Crystal/Aurora `#162238cf` |
| `popup-bg` / `menu-bg` / `spotlight-bg` | `#0e1017f6` / `#0f1118f4` / `#0d1017f5` | `transparent` |
| `sidebar-bg` | `#090b10` | Smoked `#05081154` · Khác `#070c1840` |
| `card-bg` | `#12151e` | Smoked `#0a10205c` · Aurora `#0c1b3048` · Crystal `#0d142444` |
| `card-bg-alt` / `card-bg-deep` | `#141720` / `#0a0c12` | Smoked `#0e152864` / `#06091250` · Khác `#ffffff18` / `#080d1a3a` |
| `card-border` / `card-border-subtle` | `#ffffff14` / `#ffffff12` | `#ffffff30` / `#ffffff28` |
| `tab-bar-bg` / `tab-chip-active` | `#131620` / `#ffffff1c` | `#090f1d44` / `#ffffff36` |
| `chip-bg` / `chip-hover` / `chip-border` | `#151822` / `#ffffff12` / `#ffffff14` | `#ffffff18` / `#ffffff2e` / `#ffffff36` |
| `btn-bg` / `btn-hover` / `btn-border` | `#181b24` / `#252936` / `#ffffff18` | `#ffffff1a` / `#ffffff32` / `#ffffff3a` |
| `selection-bg` / `selection-border` | `#172a42` / `#60a5fa80` | `#38bdf834` / `#7dd3fc88` |
| `focus-ring` | `#93c5fd` | `#93c5fd` |
| `text-primary` / `text-secondary` | `#f8fafc` / `#cbd5e1` | `#ffffff` / `#e6edf7` |
| `text-muted` / `text-dim` / `text-subtle` | `#94a3b8` / `#8b9bb2` / `#475569` | `#cbd5e1` / `#c1cde0` / `#94a3b8` |

### 2.3. Động cơ Quang học Liquid Glass (`src/core/platform/glass.rs`)

Compositor vẽ trực tiếp từng pixel BGRA premultiplied phía sau lớp UI Slint:
- **Exact analytical 2D SDF:** `GlassWindowShape::{None, RoundedRect, ChamferRect, DyiIsland}` (gồm thân chính, tai lõm Notch, cầu nối liquid bridge, vệ tinh trái/phải).
- **Blur nền:** Separable 3-pass box blur (xấp xỉ Gaussian) ở độ phân giải nửa (`O(N)`, độc lập bán kính).
- **Khúc xạ & Tán sắc:** Curved convex bevel Snell lens refraction + RGB chromatic dispersion dọc mép ngoài.
- **Ánh sáng viền 3D:** Hairline tiếp xúc ngoài, directional Fresnel specular lip, inner rim ánh ngọc trai, rãnh chiều sâu khúc xạ, caustic đáy và cursor glint.
- **Adaptive luminance tone-mapping:** Tự điều chỉnh độ sáng/tương phản để chữ vẫn rõ trên cả wallpaper sáng và tối.

| Tham số `GlassConfig` | Dải giá trị | Mặc định | Ý nghĩa |
|---|---:|---:|---|
| `enabled` | `bool` | `false` | Bật/tắt chế độ Liquid Glass (`theme == 1`) |
| `style` | `0..=2` | `0` | `0` Crystal · `1` Smoked · `2` Aurora |
| `blur_px` | `4.0..24.0` | `14.0` | Bán kính làm mờ nền (logical px) |
| `refraction` | `0.0..1.0` | `0.78` | Cường độ khúc xạ thấu kính & tán sắc RGB |
| `frost` | `0.0..1.0` | `0.42` | Độ mờ sương & adaptive contrast tint |
| `specular` | `0.0..1.0` | `0.88` | Độ sáng viền Fresnel 3D & bevel pha lê |

### 2.4. Typography, Overlays, Màu ngữ nghĩa & Async States
- **Font chữ:** `Inter`, cỡ chữ `9px`–`34px`, trọng lượng `400` (body), `500`–`600` (labels/pills), `650`–`750` (tiêu đề/số liệu).
- **Thang White Overlays trên nền đen:** `#FFFFFF08` (card phụ) → `#FFFFFF0D` (control tĩnh) → `#FFFFFF12` (viền nhẹ) → `#FFFFFF18` (hover / active nhẹ) → `#FFFFFF1F` (tab active) → `#FFFFFF2E` (badge border) → `#FFFFFF36` (hover sáng / glass border).
- **Màu ngữ nghĩa trạng thái** *(chỉ dùng cho tín hiệu thật, giữ UI tối giản đơn sắc)*:
  - Thành công / Live / Kết nối: `#10B981` / `#34D399`
  - Thông tin / Đang xử lý / Pin: `#38BDF8` / `#60A5FA` / `#7DD3FC`
  - Cảnh báo tải cao (75%–89%) / Auto Click: `#F59E0B` / `#FBBF24`
  - Nghiêm trọng (≥ 90%) / Dừng / Lỗi: `#EF4444` / `#F87171`
- **5 mẫu Trạng thái Bất đồng bộ (Async States):**
  1. *Chờ kết nối / Trống (Empty/Idle):* icon xám mờ `#71717A`, nhãn hướng dẫn ngắn.
  2. *Đang tải & Skeleton (Loading):* `LoadingBar` quét tuyến tính / `LoadingDots` 3 chấm nhấp nháy.
  3. *Đang truyền / Đồng bộ (Active):* progress bar, tốc độ/ETA, chấm trắng hoặc `#10B981`.
  4. *Hoàn tất tác vụ (Done):* icon `check`, tóm tắt kết quả, nút mở nhanh.
  5. *Lỗi & Mất kết nối (Error/Offline):* viền nhấn nhẹ, thông điệp rõ nguyên nhân + nút `Thử lại`.

---

## 3. Hệ thống 8 Hình thái Dynamic Island & Vật lý Lò xo 120Hz

### 3.1. Bảng 8 Hình thái (`src/core/shapes.rs`)

Khung cửa sổ gốc cố định `WINDOW_WIDTH = 560.0` × `WINDOW_HEIGHT = 404.0` px. Chuyển nhanh bằng phím tắt `1`–`8`.

| Index | Tên (`DyiShape`) | Phím | `body_kind` | Collapsed (`w×h`, `top`) | Expanded (`w×h`, `top`) | Hình học đặc trưng |
|---:|---|---:|---:|---|---|---|
| `0` | **Pill** | `1` | `0` (rounded) | `332×40`, `top=12` | `488×214`, `top=12` | `r=20→32` (cả trên/dưới) |
| `1` | **Notch** | `2` | `0` (rounded) | `340×38`, `top=0` | `496×220`, `top=0` | `r_top=0`, `r_bot=19→32`, `ear_size=16→22` (tai lõm sát đỉnh) |
| `2` | **Split** | `3` | `0` (rounded) | `256×40`, `top=12` | `488×214`, `top=12` | Vệ tinh phải `sat_r_w=78`, `gap=8` (thu gọn thành 1 thân khi mở rộng) |
| `3` | **Winged** | `4` | `0` (rounded) | `184×40`, `top=12` | `492×214`, `top=12` | 2 vệ tinh `sat_l_w=78`, `sat_r_w=78`, `gap=8` |
| `4` | **Cut 45°** | `5` | `1` (chamfer) | `340×40`, `top=12` | `488×214`, `top=12` | Bát giác vát góc 45°: `chamfer=10→22` |
| `5` | **Trapezoid** | `6` | `2` (trapezoid) | `364×38`, `top=0` | `512×220`, `top=0` | Hình thang ngược gắn đỉnh: `trap_slant=18→30` |
| `6` | **Stealth Bar** | `7` | `0` (rounded) | `118×9`, `top=4` | `488×214`, `top=12` | Thanh ẩn siêu mảnh `r=4.5→32` |
| `7` | **Orb** | `8` | `0` (rounded) | `40×40`, `top=12` | `488×214`, `top=12` | Hình tròn gọn góc trên `r=20→32` |

### 3.2. Động cơ Vật lý Lò xo (`src/core/spring.rs`)

Sử dụng bộ dao động điều hòa tắt dần (Semi-implicit / Symplectic Euler) với `MAX_SUBSTEP = 0.004s` (4 ms), `dt` kẹp tối đa `0.064s`, tự khóa về đích khi `|pos - target| <= 0.04` và `|vel| <= 0.25`. Bảo toàn vận tốc khi đổi mục tiêu giữa chừng (mid-flight retarget).

| Preset | Index | `stiffness` | `damping` | `mass` | Cảm giác chuyển động |
|---|---:|---:|---:|---:|---|
| **Apple Snappy** *(mặc định)* | `0` | `320.0` | `27.0` | `0.85` | Sắc gọn, phản hồi nhanh kiểu Dynamic Island |
| **Liquid Bouncy** | `1` | `265.0` | `15.5` | `0.90` | Độ nảy hữu cơ, overshoot rõ |
| **Glass Smooth** | `2` | `220.0` | `28.0` | `0.85` | Êm mượt, giảm chấn tới hạn (ít overshoot) |
| **Heavy Slow** | `3` | `130.0` | `19.0` | `1.45` | Đầm, nặng, chuyển hình chậm có chủ đích |

---

## 4. Kiến trúc 8 Cửa sổ Layered & Cơ chế Tương tác

### 4.1. Danh sách 8 cửa sổ (`src/main.rs`)

| Hằng số | ID | Component Slint | Kích thước (px) | Neo vị trí (`WindowAnchor`) | Glass SDF Shape |
|---|---:|---|---|---|---|
| `WIN_DYI` | `0` | `DyiLabWindow` | `560 × 404` | `TopCenter` | `DyiIsland` (động 120Hz) |
| `WIN_DOCK` | `1` | `DockWindow` | `980 × 128` | `BottomCenter` | Động theo số icon/tray |
| `WIN_DOCK_MENU` | `2` | `DockMenuWindow` | `232 × 304` | `TopOffset(0)` | `RoundedRect` `r=14` |
| `WIN_SPOTLIGHT` | `3` | `SpotlightWindow` | `732 × 468` | `TopOffset(148)` | `RoundedRect` `r=18` |
| `WIN_SETTINGS` | `4` | `SettingsWindow` | `920 × 600` | `TopOffset(88)` | `RoundedRect` `r=22` |
| `WIN_TORRENT` | `5` | `TorrentManagerWindow` | `680 × 470` | `TopOffset(118)` | `RoundedRect` `r=18` |
| `WIN_TG_CLOUD` | `6` | `TelegramCloudWindow` | `680 × 470` | `TopOffset(118)` | `RoundedRect` `r=18` |
| `WIN_DEVICES` | `7` | `DevicesPopupWindow` | `432 × 520` | `TopOffset(0)` | `RoundedRect` `r=18` |

### 4.2. Function Bar & Dashed Drop Zone (`ui/dyi_lab.slint`)
- **Function Bar (chiều cao 28px):**
  - Bên trái: 6 `NavPill` đơn sắc (`Media`, `Hệ thống`, `Gửi File`, `Auto Click`, `Scan & Dịch`, và slot thứ 6 linh hoạt mặc định là `FFmpeg` hoặc module phụ đang active) + nút `+4` mở ngăn kéo 2×3 (`FFmpeg`, `Nhận diện`, `Torrent`, `TG Cloud`, `Phone`, `Task Manager`).
  - Bên phải: nút `Reset position` (chỉ hiện khi `is-offset`), nút `Settings`, đồng hồ `clock-text`.
- **Phím tắt cục bộ trên Island:** `1`–`8` (đổi hình thái), `Space` (mở rộng/thu gọn), `H` (mở Settings), `Esc` (unpin & collapse).
- **Dashed Drop Zone Overlay:** Khi kéo thả tệp qua Island (`drag-hover == true`), phủ lớp tối `#040405eb` kèm viền nét đứt (`Path`) tự đổi nhãn & icon theo tab đang chọn: chia sẻ LAN QR, chuyển đổi FFmpeg, tải `.torrent` (luôn mở Torrent Manager), hoặc tải lên Telegram Cloud.

### 4.3. Luật Ứng dụng Toàn màn hình (`src/features/app_rules/module/mod.rs`)
- **5 hành động (`RuleAction`):** `Dim DYI` (`0`), `Stealth DYI` (`1`), `Always Bright` (`2`), `Hide DYI` (`3`), `Game Mode` (`4`).
- **4 chế độ toàn màn hình (`FullscreenMode`):** `Off`, `DimDyi`, `StealthDyi`, `HideDyi`.
- **Phân loại Game tự động (`is_likely_game`):** Mọi cửa sổ `is_d3d_fullscreen == true` hoặc fullscreen không nằm trong danh sách `NON_GAME_FULLSCREEN_PROCS` (trình duyệt, media player, IDE, Office, terminal, remote desktop...) được nhận diện là game.

---

## 5. Bản đồ 14 Module Tính năng & Đối chiếu `pc-dynamic-island.pen`

| Nhóm | Module (`src/features/`) | Tab ID | Trang trong `.pen` | Ghi chú hiện trạng & bổ sung |
|---|---|---:|---|---|
| Island | `sysmon` | `0` | `02 · Hệ thống` | CPU/GPU/RAM/Disk sparklines + tổng Watt PSU |
| Island | `media` | `1` | `01 · Media` | SMTC controls + 6-bar monochrome visualizer + cover |
| Island | `autoclick` | `2` | `04 · Auto Click` | CPS, button, click mode, repeat limit, jitter, hotkey |
| Island | `ocr` | `3` | `05 · Scan & Dịch` | OCR realtime (`Alt+T`), 4 ngôn ngữ (VI/EN/JA/ZH), offline mode |
| Island | `lan` | `4` | `03 · Gửi File (QR)` | Máy chủ LAN, QR, PIN verify, 5 async states |
| Island | `android` | `5` | **→ Dựng thử ở `12`** | *Chưa có trang riêng* — scrcpy + ADB Wi-Fi/USB, Live Mirror, keys |
| Island | `ffmpeg` | `6` | `06 · FFmpeg` | Quay màn hình MP4/GIF, convert preset, NVENC/H.264/H.265 |
| Island | `shazam` | `7` | `07 · Nhận diện nhạc` | Fingerprint audio, radar 120Hz, lyrics, lịch sử, share |
| Island | `torrent` | `8` | `08 · Quản lý Torrent` | Manager `680×470`, Magnet/file checklist, bandwidth/seed |
| Island | `telegram` | `9` | `09 · Telegram Cloud` | Cloud explorer `680×470`, grid 4 cột, chunk upload/download |
| Companion | `dock` | — | `10 · Thanh Dock` | Dock `980×128`, menu `232×304`, auto-hide handle `140×6` |
| Companion | `spotlight` | — | `10 · Thanh Dock` *(r3)* | Tìm kiếm nhanh `732×468` (`Ctrl+Space`), 4 filter pills |
| Companion | `devices` | — | `10 · Thanh Dock` *(r1b)* | Trung tâm điều khiển `432×520`: độ sáng đa màn hình, mixer, USB, pin |
| Companion | `app_rules` | — | **→ Dựng thử ở `12`** | Luật fullscreen & Game Mode cho từng tiến trình |
| Settings | `ui/settings.slint` | — | `11 · Cài đặt chung` | `920×600`, 6 tab sidebar: Chung & Giao diện · Dynamic Island · Thanh Dock · Module (01–09) · Phím tắt · Lưu trữ & Cập nhật |

### Hạng mục dựng thử mới tại tab `12 · DYI Suite — Tổng quan & Dựng thử`
1. **Ma trận 8 Hình thái (`shapes.rs`) & So sánh 4 bề mặt (`glass.rs`):** Obsidian Dark vs Liquid Glass Crystal / Smoked / Aurora.
2. **Module Android Live Mirror (`android.slint`) & Dashed Drop Zone (`dyi_lab.slint`):** 3 trạng thái thu gọn/async, thẻ mở rộng đầy đủ controls, và overlay kéo thả tệp nét đứt.
3. **Desktop Suite hợp nhất (`docs/system-blueprint/`):** Dynamic Island top + **File Explorer Dual-Pane (`F3`)** + **Quick Look (`Space`)** chạy trên `preview-host.exe` (sandbox `256 MiB`) + `indexd` (`MFT/USN`) + Glass Dock bottom.
4. **Kiến trúc 6 Tầng, KPI SLOs & App Rules Fullscreen.**

---

## 6. Kiến trúc 6 Tầng Tiến hóa, KPI/SLO & 12 Bộ Luật Sắt

### 6.1. Sáu tầng kiến trúc đích (`03-architecture-and-source-layout.md`)
- **L5 — Automation & Verification:** `tools/xtask`, `tests/source_checks`, `fuzz/` (8 targets), `tests/e2e/` (VM install/uninstall/rollback, UIA, visual).
- **L4 — User-Facing Apps:** `explorer`, `topbar` + `reshell`, `settings`, `taskmgr`, `installer`, `launcher` & `utilities` (tên binary `<brand>-*.exe`, cấm trùng exe hệ thống).
- **L3 — Background Services & Workers (IPC):** `services/indexd` (`panic = "unwind"`, MFT/USN, `IoPriorityHintVeryLow`), `workers/preview-host` & `workers/video-host` (Job Object: `256 MiB`, `ActiveProcessLimit = 1`, `KILL_ON_JOB_CLOSE`).
- **L2 — Domain Engines & UI Kit (`0% unsafe` ở logic thuần):** `crates/vfs`, `crates/formats`, `crates/ui-kit`, `crates/ipc-proto`.
- **L1 — Safe OS Abstraction (DUY NHẤT CHỨA `unsafe`):** `crates/platform-win` (RAII handles, Registry, SCM, MFT, Shell COM, DWM, Elevation/`user_fs`, Job Object).
- **L0 — Pure Core (`#![forbid(unsafe_code)]`, zero OS deps):** `crates/core-domain` (journal model, query DSL, copy/rename plan, shortcuts, i18n, state machines).

### 6.2. KPI / SLO mục tiêu (`01-goals-and-criteria.md`)

| Chỉ số | Baseline WinRust | Mục tiêu SLO | Ngưỡng chặn CI |
|---|---:|---:|---:|
| RAM idle — Toàn bộ Shell (4 tiến trình) | `46 MB` | `≤ 50 MB` | `+15%` |
| RAM idle — Topbar (không glass) | `7.7 MB` | `≤ 10 MB` | `+15%` |
| RAM idle — Explorer (1 tab rỗng) | `~15–20 MB` | `≤ 25 MB` | `+15%` |
| RAM idle — `indexd` (ổ C: ~1M files) | `53–56.7 MB` | `≤ 55 MB` (`≤ 10 B/slot`) | `+15%` |
| Cold start Explorer → First Paint | `60 ms` | `≤ 75 ms` (SSD) | `≤ 110 ms` |
| Độ trễ truy vấn `indexd` (P95) | `45 ms` | `≤ 40 ms` | `≤ 60 ms` |
| `unsafe` trong `core-*`, `formats`, `ipc-proto` | Rải rác | **`0`** (`#![forbid(unsafe_code)]`) | **`0`** |
| File `.rs` sản xuất (ADR-0001) | 95.6% ≤ 300 dòng | `≥ 98%` ≤ 300, `0` > 500 | `0` mới > 500 |

### 6.3. Tóm tắt 12 Bộ Luật Sắt (`04-rules-and-governance.md`)
1. **ADR-0001:** Hướng tới `≤ 300` dòng/file `.rs`, giới hạn cứng `≤ 500` dòng (trừ bảng tĩnh / FFI glue được duyệt).
2. **Cô lập `unsafe`:** `#![forbid(unsafe_code)]` ở lõi thuần; mọi `unsafe` gom về `platform` kèm `// SAFETY:`.
3. **Clean-Room & License:** Cấm copy code AGPL-3.0 / GPL; giữ `MIT OR Apache-2.0`.
4. **Pure-Core-First:** Tách thuật toán/state/plan khỏi Win32 và UI.
5. **Journal-Before-Mutate:** Ghi giá trị gốc trước mọi thay đổi hệ thống; rollback khi lỗi; đổi tên `.old` thay vì ghi đè `.exe`.
6. **Bảo mật Elevated:** `trust_env()`, `user_fs`/`as_user`, `LOAD_LIBRARY_SEARCH_SYSTEM32`, `PSModulePath = system_modules()`, `curl.exe -q`.
7. **Bẫy Win32:** Cấm `GetMessageW(..) > 0`, `std::env::args()`, `SetTimer(15/16ms)`; dọn stdio sau `FreeConsole()`; dùng `\\?\` cho path dài; cấm trùng tên system `.exe`.
8. **Untrusted Input:** Giới hạn RAM/depth/timeout, cấm `.unwrap()` trên dữ liệu ngoài, cross-OS fuzzing, cách ly worker Job Object.
9. **`source_checks`:** Mã hóa rule thành test CI tự động.
10. **i18n, Shortcuts & UI:** Kiểm tra parity đa ngôn ngữ, shortcut registry tập trung, DPI v2 (100/150/200%), Light/Dark nóng, UIA accessible.
11. **Ngân sách Dependency:** Kiểm soát `Cargo.lock ≤ 550` crates (tránh GPUI fork ~950 crates / WebView2).
12. **Verification Honesty:** Gắn nhãn đúng thang `[built]` → `[pure-tested]` → `[visual-uia-verified]` → `[e2e-vm-passed]` → `[hardware-verified]`.

---

## 7. Tích hợp Ý tưởng Trực tiếp từ WinRust & Smooth (Clean-Room Concept Synthesis)

### 7.1. Kiểm toán Bản quyền & Ranh giới Clean-Room

Tuân thủ nghiêm ngặt quy trình Clean-Room tại [.agents/skills/clean-room-adaptation/SKILL.md](../.agents/skills/clean-room-adaptation/SKILL.md):

| Repo tham khảo | Giấy phép | Phạm vi tiếp nhận vào DYI v2 | Kiểm soát CI |
|---|---|---|---|
| **[HuhDept/WinRust](https://github.com/HuhDept/WinRust)** | `MIT / Apache-2.0` *(permissive)* | Kế thừa kiến trúc đa tiến trình, Desktop-as-Installer, *Try 15 minutes*, Explorer (`60 ms`, ZIP/7z browse-as-folder), `rust-search` (`45 ms` MFT, calc, `kill`, Mod Store), `rtaskmgr-win32` (`Speed` profiles, `What's slow`), `reshell` watchdog & Journal hoàn tác | `cargo deny check licenses` |
| **[fursonek/smooth](https://github.com/fursonek/smooth)** | `GPL-3.0` *(copyleft)* | **CHỈ tiếp nhận ý tưởng UX & đặc tả hành vi mức khái niệm (Clean-Room)**. Tuyệt đối **0 dòng code** sao chép, dịch sát hay dùng tên hàm nội bộ | `cargo deny` + `source_checks` (chặn header `GPL-3.0` / `AGPL-3.0`) |
| **DYI v2 (đầu ra)** | `MIT OR Apache-2.0` | Thiết kế & triển khai độc lập hoàn toàn bằng Rust + Slint + `platform-win` | `source_checks` + SBOM |

### 7.2. Ma trận Hợp nhất (WinRust × Smooth × DYI → DYI v2)

| Phân hệ | WinRust (`Apache-2.0`) | Smooth *(Clean-Room UX)* | DYI hiện tại | Thiết kế đích **DYI v2** |
|---|---|---|---|---|
| **Bar / Dock** | Multi-monitor edge bar, 13 styles + Saved Looks, 15 ngôn ngữ đổi nóng `<1s` | Modular Floating Glass Islands, kéo sắp xếp/gộp 1 dải, wallpaper tint, icon hop & đèn hổ phách | Dock cố định `980×128` + Liquid Glass `glass.rs` | Thanh **5 Đảo kính mô-đun** có thể tách rời hoặc gộp dải liền; tôn trọng Energy Saver / High Contrast / Reduced Motion |
| **Central Pill & Home Panel** | Dynamic Island + lịch dưới ngày | 1 Pill mở ra **Home Panel**: Nhạc + Lyrics, Timer/Focus, **Lịch Âm Việt Nam**, Video Call 1 chạm, **Stash kéo thả 2 chiều**, Screenshot/Download fly-in, OTP RAM-only, Mic/Cam dot | 10 tab chức năng (`sysmon`, `media`, `ocr`, `lan`, `android`, `ffmpeg`, `shazam`, `torrent`, `telegram`, `autoclick`) | Hợp nhất **Home Panel** bên cạnh các tab công cụ kỹ thuật; giữ 8 hình thái 120Hz |
| **AI Limits & Agents** | — | Vòng tròn quota theo phiên + tuần, dự báo nhịp dùng/thời gian reset nhiều tài khoản; cảnh báo agent xong/cần duyệt | Chưa có | **AI Quota Island** đọc dữ liệu cục bộ (không đăng nhập) + tab **Agents** trong Home Panel |
| **Clipboard (`Win+V`)** | — | Lịch sử mã hóa theo tài khoản Windows, xem trước ảnh, OCR ảnh, link → QR, tự lọc mật khẩu/API key | Chưa có | Popup **Visual Clipboard** mã hóa **DPAPI**, lọc secret tự động, hành động OCR/QR 1 chạm |
| **Start/Search & `Alt+Tab`** | `rust-search` MFT `45 ms`, calc, `kill`, Mod Store ký Ed25519 | Pinned App Folders kéo gộp, chịu lỗi gõ & sai bộ gõ, `today + 90`, `timer 10`, Live `Alt+Tab` lọc chữ/số/`Del` đóng | `Spotlight` `732×468` (`Ctrl+Space`) | **Smart Start/Search** tích hợp MFT `indexd` + **Live `Alt+Tab`** trực quan |
| **Quick Settings (`Win+A`)** | VPN tile, Volume Mixer, Night Light | BT battery rings, Color Picker eyedropper, độ sáng màn hình ngoài, USB Open/Eject | `DevicesPopupWindow` `432×520` | Nâng cấp thành **Quick Settings** tùy biến tile + Eyedropper + USB Eject |
| **Installer / Guard / Speed** | Desktop-as-Installer + *Try 15m*, Journal hoàn tác, `rtaskmgr-win32` (`Game`/`Work`, EcoQoS, `What's slow`) | `--try` song song taskbar gốc, Guard `<1 MB` tự khôi phục taskbar, In-Pill 1-click Update có auto-rollback, build attestation | Chưa có installer desktop | **Mini-Desktop Installer** + chế độ `--try` / *Try 15m* + **Guard `<1 MB`** + **In-Pill Update** + **Speed Profiles** |

### 7.3. Đặc tả 6 Cụm Tính năng Mới trong DYI v2
1. **Modular Floating Glass Islands Bar:** 5 đảo kính độc lập (`Start & Virtual Desktops`, `Apps` kèm hover media preview & đèn hổ phách, `Central Morphing Pill`, `Telemetry & AI Quota`, `Weather / Tray / Clock`), hỗ trợ chuyển giữa **Segmented Islands** và **Unified Strip**; micro-physics bấm lún/nhảy và tự tắt animation khi bật Windows *Reduced Motion*, *Energy Saver* hoặc *High Contrast*.
2. **Central Pill → Home Panel:** 5 tab nội bộ (`Tổng quan`, `Nhạc & Lời`, `Stash (3)`, `Lịch Âm`, `Agents (2)`) + bộ đếm Focus. Hỗ trợ **Lịch Âm Việt Nam** hiển thị dưới ngày dương, nút **`Tham gia Meet`** 1 chạm, **Stash** kéo thả 2 chiều, **Screenshot Fly-in** (`Kéo ra Chat` / `Vẽ chú thích` / `OCR chữ`), **OTP RAM-only** (tự xóa sau 60s, không ghi đĩa trừ khi ghim), và chấm chỉ báo Mic/Cam.
3. **AI Plan Limits Tracker:** Theo dõi hạn mức nhiều tài khoản AI coding qua file/status cục bộ (không giữ credential, không tự đăng nhập), hiển thị bằng vòng ring gọn trên Bar và popover chi tiết (% phiên, % tuần, thời gian reset, dự báo nhịp tiêu thụ).
4. **Visual Clipboard (`Win+V` · DPAPI):** Lọc theo `Tất cả` / `Ảnh` / `Văn bản` / `Tệp`, xem trước thumbnail ảnh kèm nút `OCR chữ`, chuyển link sang `Tạo QR`, xem swatch mã màu (`#38BDF8`), tự bỏ qua mục đánh dấu riêng tư từ trình quản lý mật khẩu và chuỗi giống API key.
5. **Smart Search & Live `Alt+Tab`:** Hỗ trợ biểu thức ngày (`today + 90`), lệnh nhanh (`timer 10`, `kill node`, `mods`), sửa sai bộ gõ VI/EN, thư mục ứng dụng kéo gộp (`Dev Tools`), và chuyển cửa sổ `Alt+Tab` trực quan (gõ để lọc, phím số nhảy nhanh, `Del` để đóng).
6. **An toàn Shell 2 lớp & Speed Profiles:** Cài đặt theo dạng *Desktop-as-Installer* (bấm chọn từng component + *Try 15 minutes* / `--try` không chạm taskbar gốc), **Guard Process `< 1 MB`** tự khôi phục taskbar nếu tiến trình chính thoát bất ngờ, **In-Pill Update 1 chạm** có auto-rollback + SHA-256 attestation, và 4 công tắc đảo ngược 100% từ `rtaskmgr-win32` (`Game Profile`, `Work Profile`, `EcoQoS app thu nhỏ`, `What's Slow · DPC/Boot`).

### 7.4. Ánh xạ sang Tab dựng thử `13 · DYI v2 — WinRust × Smooth`
- `01 · Modular Floating Glass Islands`: mockup 5 đảo kính trên nền wallpaper gradient kèm hover preview Spotify + 3 thẻ chế độ (`Segmented`, `Unified Strip`, `--try` & Accessibility).
- `02 · Home Panel, Stash & AI Limits`: bảng `Home Panel` 5 tab (`Nhạc & Lời`, `Lịch Âm + Meet`, `Stash`, `Agents`), cộng `Screenshot Fly-in`, `OTP RAM-only` và `AI Plan Limits Popover`.
- `03 · Clipboard, Quick Settings & Live Alt+Tab`: lưới 3 cột đầy đủ tương tác `Win+V` DPAPI, `Win+A` Eyedropper/USB Eject và Smart Search + `Alt+Tab`.
- `04 · Desktop Installer, Speed Profiles & Clean-Room`: `Mini-Desktop Installer` + `In-Pill Update & Guard Strip`, `Speed Profiles` và bảng kiểm toán pháp lý Clean-Room.
