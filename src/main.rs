#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
mod features;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Timer, TimerMode};

use core::config::{load_dyi_config, save_dyi_config};
use core::platform::{self, GlassConfig, GlassWindowShape, WindowAnchor};
use core::shapes::{DyiShape, DyiSpringRig, WINDOW_HEIGHT, WINDOW_WIDTH};
use core::spring::{Spring, SpringParams};

use features::android::bridge::AndroidBridge;
use features::app_rules::bridge::AppRulesBridge;
use features::autoclick::bridge::AutoclickBridge;
use features::devices::bridge::DevicesBridge;
use features::devices::module::{DEVICES_POPUP_HEIGHT, DEVICES_POPUP_WIDTH};
use features::dock::bridge::DockBridge;
use features::dock::module::{
    DOCK_MENU_HEIGHT, DOCK_MENU_WIDTH, DOCK_WINDOW_HEIGHT, DOCK_WINDOW_WIDTH,
};
use features::ffmpeg::bridge::FfmpegBridge;
use features::lan::bridge::LanBridge;
use features::media::bridge::MediaBridge;
use features::ocr::bridge::OcrBridge;
use features::shazam::bridge::ShazamBridge;
use features::spotlight::bridge::SpotlightBridge;
use features::spotlight::module::spotlight::{SPOTLIGHT_HEIGHT, SPOTLIGHT_WIDTH};
use features::sysmon::bridge::SysmonBridge;
use features::telegram::bridge::TelegramBridge;
use features::telegram::module::{TG_CLOUD_HEIGHT, TG_CLOUD_WIDTH};
use features::torrent::bridge::TorrentBridge;

slint::include_modules!();

pub const WIN_DYI: usize = 0;
pub const WIN_DOCK: usize = 1;
pub const WIN_DOCK_MENU: usize = 2;
pub const WIN_SPOTLIGHT: usize = 3;
pub const WIN_SETTINGS: usize = 4;
pub const WIN_TORRENT: usize = 5;
pub const WIN_TG_CLOUD: usize = 6;
pub const WIN_DEVICES: usize = 7;

pub fn sync_dyi_glass_shape(ui: &DyiLabWindow, rig: &DyiSpringRig) {
    let f = rig.frame();
    let opacity = if ui.get_is_dimmed() {
        ui.get_dim_opacity().clamp(0.20, 0.95)
    } else {
        1.0
    };
    platform::set_glass_shape_for(
        WIN_DYI,
        GlassWindowShape::DyiIsland {
            body_kind: f.body_kind,
            main_x: f.main_x,
            main_y: f.main_y,
            main_w: f.main_w,
            main_h: f.main_h,
            radius_top: f.radius_top,
            radius_bottom: f.radius_bottom,
            ear_size: f.ear_size,
            chamfer: f.chamfer,
            trap_slant: f.trap_slant,
            split_left: f.split_left,
            sat_l_x: f.sat_l_x,
            sat_l_y: f.sat_l_y,
            sat_l_w: f.sat_l_w,
            sat_l_h: f.sat_l_h,
            bridge_l_x: f.bridge_l_x,
            bridge_l_y: f.bridge_l_y,
            bridge_l_w: f.bridge_l_w,
            bridge_l_h: f.bridge_l_h,
            bridge_l_opacity: f.bridge_l_opacity,
            split_right: f.split_right,
            sat_r_x: f.sat_r_x,
            sat_r_y: f.sat_r_y,
            sat_r_w: f.sat_r_w,
            sat_r_h: f.sat_r_h,
            bridge_r_x: f.bridge_r_x,
            bridge_r_y: f.bridge_r_y,
            bridge_r_w: f.bridge_r_w,
            bridge_r_h: f.bridge_r_h,
            bridge_r_opacity: f.bridge_r_opacity,
            opacity,
        },
    );
}

