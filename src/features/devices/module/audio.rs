//! Pure Win32 CoreAudio device enumeration, Master + Microphone volume/mute control,
//! 1-click default endpoint switching via COM `IPolicyConfig`,
//! and Per-App WASAPI Volume Mixer (`IAudioSessionManager2` + `ISimpleAudioVolume`).

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceEntry {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppAudioSessionEntry {
    pub app_key: String,
    pub name: String,
    pub exe_path: String,
    /// 0 = generic app, 1 = browser, 2 = game, 3 = media/music, 4 = system sounds
    pub fallback_kind: i32,
    pub volume_pct: i32,
    pub muted: bool,
    pub is_playing: bool,
    pub peak: f32,
    pub is_system: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioSnapshot {
    pub outputs: Vec<AudioDeviceEntry>,
    pub inputs: Vec<AudioDeviceEntry>,
    pub volume_pct: i32,
    pub volume_muted: bool,
    pub mic_pct: i32,
    pub mic_muted: bool,
    pub mic_supported: bool,
    pub app_sessions: Vec<AppAudioSessionEntry>,
}

impl Default for AudioSnapshot {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            inputs: Vec::new(),
            volume_pct: 50,
            volume_muted: false,
            mic_pct: 80,
            mic_muted: false,
            mic_supported: false,
            app_sessions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RawAppSession {
    pub app_key: String,
    pub exe_path: String,
    pub display_name: String,
    pub volume_pct: i32,
    pub muted: bool,
    pub is_active: bool,
    pub peak: f32,
    pub is_system: bool,
}

/// Derive a clean human-readable app label and fallback icon kind from exe path / display name.
/// Fallback kinds: `0` = generic app, `1` = browser, `2` = game, `3` = media/music, `4` = system.
pub fn friendly_app_name(exe_path: &str, display_name: &str, is_system: bool) -> (String, i32) {
    if is_system {
        return ("Âm thanh hệ thống".to_string(), 4);
    }

    let file_stem = std::path::Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let lower_stem = file_stem.to_lowercase();
    let lower_path = exe_path.to_lowercase();

    // Known popular apps for crisp Vietnamese/clean labels
    let known: Option<(&str, i32)> = match lower_stem.as_str() {
        "brave" => Some(("Brave", 1)),
        "chrome" => Some(("Chrome", 1)),
        "msedge" => Some(("Microsoft Edge", 1)),
        "firefox" => Some(("Firefox", 1)),
        "opera" | "opera_gx" => Some(("Opera", 1)),
        "vivaldi" => Some(("Vivaldi", 1)),
        "arc" => Some(("Arc", 1)),
        "coccoc" | "browser" if lower_path.contains("coccoc") => Some(("Cốc Cốc", 1)),
        "spotify" => Some(("Spotify", 3)),
        "vlc" => Some(("VLC Media Player", 3)),
        "foobar2000" => Some(("foobar2000", 3)),
        "itunes" => Some(("iTunes", 3)),
        "musicbee" => Some(("MusicBee", 3)),
        "potplayermini64" | "potplayermini" => Some(("PotPlayer", 3)),
        "mpv" => Some(("mpv", 3)),
        "discord" | "discordptb" | "discordcanary" => Some(("Discord", 0)),
        "telegram" => Some(("Telegram", 0)),
        "zalo" => Some(("Zalo", 0)),
        "teams" | "ms-teams" => Some(("Microsoft Teams", 0)),
        "zoom" => Some(("Zoom", 0)),
        "obs64" | "obs32" => Some(("OBS Studio", 3)),
        "code" => Some(("VS Code", 0)),
        "valorant" | "valorant-win64-shipping" => Some(("Valorant", 2)),
        "league of legends" | "leagueclientux" => Some(("League of Legends", 2)),
        "cs2" => Some(("Counter-Strike 2", 2)),
        "dota2" => Some(("Dota 2", 2)),
        "genshinimpact" | "yuanshen" => Some(("Genshin Impact", 2)),
        "starrail" => Some(("Honkai: Star Rail", 2)),
        "zenlesszonezero" => Some(("Zenless Zone Zero", 2)),
        "wuwa" | "client-win64-shipping" if lower_path.contains("wuthering") => {
            Some(("Wuthering Waves", 2))
        }
        "minecraft" | "javaw" if lower_path.contains("minecraft") => Some(("Minecraft", 2)),
        "robloxplayerbeta" => Some(("Roblox", 2)),
        "steam" | "steamwebhelper" => Some(("Steam", 2)),
        "eldenring" => Some(("Elden Ring", 2)),
        "cyberpunk2077" => Some(("Cyberpunk 2077", 2)),
        "gta5" | "gtav" => Some(("GTA V", 2)),
        _ => None,
    };
    if let Some((name, kind)) = known {
        return (name.to_string(), kind);
    }

    // Detect game heuristics from path or Unreal/Unity exe naming
    let is_game = lower_path.contains("\\steamapps\\")
        || lower_path.contains("\\epic games\\")
        || lower_path.contains("\\riot games\\")
        || lower_path.contains("\\xboxgames\\")
        || lower_path.contains("\\games\\")
        || lower_stem.ends_with("-win64-shipping")
        || lower_stem.ends_with("-win32-shipping");

    let disp = display_name.trim();
    // Windows often returns `@%SystemRoot%\System32\AudioSrv.Dll,-202` for resource strings — ignore `@` refs
    let clean_disp = if !disp.is_empty() && !disp.starts_with('@') {
        Some(disp.to_string())
    } else {
        None
    };

    let raw_name = if let Some(d) = clean_disp {
        d
    } else if !file_stem.is_empty() {
        let stripped = file_stem
            .trim_end_matches("-Win64-Shipping")
            .trim_end_matches("-win64-shipping")
            .trim_end_matches("-Win32-Shipping")
            .trim_end_matches("_x64")
            .trim_end_matches("_64");
        let base = if stripped.is_empty() { file_stem } else { stripped };
        let mut chars = base.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => "Ứng dụng".to_string(),
        }
    } else {
        "Ứng dụng".to_string()
    };

    let kind = if is_game {
        2
    } else if lower_stem.contains("music")
        || lower_stem.contains("player")
        || lower_stem.contains("audio")
    {
        3
    } else {
        0
    };
    (raw_name, kind)
}

/// Group multiple WASAPI sessions belonging to the same app (e.g. multiple Brave tabs/processes),
/// sort actively playing apps to the top, and place System Sounds last.
pub fn group_and_sort_sessions(raw: Vec<RawAppSession>) -> Vec<AppAudioSessionEntry> {
    struct Acc {
        app_key: String,
        exe_path: String,
        display_name: String,
        vol_sum: i32,
        count: i32,
        all_muted: bool,
        any_active: bool,
        max_peak: f32,
        is_system: bool,
    }

    let mut groups: HashMap<String, Acc> = HashMap::new();
    for s in raw {
        let key = s.app_key.clone();
        groups
            .entry(key)
            .and_modify(|g| {
                g.vol_sum += s.volume_pct.clamp(0, 100);
                g.count += 1;
                g.all_muted &= s.muted;
                g.any_active |= s.is_active;
                if s.peak > g.max_peak {
                    g.max_peak = s.peak;
                }
                if g.exe_path.is_empty() && !s.exe_path.is_empty() {
                    g.exe_path = s.exe_path.clone();
                }
                if (g.display_name.is_empty() || g.display_name.starts_with('@'))
                    && !s.display_name.is_empty()
                    && !s.display_name.starts_with('@')
                {
                    g.display_name = s.display_name.clone();
                }
            })
            .or_insert_with(|| Acc {
                app_key: s.app_key,
                exe_path: s.exe_path,
                display_name: s.display_name,
                vol_sum: s.volume_pct.clamp(0, 100),
                count: 1,
                all_muted: s.muted,
                any_active: s.is_active,
                max_peak: s.peak,
                is_system: s.is_system,
            });
    }

    let mut entries: Vec<AppAudioSessionEntry> = groups
        .into_values()
        .map(|g| {
            let (name, fallback_kind) =
                friendly_app_name(&g.exe_path, &g.display_name, g.is_system);
            let volume_pct = if g.count > 0 {
                (g.vol_sum / g.count).clamp(0, 100)
            } else {
                100
            };
            let is_playing = g.any_active && !g.all_muted;
            AppAudioSessionEntry {
                app_key: g.app_key,
                name,
                exe_path: g.exe_path,
                fallback_kind,
                volume_pct,
                muted: g.all_muted,
                is_playing,
                peak: g.max_peak,
                is_system: g.is_system,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        a.is_system
            .cmp(&b.is_system)
            .then_with(|| b.is_playing.cmp(&a.is_playing))
            .then_with(|| (b.peak > 0.001).cmp(&(a.peak > 0.001)))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

#[cfg(windows)]
mod win_impl {
    use super::{
        group_and_sort_sessions, AppAudioSessionEntry, AudioDeviceEntry, AudioSnapshot,
        RawAppSession,
    };
    use std::ffi::c_void;
    use windows::core::{GUID, HRESULT, Interface, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, S_OK};
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive,
        AudioSessionStateExpired, EDataFlow, ERole,
        Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
        IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // PKEY_Device_FriendlyName: {A45C254E-DF1C-4EFD-8020-67D146A850E0}, pid = 14
    #[repr(C)]
    struct RawPropertyKey {
        fmtid: GUID,
        pid: u32,
    }

    const PKEY_FRIENDLY_NAME: RawPropertyKey = RawPropertyKey {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };

    // Minimal PROPVARIANT (24 bytes on 64-bit, 16 bytes on 32-bit; VT_LPWSTR = 31)
    #[repr(C)]
    struct RawPropVariant {
        vt: u16,
        reserved1: u16,
        reserved2: u16,
        reserved3: u16,
        ptr: *mut u16,
        pad: usize,
    }

    #[link(name = "ole32")]
    extern "system" {
        fn PropVariantClear(pvar: *mut RawPropVariant) -> HRESULT;
    }

    unsafe fn get_device_friendly_name(dev: &IMMDevice) -> Option<String> {
        let dev_ptr = dev.as_raw() as *mut *const *const c_void;
        if dev_ptr.is_null() {
            return None;
        }
        let dev_vtbl = *dev_ptr;
        type FnOpenPropStore =
            unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT;
        let open_prop_store: FnOpenPropStore = std::mem::transmute(*dev_vtbl.add(4));
        let mut store_ptr: *mut c_void = std::ptr::null_mut();
        if open_prop_store(dev.as_raw(), STGM_READ.0, &mut store_ptr).is_err()
            || store_ptr.is_null()
        {
            return None;
        }

        let store_vtbl = *(store_ptr as *mut *const *const c_void);
        type FnGetValue = unsafe extern "system" fn(
            *mut c_void,
            *const RawPropertyKey,
            *mut RawPropVariant,
        ) -> HRESULT;
        type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
        let get_value: FnGetValue = std::mem::transmute(*store_vtbl.add(5));
        let release: FnRelease = std::mem::transmute(*store_vtbl.add(2));

        let mut pv = RawPropVariant {
            vt: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            ptr: std::ptr::null_mut(),
            pad: 0,
        };
        let hr = get_value(store_ptr, &PKEY_FRIENDLY_NAME, &mut pv);
        let name = if hr.is_ok() && pv.vt == 31 && !pv.ptr.is_null() {
            PWSTR(pv.ptr).to_string().ok()
        } else {
            None
        };
        let _ = PropVariantClear(&mut pv);
        let _ = release(store_ptr);
        name
    }

    unsafe fn device_id_string(dev: &IMMDevice) -> Option<String> {
        let pwstr = dev.GetId().ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s
    }

    unsafe fn process_exe_path(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        let h_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h_proc,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(h_proc);
        if ok.is_ok() && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }

    unsafe fn session_app_key(pid: u32, is_system: bool) -> (String, String) {
        if is_system || pid == 0 {
            return ("system".to_string(), String::new());
        }
        if let Some(path) = process_exe_path(pid) {
            let key = path.to_lowercase();
            (key, path)
        } else {
            (format!("pid:{pid}"), String::new())
        }
    }

    unsafe fn enumerate_flow(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        is_input: bool,
    ) -> Vec<AudioDeviceEntry> {
        let default_id = enumerator
            .GetDefaultAudioEndpoint(flow, eConsole)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eMultimedia))
            .ok()
            .and_then(|d| device_id_string(&d))
            .unwrap_or_default();

        let Ok(col) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let count = col.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = col.Item(i) else {
                continue;
            };
            let Some(id) = device_id_string(&dev) else {
                continue;
            };
            let name = get_device_friendly_name(&dev).unwrap_or_else(|| {
                if is_input {
                    format!("Microphone {}", i + 1)
                } else {
                    format!("Thiết bị phát {}", i + 1)
                }
            });
            let is_default = !default_id.is_empty() && id == default_id;
            out.push(AudioDeviceEntry {
                id,
                name,
                is_default,
            });
        }
        out.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    unsafe fn query_endpoint_vol_mute(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
    ) -> Option<(i32, bool)> {
        let dev = enumerator
            .GetDefaultAudioEndpoint(flow, eConsole)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eMultimedia))
            .ok()?;
        let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        let lvl = ep.GetMasterVolumeLevelScalar().ok()?;
        let muted = ep.GetMute().ok()?.as_bool();
        Some(((lvl.clamp(0.0, 1.0) * 100.0).round() as i32, muted))
    }

    unsafe fn enumerate_app_sessions(enumerator: &IMMDeviceEnumerator) -> Vec<AppAudioSessionEntry> {
        let Ok(dev) = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
        else {
            return Vec::new();
        };
        let Ok(mgr): windows::core::Result<IAudioSessionManager2> =
            dev.Activate(CLSCTX_ALL, None)
        else {
            return Vec::new();
        };
        let Ok(session_enum) = mgr.GetSessionEnumerator() else {
            return Vec::new();
        };
        let count = session_enum.GetCount().unwrap_or(0);
        let self_pid = std::process::id();
        let mut raw = Vec::with_capacity(count.max(0) as usize);

        for i in 0..count {
            let Ok(ctrl) = session_enum.GetSession(i) else {
                continue;
            };
            let state = ctrl.GetState().unwrap_or(AudioSessionStateExpired);
            if state == AudioSessionStateExpired {
                continue;
            }
            let Ok(ctrl2): windows::core::Result<IAudioSessionControl2> = ctrl.cast() else {
                continue;
            };
            let is_system = ctrl2.IsSystemSoundsSession() == S_OK;
            let pid = ctrl2.GetProcessId().unwrap_or(0);
            let is_active = state == AudioSessionStateActive;

            // Hide our own process unless it is actively outputting audio
            if pid == self_pid && !is_active {
                continue;
            }

            let Ok(vol): windows::core::Result<ISimpleAudioVolume> = ctrl.cast() else {
                continue;
            };
            let lvl = vol.GetMasterVolume().unwrap_or(1.0).clamp(0.0, 1.0);
            let muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let peak = ctrl
                .cast::<IAudioMeterInformation>()
                .ok()
                .and_then(|m| m.GetPeakValue().ok())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);

            let display_name = ctrl
                .GetDisplayName()
                .ok()
                .map(|pw| {
                    let s = pw.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pw.0 as *const c_void));
                    s
                })
                .unwrap_or_default();

            let (app_key, exe_path) = session_app_key(pid, is_system);
            raw.push(RawAppSession {
                app_key,
                exe_path,
                display_name,
                volume_pct: (lvl * 100.0).round() as i32,
                muted,
                is_active,
                peak,
                is_system,
            });
        }

        group_and_sort_sessions(raw)
    }

    pub fn query_audio_snapshot() -> AudioSnapshot {
        unsafe {
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return AudioSnapshot::default();
            };

            let outputs = enumerate_flow(&enumerator, eRender, false);
            let inputs = enumerate_flow(&enumerator, eCapture, true);
            let (volume_pct, volume_muted) =
                query_endpoint_vol_mute(&enumerator, eRender).unwrap_or((50, false));
            let (mic_pct, mic_muted, mic_supported) =
                match query_endpoint_vol_mute(&enumerator, eCapture) {
                    Some((p, m)) => (p, m, true),
                    None => (0, false, false),
                };
            let app_sessions = enumerate_app_sessions(&enumerator);

            AudioSnapshot {
                outputs,
                inputs,
                volume_pct,
                volume_muted,
                mic_pct,
                mic_muted,
                mic_supported,
                app_sessions,
            }
        }
    }

    fn set_endpoint_volume(flow: EDataFlow, ratio: f32) -> Result<i32, String> {
        let clamped = ratio.clamp(0.0, 1.0);
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eMultimedia))
                .map_err(|e| format!("No default audio device: {e}"))?;
            let ep: IAudioEndpointVolume = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Volume control unavailable: {e}"))?;
            if clamped > 0.01 {
                let _ = ep.SetMute(false, std::ptr::null());
            }
            ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null())
                .map_err(|e| format!("Set volume failed: {e}"))?;
            Ok((clamped * 100.0).round() as i32)
        }
    }

    fn toggle_endpoint_mute(flow: EDataFlow) -> Result<bool, String> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eMultimedia))
                .map_err(|e| format!("No default audio device: {e}"))?;
            let ep: IAudioEndpointVolume = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Mute control unavailable: {e}"))?;
            let cur = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let next = !cur;
            ep.SetMute(next, std::ptr::null())
                .map_err(|e| format!("Toggle mute failed: {e}"))?;
            Ok(next)
        }
    }

    pub fn set_master_volume(ratio: f32) -> Result<i32, String> {
        set_endpoint_volume(eRender, ratio)
    }

    pub fn toggle_master_mute() -> Result<bool, String> {
        toggle_endpoint_mute(eRender)
    }

    pub fn set_mic_volume(ratio: f32) -> Result<i32, String> {
        set_endpoint_volume(eCapture, ratio)
    }

    pub fn toggle_mic_mute() -> Result<bool, String> {
        toggle_endpoint_mute(eCapture)
    }

    pub fn set_app_volume(target_key: &str, ratio: f32) -> Result<i32, String> {
        let clamped = ratio.clamp(0.0, 1.0);
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
                .map_err(|e| format!("No default output: {e}"))?;
            let mgr: IAudioSessionManager2 = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Session manager unavailable: {e}"))?;
            let session_enum = mgr
                .GetSessionEnumerator()
                .map_err(|e| format!("Session enum failed: {e}"))?;
            let count = session_enum.GetCount().unwrap_or(0);
            let mut matched = false;
            for i in 0..count {
                let Ok(ctrl) = session_enum.GetSession(i) else {
                    continue;
                };
                if ctrl.GetState().unwrap_or(AudioSessionStateExpired) == AudioSessionStateExpired {
                    continue;
                }
                let Ok(ctrl2): windows::core::Result<IAudioSessionControl2> = ctrl.cast() else {
                    continue;
                };
                let is_system = ctrl2.IsSystemSoundsSession() == S_OK;
                let pid = ctrl2.GetProcessId().unwrap_or(0);
                let (key, _) = session_app_key(pid, is_system);
                if key == target_key {
                    if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                        if clamped > 0.01 {
                            let _ = vol.SetMute(false, std::ptr::null());
                        }
                        if vol.SetMasterVolume(clamped, std::ptr::null()).is_ok() {
                            matched = true;
                        }
                    }
                }
            }
            if matched {
                Ok((clamped * 100.0).round() as i32)
            } else {
                Err("Session not found".to_string())
            }
        }
    }

    pub fn toggle_app_mute(target_key: &str) -> Result<bool, String> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
                .map_err(|e| format!("No default output: {e}"))?;
            let mgr: IAudioSessionManager2 = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Session manager unavailable: {e}"))?;
            let session_enum = mgr
                .GetSessionEnumerator()
                .map_err(|e| format!("Session enum failed: {e}"))?;
            let count = session_enum.GetCount().unwrap_or(0);

            let mut vols = Vec::new();
            let mut all_muted = true;
            for i in 0..count {
                let Ok(ctrl) = session_enum.GetSession(i) else {
                    continue;
                };
                if ctrl.GetState().unwrap_or(AudioSessionStateExpired) == AudioSessionStateExpired {
                    continue;
                }
                let Ok(ctrl2): windows::core::Result<IAudioSessionControl2> = ctrl.cast() else {
                    continue;
                };
                let is_system = ctrl2.IsSystemSoundsSession() == S_OK;
                let pid = ctrl2.GetProcessId().unwrap_or(0);
                let (key, _) = session_app_key(pid, is_system);
                if key == target_key {
                    if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                        let m = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                        all_muted &= m;
                        vols.push(vol);
                    }
                }
            }
            if vols.is_empty() {
                return Err("Session not found".to_string());
            }
            let next_mute = !all_muted;
            for vol in vols {
                let _ = vol.SetMute(next_mute, std::ptr::null());
            }
            Ok(next_mute)
        }
    }

    pub fn reset_all_app_volumes() -> Result<(), String> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
                .map_err(|e| format!("No default output: {e}"))?;
            let mgr: IAudioSessionManager2 = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Session manager unavailable: {e}"))?;
            let session_enum = mgr
                .GetSessionEnumerator()
                .map_err(|e| format!("Session enum failed: {e}"))?;
            let count = session_enum.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(ctrl) = session_enum.GetSession(i) else {
                    continue;
                };
                if ctrl.GetState().unwrap_or(AudioSessionStateExpired) == AudioSessionStateExpired {
                    continue;
                }
                if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                    let _ = vol.SetMasterVolume(1.0, std::ptr::null());
                    let _ = vol.SetMute(false, std::ptr::null());
                }
            }
            Ok(())
        }
    }

    // Standard Windows Vista/7/10/11 PolicyConfigClient COM CLSID & IPolicyConfig IID
    const CLSID_POLICY_CONFIG_CLIENT: GUID =
        GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

    pub fn set_default_audio_endpoint(device_id: &str) -> Result<(), String> {
        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            #[link(name = "ole32")]
            extern "system" {
                #[link_name = "CoCreateInstance"]
                fn ole_co_create_instance(
                    rclsid: *const GUID,
                    punk_outer: *mut c_void,
                    clsctx: u32,
                    riid: *const GUID,
                    ppv: *mut *mut c_void,
                ) -> HRESULT;
            }
            let mut raw_ptr: *mut c_void = std::ptr::null_mut();
            let hr = ole_co_create_instance(
                &CLSID_POLICY_CONFIG_CLIENT,
                std::ptr::null_mut(),
                CLSCTX_ALL.0,
                &IID_IPOLICY_CONFIG,
                &mut raw_ptr,
            );
            if hr.is_err() || raw_ptr.is_null() {
                return Err(format!("IPolicyConfig unavailable (0x{:08x})", hr.0 as u32));
            }

            let vtbl = *(raw_ptr as *mut *const *const c_void);
            type FnSetDefaultEndpoint =
                unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT;
            type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;

            let set_default: FnSetDefaultEndpoint = std::mem::transmute(*vtbl.add(13));
            let release: FnRelease = std::mem::transmute(*vtbl.add(2));

            let p = PCWSTR(wide.as_ptr());
            let r1 = set_default(raw_ptr, p, eConsole);
            let _ = set_default(raw_ptr, p, eMultimedia);
            let _ = set_default(raw_ptr, p, eCommunications);
            let _ = release(raw_ptr);

            if r1.is_ok() {
                Ok(())
            } else {
                Err(format!("Switch audio failed (0x{:08x})", r1.0 as u32))
            }
        }
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::AudioSnapshot;
    pub fn query_audio_snapshot() -> AudioSnapshot {
        AudioSnapshot::default()
    }
    pub fn set_master_volume(ratio: f32) -> Result<i32, String> {
        Ok((ratio.clamp(0.0, 1.0) * 100.0).round() as i32)
    }
    pub fn toggle_master_mute() -> Result<bool, String> {
        Ok(false)
    }
    pub fn set_mic_volume(ratio: f32) -> Result<i32, String> {
        Ok((ratio.clamp(0.0, 1.0) * 100.0).round() as i32)
    }
    pub fn toggle_mic_mute() -> Result<bool, String> {
        Ok(false)
    }
    pub fn set_app_volume(_key: &str, ratio: f32) -> Result<i32, String> {
        Ok((ratio.clamp(0.0, 1.0) * 100.0).round() as i32)
    }
    pub fn toggle_app_mute(_key: &str) -> Result<bool, String> {
        Ok(false)
    }
    pub fn reset_all_app_volumes() -> Result<(), String> {
        Ok(())
    }
    pub fn set_default_audio_endpoint(_device_id: &str) -> Result<(), String> {
        Err("Not supported".to_string())
    }
}

