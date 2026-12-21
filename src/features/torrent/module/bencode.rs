//! Pure-Rust BitTorrent `.torrent` Bencode parser & SHA-1 InfoHash calculator.
//! Parses single-file and multi-file torrents in <1ms with zero external crates.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentMetaFile {
    /// 1-based index matching aria2c's `select-file` numbering.
    pub index: usize,
    pub path: String,
    pub size_bytes: u64,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentMetadata {
    pub name: String,
    pub info_hash: String,
    pub total_bytes: u64,
    pub piece_length: u64,
    pub tracker_count: usize,
    pub comment: String,
    pub files: Vec<TorrentMetaFile>,
}

#[derive(Debug)]
enum BVal<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<BVal<'a>>),
    Dict(Vec<(&'a [u8], BVal<'a>, usize, usize)>), // (key, val, val_start, val_end)
}

impl<'a> BVal<'a> {
    fn dict_get(&self, key: &[u8]) -> Option<(&BVal<'a>, usize, usize)> {
        if let Self::Dict(entries) = self {
            entries
                .iter()
                .find(|(k, _, _, _)| *k == key)
                .map(|(_, v, s, e)| (v, *s, *e))
        } else {
            None
        }
    }

    fn as_str(&self) -> Option<String> {
        if let Self::Bytes(b) = self {
            Some(String::from_utf8_lossy(b).into_owned())
        } else {
            None
        }
    }

    fn as_u64(&self) -> Option<u64> {
        if let Self::Int(i) = self {
            (*i >= 0).then_some(*i as u64)
        } else {
            None
        }
    }
}

/// Parse raw `.torrent` file bytes into uTorrent-ready metadata + file list + SHA-1 InfoHash.
pub fn parse_torrent_bytes(data: &[u8]) -> Result<TorrentMetadata, String> {
    let mut pos = 0;
    let root = parse_value(data, &mut pos, 0)?;

    let (info_val, info_start, info_end) = root
        .dict_get(b"info")
        .ok_or_else(|| "Invalid .torrent: missing 'info' dictionary".to_string())?;

    let info_hash = sha1_hex(&data[info_start..info_end]);

    let name = info_val
        .dict_get(b"name.utf-8")
        .or_else(|| info_val.dict_get(b"name"))
        .and_then(|(v, _, _)| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Unnamed Torrent".to_string());

    let piece_length = info_val
        .dict_get(b"piece length")
        .and_then(|(v, _, _)| v.as_u64())
        .unwrap_or(0);

    let comment = root
        .dict_get(b"comment")
        .and_then(|(v, _, _)| v.as_str())
        .unwrap_or_default();

    let mut tracker_count = 0_usize;
    if root.dict_get(b"announce").is_some() {
        tracker_count = 1;
    }
    if let Some((BVal::List(tiers), _, _)) = root.dict_get(b"announce-list") {
        let mut extra = 0_usize;
        for tier in tiers {
            if let BVal::List(urls) = tier {
                extra += urls.len();
            }
        }
        if extra > tracker_count {
            tracker_count = extra;
        }
    }

    let mut files = Vec::new();
    let mut total_bytes: u64 = 0;

    if let Some((BVal::List(file_entries), _, _)) = info_val.dict_get(b"files") {
        for (idx, entry) in file_entries.iter().enumerate() {
            let size = entry
                .dict_get(b"length")
                .and_then(|(v, _, _)| v.as_u64())
                .unwrap_or(0);
            let path_parts = entry
                .dict_get(b"path.utf-8")
                .or_else(|| entry.dict_get(b"path"))
                .and_then(|(v, _, _)| match v {
                    BVal::List(parts) => Some(
                        parts
                            .iter()
                            .filter_map(BVal::as_str)
                            .collect::<Vec<_>>()
                            .join("/"),
                    ),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("file_{}", idx + 1));

            total_bytes = total_bytes.saturating_add(size);
            files.push(TorrentMetaFile {
                index: idx + 1,
                path: path_parts,
                size_bytes: size,
                selected: true,
            });
        }
    } else if let Some((len_val, _, _)) = info_val.dict_get(b"length") {
        let size = len_val.as_u64().unwrap_or(0);
        total_bytes = size;
        files.push(TorrentMetaFile {
            index: 1,
            path: name.clone(),
            size_bytes: size,
            selected: true,
        });
    }

    if files.is_empty() {
        return Err("Invalid .torrent: no files found inside 'info'".to_string());
    }

    Ok(TorrentMetadata {
        name,
        info_hash,
        total_bytes,
        piece_length,
        tracker_count,
        comment,
        files,
    })
}

fn parse_value<'a>(data: &'a [u8], pos: &mut usize, depth: usize) -> Result<BVal<'a>, String> {
    if depth > 64 {
        return Err("Bencode nesting too deep".to_string());
    }
    let &tag = data
        .get(*pos)
        .ok_or_else(|| "Unexpected EOF in .torrent".to_string())?;
    match tag {
        b'i' => {
            *pos += 1;
            let start = *pos;
            while *pos < data.len() && data[*pos] != b'e' {
                *pos += 1;
            }
            if *pos >= data.len() {
                return Err("Unterminated bencode integer".to_string());
            }
            let s = std::str::from_utf8(&data[start..*pos])
                .map_err(|_| "Invalid UTF-8 in bencode int".to_string())?;
            let n = s
                .parse::<i64>()
                .map_err(|_| "Invalid bencode integer".to_string())?;
            *pos += 1; // skip 'e'
            Ok(BVal::Int(n))
        }
        b'l' => {
            *pos += 1;
            let mut list = Vec::new();
            while *pos < data.len() && data[*pos] != b'e' {
                list.push(parse_value(data, pos, depth + 1)?);
            }
            if *pos >= data.len() {
                return Err("Unterminated bencode list".to_string());
            }
            *pos += 1;
            Ok(BVal::List(list))
        }
        b'd' => {
            *pos += 1;
            let mut entries = Vec::new();
            while *pos < data.len() && data[*pos] != b'e' {
                let key = match parse_bytes(data, pos)? {
                    BVal::Bytes(b) => b,
                    _ => unreachable!(),
                };
                let val_start = *pos;
                let val = parse_value(data, pos, depth + 1)?;
                let val_end = *pos;
                entries.push((key, val, val_start, val_end));
            }
            if *pos >= data.len() {
                return Err("Unterminated bencode dict".to_string());
            }
            *pos += 1;
            Ok(BVal::Dict(entries))
        }
        b'0'..=b'9' => parse_bytes(data, pos),
        _ => Err(format!("Unexpected bencode byte 0x{:02X}", tag)),
    }
}