fn apply_frame_to_ui(ui: &DyiLabWindow, rig: &DyiSpringRig) {
    let f = rig.frame();
    ui.set_body_kind(f.body_kind);
    ui.set_main_x(f.main_x);
    ui.set_main_y(f.main_y);
    ui.set_main_w(f.main_w);
    ui.set_main_h(f.main_h);
    ui.set_radius_top(f.radius_top);
    ui.set_radius_bottom(f.radius_bottom);
    ui.set_ear_size(f.ear_size);
    ui.set_chamfer(f.chamfer);
    ui.set_trap_slant(f.trap_slant);

    ui.set_split_left(f.split_left);
    ui.set_sat_l_x(f.sat_l_x);
    ui.set_sat_l_y(f.sat_l_y);
    ui.set_sat_l_w(f.sat_l_w);
    ui.set_sat_l_h(f.sat_l_h);
    ui.set_bridge_l_x(f.bridge_l_x);
    ui.set_bridge_l_y(f.bridge_l_y);
    ui.set_bridge_l_w(f.bridge_l_w);
    ui.set_bridge_l_h(f.bridge_l_h);
    ui.set_bridge_l_opacity(f.bridge_l_opacity);

    ui.set_split_right(f.split_right);
    ui.set_sat_r_x(f.sat_r_x);
    ui.set_sat_r_y(f.sat_r_y);
    ui.set_sat_r_w(f.sat_r_w);
    ui.set_sat_r_h(f.sat_r_h);
    ui.set_bridge_r_x(f.bridge_r_x);
    ui.set_bridge_r_y(f.bridge_r_y);
    ui.set_bridge_r_w(f.bridge_r_w);
    ui.set_bridge_r_h(f.bridge_r_h);
    ui.set_bridge_r_opacity(f.bridge_r_opacity);

    sync_dyi_glass_shape(ui, rig);
}

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    if platform::run_taskbar_guard_if_requested() {
        return Ok(());
    }

    // Single-instance fast path: if launched from a browser `magnet:` link or Explorer
    // `.torrent` double-click while DYI is already running, forward over localhost IPC and exit.
    let initial_torrent_payload =
        match features::torrent::module::ipc::check_cli_or_forward_to_running() {
            features::torrent::module::ipc::CliAction::ForwardedAndExit => return Ok(()),
            features::torrent::module::ipc::CliAction::StartWith(payload) => payload,
        };

    platform::init_platform()?;

    // 1. Create the 6 layered windows
    platform::set_next_window_spec(WINDOW_WIDTH, WINDOW_HEIGHT, WindowAnchor::TopCenter);
    let ui = DyiLabWindow::new()?;

    platform::set_next_window_spec(DOCK_WINDOW_WIDTH, DOCK_WINDOW_HEIGHT, WindowAnchor::BottomCenter);
    let dock_ui = DockWindow::new()?;

    platform::set_next_window_spec(DOCK_MENU_WIDTH, DOCK_MENU_HEIGHT, WindowAnchor::TopOffset(0));
    let menu_ui = DockMenuWindow::new()?;

    platform::set_next_window_spec(SPOTLIGHT_WIDTH, SPOTLIGHT_HEIGHT, WindowAnchor::TopOffset(148));
    let spot_ui = SpotlightWindow::new()?;

    platform::set_next_window_spec(640.0, 460.0, WindowAnchor::TopOffset(148));
    let settings_ui = SettingsWindow::new()?;

    platform::set_next_window_spec(680.0, 470.0, WindowAnchor::TopOffset(118));
    let torrent_ui = TorrentManagerWindow::new()?;

    platform::set_next_window_spec(TG_CLOUD_WIDTH, TG_CLOUD_HEIGHT, WindowAnchor::TopOffset(118));
    let tg_ui = TelegramCloudWindow::new()?;

    platform::set_next_window_spec(DEVICES_POPUP_WIDTH, DEVICES_POPUP_HEIGHT, WindowAnchor::TopOffset(0));
    let dev_ui = DevicesPopupWindow::new()?;

    // Register static optical Liquid Glass SDF shapes for popup windows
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
    platform::set_glass_shape_for(
        WIN_SPOTLIGHT,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: 6.0,
            w: SPOTLIGHT_WIDTH - 12.0,
            h: SPOTLIGHT_HEIGHT - 12.0,
            radius_top: 20.0,
            radius_bottom: 20.0,
            opacity: 1.0,
        },
    );
    platform::set_glass_shape_for(
        WIN_SETTINGS,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: 6.0,
            w: 628.0,
            h: 448.0,
            radius_top: 18.0,
            radius_bottom: 18.0,
            opacity: 1.0,
        },
    );
    platform::set_glass_shape_for(
        WIN_TORRENT,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: 6.0,
            w: 668.0,
            h: 458.0,
            radius_top: 18.0,
            radius_bottom: 18.0,
            opacity: 1.0,
        },
    );
    platform::set_glass_shape_for(
        WIN_TG_CLOUD,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: 6.0,
            w: TG_CLOUD_WIDTH - 12.0,
            h: TG_CLOUD_HEIGHT - 12.0,
            radius_top: 18.0,
            radius_bottom: 18.0,
            opacity: 1.0,
        },
    );
    platform::set_glass_shape_for(
        WIN_DEVICES,
        GlassWindowShape::RoundedRect {
            x: 6.0,
            y: 6.0,
            w: DEVICES_POPUP_WIDTH - 12.0,
            h: DEVICES_POPUP_HEIGHT - 12.0,
            radius_top: 18.0,
            radius_bottom: 18.0,
            opacity: 1.0,
        },
    );

    // 2. Load persisted DYI shell config & initialize spring rig
    let loaded_cfg = load_dyi_config();
    let dyi_config = Rc::new(RefCell::new(loaded_cfg.clone()));

    let mut initial_rig = DyiSpringRig::new(DyiShape::from_index(loaded_cfg.shape));
    initial_rig.params = SpringParams {
        stiffness: loaded_cfg.stiffness,
        damping: loaded_cfg.damping,
        mass: loaded_cfg.mass,
    };
    initial_rig.time_scale = loaded_cfg.time_scale;
    let rig = Rc::new(RefCell::new(initial_rig));

    settings_ui.set_active_shape(loaded_cfg.shape);
    settings_ui.set_active_preset(loaded_cfg.preset);
    settings_ui.set_stiffness(loaded_cfg.stiffness);
    settings_ui.set_damping(loaded_cfg.damping);
    settings_ui.set_mass(loaded_cfg.mass);
    settings_ui.set_time_scale(loaded_cfg.time_scale);
    settings_ui.set_dock_style(loaded_cfg.dock_style);
    settings_ui.set_ram_text(format!("{:.1} MB", platform::get_process_memory_mb()).into());

    // Apply persisted visual theme (Obsidian Dark / Liquid Glass) across all 6 windows
    let apply_theme_all: Rc<dyn Fn(&core::config::DyiConfig)> = {
        let u_w = ui.as_weak();
        let d_w = dock_ui.as_weak();
        let m_w = menu_ui.as_weak();
        let sp_w = spot_ui.as_weak();
        let st_w = settings_ui.as_weak();
        let t_w = torrent_ui.as_weak();
        let tg_w = tg_ui.as_weak();
        let dv_w = dev_ui.as_weak();
        Rc::new(move |c: &core::config::DyiConfig| {
            if let Some(w) = u_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            if let Some(w) = d_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            if let Some(w) = m_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            if let Some(w) = sp_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            if let Some(w) = st_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
                w.set_active_theme(c.theme);
                w.set_glass_style(c.glass_style);
                w.set_glass_blur(c.glass_blur);
                w.set_glass_refraction(c.glass_refraction);
                w.set_glass_frost(c.glass_frost);
                w.set_glass_specular(c.glass_specular);
            }
            if let Some(w) = t_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            if let Some(w) = tg_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            if let Some(w) = dv_w.upgrade() {
                let th = w.global::<Theme>();
                th.set_mode(c.theme);
                th.set_glass_style(c.glass_style);
            }
            platform::set_liquid_glass_config(c.to_glass_config());
            if let Some(w) = st_w.upgrade() {
                w.set_live_glass_active(platform::is_live_glass_capture_active());
            }
        })
    };
    apply_theme_all(&loaded_cfg);
    apply_frame_to_ui(&ui, &rig.borrow());

    // Apply persisted DYI horizontal top-edge offset
    let initial_offset_x = if loaded_cfg.dyi_offset_x.abs() > 0.5 {
        platform::set_window_top_offset_x_for(WIN_DYI, loaded_cfg.dyi_offset_x)
    } else {
        0.0
    };
    let pos_x_spring = Rc::new(RefCell::new(Spring::new(initial_offset_x)));
    let pos_animating = Rc::new(RefCell::new(false));
    let drag_pressed = Rc::new(RefCell::new(false));
    let drag_active = Rc::new(RefCell::new(false));
    let drag_start_cursor_x = Rc::new(RefCell::new(0.0_f32));
    let drag_start_offset_x = Rc::new(RefCell::new(initial_offset_x));
    let suppress_next_click = Rc::new(RefCell::new(false));
    ui.set_is_offset(initial_offset_x.abs() > 1.0);
    settings_ui.set_is_offset(initial_offset_x.abs() > 1.0);

    // 3. Mount independent feature bridges (UI <-> pure Rust modules)
    let hide_dock_menu: Rc<dyn Fn()> = Rc::new(|| {
        platform::set_window_pos_and_visible_for(WIN_DOCK_MENU, WIN_DOCK, 0.0, 0.0, false);
    });

    let (spotlight, toggle_spotlight) = SpotlightBridge::init(&spot_ui, hide_dock_menu.clone());
    let spotlight = Rc::new(spotlight);
    let sysmon = Rc::new(SysmonBridge::init(&ui));
    let media = Rc::new(MediaBridge::init(&ui));
    let autoclick = Rc::new(AutoclickBridge::init(&ui));
    let ocr = Rc::new(OcrBridge::init(&ui, dyi_config.clone()));
    let lan = Rc::new(LanBridge::init(&ui));
    let android = Rc::new(AndroidBridge::init(&ui));
    let ffmpeg = Rc::new(FfmpegBridge::init(&ui));
    let shazam = ShazamBridge::init(&ui);
    let torrent = Rc::new(TorrentBridge::init(
        &ui,
        &torrent_ui,
        initial_torrent_payload,
    ));
    let telegram = Rc::new(TelegramBridge::init(&ui, &tg_ui));
    let (devices, toggle_devices) = DevicesBridge::init(&dev_ui);
    let devices = Rc::new(devices);

    // Unified Drag & Drop dispatcher: .torrent -> Torrent Manager, other files -> Telegram CloudStore
    {
        let tg = telegram.clone();
        let ui_weak = ui.as_weak();
        let tor_ctrl = torrent.clone();
        let _ = &tor_ctrl;
        platform::set_drop_files_callback(Box::new(move |paths| {
            let mut torrent_paths = Vec::new();
            let mut cloud_paths = Vec::new();
            for p in paths {
                if p.to_ascii_lowercase().ends_with(".torrent") {
                    torrent_paths.push(p);
                } else {
                    cloud_paths.push(p);
                }
            }
            if !torrent_paths.is_empty() {
                if let Some(u) = ui_weak.upgrade() {
                    u.set_active_tab(8);
                }
                tor_ctrl.inspect_dropped(torrent_paths[0].clone());
                platform::set_window_visible_for(WIN_TORRENT, true);
            } else if !cloud_paths.is_empty() {
                if let Some(u) = ui_weak.upgrade() {
                    u.set_active_tab(9);
                }
                if tg.is_configured() {
                    tg.upload_paths(cloud_paths);
                } else {
                    platform::set_window_visible_for(WIN_TG_CLOUD, true);
                }
            }
        }));
    }

    // Global Win+Shift+S (Region Screenshot -> Clipboard) and Win+Shift+R (Region Record toggle)
    platform::set_screenshot_hotkey_callback(Box::new(|| {
        std::thread::Builder::new()
            .name("dyi-screenshot".into())
            .spawn(|| {
                if let Some((x, y, w, h)) = platform::select_screen_region_native() {
                    match platform::capture_region_to_clipboard_native(x, y, w, h) {
                        Ok((cw, ch)) => {
                            println!("[GlassIsland Screenshot] Copied {}x{} region to clipboard", cw, ch);
                        }
                        Err(e) => {
                            println!("[GlassIsland Screenshot] Error: {}", e);
                        }
                    }
                }
            })
            .ok();
    }));
    {
        let ff = ffmpeg.clone();
        let ui_weak = ui.as_weak();
        platform::set_record_region_hotkey_callback(Box::new(move || {
            if let Some(u) = ui_weak.upgrade() {
                u.set_active_tab(6); // Switch DYI to Rec tab so live timer is visible
            }
            ff.toggle_region_record();
        }));
    }
    let app_rules = Rc::new(AppRulesBridge::init(&ui, &settings_ui));
    let dyi_is_dimmed = app_rules.is_dimmed_flag();

    let dock_rig_holder: Rc<RefCell<Option<Rc<RefCell<features::dock::module::DockSpringRig>>>>> =
        Rc::new(RefCell::new(None));
    let open_settings_at_tab: Rc<dyn Fn(i32)> = {
        let holder = dock_rig_holder.clone();
        let s_weak = settings_ui.as_weak();
        let hide_menu = hide_dock_menu.clone();
        Rc::new(move |tab: i32| {
            hide_menu();
            #[cfg(target_os = "windows")]
            if platform::dismissed_settings_on_press() {
                return;
            }
            if let Some(ref d_rig) = *holder.borrow() {
                d_rig
                    .borrow_mut()
                    .sync_apps(platform::list_native_taskbar_windows());
                if let Some(s) = s_weak.upgrade() {
                    s.set_active_tab(tab);
                    s.set_live_glass_active(platform::is_live_glass_capture_active());
                    DockBridge::apply_settings_apps(&s, &d_rig.borrow());
                }
            }
            platform::set_window_visible_for(WIN_SETTINGS, true);
        })
    };

    let dock = Rc::new(DockBridge::init(
        &dock_ui,
        &menu_ui,
        &settings_ui,
        dyi_config.clone(),
        hide_dock_menu.clone(),
        open_settings_at_tab.clone(),
        toggle_spotlight,
        toggle_devices,
    ));
    *dock_rig_holder.borrow_mut() = Some(dock.rig.clone());
    #[cfg(windows)]
    {
        let dock_t = dock.clone();
        platform::set_dock_win_toggle_callback(Box::new(move || dock_t.toggle_win_reveal()));
        let dock_d = dock.clone();
        platform::set_dock_win_dismiss_callback(Box::new(move || dock_d.dismiss_win_reveal()));
    }
    dock.sync_apps_live(&dock_ui);
    dock.sync_clock(&dock_ui, &ui);

    // 4. Wire DYI shell & Settings shell callbacks
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        let s_weak = settings_ui.as_weak();
        let set_shape_fn = Rc::new(move |idx: i32| {
            let shape = DyiShape::from_index(idx);
            rig.borrow_mut().set_shape(shape);
            {
                let mut c = cfg.borrow_mut();
                c.shape = shape.index();
                save_dyi_config(&c);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_active_shape(shape.index());
            }
        });
        let f1 = set_shape_fn.clone();
        ui.on_select_shape(move |idx| f1(idx));
        settings_ui.on_select_shape(move |idx| set_shape_fn(idx));
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_select_tab(move |tab| {
            if let Some(u) = ui_weak.upgrade() {
                u.set_active_tab(tab);
            }
        });
    }
    {
        let rig = rig.clone();
        let dimmed = dyi_is_dimmed.clone();
        let suppress = suppress_next_click.clone();
        let ui_weak = ui.as_weak();
        let s_weak = settings_ui.as_weak();
        ui.on_dyi_clicked(move || {
            if *suppress.borrow() {
                *suppress.borrow_mut() = false;
                return;
            }
            if *dimmed.borrow() {
                return;
            }
            let pinned = rig.borrow_mut().toggle_pin();
            if let Some(u) = ui_weak.upgrade() {
                u.set_is_pinned(pinned);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_is_pinned(pinned);
            }
        });
    }
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        let dimmed = dyi_is_dimmed.clone();
        let pos_spring = pos_x_spring.clone();
        let pos_anim = pos_animating.clone();
        let d_pressed = drag_pressed.clone();
        let d_active = drag_active.clone();
        let d_start_cx = drag_start_cursor_x.clone();
        let d_start_ox = drag_start_offset_x.clone();
        let suppress = suppress_next_click.clone();
        ui.on_dyi_press_changed(move |pressed| {
            if *dimmed.borrow() {
                return;
            }
            rig.borrow_mut().set_pressed(pressed);
            if pressed {
                *d_pressed.borrow_mut() = true;
                *d_active.borrow_mut() = false;
                *pos_anim.borrow_mut() = false;
                *d_start_cx.borrow_mut() = platform::get_cursor_screen_x().unwrap_or(0.0);
                *d_start_ox.borrow_mut() = pos_spring.borrow().value;
            } else {
                let was_dragging = *d_active.borrow();
                *d_pressed.borrow_mut() = false;
                *d_active.borrow_mut() = false;
                if was_dragging {
                    *suppress.borrow_mut() = true;
                    let final_ox = pos_spring.borrow().value;
                    let mut c = cfg.borrow_mut();
                    c.dyi_offset_x = final_ox;
                    save_dyi_config(&c);
                }
            }
        });
    }
    {
        let cfg = dyi_config.clone();
        let pos_spring = pos_x_spring.clone();
        let pos_anim = pos_animating.clone();
        let ui_weak = ui.as_weak();
        let s_weak = settings_ui.as_weak();
        let reset_pos_fn = Rc::new(move || {
            pos_spring.borrow_mut().set_target(0.0);
            *pos_anim.borrow_mut() = true;
            {
                let mut c = cfg.borrow_mut();
                c.dyi_offset_x = 0.0;
                save_dyi_config(&c);
            }
            if let Some(u) = ui_weak.upgrade() {
                u.set_is_offset(false);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_is_offset(false);
            }
        });
        let r1 = reset_pos_fn.clone();
        ui.on_reset_position(move || r1());
        settings_ui.on_reset_position(move || reset_pos_fn());
    }
    {
        let rig = rig.clone();
        let ui_weak = ui.as_weak();
        let s_weak = settings_ui.as_weak();
        ui.on_unpin_collapse(move || {
            rig.borrow_mut().unpin_and_collapse();
            if let Some(u) = ui_weak.upgrade() {
                u.set_is_pinned(false);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_is_pinned(false);
            }
        });
    }
    {
        let open_cfg = open_settings_at_tab.clone();
        ui.on_open_settings(move || open_cfg(0));
    }
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        let s_weak = settings_ui.as_weak();
        settings_ui.on_select_preset(move |idx| {
            let p = SpringParams::from_preset_index(idx);
            rig.borrow_mut().params = p;
            {
                let mut c = cfg.borrow_mut();
                c.preset = idx;
                c.stiffness = p.stiffness;
                c.damping = p.damping;
                c.mass = p.mass;
                save_dyi_config(&c);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_active_preset(idx);
                s.set_stiffness(p.stiffness);
                s.set_damping(p.damping);
                s.set_mass(p.mass);
            }
        });
    }
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        let s_weak = settings_ui.as_weak();
        settings_ui.on_update_stiffness(move |v| {
            rig.borrow_mut().params.stiffness = v;
            {
                let mut c = cfg.borrow_mut();
                c.preset = -1;
                c.stiffness = v;
                save_dyi_config(&c);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_active_preset(-1);
            }
        });
    }
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        let s_weak = settings_ui.as_weak();
        settings_ui.on_update_damping(move |v| {
            rig.borrow_mut().params.damping = v;
            {
                let mut c = cfg.borrow_mut();
                c.preset = -1;
                c.damping = v;
                save_dyi_config(&c);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_active_preset(-1);
            }
        });
    }
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        let s_weak = settings_ui.as_weak();
        settings_ui.on_update_mass(move |v| {
            rig.borrow_mut().params.mass = v;
            {
                let mut c = cfg.borrow_mut();
                c.preset = -1;
                c.mass = v;
                save_dyi_config(&c);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_active_preset(-1);
            }
        });
    }
    {
        let rig = rig.clone();
        let cfg = dyi_config.clone();
        settings_ui.on_update_time_scale(move |v| {
            rig.borrow_mut().time_scale = v;
            let mut c = cfg.borrow_mut();
            c.time_scale = v;
            save_dyi_config(&c);
        });
    }
    {
        let rig = rig.clone();
        let ui_weak = ui.as_weak();
        let s_weak = settings_ui.as_weak();
        settings_ui.on_toggle_pin(move || {
            let pinned = rig.borrow_mut().toggle_pin();
            if let Some(u) = ui_weak.upgrade() {
                u.set_is_pinned(pinned);
            }
            if let Some(s) = s_weak.upgrade() {
                s.set_is_pinned(pinned);
            }
        });
    }
    // 4b. Wire Appearance / Liquid Glass theme callbacks
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_select_theme(move |idx| {
            let mut c = cfg.borrow_mut();
            c.theme = idx.clamp(0, 1);
            save_dyi_config(&c);
            apply(&c);
        });
    }
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_select_glass_style(move |idx| {
            let mut c = cfg.borrow_mut();
            c.theme = 1;
            c.glass_style = idx.clamp(0, 2);
            save_dyi_config(&c);
            apply(&c);
        });
    }
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_update_glass_blur(move |v| {
            let mut c = cfg.borrow_mut();
            c.glass_blur = v.clamp(4.0, 24.0);
            save_dyi_config(&c);
            apply(&c);
        });
    }
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_update_glass_refraction(move |v| {
            let mut c = cfg.borrow_mut();
            c.glass_refraction = v.clamp(0.0, 1.0);
            save_dyi_config(&c);
            apply(&c);
        });
    }
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_update_glass_frost(move |v| {
            let mut c = cfg.borrow_mut();
            c.glass_frost = v.clamp(0.0, 1.0);
            save_dyi_config(&c);
            apply(&c);
        });
    }
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_update_glass_specular(move |v| {
            let mut c = cfg.borrow_mut();
            c.glass_specular = v.clamp(0.0, 1.0);
            save_dyi_config(&c);
            apply(&c);
        });
    }
    {
        let cfg = dyi_config.clone();
        let apply = apply_theme_all.clone();
        settings_ui.on_reset_glass(move || {
            let g = GlassConfig::default();
            let mut c = cfg.borrow_mut();
            c.glass_style = g.style;
            c.glass_blur = g.blur_px;
            c.glass_refraction = g.refraction;
            c.glass_frost = g.frost;
            c.glass_specular = g.specular;
            save_dyi_config(&c);
            apply(&c);
        });
    }

    settings_ui.on_close_settings(|| platform::set_window_visible_for(WIN_SETTINGS, false));
    {
        let sys = sysmon.clone();
        let med = media.clone();
        let ac = autoclick.clone();
        let lan = lan.clone();
        let andr = android.clone();
        let ff = ffmpeg.clone();
        let shz = shazam.clone();
        let tor = torrent.clone();
        let tg = telegram.clone();
        let dv = devices.clone();
        settings_ui.on_quit_app(move || {
            sys.stop();
            med.stop();
            ac.stop();
            lan.stop();
            andr.stop();
            ff.stop();
            shz.stop();
            tor.stop();
            tg.stop();
            dv.stop();
            platform::restore_taskbar_if_hidden();
            let _ = slint::quit_event_loop();
        });
    }

    // 5. Adaptive 120Hz / 20Hz Spring Physics & Wave Timer
    let motion_preview = Rc::new(Cell::new(None::<Spring>));
    {
        let preview = motion_preview.clone();
        settings_ui.on_preview_motion(move || {
            let mut spring = Spring::new(24.0);
            spring.set_target(92.0);
            preview.set(Some(spring));
        });
    }
    let physics_timer = Timer::default();
    let last_tick = Rc::new(RefCell::new(Instant::now()));
    let dyi_was_active = Rc::new(RefCell::new(true));
    let smooth_fps = Rc::new(RefCell::new(120.0_f32));
    let fps_counter = Rc::new(RefCell::new(0_u32));
    let high_freq_until = Rc::new(RefCell::new(Instant::now() + Duration::from_millis(400)));
    {
        let rig = rig.clone();
        let dock = dock.clone();
        let media = media.clone();
        let shazam = shazam.clone();
        let dimmed = dyi_is_dimmed.clone();
        let pos_spring = pos_x_spring.clone();
        let pos_anim = pos_animating.clone();
        let d_pressed = drag_pressed.clone();
        let d_active = drag_active.clone();
        let d_start_cx = drag_start_cursor_x.clone();
        let d_start_ox = drag_start_offset_x.clone();
        let ui_weak = ui.as_weak();
        let dock_weak = dock_ui.as_weak();
        let s_weak = settings_ui.as_weak();
        let last_tick = last_tick.clone();
        let dyi_was_active = dyi_was_active.clone();
        let smooth_fps = smooth_fps.clone();
        let fps_counter = fps_counter.clone();
        let high_freq_until = high_freq_until.clone();

        physics_timer.start(TimerMode::Repeated, Duration::from_millis(8), move || {
            let now = Instant::now();
            let dt = {
                let mut prev = last_tick.borrow_mut();
                let d = now.duration_since(*prev).as_secs_f32();
                *prev = now;
                d
            };

            let mut needs_high_freq = *d_pressed.borrow() || *pos_anim.borrow();

            if let Some(mut preview) = motion_preview.take() {
                if let Some(s) = s_weak.upgrade() {
                    if s.get_active_tab() == 0 && platform::is_window_visible_for(WIN_SETTINGS) {
                        let island = rig.borrow();
                        preview.step(dt * island.time_scale, island.params);
                        s.set_preview_width(preview.value);
                        if !preview.is_settled(0.04, 0.25) {
                            motion_preview.set(Some(preview));
                            needs_high_freq = true;
                        }
                    } else {
                        s.set_preview_width(92.0);
                    }
                }
            }

            if let Some(u) = ui_weak.upgrade() {
                // 120Hz smooth horizontal drag along top edge + magnetic center snap (±24px)
                if *d_pressed.borrow() {
                    if let Some(cur_x) = platform::get_cursor_screen_x() {
                        let delta = cur_x - *d_start_cx.borrow();
                        if !*d_active.borrow() && delta.abs() >= 6.0 {
                            *d_active.borrow_mut() = true;
                        }
                        if *d_active.borrow() {
                            let raw = *d_start_ox.borrow() + delta;
                            let snapped = if raw.abs() < 24.0 { 0.0 } else { raw };
                            let clamped = platform::set_window_top_offset_x_for(WIN_DYI, snapped);
                            {
                                let mut sp = pos_spring.borrow_mut();
                                sp.value = clamped;
                                sp.target = clamped;
                                sp.velocity = 0.0;
                            }
                            let is_off = clamped.abs() > 1.0;
                            u.set_is_offset(is_off);
                            if let Some(s) = s_weak.upgrade() {
                                s.set_is_offset(is_off);
                            }
                        }
                    }
                } else if *pos_anim.borrow() {
                    // Smooth spring glide back to default center (0.0) on Reset Position
                    let mut sp = pos_spring.borrow_mut();
                    sp.step(dt, SpringParams::APPLE_SNAPPY);
                    let settled = (sp.value - sp.target).abs() < 0.4 && sp.velocity.abs() < 1.0;
                    if settled {
                        sp.value = 0.0;
                        sp.velocity = 0.0;
                        *pos_anim.borrow_mut() = false;
                    }
                    platform::set_window_top_offset_x_for(WIN_DYI, sp.value);
                }

                let cursor = if *dimmed.borrow() || *d_active.borrow() {
                    None
                } else {
                    platform::get_cursor_logical_pos_for(WIN_DYI)
                };
                if cursor.is_some() {
                    needs_high_freq = true;
                }
                let mut r = rig.borrow_mut();
                #[cfg(windows)]
                let show_clock = !platform::is_window_visible_for(WIN_DOCK);
                #[cfg(not(windows))]
                let show_clock = !dock.rig.borrow().visible;
                if u.get_show_clock() != show_clock {
                    u.set_show_clock(show_clock);
                    r.set_clock_visible(show_clock);
                }
                r.update_cursor(cursor, dt);

                let active = r.is_active();
                if active || *dyi_was_active.borrow() {
                    needs_high_freq = true;
                    r.step(dt);
                    *dyi_was_active.borrow_mut() = r.is_active();
                    apply_frame_to_ui(&u, &r);

                    if dt > 0.0005 && platform::is_window_visible_for(WIN_SETTINGS) {
                        let inst_fps = (1.0 / dt).clamp(1.0, 240.0);
                        let mut avg = smooth_fps.borrow_mut();
                        *avg = *avg * 0.88 + inst_fps * 0.12;
                        let mut c = fps_counter.borrow_mut();
                        *c += 1;
                        if *c >= 16 {
                            *c = 0;
                            if let Some(s) = s_weak.upgrade() {
                                s.set_fps_text(format!("{:.0} FPS", *avg).into());
                            }
                        }
                    }
                }
                media.tick_wave(&u, dt);
                shazam.tick_wave(&u, dt);
                if media.is_animating() || shazam.is_animating() {
                    needs_high_freq = true;
                }
            }

            if let Some(d_ui) = dock_weak.upgrade() {
                dock.tick_physics(&d_ui, dt);
                if dock.is_animating() {
                    needs_high_freq = true;
                }
            }

            // Adaptive system timer: engage 1ms/125Hz only while active, else release `timeEndPeriod(1)`
            if needs_high_freq {
                *high_freq_until.borrow_mut() = now + Duration::from_millis(250);
                platform::set_high_freq_mode(true);
            } else if now >= *high_freq_until.borrow() {
                platform::set_high_freq_mode(false);
            }
        });
    }

    // 6. 350ms Feature State Sync Timer (dirty-checked per feature)
    let live_timer = Timer::default();
    {
        let media = media.clone();
        let autoclick = autoclick.clone();
        let ocr = ocr.clone();
        let lan = lan.clone();
        let android = android.clone();
        let ffmpeg = ffmpeg.clone();
        let shazam = shazam.clone();
        let telegram = telegram.clone();
        let torrent = torrent.clone();
        let spotlight = spotlight.clone();
        let devices = devices.clone();
        let app_rules = app_rules.clone();
        let rig = rig.clone();
        let dock_live = dock.clone();
        let mut foreground = None;
        let cfg = dyi_config.clone();
        let dimmed = dyi_is_dimmed.clone();
        let ui_weak = ui.as_weak();
        let dock_weak = dock_ui.as_weak();
        let s_weak = settings_ui.as_weak();
        let sp_weak = spot_ui.as_weak();
        let t_weak = torrent_ui.as_weak();
        let tg_weak = tg_ui.as_weak();
        let dv_weak = dev_ui.as_weak();

        live_timer.start(TimerMode::Repeated, Duration::from_millis(350), move || {
            // Clicking a GlassIsland overlay must not reset the other overlay's rules.
            if !platform::overlay_has_focus() {
                foreground = platform::get_foreground_app_info();
            }
            if let Some(u) = ui_weak.upgrade() {
                autoclick.sync(&u);
                lan.sync(&u);
                android.sync(&u);
                ffmpeg.sync(&u);
                shazam.sync(&u);
                if let Some(tg_ui) = tg_weak.upgrade() {
                    telegram.sync(&u, &tg_ui);
                }
                if let Some(t_ui) = t_weak.upgrade() {
                    torrent.sync(&u, &t_ui);
                }
                if let Some(sp_ui) = sp_weak.upgrade() {
                    spotlight.sync(&sp_ui);
                }
                if let Some(d_ui) = dv_weak.upgrade() {
                    let dk_opt = dock_weak.upgrade();
                    devices.sync(&d_ui, dk_opt.as_ref(), android.connected_battery());
                }
                ocr.sync(&u, &rig, *dimmed.borrow());
                media.sync(&u);
                if let Some(s) = s_weak.upgrade() {
                    app_rules.sync(&u, &s, &rig, foreground.as_ref(), &cfg);
                }
            }
            dock_live.sync_visibility(
                cfg.borrow().dock_auto_hide,
                foreground.as_ref(),
                app_rules.lock_dock_win_only(),
            );
            if let Some(d_ui) = dock_weak.upgrade() {
                dock_live.sync_apps_live(&d_ui);
            }
        });
    }

    // 7. 900ms System Monitor, Dock Sync & Click-Through Timer
    let sync_timer = Timer::default();
    let tick_count = Rc::new(RefCell::new(0_u32));
    {
        let rig = rig.clone();
        let dock = dock.clone();
        let sysmon = sysmon.clone();
        let ui_weak = ui.as_weak();
        let dock_weak = dock_ui.as_weak();
        let s_weak = settings_ui.as_weak();
        let tick_count = tick_count.clone();

        sync_timer.start(TimerMode::Repeated, Duration::from_millis(900), move || {
            if let Some(u) = ui_weak.upgrade() {
                sysmon.sync(&u);
                if let Some(d_ui) = dock_weak.upgrade() {
                    dock.sync_clock(&d_ui, &u);
                }
            }
            let mut t = tick_count.borrow_mut();
            *t += 1;
            if *t >= 2 {
                *t = 0;
                #[cfg(not(target_os = "windows"))]
                if let Some(u) = ui_weak.upgrade() {
                    let rects = rig.borrow().hit_rects(false);
                    platform::update_click_through(u.window(), &rects);
                }
                #[cfg(target_os = "windows")]
                let _ = &rig;
                #[cfg(windows)]
                if let Some(s) = s_weak.upgrade() {
                    if s.get_taskbar_hidden() {
                        if platform::taskbar_guard_active() {
                            platform::refresh_hidden_work_area();
                        } else {
                            s.set_taskbar_hidden(false);
                        }
                    }
                }
                if platform::is_window_visible_for(WIN_SETTINGS) {
                    if let Some(s) = s_weak.upgrade() {
                        s.set_ram_text(
                            format!("{:.1} MB", platform::get_process_memory_mb()).into(),
                        );
                    }
                }
            }
        });
    }

    println!("[GlassIsland DYI] Feature-sliced architecture ready.");
    #[cfg(windows)]
    {
        let settings = settings_ui.as_weak();
        Timer::single_shot(Duration::from_millis(150), move || {
            if let Some(s) = settings.upgrade() {
                platform::set_native_taskbar_visible(false);
                s.set_taskbar_hidden(platform::taskbar_guard_active());
            }
        });
    }
    let res = ui.run();
    sysmon.stop();
    media.stop();
    autoclick.stop();
    lan.stop();
    android.stop();
    ffmpeg.stop();
    shazam.stop();
    torrent.stop();
    telegram.stop();
    devices.stop();
    platform::restore_taskbar_if_hidden();
    res
}

