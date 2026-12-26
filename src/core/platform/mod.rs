#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAnchor {
    TopCenter,
    TopOffset(i32),
    BottomCenter,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct TaskbarApp {
    pub hwnd: isize,
    pub title: String,
    pub app_name: String,
    pub exe_path: String,
    pub icon: slint::Image,
    pub is_focused: bool,
    pub is_minimized: bool,
    pub is_topmost: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ForegroundAppInfo {
    pub process_name: String,
    pub exe_path: String,
    pub is_fullscreen: bool,
    pub is_maximized: bool,
    pub is_d3d_fullscreen: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct HitRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[cfg(not(windows))]
pub fn overlay_has_focus() -> bool {
    false
}

pub mod glass;
pub use glass::{GlassConfig, GlassWindowShape};

#[cfg(target_os = "windows")]
mod job;
#[cfg(target_os = "windows")]
mod snip;
#[cfg(target_os = "windows")]
mod taskbar;
#[cfg(target_os = "windows")]
mod taskbar_guard;
#[cfg(target_os = "windows")]
mod tray;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub use job::{assign_child_to_job, available_disk_space_bytes, is_fixed_drive};

#[cfg(target_os = "windows")]
pub use snip::{
    capture_region_to_clipboard_native, select_screen_region_native, RecordingBorderHandle,
};

#[cfg(target_os = "windows")]
pub use taskbar::{
    close_window_native, end_task_native, focus_window_native, get_foreground_app_info,
    get_icon_for_exe_native, launch_exe_native, list_native_taskbar_windows,
    load_custom_icon_image, open_file_default_native, open_file_location_native,
    pick_any_file_dialog, pick_exe_file_dialog, pick_folder_dialog, pick_image_file_dialog,
    pick_media_files_dialog, pick_torrent_file_dialog,
    toggle_or_focus_window_native, toggle_window_topmost_native,
};
#[cfg(target_os = "windows")]
pub use taskbar_guard::{
    refresh_hidden_work_area,
    restore_taskbar_if_hidden, run_taskbar_guard_if_requested, set_native_taskbar_visible,
    taskbar_guard_active,
};
#[cfg(target_os = "windows")]
pub use windows::{
    overlay_has_focus, cursor_at_bottom_edge,
    dismissed_settings_on_press, dismissed_spotlight_on_press, dismissed_devices_on_press,
    confirm_power_action, lock_workstation_native, sleep_pc_native, open_quick_settings, open_system_tray, get_cursor_logical_pos_for, get_cursor_screen_x, get_process_memory_mb, init_platform,
    is_live_glass_capture_active, is_left_mouse_down, is_window_visible_for, set_autoclick_hotkey_callback,
    set_autoclick_hotkey_vk, set_drop_files_callback, set_glass_shape_for, set_high_freq_mode,
    set_liquid_glass_config, set_next_window_spec, set_ocr_hotkey_callback,
    set_shazam_hotkey_callback,
    set_record_region_hotkey_callback, set_screenshot_hotkey_callback,
    set_spotlight_hotkey_callback, set_dock_win_only_lock, set_dock_win_revealed,
    set_dock_win_toggle_callback, set_dock_win_dismiss_callback,
    set_window_click_through_for, set_window_pos_and_visible_for,
    set_window_top_offset_x_for, set_window_visible_for,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    assign_child_to_job, available_disk_space_bytes, capture_region_to_clipboard_native,
    close_window_native, end_task_native, focus_window_native, get_cursor_logical_pos_for,
    get_cursor_screen_x, get_foreground_app_info, get_icon_for_exe_native, get_process_memory_mb,
    init_platform, is_fixed_drive, is_live_glass_capture_active, is_window_visible_for,
    launch_exe_native, list_native_taskbar_windows, load_custom_icon_image,
    open_file_default_native, open_file_location_native, pick_any_file_dialog, pick_exe_file_dialog,
    pick_folder_dialog, pick_image_file_dialog, pick_media_files_dialog, pick_torrent_file_dialog, restore_taskbar_if_hidden,
    select_screen_region_native, set_autoclick_hotkey_callback, set_autoclick_hotkey_vk,
    set_drop_files_callback, set_glass_shape_for, set_high_freq_mode, set_liquid_glass_config,
    set_native_taskbar_visible, set_next_window_spec, set_ocr_hotkey_callback,
    set_shazam_hotkey_callback,
    set_record_region_hotkey_callback, set_screenshot_hotkey_callback,
    set_spotlight_hotkey_callback, set_window_click_through_for, set_window_pos_and_visible_for,
    set_window_top_offset_x_for, set_window_visible_for, toggle_or_focus_window_native,
    toggle_window_topmost_native, update_click_through, RecordingBorderHandle,
};

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod fallback {
    use super::{HitRect, TaskbarApp, WindowAnchor};

    pub fn init_platform() -> Result<(), slint::PlatformError> {
        Ok(())
    }
    pub fn set_next_window_spec(_logical_w: f32, _logical_h: f32, _anchor: WindowAnchor) {}
    pub fn set_window_visible_for(_window_idx: usize, _visible: bool) {}
    pub fn update_click_through(_window: &slint::Window, _hit_rects: &[HitRect]) {}
    pub fn get_cursor_logical_pos_for(_window_idx: usize) -> Option<(f32, f32)> {
        None
    }
    pub fn get_process_memory_mb() -> f32 {
        0.0
    }
    pub fn list_native_taskbar_windows() -> Vec<TaskbarApp> {
        Vec::new()
    }
    pub fn toggle_or_focus_window_native(_hwnd: isize) {}
    pub fn focus_window_native(_hwnd: isize) {}
    pub fn close_window_native(_hwnd: isize) {}
    pub fn set_native_taskbar_visible(_visible: bool) {}
    pub fn restore_taskbar_if_hidden() {}
    pub fn get_foreground_app_info() -> Option<super::ForegroundAppInfo> {
        None
    }
    pub fn set_autoclick_hotkey_callback(_cb: Box<dyn Fn()>) {}
    pub fn set_autoclick_hotkey_vk(_vk: u16) {}
    pub fn set_window_click_through_for(_window_idx: usize, _enabled: bool) {}
    pub fn set_ocr_hotkey_callback(_cb: Box<dyn Fn()>) {}
    pub fn set_shazam_hotkey_callback(_cb: Box<dyn Fn()>) {}
    pub fn set_screenshot_hotkey_callback(_cb: Box<dyn Fn()>) {}
    pub fn set_record_region_hotkey_callback(_cb: Box<dyn Fn()>) {}
    pub fn set_drop_files_callback(_cb: Box<dyn Fn(Vec<String>)>) {}
    pub fn is_left_mouse_down() -> bool {
        false
    }
    pub fn select_screen_region_native() -> Option<(i32, i32, i32, i32)> {
        None
    }
    pub fn capture_region_to_clipboard_native(
        _x: i32,
        _y: i32,
        _w: i32,
        _h: i32,
    ) -> Result<(i32, i32), String> {
        Err("Not supported".to_string())
    }
    pub struct RecordingBorderHandle;
    impl RecordingBorderHandle {
        pub fn show(_x: i32, _y: i32, _w: i32, _h: i32) -> Self {
            Self
        }
        pub fn close(&self) {}
    }
    pub fn pick_any_file_dialog() -> Option<String> {
        None
    }
    pub fn pick_media_files_dialog() -> Vec<String> {
        Vec::new()
    }
    pub fn open_file_default_native(_file_path: &str) {}
    pub fn pick_torrent_file_dialog() -> Option<String> {
        None
    }
    pub fn pick_folder_dialog() -> Option<String> {
        None
    }
    pub fn get_cursor_screen_x() -> Option<f32> {
        None
    }
    pub fn set_window_top_offset_x_for(_window_idx: usize, offset_x: f32) -> f32 {
        offset_x
    }
    pub fn set_high_freq_mode(_active: bool) {}
    pub fn assign_child_to_job(_child: &std::process::Child) {}
    pub fn available_disk_space_bytes(_path: &std::path::Path) -> Option<u64> {
        None
    }
    pub fn is_fixed_drive(_root: &str) -> bool {
        true
    }
    pub fn set_liquid_glass_config(_cfg: super::GlassConfig) {}
    pub fn set_glass_shape_for(_window_idx: usize, _shape: super::GlassWindowShape) {}
    pub fn is_live_glass_capture_active() -> bool {
        false
    }
}
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub use fallback::{
    assign_child_to_job, available_disk_space_bytes, capture_region_to_clipboard_native,
    close_window_native, focus_window_native, get_cursor_logical_pos_for, get_cursor_screen_x,
    get_foreground_app_info, get_process_memory_mb, init_platform, is_fixed_drive,
    is_live_glass_capture_active, is_left_mouse_down, list_native_taskbar_windows,
    open_file_default_native, pick_any_file_dialog, pick_folder_dialog, pick_media_files_dialog,
    pick_torrent_file_dialog, restore_taskbar_if_hidden,
    select_screen_region_native, set_autoclick_hotkey_callback, set_autoclick_hotkey_vk,
    set_drop_files_callback, set_glass_shape_for, set_high_freq_mode, set_liquid_glass_config,
    set_native_taskbar_visible, set_next_window_spec, set_ocr_hotkey_callback,
    set_shazam_hotkey_callback,
    set_record_region_hotkey_callback, set_screenshot_hotkey_callback,
    set_window_click_through_for, set_window_top_offset_x_for, set_window_visible_for,
    toggle_or_focus_window_native, update_click_through, RecordingBorderHandle,
};
