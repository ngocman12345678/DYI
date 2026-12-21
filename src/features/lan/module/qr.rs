//! Minimal pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, EC Level L, Versions 1–5)
//! for generating crisp, phone-scannable LAN URL QR codes with zero external dependencies.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

struct VersionSpec {
    size: usize,
    data_codewords: usize,
    ec_codewords: usize,
    align_center: Option<usize>,
}

const VERSIONS: [VersionSpec; 5] = [
    VersionSpec { size: 21, data_codewords: 19, ec_codewords: 7, align_center: None },
    VersionSpec { size: 25, data_codewords: 34, ec_codewords: 10, align_center: Some(18) },
    VersionSpec { size: 29, data_codewords: 55, ec_codewords: 15, align_center: Some(22) },
    VersionSpec { size: 33, data_codewords: 80, ec_codewords: 20, align_center: Some(26) },
    VersionSpec { size: 37, data_codewords: 108, ec_codewords: 26, align_center: Some(30) },
];

// Format info 15-bit strings for EC Level L (01) and masks 0..=7, pre-XORed with 0x5412
const FORMAT_BITS_L: [u16; 8] = [
    0x77C4, 0x72F3, 0x7DAA, 0x789D, 0x662F, 0x6318, 0x6C41, 0x6976,
];

/// Encodes `text` into a square boolean QR matrix (`true` = dark module).
pub fn encode_qr_matrix(text: &str) -> Option<(usize, Vec<bool>)> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }

    // Overhead = 4 bits mode + 8 bits len = 12 bits (1.5 bytes -> need len + 2 <= data_codewords)
    let spec = VERSIONS
        .iter()
        .find(|v| bytes.len() + 2 <= v.data_codewords)?;

    let mut bits = Vec::with_capacity(spec.data_codewords * 8);
    // Byte mode indicator: 0100
    push_bits(&mut bits, 0b0100, 4);
    // 8-bit character count (valid for Versions 1..=9)
    push_bits(&mut bits, bytes.len() as u32, 8);
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }

    let max_bits = spec.data_codewords * 8;
    let term_len = (max_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term_len);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }

    let mut codewords = Vec::with_capacity(spec.data_codewords + spec.ec_codewords);
    for chunk in bits.chunks(8) {
        let mut val = 0u8;
        for (i, &bit) in chunk.iter().enumerate() {
            if bit {
                val |= 1 << (7 - i);
            }
        }
        codewords.push(val);
    }

    let mut pad_idx = 0usize;
    while codewords.len() < spec.data_codewords {
        codewords.push(if pad_idx % 2 == 0 { 0xEC } else { 0x11 });
        pad_idx += 1;
    }

    let ec = rs_compute(&codewords, spec.ec_codewords);
    codewords.extend_from_slice(&ec);

    let size = spec.size;
    let mut base = vec![false; size * size];
    let mut is_func = vec![false; size * size];

    draw_finder(&mut base, &mut is_func, size, 0, 0);
    draw_finder(&mut base, &mut is_func, size, size - 7, 0);
    draw_finder(&mut base, &mut is_func, size, 0, size - 7);

    if let Some(ac) = spec.align_center {
        draw_alignment(&mut base, &mut is_func, size, ac, ac);
    }

    // Timing patterns
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        set_func(&mut base, &mut is_func, size, i, 6, dark);
        set_func(&mut base, &mut is_func, size, 6, i, dark);
    }

    // Dark module
    set_func(&mut base, &mut is_func, size, 8, size - 8, true);

    // Reserve format info cells
    reserve_format(&mut is_func, size);

    // Place data + EC bits in standard zig-zag order
    place_data(&mut base, &is_func, size, &codewords);

    // Pick lowest-penalty mask among 0..8
    let mut best_mask = 0usize;
    let mut best_score = u32::MAX;
    let mut best_grid = base.clone();

    for mask in 0..8 {
        let mut grid = base.clone();
        apply_mask(&mut grid, &is_func, size, mask);
        write_format_bits(&mut grid, size, FORMAT_BITS_L[mask]);
        let score = penalty_score(&grid, size);
        if score < best_score {
            best_score = score;
            best_mask = mask;
            best_grid = grid;
        }
    }
    let _ = best_mask;
    Some((size, best_grid))
}

/// Renders a QR code for `text` into a crisp white-backed `slint::Image` (with quiet zone).
pub fn render_qr_slint_image(text: &str) -> Option<Image> {
    let (size, grid) = encode_qr_matrix(text)?;
    let quiet = 2usize;
    let scale = 4usize;
    let img_dim = (size + quiet * 2) * scale;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(img_dim as u32, img_dim as u32);
    let pixels = buf.make_mut_slice();

    let white = Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 };
    let dark = Rgba8Pixel { r: 10, g: 14, b: 24, a: 255 };
    pixels.fill(white);

    for my in 0..size {
        for mx in 0..size {
            if grid[my * size + mx] {
                let px0 = (mx + quiet) * scale;
                let py0 = (my + quiet) * scale;
                for dy in 0..scale {
                    let row = (py0 + dy) * img_dim + px0;
                    for dx in 0..scale {
                        pixels[row + dx] = dark;
                    }
                }
            }
        }
    }

    Some(Image::from_rgba8(buf))
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for i in (0..count).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut gen = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; gen.len() + 1];
        for (i, &g) in gen.iter().enumerate() {
            next[i] ^= g;
            next[i + 1] ^= gf_mul(g, root);
        }
        gen = next;
        root = gf_mul(root, 2);
    }
    gen
}