#[cfg(all(test, windows))]
mod icon_tests {
    use super::*;
    use features::dock::module::DockSpringRig;

    #[test]
    fn svg_catalog_renders_with_nonempty_alpha() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/icons");
        let catalog = include_str!("../ui/shared/icons.slint");
        let mut count = 0;
        for item in std::fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "svg") {
                continue;
            }
            assert!(catalog.contains(path.file_name().unwrap().to_str().unwrap()));
            let icon = slint::Image::load_from_svg_data(&std::fs::read(&path).unwrap()).unwrap();
            let pixels = icon.to_rgba8().unwrap();
            assert!(pixels.as_slice().iter().any(|p| p.a > 0), "{path:?}");
            count += 1;
        }
        assert_eq!(count, catalog.matches("@image-url").count());
        assert!(count > 0);
        println!("Rendered {count} SVG assets");
    }

    #[test]
    #[ignore = "inspect icons from the current Windows desktop"]
    fn inspect_dock_logos_and_controls() {
        platform::init_platform().unwrap();
        let ui = DyiLabWindow::new().unwrap();
        let dock = DockWindow::new().unwrap();
        let settings = SettingsWindow::new().unwrap();
        let mut rig = DockSpringRig::new();
        let live = platform::list_native_taskbar_windows();
        println!("Live windows: {}", live.len());
        rig.sync_apps(live);
        for _ in 0..120 {
            rig.step(0.016);
        }
        let frame = rig.frame();
        println!("Visible dock slots: {}", frame.items.len());
        for it in &frame.items {
            let ink = it.icon.to_rgba8().map_or(0, |img| {
                img.as_slice().iter().filter(|p| p.a != 0).count()
            });
            println!("slot {}: {:?}, {ink} nontransparent pixels, custom={}", it.index, it.icon.size(), it.has_custom_icon);
            assert_eq!(it.has_icon, ink > 0);
        }
        dock.set_tray_available(true);
        dock.set_power_available(true);
        DockBridge::apply_frame(&dock, &rig);
        let mut spring = DyiSpringRig::new(DyiShape::from_index(0));
        spring.set_expanded(true);
        for _ in 0..120 {
            spring.step(0.016);
        }
        apply_frame_to_ui(&ui, &spring);
        let media = ui.global::<MediaState>();
        media.set_has_session(true);
        media.set_title("Media".into());
        media.set_artist("Icon preview".into());
        media.set_can_next(true);
        media.set_can_prev(true);
        ui.set_active_tab(1);
        fn preview(window: &slint::Window, name: &str, width: u32, height: u32) {
            window.set_size(slint::PhysicalSize::new(width, height));
            let img = window.take_snapshot().unwrap();
            assert!(img.as_slice().iter().any(|p| p.a > 0), "{name}");
            image::save_buffer(format!("target/icon-review-{name}.png"), img.as_bytes(),
                img.width(), img.height(), image::ColorType::Rgba8).unwrap();
        }
        let monitor = features::dock::status::TrayMonitor::start();
        let deadline = Instant::now() + Duration::from_secs(5);
        while dock.get_quick_status().starts_with("Checking") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            monitor.sync(&dock);
        }
        println!("Windows tray: {}", dock.get_quick_status());
        assert!(!dock.get_quick_status().starts_with("Checking"));
        preview(dock.window(), "dock", 980, 128);
        for (name, network, percent, mute) in [
            ("muted", 0, 75, true), ("weak", 7, 12, false),
            ("strong", 11, 95, false), ("wired", 2, 48, false),
            ("limited", 1, 0, false), ("unavailable", 4, -1, false),
        ] {
            dock.set_network_icon(network);
            dock.set_volume_percent(percent);
            dock.set_volume_muted(mute);
            preview(dock.window(), name, 980, 128);
        }
        preview(ui.window(), "media", 560, 240);
        preview(settings.window(), "settings", 640, 460);
        ui.set_active_tab(7);
        preview(ui.window(), "shazam", 560, 240);
        let menu = DockMenuWindow::new().unwrap();
        preview(menu.window(), "menu", 232, 304);
        menu.set_is_dock_bg_menu(true);
        menu.set_power_menu(true);
        preview(menu.window(), "power", 232, 304);
        DockBridge::apply_settings_apps(&settings, &rig);
        settings.set_active_tab(2);
        preview(settings.window(), "logos", 640, 460);
        for tab in [0, 2, 3, 4, 5, 6, 8, 9] {
            ui.set_active_tab(tab);
            preview(ui.window(), &format!("tab-{tab}"), 560, 240);
        }
    }
}
