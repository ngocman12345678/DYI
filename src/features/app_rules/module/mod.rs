use std::path::PathBuf;

use crate::core::platform::ForegroundAppInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleAction {
    Dim = 0,
    Stealth = 1,
    AlwaysShow = 2,
    Hide = 3,
    GameMode = 4,
}

impl RuleAction {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Dim,
            1 => Self::Stealth,
            2 => Self::AlwaysShow,
            3 => Self::Hide,
            4 => Self::GameMode,
            _ => Self::Dim,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn next(self) -> Self {
        match self {
            Self::Dim => Self::Stealth,
            Self::Stealth => Self::AlwaysShow,
            Self::AlwaysShow => Self::Hide,
            Self::Hide => Self::GameMode,
            Self::GameMode => Self::Dim,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dim => "Dim DYI",
            Self::Stealth => "Stealth DYI",
            Self::AlwaysShow => "Always Bright",
            Self::Hide => "Hide DYI",
            Self::GameMode => "Game Mode",
        }
    }
}

/// Built-in non-game apps that commonly go fullscreen (browsers, media players, IDEs, remote desktop).
/// Any other fullscreen app (or any Direct3D exclusive fullscreen app) is treated as a game.
const NON_GAME_FULLSCREEN_PROCS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "arc.exe",
    "zen.exe",
    "waterfox.exe",
    "floorp.exe",
    "thorium.exe",
    "vlc.exe",
    "mpv.exe",
    "mpvnet.exe",
    "mpc-hc.exe",
    "mpc-hc64.exe",
    "mpc-be.exe",
    "mpc-be64.exe",
    "potplayermini.exe",
    "potplayermini64.exe",
    "wmplayer.exe",
    "video.ui.exe",
    "microsoft.media.player.exe",
    "photos.exe",
    "kodi.exe",
    "code.exe",
    "cursor.exe",
    "windsurf.exe",
    "devenv.exe",
    "idea64.exe",
    "clion64.exe",
    "rider64.exe",
    "windowsterminal.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "powerpnt.exe",
    "winword.exe",
    "excel.exe",
    "acrobat.exe",
    "msedgewebview2.exe",
    "mstsc.exe",
    "anydesk.exe",
    "parsec.exe",
    "obs64.exe",
    "explorer.exe",
    "discord.exe",
    "telegram.exe",
    "zalo.exe",
];

pub fn is_likely_game(fg: &ForegroundAppInfo) -> bool {
    if fg.is_d3d_fullscreen {
        return true;
    }
    if !fg.is_fullscreen {
        return false;
    }
    let proc_lower = fg.process_name.to_lowercase();
    !NON_GAME_FULLSCREEN_PROCS.contains(&proc_lower.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullscreenMode {
    Off = 0,
    DimDyi = 1,
    StealthDyi = 2,
    HideDyi = 3,
}

impl FullscreenMode {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Off,
            1 => Self::DimDyi,
            2 => Self::StealthDyi,
            3 => Self::HideDyi,
            _ => Self::DimDyi,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Clone)]
pub struct AppRuleEntry {
    pub app_name: String,
    pub process_name: String,
    pub action: RuleAction,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleOutcome {
    pub hide_dyi: bool,
    pub dim_dyi: bool,
    pub force_stealth: bool,
    pub lock_dock_win_only: bool,
}

fn rules_storage_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("dyi-lab");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("app_rules.tsv");
    }
    PathBuf::from("app_rules.tsv")
}

pub struct AppRulesEngine {
    pub fullscreen_mode: FullscreenMode,
    pub dim_opacity: f32,
    pub rules: Vec<AppRuleEntry>,
}

impl AppRulesEngine {
    pub fn load() -> Self {
        let mut engine = Self {
            fullscreen_mode: FullscreenMode::DimDyi,
            dim_opacity: 0.75,
            rules: Vec::new(),
        };

        let Ok(content) = std::fs::read_to_string(rules_storage_path()) else {
            return engine;
        };

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("#fullscreen_mode=") {
                if let Ok(idx) = rest.trim().parse::<i32>() {
                    engine.fullscreen_mode = FullscreenMode::from_index(idx);
                }
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("#dim_opacity=") {
                if let Ok(val) = rest.trim().parse::<f32>() {
                    engine.dim_opacity = val.clamp(0.20, 0.95);
                }
                continue;
            }
            let mut parts = trimmed.splitn(3, '\t');
            let Some(app_name) = parts.next() else {
                continue;
            };
            let Some(process_name) = parts.next() else {
                continue;
            };
            let action_idx = parts
                .next()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            if !process_name.is_empty() {
                engine.rules.push(AppRuleEntry {
                    app_name: app_name.to_string(),
                    process_name: process_name.to_lowercase(),
                    action: RuleAction::from_index(action_idx),
                });
            }
        }

        engine
    }

