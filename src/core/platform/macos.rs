use super::{HitRect, TaskbarApp, WindowAnchor};

pub fn init_platform() -> Result<(), slint::PlatformError> {
    Ok(())
}

pub fn set_spotlight_hotkey_callback(_cb: Box<dyn Fn()>) {}

pub fn set_next_window_spec(_logical_w: f32, _logical_h: f32, _anchor: WindowAnchor) {}

pub fn is_window_visible_for(_window_idx: usize) -> bool {
    false
}

pub fn set_window_visible_for(_window_idx: usize, _visible: bool) {}

pub fn set_window_pos_and_visible_for(
    _window_idx: usize,
    _ref_window_idx: usize,
    _rel_x: f32,
    _rel_y: f32,
    _visible: bool,
) {
}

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

pub fn end_task_native(_hwnd: isize) {}

pub fn toggle_window_topmost_native(_hwnd: isize) -> bool {
    false
}

pub fn launch_exe_native(_exe_path: &str) {}

pub fn open_file_location_native(_exe_path: &str) {}

pub fn open_file_default_native(_file_path: &str) {}

pub fn get_icon_for_exe_native(_exe_path: &str) -> slint::Image {
    slint::Image::default()
}

pub fn load_custom_icon_image(_path: &str) -> Option<slint::Image> {
    None
}

pub fn pick_image_file_dialog() -> Option<String> {
    None
}

pub fn pick_exe_file_dialog() -> Option<String> {
    None
}

pub fn pick_any_file_dialog() -> Option<String> {
    None
}
pub fn pick_media_files_dialog() -> Vec<String> {
    Vec::new()
}
pub fn pick_torrent_file_dialog() -> Option<String> {
    None
}
pub fn pick_folder_dialog() -> Option<String> {
    None
}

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
pub fn capture_region_to_clipboard_native(_x: i32, _y: i32, _w: i32, _h: i32) -> Result<(i32, i32), String> {
    Err("Not supported on macOS".to_string())
}
pub struct RecordingBorderHandle;
impl RecordingBorderHandle {
    pub fn show(_x: i32, _y: i32, _w: i32, _h: i32) -> Self {
        Self
    }
    pub fn close(&self) {}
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
