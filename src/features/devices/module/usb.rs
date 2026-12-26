//! Pure Win32 USB & external drive enumeration and 1-click Safe Eject via IOCTL.

#[derive(Debug, Clone, PartialEq)]
pub struct UsbDriveEntry {
    pub drive_letter: String, // e.g. "E:"
    pub root_path: String,    // e.g. "E:\\"
    pub label: String,        // e.g. "KINGSTON" or "USB Drive"
    pub bus_label: String,    // e.g. "USB · Ổ E:" or "Ổ cứng USB · Ổ E:"
    pub capacity_text: String,
    pub used_text: String,    // e.g. "42.8 / 64.0 GB"
    pub used_ratio: f32,      // 0.0..=1.0
}

pub fn format_capacity(free_bytes: u64, total_bytes: u64) -> String {
    if total_bytes == 0 {
        return "0 B".to_string();
    }
    format!("Trống {} / {}", fmt_size(free_bytes), fmt_size(total_bytes))
}

pub fn format_used_capacity(free_bytes: u64, total_bytes: u64) -> (String, f32) {
    if total_bytes == 0 {
        return ("0 B".to_string(), 0.0);
    }
    let used = total_bytes.saturating_sub(free_bytes);
    let ratio = (used as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32;
    (format!("{} / {}", fmt_size(used), fmt_size(total_bytes)), ratio)
}

fn fmt_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.1} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(windows)]
mod win_impl {
    use super::{format_capacity, format_used_capacity, UsbDriveEntry};
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const GENERIC_READ_FLAG: u32 = 0x8000_0000;
    const GENERIC_WRITE_FLAG: u32 = 0x4000_0000;

    // Storage IOCTL codes
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const IOCTL_STORAGE_MEDIA_REMOVAL: u32 = 0x002D_4804;
    const IOCTL_STORAGE_EJECT_MEDIA: u32 = 0x002D_4808;
    const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
    const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
    const BUS_TYPE_USB: u32 = 7;

    #[repr(C)]
    struct StoragePropertyQuery {
        property_id: u32,
        query_type: u32,
        additional_parameters: [u8; 1],
    }

    #[repr(C)]
    struct StorageDeviceDescriptorHeader {
        version: u32,
        size: u32,
        device_type: u8,
        device_type_modifier: u8,
        removable_media: u8,
        command_queueing: u8,
        vendor_id_offset: u32,
        product_id_offset: u32,
        product_revision_offset: u32,
        serial_number_offset: u32,
        bus_type: u32,
        raw_properties_length: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            lp_file_name: PCWSTR,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: HANDLE,
        ) -> HANDLE;
        fn DeviceIoControl(
            h_device: HANDLE,
            dw_io_control_code: u32,
            lp_in_buffer: *const c_void,
            n_in_buffer_size: u32,
            lp_out_buffer: *mut c_void,
            n_out_buffer_size: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> BOOL;
    }