    pub fn save(&self) {
        let mut out = format!(
            "#fullscreen_mode={}\n#dim_opacity={:.2}\n",
            self.fullscreen_mode.index(),
            self.dim_opacity
        );
        for r in &self.rules {
            let clean_name = r.app_name.replace('\t', " ");
            let clean_proc = r.process_name.replace('\t', " ").to_lowercase();
            out.push_str(&format!(
                "{}\t{}\t{}\n",
                clean_name,
                clean_proc,
                r.action.index()
            ));
        }
        let _ = std::fs::write(rules_storage_path(), out);
    }

    pub fn set_fullscreen_mode(&mut self, mode: FullscreenMode) {
        self.fullscreen_mode = mode;
        self.save();
    }

    pub fn set_dim_opacity(&mut self, opacity: f32) {
        self.dim_opacity = opacity.clamp(0.20, 0.95);
        self.save();
    }

    pub fn add_rule_from_exe(&mut self, exe_path: &str) -> bool {
        let path = std::path::Path::new(exe_path);
        let Some(proc_name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let proc_lower = proc_name.to_lowercase();
        if proc_lower.is_empty() || self.rules.iter().any(|r| r.process_name == proc_lower) {
            return false;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(proc_name);
        let mut chars = stem.chars();
        let app_name = match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => proc_name.to_string(),
        };

        self.rules.push(AppRuleEntry {
            app_name,
            process_name: proc_lower,
            action: RuleAction::Dim,
        });
        self.save();
        true
    }

    pub fn cycle_rule_action(&mut self, idx: usize) {
        if let Some(rule) = self.rules.get_mut(idx) {
            rule.action = rule.action.next();
            self.save();
        }
    }

    pub fn remove_rule(&mut self, idx: usize) {
        if idx < self.rules.len() {
            self.rules.remove(idx);
            self.save();
        }
    }

    pub fn evaluate(&self, fg: Option<&ForegroundAppInfo>) -> RuleOutcome {
        let Some(fg) = fg else {
            return RuleOutcome::default();
        };

        let auto_game = is_likely_game(fg);
        let proc_lower = fg.process_name.to_lowercase();
        if let Some(rule) = self.rules.iter().find(|r| r.process_name == proc_lower) {
            return match rule.action {
                RuleAction::AlwaysShow => RuleOutcome::default(),
                RuleAction::Dim => RuleOutcome {
                    hide_dyi: false,
                    dim_dyi: true,
                    force_stealth: false,
                    lock_dock_win_only: auto_game,
                },
                RuleAction::Stealth => RuleOutcome {
                    hide_dyi: false,
                    dim_dyi: true,
                    force_stealth: true,
                    lock_dock_win_only: auto_game,
                },
                RuleAction::Hide => RuleOutcome {
                    hide_dyi: true,
                    dim_dyi: false,
                    force_stealth: false,
                    lock_dock_win_only: auto_game,
                },
                RuleAction::GameMode => RuleOutcome {
                    hide_dyi: false,
                    dim_dyi: true,
                    force_stealth: false,
                    lock_dock_win_only: true,
                },
            };
        }

        if fg.is_fullscreen || fg.is_d3d_fullscreen {
            let mut out = match self.fullscreen_mode {
                FullscreenMode::Off => RuleOutcome::default(),
                FullscreenMode::DimDyi => RuleOutcome {
                    hide_dyi: false,
                    dim_dyi: true,
                    force_stealth: false,
                    lock_dock_win_only: false,
                },
                FullscreenMode::StealthDyi => RuleOutcome {
                    hide_dyi: false,
                    dim_dyi: true,
                    force_stealth: true,
                    lock_dock_win_only: false,
                },
                FullscreenMode::HideDyi => RuleOutcome {
                    hide_dyi: true,
                    dim_dyi: false,
                    force_stealth: false,
                    lock_dock_win_only: false,
                },
            };
            out.lock_dock_win_only = auto_game;
            return out;
        }

        RuleOutcome::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg(proc: &str, fs: bool) -> ForegroundAppInfo {
        ForegroundAppInfo {
            process_name: proc.to_string(),
            exe_path: format!("C:\\Apps\\{}", proc),
            is_fullscreen: fs,
            is_maximized: false,
            is_d3d_fullscreen: false,
        }
    }

    #[test]
    fn fullscreen_dims_dyi_and_locks_dock_only_for_games() {
        let engine = AppRulesEngine {
            fullscreen_mode: FullscreenMode::DimDyi,
            dim_opacity: 0.75,
            rules: vec![],
        };
        assert_eq!(
            engine.evaluate(Some(&fg("valorant.exe", true))),
            RuleOutcome {
                hide_dyi: false,
                dim_dyi: true,
                force_stealth: false,
                lock_dock_win_only: true,
            }
        );
        // Fullscreen browser (e.g. YouTube) dims DYI but does NOT lock Dock to Win-only
        assert_eq!(
            engine.evaluate(Some(&fg("chrome.exe", true))),
            RuleOutcome {
                hide_dyi: false,
                dim_dyi: true,
                force_stealth: false,
                lock_dock_win_only: false,
            }
        );
        assert_eq!(
            engine.evaluate(Some(&fg("valorant.exe", false))),
            RuleOutcome::default()
        );
    }

    #[test]
    fn per_app_game_mode_and_always_show_override_dock_lock() {
        let engine = AppRulesEngine {
            fullscreen_mode: FullscreenMode::DimDyi,
            dim_opacity: 0.75,
            rules: vec![
                AppRuleEntry {
                    app_name: "WindowedGame".into(),
                    process_name: "mygame.exe".into(),
                    action: RuleAction::GameMode,
                },
                AppRuleEntry {
                    app_name: "NotAGame".into(),
                    process_name: "blender.exe".into(),
                    action: RuleAction::AlwaysShow,
                },
            ],
        };
        // Windowed game with explicit GameMode rule locks Dock
        assert!(engine.evaluate(Some(&fg("mygame.exe", false))).lock_dock_win_only);
        // Fullscreen non-browser app with AlwaysShow rule is explicitly excluded from GameMode
        assert!(!engine.evaluate(Some(&fg("blender.exe", true))).lock_dock_win_only);
    }

    #[test]
    fn saved_hide_mode_and_per_app_hide_target_only_dyi() {
        let mut engine = AppRulesEngine {
            fullscreen_mode: FullscreenMode::from_index(3),
            dim_opacity: 0.75,
            rules: vec![],
        };
        assert!(engine.evaluate(Some(&fg("video.exe", true))).hide_dyi);
        assert!(!engine.evaluate(Some(&fg("video.exe", false))).hide_dyi);
        engine.rules.push(AppRuleEntry {
            app_name: "Video".into(),
            process_name: "video.exe".into(),
            action: RuleAction::from_index(3),
        });
        assert!(engine.evaluate(Some(&fg("video.exe", false))).hide_dyi);
        assert_eq!(RuleAction::Hide.label(), "Hide DYI");
    }

    #[test]
    fn per_app_always_show_overrides_fullscreen() {
        let engine = AppRulesEngine {
            fullscreen_mode: FullscreenMode::DimDyi,
            dim_opacity: 0.75,
            rules: vec![AppRuleEntry {
                app_name: "Chrome".into(),
                process_name: "chrome.exe".into(),
                action: RuleAction::AlwaysShow,
            }],
        };
        assert_eq!(
            engine.evaluate(Some(&fg("CHROME.EXE", true))),
            RuleOutcome::default()
        );
    }

    #[test]
    fn per_app_stealth_works_even_when_windowed() {
        let engine = AppRulesEngine {
            fullscreen_mode: FullscreenMode::Off,
            dim_opacity: 0.75,
            rules: vec![AppRuleEntry {
                app_name: "Photoshop".into(),
                process_name: "photoshop.exe".into(),
                action: RuleAction::Stealth,
            }],
        };
        assert_eq!(
            engine.evaluate(Some(&fg("Photoshop.exe", false))),
            RuleOutcome {
                hide_dyi: false,
                dim_dyi: true,
                force_stealth: true,
                lock_dock_win_only: false,
            }
        );
    }
}
