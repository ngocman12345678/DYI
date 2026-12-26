//! Native Windows WASAPI audio capture (System Audio Loopback & Microphone)
//! with continuous streaming support, auto-gain normalization, and a windowed-sinc
//! low-pass resampler to 16 kHz mono i16 PCM for Shazam fingerprinting.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::fingerprint::TARGET_SAMPLE_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSource {
    SystemLoopback = 0,
    Microphone = 1,
}

impl AudioSource {
    pub fn from_index(idx: i32) -> Self {
        if idx == 1 {
            Self::Microphone
        } else {
            Self::SystemLoopback
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SystemLoopback => "PC Audio",
            Self::Microphone => "Mic",
        }
    }
}

pub struct StreamSnapshot {
    pub samples_16k: Vec<i16>,
    pub peak_rms: f32,
}

/// Continuously captures WASAPI audio up to `max_duration_ms` without closing/reopening
/// the stream (zero time gaps!).
///
/// - `on_progress(elapsed_sec, live_level_0_to_1, bands_4)` is called ~50 times/sec.
/// - `on_checkpoint(elapsed_sec, &mono_src, src_rate, peak_rms)` is called on each tick so
///   the caller can trigger a non-blocking mid-stream recognition at e.g. 5.5s while WASAPI
///   continues capturing gaplessly. Finish retains samples for the retry.
pub enum CaptureAction {
    Continue,
    Finish,
    Discard,
}

/// Return default friendly names `(loopback_output_label, mic_input_label)` via native WASAPI.
pub fn default_device_labels() -> (String, String) {
    #[cfg(windows)]
    {
        let snap = crate::features::devices::module::audio::query_audio_snapshot();
        let out_name = snap
            .outputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| snap.outputs.first())
            .map(|d| format!("{} (WASAPI Loopback)", d.name))
            .unwrap_or_else(|| "Loa máy tính (WASAPI Loopback)".to_string());
        let in_name = snap
            .inputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| snap.inputs.first())
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "Microphone (Mặc định)".to_string());
        (out_name, in_name)
    }
    #[cfg(not(windows))]
    {
        (
            "Loa máy tính (WASAPI Loopback)".to_string(),
            "Microphone (Mặc định)".to_string(),
        )
    }
}

/// Instant non-blocking peak meter probe (`0.0..=1.0`, `dBFS`) on the selected default endpoint.
#[cfg(windows)]
pub fn probe_endpoint_peak(source: AudioSource) -> Option<(f32, f32)> {
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, IMMDeviceEnumerator,
        MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    unsafe {
        let com_init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let res = (|| -> Option<(f32, f32)> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let flow = match source {
                AudioSource::SystemLoopback => eRender,
                AudioSource::Microphone => eCapture,
            };
            let device = enumerator
                .GetDefaultAudioEndpoint(flow, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
                .or_else(|err| match source {
                    AudioSource::Microphone => {
                        enumerator.GetDefaultAudioEndpoint(flow, eCommunications)
                    }
                    AudioSource::SystemLoopback => Err(err),
                })
                .ok()?;
            let meter: IAudioMeterInformation = device.Activate(CLSCTX_ALL, None).ok()?;
            let peak = meter.GetPeakValue().ok()?.clamp(0.0, 1.0);
            let db = if peak > 0.0005 {
                (20.0 * peak.log10()).clamp(-60.0, 0.0)
            } else {
                -60.0
            };
            Some((peak, db))
        })();
        if com_init {
            CoUninitialize();
        }
        res
    }
}

#[cfg(not(windows))]
pub fn probe_endpoint_peak(_source: AudioSource) -> Option<(f32, f32)> {
    None
}

