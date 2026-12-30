# 01. Mục tiêu & Tiêu chí Thành công (Goals, KPIs & Quality Gates)

---

## 1. Tầm nhìn (North Star)

Xây dựng một **Hệ sinh thái Shell & Công cụ Windows hiệu năng cao bằng Rust** (tiến hóa từ nền tảng WinRust), đạt được điểm cân bằng vàng chưa dự án nào hiện tại đạt trọn vẹn:

> **Gọn nhẹ, kỷ luật file & đa tiến trình như WinRust**
> **+ Cô lập `unsafe` & Fuzzing chặt như RustyFiles**
> **+ Kiểm thử tự động (`source_checks`, UIA, Visual, Perf) & cách ly tiến trình như Arke**
> **+ Kiểm chứng E2E thực tế trên máy Windows sạch cho mọi bản phát hành.**

---

## 2. Mục tiêu Chiến lược theo 3 Chân trời

### Chân trời 1 — Nền móng An toàn & Kiểm chứng được (Ngắn hạn: Phase 0–2, Tuần 1–10)
1. **Triệt tiêu vùng mù kiểm chứng:** Chấm dứt tình trạng tính năng mới chỉ dừng ở *"built, tests; not run on a live system"* (điểm yếu hiện hữu trong `ROADMAP.md` của WinRust).
2. **Cô lập `unsafe` có hệ thống:** Giảm dần 7,507 khối `unsafe` rải rác của WinRust xuống còn tập trung trong lớp `platform-win`; đạt **0 `unsafe`** ở toàn bộ crate thuần logic (`core-*`, `formats`, `ui-model`).
3. **Tự động hóa rào chắn kiến trúc:** 100% quy tắc kiến trúc quan trọng được thực thi bằng máy (`xtask` + `source_checks` + ADR-0001 + `cargo-deny`), không dựa vào trí nhớ người review.
4. **Dựng dây chuyền E2E & Fuzzing:** Có tối thiểu 6 fuzz targets chạy định kỳ và harness E2E tự động chạy trên Windows VM snapshot cho vòng đời cài đặt / cập nhật / gỡ bỏ / tác vụ file.

### Chân trời 2 — Nâng tầm Năng lực Cốt lõi (Trung hạn: Phase 3–4, Tuần 11–20)
1. **File Explorer thế hệ mới:** Phản hồi mượt ở thư mục ≥ 100,000 file, hỗ trợ Quick Look bấm `Space`, Preview tách tiến trình (`preview-host`), Archive engine đa định dạng (`zip`/`7z`/`tar`/`zstd`), Virtual FS (Local, MTP, SMB, SFTP/WebDAV).
2. **Indexing Daemon `indexd` chuẩn hóa:** Khởi động nhanh, đọc MFT + USN Journal ở mức ưu tiên I/O thấp (`IoPriorityHintVeryLow`), giao thức IPC versioned có backpressure và hỗ trợ tìm kiếm tức thì dưới 50 ms.
3. **Shell Suite bền bỉ:** Topbar đa màn hình, Settings độc lập Explorer, Task Manager và Watchdog tự phát hiện & khôi phục Windows Shell (`explorer.exe` / taskbar) trong **≤ 12 giây** (phát hiện ≤ 10s, bước restore ≤ 2s) nếu có sự cố bất ngờ.

### Chân trời 3 — Hệ sinh thái & Phân phối Tin cậy (Dài hạn: Phase 5, Tuần 21–24+)
1. **Phân phối đạt chuẩn niềm tin:** Code-signing + Ed25519 manifest signing (tách key Stable/Dev), quét VirusTotal tự động trước khi release, SBOM minh bạch.
2. **Mở rộng an toàn:** Hệ thống Mod Rhai sandboxed có permission rõ ràng và chữ ký kiểm duyệt; hệ thống Theme dựa trên semantic token gọn nhẹ.

---

## 3. Bộ Tiêu chí Định lượng (Quantitative KPIs & SLOs)

Mọi mục tiêu phải đo được bằng số liệu khách quan trên CI hoặc máy chuẩn (benchmark hardware baseline):