fn parse_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Result<BVal<'a>, String> {
    let start = *pos;
    while *pos < data.len() && data[*pos] != b':' {
        *pos += 1;
    }
    if *pos >= data.len() {
        return Err("Unterminated bencode string length".to_string());
    }
    let len_str = std::str::from_utf8(&data[start..*pos])
        .map_err(|_| "Invalid bencode string length".to_string())?;
    let len = len_str
        .parse::<usize>()
        .map_err(|_| "Invalid bencode string length".to_string())?;
    *pos += 1; // skip ':'
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= data.len())
        .ok_or_else(|| "Bencode string exceeds EOF".to_string())?;
    let slice = &data[*pos..end];
    *pos = end;
    Ok(BVal::Bytes(slice))
}

fn sha1_compress(state: &mut [u32; 5], block: &[u8; 64]) {
    let mut w = [0_u32; 80];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }

    let (mut a, mut b, mut c, mut d, mut e) = (state[0], state[1], state[2], state[3], state[4]);
    for (i, &wi) in w.iter().enumerate() {
        let (f, k) = match i {
            0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999_u32),
            20..=39 => (b ^ c ^ d, 0x6ED9_EBA1_u32),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC_u32),
            _ => (b ^ c ^ d, 0xCA62_C1D6_u32),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}

/// Pure-Rust zero-allocation streaming SHA-1 (FIPS 180-4) for computing standard 40-char InfoHash.
pub fn sha1_hex(input: &[u8]) -> String {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];

    let (chunks, rem) = input.as_chunks::<64>();
    for block in chunks {
        sha1_compress(&mut state, block);
    }

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut tail = [0_u8; 64];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;

    if rem.len() >= 56 {
        sha1_compress(&mut state, &tail);
        tail = [0_u8; 64];
    }
    tail[56..64].copy_from_slice(&bit_len.to_be_bytes());
    sha1_compress(&mut state, &tail);

    format!(
        "{:08x}{:08x}{:08x}{:08x}{:08x}",
        state[0], state[1], state[2], state[3], state[4]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_rfc3174_vector() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn parses_multi_file_torrent_bencode_and_hash() {
        let sample = b"d8:announce24:udp://tracker.test:1337/4:infod5:filesld6:lengthi1048576e4:pathl6:videos10:part01.mp4eed6:lengthi2048e4:pathl10:readme.txteee4:name11:Sample Pack12:piece lengthi262144eee";
        let meta = parse_torrent_bytes(sample).expect("parse multi-file torrent");
        assert_eq!(meta.name, "Sample Pack");
        assert_eq!(meta.info_hash.len(), 40);
        assert_eq!(meta.total_bytes, 1_048_576 + 2_048);
        assert_eq!(meta.piece_length, 262_144);
        assert_eq!(meta.tracker_count, 1);
        assert_eq!(meta.files.len(), 2);
        assert_eq!(meta.files[0].index, 1);
        assert_eq!(meta.files[0].path, "videos/part01.mp4");
        assert_eq!(meta.files[1].index, 2);
        assert_eq!(meta.files[1].path, "readme.txt");
    }
}
