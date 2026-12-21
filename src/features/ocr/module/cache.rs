use std::collections::{HashMap, VecDeque};

use super::TargetLang;

/// Shared LRU translation cache keyed by `(TargetLang, engine_tag, source_text)`.
/// Enables 0ms lookup for repeating UI labels, game dialogue, and clipboard text.
pub struct TranslationCache {
    capacity: usize,
    entries: HashMap<(TargetLang, bool, String), String>,
    order: VecDeque<(TargetLang, bool, String)>,
}

impl TranslationCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: HashMap::with_capacity(cap.min(1024)),
            order: VecDeque::with_capacity(cap.min(1024)),
        }
    }

    pub fn get(&mut self, lang: TargetLang, offline: bool, source: &str) -> Option<String> {
        if source.is_empty() {
            return None;
        }
        let key = (lang, offline, source.to_string());
        let val = self.entries.get(&key)?.clone();
        if let Some(pos) = self.order.iter().position(|k| k == &key) {
            self.order.remove(pos);
        }
        self.order.push_front(key);
        Some(val)
    }

    pub fn insert(&mut self, lang: TargetLang, offline: bool, source: String, translation: String) {
        if source.is_empty() || translation.is_empty() {
            return;
        }
        let key = (lang, offline, source);
        if self.entries.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
            self.order.push_front(key.clone());
            self.entries.insert(key, translation);
            return;
        }
        if self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_back() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_front(key.clone());
        self.entries.insert(key, translation);
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_and_separates_modes() {
        let mut cache = TranslationCache::new(2);
        cache.insert(TargetLang::Vi, true, "A".into(), "Mot".into());
        cache.insert(TargetLang::Vi, true, "B".into(), "Hai".into());
        // Promote A
        assert_eq!(cache.get(TargetLang::Vi, true, "A").as_deref(), Some("Mot"));
        // Insert C -> evicts B
        cache.insert(TargetLang::Vi, true, "C".into(), "Ba".into());
        assert_eq!(cache.get(TargetLang::Vi, true, "B"), None);
        assert_eq!(cache.get(TargetLang::Vi, true, "A").as_deref(), Some("Mot"));
        // Online mode is keyed separately from Offline mode
        assert_eq!(cache.get(TargetLang::Vi, false, "A"), None);
    }
}
