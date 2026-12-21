use std::collections::HashMap;
use std::path::Path;

/// SentencePiece whitespace meta-symbol ('▁', U+2581).
pub const SPACE_SYMBOL: char = '\u{2581}';

/// Pure-Rust SentencePiece subword tokenizer supporting HuggingFace `vocab.json`
/// and binary `.spm` protobuf files using greedy maximum-matching segmentation.
pub struct SentencePieceTokenizer {
    token_to_id: HashMap<String, i64>,
    id_to_token: HashMap<i64, String>,
    max_token_chars: usize,
    pub pad_token_id: i64,
    pub eos_token_id: i64,
    pub bos_token_id: i64,
    pub unk_token_id: i64,
}

impl SentencePieceTokenizer {
    pub fn from_model_dir(dir: &Path) -> Result<Self, String> {
        let vocab_json = dir.join("vocab.json");
        let source_spm = dir.join("source.spm");

        let token_to_id = if vocab_json.exists() {
            let text = std::fs::read_to_string(&vocab_json)
                .map_err(|e| format!("Failed to read vocab.json: {e}"))?;
            parse_vocab_json(&text)?
        } else if source_spm.exists() {
            let bytes = std::fs::read(&source_spm)
                .map_err(|e| format!("Failed to read source.spm: {e}"))?;
            parse_vocab_spm(&bytes)?
        } else {
            return Err(format!(
                "Tokenizer vocabulary (vocab.json / source.spm) not found in {}",
                dir.display()
            ));
        };

        Ok(Self::from_map(token_to_id))
    }

    pub fn from_map(token_to_id: HashMap<String, i64>) -> Self {
        let mut id_to_token = HashMap::with_capacity(token_to_id.len());
        let mut max_token_chars = 1usize;
        for (tok, &id) in &token_to_id {
            let char_len = tok.chars().count();
            if char_len > max_token_chars {
                max_token_chars = char_len;
            }
            id_to_token.insert(id, tok.clone());
        }

        let find = |candidates: &[&str], fallback: i64| -> i64 {
            for &c in candidates {
                if let Some(&id) = token_to_id.get(c) {
                    return id;
                }
            }
            fallback
        };

        let eos_token_id = find(&["</s>", "<eos>", "<|endoftext|>"], 0);
        let pad_token_id = find(&["<pad>", "pad"], eos_token_id);
        let bos_token_id = find(&["<s>", "<bos>", "<|startoftranslation|>"], eos_token_id);
        let unk_token_id = find(&["<unk>", "<UNK>"], 1);

        Self {
            token_to_id,
            id_to_token,
            max_token_chars,
            pad_token_id,
            eos_token_id,
            bos_token_id,
            unk_token_id,
        }
    }

    pub fn encode(&self, text: &str) -> Vec<i64> {
        if text.is_empty() {
            return Vec::new();
        }
        let normalized = normalize_text(text);
        if normalized.is_empty() {
            return Vec::new();
        }

        // Precompute char byte offsets for O(1) slicing on UTF-8 boundaries.
        let mut offsets: Vec<usize> = normalized.char_indices().map(|(i, _)| i).collect();
        offsets.push(normalized.len());
        let total_chars = offsets.len() - 1;

        let mut tokens = Vec::with_capacity(total_chars / 2 + 2);
        let mut idx = 0usize;
        while idx < total_chars {
            let max_len = self.max_token_chars.min(total_chars - idx);
            let mut matched = None;
            for len in (1..=max_len).rev() {
                let slice = &normalized[offsets[idx]..offsets[idx + len]];
                if let Some(&id) = self.token_to_id.get(slice) {
                    matched = Some((len, id));
                    break;
                }
            }
            if let Some((len, id)) = matched {
                tokens.push(id);
                idx += len;
            } else {
                tokens.push(self.unk_token_id);
                idx += 1;
            }
        }
        tokens
    }

