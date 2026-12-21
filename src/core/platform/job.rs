//! Windows Job Object (kill-on-close child safety), free disk space guard,
//! and fixed-drive detection using zero extra Cargo crate features.

use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::Child;
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HANDLE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};

const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
const DRIVE_FIXED: u32 = 3;

#[repr(C)]
#[derive(Default)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
#[derive(Default)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Default)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(
        lp_job_attributes: *const core::ffi::c_void,
        lp_name: *const u16,
    ) -> HANDLE;
    fn SetInformationJobObject(
        h_job: HANDLE,
        job_object_info_class: u32,
        lp_job_object_info: *const core::ffi::c_void,
        cb_job_object_info_length: u32,
    ) -> BOOL;
    fn AssignProcessToJobObject(h_job: HANDLE, h_process: HANDLE) -> BOOL;
}

static CHILD_JOB_HANDLE: OnceLock<isize> = OnceLock::new();

fn global_job_handle() -> isize {
    *CHILD_JOB_HANDLE.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.0.is_null() {
            return 0;
        }
        let mut info = JobObjectExtendedLimitInformation::default();
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
        );
        if ok.as_bool() {
            job.0 as isize
        } else {
            let _ = windows::Win32::Foundation::CloseHandle(job);
            0
        }
    })
}

/// Assign any spawned child process (`aria2c`, `ffmpeg`, `scrcpy`, `adb`, installers) to the
/// process-wide `KILL_ON_JOB_CLOSE` Job Object so Windows terminates all children automatically
/// even on crash or Task Manager kill — preventing runaway disk/RAM leaks.
pub fn assign_child_to_job(child: &Child) {
    let raw_job = global_job_handle();
    if raw_job == 0 {
        return;
    }
    let proc_handle = HANDLE(child.as_raw_handle());
    unsafe {
        let _ = AssignProcessToJobObject(HANDLE(raw_job as *mut _), proc_handle);
    }
}

/// Return free bytes available to the current user on the volume containing `path`.
/// Walks up ancestors if `path` does not exist yet (e.g. a future output video file).
pub fn available_disk_space_bytes(path: &Path) -> Option<u64> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let wide: Vec<u16> = probe
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    unsafe {
        if GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            Some(&mut total),
            Some(&mut total_free),
        )
        .is_ok()
        {
            Some(free_avail)
        } else {
            None
        }
    }
}

/// Returns `true` only for internal fixed disks (`DRIVE_FIXED`), skipping USB removable drives,
/// optical drives, RAM disks, and slow network/cloud-mapped shares.
pub fn is_fixed_drive(root: &str) -> bool {
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == DRIVE_FIXED }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_object_and_disk_helpers_work_on_windows() {
        assert_ne!(global_job_handle(), 0, "Job Object should initialize cleanly");
        let free = available_disk_space_bytes(Path::new("C:\\nonexistent_subdir_check\\out.mp4"));
        assert!(free.unwrap_or(0) > 0, "C:\\ should report available free space");
        assert!(is_fixed_drive("C:\\"), "C:\\ should be detected as DRIVE_FIXED");
    }
}
