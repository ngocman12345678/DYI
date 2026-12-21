//! Lightweight on-demand 4-band WASAPI loopback audio meter for the Media soundwave.
//! - Uses a 4-band 1-pole IIR crossover (Bass <220Hz, Low-Mid 220-800Hz, Vocals 800-2800Hz, Treble >2800Hz).
//! - Preserves loud vs soft music dynamics via a slow 5-second loudness envelope.
//! - Zero CPU & zero active WASAPI session when paused or when another tab is active.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub struct FourBandFilter {
    a1: f32,
    a2: f32,
    a3: f32,
    lp1: f32,
    lp2: f32,
    lp3: f32,
    slow_ref: f32,
}

impl FourBandFilter {
    pub fn new(sample_rate: u32) -> Self {
        let fs = sample_rate.max(8_000) as f32;
        let coeff = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / fs).exp();
        Self {
            a1: coeff(220.0),
            a2: coeff(800.0),
            a3: coeff(2800.0),
            lp1: 0.0,
            lp2: 0.0,
            lp3: 0.0,
            slow_ref: 0.08,
        }
    }

    /// Process a chunk of mono samples in -1.0..=1.0 and return 4 normalized band levels (0.0..=1.0)
    /// that faithfully reflect quiet vs loud passages.
    pub fn process_chunk(&mut self, samples: &[f32]) -> [f32; 4] {
        if samples.is_empty() {
            return [0.0; 4];
        }
        let mut e0 = 0.0_f64;
        let mut e1 = 0.0_f64;
        let mut e2 = 0.0_f64;
        let mut e3 = 0.0_f64;
        let mut total_e = 0.0_f64;

        for &x in samples {
            let x = if x.is_finite() { x } else { 0.0 };
            self.lp1 += self.a1 * (x - self.lp1);
            self.lp2 += self.a2 * (x - self.lp2);
            self.lp3 += self.a3 * (x - self.lp3);

            let b0 = self.lp1 as f64;
            let b1 = (self.lp2 - self.lp1) as f64;
            let b2 = (self.lp3 - self.lp2) as f64;
            let b3 = (x - self.lp3) as f64;

            e0 += b0 * b0;
            e1 += b1 * b1;
            e2 += b2 * b2;
            e3 += b3 * b3;
            total_e += (x as f64) * (x as f64);
        }

        let inv_n = 1.0 / (samples.len() as f64);
        let overall_rms = (total_e * inv_n).sqrt() as f32;

        // Strict silence gate so paused/quiet gaps drop calm
        if overall_rms < 0.002 {
            self.slow_ref = (self.slow_ref * 0.992).max(0.05);
            return [0.0; 4];
        }

        // Slow-decay reference envelope: rises smoothly to match track loudness,
        // decays slowly over ~5s so soft verses stay visibly lower than loud choruses!
        if overall_rms > self.slow_ref {
            self.slow_ref = self.slow_ref * 0.78 + overall_rms * 0.22;
        } else {
            self.slow_ref = (self.slow_ref * 0.996 + overall_rms * 0.004).max(0.045);
        }

        // Compensate natural musical spectral rolloff (~3 dB/oct) across bands
        let weights = [1.15_f32, 1.45, 1.95, 2.85];
        let raw = [
            (e0 * inv_n).sqrt() as f32,
            (e1 * inv_n).sqrt() as f32,
            (e2 * inv_n).sqrt() as f32,
            (e3 * inv_n).sqrt() as f32,
        ];

        let denom = (self.slow_ref * 1.35).max(0.05);
        let mut out = [0.0_f32; 4];
        for i in 0..4 {
            let norm = ((raw[i] * weights[i]) / denom).clamp(0.0, 1.0);
            // Slightly expanded response accentuates loud beats vs gentle passages
            out[i] = norm.powf(1.05).clamp(0.0, 1.0);
        }
        out
    }
}

pub struct MediaAudioMeter {
    active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    bands: Arc<[AtomicU32; 4]>,
    wake: Arc<(Mutex<()>, Condvar)>,
}

