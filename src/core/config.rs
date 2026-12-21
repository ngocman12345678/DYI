use std::path::PathBuf;

use crate::core::platform::GlassConfig;
use crate::core::spring::SpringParams;

pub fn data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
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
    pub dyi_offset_x: f32,
    pub theme: i32,
    pub glass_style: i32,
    pub glass_blur: f32,
    pub glass_refraction: f32,
    pub glass_frost: f32,
    pub glass_specular: f32,
    pub ocr_offline: bool,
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
            dyi_offset_x: 0.0,
            theme: 0,
            glass_style: g.style,
            glass_blur: g.blur_px,
            glass_refraction: g.refraction,
            glass_frost: g.frost,
            glass_specular: g.specular,
            ocr_offline: false,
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
            _ => {}
        }
    }
    cfg
}

pub fn save_dyi_config(cfg: &DyiConfig) {
    let body = format!(
        "shape={}\npreset={}\nstiffness={:.2}\ndamping={:.2}\nmass={:.3}\ntime_scale={:.3}\ndock_style={}\ndock_auto_hide={}\ndyi_offset_x={:.1}\ntheme={}\nglass_style={}\nglass_blur={:.1}\nglass_refraction={:.3}\nglass_frost={:.3}\nglass_specular={:.3}\nocr_offline={}\n",
        cfg.shape,
        cfg.preset,
        cfg.stiffness,
        cfg.damping,
        cfg.mass,
        cfg.time_scale,
        cfg.dock_style,
        cfg.dock_auto_hide,
        cfg.dyi_offset_x,
        cfg.theme,
        cfg.glass_style,
        cfg.glass_blur,
        cfg.glass_refraction,
        cfg.glass_frost,
        cfg.glass_specular,
        if cfg.ocr_offline { 1 } else { 0 }
    );
    let _ = std::fs::write(dyi_config_path(), body);
}

pub fn launch_task_manager() {
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", "taskmgr"])
        .spawn();
}
