---
name: untrusted-parser-fuzz
description: >-
  Viết, gia cố và fuzz các bộ phân tích dữ liệu không tin cậy từ đĩa, mạng, IPC
  hoặc script người dùng (archive ZIP/7z/tar, ảnh/EXIF, Office/PDF, MFT data runs,
  IPC frames, query DSL, journal, FFmpeg/media metadata, Rhai sandbox). Kích hoạt khi
  xử lý dữ liệu ngoài hoặc thêm fuzz target.
---

# Untrusted Parser Hardening & Cross-OS Fuzzing

Ngăn chặn panic, OOM, DoS, zip bomb và path traversal từ dữ liệu bên ngoài theo mô hình Cross-OS fuzzing (tham khảo mẫu tại [09-source-code-blueprint.md](../../../docs/system-blueprint/09-source-code-blueprint.md)).

## Quy trình bắt buộc

1. **Cô lập crate thuần độc lập OS:**
   - Đặt parser trong crate có `#![forbid(unsafe_code)]` và **không phụ thuộc Win32** để biên dịch và fuzz được trên Linux.
2. **Đặt giới hạn tài nguyên cứng (hard caps):**
   - Khai báo tường minh `max_bytes`, `max_depth`, `max_entries`, `max_expansion_ratio` (chống zip bomb) và `timeout`.
   - Chặn path traversal (`..`, ổ đĩa tuyệt đối, ADS, đường dẫn thoát thư mục đích) khi giải nén.
   - Dùng phép toán an toàn (`checked_add`, `checked_mul`, `try_reserve`), tuyệt đối không `.unwrap()` / `.expect()` hoặc slice index không kiểm tra biên trên dữ liệu ngoài.
3. **Cách ly tiến trình cho workload nặng:**
   - Decode media/video, PDF, Office, FFmpeg hoặc thư viện C/C++ phức tạp phải chạy trong worker process riêng (`preview-host` / `video-host`) dưới Windows Job Object (`KILL_ON_JOB_CLOSE`, RAM limit ~256 MiB, `ActiveProcessLimit = 1`, timeout 3–5 giây).
4. **Dựng Fuzzing 2 chế độ (Cross-OS):**
   - **Linux CI / WSL2 (LibFuzzer + ASan):** `cargo-fuzz` yêu cầu Rust **nightly** trên Linux (không ổn định trên Windows MSVC). Tạo target tại `fuzz/fuzz_targets/<name>.rs` và chạy:
     ```bash
     cargo +nightly fuzz run <target> -- -max_total_time=120
     ```
   - **Windows stable PR CI (Corpus Replay tất định):** Lưu seed & reproducer tối giản vào `fuzz/corpus/<target>/` và viết integration test `fuzz_corpus_replay.rs` đọc toàn bộ file trong thư mục đó chạy trực tiếp bằng `cargo test` trên Windows MSVC.

## Kiểm tra & Xác minh

- Xác nhận parser pass `fuzz_corpus_replay` (0 panic, 0 OOM) trên Windows stable.
- Chạy smoke fuzz ≥ 2–5 phút trên Linux/WSL2 nightly trước khi mở PR đối với parser mới hoặc thay đổi lớn.
- Mọi crash tìm thấy phải thêm reproducer vào `fuzz/corpus/<target>/` để chống hồi quy vĩnh viễn.

## Cấm kỵ

- Không giả định `cargo-fuzz` chạy thẳng trên Windows MSVC stable.
- Không parse không giới hạn dung lượng (ví dụ `read_to_end` vào `Vec` cho file người dùng không giới hạn).
- Không chạy trực tiếp decoder video/PDF nặng trong tiến trình UI chính.
