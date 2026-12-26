use crate::core::platform::HitRect;
use crate::core::spring::{Spring, SpringParams};

pub const WINDOW_WIDTH: f32 = 560.0;
pub const WINDOW_HEIGHT: f32 = 404.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DyiShape {
    Pill = 0,
    Notch = 1,
    Split = 2,
    Winged = 3,
    Cut = 4,
    Trapezoid = 5,
    Stealth = 6,
    Orb = 7,
}

impl DyiShape {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Pill,
            1 => Self::Notch,
            2 => Self::Split,
            3 => Self::Winged,
            4 => Self::Cut,
            5 => Self::Trapezoid,
            6 => Self::Stealth,
            7 => Self::Orb,
            _ => Self::Pill,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Pill => "Pill",
            Self::Notch => "Notch",
            Self::Split => "Split",
            Self::Winged => "Winged",
            Self::Cut => "Cut 45°",
            Self::Trapezoid => "Trapezoid",
            Self::Stealth => "Stealth Bar",
            Self::Orb => "Orb",
        }
    }

    /// 0 = rounded rect, 1 = 45° chamfered octagon Path, 2 = top-flush trapezoid Path
    pub fn body_kind(self) -> i32 {
        match self {
            Self::Cut => 1,
            Self::Trapezoid => 2,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DyiTargets {
    pub width: f32,
    pub height: f32,
    pub top_offset: f32,
    pub radius_top: f32,
    pub radius_bottom: f32,
    pub ear_size: f32,
    pub chamfer: f32,
    pub trap_slant: f32,
    pub split_left: f32,
    pub split_right: f32,
    pub sat_l_w: f32,
    pub sat_r_w: f32,
    pub sat_l_gap: f32,
    pub sat_r_gap: f32,
}

impl DyiTargets {
    pub fn for_state(shape: DyiShape, expanded: bool) -> Self {
        let base = Self {
            width: 332.0,
            height: 40.0,
            top_offset: 12.0,
            radius_top: 20.0,
            radius_bottom: 20.0,
            ear_size: 0.0,
            chamfer: 0.0,
            trap_slant: 0.0,
            split_left: 0.0,
            split_right: 0.0,
            sat_l_w: 0.0,
            sat_r_w: 0.0,
            sat_l_gap: 0.0,
            sat_r_gap: 0.0,
        };

        match (shape, expanded) {
            (DyiShape::Pill, false) => base,
            (DyiShape::Pill, true) => Self {
                width: 488.0,
                height: 214.0,
                radius_top: 32.0,
                radius_bottom: 32.0,
                ..base
            },

            (DyiShape::Notch, false) => Self {
                width: 340.0,
                height: 38.0,
                top_offset: 0.0,
                radius_top: 0.0,
                radius_bottom: 19.0,
                ear_size: 16.0,
                ..base
            },
            (DyiShape::Notch, true) => Self {
                width: 496.0,
                height: 220.0,
                top_offset: 0.0,
                radius_top: 0.0,
                radius_bottom: 32.0,
                ear_size: 22.0,
                ..base
            },

            (DyiShape::Split, false) => Self {
                width: 256.0,
                height: 40.0,
                split_right: 1.0,
                sat_r_w: 78.0,
                sat_r_gap: 8.0,
                ..base
            },
            (DyiShape::Split, true) => Self {
                width: 488.0,
                height: 214.0,
                radius_top: 32.0,
                radius_bottom: 32.0,
                ..base
            },

            (DyiShape::Winged, false) => Self {
                width: 184.0,
                height: 40.0,
                split_left: 1.0,
                split_right: 1.0,
                sat_l_w: 78.0,
                sat_r_w: 78.0,
                sat_l_gap: 8.0,
                sat_r_gap: 8.0,
                ..base
            },
            (DyiShape::Winged, true) => Self {
                width: 492.0,
                height: 214.0,
                radius_top: 32.0,
                radius_bottom: 32.0,
                ..base
            },

            (DyiShape::Cut, false) => Self {
                width: 340.0,
                height: 40.0,
                radius_top: 0.0,
                radius_bottom: 0.0,
                chamfer: 10.0,
                ..base
            },
            (DyiShape::Cut, true) => Self {
                width: 488.0,
                height: 214.0,
                radius_top: 0.0,
                radius_bottom: 0.0,
                chamfer: 22.0,
                ..base
            },

            (DyiShape::Trapezoid, false) => Self {
                width: 364.0,
                height: 38.0,
                top_offset: 0.0,
                radius_top: 0.0,
                radius_bottom: 0.0,
                trap_slant: 18.0,
                ..base
            },
            (DyiShape::Trapezoid, true) => Self {
                width: 512.0,
                height: 220.0,
                top_offset: 0.0,
                radius_top: 0.0,
                radius_bottom: 0.0,
                trap_slant: 30.0,
                ..base
            },

            (DyiShape::Stealth, false) => Self {
                width: 118.0,
                height: 9.0,
                top_offset: 4.0,
                radius_top: 4.5,
                radius_bottom: 4.5,
                ..base
            },
            (DyiShape::Stealth, true) => Self {
                width: 488.0,
                height: 214.0,
                top_offset: 12.0,
                radius_top: 32.0,
                radius_bottom: 32.0,
                ..base
            },

            (DyiShape::Orb, false) => Self {
                width: 40.0,
                height: 40.0,
                top_offset: 12.0,
                radius_top: 20.0,
                radius_bottom: 20.0,
                ..base
            },
            (DyiShape::Orb, true) => Self {
                width: 488.0,
                height: 214.0,
                top_offset: 12.0,
                radius_top: 32.0,
                radius_bottom: 32.0,
                ..base
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DyiFrame {
    pub body_kind: i32,
    pub main_x: f32,
    pub main_y: f32,
    pub main_w: f32,
    pub main_h: f32,
    pub radius_top: f32,
    pub radius_bottom: f32,
    pub ear_size: f32,
    pub chamfer: f32,
    pub trap_slant: f32,

    pub split_left: f32,
    pub sat_l_x: f32,
    pub sat_l_y: f32,
    pub sat_l_w: f32,
    pub sat_l_h: f32,
    pub bridge_l_x: f32,
    pub bridge_l_y: f32,
    pub bridge_l_w: f32,
    pub bridge_l_h: f32,
    pub bridge_l_opacity: f32,

    pub split_right: f32,
    pub sat_r_x: f32,
    pub sat_r_y: f32,
    pub sat_r_w: f32,
    pub sat_r_h: f32,
    pub bridge_r_x: f32,
    pub bridge_r_y: f32,
    pub bridge_r_w: f32,
    pub bridge_r_h: f32,
    pub bridge_r_opacity: f32,

    #[allow(dead_code)]
    pub energy_norm: f32,
}

pub struct DyiSpringRig {
    pub current_shape: DyiShape,
    pub expanded: bool,
    pub pinned: bool,
    pub params: SpringParams,
    pub time_scale: f32,

    clock_visible: bool,
    active_tab: i32,
    ffmpeg_tall: bool,
    shazam_height: f32,
    torrent_height: f32,
    hover_inside: bool,
    exit_grace_remaining: f32,

    width: Spring,
    height: Spring,
    top_offset: Spring,
    radius_top: Spring,
    radius_bottom: Spring,
    ear_size: Spring,
    chamfer: Spring,
    trap_slant: Spring,
    split_left: Spring,
    split_right: Spring,
    sat_l_w: Spring,
    sat_r_w: Spring,
    sat_l_gap: Spring,
    sat_r_gap: Spring,
    press_squish: Spring,
}

impl DyiSpringRig {
    pub fn new(initial_shape: DyiShape) -> Self {
        let t = DyiTargets::for_state(initial_shape, false);
        Self {
            current_shape: initial_shape,
            expanded: false,
            pinned: false,
            params: SpringParams::APPLE_SNAPPY,
            time_scale: 1.0,
            clock_visible: false,
            active_tab: 0,
            ffmpeg_tall: false,
            shazam_height: 294.0,
            torrent_height: 214.0,
            hover_inside: false,
            exit_grace_remaining: 0.0,
            width: Spring::new(t.width),
            height: Spring::new(t.height),
            top_offset: Spring::new(t.top_offset),
            radius_top: Spring::new(t.radius_top),
            radius_bottom: Spring::new(t.radius_bottom),
            ear_size: Spring::new(t.ear_size),
            chamfer: Spring::new(t.chamfer),
            trap_slant: Spring::new(t.trap_slant),
            split_left: Spring::new(t.split_left),
            split_right: Spring::new(t.split_right),
            sat_l_w: Spring::new(t.sat_l_w),
            sat_r_w: Spring::new(t.sat_r_w),
            sat_l_gap: Spring::new(t.sat_l_gap),
            sat_r_gap: Spring::new(t.sat_r_gap),
            press_squish: Spring::new(0.0),
        }
    }

    pub fn set_clock_visible(&mut self, visible: bool) {
        self.clock_visible = visible;
        self.apply_targets();
    }

    pub fn set_active_tab(&mut self, tab: i32) {
        if self.active_tab != tab {
            self.active_tab = tab;
            if self.expanded {
                self.apply_targets();
            }
        }
    }

    pub fn set_ffmpeg_tall(&mut self, tall: bool) {
        if self.ffmpeg_tall != tall {
            self.ffmpeg_tall = tall;
            if self.expanded && self.active_tab == 6 {
                self.apply_targets();
            }
        }
    }

    pub fn set_shazam_height(&mut self, height: f32) {
        let clamped = height.clamp(214.0, 380.0);
        if (self.shazam_height - clamped).abs() > 0.5 {
            self.shazam_height = clamped;
            if self.expanded && self.active_tab == 7 {
                self.apply_targets();
            }
        }
    }

    pub fn set_torrent_height(&mut self, height: f32) {
        let clamped = height.clamp(214.0, 380.0);
        if (self.torrent_height - clamped).abs() > 0.5 {
            self.torrent_height = clamped;
            if self.expanded && self.active_tab == 8 {
                self.apply_targets();
            }
        }
    }

    fn apply_targets(&mut self) {
        let mut t = DyiTargets::for_state(self.current_shape, self.expanded);
        let flush_extra = match self.current_shape {
            DyiShape::Notch | DyiShape::Trapezoid => 6.0,
            _ => 0.0,
        };
        if self.expanded {
            if self.active_tab == 0 {
                t.height = 350.0 + flush_extra;
            } else if self.active_tab == 6 && self.ffmpeg_tall {
                t.height = 374.0 + flush_extra;
            } else if self.active_tab == 7 {
                t.height = self.shazam_height + flush_extra;
            } else if self.active_tab == 8 {
                t.height = self.torrent_height + flush_extra;
            }
        }
        if self.clock_visible && !self.expanded {
            match self.current_shape {
                DyiShape::Stealth => {
                    t.height = 24.0;
                    t.radius_top = 12.0;
                    t.radius_bottom = 12.0;
                }
                DyiShape::Orb => t.width = 118.0,
                _ => t.width += 88.0,
            }
        }
        self.width.set_target(t.width);
        self.height.set_target(t.height);
        self.top_offset.set_target(t.top_offset);
        self.radius_top.set_target(t.radius_top);
        self.radius_bottom.set_target(t.radius_bottom);
        self.ear_size.set_target(t.ear_size);
        self.chamfer.set_target(t.chamfer);
        self.trap_slant.set_target(t.trap_slant);
        self.split_left.set_target(t.split_left);
        self.split_right.set_target(t.split_right);
        self.sat_l_w.set_target(t.sat_l_w);
        self.sat_r_w.set_target(t.sat_r_w);
        self.sat_l_gap.set_target(t.sat_l_gap);
        self.sat_r_gap.set_target(t.sat_r_gap);
    }

    pub fn set_shape(&mut self, shape: DyiShape) {
        self.current_shape = shape;
        self.apply_targets();
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded != expanded {
            self.expanded = expanded;
            self.apply_targets();
        }
    }

    pub fn toggle_pin(&mut self) -> bool {
        self.pinned = !self.pinned;
        if self.pinned {
            self.exit_grace_remaining = 0.0;
            self.set_expanded(true);
        } else if !self.hover_inside {
            self.set_expanded(false);
        }
        self.pinned
    }

    pub fn unpin_and_collapse(&mut self) {
        self.pinned = false;
        self.exit_grace_remaining = 0.0;
        self.set_expanded(false);
    }

    pub fn set_pressed(&mut self, pressed: bool) {
        self.press_squish.set_target(if pressed { 1.0 } else { 0.0 });
    }

    /// Update hover state + 180ms exit grace period from physical cursor (rock-solid centered, no drift).
    pub fn update_cursor(&mut self, cursor: Option<(f32, f32)>, dt_seconds: f32) {
        let f = self.frame();
        let left_edge = if f.sat_l_w > 2.0 {
            f.sat_l_x
        } else {
            f.main_x - f.ear_size
        };
        let right_edge = if f.sat_r_w > 2.0 {
            f.sat_r_x + f.sat_r_w
        } else {
            f.main_x + f.main_w + f.ear_size
        };
        let top_edge = if self.current_shape == DyiShape::Stealth && !self.expanded {
            0.0
        } else {
            f.main_y
        };
        let min_hit_h = if self.current_shape == DyiShape::Stealth && !self.expanded {
            24.0
        } else {
            f.main_h
        };

        let pad = 10.0;
        let inside = match cursor {
            Some((cx, cy)) => {
                cx >= left_edge - pad
                    && cx <= right_edge + pad
                    && cy >= (top_edge - pad).max(0.0)
                    && cy <= top_edge + min_hit_h + pad
            }
            None => false,
        };

        self.hover_inside = inside;

        if inside {
            self.exit_grace_remaining = 0.0;
            self.set_expanded(true);
        } else if self.expanded && !self.pinned {
            if self.exit_grace_remaining <= 0.0 {
                self.exit_grace_remaining = 0.18;
            } else {
                self.exit_grace_remaining -= dt_seconds;
                if self.exit_grace_remaining <= 0.0 {
                    self.exit_grace_remaining = 0.0;
                    self.set_expanded(false);
                }
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.exit_grace_remaining > 0.0
            || !self.width.is_settled(0.04, 0.25)
            || !self.height.is_settled(0.04, 0.25)
            || !self.top_offset.is_settled(0.04, 0.25)
            || !self.radius_top.is_settled(0.04, 0.25)
            || !self.radius_bottom.is_settled(0.04, 0.25)
            || !self.ear_size.is_settled(0.04, 0.25)
            || !self.chamfer.is_settled(0.04, 0.25)
            || !self.trap_slant.is_settled(0.04, 0.25)
            || !self.split_left.is_settled(0.002, 0.02)
            || !self.split_right.is_settled(0.002, 0.02)
            || !self.sat_l_w.is_settled(0.04, 0.25)
            || !self.sat_r_w.is_settled(0.04, 0.25)
            || !self.sat_l_gap.is_settled(0.04, 0.25)
            || !self.sat_r_gap.is_settled(0.04, 0.25)
            || !self.press_squish.is_settled(0.005, 0.02)
    }

    pub fn step(&mut self, dt_seconds: f32) {
        let scaled_dt = (dt_seconds * self.time_scale.clamp(0.15, 2.0)).min(0.064);
        let p = self.params;
        let micro_p = SpringParams {
            stiffness: 220.0,
            damping: 24.0,
            mass: 0.75,
        };

        self.width.step(scaled_dt, p);
        self.height.step(scaled_dt, p);
        self.top_offset.step(scaled_dt, p);
        self.radius_top.step(scaled_dt, p);
        self.radius_bottom.step(scaled_dt, p);
        self.ear_size.step(scaled_dt, p);
        self.chamfer.step(scaled_dt, p);
        self.trap_slant.step(scaled_dt, p);
        self.split_left.step(scaled_dt, p);
        self.split_right.step(scaled_dt, p);
        self.sat_l_w.step(scaled_dt, p);
        self.sat_r_w.step(scaled_dt, p);
        self.sat_l_gap.step(scaled_dt, p);
        self.sat_r_gap.step(scaled_dt, p);
        self.press_squish.step(scaled_dt, micro_p);
    }

    fn bridge_envelope(split: f32) -> f32 {
        if split > 0.04 && split < 0.78 {
            let t = ((split - 0.04) / (0.78 - 0.04)).clamp(0.0, 1.0);
            (t * std::f32::consts::PI).sin()
        } else {
            0.0
        }
    }

    pub fn frame(&self) -> DyiFrame {
        let press = self.press_squish.value.clamp(-0.2, 1.4);
        let main_w = (self.width.value - press * 10.0).max(24.0);
        let main_h = (self.height.value - press * 3.0).max(8.0);
        let main_y = self.top_offset.value.max(0.0);

        let split_l = self.split_left.value.clamp(0.0, 1.35);
        let split_r = self.split_right.value.clamp(0.0, 1.35);
        let sat_l_w = self.sat_l_w.value.max(0.0);
        let sat_r_w = self.sat_r_w.value.max(0.0);
        let sat_l_gap = self.sat_l_gap.value.max(0.0);
        let sat_r_gap = self.sat_r_gap.value.max(0.0);

        let sat_l_h = (main_h * (0.65 + 0.35 * split_l.min(1.0))).clamp(16.0, 44.0);
        let sat_r_h = (main_h * (0.65 + 0.35 * split_r.min(1.0))).clamp(16.0, 44.0);

        let left_extra = if sat_l_w > 1.0 { sat_l_w + sat_l_gap } else { 0.0 };
        let right_extra = if sat_r_w > 1.0 { sat_r_gap + sat_r_w } else { 0.0 };
        let combined_w = left_extra + main_w + right_extra;

        let group_x = (WINDOW_WIDTH - combined_w) * 0.5;
        let main_x = group_x + left_extra;

        let sat_l_x = group_x;
        let sat_l_y = main_y + (main_h - sat_l_h) * 0.5;
        let sat_r_x = main_x + main_w + sat_r_gap;
        let sat_r_y = main_y + (main_h - sat_r_h) * 0.5;

        let bridge_l_opacity = Self::bridge_envelope(split_l);
        let bridge_l_w = (sat_l_gap + 16.0).max(0.0);
        let bridge_l_h = (main_h * (0.28 + 0.42 * (1.0 - split_l.min(1.0)))).max(6.0);
        let bridge_l_x = main_x - sat_l_gap - 8.0;
        let bridge_l_y = main_y + (main_h - bridge_l_h) * 0.5;

        let bridge_r_opacity = Self::bridge_envelope(split_r);
        let bridge_r_w = (sat_r_gap + 16.0).max(0.0);
        let bridge_r_h = (main_h * (0.28 + 0.42 * (1.0 - split_r.min(1.0)))).max(6.0);
        let bridge_r_x = main_x + main_w - 8.0;
        let bridge_r_y = main_y + (main_h - bridge_r_h) * 0.5;

        let max_r = (main_h * 0.5).max(0.0);
        let radius_top = self.radius_top.value.clamp(0.0, max_r);
        let radius_bottom = self.radius_bottom.value.clamp(0.0, max_r);
        let ear_size = self.ear_size.value.clamp(0.0, 32.0);
        let chamfer = self.chamfer.value.clamp(0.0, max_r);
        let trap_slant = self.trap_slant.value.clamp(0.0, main_w * 0.25);

        let total_energy = self.width.energy()
            + self.height.energy()
            + self.top_offset.energy()
            + (self.split_left.energy() + self.split_right.energy()) * 50.0;
        let energy_norm = (total_energy / 160.0).clamp(0.0, 1.0);

        DyiFrame {
            body_kind: self.current_shape.body_kind(),
            main_x,
            main_y,
            main_w,
            main_h,
            radius_top,
            radius_bottom,
            ear_size,
            chamfer,
            trap_slant,
            split_left: split_l,
            sat_l_x,
            sat_l_y,
            sat_l_w,
            sat_l_h,
            bridge_l_x,
            bridge_l_y,
            bridge_l_w,
            bridge_l_h,
            bridge_l_opacity,
            split_right: split_r,
            sat_r_x,
            sat_r_y,
            sat_r_w,
            sat_r_h,
            bridge_r_x,
            bridge_r_y,
            bridge_r_w,
            bridge_r_h,
            bridge_r_opacity,
            energy_norm,
        }
    }

    #[allow(dead_code)]
    pub fn hit_rects(&self, _hud_visible: bool) -> Vec<HitRect> {
        let f = self.frame();
        let mut rects = Vec::with_capacity(2);

        let min_h = if self.current_shape == DyiShape::Stealth && !self.expanded {
            24.0
        } else {
            f.main_h
        };
        let top_y = if self.current_shape == DyiShape::Stealth && !self.expanded {
            0.0
        } else {
            f.main_y
        };

        let left_edge = if f.sat_l_w > 2.0 {
            f.sat_l_x
        } else {
            f.main_x - f.ear_size
        };
        let right_edge = if f.sat_r_w > 2.0 {
            f.sat_r_x + f.sat_r_w
        } else {
            f.main_x + f.main_w + f.ear_size
        };
        rects.push(HitRect {
            x: left_edge,
            y: top_y,
            width: right_edge - left_edge,
            height: min_h,
        });

        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notch_stays_flush_when_expanded() {
        let mut rig = DyiSpringRig::new(DyiShape::Notch);
        rig.set_expanded(true);
        for _ in 0..360 {
            rig.step(1.0 / 120.0);
        }
        let f = rig.frame();
        assert!(f.main_y < 0.2, "expected top flush y=0, got {}", f.main_y);
        assert!(f.main_w > 450.0);
        assert!((f.ear_size - 22.0).abs() < 0.3, "expected ear=22, got {}", f.ear_size);
    }

    #[test]
    fn winged_splits_symmetrically_and_merges_on_expand() {
        let mut rig = DyiSpringRig::new(DyiShape::Winged);
        let collapsed = rig.frame();
        assert!(collapsed.sat_l_w > 40.0 && collapsed.sat_r_w > 40.0);

        rig.set_expanded(true);
        for _ in 0..360 {
            rig.step(1.0 / 120.0);
        }
        let expanded = rig.frame();
        assert!(expanded.sat_l_w < 0.5 && expanded.sat_r_w < 0.5);
        assert!(expanded.main_w > 450.0);
    }

    #[test]
    fn hover_expands_and_grace_collapses() {
        let mut rig = DyiSpringRig::new(DyiShape::Pill);
        assert!(!rig.expanded);

        // Hover inside pill center
        rig.update_cursor(Some((WINDOW_WIDTH * 0.5, 28.0)), 0.016);
        assert!(rig.expanded);

        // Leave cursor outside -> stays expanded during 180ms grace
        rig.update_cursor(None, 0.05);
        assert!(rig.expanded);

        // After > 180ms -> collapses
        for _ in 0..20 {
            rig.update_cursor(None, 0.016);
        }
        assert!(!rig.expanded);
    }

    #[test]
    fn all_eight_shapes_stay_within_window_bounds() {
        for idx in 0..8 {
            let shape = DyiShape::from_index(idx);
            let mut rig = DyiSpringRig::new(shape);
            for expanded in [false, true] {
                rig.set_expanded(expanded);
                for _ in 0..360 {
                    rig.step(1.0 / 120.0);
                }
                let f = rig.frame();
                assert!(f.main_w.is_finite() && f.main_w > 0.0);
                assert!(f.main_h.is_finite() && f.main_h > 0.0);
                assert!(f.main_x >= 0.0 && f.main_x + f.main_w <= WINDOW_WIDTH + 0.5,
                    "shape {:?} expanded={} out of horizontal bounds: x={}, w={}", shape, expanded, f.main_x, f.main_w);
                assert!(f.main_y >= 0.0 && f.main_y + f.main_h <= WINDOW_HEIGHT + 0.5,
                    "shape {:?} expanded={} out of vertical bounds: y={}, h={}", shape, expanded, f.main_y, f.main_h);
                if f.sat_l_w > 1.0 {
                    assert!(f.sat_l_x >= 0.0 && f.sat_l_x + f.sat_l_w <= WINDOW_WIDTH + 0.5);
                }
                if f.sat_r_w > 1.0 {
                    assert!(f.sat_r_x >= 0.0 && f.sat_r_x + f.sat_r_w <= WINDOW_WIDTH + 0.5);
                }
            }
        }
    }

    #[test]
    fn ffmpeg_tall_expanded_stays_within_window_bounds() {
        for idx in 0..8 {
            let shape = DyiShape::from_index(idx);
            let mut rig = DyiSpringRig::new(shape);
            rig.set_active_tab(6);
            rig.set_ffmpeg_tall(true);
            rig.set_expanded(true);
            for _ in 0..360 {
                rig.step(1.0 / 120.0);
            }
            let f = rig.frame();
            assert!(f.main_h >= 373.0, "expected tall FFmpeg height for {:?}, got {}", shape, f.main_h);
            assert!(
                f.main_y + f.main_h <= WINDOW_HEIGHT + 0.5,
                "shape {:?} FFmpeg tall out of bounds: y={}, h={}",
                shape,
                f.main_y,
                f.main_h
            );
        }
    }

    #[test]
    fn shazam_and_torrent_expanded_stay_within_window_bounds() {
        for idx in 0..8 {
            let shape = DyiShape::from_index(idx);
            let mut rig = DyiSpringRig::new(shape);
            rig.set_expanded(true);
            for (tab, h) in [(7, 312.0_f32), (8, 314.0_f32)] {
                rig.set_active_tab(tab);
                if tab == 7 {
                    rig.set_shazam_height(h);
                } else {
                    rig.set_torrent_height(h);
                }
                for _ in 0..360 {
                    rig.step(1.0 / 120.0);
                }
                let f = rig.frame();
                assert!(f.main_h >= h - 1.0, "tab {} shape {:?} h={}", tab, shape, f.main_h);
                assert!(
                    f.main_y + f.main_h <= WINDOW_HEIGHT + 0.5,
                    "tab {} shape {:?} out of bounds: y={}, h={}",
                    tab,
                    shape,
                    f.main_y,
                    f.main_h
                );
            }
        }
    }
}
