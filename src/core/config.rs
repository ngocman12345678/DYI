use std::path::PathBuf;

use crate::core::platform::GlassConfig;
use crate::core::spring::SpringParams;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

pub fn default_downloads_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let dl = PathBuf::from(profile).join("Downloads");
        if dl.exists() {
            return dl;
        }
    }
    data_dir()
}

#[derive(Debug, Clone)]
pub struct DyiConfig {
    pub shape: i32,
    pub preset: i32,
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
    pub time_scale: f32,
    pub dock_style: i32,
    pub dock_auto_hide: i32,
    pub dock_magnify: bool,
    pub dock_show_tray: bool,
    pub dock_show_clock: bool,
    pub dock_show_power: bool,
    pub module_mask: u32,
    pub dyi_offset_x: f32,
    pub theme: i32,
    pub glass_style: i32,
    pub glass_blur: f32,
    pub glass_refraction: f32,
    pub glass_frost: f32,
    pub glass_specular: f32,
    pub ocr_offline: bool,
    pub ocr_lang: i32,
    pub autoclick_interval_ms: u32,
    pub autoclick_button: i32,
    pub autoclick_jitter: bool,
    pub autoclick_hotkey: i32,
    pub ffmpeg_format: i32,
    pub shazam_source: i32,
    pub shazam_auto_save_history: bool,
    pub shazam_auto_collapse: bool,
    pub torrent_dl_limit_kbps: u32,
    pub torrent_ul_limit_kbps: u32,
    pub torrent_auto_stop_seed: bool,
}

impl DyiConfig {
    pub fn to_glass_config(&self) -> GlassConfig {
        GlassConfig {
            enabled: self.theme == 1,
            style: self.glass_style.clamp(0, 2),
            blur_px: self.glass_blur.clamp(4.0, 24.0),
            refraction: self.glass_refraction.clamp(0.0, 1.0),
            frost: self.glass_frost.clamp(0.0, 1.0),
            specular: self.glass_specular.clamp(0.0, 1.0),
        }
    }
}

impl Default for DyiConfig {
    fn default() -> Self {
        let p = SpringParams::APPLE_SNAPPY;
        let g = GlassConfig::default();
        Self {
            shape: 0,
            preset: 0,
            stiffness: p.stiffness,
            damping: p.damping,
            mass: p.mass,
            time_scale: 1.0,
            dock_style: 0,
            dock_auto_hide: 1,
            dock_magnify: true,
            dock_show_tray: true,
            dock_show_clock: true,
            dock_show_power: true,
            module_mask: 0x1FF,
            dyi_offset_x: 0.0,
            theme: 0,
            glass_style: g.style,
            glass_blur: g.blur_px,
            glass_refraction: g.refraction,
            glass_frost: g.frost,
            glass_specular: g.specular,
            ocr_offline: false,
            ocr_lang: 0,
            autoclick_interval_ms: 100,
            autoclick_button: 0,
            autoclick_jitter: true,
            autoclick_hotkey: 0,
            ffmpeg_format: 0,
            shazam_source: 0,
            shazam_auto_save_history: true,
            shazam_auto_collapse: true,
            torrent_dl_limit_kbps: 0,
            torrent_ul_limit_kbps: 5120,
            torrent_auto_stop_seed: true,
        }
    }
}

fn dyi_config_path() -> PathBuf {
    data_dir().join("dyi_config.ini")
}