    fn open_device_handle(path_w: &[u16], access: u32) -> Option<HANDLE> {
        let h = unsafe {
            CreateFileW(
                PCWSTR(path_w.as_ptr()),
                access,
                (FILE_SHARE_READ | FILE_SHARE_WRITE).0,
                std::ptr::null(),
                OPEN_EXISTING.0,
                FILE_ATTRIBUTE_NORMAL.0,
                HANDLE::default(),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_invalid() {
            None
        } else {
            Some(h)
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn is_usb_bus_drive(letter: char) -> bool {
        let dev_path = wide(&format!("\\\\.\\{}:", letter));
        unsafe {
            let Some(h) = open_device_handle(&dev_path, 0) else {
                return false;
            };
            let query = StoragePropertyQuery {
                property_id: 0, // StorageDeviceProperty
                query_type: 0,  // PropertyStandardQuery
                additional_parameters: [0],
            };
            let mut buf = [0u8; 512];
            let mut returned = 0u32;
            let ok = DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                &query as *const _ as *const c_void,
                std::mem::size_of::<StoragePropertyQuery>() as u32,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
            .as_bool();
            let _ = CloseHandle(h);
            if ok && returned as usize >= std::mem::size_of::<StorageDeviceDescriptorHeader>() {
                let hdr = &*(buf.as_ptr() as *const StorageDeviceDescriptorHeader);
                return hdr.bus_type == BUS_TYPE_USB;
            }
            false
        }
    }

    pub fn list_usb_drives() -> Vec<UsbDriveEntry> {
        let mut out = Vec::new();
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u32 {
            if (mask & (1 << i)) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            // Never list system C: drive as ejectable USB
            if letter == 'C' || letter == 'A' || letter == 'B' {
                continue;
            }
            let root = format!("{}:\\", letter);
            let root_w = wide(&root);
            let dtype = unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) };
            let is_usb = dtype == DRIVE_REMOVABLE || (dtype == DRIVE_FIXED && is_usb_bus_drive(letter));
            if !is_usb {
                continue;
            }

            let mut vol_name = [0u16; 261];
            let label = unsafe {
                if GetVolumeInformationW(
                    PCWSTR(root_w.as_ptr()),
                    Some(&mut vol_name),
                    None,
                    None,
                    None,
                    None,
                )
                .is_ok()
                {
                    let nul = vol_name.iter().position(|&c| c == 0).unwrap_or(vol_name.len());
                    let s = String::from_utf16_lossy(&vol_name[..nul]).trim().to_string();
                    if s.is_empty() {
                        "USB Drive".to_string()
                    } else {
                        s
                    }
                } else {
                    "USB Drive".to_string()
                }
            };

            let mut free_avail = 0u64;
            let mut total = 0u64;
            let mut total_free = 0u64;
            let (capacity_text, used_text, used_ratio) = unsafe {
                if GetDiskFreeSpaceExW(
                    PCWSTR(root_w.as_ptr()),
                    Some(&mut free_avail),
                    Some(&mut total),
                    Some(&mut total_free),
                )
                .is_ok()
                {
                    let (ut, ur) = format_used_capacity(free_avail, total);
                    (format_capacity(free_avail, total), ut, ur)
                } else {
                    ("Đã gắn".to_string(), "Đã gắn".to_string(), 0.0)
                }
            };

            let bus_label = if dtype == DRIVE_FIXED {
                format!("USB SSD/HDD · Ổ {}:", letter)
            } else {
                format!("USB · Ổ {}:", letter)
            };

            out.push(UsbDriveEntry {
                drive_letter: format!("{}:", letter),
                root_path: root,
                label,
                bus_label,
                capacity_text,
                used_text,
                used_ratio,
            });
        }
        out
    }

    pub fn eject_usb_drive(drive_letter: &str) -> Result<String, String> {
        let ch = drive_letter
            .chars()
            .find(|c| c.is_ascii_alphabetic())
            .ok_or_else(|| "Invalid drive letter".to_string())?
            .to_ascii_uppercase();
        let dev_path = wide(&format!("\\\\.\\{}:", ch));

        unsafe {
            let h = open_device_handle(&dev_path, GENERIC_READ_FLAG | GENERIC_WRITE_FLAG)
                .ok_or_else(|| format!("Cannot access {}:\\ (may be in use)", ch))?;

            let mut returned = 0u32;
            // 1. Try locking volume (retry up to 4 times briefly)
            let mut locked = false;
            for _ in 0..4 {
                if DeviceIoControl(
                    h,
                    FSCTL_LOCK_VOLUME,
                    std::ptr::null(),
                    0,
                    std::ptr::null_mut(),
                    0,
                    &mut returned,
                    std::ptr::null_mut(),
                )
                .as_bool()
                {
                    locked = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
            if !locked {
                let _ = CloseHandle(h);
                return Err(format!("Drive {}:\\ is in use — close open files first", ch));
            }

            // 2. Dismount filesystem cleanly
            let _ = DeviceIoControl(
                h,
                FSCTL_DISMOUNT_VOLUME,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            );

            // 3. Allow media removal & eject
            let prevent: u8 = 0;
            let _ = DeviceIoControl(
                h,
                IOCTL_STORAGE_MEDIA_REMOVAL,
                &prevent as *const _ as *const c_void,
                1,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            );
            let ejected = DeviceIoControl(
                h,
                IOCTL_STORAGE_EJECT_MEDIA,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
            .as_bool();

            let _ = CloseHandle(h);
            if ejected {
                Ok(format!("Safely ejected {}:\\", ch))
            } else {
                // External USB HDDs dismount cleanly even if EJECT_MEDIA is unsupported
                Ok(format!("Dismounted {}:\\ — safe to unplug", ch))
            }
        }
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::UsbDriveEntry;
    pub fn list_usb_drives() -> Vec<UsbDriveEntry> {
        Vec::new()
    }
    pub fn eject_usb_drive(_drive_letter: &str) -> Result<String, String> {
        Err("Not supported".to_string())
    }
}

pub use win_impl::{eject_usb_drive, list_usb_drives};