impl MediaAudioMeter {
    pub fn start() -> Self {
        let active = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));
        let bands = Arc::new([
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
            AtomicU32::new(0.0_f32.to_bits()),
        ]);
        let wake = Arc::new((Mutex::new(()), Condvar::new()));

        let act = active.clone();
        let stop = shutdown.clone();
        let b = bands.clone();
        let wk = wake.clone();
        std::thread::Builder::new()
            .name("dyi-media-meter".into())
            .spawn(move || {
                run_meter_thread(act, stop, b, wk);
            })
            .ok();

        Self {
            active,
            shutdown,
            bands,
            wake,
        }
    }

    pub fn set_active(&self, enabled: bool) {
        let prev = self.active.swap(enabled, Ordering::AcqRel);
        if enabled && !prev {
            let (lock, cvar) = &*self.wake;
            if let Ok(_g) = lock.lock() {
                cvar.notify_one();
            }
        }
    }

    pub fn read_bands(&self) -> [f32; 4] {
        [
            f32::from_bits(self.bands[0].load(Ordering::Relaxed)),
            f32::from_bits(self.bands[1].load(Ordering::Relaxed)),
            f32::from_bits(self.bands[2].load(Ordering::Relaxed)),
            f32::from_bits(self.bands[3].load(Ordering::Relaxed)),
        ]
    }

    pub fn stop(&self) {
        self.active.store(false, Ordering::Release);
        self.shutdown.store(true, Ordering::Release);
        let (lock, cvar) = &*self.wake;
        if let Ok(_g) = lock.lock() {
            cvar.notify_one();
        }
    }
}

fn clear_bands(bands: &[AtomicU32; 4]) {
    for b in bands {
        b.store(0.0_f32.to_bits(), Ordering::Relaxed);
    }
}

