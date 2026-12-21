//! Pure-Rust Shazam acoustic fingerprinter (16 kHz mono i16 PCM -> Shazam binary signature URI).
//! Zero external crates: uses built-in radix-2 FFT, 4-band spectral peak extraction,
//! IEEE CRC-32, and standard Base64 encoding.

use std::f64::consts::PI;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
const FFT_SIZE: usize = 2048;
const FFT_BINS: usize = FFT_SIZE / 2 + 1; // 1025
const STEP_SIZE: usize = 128;
const RING_LEN: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum FrequencyBand {
    Band250_520 = 0x6003_0040,
    Band520_1450 = 0x6003_0041,
    Band1450_3500 = 0x6003_0042,
    Band3500_5500 = 0x6003_0043,
}

impl FrequencyBand {
    const ALL: [FrequencyBand; 4] = [
        Self::Band250_520,
        Self::Band520_1450,
        Self::Band1450_3500,
        Self::Band3500_5500,
    ];

    fn from_hz(hz: f32) -> Option<usize> {
        if hz <= 250.0 || hz > 5500.0 {
            return None;
        }
        if hz < 520.0 {
            Some(0)
        } else if hz < 1450.0 {
            Some(1)
        } else if hz < 3500.0 {
            Some(2)
        } else {
            Some(3)
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrequencyPeak {
    pub fft_pass_number: u32,
    pub peak_magnitude: u16,
    pub corrected_peak_frequency_bin: u16,
}

#[derive(Debug, Clone)]
pub struct DecodedSignature {
    pub sample_rate_hz: u32,
    pub number_samples: u32,
    pub band_peaks: [Vec<FrequencyPeak>; 4],
}

impl DecodedSignature {
    pub fn sample_ms(&self) -> u32 {
        ((self.number_samples as u64 * 1000) / self.sample_rate_hz.max(1) as u64) as u32
    }

    pub fn total_peaks(&self) -> usize {
        self.band_peaks.iter().map(Vec::len).sum()
    }

    pub fn encode_to_binary(&self) -> Vec<u8> {
        let mut contents_buf: Vec<u8> = Vec::with_capacity(2048);

        for (band_idx, band) in FrequencyBand::ALL.iter().enumerate() {
            let peaks = &self.band_peaks[band_idx];
            if peaks.is_empty() {
                continue;
            }
            let mut peaks_buf: Vec<u8> = Vec::with_capacity(peaks.len() * 6);
            let mut prev_pass: u32 = 0;

            for peak in peaks {
                let diff = peak.fft_pass_number.saturating_sub(prev_pass);
                if diff >= 255 {
                    peaks_buf.push(0xff);
                    peaks_buf.extend_from_slice(&peak.fft_pass_number.to_le_bytes());
                    prev_pass = peak.fft_pass_number;
                }
                peaks_buf.push(peak.fft_pass_number.saturating_sub(prev_pass) as u8);
                prev_pass = peak.fft_pass_number;
                peaks_buf.extend_from_slice(&peak.peak_magnitude.to_le_bytes());
                peaks_buf.extend_from_slice(&peak.corrected_peak_frequency_bin.to_le_bytes());
            }

            contents_buf.extend_from_slice(&(*band as u32).to_le_bytes());
            contents_buf.extend_from_slice(&(peaks_buf.len() as u32).to_le_bytes());
            contents_buf.extend_from_slice(&peaks_buf);
            let pad = (4 - (peaks_buf.len() % 4)) % 4;
            contents_buf.resize(contents_buf.len() + pad, 0);
        }

        let size_minus_header = (8 + contents_buf.len()) as u32;
        let sample_rate_id: u32 = match self.sample_rate_hz {
            8_000 => 1,
            11_025 => 2,
            16_000 => 3,
            32_000 => 4,
            44_100 => 5,
            _ => 3,
        };
        let number_samples_plus_divided =
            self.number_samples.saturating_add((self.sample_rate_hz as f64 * 0.24) as u32);

        // 48-byte header (12 x u32 LE) + 8-byte payload wrapper + contents_buf
        let mut out = Vec::with_capacity(48 + 8 + contents_buf.len());
        out.extend_from_slice(&0xcafe_2580_u32.to_le_bytes()); // [0] magic1
        out.extend_from_slice(&0_u32.to_le_bytes()); // [1] crc32 placeholder
        out.extend_from_slice(&size_minus_header.to_le_bytes()); // [2] size_minus_header
        out.extend_from_slice(&0x9411_9c00_u32.to_le_bytes()); // [3] magic2
        out.extend_from_slice(&0_u32.to_le_bytes()); // [4] void1[0]
        out.extend_from_slice(&0_u32.to_le_bytes()); // [5] void1[1]
        out.extend_from_slice(&0_u32.to_le_bytes()); // [6] void1[2]
        out.extend_from_slice(&(sample_rate_id << 27).to_le_bytes()); // [7] shifted_sample_rate_id
        out.extend_from_slice(&0_u32.to_le_bytes()); // [8] void2[0]
        out.extend_from_slice(&0_u32.to_le_bytes()); // [9] void2[1]
        out.extend_from_slice(&number_samples_plus_divided.to_le_bytes()); // [10] sample count
        out.extend_from_slice(&(((15_u32 << 19) + 0x40000).to_le_bytes())); // [11] fixed_value

        // Payload wrapper (byte 52 is ALSO size_minus_header = 8 + contents_buf.len(), matching SongRec!)
        out.extend_from_slice(&0x4000_0000_u32.to_le_bytes());
        out.extend_from_slice(&size_minus_header.to_le_bytes());
        out.extend_from_slice(&contents_buf);

        // Patch CRC-32 over everything after magic1 + crc32 (bytes 8..)
        let checksum = crc32_ieee(&out[8..]);
        out[4..8].copy_from_slice(&checksum.to_le_bytes());
        out
    }

    pub fn encode_to_uri(&self) -> String {
        let raw = self.encode_to_binary();
        let mut uri = String::with_capacity(32 + (raw.len() * 4) / 3 + 4);
        uri.push_str("data:audio/vnd.shazam.sig;base64,");
        base64_encode_into(&raw, &mut uri);
        uri
    }
}

/// Generate a Shazam signature from 16 kHz mono i16 PCM samples (capped at 12 seconds).
pub fn fingerprint_pcm_16k(samples: &[i16]) -> DecodedSignature {
    let max_samples = (TARGET_SAMPLE_RATE as usize) * 12;
    let slice = if samples.len() > max_samples {
        &samples[..max_samples]
    } else {
        samples
    };

    let hanning = build_hanning_window();
    let mut ring_pcm = [0_i16; FFT_SIZE];
    let mut ring_pcm_pos: usize = 0;

    let mut fft_outputs = vec![[0.0_f64; FFT_BINS]; RING_LEN];
    let mut spread_ffts = vec![[0.0_f64; FFT_BINS]; RING_LEN];
    let mut num_ffts: usize = 0;

    let mut re = [0.0_f64; FFT_SIZE];
    let mut im = [0.0_f64; FFT_SIZE];

    let mut band_peaks: [Vec<FrequencyPeak>; 4] = Default::default();

    for chunk in slice.as_chunks::<STEP_SIZE>().0 {
        for &s in chunk {
            ring_pcm[ring_pcm_pos] = s;
            ring_pcm_pos = (ring_pcm_pos + 1) % FFT_SIZE;
        }

        // Fill windowed FFT buffer in chronological order
        for i in 0..FFT_SIZE {
            let idx = (ring_pcm_pos + i) % FFT_SIZE;
            re[i] = ring_pcm[idx] as f64 * hanning[i];
            im[i] = 0.0;
        }

        fft_radix2_in_place(&mut re, &mut im);

        let cur_slot = num_ffts % RING_LEN;
        let fft_out = &mut fft_outputs[cur_slot];
        let scale = (1_u32 << 17) as f64;
        for bin in 0..FFT_BINS {
            let power = (re[bin] * re[bin] + im[bin] * im[bin]) / scale;
            fft_out[bin] = power.max(1e-10);
        }

        // Horizontal spreading (max over bin..=bin+2)
        let mut spread_cur = fft_outputs[cur_slot];
        for pos in 0..FFT_BINS {
            let mut m = spread_cur[pos];
            if pos + 1 < FFT_BINS && spread_cur[pos + 1] > m {
                m = spread_cur[pos + 1];
            }
            if pos + 2 < FFT_BINS && spread_cur[pos + 2] > m {
                m = spread_cur[pos + 2];
            }
            spread_cur[pos] = m;
        }
        spread_ffts[cur_slot] = spread_cur;

        spread_time(&mut spread_ffts, cur_slot, spread_cur);

        // Advance num_ffts (now matches SongRec's post-increment ring position)
        num_ffts += 1;

        // Peak recognition at fft_minus_46 (matching SongRec: starts at num_ffts >= 46)
        if num_ffts >= 46 {
            let slot_46 = (num_ffts as isize - 46).rem_euclid(RING_LEN as isize) as usize;
            let slot_49 = (num_ffts as isize - 49).rem_euclid(RING_LEN as isize) as usize;
            let fft_46 = &fft_outputs[slot_46];
            let spread_49 = &spread_ffts[slot_49];
            let pass_num = (num_ffts - 46) as u32;

            for bin in 10..1015 {
                let val = fft_46[bin];
                if val < (1.0 / 64.0) || val < spread_49[bin - 1] {
                    continue;
                }

                let mut max_neighbor = 0.0_f64;
                for off in [-10_isize, -7, -4, -3, 1, 2, 5, 8] {
                    let v = spread_49[(bin as isize + off) as usize];
                    if v > max_neighbor {
                        max_neighbor = v;
                    }
                }
                if val <= max_neighbor {
                    continue;
                }

                let mut max_other = max_neighbor;
                for time_off in [
                    -53_isize, -45, 165, 172, 179, 186, 193, 200, 214, 221, 228, 235, 242, 249,
                ] {
                    let slot = (num_ffts as isize + time_off).rem_euclid(RING_LEN as isize) as usize;
                    let v = spread_ffts[slot][bin - 1];
                    if v > max_other {
                        max_other = v;
                    }
                }
                if val <= max_other {
                    continue;
                }

                let mag = peak_db(val);
                let mag_before = peak_db(fft_46[bin - 1]);
                let mag_after = peak_db(fft_46[bin + 1]);

                let var1 = mag * 2.0 - mag_before - mag_after;
                if var1 <= 1e-6 {
                    continue;
                }
                let var2 = (mag_after - mag_before) * 32.0 / var1;
                let refined = bin as f64 * 64.0 + var2;
                let freq_hz = (refined * TARGET_SAMPLE_RATE as f64 / (FFT_SIZE * 64) as f64) as f32;
                let corrected_bin = refined as u16;

                if let Some(band_idx) = FrequencyBand::from_hz(freq_hz) {
                    band_peaks[band_idx].push(FrequencyPeak {
                        fft_pass_number: pass_num,
                        peak_magnitude: mag.clamp(0.0, u16::MAX as f64) as u16,
                        corrected_peak_frequency_bin: corrected_bin,
                    });
                }
            }
        }
    }

    DecodedSignature {
        sample_rate_hz: TARGET_SAMPLE_RATE,
        number_samples: (num_ffts * STEP_SIZE) as u32,
        band_peaks,
    }
}

// Propagate the running maximum through all three earlier frames.
fn spread_time(frames: &mut [[f64; FFT_BINS]], current: usize, mut maximum: [f64; FFT_BINS]) {
    for lag in [1, 3, 6] {
        let index = (current + frames.len() - lag) % frames.len();
        for (power, high) in frames[index].iter_mut().zip(&mut maximum) {
            *high = power.max(*high);
            *power = *high;
        }
    }
}

fn peak_db(power: f64) -> f64 {
    power.max(1.0 / 64.0).ln() * 1477.3 + 6144.0
}

fn build_hanning_window() -> [f64; FFT_SIZE] {
    let mut w = [0.0_f64; FFT_SIZE];
    let denom = (FFT_SIZE + 1) as f64;
    for (i, slot) in w.iter_mut().enumerate() {
        *slot = 0.5 * (1.0 - (2.0 * PI * (i + 1) as f64 / denom).cos());
    }
    w
}

/// Iterative in-place Cooley-Tukey radix-2 FFT for power-of-2 length.
fn fft_radix2_in_place(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);

    // Bit-reversal permutation
    let mut j = 0_usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Butterfly stages
    let mut len = 2_usize;
    while len <= n {
        let half = len >> 1;
        let angle = -2.0 * PI / len as f64;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();

        let mut i = 0;
        while i < n {
            let mut w_re = 1.0;
            let mut w_im = 0.0;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;

                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;

                let next_re = w_re * wlen_re - w_im * wlen_im;
                let next_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
                w_im = next_im;
            }
            i += len;
        }
        len <<= 1;
    }
}

pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

pub fn base64_encode_into(input: &[u8], out: &mut String) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_preserves_intermediate_maxima_across_ring_wrap() {
        let mut frames = vec![[0.0; FFT_BINS]; 8];
        frames[7][42] = 9.0;
        frames[5][43] = 8.0;
        spread_time(&mut frames, 0, [2.0; FFT_BINS]);
        assert_eq!(&frames[2][41..44], &[2.0, 9.0, 8.0]);
        assert_eq!(frames[7][43], 2.0);
    }

