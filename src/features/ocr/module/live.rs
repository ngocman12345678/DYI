use super::{
    capture_and_ocr_blocks_native,
    overlay::{source_at, CaptionBox, Overlay, Region},
    translate_dispatch, OcrBlock, OcrSnapshot, TargetLang,
};
use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_millis(100);

enum StreamMsg {
    Block {
        key: String,
        index: usize,
        text: String,
        started_at: Instant,
    },
    Done {
        key: String,
        started_at: Instant,
        result: Result<Vec<String>, String>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct LiveUpdate {
    pub original: String,
    pub translated: String,
    pub status: String,
    pub is_scanning: bool,
    pub is_error: bool,
    pub error_title: String,
    pub error_detail: String,
    pub paused: bool,
    pub latency_ms: u32,
    pub block_count: u32,
}

impl LiveUpdate {
    fn info(original: String, translated: String, status: String) -> Self {
        Self {
            original,
            translated,
            status,
            is_scanning: false,
            is_error: false,
            error_title: String::new(),
            error_detail: String::new(),
            paused: false,
            latency_ms: 0,
            block_count: 0,
        }
    }
}

#[derive(Default)]
struct Dialogue {
    previous: String,
    current: String,
    cache: VecDeque<(String, String)>,
}

impl Dialogue {
    // Wait for two consecutive reads to agree, including when a subtitle disappears.
    fn observe(&mut self, text: &str) -> bool {
        let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean != self.previous {
            self.previous = clean;
            return false;
        }
        if clean == self.current {
            return false;
        }
        self.current = clean;
        true
    }

    fn cached(&self) -> Option<&str> {
        self.cache
            .iter()
            .find(|(source, _)| source == &self.current)
            .map(|(_, value)| value.as_str())
    }

    fn remember(&mut self, source: String, translation: String) {
        self.cache.push_front((source, translation));
        self.cache.truncate(64);
    }
}

pub(super) struct Session {
    overlay: Overlay,
    region: Region,
    source: windows::Win32::Foundation::HWND,
    paused: bool,
    overlay_hidden: bool,
    dialogue: Dialogue,
    blocks: Vec<OcrBlock>,
    partial_lines: Vec<Option<String>>,
    next_scan: Instant,
    pending: Option<Receiver<StreamMsg>>,
    displayed: String,
    requested: String,
    next_request: Instant,
    countdown: Option<u64>,
    last_ocr_ms: u32,
    last_latency_ms: u32,
    empty_reads: u32,
    pub(super) translate: fn(&str, TargetLang, bool) -> Result<String, String>,
}

fn default_live_translate(text: &str, lang: TargetLang, offline: bool) -> Result<String, String> {
    translate_dispatch(text, lang, offline).map(|(tr, _)| tr)
}

impl Session {
    pub(super) fn start(region: Region) -> Result<Self, String> {
        let overlay = Overlay::new(region)?;
        Ok(Self {
            region,
            source: source_at(region),
            paused: false,
            overlay_hidden: false,
            overlay,
            dialogue: Dialogue::default(),
            blocks: Vec::new(),
            partial_lines: Vec::new(),
            next_scan: Instant::now() + Duration::from_millis(25),
            pending: None,
            displayed: String::new(),
            requested: String::new(),
            next_request: Instant::now(),
            countdown: None,
            last_ocr_ms: 0,
            last_latency_ms: 0,
            empty_reads: 0,
            translate: default_live_translate,
        })
    }

    #[cfg(test)]
    pub(super) fn seed(&mut self, original: &str, translated: &str) {
        self.dialogue.remember(original.into(), translated.into());
    }

    pub(super) fn region(&self) -> Region {
        self.region
    }

    pub(super) fn set_overlay_hidden(&mut self, hidden: bool) {
        self.overlay_hidden = hidden;
        self.overlay.set_hidden(hidden);
    }

    pub(super) fn reset_language(&mut self) {
        self.dialogue = Dialogue::default();
        self.blocks.clear();
        self.partial_lines.clear();
        self.pending = None;
        self.countdown = None;
        self.requested.clear();
        self.displayed.clear();
        self.empty_reads = 0;
        self.overlay.show("");
    }

    pub(super) fn tick(
        &mut self,
        lang: TargetLang,
        offline_mode: bool,
    ) -> Result<Option<LiveUpdate>, String> {
        self.overlay.pump();
        if Instant::now() < self.next_scan {
            return Ok(None);
        }
        self.next_scan = Instant::now() + INTERVAL;
        let (x, y, w, h) = self.region;
        // Never translate the app that replaced the selected window at the region centre.
        if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(self.source) }.as_bool() {
            return Err("Cửa sổ nguồn đã đóng".to_owned());
        }
        if source_at(self.region) != self.source {
            if self.paused {
                return Ok(None);
            }
            self.paused = true;
            self.overlay.show("");
            self.dialogue.current.clear();
            self.dialogue.previous.clear();
            self.displayed.clear();
            self.countdown = None;
            self.requested.clear();
            let mut upd = LiveUpdate::info(
                String::new(),
                String::new(),
                "Tạm dừng · Quay lại cửa sổ nguồn".into(),
            );
            upd.paused = true;
            return Ok(Some(upd));
        }
        let resumed = std::mem::take(&mut self.paused);
        let ocr_started = Instant::now();
        let blocks = capture_and_ocr_blocks_native(x, y, w, h)?;
        let ocr_ms = ocr_started.elapsed().as_millis().min(9999) as u32;
        self.last_ocr_ms = ocr_ms;
        if source_at(self.region) != self.source {
            return Ok(None);
        }
        let joined_text = blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let changed = self.dialogue.observe(&joined_text);
        if !blocks.is_empty() {
            self.blocks = blocks;
            self.empty_reads = 0;
        } else {
            self.empty_reads = self.empty_reads.saturating_add(1);
            if changed {
                self.blocks.clear();
            }
        }
        let mut update = resumed.then(|| {
            let mut u = LiveUpdate::info(
                String::new(),
                String::new(),
                "Đang chờ văn bản trong vùng chọn...".to_owned(),
            );
            u.is_scanning = true;
            u.latency_ms = ocr_ms;
            u
        });
        if self.blocks.is_empty() && self.displayed.is_empty() && self.empty_reads == 4 {
            // Clear initial scanning skeleton if region genuinely has no text right now.
            self.overlay.show("");
            let mut u = LiveUpdate::info(
                String::new(),
                String::new(),
                "Không tìm thấy văn bản trong vùng chọn".to_owned(),
            );
            u.is_error = true;
            u.error_title = "Không tìm thấy văn bản trong vùng chọn".to_owned();
            u.error_detail = "Vùng chọn quá mờ hoặc chưa có chữ — thử quét vùng khác".to_owned();
            u.latency_ms = ocr_ms;
            update = Some(u);
        }
        if changed {
            self.overlay.show("");
            self.partial_lines.clear();
            self.countdown = None;
            self.requested.clear();
            self.displayed.clear();
            let mut u = LiveUpdate::info(
                self.dialogue.current.clone(),
                String::new(),
                if self.dialogue.current.is_empty() {
                    "Đang chờ văn bản trong vùng chọn...".to_owned()
                } else {
                    "Đang nhận diện chữ (OCR)...".to_owned()
                },
            );
            u.is_scanning = !self.dialogue.current.is_empty();
            u.latency_ms = ocr_ms;
            u.block_count = self.blocks.len() as u32;
            update = Some(u);
        }
        let mut clear_pending = false;
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok(StreamMsg::Block {
                        key,
                        index,
                        text,
                        started_at,
                    }) => {
                        if key == self.dialogue.current && !self.blocks.is_empty() {
                            if self.partial_lines.len() != self.blocks.len() {
                                self.partial_lines = vec![None; self.blocks.len()];
                            }
                            if index < self.partial_lines.len() {
                                self.partial_lines[index] = Some(text);
                                let boxes: Vec<CaptionBox> = self
                                    .blocks
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(i, b)| {
                                        let t = self.partial_lines.get(i)?.as_ref()?;
                                        Some(CaptionBox {
                                            text: t.clone(),
                                            x: b.x,
                                            y: b.y,
                                            width: b.width,
                                            height: b.height,
                                            font_height: b.font_height,
                                            bg_rgb: b.bg_rgb,
                                        })
                                    })
                                    .collect();
                                if !boxes.is_empty() {
                                    self.overlay.show_boxes(&boxes);
                                    let partial_joined = boxes
                                        .iter()
                                        .map(|b| b.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    let mut u = LiveUpdate::info(
                                        key,
                                        partial_joined,
                                        format!("Đang dịch · AUTO → {}", lang.label()),
                                    );
                                    u.latency_ms = self.last_ocr_ms.saturating_add(
                                        started_at.elapsed().as_millis().min(9999) as u32,
                                    );
                                    u.block_count = boxes.len() as u32;
                                    update = Some(u);
                                }
                            }
                        }
                    }
                    Ok(StreamMsg::Done {
                        key,
                        started_at,
                        result,
                    }) => {
                        clear_pending = true;
                        let total_ms = self
                            .last_ocr_ms
                            .saturating_add(started_at.elapsed().as_millis().min(9999) as u32);
                        self.last_latency_ms = total_ms;
                        match result {
                            Ok(translated_lines) => {
                                let joined_tr = translated_lines.join("\n");
                                self.dialogue.remember(key, joined_tr);
                            }
                            Err(err) if err.starts_with(super::RATE_LIMIT) => {
                                self.requested.clear();
                                self.countdown = None;
                            }
                            Err(err) if key == self.dialogue.current => {
                                self.overlay.show("");
                                let mut u = LiveUpdate::info(key, String::new(), err.clone());
                                u.is_error = true;
                                u.error_title =
                                    "Không tìm thấy văn bản hoặc mất mạng dịch".to_owned();
                                u.error_detail = err;
                                u.latency_ms = total_ms;
                                u.block_count = self.blocks.len() as u32;
                                update = Some(u);
                            }
                            Err(_) => {}
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Err("Tiến trình dịch đã dừng".to_owned());
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if clear_pending {
            self.pending = None;
            self.partial_lines.clear();
        }
        let current = &self.dialogue.current;
        if current.is_empty() || current != &self.dialogue.previous {
            return Ok(update);
        }
        if let Some(translated) = self.dialogue.cached() {
            if self.displayed != *current {
                let translated_owned = translated.to_owned();
                if self.blocks.is_empty() {
                    self.overlay.show(&translated_owned);
                } else {
                    let tr_lines: Vec<&str> = translated_owned.lines().collect();
                    let boxes: Vec<CaptionBox> = self
                        .blocks
                        .iter()
                        .enumerate()
                        .map(|(i, b)| {
                            let txt = if self.blocks.len() == 1 {
                                translated_owned.clone()
                            } else {
                                tr_lines
                                    .get(i)
                                    .copied()
                                    .unwrap_or(b.text.as_str())
                                    .to_string()
                            };
                            CaptionBox {
                                text: txt,
                                x: b.x,
                                y: b.y,
                                width: b.width,
                                height: b.height,
                                font_height: b.font_height,
                                bg_rgb: b.bg_rgb,
                            }
                        })
                        .collect();
                    self.overlay.show_boxes(&boxes);
                }
                self.displayed.clone_from(current);
                let mut u = LiveUpdate::info(
                    current.clone(),
                    translated_owned,
                    format!("Đang dịch · AUTO → {}", lang.label()),
                );
                u.latency_ms = if self.last_latency_ms > 0 {
                    self.last_latency_ms
                } else {
                    self.last_ocr_ms
                };
                u.block_count = self.blocks.len().max(1) as u32;
                update = Some(u);
            }
        } else if self.pending.is_none()
            && self.requested != *current
            && Instant::now() >= self.next_request
        {
            let has_local_fallback = super::offline::find_model_dir(lang).is_some();
            if !offline_mode && !has_local_fallback {
                if let Some(seconds) = super::cooldown::remaining() {
                    if self.countdown != Some(seconds) {
                        self.countdown = Some(seconds);
                        self.overlay.show("");
                        let mut u = LiveUpdate::info(
                            current.clone(),
                            String::new(),
                            format!("Google (429) · Tự thử lại sau {seconds}s"),
                        );
                        u.is_error = true;
                        u.error_title = "Google Translate giới hạn tốc độ (429)".to_owned();
                        u.error_detail = format!("Tự động thử lại sau {seconds}s hoặc chuyển sang Offline");
                        u.block_count = self.blocks.len() as u32;
                        update = Some(u);
                    }
                    return Ok(update);
                }
                if self.countdown.take().is_some() {
                    let mut u = LiveUpdate::info(
                        current.clone(),
                        String::new(),
                        "Đang thử dịch lại...".to_owned(),
                    );
                    u.is_scanning = true;
                    update = Some(u);
                }
            }
            let use_local_stream = offline_mode
                || (has_local_fallback && super::cooldown::remaining().is_some());
            let (tx, rx) = mpsc::channel();
            let key = current.clone();
            let block_texts: Vec<String> = if self.blocks.is_empty() {
                vec![current.clone()]
            } else {
                self.blocks
                    .iter()
                    .map(|b| b.text.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect()
            };
            let translate = self.translate;
            let started_at = Instant::now();
            std::thread::Builder::new()
                .name("dyi-dialogue-translate".into())
                .spawn(move || {
                    let result = if !use_local_stream && block_texts.len() > 1 {
                        // Batch all blocks in one online request separated by newlines to avoid 429.
                        let combined = block_texts.join("\n");
                        translate(&combined, lang, false).map(|tr| {
                            let lines: Vec<String> = tr
                                .lines()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .collect();
                            if !lines.is_empty() {
                                lines
                            } else {
                                vec![tr]
                            }
                        })
                    } else {
                        let mut out = Vec::with_capacity(block_texts.len());
                        let mut err = None;
                        for (idx, bt) in block_texts.iter().enumerate() {
                            match translate(bt, lang, offline_mode || use_local_stream) {
                                Ok(t) => {
                                    let _ = tx.send(StreamMsg::Block {
                                        key: key.clone(),
                                        index: idx,
                                        text: t.clone(),
                                        started_at,
                                    });
                                    out.push(t);
                                }
                                Err(e) => {
                                    err = Some(e);
                                    break;
                                }
                            }
                        }
                        match err {
                            Some(e) => Err(e),
                            None => Ok(out),
                        }
                    };
                    let _ = tx.send(StreamMsg::Done {
                        key,
                        started_at,
                        result,
                    });
                })
                .map_err(|e| e.to_string())?;
            self.pending = Some(rx);
            self.requested.clone_from(current);
            self.next_request = Instant::now()
                + Duration::from_millis(if use_local_stream { 40 } else { 500 });
        }
        Ok(update)
    }
}

pub(super) fn publish(snapshot: &mut OcrSnapshot, upd: LiveUpdate) {
    snapshot.is_busy = upd.is_scanning;
    snapshot.paused = upd.paused;
    snapshot.has_error = upd.is_error;
    snapshot.error_title = upd.error_title;
    snapshot.error_detail = upd.error_detail;
    if !upd.original.is_empty() || !upd.translated.is_empty() || upd.paused {
        snapshot.original_text = upd.original;
        snapshot.translated_text = upd.translated;
    }
    if upd.latency_ms > 0 {
        snapshot.latency_ms = upd.latency_ms;
    }
    if upd.block_count > 0 || upd.paused {
        snapshot.block_count = upd.block_count;
    }
    snapshot.status_text = upd.status;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialogue_ignores_typing_and_clears_when_gone() {
        let mut d = Dialogue::default();
        assert!(!d.observe("Hel"));
        assert!(!d.observe("Hello  world"));
        assert!(d.observe("Hello\nworld"));
        assert!(!d.observe("Hello world"));
        assert!(!d.observe(""));
        assert!(d.observe(""));
        assert!(d.current.is_empty());
    }
    #[test]
    fn late_translation_is_only_used_when_text_returns() {
        let mut d = Dialogue::default();
        d.observe("Next");
        d.observe("Next");
        d.remember("First".into(), "Đầu tiên".into());
        assert_eq!(d.cached(), None);
        d.observe("First");
        d.observe("First");
        assert_eq!(d.cached(), Some("Đầu tiên"));
    }
}