#[cfg(windows)]
pub fn stream_capture_audio<P, C>(
    source: AudioSource,
    max_duration_ms: u32,
    cancel: &AtomicBool,
    mut on_progress: P,
    mut on_checkpoint: C,
) -> Result<StreamSnapshot, String>
where
    P: FnMut(f32, f32, f32, [f32; 6]),
    C: FnMut(f32, &[f32], u32, f32) -> CaptureAction,
{
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, IAudioCaptureClient, IAudioClient,
        IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
        WAVEFORMATEXTENSIBLE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };

    const WAVE_FORMAT_PCM: u16 = 1;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
    const SUBTYPE_IEEE_FLOAT_DATA1: u32 = 3;

    unsafe {
        let com_init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> Result<StreamSnapshot, String> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("WASAPI init failed: {e}"))?;

            let flow = match source {
                AudioSource::SystemLoopback => eRender,
                AudioSource::Microphone => eCapture,
            };
            // Prefer eMultimedia (where Chrome/Edge/Spotify/YouTube play), fall back to eConsole
            let device = enumerator
                .GetDefaultAudioEndpoint(flow, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
                .or_else(|err| match source {
                    AudioSource::Microphone => enumerator.GetDefaultAudioEndpoint(flow, eCommunications),
                    AudioSource::SystemLoopback => Err(err),
                })
                .map_err(|_| match source {
                    AudioSource::SystemLoopback => {
                        "No default speaker/output device found".to_string()
                    }
                    AudioSource::Microphone => "No microphone found. Connect a mic or choose PC Audio.".to_string(),
                })?;

            let audio_client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Audio client activation failed: {e}"))?;

            let mix_ptr: *mut WAVEFORMATEX = audio_client
                .GetMixFormat()
                .map_err(|e| format!("GetMixFormat failed: {e}"))?;
            if mix_ptr.is_null() {
                return Err("Audio device returned null mix format".to_string());
            }

            let mix = std::ptr::read_unaligned(mix_ptr);
            let src_rate = mix.nSamplesPerSec.max(8_000);
            let channels = mix.nChannels.max(1) as usize;
            let bits = mix.wBitsPerSample;
            let is_float = if mix.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
                true
            } else if mix.wFormatTag == WAVE_FORMAT_EXTENSIBLE && mix.cbSize >= 22 {
                let ext = std::ptr::read_unaligned(mix_ptr as *const WAVEFORMATEXTENSIBLE);
                let sub_data1 = std::ptr::addr_of!(ext.SubFormat.data1).read_unaligned();
                sub_data1 == SUBTYPE_IEEE_FLOAT_DATA1
            } else {
                mix.wFormatTag != WAVE_FORMAT_PCM && bits == 32
            };

            let stream_flags = match source {
                AudioSource::SystemLoopback => AUDCLNT_STREAMFLAGS_LOOPBACK,
                AudioSource::Microphone => 0,
            };

            // 1 second shared-mode buffer (in 100-ns units)
            let init_res = audio_client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                stream_flags,
                10_000_000,
                0,
                mix_ptr,
                None,
            );
            CoTaskMemFree(Some(mix_ptr as *const _));
            init_res.map_err(|e| format!("WASAPI stream init failed: {e}"))?;

            let capture_client: IAudioCaptureClient = audio_client
                .GetService()
                .map_err(|e| format!("WASAPI capture service failed: {e}"))?;

            audio_client
                .Start()
                .map_err(|e| format!("WASAPI start failed: {e}"))?;

            println!(
                "[Shazam Audio] Capturing {} ({} Hz, {} ch, {}-bit {})",
                source.label(),
                src_rate,
                channels,
                bits,
                if is_float { "float" } else { "pcm" }
            );

            let start = Instant::now();
            let target_dur = Duration::from_millis(max_duration_ms as u64);
            let max_samples = ((src_rate as usize).min(192_000))
                .saturating_mul((max_duration_ms / 1000) as usize + 3)
                .max(16_000 * 15);
            let mut mono_src: Vec<f32> = Vec::with_capacity(
                ((src_rate as usize) * ((max_duration_ms / 1000) as usize + 2)).min(max_samples),
            );
            let mut peak_rms: f32 = 0.0;
            let mut avg_rms: f32 = 0.0;
            let mut slow_ref: f32 = 0.08;
            let fs = src_rate as f32;
            let a1 = 1.0 - (-std::f32::consts::TAU * 160.0 / fs).exp();
            let a2 = 1.0 - (-std::f32::consts::TAU * 420.0 / fs).exp();
            let a3 = 1.0 - (-std::f32::consts::TAU * 1000.0 / fs).exp();
            let a4 = 1.0 - (-std::f32::consts::TAU * 2400.0 / fs).exp();
            let a5 = 1.0 - (-std::f32::consts::TAU * 5200.0 / fs).exp();
            let (mut lp1, mut lp2, mut lp3, mut lp4, mut lp5) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);

            while start.elapsed() < target_dur {
                if cancel.load(Ordering::Relaxed) {
                    let _ = audio_client.Stop();
                    return Err("Cancelled".to_string());
                }

                let chunk_start = mono_src.len();
                let mut chunk_energy = 0.0_f64;
                let mut chunk_count = 0_usize;

                loop {
                    let pkt_frames = capture_client.GetNextPacketSize().unwrap_or(0);
                    if pkt_frames == 0 {
                        break;
                    }
                    let mut data_ptr: *mut u8 = std::ptr::null_mut();
                    let mut num_frames = 0_u32;
                    let mut flags = 0_u32;
                    if capture_client
                        .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                        .is_err()
                    {
                        break;
                    }

                    let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                        || data_ptr.is_null();
                    let n = num_frames as usize;

                    if silent {
                        mono_src.resize(mono_src.len() + n, 0.0);
                    } else if is_float && bits == 32 {
                        let floats =
                            std::slice::from_raw_parts(data_ptr as *const f32, n * channels);
                        for frame in floats.chunks_exact(channels) {
                            let m = downmix_f32(frame);
                            mono_src.push(m);
                            chunk_energy += (m as f64) * (m as f64);
                            chunk_count += 1;
                        }
                    } else if !is_float && bits == 32 {
                        let ints =
                            std::slice::from_raw_parts(data_ptr as *const i32, n * channels);
                        for frame in ints.chunks_exact(channels) {
                            let mut sum = 0.0_f32;
                            for &s in frame {
                                sum += (s as f64 / 2_147_483_648.0) as f32;
                            }
                            let m = (sum / channels as f32).clamp(-1.0, 1.0);
                            mono_src.push(m);
                            chunk_energy += (m as f64) * (m as f64);
                            chunk_count += 1;
                        }
                    } else if bits == 24 {
                        let bytes =
                            std::slice::from_raw_parts(data_ptr as *const u8, n * channels * 3);
                        for frame in bytes.chunks_exact(channels * 3) {
                            let mut sum = 0.0_f32;
                            for ch_b in frame.as_chunks::<3>().0 {
                                let raw = ((ch_b[0] as i32)
                                    | ((ch_b[1] as i32) << 8)
                                    | ((ch_b[2] as i32) << 16))
                                    << 8
                                    >> 8;
                                sum += raw as f32 / 8_388_608.0;
                            }
                            let m = (sum / channels as f32).clamp(-1.0, 1.0);
                            mono_src.push(m);
                            chunk_energy += (m as f64) * (m as f64);
                            chunk_count += 1;
                        }
                    } else if bits == 16 {
                        let ints =
                            std::slice::from_raw_parts(data_ptr as *const i16, n * channels);
                        for frame in ints.chunks_exact(channels) {
                            let mut sum = 0.0_f32;
                            for &s in frame {
                                sum += s as f32 / 32768.0;
                            }
                            let m = (sum / channels as f32).clamp(-1.0, 1.0);
                            mono_src.push(m);
                            chunk_energy += (m as f64) * (m as f64);
                            chunk_count += 1;
                        }
                    } else {
                        mono_src.resize(mono_src.len() + n, 0.0);
                    }

                    let _ = capture_client.ReleaseBuffer(num_frames);
                    if mono_src.len() >= max_samples {
                        break;
                    }
                }
                if mono_src.len() >= max_samples {
                    break;
                }

                let rms = if chunk_count > 0 {
                    (chunk_energy / chunk_count as f64).sqrt() as f32
                } else {
                    0.0
                };
                if rms > peak_rms {
                    peak_rms = rms;
                }
                // Dynamic loudness + 6-band crossover (preserves quiet vs loud contrast;
                // strict noise gate < 0.0025 => 0.0 so orb & bars sit completely still on silence)
                let db_val = if rms > 0.0005 {
                    (20.0 * rms.log10()).clamp(-60.0, 0.0)
                } else {
                    -60.0
                };
                let (level, bands) = if rms < 0.0025 || chunk_count == 0 {
                    avg_rms *= 0.85;
                    slow_ref = (slow_ref * 0.992).max(0.05);
                    (0.0, [0.0; 6])
                } else {
                    avg_rms = if avg_rms < 0.001 {
                        rms
                    } else {
                        avg_rms * 0.88 + rms * 0.12
                    };
                    if rms > slow_ref {
                        slow_ref = slow_ref * 0.78 + rms * 0.22;
                    } else {
                        slow_ref = (slow_ref * 0.996 + rms * 0.004).max(0.045);
                    }
                    let denom = (slow_ref * 1.35).max(0.05);
                    let base = ((rms / denom).clamp(0.0, 1.0)).powf(1.05) * 0.72;
                    let beat_punch = (((rms - avg_rms).max(0.0) / denom) * 1.65).clamp(0.0, 0.42);
                    let lvl = (base + beat_punch).clamp(0.05, 1.0);

                    let mut e = [0.0_f64; 6];
                    let slice = &mono_src[chunk_start..];
                    for &x in slice {
                        lp1 += a1 * (x - lp1);
                        lp2 += a2 * (x - lp2);
                        lp3 += a3 * (x - lp3);
                        lp4 += a4 * (x - lp4);
                        lp5 += a5 * (x - lp5);
                        let b = [
                            lp1 as f64,
                            (lp2 - lp1) as f64,
                            (lp3 - lp2) as f64,
                            (lp4 - lp3) as f64,
                            (lp5 - lp4) as f64,
                            (x - lp5) as f64,
                        ];
                        for k in 0..6 {
                            e[k] += b[k] * b[k];
                        }
                    }
                    let inv_n = 1.0 / (slice.len().max(1) as f64);
                    let weights = [1.15_f32, 1.35, 1.65, 2.05, 2.55, 3.1];
                    let mut out_b = [0.0_f32; 6];
                    for i in 0..6 {
                        let raw_i = (e[i] * inv_n).sqrt() as f32;
                        let norm = ((raw_i * weights[i]) / denom).clamp(0.0, 1.0);
                        out_b[i] = norm.powf(1.05).clamp(0.0, 1.0);
                    }
                    (lvl, out_b)
                };
                let elapsed_sec = start.elapsed().as_secs_f32();
                on_progress(elapsed_sec, level, db_val, bands);

                match on_checkpoint(elapsed_sec, &mono_src, src_rate, peak_rms) {
                    CaptureAction::Continue => {}
                    CaptureAction::Finish => break,
                    CaptureAction::Discard => {
                        let _ = audio_client.Stop();
                        return Ok(StreamSnapshot { samples_16k: Vec::new(), peak_rms });
                    }
                }

                std::thread::sleep(Duration::from_millis(20));
            }

            let _ = audio_client.Stop();

            if mono_src.is_empty() {
                return Ok(StreamSnapshot {
                    samples_16k: Vec::new(),
                    peak_rms: 0.0,
                });
            }

            let samples_16k = normalize_and_resample_to_16k_i16(&mono_src, src_rate);
            Ok(StreamSnapshot {
                samples_16k,
                peak_rms,
            })
        })();

        if com_init {
            CoUninitialize();
        }
        result
    }
}