### 3.1. Tiêu chí Sức khỏe Mã nguồn (Code Health)
| Chỉ số | Hiện trạng WinRust | Mục tiêu Phase 2 | Mục tiêu Phase 5 | Cơ chế đo |
|---|---:|---:|---:|---|
| File production > 500 dòng (không phải ngoại lệ ADR-0001) | **2 file grandfathered** (`view-bar-spotify/src/{widget,scene}.rs`) | **0 file mới** | **0 file toàn repo** | `xtask adr` |
| Tỉ lệ file production được kiểm tra ≤ 300 dòng | **95.6%** (1,466 / 1,534 file; 68 file > 300) | **≥ 96%** (không lùi) | **≥ 98%** | `xtask adr --stats` |
| Tỉ lệ `unsafe` nằm ngoài `platform-win` | **100%** (7,507 tổng; **90.7%** nằm ngoài `common/`, cao nhất ở `topbar` 2,527 & `rust-explorer` 1,905) | **≤ 40%** | **0%** (ngoại trừ WndProc allowlist) | `source_checks` |
| `unsafe` trong `core-*`, `formats`, `ui-model` | Rải rác | **0** | **0** (`#![forbid(unsafe_code)]`) | Compiler + `source_checks` |
| Tổng package trong `Cargo.lock` | 453 | ≤ 500 | **≤ 550** (chống phình như 950 của GPUI) | `xtask check-deps` |
| Vi phạm Clippy (`-D warnings`) | 0 | **0** | **0** | `xtask check` |
| Vi phạm License (cấm GPL/AGPL) | Chưa tự động | **0** | **0** | `cargo deny check licenses` |

### 3.2. Tiêu chí Kiểm thử & Độ tin cậy (Testing & Reliability)
| Chỉ số | Hiện trạng WinRust | Mục tiêu Phase 2 | Mục tiêu Phase 5 | Cơ chế đo |
|---|---:|---:|---:|---|
| Tỉ lệ dòng code test / tổng Rust | 23.0% | ≥ 28% | **≥ 33%** (tiệm cận 36% của Arke) | `xtask metrics` |
| Fuzz targets cho untrusted parsers | 0 trong CI | ≥ 6 targets | ≥ 10 targets (nightly + regression corpus) | `cargo-fuzz` / LibFuzzer |
| Kịch bản E2E tự động trên Windows VM | 0 (thủ công) | ≥ 8 kịch bản lõi | ≥ 25 kịch bản phủ mọi plugin | `xtask e2e` |
| Tỉ lệ pass Uninstall -> Clean System Diff | Chưa đo tự động | **100%** (Explorer + Topbar + Search) | **100%** (mọi plugin trừ `purge`) | VM Registry/File Diff |
| Visual + UIA Regression Gate | `shot-all.ps1` thủ công | Tự động trên PR UI (Light/Dark, 100/150%) | Tự động 100/150/200% + UIA tree assert | CI `visual-uia.yml` |
| Crash của worker preview làm sập Explorer | N/A (in-process) | **0%** | **0%** (worker tự restart < 500 ms) | E2E Fault Injection |

### 3.3. Tiêu chí Hiệu năng & Tài nguyên (Performance SLOs)
| Chỉ số | Baseline WinRust đã đo | Ngưỡng đạt (Target SLO) | Ngưỡng chặn CI (Hard Regression Limit) | Ghi chú |
|---|---:|---:|---:|---|
| **RAM idle — Topbar (không glass)** | 7.7 MB | **≤ 10 MB** Private WS | Không tăng > +15% so với baseline | Kế thừa lợi thế nhẹ đã đo của WinRust |
| **RAM idle — Topbar (Liquid Glass)** | 133 MB (panel mở) | **≤ 135 MB** (đóng panel trả RAM) | Không tăng > +15% | Không giữ bitmap sau khi đóng flyout |
| **RAM idle — Toàn bộ Shell (4 tiến trình)** | 46 MB (vs 366 MB Explorer) | **≤ 50 MB** tổng Private WS | Không tăng > +15% | Topbar + Explorer + Shell helper + Watchdog |
| **RAM idle — Explorer (1 tab rỗng)** | ~15–20 MB | **≤ 25 MB** Private WS | Không tăng > +15% | So sánh với Windows Explorer (~60–120 MB) |
| **RAM idle — `indexd` (ổ C: / ~1M files NTFS)** | 53–56.7 MB (10B/slot) | **≤ 55 MB** Private WS (**≤ 10 B/slot**) | Không tăng > +15% | Giữ cấu trúc slot 10 bytes đã tối ưu ở WinRust v0.5.7 |
| **CPU idle toàn bộ nền (bar + indexd + shell)** | ~0.76 ms/s (0.5 + 0.26) | **≤ 1.0 ms/s** | ≤ 2.0 ms/s | Event-driven (WinEvent/USN), cấm polling dày |
| **Cold start Explorer -> First Paint** | 60 ms (vs 420 ms Explorer) | **≤ 75 ms** (SSD) | ≤ 110 ms | Không đánh mất tốc độ 7× của WinRust |
| **Mở thư mục 100,000 file -> tương tác được** | Chưa benchmark chuẩn | **≤ 400 ms** | ≤ 700 ms | Virtualized list + demand-paced thumbnails |
| **Độ trễ truy vấn `indexd` (P95, toàn ổ C:)** | 45 ms | **≤ 40 ms** | ≤ 60 ms | Named pipe framing + in-memory index |
| **Dung lượng Installer tổng hợp (x64)** | ~15–20 MB | **≤ 25 MB** (nhúng toàn bộ exe) | ≤ 35 MB | Giữ `opt-level = "s"` mặc định, `"3"` cho hot crates |