fn rs_compute(data: &[u8], ec_count: usize) -> Vec<u8> {
    let gen = rs_generator(ec_count);
    let mut rem = vec![0u8; ec_count];
    for &b in data {
        let factor = b ^ rem[0];
        rem.copy_within(1.., 0);
        rem[ec_count - 1] = 0;
        for (i, &g) in gen[1..].iter().enumerate() {
            rem[i] ^= gf_mul(g, factor);
        }
    }
    rem
}

#[inline]
fn set_func(grid: &mut [bool], is_func: &mut [bool], size: usize, x: usize, y: usize, dark: bool) {
    grid[y * size + x] = dark;
    is_func[y * size + x] = true;
}

fn draw_finder(grid: &mut [bool], is_func: &mut [bool], size: usize, ox: usize, oy: usize) {
    for dy in -1isize..=7 {
        for dx in -1isize..=7 {
            let x = ox as isize + dx;
            let y = oy as isize + dy;
            if x < 0 || y < 0 || x >= size as isize || y >= size as isize {
                continue;
            }
            let dark = if dx < 0 || dy < 0 || dx > 6 || dy > 6 {
                false
            } else {
                dx == 0 || dx == 6 || dy == 0 || dy == 6 || ((2..=4).contains(&dx) && (2..=4).contains(&dy))
            };
            set_func(grid, is_func, size, x as usize, y as usize, dark);
        }
    }
}

fn draw_alignment(grid: &mut [bool], is_func: &mut [bool], size: usize, cx: usize, cy: usize) {
    for dy in -2isize..=2 {
        for dx in -2isize..=2 {
            let x = (cx as isize + dx) as usize;
            let y = (cy as isize + dy) as usize;
            let dark = dx.abs() == 2 || dy.abs() == 2 || (dx == 0 && dy == 0);
            set_func(grid, is_func, size, x, y, dark);
        }
    }
}

fn reserve_format(is_func: &mut [bool], size: usize) {
    for i in 0..9 {
        if i != 6 {
            is_func[8 * size + i] = true;
            is_func[i * size + 8] = true;
        }
    }
    for i in 0..8 {
        is_func[8 * size + (size - 1 - i)] = true;
        if i < 7 {
            is_func[(size - 1 - i) * size + 8] = true;
        }
    }
}

fn write_format_bits(grid: &mut [bool], size: usize, fmt: u16) {
    for i in 0..15 {
        let bit = ((fmt >> (14 - i)) & 1) != 0;
        // Top-left horizontal (MSB at x=0, y=8) & vertical (LSB at x=8, y=0)
        if i < 6 {
            grid[8 * size + i] = bit;
        } else if i < 8 {
            grid[8 * size + (i + 1)] = bit;
        } else {
            grid[(14 - i) * size + 8] = bit;
        }
        // Bottom-left (MSB at x=8, y=size-1) & top-right (LSB at x=size-1, y=8)
        if i < 7 {
            grid[(size - 1 - i) * size + 8] = bit;
        } else {
            grid[8 * size + (size - 15 + i)] = bit;
        }
    }
}

fn place_data(grid: &mut [bool], is_func: &[bool], size: usize, codewords: &[u8]) {
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut right = (size - 1) as isize;
    let mut upward = true;

    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if !is_func[idx] {
                    let dark = if bit_idx < total_bits {
                        let cw = codewords[bit_idx / 8];
                        ((cw >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    grid[idx] = dark;
                    bit_idx += 1;
                }
            }
        }
        right -= 2;
        upward = !upward;
    }
}

fn apply_mask(grid: &mut [bool], is_func: &[bool], size: usize, mask: usize) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if is_func[idx] {
                continue;
            }
            let invert = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => (y / 2 + x / 3) % 2 == 0,
                5 => (x * y) % 2 + (x * y) % 3 == 0,
                6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
            };
            if invert {
                grid[idx] = !grid[idx];
            }
        }
    }
}

fn penalty_score(grid: &[bool], size: usize) -> u32 {
    let mut score = 0u32;

    // Rule 1: 5+ consecutive same-color modules in row/col
    for y in 0..size {
        let mut run = 1u32;
        for x in 1..size {
            if grid[y * size + x] == grid[y * size + x - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += 3 + (run - 5);
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += 3 + (run - 5);
        }
    }
    for x in 0..size {
        let mut run = 1u32;
        for y in 1..size {
            if grid[y * size + x] == grid[(y - 1) * size + x] {
                run += 1;
            } else {
                if run >= 5 {
                    score += 3 + (run - 5);
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += 3 + (run - 5);
        }
    }

    // Rule 2: 2x2 blocks of same color
    for y in 0..(size - 1) {
        for x in 0..(size - 1) {
            let c = grid[y * size + x];
            if grid[y * size + x + 1] == c
                && grid[(y + 1) * size + x] == c
                && grid[(y + 1) * size + x + 1] == c
            {
                score += 3;
            }
        }
    }

    // Rule 4: Balance of dark modules
    let dark_count = grid.iter().filter(|&&b| b).count();
    let pct = (dark_count * 100) / (size * size);
    let dev = (pct as isize - 50).unsigned_abs() as u32 / 5;
    score += dev * 10;

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_lan_url_with_valid_finder_patterns() {
        let (size, grid) = encode_qr_matrix("http://192.168.1.42:8765").unwrap();
        assert_eq!(size, 25); // Version 2
        assert_eq!(grid.len(), 25 * 25);
        // Top-left finder center (3, 3) is dark, separator (7, 0) is light
        assert!(grid[3 * size + 3]);
        assert!(!grid[7]);
        // Dark module at (8, size - 8)
        assert!(grid[(size - 8) * size + 8]);
    }

    #[test]
    fn renders_slint_qr_image_for_url() {
        let img = render_qr_slint_image("http://192.168.100.25:8765").unwrap();
        assert!(img.size().width >= 100);
        assert_eq!(img.size().width, img.size().height);
    }
}