#[cfg(not(windows))]
pub fn stream_capture_audio<P, C>(
    _source: AudioSource,
    _max_duration_ms: u32,
    _cancel: &AtomicBool,
    _on_progress: P,
    _on_checkpoint: C,
) -> Result<StreamSnapshot, String>
where
    P: FnMut(f32, f32, f32, [f32; 6]),
    C: FnMut(f32, &[f32], u32, f32) -> CaptureAction,
{
    Err("Audio capture is only supported on Windows".to_string())
}

#[cfg(windows)]
fn downmix_f32(frame: &[f32]) -> f32 {
    // For stereo or surround (5.1/7.1), prioritize front L/R channels when >2 channels
    // so silent rear/subwoofer channels don't dilute the signal.
    if frame.len() >= 2 {
        let active = frame.len().min(2);
        let mut sum = 0.0_f32;
        for &s in &frame[..active] {
            if s.is_finite() {
                sum += s;
            }
        }
        (sum / active as f32).clamp(-1.0, 1.0)
    } else if let Some(&s) = frame.first() {
        if s.is_finite() {
            s.clamp(-1.0, 1.0)
        } else {
            0.0
        }
    } else {
        0.0
    }
}

/// Auto-normalize quiet audio (e.g. 10–25% Windows/YouTube volume) to healthy full-scale
/// level, then apply a Blackman-windowed sinc low-pass resampler to 16 kHz i16 PCM.
pub fn normalize_and_resample_to_16k_i16(mono: &[f32], src_rate: u32) -> Vec<i16> {
    if mono.is_empty() || src_rate == 0 {
        return Vec::new();
    }

    // Remove DC offset and compute RMS (robust against single pops/notification spikes)
    let mut sum = 0.0_f64;
    for &s in mono {
        sum += s as f64;
    }
    let dc = (sum / mono.len() as f64) as f32;

    let mut energy = 0.0_f64;
    for &s in mono {
        let v = (s - dc) as f64;
        energy += v * v;
    }
    let rms = (energy / mono.len() as f64).sqrt() as f32;

    // Target RMS = 0.22 (~ -13 dBFS, optimal for Shazam's 1/64 spectral threshold)
    // Cap boost at 20x so pure silence / mic noise floor isn't amplified.
    let gain = if rms > 0.0005 {
        (0.22 / rms).clamp(1.0, 20.0)
    } else {
        1.0
    };

    let ratio = src_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_len = ((mono.len() as f64) / ratio) as usize;
    let mut out = Vec::with_capacity(out_len);

    if (src_rate as i64 - TARGET_SAMPLE_RATE as i64).abs() == 0 {
        for &s in mono {
            let v = soft_limit(((s - dc) * gain) as f64);
            out.push((v * 32767.0) as i16);
        }
        return out;
    }

    // Blackman-windowed sinc low-pass filter (cutoff at 0.90 * Nyquist of 16 kHz = 7.2 kHz)
    let cutoff = if ratio > 1.0 { 0.90 / ratio } else { 0.90 };
    let half_taps: isize = ((8.0 * ratio.max(1.0)).ceil() as isize).clamp(8, 32);
    let len = mono.len() as isize;

    for i in 0..out_len {
        let center = i as f64 * ratio;
        let center_i = center.floor() as isize;
        let mut acc = 0.0_f64;
        let mut w_sum = 0.0_f64;

        let k_start = (center_i - half_taps).max(0);
        let k_end = (center_i + half_taps).min(len - 1);
        let inv_span = 1.0 / (half_taps as f64);

        for k in k_start..=k_end {
            let x = k as f64 - center;
            let u = x * inv_span; // -1.0 .. 1.0
            if u.abs() >= 1.0 {
                continue;
            }
            // Blackman window
            let w_arg = PI * (u + 1.0);
            let win = 0.42 - 0.5 * w_arg.cos() + 0.08 * (2.0 * w_arg).cos();
            let sinc = if x.abs() < 1e-9 {
                1.0
            } else {
                let pix = PI * cutoff * x;
                pix.sin() / pix
            };
            let weight = win * sinc;
            acc += ((mono[k as usize] - dc) as f64) * weight;
            w_sum += weight;
        }

        let sample = if w_sum.abs() > 1e-9 {
            soft_limit((acc / w_sum) * (gain as f64))
        } else {
            0.0
        };
        out.push((sample * 32767.0) as i16);
    }

    out
}