pub fn load_dyi_config() -> DyiConfig {
    let mut cfg = DyiConfig::default();
    let Ok(content) = std::fs::read_to_string(dyi_config_path()) else {
        return cfg;
    };
    for line in content.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        match k {
            "shape" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.shape = n.clamp(0, 7);
                }
            }
            "preset" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.preset = n.clamp(-1, 3);
                }
            }
            "stiffness" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.stiffness = f.clamp(80.0, 600.0);
                }
            }
            "damping" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.damping = f.clamp(8.0, 55.0);
                }
            }
            "mass" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.mass = f.clamp(0.4, 2.5);
                }
            }
            "time_scale" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.time_scale = f.clamp(0.2, 1.5);
                }
            }
            "dock_auto_hide" => cfg.dock_auto_hide = v.parse::<i32>().unwrap_or(1).clamp(0, 2),
            "dock_style" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.dock_style = n.clamp(0, 2);
                }
            }
            "dock_magnify" => {
                cfg.dock_magnify = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "dock_show_tray" => {
                cfg.dock_show_tray = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "dock_show_clock" => {
                cfg.dock_show_clock = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "dock_show_power" => {
                cfg.dock_show_power = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "module_mask" => {
                if let Ok(n) = v.parse::<u32>() {
                    cfg.module_mask = n & 0x1FF;
                }
            }
            "dyi_offset_x" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.dyi_offset_x = f.clamp(-4000.0, 4000.0);
                }
            }
            "theme" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.theme = n.clamp(0, 1);
                }
            }
            "glass_style" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.glass_style = n.clamp(0, 2);
                }
            }
            "glass_blur" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.glass_blur = f.clamp(4.0, 24.0);
                }
            }
            "glass_refraction" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.glass_refraction = f.clamp(0.0, 1.0);
                }
            }
            "glass_frost" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.glass_frost = f.clamp(0.0, 1.0);
                }
            }
            "glass_specular" => {
                if let Ok(f) = v.parse::<f32>() {
                    cfg.glass_specular = f.clamp(0.0, 1.0);
                }
            }
            "ocr_offline" => {
                cfg.ocr_offline = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "ocr_lang" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.ocr_lang = n.clamp(0, 3);
                }
            }
            "autoclick_interval_ms" => {
                if let Ok(n) = v.parse::<u32>() {
                    cfg.autoclick_interval_ms = n.clamp(10, 500);
                }
            }
            "autoclick_button" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.autoclick_button = n.clamp(0, 2);
                }
            }
            "autoclick_jitter" => {
                cfg.autoclick_jitter = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "autoclick_hotkey" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.autoclick_hotkey = n.clamp(0, 2);
                }
            }
            "ffmpeg_format" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.ffmpeg_format = n.clamp(0, 1);
                }
            }
            "shazam_source" => {
                if let Ok(n) = v.parse::<i32>() {
                    cfg.shazam_source = n.clamp(0, 1);
                }
            }
            "shazam_auto_save_history" => {
                cfg.shazam_auto_save_history = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "shazam_auto_collapse" => {
                cfg.shazam_auto_collapse = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "torrent_dl_limit_kbps" => {
                if let Ok(n) = v.parse::<u32>() {
                    cfg.torrent_dl_limit_kbps = n.min(1_000_000);
                }
            }
            "torrent_ul_limit_kbps" => {
                if let Ok(n) = v.parse::<u32>() {
                    cfg.torrent_ul_limit_kbps = n.min(1_000_000);
                }
            }
            "torrent_auto_stop_seed" => {
                cfg.torrent_auto_stop_seed = v == "1" || v.eq_ignore_ascii_case("true");
            }
            _ => {}
        }
    }
    cfg
}

pub fn save_dyi_config(cfg: &DyiConfig) {
    let body = format!(
        "shape={}\npreset={}\nstiffness={:.2}\ndamping={:.2}\nmass={:.3}\ntime_scale={:.3}\ndock_style={}\ndock_auto_hide={}\ndock_magnify={}\ndock_show_tray={}\ndock_show_clock={}\ndock_show_power={}\nmodule_mask={}\ndyi_offset_x={:.1}\ntheme={}\nglass_style={}\nglass_blur={:.1}\nglass_refraction={:.3}\nglass_frost={:.3}\nglass_specular={:.3}\nocr_offline={}\nocr_lang={}\nautoclick_interval_ms={}\nautoclick_button={}\nautoclick_jitter={}\nautoclick_hotkey={}\nffmpeg_format={}\nshazam_source={}\nshazam_auto_save_history={}\nshazam_auto_collapse={}\ntorrent_dl_limit_kbps={}\ntorrent_ul_limit_kbps={}\ntorrent_auto_stop_seed={}\n",
        cfg.shape,
        cfg.preset,
        cfg.stiffness,
        cfg.damping,
        cfg.mass,
        cfg.time_scale,
        cfg.dock_style,
        cfg.dock_auto_hide,
        if cfg.dock_magnify { 1 } else { 0 },
        if cfg.dock_show_tray { 1 } else { 0 },
        if cfg.dock_show_clock { 1 } else { 0 },
        if cfg.dock_show_power { 1 } else { 0 },
        cfg.module_mask & 0x1FF,
        cfg.dyi_offset_x,
        cfg.theme,
        cfg.glass_style,
        cfg.glass_blur,
        cfg.glass_refraction,
        cfg.glass_frost,
        cfg.glass_specular,
        if cfg.ocr_offline { 1 } else { 0 },
        cfg.ocr_lang,
        cfg.autoclick_interval_ms,
        cfg.autoclick_button,
        if cfg.autoclick_jitter { 1 } else { 0 },
        cfg.autoclick_hotkey,
        cfg.ffmpeg_format,
        cfg.shazam_source,
        if cfg.shazam_auto_save_history { 1 } else { 0 },
        if cfg.shazam_auto_collapse { 1 } else { 0 },
        cfg.torrent_dl_limit_kbps,
        cfg.torrent_ul_limit_kbps,
        if cfg.torrent_auto_stop_seed { 1 } else { 0 }
    );
    let _ = std::fs::write(dyi_config_path(), body);
}

