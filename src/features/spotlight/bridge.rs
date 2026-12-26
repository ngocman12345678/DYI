use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::core::platform::{self, TaskbarApp};
use crate::{SpotlightResultModel, SpotlightWindow, WIN_SPOTLIGHT};

use super::module::spotlight::{
    GlassQuickCommand, SpotlightAction, SpotlightEngine, SpotlightItem,
};

pub struct SpotlightBridge {
    engine: Rc<SpotlightEngine>,
    results: Rc<RefCell<Vec<SpotlightItem>>>,
    cached_live: Rc<RefCell<Vec<TaskbarApp>>>,
    last_rev: RefCell<u64>,
    last_indexing: RefCell<bool>,
    last_status: RefCell<String>,
}

impl SpotlightBridge {
    pub fn init(
        spot_ui: &SpotlightWindow,
        hide_dock_menu: Rc<dyn Fn()>,
        on_glass_command: Rc<dyn Fn(GlassQuickCommand)>,
    ) -> (Self, Rc<dyn Fn()>) {
        let engine = Rc::new(SpotlightEngine::new());
        let results: Rc<RefCell<Vec<SpotlightItem>>> = Rc::new(RefCell::new(Vec::new()));
        let cached_live: Rc<RefCell<Vec<TaskbarApp>>> = Rc::new(RefCell::new(Vec::new()));

        let toggle_fn: Rc<dyn Fn()> = {
            let spot_weak = spot_ui.as_weak();
            let engine = engine.clone();
            let results = results.clone();
            let cached_live = cached_live.clone();
            Rc::new(move || {
                hide_dock_menu();
                let next = !platform::is_window_visible_for(WIN_SPOTLIGHT);
                if next {
                    engine.ensure_initialized();
                    let live = platform::list_native_taskbar_windows();
                    let (items, ms) = engine.search_filtered("", &live, 0);
                    *cached_live.borrow_mut() = live;
                    *results.borrow_mut() = items.clone();
                    if let Some(s) = spot_weak.upgrade() {
                        s.set_query("".into());
                        s.set_filter_mode(0);
                        s.set_selected_index(0);
                        s.set_is_indexing(engine.is_indexing());
                        s.set_status_text(engine.index_status_text(ms).into());
                        Self::apply_results(&s, &items);
                        platform::set_window_visible_for(WIN_SPOTLIGHT, true);
                        s.invoke_focus_input();
                    }
                } else {
                    cached_live.borrow_mut().clear();
                    results.borrow_mut().clear();
                    platform::set_window_visible_for(WIN_SPOTLIGHT, false);
                }
            })
        };

        {
            let toggle = toggle_fn.clone();
            platform::set_spotlight_hotkey_callback(Box::new(move || toggle()));
        }
        {
            let spot_weak = spot_ui.as_weak();
            let engine = engine.clone();
            let results = results.clone();
            let cached_live = cached_live.clone();
            spot_ui.on_query_changed(move |q| {
                let live = cached_live.borrow();
                let mode = spot_weak.upgrade().map(|s| s.get_filter_mode()).unwrap_or(0);
                let (items, ms) = engine.search_filtered(&q, &live, mode);
                *results.borrow_mut() = items.clone();
                if let Some(s) = spot_weak.upgrade() {
                    s.set_is_indexing(engine.is_indexing());
                    s.set_status_text(engine.index_status_text(ms).into());
                    Self::apply_results(&s, &items);
                }
            });
        }
        {
            let spot_weak = spot_ui.as_weak();
            let engine = engine.clone();
            let results = results.clone();
            let cached_live = cached_live.clone();
            spot_ui.on_filter_changed(move |mode| {
                let Some(s) = spot_weak.upgrade() else { return };
                let q = s.get_query().to_string();
                let live = cached_live.borrow();
                let (items, ms) = engine.search_filtered(&q, &live, mode);
                *results.borrow_mut() = items.clone();
                s.set_is_indexing(engine.is_indexing());
                s.set_status_text(engine.index_status_text(ms).into());
                Self::apply_results(&s, &items);
            });
        }
        {
            let results = results.clone();
            let cached_live = cached_live.clone();
            let glass_cmd = on_glass_command.clone();
            spot_ui.on_activate_index(move |idx| {
                let action = results
                    .borrow()
                    .get(idx as usize)
                    .map(|it| it.action.clone());
                if let Some(act) = action {
                    if !matches!(act, SpotlightAction::CalcResult) {
                        cached_live.borrow_mut().clear();
                        platform::set_window_visible_for(WIN_SPOTLIGHT, false);
                    }
                    match act {
                        SpotlightAction::GlassCommand(cmd) => glass_cmd(cmd),
                        other => SpotlightEngine::execute(&other),
                    }
                }
            });
        }
        {
            let results = results.clone();
            let cached_live = cached_live.clone();
            spot_ui.on_reveal_index(move |idx| {
                let path = results
                    .borrow()
                    .get(idx as usize)
                    .and_then(|it| it.reveal_path.clone());
                if let Some(p) = path {
                    cached_live.borrow_mut().clear();
                    platform::set_window_visible_for(WIN_SPOTLIGHT, false);
                    platform::open_file_location_native(&p);
                }
            });
        }
        {
            let cached_live = cached_live.clone();
            let results = results.clone();
            spot_ui.on_close_spotlight(move || {
                cached_live.borrow_mut().clear();
                results.borrow_mut().clear();
                platform::set_window_visible_for(WIN_SPOTLIGHT, false);
            });
        }

        (
            Self {
                engine,
                results,
                cached_live,
                last_rev: RefCell::new(0),
                last_indexing: RefCell::new(false),
                last_status: RefCell::new(String::new()),
            },
            toggle_fn,
        )
    }

    pub fn sync(&self, spot_ui: &SpotlightWindow) {
        if !platform::is_window_visible_for(WIN_SPOTLIGHT) {
            return;
        }
        let rev = self.engine.revision();
        let rev_changed = rev != *self.last_rev.borrow();
        let indexing = self.engine.is_indexing();
        let was_indexing = *self.last_indexing.borrow();

        if rev_changed {
            *self.last_rev.borrow_mut() = rev;
            let q = spot_ui.get_query().to_string();
            let live = self.cached_live.borrow();
            let (items, ms) = self
                .engine
                .search_filtered(&q, &live, spot_ui.get_filter_mode());
            *self.results.borrow_mut() = items.clone();
            Self::apply_results(spot_ui, &items);
            let status = self.engine.index_status_text(ms);
            spot_ui.set_status_text(status.clone().into());
            *self.last_status.borrow_mut() = status;
        }

        if indexing != was_indexing {
            spot_ui.set_is_indexing(indexing);
            *self.last_indexing.borrow_mut() = indexing;
        }
        if indexing || was_indexing {
            let status = self.engine.index_status_text(0.0);
            if *self.last_status.borrow() != status {
                spot_ui.set_status_text(status.clone().into());
                *self.last_status.borrow_mut() = status;
            }
        }
    }

    fn apply_results(spot_ui: &SpotlightWindow, items: &[SpotlightItem]) {
        let models: Vec<SpotlightResultModel> = items
            .iter()
            .map(|it| SpotlightResultModel {
                title: it.title.clone().into(),
                subtitle: it.subtitle.clone().into(),
                badge: it.badge.clone().into(),
                kind: it.kind,
                icon_kind: it.icon_kind,
                can_reveal: it.reveal_path.is_some(),
            })
            .collect();
        spot_ui.set_results(ModelRc::new(VecModel::from(models)));
    }
}