/// Smooth knee limiter above 0.85 so RMS boosting never introduces harsh clipping harmonics.
#[inline]
fn soft_limit(x: f64) -> f64 {
    let ax = x.abs();
    if ax <= 0.85 {
        x
    } else {
        let excess = (ax - 0.85) / 0.15;
        let limited = 0.85 + 0.15 * excess.tanh();
        limited.copysign(x).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sinc_resampler_normalizes_quiet_48k_sine_cleanly() {
        // 0.5s of 1 kHz sine at 48 kHz and very quiet 5% volume
        let n = 24_000;
        let mono: Vec<f32> = (0..n)
            .map(|i| 0.05 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let out = normalize_and_resample_to_16k_i16(&mono, 48_000);
        assert_eq!(out.len(), 8_000);
        let peak = out.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 9_000, "expected RMS auto-gain normalization, got peak={peak}");
    }

    #[test]
    #[ignore]
    fn probe_local_wasapi_loopback() {
        let cancel = AtomicBool::new(false);
        let out = stream_capture_audio(
            AudioSource::SystemLoopback,
            7_000,
            &cancel,
            |_, _, _, _| {},
            |_, _, _, _| CaptureAction::Continue,
        )
        .expect("WASAPI loopback init failed");
        println!(
            "WASAPI probe OK: {} 16k samples, peak_rms={:.5}",
            out.samples_16k.len(),
            out.peak_rms
        );
        if out.peak_rms > 0.001 && out.samples_16k.len() >= 16_000 * 4 {
            let sig = super::super::fingerprint::fingerprint_pcm_16k(&out.samples_16k);
            let res = super::super::api::recognize_signature(&sig);
            println!("LIVE WASAPI SHAZAM RESULT: {:?}", res);
        }
    }

    #[test]
    #[ignore]
    fn live_wasapi_loopback_and_sinc_check() {
        if let Ok(path) = std::env::var("DYI_SHAZAM_TEST_48K_F32") {
            let raw = std::fs::read(&path).expect("read 48k f32");
            let all: Vec<f32> = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b) * 0.06) // simulate 6% quiet Windows volume!
                .collect();
            let mid = all.len() / 2;
            let slice = &all[mid - 48_000 * 6..mid + 48_000 * 6];
            let pcm_16k = normalize_and_resample_to_16k_i16(slice, 48_000);
            let sig = super::super::fingerprint::fingerprint_pcm_16k(&pcm_16k);
            let res = super::super::api::recognize_signature(&sig).expect("shazam http");
            match res {
                super::super::api::RecognizeOutcome::Matched(t) => {
                    println!("QUIET 6% 48kHz SINC MATCHED: {} - {}", t.title, t.artist);
                }
                super::super::api::RecognizeOutcome::NoMatch { .. } => {
                    panic!("Expected quiet 48kHz sinc match, got NoMatch");
                }
            }
        }
    }
}
