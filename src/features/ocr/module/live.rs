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

const INTERVAL: Duration = Duration::from_millis(180);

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
    dialogue: Dialogue,
    blocks: Vec<OcrBlock>,
    next_scan: Instant,
    pending: Option<Receiver<(String, Result<Vec<String>, String>)>>,
    displayed: String,
    requested: String,
    next_request: Instant,
    countdown: Option<u64>,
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
            overlay,
            dialogue: Dialogue::default(),
            blocks: Vec::new(),
            next_scan: Instant::now() + Duration::from_millis(65),
            pending: None,
            displayed: String::new(),
            requested: String::new(),
            next_request: Instant::now(),
            countdown: None,
            translate: default_live_translate,
        })
    }

    #[cfg(test)]
    pub(super) fn seed(&mut self, original: &str, translated: &str) {
        self.dialogue.remember(original.into(), translated.into());
    }

    pub(super) fn reset_language(&mut self) {
        self.dialogue = Dialogue::default();
        self.blocks.clear();
        self.pending = None;
        self.countdown = None;
        self.requested.clear();
        self.displayed.clear();
        self.overlay.show("");
    }

    pub(super) fn tick(
        &mut self,
        lang: TargetLang,
        offline_mode: bool,
    ) -> Result<Option<(String, String, String)>, String> {
        self.overlay.pump();
        if Instant::now() < self.next_scan {
            return Ok(None);
        }
        self.next_scan = Instant::now() + INTERVAL;
        let (x, y, w, h) = self.region;
        // Never translate the app that replaced the selected game at the region centre.
        if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(self.source) }.as_bool() {
            return Err("Source window closed".to_owned());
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
            return Ok(Some((
                String::new(),
                String::new(),
                "Paused · Return to game".into(),
            )));
        }
        let resumed = std::mem::take(&mut self.paused);
        let blocks = capture_and_ocr_blocks_native(x, y, w, h)?;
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
        } else if changed {
            self.blocks.clear();
        }
        let mut update = resumed.then(|| {
            (
                String::new(),
                String::new(),
                "Waiting for dialogue".to_owned(),
            )
        });
        if changed {
            self.overlay.show("");
            self.countdown = None;
            self.requested.clear();
            self.displayed.clear();
            let label = if self.dialogue.current.is_empty() {
                "Waiting for dialogue"
            } else {
                "Translating…"
            };
            update = Some((
                self.dialogue.current.clone(),
                String::new(),
                label.to_owned(),
            ));
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((key, result)) => {
                    self.pending = None;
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
                            update = Some((key, String::new(), err));
                        }
                        Err(_) => {}
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("Translation worker stopped".to_owned())
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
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
                update = Some((current.clone(), translated_owned, "Live".to_owned()));
            }
        } else if self.pending.is_none()
            && self.requested != *current
            && Instant::now() >= self.next_request
        {
            if !offline_mode {
                if let Some(seconds) = super::cooldown::remaining() {
                    if self.countdown != Some(seconds) {
                        self.countdown = Some(seconds);
                        update = Some((
                            current.clone(),
                            String::new(),
                            format!("Google (429) · Auto-retry in {seconds}s"),
                        ));
                    }
                    return Ok(update);
                }
                if self.countdown.take().is_some() {
                    update = Some((
                        current.clone(),
                        String::new(),
                        "Retrying translation…".to_owned(),
                    ));
                }
            }
            let (tx, rx) = mpsc::channel();
            let key = current.clone();
            let block_texts: Vec<String> = if self.blocks.is_empty() {
                vec![current.clone()]
            } else {
                self.blocks.iter().map(|b| b.text.clone()).collect()
            };
            let translate = self.translate;
            std::thread::Builder::new()
                .name("dyi-dialogue-translate".into())
                .spawn(move || {
                    let result = if !offline_mode && block_texts.len() > 1 {
                        // Batch all blocks in one Google request separated by newlines to avoid 429.
                        let combined = block_texts.join("\n");
                        translate(&combined, lang, false)
                            .map(|tr| tr.lines().map(|s| s.to_string()).collect())
                    } else {
                        let mut out = Vec::with_capacity(block_texts.len());
                        let mut err = None;
                        for bt in &block_texts {
                            match translate(bt, lang, offline_mode) {
                                Ok(t) => out.push(t),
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
                    let _ = tx.send((key, result));
                })
                .map_err(|e| e.to_string())?;
            self.pending = Some(rx);
            self.requested.clone_from(current);
            self.next_request = Instant::now()
                + Duration::from_millis(if offline_mode { 50 } else { 500 });
        }
        Ok(update)
    }
}

pub(super) fn publish(
    snapshot: &mut OcrSnapshot,
    (original, translation, label): (String, String, String),
) {
    snapshot.original_text = original;
    snapshot.translated_text = translation;
    snapshot.status_text = format!("{label} · Alt+T to stop");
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
