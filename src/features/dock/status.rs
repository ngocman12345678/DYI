//! Poll Windows away from the UI thread. Only the latest sample is needed.
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Networking::Connectivity::{NetworkConnectivityLevel as Level, NetworkInformation};
use windows::Win32::Media::Audio::{
    eConsole, eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
    MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Network {
    Offline,
    Limited,
    Wifi(Option<u8>),
    Ethernet,
    Other,
    Unknown,
}

impl Network {
    fn read() -> Self {
        let profile = match NetworkInformation::GetInternetConnectionProfile() {
            Ok(profile) => profile,
            // WinRT returns a null profile when no connection is available.
            Err(e) if e.code() == windows::core::Error::empty().code() => return Self::Offline,
            Err(_) => return Self::Unknown,
        };
        match profile.GetNetworkConnectivityLevel() {
            Ok(Level::None) => return Self::Offline,
            Ok(Level::InternetAccess) => {}
            Ok(_) => return Self::Limited,
            Err(_) => return Self::Unknown,
        }
        let kind = profile
            .NetworkAdapter()
            .and_then(|a| a.IanaInterfaceType())
            .ok();
        if profile.IsWlanConnectionProfile().unwrap_or(false) || kind == Some(71) {
            let bars = profile.GetSignalBars().and_then(|b| b.Value()).ok();
            Self::Wifi(bars.map(|n| n.min(5)))
        } else if kind == Some(6) {
            Self::Ethernet
        } else {
            Self::Other
        }
    }

    // Corresponds to the network-images list in dock.slint.
    fn display(self) -> (i32, String) {
        match self {
            Self::Offline => (0, "Ngoại tuyến".into()),
            Self::Limited => (1, "Mạng hạn chế".into()),
            Self::Ethernet => (2, "Ethernet".into()),
            Self::Other => (3, "Đã kết nối".into()),
            Self::Unknown => (4, "Không rõ mạng".into()),
            Self::Wifi(None) => (5, "Wi-Fi".into()),
            Self::Wifi(Some(bars)) => (6 + i32::from(bars), format!("Wi-Fi {bars}/5")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Volume {
    percent: u8,
    muted: bool,
}

fn default_output() -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let output = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .or_else(|_| devices.GetDefaultAudioEndpoint(eRender, eMultimedia))?;
        output.Activate(CLSCTX_ALL, None)
    }
}

fn volume(endpoint: &IAudioEndpointVolume) -> Option<Volume> {
    unsafe {
        let level = endpoint.GetMasterVolumeLevelScalar().ok()?;
        let muted = endpoint.GetMute().ok()?.as_bool();
        Some(Volume {
            percent: (level.clamp(0.0, 1.0) * 100.0).round() as u8,
            muted,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Status {
    network: Network,
    volume: Option<Volume>,
}

impl Status {
    fn apply(self, dock: &crate::DockWindow) {
        let (icon, network) = self.network.display();
        let (percent, muted, sound) = match self.volume {
            Some(Volume { percent, muted }) => {
                let label = if muted { "Tắt tiếng" } else { "Âm lượng" };
                (i32::from(percent), muted, format!("{label} {percent}%"))
            }
            None => (-1, false, "Không có âm thanh".into()),
        };
        dock.set_network_icon(icon);
        dock.set_network_label(network.clone().into());
        dock.set_volume_percent(percent);
        dock.set_volume_muted(muted);
        dock.set_quick_status(format!("{network} · {sound}").into());
    }
}

#[derive(Default)]
pub struct TrayMonitor(Arc<Mutex<Option<Status>>>);

impl TrayMonitor {
    pub fn start() -> Self {
        let monitor = Self::default();
        let shared = Arc::downgrade(&monitor.0);
        let _ = std::thread::Builder::new()
            .name("dock-status".into())
            .spawn(move || {
                if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                    return;
                }
                let mut endpoint = None;
                let mut network = Network::Unknown;
                let mut last = None;
                let mut tick = 0;
                while let Some(slot) = shared.upgrade() {
                    // Refresh the default endpoint when headphones or speakers change.
                    if tick == 0 {
                        endpoint = default_output().ok();
                        network = Network::read();
                    }
                    let status = Status {
                        network,
                        volume: endpoint.as_ref().and_then(volume),
                    };
                    if last != Some(status) {
                        if let Ok(mut g) = slot.lock() {
                            *g = Some(status);
                        }
                        last = Some(status);
                    }
                    drop(slot);
                    tick = (tick + 1) % 4;
                    std::thread::sleep(Duration::from_millis(250));
                }
                drop(endpoint);
                unsafe { RoUninitialize() };
            });
        monitor
    }

    pub fn sync(&self, dock: &crate::DockWindow) {
        let pending = self.0.lock().ok().and_then(|mut g| g.take());
        if let Some(status) = pending {
            status.apply(dock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_missing_signal_from_low_signal_and_offline() {
        assert_eq!(Network::Offline.display().0, 0);
        assert_eq!(Network::Limited.display().0, 1);
        assert_eq!(Network::Ethernet.display().0, 2);
        assert_eq!(Network::Wifi(None).display().0, 5);
        for n in 0..=5 {
            assert_eq!(Network::Wifi(Some(n)).display().0, 6 + i32::from(n));
        }
    }
}