#[cfg(windows)]
fn run_meter_thread(
    active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    bands: Arc<[AtomicU32; 4]>,
    wake: Arc<(Mutex<()>, Condvar)>,
) {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

    while !shutdown.load(Ordering::Acquire) {
        if !active.load(Ordering::Acquire) {
            clear_bands(&bands);
            // Park cleanly on Condvar = 0 idle CPU wakeups/sec!
            let (lock, cvar) = &*wake;
            if let Ok(mut guard) = lock.lock() {
                while !active.load(Ordering::Acquire) && !shutdown.load(Ordering::Acquire) {
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                }
            }
            continue;
        }
        // Run an active WASAPI loopback session until deactivated or stopped
        capture_meter_session(&active, &shutdown, &bands);
        clear_bands(&bands);
        if !shutdown.load(Ordering::Acquire) && active.load(Ordering::Acquire) {
            // Brief backoff if audio endpoint switched/restarted
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    if com_ok {
        unsafe { CoUninitialize() };
    }
}

#[cfg(windows)]
fn capture_meter_session(
    active: &AtomicBool,
    shutdown: &AtomicBool,
    bands: &[AtomicU32; 4],
) {
    use windows::Win32::Media::Audio::{
        eConsole, eMultimedia, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

    const WAVE_FORMAT_PCM: u16 = 1;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    const SUBTYPE_IEEE_FLOAT_DATA1: u32 = 3;

    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let Ok(device) = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
        else {
            return;
        };
        let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            return;
        };
        let Ok(mix_ptr) = client.GetMixFormat() else {
            return;
        };
        if mix_ptr.is_null() {
            return;
        }

        let mix: WAVEFORMATEX = std::ptr::read_unaligned(mix_ptr);
        let src_rate = mix.nSamplesPerSec.max(8_000);
        let channels = mix.nChannels.max(1) as usize;
        let bits = mix.wBitsPerSample;
        let is_float = if mix.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
            true
        } else if mix.wFormatTag == WAVE_FORMAT_EXTENSIBLE && mix.cbSize >= 22 {
            let ext = std::ptr::read_unaligned(mix_ptr as *const WAVEFORMATEXTENSIBLE);
            std::ptr::addr_of!(ext.SubFormat.data1).read_unaligned() == SUBTYPE_IEEE_FLOAT_DATA1
        } else {
            mix.wFormatTag != WAVE_FORMAT_PCM && bits == 32
        };

        let init_ok = client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                1_000_000, // 100ms low-latency buffer
                0,
                mix_ptr,
                None,
            )
            .is_ok();
        CoTaskMemFree(Some(mix_ptr as *const _));
        if !init_ok {
            return;
        }
        let Ok(capture) = client.GetService::<IAudioCaptureClient>() else {
            return;
        };
        if client.Start().is_err() {
            return;
        }

        let mut filter = FourBandFilter::new(src_rate);
        let mut mono_buf: Vec<f32> = Vec::with_capacity(2048);

        while active.load(Ordering::Relaxed) && !shutdown.load(Ordering::Relaxed) {
            mono_buf.clear();
            let mut err_occurred = false;

            loop {
                let pkt = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(_) => {
                        err_occurred = true;
                        break;
                    }
                };
                if pkt == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames = 0_u32;
                let mut flags = 0_u32;
                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    err_occurred = true;
                    break;
                }

                let silent =
                    (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();
                let n = num_frames as usize;

                if !silent {
                    let active_ch = channels.min(2);
                    if is_float && bits == 32 {
                        let floats =
                            std::slice::from_raw_parts(data_ptr as *const f32, n * channels);
                        for frame in floats.chunks_exact(channels) {
                            let mut s = 0.0_f32;
                            for &v in &frame[..active_ch] {
                                s += v;
                            }
                            mono_buf.push((s / active_ch as f32).clamp(-1.0, 1.0));
                        }
                    } else if bits == 16 {
                        let ints =
                            std::slice::from_raw_parts(data_ptr as *const i16, n * channels);
                        for frame in ints.chunks_exact(channels) {
                            let mut s = 0.0_f32;
                            for &v in &frame[..active_ch] {
                                s += v as f32 / 32768.0;
                            }
                            mono_buf.push((s / active_ch as f32).clamp(-1.0, 1.0));
                        }
                    }
                }

                let _ = capture.ReleaseBuffer(num_frames);
            }

            if err_occurred {
                break;
            }

            let lvls = if mono_buf.is_empty() {
                [0.0; 4]
            } else {
                filter.process_chunk(&mono_buf)
            };
            for i in 0..4 {
                bands[i].store(lvls[i].to_bits(), Ordering::Relaxed);
            }

            std::thread::sleep(Duration::from_millis(16));
        }

        let _ = client.Stop();
    }
}

#[cfg(not(windows))]
fn run_meter_thread(
    _active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    _bands: Arc<[AtomicU32; 4]>,
    wake: Arc<(Mutex<()>, Condvar)>,
) {
    let (lock, cvar) = &*wake;
    if let Ok(mut guard) = lock.lock() {
        while !shutdown.load(Ordering::Acquire) {
            guard = match cvar.wait(guard) {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_band_filter_separates_loud_bass_from_quiet_signal() {
        let mut filter = FourBandFilter::new(48_000);
        let loud_bass: Vec<f32> = (0..1024)
            .map(|i| 0.5 * (std::f32::consts::TAU * 90.0 * i as f32 / 48_000.0).sin())
            .collect();
        let quiet_bass: Vec<f32> = loud_bass.iter().map(|&v| v * 0.15).collect();

        let loud_out = filter.process_chunk(&loud_bass);
        let quiet_out = filter.process_chunk(&quiet_bass);

        assert!(loud_out[0] > loud_out[3], "90Hz bass should dominate band 0 over treble");
        assert!(
            loud_out[0] > quiet_out[0] * 1.8,
            "loud passage ({:.3}) must bounce higher than soft passage ({:.3})",
            loud_out[0],
            quiet_out[0]
        );
        assert_eq!(filter.process_chunk(&[0.0; 512]), [0.0; 4]);
    }
}