#[cfg(windows)]
pub fn is_windows_startup_enabled() -> bool {
    let mut cmd = std::process::Command::new("reg");
    cmd.args([
        "query",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
        "/v",
        "GlassIsland",
    ]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

#[cfg(not(windows))]
pub fn is_windows_startup_enabled() -> bool {
    false
}

#[cfg(windows)]
pub fn set_windows_startup_enabled(enabled: bool) -> bool {
    let mut cmd = std::process::Command::new("reg");
    if enabled {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        if exe.is_empty() {
            return false;
        }
        let quoted = format!("\"{exe}\"");
        cmd.args([
            "add",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "GlassIsland",
            "/t",
            "REG_SZ",
            "/d",
            &quoted,
            "/f",
        ]);
    } else {
        cmd.args([
            "delete",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "GlassIsland",
            "/f",
        ]);
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.output();
    is_windows_startup_enabled()
}

#[cfg(not(windows))]
pub fn set_windows_startup_enabled(_enabled: bool) -> bool {
    false
}

pub fn export_config_json(cfg: &DyiConfig) -> Result<PathBuf, String> {
    let path = default_downloads_dir().join("glassisland_settings_backup.json");
    let json = format!(
        "{{\n  \"version\": \"1.1.0\",\n  \"shape\": {},\n  \"preset\": {},\n  \"stiffness\": {:.2},\n  \"damping\": {:.2},\n  \"mass\": {:.3},\n  \"time_scale\": {:.3},\n  \"dock_style\": {},\n  \"dock_auto_hide\": {},\n  \"dock_magnify\": {},\n  \"dock_show_tray\": {},\n  \"dock_show_clock\": {},\n  \"dock_show_power\": {},\n  \"module_mask\": {},\n  \"dyi_offset_x\": {:.1},\n  \"theme\": {},\n  \"glass_style\": {},\n  \"glass_blur\": {:.1},\n  \"glass_refraction\": {:.3},\n  \"glass_frost\": {:.3},\n  \"glass_specular\": {:.3},\n  \"ocr_offline\": {},\n  \"ocr_lang\": {},\n  \"autoclick_interval_ms\": {},\n  \"autoclick_button\": {},\n  \"autoclick_jitter\": {},\n  \"autoclick_hotkey\": {},\n  \"ffmpeg_format\": {},\n  \"shazam_source\": {}\n}}\n",
        cfg.shape,
        cfg.preset,
        cfg.stiffness,
        cfg.damping,
        cfg.mass,
        cfg.time_scale,
        cfg.dock_style,
        cfg.dock_auto_hide,
        cfg.dock_magnify,
        cfg.dock_show_tray,
        cfg.dock_show_clock,
        cfg.dock_show_power,
        cfg.module_mask & 0x1FF,
        cfg.dyi_offset_x,
        cfg.theme,
        cfg.glass_style,
        cfg.glass_blur,
        cfg.glass_refraction,
        cfg.glass_frost,
        cfg.glass_specular,
        cfg.ocr_offline,
        cfg.ocr_lang,
        cfg.autoclick_interval_ms,
        cfg.autoclick_button,
        cfg.autoclick_jitter,
        cfg.autoclick_hotkey,
        cfg.ffmpeg_format,
        cfg.shazam_source
    );
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn launch_task_manager() {
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", "taskmgr"])
        .spawn();
}
