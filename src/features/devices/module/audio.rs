//! Pure Win32 CoreAudio device enumeration, volume/mute control,
//! and 1-click default endpoint switching via COM `IPolicyConfig`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceEntry {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSnapshot {
    pub outputs: Vec<AudioDeviceEntry>,
    pub inputs: Vec<AudioDeviceEntry>,
    pub volume_pct: i32,
    pub volume_muted: bool,
}

impl Default for AudioSnapshot {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            inputs: Vec::new(),
            volume_pct: 50,
            volume_muted: false,
        }
    }
}

#[cfg(windows)]
mod win_impl {
    use super::{AudioDeviceEntry, AudioSnapshot};
    use std::ffi::c_void;
    use windows::core::{GUID, HRESULT, Interface, PCWSTR, PWSTR};
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole,
        Endpoints::IAudioEndpointVolume, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ,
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

    // Read PKEY_Device_FriendlyName directly via raw COM vtable of IMMDevice + IPropertyStore
    // (avoids pulling in `Win32_UI_Shell_PropertiesSystem` feature).
    unsafe fn get_device_friendly_name(dev: &IMMDevice) -> Option<String> {
        let dev_ptr = dev.as_raw() as *mut *const *const c_void;
        if dev_ptr.is_null() {
            return None;
        }
        let dev_vtbl = *dev_ptr;
        // IMMDevice vtable: 0=QI, 1=AddRef, 2=Release, 3=Activate, 4=OpenPropertyStore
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
        // IPropertyStore vtable: 0=QI, 1=AddRef, 2=Release, 3=GetCount, 4=GetAt, 5=GetValue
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
                    format!("Audio Output {}", i + 1)
                }
            });
            let is_default = !default_id.is_empty() && id == default_id;
            out.push(AudioDeviceEntry {
                id,
                name,
                is_default,
            });
        }
        // Put default device first, then sort alphabetically
        out.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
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

            let (volume_pct, volume_muted) = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
                .ok()
                .and_then(|dev| dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok())
                .and_then(|ep| {
                    let lvl = ep.GetMasterVolumeLevelScalar().ok()?;
                    let muted = ep.GetMute().ok()?.as_bool();
                    Some(((lvl.clamp(0.0, 1.0) * 100.0).round() as i32, muted))
                })
                .unwrap_or((50, false));

            AudioSnapshot {
                outputs,
                inputs,
                volume_pct,
                volume_muted,
            }
        }
    }

    pub fn set_master_volume(ratio: f32) -> Result<i32, String> {
        let clamped = ratio.clamp(0.0, 1.0);
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
                .map_err(|e| format!("No default output: {e}"))?;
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

    pub fn toggle_master_mute() -> Result<bool, String> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio init failed: {e}"))?;
            let dev = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
                .map_err(|e| format!("No default output: {e}"))?;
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
            // IPolicyConfig vtable:
            // 0=QI, 1=AddRef, 2=Release, 3=GetMixFormat, 4=GetDeviceFormat, 5=ResetDeviceFormat,
            // 6=SetDeviceFormat, 7=GetProcessingPeriod, 8=SetProcessingPeriod, 9=GetShareMode,
            // 10=SetShareMode, 11=GetPropertyValue, 12=SetPropertyValue, 13=SetDefaultEndpoint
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
    pub fn set_default_audio_endpoint(_device_id: &str) -> Result<(), String> {
        Err("Not supported".to_string())
    }
}

pub use win_impl::{
    query_audio_snapshot, set_default_audio_endpoint, set_master_volume, toggle_master_mute,
};
