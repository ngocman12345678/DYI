use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::core::config::DyiConfig;
use crate::core::platform;
use crate::core::shapes::{DyiShape, DyiSpringRig};
use crate::{DyiLabWindow, SettingsRuleRow, SettingsWindow, WIN_DYI, WIN_SETTINGS};

use super::module::{AppRulesEngine, FullscreenMode, RuleOutcome};

pub struct AppRulesBridge {
    engine: Rc<RefCell<AppRulesEngine>>,
    last_outcome: RefCell<RuleOutcome>,
    dyi_is_dimmed: Rc<RefCell<bool>>,
}

impl AppRulesBridge {
    pub fn init(ui: &DyiLabWindow, settings_ui: &SettingsWindow) -> Self {
        let engine = Rc::new(RefCell::new(AppRulesEngine::load()));
        let dyi_is_dimmed = Rc::new(RefCell::new(false));

        Self::apply_settings_rules(settings_ui, &engine.borrow());
        ui.set_dim_opacity(engine.borrow().dim_opacity);

        {
            let eng = engine.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_select_fullscreen_mode(move |idx| {
                let mode = FullscreenMode::from_index(idx);
                eng.borrow_mut().set_fullscreen_mode(mode);
                if let Some(s) = s_weak.upgrade() {
                    s.set_fullscreen_mode(mode.index());
                }
            });
        }
        {
            let eng = engine.clone();
            let ui_weak = ui.as_weak();
            settings_ui.on_update_dim_opacity(move |val| {
                let clamped = val.clamp(0.20, 0.95);
                eng.borrow_mut().set_dim_opacity(clamped);
                if let Some(u) = ui_weak.upgrade() {
                    u.set_dim_opacity(clamped);
                }
            });
        }
        {
            let eng = engine.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_add_app_rule(move || {
                if let Some(exe_path) = platform::pick_exe_file_dialog() {
                    if eng.borrow_mut().add_rule_from_exe(&exe_path) {
                        if let Some(s) = s_weak.upgrade() {
                            Self::apply_settings_rules(&s, &eng.borrow());
                        }
                    }
                }
            });
        }
        {
            let eng = engine.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_cycle_app_rule(move |idx| {
                eng.borrow_mut().cycle_rule_action(idx as usize);
                if let Some(s) = s_weak.upgrade() {
                    Self::apply_settings_rules(&s, &eng.borrow());
                }
            });
        }
        {
            let eng = engine.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_remove_app_rule(move |idx| {
                eng.borrow_mut().remove_rule(idx as usize);
                if let Some(s) = s_weak.upgrade() {
                    Self::apply_settings_rules(&s, &eng.borrow());
                }
            });
        }

        Self {
            engine,
            last_outcome: RefCell::new(RuleOutcome::default()),
            dyi_is_dimmed,
        }
    }

    pub fn is_dimmed_flag(&self) -> Rc<RefCell<bool>> {
        self.dyi_is_dimmed.clone()
    }

    pub fn lock_dock_win_only(&self) -> bool {
        self.last_outcome.borrow().lock_dock_win_only
    }

    fn apply_settings_rules(settings_ui: &SettingsWindow, engine: &AppRulesEngine) {
        settings_ui.set_fullscreen_mode(engine.fullscreen_mode.index());
        settings_ui.set_dim_opacity(engine.dim_opacity);
        let rows: Vec<SettingsRuleRow> = engine
            .rules
            .iter()
            .enumerate()
            .map(|(idx, r)| SettingsRuleRow {
                idx: idx as i32,
                app_name: r.app_name.clone().into(),
                process_name: r.process_name.clone().into(),
                action_kind: r.action.index(),
                action_label: r.action.label().into(),
            })
            .collect();
        settings_ui.set_app_rules(ModelRc::new(VecModel::from(rows)));
    }

    pub fn sync(
        &self,
        ui: &DyiLabWindow,
        settings_ui: &SettingsWindow,
        rig: &RefCell<DyiSpringRig>,
        fg: Option<&platform::ForegroundAppInfo>,
        dyi_config: &RefCell<DyiConfig>,
    ) {
        let settings_open = platform::is_window_visible_for(WIN_SETTINGS);

        if settings_open {
            let fg_label = match fg {
                Some(info) if info.is_fullscreen => {
                    format!("Active: {} · FULLSCREEN", info.process_name)
                }
                Some(info) => format!("Active: {}", info.process_name),
                None => String::new(),
            };
            settings_ui.set_active_fg_text(fg_label.into());
        }

        let next_outcome = if settings_open {
            RuleOutcome::default()
        } else {
            self.engine.borrow().evaluate(fg)
        };

        let prev_outcome = self.last_outcome.borrow().clone();
        if next_outcome != prev_outcome {
            if next_outcome.hide_dyi != prev_outcome.hide_dyi {
                platform::set_window_visible_for(WIN_DYI, !next_outcome.hide_dyi);
            }
            if next_outcome.dim_dyi != prev_outcome.dim_dyi {
                *self.dyi_is_dimmed.borrow_mut() = next_outcome.dim_dyi;
                platform::set_window_click_through_for(WIN_DYI, next_outcome.dim_dyi);
                ui.set_is_dimmed(next_outcome.dim_dyi);
                if next_outcome.dim_dyi {
                    rig.borrow_mut().unpin_and_collapse();
                    ui.set_is_pinned(false);
                    settings_ui.set_is_pinned(false);
                }
                crate::sync_dyi_glass_shape(ui, &rig.borrow());
            }
            if next_outcome.force_stealth != prev_outcome.force_stealth {
                if next_outcome.force_stealth {
                    rig.borrow_mut().set_shape(DyiShape::Stealth);
                } else {
                    let saved_shape = DyiShape::from_index(dyi_config.borrow().shape);
                    rig.borrow_mut().set_shape(saved_shape);
                }
            }
            *self.last_outcome.borrow_mut() = next_outcome;
        }
    }
}