pub use win_impl::{
    query_audio_snapshot, reset_all_app_volumes, set_app_volume, set_default_audio_endpoint,
    set_master_volume, set_mic_volume, toggle_app_mute, toggle_master_mute, toggle_mic_mute,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_multi_process_apps_and_orders_playing_first_system_last() {
        let raw = vec![
            RawAppSession {
                app_key: "system".into(),
                exe_path: String::new(),
                display_name: "@%SystemRoot%\\System32\\AudioSrv.Dll,-202".into(),
                volume_pct: 100,
                muted: false,
                is_active: false,
                peak: 0.0,
                is_system: true,
            },
            RawAppSession {
                app_key: "c:\\spotify.exe".into(),
                exe_path: "C:\\Spotify.exe".into(),
                display_name: String::new(),
                volume_pct: 100,
                muted: false,
                is_active: false,
                peak: 0.0,
                is_system: false,
            },
            RawAppSession {
                app_key: "c:\\program files\\brave\\brave.exe".into(),
                exe_path: "C:\\Program Files\\Brave\\brave.exe".into(),
                display_name: String::new(),
                volume_pct: 80,
                muted: false,
                is_active: true,
                peak: 0.25,
                is_system: false,
            },
            RawAppSession {
                app_key: "c:\\program files\\brave\\brave.exe".into(),
                exe_path: "C:\\Program Files\\Brave\\brave.exe".into(),
                display_name: String::new(),
                volume_pct: 80,
                muted: true,
                is_active: false,
                peak: 0.0,
                is_system: false,
            },
            RawAppSession {
                app_key: "c:\\riot games\\valorant\\valorant-win64-shipping.exe".into(),
                exe_path: "C:\\Riot Games\\VALORANT\\VALORANT-Win64-Shipping.exe".into(),
                display_name: String::new(),
                volume_pct: 45,
                muted: false,
                is_active: true,
                peak: 0.12,
                is_system: false,
            },
        ];

        let grouped = group_and_sort_sessions(raw);
        assert_eq!(grouped.len(), 4);
        assert_eq!(grouped[0].name, "Brave");
        assert_eq!(grouped[0].fallback_kind, 1);
        assert!(grouped[0].is_playing);
        assert!(!grouped[0].muted);

        assert_eq!(grouped[1].name, "Valorant");
        assert_eq!(grouped[1].fallback_kind, 2);
        assert!(grouped[1].is_playing);

        assert_eq!(grouped[2].name, "Spotify");
        assert_eq!(grouped[2].fallback_kind, 3);
        assert!(!grouped[2].is_playing);

        assert_eq!(grouped[3].name, "Âm thanh hệ thống");
        assert!(grouped[3].is_system);
        assert_eq!(grouped[3].fallback_kind, 4);
    }
}