    #[test]
    fn quiet_bins_retain_contrast_and_silence_has_no_peaks() {
        assert!(peak_db(0.25) < peak_db(0.5));
        assert_eq!(peak_db(0.0), peak_db(1.0 / 64.0));
        let sig = fingerprint_pcm_16k(&[0; 16001]);
        assert_eq!(sig.total_peaks(), 0);
        assert_eq!(sig.number_samples, 16000);
    }

    #[test]
    fn crc32_and_base64_match_standard_vectors() {
        assert_eq!(crc32_ieee(b"123456789"), 0xcbf4_3926);
        let mut b64 = String::new();
        base64_encode_into(b"Shazam!", &mut b64);
        assert_eq!(b64, "U2hhemFtIQ==");
    }

    #[test]
    fn fingerprint_generates_valid_shazam_header_and_peaks() {
        // Synthesize 3 seconds of multi-tone signal across Shazam frequency bands
        let n = TARGET_SAMPLE_RATE as usize * 3;
        let mut pcm = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / TARGET_SAMPLE_RATE as f64;
            let amp = 0.5 + 0.5 * (2.0 * PI * 3.0 * t).sin();
            let sig = amp
                * ((2.0 * PI * 440.0 * t).sin()
                    + (2.0 * PI * 880.0 * t).sin()
                    + (2.0 * PI * 2200.0 * t).sin()
                    + (2.0 * PI * 4100.0 * t).sin())
                * 6000.0;
            pcm.push(sig.clamp(i16::MIN as f64, i16::MAX as f64) as i16);
        }

        let sig = fingerprint_pcm_16k(&pcm);
        assert!(sig.total_peaks() > 0, "expected peaks from multi-tone signal");
        let bin = sig.encode_to_binary();
        assert!(bin.len() > 56);
        assert_eq!(&bin[0..4], &0xcafe_2580_u32.to_le_bytes());
        assert_eq!(&bin[12..16], &0x9411_9c00_u32.to_le_bytes());
        assert_eq!(u32::from_le_bytes(bin[4..8].try_into().unwrap()), crc32_ieee(&bin[8..]));
        let uri = sig.encode_to_uri();
        assert!(uri.starts_with("data:audio/vnd.shazam.sig;base64,"));
    }
}