    pub fn decode(&self, token_ids: &[i64]) -> String {
        if token_ids.is_empty() {
            return String::new();
        }
        let mut raw = String::new();
        for &id in token_ids {
            if id == self.pad_token_id || id == self.eos_token_id {
                continue;
            }
            if id == self.bos_token_id && self.bos_token_id != self.eos_token_id {
                continue;
            }
            if let Some(piece) = self.id_to_token.get(&id) {
                raw.push_str(piece);
            } else {
                raw.push('?');
            }
        }
        let spaced = raw.replace(SPACE_SYMBOL, " ");
        normalize_whitespace(&spaced)
    }
}

fn normalize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut last_was_space = true;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_was_space {
                out.push(SPACE_SYMBOL);
                last_was_space = true;
            }
        } else {
            if last_was_space && out.is_empty() {
                out.push(SPACE_SYMBOL);
            }
            out.push(ch);
            last_was_space = false;
        }
    }
    out
}

fn normalize_whitespace(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut in_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// Minimal zero-dependency parser for HuggingFace `vocab.json` (`{"token": id, ...}`).
fn parse_vocab_json(input: &str) -> Result<HashMap<String, i64>, String> {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;

    let skip_ws = |idx: &mut usize| {
        while *idx < n && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };

    let parse_str = |idx: &mut usize| -> Option<String> {
        skip_ws(idx);
        if *idx >= n || bytes[*idx] != b'"' {
            return None;
        }
        *idx += 1;
        let mut s = String::new();
        while *idx < n {
            let b = bytes[*idx];
            *idx += 1;
            if b == b'"' {
                return Some(s);
            }
            if b == b'\\' && *idx < n {
                let esc = bytes[*idx];
                *idx += 1;
                match esc {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'b' => s.push('\u{0008}'),
                    b'f' => s.push('\u{000C}'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' if *idx + 4 <= n => {
                        if let Ok(hex_str) = std::str::from_utf8(&bytes[*idx..*idx + 4]) {
                            if let Ok(code) = u16::from_str_radix(hex_str, 16) {
                                *idx += 4;
                                if (0xD800..=0xDBFF).contains(&code)
                                    && *idx + 6 <= n
                                    && bytes[*idx] == b'\\'
                                    && bytes[*idx + 1] == b'u'
                                {
                                    if let Ok(low_hex) =
                                        std::str::from_utf8(&bytes[*idx + 2..*idx + 6])
                                    {
                                        if let Ok(low) = u16::from_str_radix(low_hex, 16) {
                                            *idx += 6;
                                            if let Some(ch) = std::char::decode_utf16([code, low])
                                                .next()
                                                .and_then(|r| r.ok())
                                            {
                                                s.push(ch);
                                                continue;
                                            }
                                        }
                                    }
                                }
                                if let Some(ch) = char::from_u32(code as u32) {
                                    s.push(ch);
                                }
                            }
                        }
                    }
                    other => s.push(other as char),
                }
            } else {
                let start = *idx - 1;
                while *idx < n && bytes[*idx] != b'"' && bytes[*idx] != b'\\' {
                    *idx += 1;
                }
                if let Ok(chunk) = std::str::from_utf8(&bytes[start..*idx]) {
                    s.push_str(chunk);
                }
            }
        }
        None
    };

    skip_ws(&mut i);
    if i >= n || bytes[i] != b'{' {
        return Err("Invalid vocab.json: expected JSON object".to_string());
    }
    i += 1;

    let mut vocab = HashMap::with_capacity(65536);
    loop {
        skip_ws(&mut i);
        if i >= n || bytes[i] == b'}' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        let key = parse_str(&mut i)
            .ok_or_else(|| "Invalid vocab.json: expected token string key".to_string())?;
        skip_ws(&mut i);
        if i >= n || bytes[i] != b':' {
            return Err("Invalid vocab.json: expected ':'".to_string());
        }
        i += 1;
        skip_ws(&mut i);
        let num_start = i;
        if i < n && bytes[i] == b'-' {
            i += 1;
        }
        while i < n && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let num_str = std::str::from_utf8(&bytes[num_start..i])
            .map_err(|_| "Invalid vocab.json: bad number".to_string())?;
        let id: i64 = num_str
            .parse()
            .map_err(|_| format!("Invalid vocab.json: bad token id '{num_str}'"))?;
        vocab.insert(key, id);
    }

    if vocab.is_empty() {
        return Err("vocab.json contained no tokens".to_string());
    }
    Ok(vocab)
}

/// Fallback binary protobuf parser for SentencePiece `.spm` files.
fn parse_vocab_spm(bytes: &[u8]) -> Result<HashMap<String, i64>, String> {
    fn read_varint(data: &[u8], offset: &mut usize) -> Option<u64> {
        let mut val = 0u64;
        let mut shift = 0u32;
        while *offset < data.len() {
            let b = data[*offset];
            *offset += 1;
            val |= ((b & 0x7F) as u64) << shift;
            if (b & 0x80) == 0 {
                return Some(val);
            }
            shift += 7;
            if shift > 63 {
                return None;
            }
        }
        None
    }

    fn skip_field(data: &[u8], offset: &mut usize, wire_type: u64) -> bool {
        match wire_type {
            0 => read_varint(data, offset).is_some(),
            1 => {
                *offset = (*offset).saturating_add(8);
                true
            }
            2 => {
                if let Some(len) = read_varint(data, offset) {
                    *offset = (*offset).saturating_add(len as usize);
                    true
                } else {
                    false
                }
            }
            5 => {
                *offset = (*offset).saturating_add(4);
                true
            }
            _ => false,
        }
    }

    let mut vocab = HashMap::with_capacity(65536);
    let mut offset = 0usize;
    let mut current_id = 0i64;

    while offset < bytes.len() {
        let Some(tag) = read_varint(bytes, &mut offset) else {
            break;
        };
        let field = tag >> 3;
        let wire = tag & 0x07;
        if field == 3 && wire == 2 {
            let Some(msg_len) = read_varint(bytes, &mut offset) else {
                break;
            };
            let msg_end = (offset + msg_len as usize).min(bytes.len());
            let mut piece: Option<String> = None;
            while offset < msg_end {
                let Some(ptag) = read_varint(bytes, &mut offset) else {
                    break;
                };
                let pfield = ptag >> 3;
                let pwire = ptag & 0x07;
                if pfield == 1 && pwire == 2 {
                    let Some(slen) = read_varint(bytes, &mut offset) else {
                        break;
                    };
                    let end = (offset + slen as usize).min(msg_end);
                    if let Ok(s) = std::str::from_utf8(&bytes[offset..end]) {
                        piece = Some(s.to_string());
                    }
                    offset = end;
                } else if !skip_field(bytes, &mut offset, pwire) {
                    break;
                }
            }
            offset = msg_end;
            if let Some(p) = piece {
                if !p.is_empty() {
                    vocab.insert(p, current_id);
                    current_id += 1;
                }
            }
        } else if !skip_field(bytes, &mut offset, wire) {
            break;
        }
    }

    if vocab.is_empty() {
        return Err("Failed to parse pieces from .spm file".to_string());
    }
    Ok(vocab)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_sentencepiece_vocab() {
        let json = r#"{"</s>": 0, "<unk>": 1, "<pad>": 99, "\u2581Hello": 10, "\u2581world": 11, "!": 12, "\u2581Xin": 20, "\u2581ch\u00e0o": 21}"#;
        let map = parse_vocab_json(json).unwrap();
        let tok = SentencePieceTokenizer::from_map(map);
        assert_eq!(tok.eos_token_id, 0);
        assert_eq!(tok.unk_token_id, 1);
        assert_eq!(tok.pad_token_id, 99);

        let ids = tok.encode("Hello  world!");
        assert_eq!(ids, vec![10, 11, 12]);
        assert_eq!(tok.decode(&[99, 20, 21, 0]), "Xin chào");
    }
}
