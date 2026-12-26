use std::cell::{Cell, RefCell};
use std::rc::Rc;

use chrono::{Datelike, Timelike};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::core::config::{launch_task_manager, save_dyi_config, DyiConfig};
use crate::core::platform::{self, GlassWindowShape};
use crate::{
    DockIconModel, DockMenuWindow, DockWindow, DyiLabWindow, SettingsAppRow, SettingsWindow,
    WIN_DEVICES, WIN_DOCK, WIN_DOCK_MENU,
};

use super::module::{
    DockIconFrame, DockSpringRig, DockStyle, DockVisibility, DOCK_MENU_HEIGHT, DOCK_MENU_WIDTH,
};

pub struct DockBridge {
    #[cfg(windows)]
    tray: super::status::TrayMonitor,
    pub rig: Rc<RefCell<DockSpringRig>>,
    was_active: RefCell<bool>,
    last_clock_key: Cell<(u32, u32, u32)>,
}

impl DockBridge {
    pub fn init(
        dock_ui: &DockWindow,
        menu_ui: &DockMenuWindow,
        settings_ui: &SettingsWindow,
        dyi_config: Rc<RefCell<DyiConfig>>,
        hide_dock_menu: Rc<dyn Fn()>,
        open_settings_at_tab: Rc<dyn Fn(i32)>,
        toggle_spotlight: Rc<dyn Fn()>,
        toggle_devices: Rc<dyn Fn(f32, f32, i32)>,
    ) -> Self {
        let mut initial_dock = DockSpringRig::new();
        {
            let cfg = dyi_config.borrow();
            initial_dock.set_style(DockStyle::from_index(cfg.dock_style));
            initial_dock.magnify_enabled = cfg.dock_magnify;
            initial_dock.show_tray = cfg.dock_show_tray;
            initial_dock.show_clock = cfg.dock_show_clock;
            initial_dock.show_power = cfg.dock_show_power;
            initial_dock.refresh_bar_target();
        }
        let dock_rig = Rc::new(RefCell::new(initial_dock));
        let menu_target: Rc<RefCell<Option<DockIconFrame>>> = Rc::new(RefCell::new(None));

        dock_ui.set_items(ModelRc::new(VecModel::<DockIconModel>::default()));
        dock_rig
            .borrow_mut()
            .sync_apps(platform::list_native_taskbar_windows());
        dock_rig.borrow_mut().step(0.016);
        Self::apply_frame(dock_ui, &dock_rig.borrow());

        // ─── Settings: Dock & Icons callbacks ───
        {
            let cfg = dyi_config.borrow();
            settings_ui.set_dock_auto_hide(cfg.dock_auto_hide);
            settings_ui.set_dock_magnify(cfg.dock_magnify);
            settings_ui.set_dock_show_tray(cfg.dock_show_tray);
            settings_ui.set_dock_show_clock(cfg.dock_show_clock);
            settings_ui.set_dock_show_power(cfg.dock_show_power);
        }
        {
            let cfg = dyi_config.clone();
            let weak = settings_ui.as_weak();
            settings_ui.on_select_dock_auto_hide(move |mode| {
                let mut c = cfg.borrow_mut();
                c.dock_auto_hide = mode.clamp(0, 2);
                save_dyi_config(&c);
                if let Some(s) = weak.upgrade() {
                    s.set_dock_auto_hide(c.dock_auto_hide);
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let cfg = dyi_config.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_toggle_dock_magnify(move || {
                let next = {
                    let mut c = cfg.borrow_mut();
                    c.dock_magnify = !c.dock_magnify;
                    save_dyi_config(&c);
                    c.dock_magnify
                };
                dock_rig.borrow_mut().magnify_enabled = next;
                if let Some(s) = s_weak.upgrade() {
                    s.set_dock_magnify(next);
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let cfg = dyi_config.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_toggle_dock_tray(move || {
                let next = {
                    let mut c = cfg.borrow_mut();
                    c.dock_show_tray = !c.dock_show_tray;
                    save_dyi_config(&c);
                    c.dock_show_tray
                };
                {
                    let mut d = dock_rig.borrow_mut();
                    d.show_tray = next;
                    d.refresh_bar_target();
                }
                if let Some(d_ui) = dock_weak.upgrade() {
                    Self::apply_frame(&d_ui, &dock_rig.borrow());
                }
                if let Some(s) = s_weak.upgrade() {
                    s.set_dock_show_tray(next);
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let cfg = dyi_config.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_toggle_dock_clock(move || {
                let next = {
                    let mut c = cfg.borrow_mut();
                    c.dock_show_clock = !c.dock_show_clock;
                    save_dyi_config(&c);
                    c.dock_show_clock
                };
                {
                    let mut d = dock_rig.borrow_mut();
                    d.show_clock = next;
                    d.refresh_bar_target();
                }
                if let Some(d_ui) = dock_weak.upgrade() {
                    Self::apply_frame(&d_ui, &dock_rig.borrow());
                }
                if let Some(s) = s_weak.upgrade() {
                    s.set_dock_show_clock(next);
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let cfg = dyi_config.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_toggle_dock_power(move || {
                let next = {
                    let mut c = cfg.borrow_mut();
                    c.dock_show_power = !c.dock_show_power;
                    save_dyi_config(&c);
                    c.dock_show_power
                };
                {
                    let mut d = dock_rig.borrow_mut();
                    d.show_power = next;
                    d.refresh_bar_target();
                }
                if let Some(d_ui) = dock_weak.upgrade() {
                    Self::apply_frame(&d_ui, &dock_rig.borrow());
                }
                if let Some(s) = s_weak.upgrade() {
                    s.set_dock_show_power(next);
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let s_weak = settings_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            settings_ui.on_toggle_dock(move || {
                let next = {
                    let mut d = dock_rig.borrow_mut();
                    d.visible = !d.visible;
                    d.visible
                };
                if !next {
                    hide_menu();
                }
                #[cfg(not(windows))]
                platform::set_window_visible_for(WIN_DOCK, next);
                if let Some(s) = s_weak.upgrade() {
                    s.set_dock_visible(next);
                }
            });
        }
        {
            let s_weak = settings_ui.as_weak();
            settings_ui.on_toggle_taskbar(move || {
                if let Some(s) = s_weak.upgrade() {
                    platform::set_native_taskbar_visible(s.get_taskbar_hidden());
                    #[cfg(windows)]
                    s.set_taskbar_hidden(platform::taskbar_guard_active());
                    #[cfg(not(windows))]
                    s.set_taskbar_hidden(!s.get_taskbar_hidden());
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let cfg = dyi_config.clone();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_select_dock_style(move |idx| {
                let style = DockStyle::from_index(idx);
                dock_rig.borrow_mut().set_style(style);
                {
                    let mut c = cfg.borrow_mut();
                    c.dock_style = style.index();
                    save_dyi_config(&c);
                }
                if let Some(s) = s_weak.upgrade() {
                    s.set_dock_style(style.index());
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_change_icon(move |idx| {
                let exe_path = dock_rig
                    .borrow()
                    .get_slot_info(idx as usize)
                    .map(|it| it.exe_path)
                    .unwrap_or_default();
                if exe_path.is_empty() {
                    return;
                }
                if let Some(img_path) = platform::pick_image_file_dialog() {
                    if dock_rig.borrow_mut().set_custom_icon(&exe_path, &img_path) {
                        dock_rig
                            .borrow_mut()
                            .sync_apps(platform::list_native_taskbar_windows());
                        if let Some(d_ui) = dock_weak.upgrade() {
                            Self::apply_frame(&d_ui, &dock_rig.borrow());
                        }
                        if let Some(s_ui) = s_weak.upgrade() {
                            Self::apply_settings_apps(&s_ui, &dock_rig.borrow());
                        }
                    }
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_reset_icon(move |idx| {
                let exe_path = dock_rig
                    .borrow()
                    .get_slot_info(idx as usize)
                    .map(|it| it.exe_path)
                    .unwrap_or_default();
                if !exe_path.is_empty() {
                    dock_rig.borrow_mut().reset_custom_icon(&exe_path);
                    dock_rig
                        .borrow_mut()
                        .sync_apps(platform::list_native_taskbar_windows());
                    if let Some(d_ui) = dock_weak.upgrade() {
                        Self::apply_frame(&d_ui, &dock_rig.borrow());
                    }
                    if let Some(s_ui) = s_weak.upgrade() {
                        Self::apply_settings_apps(&s_ui, &dock_rig.borrow());
                    }
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let s_weak = settings_ui.as_weak();
            settings_ui.on_add_app_to_dock(move || {
                if let Some(exe_path) = platform::pick_exe_file_dialog() {
                    dock_rig.borrow_mut().add_pinned_exe(&exe_path);
                    dock_rig
                        .borrow_mut()
                        .sync_apps(platform::list_native_taskbar_windows());
                    if let Some(d_ui) = dock_weak.upgrade() {
                        Self::apply_frame(&d_ui, &dock_rig.borrow());
                    }
                    if let Some(s_ui) = s_weak.upgrade() {
                        Self::apply_settings_apps(&s_ui, &dock_rig.borrow());
                    }
                }
            });
        }

        // ─── Dock Window callbacks ───
        {
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            dock_ui.on_icon_clicked(move |idx| {
                hide_menu();
                let action = dock_rig.borrow_mut().next_window_to_activate(idx as usize);
                if let Some((hwnd, allow_minimize)) = action {
                    if allow_minimize {
                        platform::toggle_or_focus_window_native(hwnd);
                    } else {
                        platform::focus_window_native(hwnd);
                    }
                    dock_rig
                        .borrow_mut()
                        .sync_apps(platform::list_native_taskbar_windows());
                    if let Some(d_ui) = dock_weak.upgrade() {
                        Self::apply_frame(&d_ui, &dock_rig.borrow());
                    }
                } else {
                    let exe_path = dock_rig
                        .borrow()
                        .get_slot_info(idx as usize)
                        .map(|it| it.exe_path)
                        .unwrap_or_default();
                    if !exe_path.is_empty() {
                        platform::launch_exe_native(&exe_path);
                    }
                }
            });
        }
        {
            let dock_rig = dock_rig.clone();
            let menu_target = menu_target.clone();
            let menu_weak = menu_ui.as_weak();
            dock_ui.on_icon_right_clicked(move |idx, icon_center_x, bar_y| {
                let Some(item) = dock_rig.borrow().get_slot_info(idx as usize) else {
                    return;
                };
                *menu_target.borrow_mut() = Some(item.clone());
                if let Some(m) = menu_weak.upgrade() {
                    m.set_is_dock_bg_menu(false);
                    m.set_app_name(item.app_name.into());
                    m.set_is_running(item.is_running);
                    m.set_is_focused(item.is_focused);
                    m.set_is_pinned(item.is_pinned);
                    m.set_is_topmost(item.is_topmost);
                    m.set_has_exe(!item.exe_path.is_empty());
                }
                let rel_x = icon_center_x - DOCK_MENU_WIDTH * 0.5;
                let rel_y = bar_y - DOCK_MENU_HEIGHT - 10.0;
                platform::set_glass_shape_for(
                    WIN_DOCK_MENU,
                    GlassWindowShape::RoundedRect {
                        x: 4.0,
                        y: 4.0,
                        w: DOCK_MENU_WIDTH - 8.0,
                        h: DOCK_MENU_HEIGHT - 8.0,
                        radius_top: 14.0,
                        radius_bottom: 14.0,
                        opacity: 1.0,
                    },
                );
                platform::set_window_pos_and_visible_for(
                    WIN_DOCK_MENU,
                    WIN_DOCK,
                    rel_x,
                    rel_y,
                    true,
                );
            });
        }
        {
            let menu_weak = menu_ui.as_weak();
            dock_ui.set_power_available(cfg!(windows));
            #[cfg(windows)]
            {
                let hide_menu = hide_dock_menu.clone();
                dock_ui.set_tray_available(true);
                dock_ui.on_open_system_tray(move |x, y| {
                    hide_menu();
                    platform::open_system_tray(x, y);
                });
            }
            dock_ui.on_show_dock_menu(move |click_x, bar_y, power| {
                // Close Devices popup if open so popups never overlap
                platform::set_window_visible_for(WIN_DEVICES, false);

                // Toggle closed if already showing this exact bg/power menu
                if platform::is_window_visible_for(WIN_DOCK_MENU) {
                    if let Some(m) = menu_weak.upgrade() {
                        if m.get_is_dock_bg_menu() && m.get_power_menu() == power {
                            platform::set_window_visible_for(WIN_DOCK_MENU, false);
                            return;
                        }
                    }
                }

                if let Some(m) = menu_weak.upgrade() {
                    m.set_power_menu(power);
                    m.set_is_dock_bg_menu(true);
                }
                let rel_x = click_x - DOCK_MENU_WIDTH * 0.5;
                let rel_y = bar_y - DOCK_MENU_HEIGHT - 6.0;
                let (gx, gy, gw, gh, gr) = if power {
                    (6.0, DOCK_MENU_HEIGHT - 182.0, 220.0, 176.0, 16.0)
                } else {
                    (6.0, DOCK_MENU_HEIGHT - 116.0, 220.0, 110.0, 16.0)
                };
                platform::set_glass_shape_for(
                    WIN_DOCK_MENU,
                    GlassWindowShape::RoundedRect {
                        x: gx,
                        y: gy,
                        w: gw,
                        h: gh,
                        radius_top: gr,
                        radius_bottom: gr,
                        opacity: 1.0,
                    },
                );
                platform::set_window_pos_and_visible_for(
                    WIN_DOCK_MENU,
                    WIN_DOCK,
                    rel_x,
                    rel_y,
                    true,
                );
            });
        }
        {
            let toggle = toggle_spotlight.clone();
            dock_ui.on_toggle_spotlight(move || {
                #[cfg(target_os = "windows")]
                if platform::dismissed_spotlight_on_press() {
                    return;
                }
                toggle();
            });
        }
        {
            let hide_menu = hide_dock_menu.clone();
            let toggle_dev = toggle_devices.clone();
            dock_ui.on_toggle_devices(move |x, y| {
                hide_menu();
                toggle_dev(x, y, 0);
            });
        }

        #[cfg(windows)]
        {
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_request_power_action(move |action| {
                hide_menu();
                match action {
                    0 => platform::lock_workstation_native(),
                    1 => platform::sleep_pc_native(),
                    2 => platform::confirm_power_action(true),
                    3 => platform::confirm_power_action(false),
                    _ => {}
                }
            });
        }

        // ─── Dock Context Menu callbacks ───
        {
            let open_cfg = open_settings_at_tab.clone();
            menu_ui.on_action_open_settings(move || open_cfg(2));
        }
        {
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_open_task_manager(move || {
                hide_menu();
                launch_task_manager();
            });
        }
        {
            let menu_target = menu_target.clone();
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_focus_toggle(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    if item.hwnd != 0 {
                        platform::toggle_or_focus_window_native(item.hwnd);
                    }
                }
                Self::resync_dock(&dock_rig, &dock_weak);
            });
        }
        {
            let menu_target = menu_target.clone();
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_toggle_topmost(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    if item.hwnd != 0 {
                        let _ = platform::toggle_window_topmost_native(item.hwnd);
                    }
                }
                Self::resync_dock(&dock_rig, &dock_weak);
            });
        }
        {
            let menu_target = menu_target.clone();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_new_window(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    platform::launch_exe_native(&item.exe_path);
                }
            });
        }
        {
            let menu_target = menu_target.clone();
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_toggle_pin(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    dock_rig
                        .borrow_mut()
                        .toggle_pin_app(&item.exe_path, &item.app_name, item.icon);
                    Self::resync_dock(&dock_rig, &dock_weak);
                }
            });
        }
        {
            let menu_target = menu_target.clone();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_open_location(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    platform::open_file_location_native(&item.exe_path);
                }
            });
        }
        {
            let menu_target = menu_target.clone();
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_close_window(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    if item.hwnd != 0 {
                        platform::close_window_native(item.hwnd);
                    }
                }
                Self::resync_dock(&dock_rig, &dock_weak);
            });
        }
        {
            let menu_target = menu_target.clone();
            let dock_rig = dock_rig.clone();
            let dock_weak = dock_ui.as_weak();
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_action_end_task(move || {
                hide_menu();
                if let Some(item) = menu_target.borrow().clone() {
                    if item.hwnd != 0 {
                        platform::end_task_native(item.hwnd);
                    }
                }
                Self::resync_dock(&dock_rig, &dock_weak);
            });
        }
        {
            let hide_menu = hide_dock_menu.clone();
            menu_ui.on_close_menu(move || hide_menu());
        }

        Self {
            #[cfg(windows)]
            tray: super::status::TrayMonitor::start(),
            rig: dock_rig,
            was_active: RefCell::new(true),
            last_clock_key: Cell::new((u32::MAX, u32::MAX, u32::MAX)),
        }
    }

    pub fn is_animating(&self) -> bool {
        *self.was_active.borrow() || self.rig.borrow().is_active()
    }

    fn resync_dock(dock_rig: &RefCell<DockSpringRig>, dock_weak: &slint::Weak<DockWindow>) {
        dock_rig
            .borrow_mut()
            .sync_apps(platform::list_native_taskbar_windows());
        if let Some(d_ui) = dock_weak.upgrade() {
            Self::apply_frame(&d_ui, &dock_rig.borrow());
        }
    }

    pub fn apply_frame(dock_ui: &DockWindow, dock_rig: &DockSpringRig) {
        let f = dock_rig.frame();
        dock_ui.set_style_kind(f.style_kind);
        dock_ui.set_bar_x(f.bar_x);
        dock_ui.set_bar_y(f.bar_y);
        dock_ui.set_bar_w(f.bar_w);
        dock_ui.set_bar_h(f.bar_h);
        dock_ui.set_radius_top(f.radius_top);
        dock_ui.set_radius_bottom(f.radius_bottom);
        dock_ui.set_chamfer(f.chamfer);
        dock_ui.set_tray_x(f.tray_x);
        dock_ui.set_tray_width(f.tray_width);
        dock_ui.set_show_tray(dock_rig.show_tray);
        dock_ui.set_show_clock(dock_rig.show_clock);
        dock_ui.set_show_power(dock_rig.show_power);
        dock_ui.set_tooltip_visible(f.tooltip_visible);
        dock_ui.set_tooltip_text(f.tooltip_text.into());
        dock_ui.set_tooltip_x(f.tooltip_x);
        dock_ui.set_tooltip_y(f.tooltip_y);

        let dock_glass_shape = if dock_ui.get_auto_hidden() {
            GlassWindowShape::None
        } else if f.style_kind == 2 {
            GlassWindowShape::ChamferRect {
                x: f.bar_x,
                y: f.bar_y,
                w: f.bar_w,
                h: f.bar_h,
                chamfer: f.chamfer,
                opacity: 1.0,
            }
        } else {
            GlassWindowShape::RoundedRect {
                x: f.bar_x,
                y: f.bar_y,
                w: f.bar_w,
                h: f.bar_h,
                radius_top: f.radius_top,
                radius_bottom: f.radius_bottom,
                opacity: 1.0,
            }
        };
        platform::set_glass_shape_for(WIN_DOCK, dock_glass_shape);

        let models: Vec<DockIconModel> = f
            .items
            .into_iter()
            .map(|it| DockIconModel {
                idx: it.index as i32,
                app_name: it.app_name.into(),
                icon: it.icon,
                has_icon: it.has_icon,
                is_running: it.is_running,
                is_pinned: it.is_pinned,
                is_focused: it.is_focused,
                is_minimized: it.is_minimized,
                window_count: it.window_count as i32,
                active_win_idx: it.active_win_idx,
                x: it.x,
                y: it.y,
                size: it.size,
            })
            .collect();

        // Update persistent VecModel in-place so Slint doesn't teardown/rebuild repeater trees at 120Hz
        let cur_items = dock_ui.get_items();
        if let Some(vec_model) = cur_items.as_any().downcast_ref::<VecModel<DockIconModel>>() {
            let cur_len = vec_model.row_count();
            let new_len = models.len();
            let common = cur_len.min(new_len);
            for (i, item) in models.iter().take(common).enumerate() {
                if vec_model.row_data(i).as_ref() != Some(item) {
                    vec_model.set_row_data(i, item.clone());
                }
            }
            if new_len > cur_len {
                for item in &models[cur_len..] {
                    vec_model.push(item.clone());
                }
            } else if cur_len > new_len {
                for i in (new_len..cur_len).rev() {
                    vec_model.remove(i);
                }
            }
        } else {
            dock_ui.set_items(ModelRc::new(VecModel::from(models)));
        }
    }

    pub fn apply_settings_apps(settings_ui: &SettingsWindow, dock_rig: &DockSpringRig) {
        let f = dock_rig.frame();
        let rows: Vec<SettingsAppRow> = f
            .items
            .into_iter()
            .map(|it| SettingsAppRow {
                idx: it.index as i32,
                app_name: it.app_name.into(),
                exe_path: it.exe_path.into(),
                icon: it.icon,
                has_icon: it.has_icon,
                has_custom_icon: it.has_custom_icon,
                is_pinned: it.is_pinned,
            })
            .collect();
        settings_ui.set_apps(ModelRc::new(VecModel::from(rows)));
    }

    pub fn sync_visibility(
        &self,
        mode: i32,
        fg: Option<&platform::ForegroundAppInfo>,
        game_lock: bool,
    ) {
        let mut d = self.rig.borrow_mut();
        let next = DockVisibility::for_window(
            mode,
            fg.is_some_and(|app| app.is_maximized),
            fg.is_some_and(|app| app.is_fullscreen || app.is_d3d_fullscreen),
            game_lock,
        );
        d.visibility = next;
        #[cfg(windows)]
        {
            let locked = d.visible && next == DockVisibility::WinOnly;
            platform::set_dock_win_only_lock(locked);
            if !locked {
                d.reveal.dismiss_win_reveal();
                platform::set_dock_win_revealed(false);
            }
        }
    }

    pub fn toggle_win_reveal(&self) {
        let mut d = self.rig.borrow_mut();
        if !d.visible || d.visibility != DockVisibility::WinOnly {
            return;
        }
        let revealed = d.reveal.toggle_win_reveal();
        #[cfg(windows)]
        {
            platform::set_dock_win_revealed(revealed);
            if !revealed && platform::is_window_visible_for(WIN_DOCK_MENU) {
                platform::set_window_visible_for(WIN_DOCK_MENU, false);
            }
            platform::set_window_visible_for(WIN_DOCK, revealed);
        }
    }

    pub fn dismiss_win_reveal(&self) {
        let mut d = self.rig.borrow_mut();
        if !d.reveal.is_win_revealed() {
            return;
        }
        d.reveal.dismiss_win_reveal();
        #[cfg(windows)]
        {
            platform::set_dock_win_revealed(false);
            if platform::is_window_visible_for(WIN_DOCK_MENU) {
                platform::set_window_visible_for(WIN_DOCK_MENU, false);
            }
            if d.visibility == DockVisibility::WinOnly {
                platform::set_window_visible_for(WIN_DOCK, false);
            }
        }
    }

    pub fn tick_physics(&self, dock_ui: &DockWindow, dt: f32) {
        let mut d = self.rig.borrow_mut();
        #[cfg(windows)]
        {
            let mode = if d.visible { d.visibility } else { DockVisibility::Hidden };
            let shown = platform::is_window_visible_for(WIN_DOCK);
            let is_handle = dock_ui.get_auto_hidden();
            let menu = platform::is_window_visible_for(WIN_DOCK_MENU)
                || platform::is_window_visible_for(WIN_DEVICES);
            let auto = mode == DockVisibility::AutoHide;
            let edge = auto && platform::cursor_at_bottom_edge();
            let over = auto && shown && !is_handle && platform::get_cursor_logical_pos_for(WIN_DOCK)
                .is_some_and(|(x, y)| x >= dock_ui.get_bar_x() - 12.0
                    && x <= dock_ui.get_bar_x() + dock_ui.get_bar_w() + 12.0
                    && y >= dock_ui.get_bar_y() - 30.0);
            let next = d.reveal.update(mode, edge, over, menu, std::time::Instant::now());
            platform::set_dock_win_only_lock(mode == DockVisibility::WinOnly);
            platform::set_dock_win_revealed(mode == DockVisibility::WinOnly && d.reveal.is_win_revealed());

            // In AutoHide mode when collapsed, show the slim 140×6 click-through bottom handle (scr_8i hid_93).
            // In WinOnly (game lock) or Hidden mode, hide the Dock window completely.
            let want_handle = auto && !next;
            let want_visible = next || want_handle;

            if !next && menu {
                platform::set_window_visible_for(WIN_DOCK_MENU, false);
                platform::set_window_visible_for(WIN_DEVICES, false);
            }
            if is_handle != want_handle {
                dock_ui.set_auto_hidden(want_handle);
                platform::set_window_click_through_for(WIN_DOCK, want_handle);
                if want_handle {
                    platform::set_glass_shape_for(WIN_DOCK, GlassWindowShape::None);
                } else {
                    Self::apply_frame(dock_ui, &d);
                }
            }
            if shown != want_visible {
                platform::set_window_visible_for(WIN_DOCK, want_visible);
            }
        }
        if d.visible && !dock_ui.get_auto_hidden() {
            let cursor = platform::get_cursor_logical_pos_for(WIN_DOCK);
            d.update_cursor(cursor);
            let active = d.is_active();
            if active || *self.was_active.borrow() {
                d.step(dt);
                *self.was_active.borrow_mut() = d.is_active();
                Self::apply_frame(dock_ui, &d);
            }
        }
    }

    /// Fast 350ms dirty-checked app sync: immediately triggers Dock spring resize/update
    /// when any window opens, closes, or switches focus without waiting for mouse hover.
    pub fn sync_apps_live(&self, dock_ui: &DockWindow) {
        #[cfg(windows)]
        self.tray.sync(dock_ui);
        let mut d = self.rig.borrow_mut();
        if d.visible {
            let changed = d.sync_apps(platform::list_native_taskbar_windows());
            if changed {
                *self.was_active.borrow_mut() = true;
                Self::apply_frame(dock_ui, &d);
            }
        }
    }

    pub fn sync_clock(&self, dock_ui: &DockWindow, island: &DyiLabWindow) {
        let now = chrono::Local::now();
        let key = (now.hour(), now.minute(), now.day());
        if key == self.last_clock_key.get() {
            return;
        }
        self.last_clock_key.set(key);
        let time = slint::SharedString::from(now.format("%I:%M %p").to_string());
        dock_ui.set_clock_text(time.clone());
        island.set_clock_text(time);
        dock_ui.set_date_text(now.format("%d/%m/%Y").to_string().into());
    }
}