### 3.4. Tiêu chí Bảo mật & An toàn Hệ thống (Security Gates)
- **Zero Privilege Escalation:** Mọi tiến trình chạy elevated (`topbar`, `taskmgr`, `installer`) PHẢI gọi `trust_env()`, dùng `user_fs` khi ghi vào user profile, dùng `as_user` khi spawn app người dùng, và tải DLL tùy chọn bằng `LOAD_LIBRARY_SEARCH_SYSTEM32`.
- **100% Reversible Install:** Mọi thao tác cài đặt trong `src/install/` ghi giá trị cũ vào journal *trước khi* thay đổi hệ thống; cài lỗi tự rollback ngay; gỡ cài đặt khôi phục trạng thái cũ (ngoại trừ công cụ phá hủy có xác nhận rõ như `purge`).
- **Cryptographic Integrity:** Mọi bản cập nhật tự động và mọi mod được gắn nhãn "Verified" PHẢI xác thực chữ ký Ed25519 và SHA-256 trước khi thực thi.

---

## 4. Cổng Chất lượng (Quality Gates) & Definition of Done (DoD)

### 4.1. DoD cho mỗi Pull Request (PR Gate)
Một PR chỉ được merge khi vượt qua **100%** các cổng sau:
1. **Build & Lint:** `xtask check` (clippy `-D warnings` + toàn bộ unit tests workspace & standalone crates) pass trên Windows x64.
2. **Architecture Gate:** `source_checks` pass + ADR-0001 check pass (không đưa file nào vượt 500 dòng, không làm phình file đã vượt 500).
3. **Security & License Gate:** `cargo deny check` pass (không dính GPL/AGPL, không lỗ hổng advisory mức High/Critical).
4. **Pure Test Gate:** Mọi logic mới không phụ thuộc Win32 đều có unit test đi kèm; mọi parser untrusted mới đều có fuzz target hoặc regression testcase.
5. **UI Gate (nếu chạm UI):** Screenshot Light/Dark ở 100% & 150% DPI + `uia-scan` pass không lỗi cây accessibility.
6. **Honesty Label:** Mô tả PR ghi rõ cấp độ đã kiểm chứng theo thang thống nhất tại Rule 12: `[built]` | `[pure-tested]` | `[visual-uia-verified]` | `[e2e-vm-passed]` | `[hardware-verified]`. **Cấm khai báo hoàn thành thực tế nếu chưa chạy thật.**

### 4.2. DoD cho mỗi Bản phát hành (Release Gate)
1. Pass full matrix CI trên **Windows x64 + Windows ARM64**.
2. Pass **100% bộ E2E trên Windows 11 VM sạch** (checkpoint -> install -> smoke -> theme/DPI switch -> reboot -> upgrade -> uninstall -> clean diff).
3. Không có regression quá ngưỡng ở `perf.yml` (RAM, CPU idle, search latency, binary size).
4. Corpus fuzzing chạy ≥ 1 giờ không phát sinh crash/OOM/panic mới.
5. Kiểm tra trên máy vật lý tối thiểu cho: multi-monitor, touchpad gesture, sleep/wake, GPU/HDR.
6. Artifact được ký manifest Ed25519, tạo SBOM và kiểm tra VirusTotal clean (hoặc ghi nhận rõ false positive nếu chưa có EV cert).
