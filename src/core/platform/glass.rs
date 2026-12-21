//! Real-time per-pixel Apple Liquid Glass optical compositor for Win32 layered windows.
//!
//! Renders physically-inspired translucent curved glass behind Slint's premultiplied UI layer:
//! - Exact analytical 2D Signed Distance Fields (SDF) for every DYI/Dock/Popup shape
//! - Separable 3-pass box blur (Gaussian approximation) at half-resolution (O(N), radius-independent)
//! - Curved convex bevel Snell lens refraction + subtle RGB chromatic dispersion along outer rim
//! - 3D chamfered crystal bezel lighting (outer contact hairline, directional Fresnel specular lip,
//!   thick pearlescent inner rim, subtle refraction depth groove, bottom caustic bounce, cursor glint)
//! - Adaptive luminance tone-mapping so foreground UI remains crisp on both dark & bright wallpapers

/// User-tunable Liquid Glass optical configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassConfig {
    pub enabled: bool,
    /// 0 = Crystal (Clear luminous), 1 = Smoked (Deep obsidian crystal), 2 = Aurora (Glacial cyan-blue)
    pub style: i32,
    /// Frosted blur radius in logical px (4.0..24.0)
    pub blur_px: f32,
    /// Curved bevel optical refraction + chromatic dispersion intensity (0.0..1.0)
    pub refraction: f32,
    /// Translucent frost & adaptive contrast tint strength (0.0..1.0)
    pub frost: f32,
    /// 3D chamfered crystal bezel & Fresnel specular rim brightness (0.0..1.0)
    pub specular: f32,
}

impl Default for GlassConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: 0,
            blur_px: 14.0,
            refraction: 0.78,
            frost: 0.42,
            specular: 0.88,
        }
    }
}

/// Premultiplied BGRA pixel layout shared with Win32 32-bit `BI_RGB` DIB sections.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct BgraPixel {
    pub blue: u8,
    pub green: u8,
    pub red: u8,
    pub alpha: u8,
}

/// Logical-coordinate geometry description of a window's Liquid Glass surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GlassWindowShape {
    None,
    RoundedRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius_top: f32,
        radius_bottom: f32,
        opacity: f32,
    },
    ChamferRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        chamfer: f32,
        opacity: f32,
    },
    DyiIsland {
        body_kind: i32, // 0=rounded, 1=chamfer, 2=trapezoid
        main_x: f32,
        main_y: f32,
        main_w: f32,
        main_h: f32,
        radius_top: f32,
        radius_bottom: f32,
        ear_size: f32,
        chamfer: f32,
        trap_slant: f32,
        split_left: f32,
        sat_l_x: f32,
        sat_l_y: f32,
        sat_l_w: f32,
        sat_l_h: f32,
        bridge_l_x: f32,
        bridge_l_y: f32,
        bridge_l_w: f32,
        bridge_l_h: f32,
        bridge_l_opacity: f32,
        split_right: f32,
        sat_r_x: f32,
        sat_r_y: f32,
        sat_r_w: f32,
        sat_r_h: f32,
        bridge_r_x: f32,
        bridge_r_y: f32,
        bridge_r_w: f32,
        bridge_r_h: f32,
        bridge_r_opacity: f32,
        opacity: f32,
    },
}

impl Default for GlassWindowShape {
    fn default() -> Self {
        Self::None
    }
}

impl GlassWindowShape {
    /// Returns the tight logical bounding box `(min_x, min_y, max_x, max_y)` of the glass shape.
    pub fn logical_bounds(&self) -> Option<(f32, f32, f32, f32)> {
        match *self {
            Self::None => None,
            Self::RoundedRect { x, y, w, h, .. } | Self::ChamferRect { x, y, w, h, .. } => {
                if w <= 0.5 || h <= 0.5 {
                    None
                } else {
                    Some((x - 2.0, y - 2.0, x + w + 2.0, y + h + 2.0))
                }
            }
            Self::DyiIsland {
                main_x,
                main_y,
                main_w,
                main_h,
                ear_size,
                sat_l_x,
                sat_l_y,
                sat_l_w,
                sat_l_h,
                sat_r_x,
                sat_r_y,
                sat_r_w,
                sat_r_h,
                ..
            } => {
                if main_w <= 0.5 || main_h <= 0.5 {
                    return None;
                }
                let mut min_x = main_x - ear_size.max(0.0);
                let mut min_y = main_y;
                let mut max_x = main_x + main_w + ear_size.max(0.0);
                let mut max_y = main_y + main_h;
                if sat_l_w > 2.0 {
                    min_x = min_x.min(sat_l_x);
                    min_y = min_y.min(sat_l_y);
                    max_x = max_x.max(sat_l_x + sat_l_w);
                    max_y = max_y.max(sat_l_y + sat_l_h);
                }
                if sat_r_w > 2.0 {
                    min_x = min_x.min(sat_r_x);
                    min_y = min_y.min(sat_r_y);
                    max_x = max_x.max(sat_r_x + sat_r_w);
                    max_y = max_y.max(sat_r_y + sat_r_h);
                }
                Some((min_x - 3.0, min_y - 3.0, max_x + 3.0, max_y + 3.0))
            }
        }
    }

    /// Reference vertical span `(top_y, height)` for top-dome sheen & bezel proportions.
    #[inline]
    fn vertical_span(&self) -> (f32, f32) {
        match *self {
            Self::None => (0.0, 1.0),
            Self::RoundedRect { y, h, .. } | Self::ChamferRect { y, h, .. } => (y, h.max(1.0)),
            Self::DyiIsland { main_y, main_h, .. } => (main_y, main_h.max(1.0)),
        }
    }

    #[inline]
    fn min_dimension(&self) -> f32 {
        match *self {
            Self::None => 1.0,
            Self::RoundedRect { w, h, .. } | Self::ChamferRect { w, h, .. } => w.min(h).max(1.0),
            Self::DyiIsland { main_w, main_h, .. } => main_w.min(main_h).max(1.0),
        }
    }

    #[inline]
    fn overall_opacity(&self) -> f32 {
        match *self {
            Self::None => 0.0,
            Self::RoundedRect { opacity, .. }
            | Self::ChamferRect { opacity, .. }
            | Self::DyiIsland { opacity, .. } => opacity.clamp(0.0, 1.0),
        }
    }

    /// Evaluates `(signed_distance_logical_px, local_alpha_0_to_1)` at logical point `(px, py)`.
    /// Negative distance = inside glass, 0 = exact boundary, positive = outside glass.
    #[inline]
    pub fn eval_sdf(&self, px: f32, py: f32) -> (f32, f32) {
        match *self {
            Self::None => (1e6, 0.0),
            Self::RoundedRect {
                x,
                y,
                w,
                h,
                radius_top,
                radius_bottom,
                ..
            } => (sd_rounded_box(px, py, x, y, w, h, radius_top, radius_bottom), 1.0),
            Self::ChamferRect {
                x,
                y,
                w,
                h,
                chamfer,
                ..
            } => (sd_chamfer_box(px, py, x, y, w, h, chamfer), 1.0),
            Self::DyiIsland {
                body_kind,
                main_x,
                main_y,
                main_w,
                main_h,
                radius_top,
                radius_bottom,
                ear_size,
                chamfer,
                trap_slant,
                split_left,
                sat_l_x,
                sat_l_y,
                sat_l_w,
                sat_l_h,
                bridge_l_x,
                bridge_l_y,
                bridge_l_w,
                bridge_l_h,
                bridge_l_opacity,
                split_right,
                sat_r_x,
                sat_r_y,
                sat_r_w,
                sat_r_h,
                bridge_r_x,
                bridge_r_y,
                bridge_r_w,
                bridge_r_h,
                bridge_r_opacity,
                ..
            } => {
                let mut d_main = match body_kind {
                    1 => sd_chamfer_box(px, py, main_x, main_y, main_w, main_h, chamfer),
                    2 => sd_trapezoid(px, py, main_x, main_y, main_w, main_h, trap_slant),
                    _ => sd_rounded_box(
                        px,
                        py,
                        main_x,
                        main_y,
                        main_w,
                        main_h,
                        radius_top,
                        radius_bottom,
                    ),
                };

                // Concave notch ears smoothly fused with top corners
                if ear_size > 0.4 {
                    let dl = sd_notch_ear_left(px, py, main_x + 0.5, main_y, ear_size);
                    let dr = sd_notch_ear_right(px, py, main_x + main_w - 0.5, main_y, ear_size);
                    d_main = d_main.min(dl).min(dr);
                }

                let mut best_d = d_main;
                let mut best_a = 1.0_f32;

                // Left satellite & liquid bridge
                if sat_l_w > 2.0 {
                    let sat_a = (split_left * 1.4).clamp(0.0, 1.0);
                    if sat_a > 0.01 {
                        let d_sat = sd_rounded_box(
                            px,
                            py,
                            sat_l_x,
                            sat_l_y,
                            sat_l_w,
                            sat_l_h,
                            sat_l_h * 0.5,
                            sat_l_h * 0.5,
                        );
                        if bridge_l_opacity > 0.02 && bridge_l_w > 1.0 {
                            let d_br = sd_rounded_box(
                                px,
                                py,
                                bridge_l_x,
                                bridge_l_y,
                                bridge_l_w,
                                bridge_l_h,
                                bridge_l_h * 0.5,
                                bridge_l_h * 0.5,
                            );
                            let k = 5.5 * bridge_l_opacity.clamp(0.0, 1.0);
                            let d_fused = smin(best_d, d_br, k);
                            let d_all = smin(d_fused, d_sat, k * 0.85);
                            if d_all < best_d {
                                // Smoothly preserve opacity when satellite or bridge dominates
                                if d_sat < d_main && d_sat < d_br {
                                    best_a = sat_a;
                                } else if d_br < d_main {
                                    best_a = bridge_l_opacity.max(sat_a * 0.65).clamp(0.0, 1.0);
                                }
                                best_d = d_all;
                            }
                        } else if d_sat < best_d {
                            best_d = d_sat;
                            best_a = sat_a;
                        }
                    }
                }

                // Right satellite & liquid bridge
                if sat_r_w > 2.0 {
                    let sat_a = (split_right * 1.4).clamp(0.0, 1.0);
                    if sat_a > 0.01 {
                        let d_sat = sd_rounded_box(
                            px,
                            py,
                            sat_r_x,
                            sat_r_y,
                            sat_r_w,
                            sat_r_h,
                            sat_r_h * 0.5,
                            sat_r_h * 0.5,
                        );
                        if bridge_r_opacity > 0.02 && bridge_r_w > 1.0 {
                            let d_br = sd_rounded_box(
                                px,
                                py,
                                bridge_r_x,
                                bridge_r_y,
                                bridge_r_w,
                                bridge_r_h,
                                bridge_r_h * 0.5,
                                bridge_r_h * 0.5,
                            );
                            let k = 5.5 * bridge_r_opacity.clamp(0.0, 1.0);
                            let d_fused = smin(best_d, d_br, k);
                            let d_all = smin(d_fused, d_sat, k * 0.85);
                            if d_all < best_d {
                                if d_sat < d_main && d_sat < d_br {
                                    best_a = sat_a;
                                } else if d_br < d_main {
                                    best_a = bridge_r_opacity.max(sat_a * 0.65).clamp(0.0, 1.0);
                                }
                                best_d = d_all;
                            }
                        } else if d_sat < best_d {
                            best_d = d_sat;
                            best_a = sat_a;
                        }
                    }
                }

                (best_d, best_a)
            }
        }
    }
}

#[inline]
fn smin(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.001 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

#[inline]
pub fn sd_rounded_box(
    px: f32,
    py: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r_top: f32,
    r_bot: f32,
) -> f32 {
    let hx = (w * 0.5).max(0.5);
    let hy = (h * 0.5).max(0.5);
    let dx = px - (x + hx);
    let dy = py - (y + hy);
    let r = (if dy < 0.0 { r_top } else { r_bot }).clamp(0.0, hx.min(hy));
    let qx = dx.abs() - (hx - r);
    let qy = dy.abs() - (hy - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

#[inline]
pub fn sd_chamfer_box(
    px: f32,
    py: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    chamfer: f32,
) -> f32 {
    let hx = (w * 0.5).max(0.5);
    let hy = (h * 0.5).max(0.5);
    let c = chamfer.clamp(0.0, hx.min(hy));
    let ax = (px - (x + hx)).abs();
    let ay = (py - (y + hy)).abs();
    let d_box = (ax - hx).max(ay - hy);
    let d_diag = ((ax + ay) - (hx + hy - c)) * std::f32::consts::FRAC_1_SQRT_2;
    d_box.max(d_diag)
}

#[inline]
pub fn sd_trapezoid(
    px: f32,
    py: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    slant: f32,
) -> f32 {
    let hx = (w * 0.5).max(0.5);
    let hy = (h * 0.5).max(0.5);
    let s = slant.clamp(0.0, hx - 1.0);
    let lx = (px - (x + hx)).abs();
    let ly = py - y;

    // 4-edge symmetric convex trapezoid: top width = 2*hx, bottom width = 2*(hx - s), height = h
    let r1 = hx;
    let r2 = (hx - s).max(1.0);

    // Distance to top horizontal edge (0..r1, y=0)
    let dt_x = (lx - r1).max(0.0);
    let dt_y = ly;
    let d_top_sq = dt_x * dt_x + dt_y * dt_y;

    // Distance to bottom horizontal edge (0..r2, y=h)
    let db_x = (lx - r2).max(0.0);
    let db_y = ly - h;
    let d_bot_sq = db_x * db_x + db_y * db_y;

    // Distance to slanted right edge from A=(r1, 0) to B=(r2, h)
    let ex = r2 - r1;
    let ey = h;
    let apx = lx - r1;
    let apy = ly;
    let e_len_sq = (ex * ex + ey * ey).max(1e-4);
    let t = ((apx * ex + apy * ey) / e_len_sq).clamp(0.0, 1.0);
    let ds_x = apx - ex * t;
    let ds_y = apy - ey * t;
    let d_side_sq = ds_x * ds_x + ds_y * ds_y;

    let min_dist = d_top_sq.min(d_bot_sq).min(d_side_sq).sqrt();

    // Sign check: inside iff ly in [0, h] and lx <= lerp(r1, r2, ly/h)
    let edge_x = r1 + (r2 - r1) * (ly / (hy * 2.0)).clamp(0.0, 1.0);
    let inside = ly >= 0.0 && ly <= h && lx <= edge_x;
    if inside {
        -min_dist
    } else {
        min_dist
    }
}

/// Left concave notch ear in `[edge_x - ear, edge_x] x [top_y, top_y + ear]`.
#[inline]
fn sd_notch_ear_left(px: f32, py: f32, edge_x: f32, top_y: f32, ear: f32) -> f32 {
    let cx = edge_x - ear;
    let cy = top_y + ear;
    let d_box = (cx - px)
        .max(px - edge_x)
        .max(top_y - py)
        .max(py - cy);
    let dx = px - cx;
    let dy = py - cy;
    let d_arc = ear - (dx * dx + dy * dy).sqrt();
    d_box.max(d_arc)
}

/// Right concave notch ear in `[edge_x, edge_x + ear] x [top_y, top_y + ear]`.
#[inline]
fn sd_notch_ear_right(px: f32, py: f32, edge_x: f32, top_y: f32, ear: f32) -> f32 {
    let cx = edge_x + ear;
    let cy = top_y + ear;
    let d_box = (edge_x - px)
        .max(px - cx)
        .max(top_y - py)
        .max(py - cy);
    let dx = px - cx;
    let dy = py - cy;
    let d_arc = ear - (dx * dx + dy * dy).sqrt();
    d_box.max(d_arc)
}

/// Reusable per-window scratch buffers for zero-allocation half-res blur & compositing.
pub struct GlassScratch {
    pub half_w: usize,
    pub half_h: usize,
    /// Interleaved RGB (`[r, g, b, ...]`) at half resolution (post-blur).
    pub blur_rgb: Vec<u8>,
    /// Intermediate ping-pong buffer for separable horizontal/vertical box passes.
    pub temp_rgb: Vec<u8>,
    /// Fingerprint hash of the last captured raw desktop pixels.
    pub last_capture_hash: u64,
    /// Last blur radius (half-res integer pixels) baked into `blur_rgb`.
    pub last_blur_r: usize,
    /// True once `blur_rgb` holds valid blurred backdrop data.
    pub has_valid_blur: bool,
}

impl Default for GlassScratch {
    fn default() -> Self {
        Self {
            half_w: 0,
            half_h: 0,
            blur_rgb: Vec::new(),
            temp_rgb: Vec::new(),
            last_capture_hash: 0,
            last_blur_r: usize::MAX,
            has_valid_blur: false,
        }
    }
}

impl GlassScratch {
    pub fn release(&mut self) {
        self.blur_rgb.clear();
        self.blur_rgb.shrink_to_fit();
        self.temp_rgb.clear();
        self.temp_rgb.shrink_to_fit();
        self.half_w = 0;
        self.half_h = 0;
        self.last_capture_hash = 0;
        self.last_blur_r = usize::MAX;
        self.has_valid_blur = false;
    }

    /// Fast sparse FNV-1a fingerprint over the captured desktop BGRA buffer (every 12px)
    /// so stationary desktops skip blur & recomposite with <5µs overhead.
    pub fn compute_capture_hash(raw: &[BgraPixel], cap_w: usize, cap_h: usize) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let step_y = 12usize.max(cap_h / 24);
        let step_x = 12usize.max(cap_w / 32);
        let mut y = 0;
        while y < cap_h {
            let row = y * cap_w;
            let mut x = 0;
            while x < cap_w {
                let p = raw[row + x];
                let v = (p.red as u64) | ((p.green as u64) << 8) | ((p.blue as u64) << 16);
                h ^= v;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
                x += step_x;
            }
            y += step_y;
        }
        h
    }

    /// Downsample `raw` (`cap_w x cap_h`) by 2x and run a 3-pass separable sliding-window box blur
    /// (smooth Gaussian approximation, O(N) independent of radius).
    pub fn build_blur_from_raw(
        &mut self,
        raw: &[BgraPixel],
        cap_w: usize,
        cap_h: usize,
        blur_radius_half: usize,
    ) {
        let hw = (cap_w + 1) / 2;
        let hh = (cap_h + 1) / 2;
        let len = hw * hh * 3;
        if self.blur_rgb.len() != len {
            self.blur_rgb.resize(len, 0);
            self.temp_rgb.resize(len, 0);
        }
        self.half_w = hw;
        self.half_h = hh;

        // 2x2 box downsample raw BGRA -> blur_rgb
        for hy in 0..hh {
            let sy0 = (hy * 2).min(cap_h - 1);
            let sy1 = (sy0 + 1).min(cap_h - 1);
            let r0 = sy0 * cap_w;
            let r1 = sy1 * cap_w;
            let dst_row = hy * hw * 3;
            for hx in 0..hw {
                let sx0 = (hx * 2).min(cap_w - 1);
                let sx1 = (sx0 + 1).min(cap_w - 1);
                let p00 = raw[r0 + sx0];
                let p10 = raw[r0 + sx1];
                let p01 = raw[r1 + sx0];
                let p11 = raw[r1 + sx1];
                let d = dst_row + hx * 3;
                self.blur_rgb[d] =
                    ((p00.red as u16 + p10.red as u16 + p01.red as u16 + p11.red as u16 + 2) >> 2)
                        as u8;
                self.blur_rgb[d + 1] =
                    ((p00.green as u16 + p10.green as u16 + p01.green as u16 + p11.green as u16 + 2)
                        >> 2) as u8;
                self.blur_rgb[d + 2] =
                    ((p00.blue as u16 + p10.blue as u16 + p01.blue as u16 + p11.blue as u16 + 2)
                        >> 2) as u8;
            }
        }

        let r = blur_radius_half.clamp(1, 24);
        // 3 separable passes -> silky smooth Gaussian kernel with zero directional banding
        for _ in 0..3 {
            box_blur_h(&self.blur_rgb, &mut self.temp_rgb, hw, hh, r);
            box_blur_v(&self.temp_rgb, &mut self.blur_rgb, hw, hh, r);
        }

        self.last_blur_r = blur_radius_half;
        self.has_valid_blur = true;
    }

    /// Graceful fallback backdrop when desktop capture is unavailable: synthesizes a luminous
    /// studio crystal atmospheric gradient so Liquid Glass never renders flat or black.
    pub fn build_fallback_backdrop(&mut self, cap_w: usize, cap_h: usize, style: i32) {
        let hw = ((cap_w + 1) / 2).max(2);
        let hh = ((cap_h + 1) / 2).max(2);
        let len = hw * hh * 3;
        if self.blur_rgb.len() != len {
            self.blur_rgb.resize(len, 0);
        }
        self.half_w = hw;
        self.half_h = hh;
        let inv_w = 1.0 / (hw - 1) as f32;
        let inv_h = 1.0 / (hh - 1) as f32;

        for y in 0..hh {
            let fy = y as f32 * inv_h;
            let row = y * hw * 3;
            for x in 0..hw {
                let fx = x as f32 * inv_w;
                let (r, g, b) = match style {
                    1 => (
                        26.0 + 18.0 * (1.0 - fy) + 10.0 * fx,
                        32.0 + 22.0 * (1.0 - fy) + 12.0 * (1.0 - fx),
                        48.0 + 28.0 * (1.0 - fy) + 18.0 * fx,
                    ),
                    2 => (
                        44.0 + 38.0 * (1.0 - fx) + 22.0 * (1.0 - fy),
                        76.0 + 48.0 * (1.0 - fy) + 20.0 * fx,
                        126.0 + 52.0 * fx + 26.0 * (1.0 - fy),
                    ),
                    _ => (
                        58.0 + 34.0 * (1.0 - fy) + 24.0 * fx,
                        72.0 + 36.0 * (1.0 - fy) + 26.0 * (1.0 - fx),
                        102.0 + 44.0 * (1.0 - fy) + 24.0 * fx,
                    ),
                };
                let d = row + x * 3;
                self.blur_rgb[d] = r.clamp(0.0, 255.0) as u8;
                self.blur_rgb[d + 1] = g.clamp(0.0, 255.0) as u8;
                self.blur_rgb[d + 2] = b.clamp(0.0, 255.0) as u8;
            }
        }
        self.has_valid_blur = true;
    }
}

fn box_blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let diam = (r * 2 + 1) as u32;
    let inv = ((1u32 << 16) + diam / 2) / diam;
    let max_x = (w - 1) as isize;

    for y in 0..h {
        let row = y * w * 3;
        let mut sr: u32 = 0;
        let mut sg: u32 = 0;
        let mut sb: u32 = 0;

        for dx in -(r as isize)..=(r as isize) {
            let sx = dx.clamp(0, max_x) as usize;
            let idx = row + sx * 3;
            sr += src[idx] as u32;
            sg += src[idx + 1] as u32;
            sb += src[idx + 2] as u32;
        }

        for x in 0..w {
            let d = row + x * 3;
            dst[d] = ((sr * inv) >> 16).min(255) as u8;
            dst[d + 1] = ((sg * inv) >> 16).min(255) as u8;
            dst[d + 2] = ((sb * inv) >> 16).min(255) as u8;

            let rem_x = (x as isize - r as isize).clamp(0, max_x) as usize;
            let add_x = (x as isize + r as isize + 1).clamp(0, max_x) as usize;
            let ri = row + rem_x * 3;
            let ai = row + add_x * 3;
            sr = sr + src[ai] as u32 - src[ri] as u32;
            sg = sg + src[ai + 1] as u32 - src[ri + 1] as u32;
            sb = sb + src[ai + 2] as u32 - src[ri + 2] as u32;
        }
    }
}

fn box_blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let diam = (r * 2 + 1) as u32;
    let inv = ((1u32 << 16) + diam / 2) / diam;
    let max_y = (h - 1) as isize;
    let stride = w * 3;

    for x in 0..w {
        let col = x * 3;
        let mut sr: u32 = 0;
        let mut sg: u32 = 0;
        let mut sb: u32 = 0;

        for dy in -(r as isize)..=(r as isize) {
            let sy = dy.clamp(0, max_y) as usize;
            let idx = sy * stride + col;
            sr += src[idx] as u32;
            sg += src[idx + 1] as u32;
            sb += src[idx + 2] as u32;
        }

        for y in 0..h {
            let d = y * stride + col;
            dst[d] = ((sr * inv) >> 16).min(255) as u8;
            dst[d + 1] = ((sg * inv) >> 16).min(255) as u8;
            dst[d + 2] = ((sb * inv) >> 16).min(255) as u8;

            let rem_y = (y as isize - r as isize).clamp(0, max_y) as usize;
            let add_y = (y as isize + r as isize + 1).clamp(0, max_y) as usize;
            let ri = rem_y * stride + col;
            let ai = add_y * stride + col;
            sr = sr + src[ai] as u32 - src[ri] as u32;
            sg = sg + src[ai + 1] as u32 - src[ri + 1] as u32;
            sb = sb + src[ai + 2] as u32 - src[ri + 2] as u32;
        }
    }
}

/// Bilinear sample from half-res blurred RGB buffer at full-res capture coordinates `(fx, fy)`.
#[inline]
fn sample_blur_rgb(blur: &[u8], hw: usize, hh: usize, fx: f32, fy: f32) -> (f32, f32, f32) {
    let max_x = (hw - 1) as f32;
    let max_y = (hh - 1) as f32;
    let hx = (fx * 0.5).clamp(0.0, max_x);
    let hy = (fy * 0.5).clamp(0.0, max_y);
    let x0 = hx as usize;
    let y0 = hy as usize;
    let x1 = (x0 + 1).min(hw - 1);
    let y1 = (y0 + 1).min(hh - 1);
    let tx = hx - x0 as f32;
    let ty = hy - y0 as f32;

    let i00 = (y0 * hw + x0) * 3;
    let i10 = (y0 * hw + x1) * 3;
    let i01 = (y1 * hw + x0) * 3;
    let i11 = (y1 * hw + x1) * 3;

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let r = blur[i00] as f32 * w00
        + blur[i10] as f32 * w10
        + blur[i01] as f32 * w01
        + blur[i11] as f32 * w11;
    let g = blur[i00 + 1] as f32 * w00
        + blur[i10 + 1] as f32 * w10
        + blur[i01 + 1] as f32 * w01
        + blur[i11 + 1] as f32 * w11;
    let b = blur[i00 + 2] as f32 * w00
        + blur[i10 + 2] as f32 * w10
        + blur[i01 + 2] as f32 * w01
        + blur[i11 + 2] as f32 * w11;
    (r, g, b)
}

/// Bilinear sample from sharp full-res capture BGRA buffer (used to add crisp optical edge lensing).
#[inline]
fn sample_raw_rgb(raw: &[BgraPixel], cw: usize, ch: usize, fx: f32, fy: f32) -> (f32, f32, f32) {
    let max_x = (cw - 1) as f32;
    let max_y = (ch - 1) as f32;
    let cx = fx.clamp(0.0, max_x);
    let cy = fy.clamp(0.0, max_y);
    let x0 = cx as usize;
    let y0 = cy as usize;
    let x1 = (x0 + 1).min(cw - 1);
    let y1 = (y0 + 1).min(ch - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;

    let p00 = raw[y0 * cw + x0];
    let p10 = raw[y0 * cw + x1];
    let p01 = raw[y1 * cw + x0];
    let p11 = raw[y1 * cw + x1];

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let r = p00.red as f32 * w00
        + p10.red as f32 * w10
        + p01.red as f32 * w01
        + p11.red as f32 * w11;
    let g = p00.green as f32 * w00
        + p10.green as f32 * w10
        + p01.green as f32 * w01
        + p11.green as f32 * w11;
    let b = p00.blue as f32 * w00
        + p10.blue as f32 * w10
        + p01.blue as f32 * w01
        + p11.blue as f32 * w11;
    (r, g, b)
}

/// Composite Liquid Glass backdrop + Slint UI pixels (`ui_buf`) into `dst_dib`.
///
/// Pixels outside the analytical glass SDF copy `ui_buf` verbatim so protruding elements
/// (such as magnified Dock icons or floating tooltips) stay 100% crisp with zero glass halo.
#[allow(clippy::too_many_arguments)]
pub fn composite_liquid_glass(
    dst_dib: &mut [BgraPixel],
    ui_buf: &[BgraPixel],
    phys_w: usize,
    phys_h: usize,
    scale_factor: f32,
    shape: &GlassWindowShape,
    cfg: &GlassConfig,
    scratch: &GlassScratch,
    raw_cap: Option<(&[BgraPixel], usize, usize, i32)>,
    cursor_logical: Option<(f32, f32)>,
) {
    let total = phys_w * phys_h;
    if dst_dib.len() < total || ui_buf.len() < total {
        return;
    }

    let Some((b_min_x, b_min_y, b_max_x, b_max_y)) = shape.logical_bounds() else {
        dst_dib[..total].copy_from_slice(&ui_buf[..total]);
        return;
    };
    if !scratch.has_valid_blur || scratch.half_w < 2 || scratch.half_h < 2 {
        dst_dib[..total].copy_from_slice(&ui_buf[..total]);
        return;
    }

    let sf = scale_factor.max(0.5);
    let inv_sf = 1.0 / sf;
    let overall_op = shape.overall_opacity();
    if overall_op <= 0.005 {
        dst_dib[..total].copy_from_slice(&ui_buf[..total]);
        return;
    }

    // Copy entire UI buffer first (fast memcpy); pixels inside the glass bbox get glass composited underneath.
    // This guarantees all elements outside the glass shell (Dock magnified icons, hover tooltips, etc.) are untouched!
    dst_dib[..total].copy_from_slice(&ui_buf[..total]);

    let min_px = ((b_min_x * sf).floor() as i32).clamp(0, phys_w as i32) as usize;
    let max_px = ((b_max_x * sf).ceil() as i32).clamp(0, phys_w as i32) as usize;
    let min_py = ((b_min_y * sf).floor() as i32).clamp(0, phys_h as i32) as usize;
    let max_py = ((b_max_y * sf).ceil() as i32).clamp(0, phys_h as i32) as usize;
    if min_px >= max_px || min_py >= max_py {
        return;
    }

    let (top_y, span_h) = shape.vertical_span();
    let inv_span_h = 1.0 / span_h.max(1.0);
    let rim_w = (8.5_f32).min(shape.min_dimension() * 0.35).max(3.0);
    let inv_rim_w = 1.0 / rim_w;

    // Optical material parameters by style (0=Crystal, 1=Smoked, 2=Aurora)
    let (sat_boost, max_luma, min_luma, tint_r, tint_g, tint_b, rim_tint_r, rim_tint_g, rim_tint_b) =
        match cfg.style {
            // 1: Smoked Obsidian Glass (deeper dark crystal with dramatic silver Fresnel rim)
            1 => (1.38_f32, 0.30_f32, 0.07_f32, 18.0_f32, 24.0_f32, 36.0_f32, 232.0, 242.0, 255.0),
            // 2: Aurora Crystal (cool glacial sapphire-cyan translucency + icy rim)
            2 => (1.62_f32, 0.42_f32, 0.14_f32, 82.0_f32, 138.0_f32, 205.0_f32, 210.0, 242.0, 255.0),
            // 0: Apple Liquid Crystal (luminous frosted clear crystal with vibrant backdrop bleed)
            _ => (1.58_f32, 0.37_f32, 0.15_f32, 178.0_f32, 198.0_f32, 224.0_f32, 255.0, 255.0, 255.0),
        };

    let refr_px = cfg.refraction.clamp(0.0, 1.0) * 14.5 * sf;
    let ca_px = cfg.refraction.clamp(0.0, 1.0) * 2.4 * sf;
    let frost_amt = cfg.frost.clamp(0.0, 1.0);
    let spec_amt = cfg.specular.clamp(0.0, 1.0);
    let aa_width = 0.75 * inv_sf; // 1.5 physical px smooth antialiasing

    // Overhead studio light vector (top-left, matching Apple Liquid Glass)
    const LIGHT_X: f32 = -0.4472;
    const LIGHT_Y: f32 = -0.8944;

    let cap_margin = raw_cap.map(|(_, _, _, m)| m as f32).unwrap_or(0.0);
    let blur = &scratch.blur_rgb;
    let hw = scratch.half_w;
    let hh = scratch.half_h;

    for py in min_py..max_py {
        let ly = (py as f32 + 0.5) * inv_sf;
        let fy_base = py as f32 + cap_margin;
        let v_norm = ((ly - top_y) * inv_span_h).clamp(0.0, 1.0);
        // Subtle convex glass dome reflection on upper 42% of surface
        let dome_sheen = ((1.0 - v_norm * 2.35).max(0.0)).powi(2) * (14.0 + 14.0 * spec_amt);

        let row_off = py * phys_w;
        for px in min_px..max_px {
            let lx = (px as f32 + 0.5) * inv_sf;
            let (d, local_a) = shape.eval_sdf(lx, ly);

            // Fast reject outside antialiasing halo
            if d >= aa_width {
                continue;
            }

            let cov = ((aa_width - d) / (2.0 * aa_width)).clamp(0.0, 1.0);
            let ga = cov * local_a * overall_op;
            if ga <= 0.004 {
                continue;
            }

            let depth = (-d).max(0.0); // distance inward from boundary in logical px
            let fx_base = px as f32 + cap_margin;

            let (mut r, mut g, mut b, bevel_add_r, bevel_add_g, bevel_add_b, bevel_mul) =
                if depth < rim_w {
                    // ─── CURVED BEVEL ZONE: exact gradient normal + Snell lens refraction + chromatic prism ───
                    let gx = shape.eval_sdf(lx + 0.55, ly).0 - shape.eval_sdf(lx - 0.55, ly).0;
                    let gy = shape.eval_sdf(lx, ly + 0.55).0 - shape.eval_sdf(lx, ly - 0.55).0;
                    let glen = (gx * gx + gy * gy).sqrt().max(1e-4);
                    let nx = gx / glen; // outward normal
                    let ny = gy / glen;

                    let t = (depth * inv_rim_w).clamp(0.0, 1.0);
                    let one_m_t = 1.0 - t;
                    // Smooth squircle/convex bevel slope (steep at edge, flat at interior)
                    let slope = one_m_t * one_m_t;

                    // Snell lens displacement bending rays inward across the thick curved rim
                    let bend = refr_px * slope * (1.0 + 0.30 * one_m_t);
                    let dx = -nx * bend;
                    let dy = -ny * bend;

                    // Sample blurred backdrop with subtle RGB chromatic dispersion along rim
                    let (br, bg, bb) = if ca_px > 0.15 && slope > 0.04 {
                        let ca_off = ca_px * slope;
                        let (rr, _, _) =
                            sample_blur_rgb(blur, hw, hh, fx_base + dx - nx * ca_off, fy_base + dy - ny * ca_off);
                        let (_, gg, _) = sample_blur_rgb(blur, hw, hh, fx_base + dx, fy_base + dy);
                        let (_, _, bl) =
                            sample_blur_rgb(blur, hw, hh, fx_base + dx + nx * ca_off, fy_base + dy + ny * ca_off);
                        (rr, gg, bl)
                    } else {
                        sample_blur_rgb(blur, hw, hh, fx_base + dx, fy_base + dy)
                    };

                    // Mix a crisp optically-lensed edge highlight from raw desktop capture near outermost curved lip
                    let (sr, sg, sb) = if let Some((raw, cw, ch, _)) = raw_cap {
                        let crisp_mix = (0.34 * slope * cfg.refraction).clamp(0.0, 0.42);
                        if crisp_mix > 0.02 {
                            let (rr, rg, rb) =
                                sample_raw_rgb(raw, cw, ch, fx_base + dx * 1.18, fy_base + dy * 1.18);
                            (
                                br + (rr - br) * crisp_mix,
                                bg + (rg - bg) * crisp_mix,
                                bb + (rb - bb) * crisp_mix,
                            )
                        } else {
                            (br, bg, bb)
                        }
                    } else {
                        (br, bg, bb)
                    };

                    // ─── 3D CHAMFERED CRYSTAL BEZEL & FRESNEL SPECULAR LIGHTING ───
                    // Light hits top/left inner curve (dot(N, L) > 0) strongly, bottom/right gets caustic bounce
                    let ndotl = nx * LIGHT_X + ny * LIGHT_Y;
                    let top_spec = ndotl.max(0.0);
                    let bot_caustic = (-ndotl).max(0.0);

                    // [A] Razor-sharp thin outer specular lip (~0.0..1.35 logical px)
                    let lip = (1.0 - ((depth - 0.65).abs() / 0.72)).clamp(0.0, 1.0);
                    let lip_pow = lip * lip;

                    // [B] Slim pearlescent crystal bevel body (~0.0..2.8 logical px)
                    let bevel_band = (1.0 - ((depth - 1.35).abs() / 1.45)).clamp(0.0, 1.0);

                    // [C] Subtle outer dark contact hairline (~0.0..0.65 logical px)
                    let contact = (1.0 - (depth / 0.65)).clamp(0.0, 1.0);

                    // [D] Subtle inner refraction depth groove (~1.4..5.0 logical px)
                    let groove = (1.0 - ((depth - 3.2).abs() / 1.8)).clamp(0.0, 1.0);

                    // [E] Dynamic cursor specular glint gliding along the top rim
                    let cursor_glint = if let Some((cx, cy)) = cursor_logical {
                        let dcx = lx - cx;
                        let dcy = (ly - cy) * 0.65;
                        let dist2 = dcx * dcx + dcy * dcy;
                        let prox = (1.0 - dist2 / (105.0 * 105.0)).clamp(0.0, 1.0);
                        prox * prox * (lip * 0.75 + bevel_band * 0.35) * 0.50
                    } else {
                        0.0
                    };

                    let spec_intensity = spec_amt
                        * (lip_pow * (0.28 + 0.62 * top_spec + 0.32 * bot_caustic)
                            + bevel_band * (0.05 + 0.16 * top_spec + 0.10 * bot_caustic)
                            + cursor_glint);

                    // Subtle chromatic edge shimmer on high-specular curved lip
                    let prism = cfg.refraction * spec_amt * lip_pow * 0.12;
                    let add_r = rim_tint_r * spec_intensity + prism * (nx.max(0.0) * 140.0);
                    let add_g = rim_tint_g * spec_intensity + prism * (ny.abs() * 75.0);
                    let add_b = rim_tint_b * spec_intensity + prism * ((-nx).max(0.0) * 185.0 + 45.0);

                    let mul = 1.0 - contact * 0.22 - groove * (0.09 * spec_amt);
                    (sr, sg, sb, add_r, add_g, add_b, mul)
                } else {
                    // ─── FAST INTERIOR PATH: 1 bilinear blur tap, zero finite-difference SDF calls ───
                    let (br, bg, bb) = sample_blur_rgb(blur, hw, hh, fx_base, fy_base);
                    (br, bg, bb, 0.0, 0.0, 0.0, 1.0)
                };

            // ─── COLOR VIBRANCY (SATURATION BOOST) ───
            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b) * (1.0 / 255.0);
            let gray = luma * 255.0;
            r = gray + (r - gray) * sat_boost;
            g = gray + (g - gray) * sat_boost;
            b = gray + (b - gray) * sat_boost;

            // ─── ADAPTIVE CONTRAST TONE-MAPPING (100% legible over pitch-black OR pure-white windows!) ───
            // Smoothly compresses blindingly bright backgrounds while lifting pitch-black backgrounds
            // into luminous crystal — preserving wallpaper hues & saturation.
            let target_luma = if luma > max_luma {
                // Soft knee compression above max_luma
                let excess = luma - max_luma;
                max_luma + excess * 0.22
            } else if luma < min_luma {
                min_luma + (luma - min_luma) * 0.45
            } else {
                luma
            };
            let luma_scale = if luma > 0.008 {
                (target_luma / luma).clamp(0.32, 2.4)
            } else {
                1.0
            };
            r *= luma_scale;
            g *= luma_scale;
            b *= luma_scale;

            // If pixel was near-black, add gentle crystal ambient lift so it visibly reads as translucent glass
            if luma < min_luma {
                let lift = (min_luma - luma) * 255.0 * (0.45 + 0.35 * frost_amt);
                r += lift * (tint_r / 255.0);
                g += lift * (tint_g / 255.0);
                b += lift * (tint_b / 255.0);
            }

            // ─── FROST WASH + DOME SHEEN + 3D BEVEL SPECULAR ───
            // In Crystal mode, keep a subtle smoky-crystal base contrast film (especially over bright screens)
            let dark_anchor = match cfg.style {
                1 => 0.36 + 0.22 * frost_amt,
                2 => 0.20 + 0.16 * frost_amt,
                _ => (0.16 + 0.22 * luma) * (0.58 + 0.42 * frost_amt),
            };
            r = r * (1.0 - dark_anchor) + 12.0 * dark_anchor;
            g = g * (1.0 - dark_anchor) + 16.0 * dark_anchor;
            b = b * (1.0 - dark_anchor) + 26.0 * dark_anchor;

            let frost_mix = 0.06 + 0.16 * frost_amt;
            r = r * (1.0 - frost_mix) + tint_r * frost_mix;
            g = g * (1.0 - frost_mix) + tint_g * frost_mix;
            b = b * (1.0 - frost_mix) + tint_b * frost_mix;

            r = (r * bevel_mul + dome_sheen + bevel_add_r).clamp(0.0, 255.0);
            g = (g * bevel_mul + dome_sheen * 1.03 + bevel_add_g).clamp(0.0, 255.0);
            b = (b * bevel_mul + dome_sheen * 1.08 + bevel_add_b).clamp(0.0, 255.0);

            // Premultiply glass by exact antialiased coverage `ga`
            let g_r = (r * ga + 0.5) as u32;
            let g_g = (g * ga + 0.5) as u32;
            let g_b = (b * ga + 0.5) as u32;
            let g_a = (ga * 255.0 + 0.5) as u32;

            // Porter-Duff SRC_OVER: Slint premultiplied UI (`u`) OVER Liquid Glass (`g`)
            let idx = row_off + px;
            let u = ui_buf[idx];
            let inv_ua = (255 - u.alpha) as u32;
            let out_a = (u.alpha as u32 + ((g_a * inv_ua + 127) / 255)).min(255) as u8;
            let out_r = (u.red as u32 + ((g_r * inv_ua + 127) / 255)).min(out_a as u32) as u8;
            let out_g = (u.green as u32 + ((g_g * inv_ua + 127) / 255)).min(out_a as u32) as u8;
            let out_b = (u.blue as u32 + ((g_b * inv_ua + 127) / 255)).min(out_a as u32) as u8;

            dst_dib[idx] = BgraPixel {
                blue: out_b,
                green: out_g,
                red: out_r,
                alpha: out_a,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_box_sdf_signs_and_edges() {
        let d_center = sd_rounded_box(50.0, 20.0, 0.0, 0.0, 100.0, 40.0, 20.0, 20.0);
        assert!(d_center < -19.0, "center should be deeply inside: {d_center}");

        let d_top_mid = sd_rounded_box(50.0, 0.0, 0.0, 0.0, 100.0, 40.0, 20.0, 20.0);
        assert!(d_top_mid.abs() < 0.01, "top edge should be ~0: {d_top_mid}");

        let d_corner = sd_rounded_box(0.0, 0.0, 0.0, 0.0, 100.0, 40.0, 20.0, 20.0);
        assert!(d_corner > 8.0, "rounded corner exterior should be positive: {d_corner}");
    }

    #[test]
    fn chamfer_and_trapezoid_sdf_signs() {
        assert!(sd_chamfer_box(50.0, 20.0, 0.0, 0.0, 100.0, 40.0, 10.0) < -10.0);
        assert!(sd_chamfer_box(0.0, 0.0, 0.0, 0.0, 100.0, 40.0, 10.0) > 5.0);

        assert!(sd_trapezoid(50.0, 20.0, 0.0, 0.0, 100.0, 40.0, 14.0) < -10.0);
        assert!(sd_trapezoid(2.0, 39.0, 0.0, 0.0, 100.0, 40.0, 14.0) > 5.0);
    }

    #[test]
    fn composite_preserves_premultiplied_alpha_invariant() {
        let w = 64;
        let h = 32;
        let ui = vec![
            BgraPixel {
                blue: 20,
                green: 24,
                red: 30,
                alpha: 40,
            };
            w * h
        ];
        let mut dst = vec![BgraPixel::default(); w * h];
        let mut scratch = GlassScratch::default();
        scratch.build_fallback_backdrop(w, h, 0);

        let shape = GlassWindowShape::RoundedRect {
            x: 4.0,
            y: 4.0,
            w: 56.0,
            h: 24.0,
            radius_top: 12.0,
            radius_bottom: 12.0,
            opacity: 1.0,
        };
        let cfg = GlassConfig {
            enabled: true,
            ..Default::default()
        };

        composite_liquid_glass(&mut dst, &ui, w, h, 1.0, &shape, &cfg, &scratch, None, Some((32.0, 10.0)));

        for p in &dst {
            assert!(p.red <= p.alpha && p.green <= p.alpha && p.blue <= p.alpha);
        }
        // Center pixel should be opaque glass composite
        let center = dst[(h / 2) * w + (w / 2)];
        assert_eq!(center.alpha, 255);
    }

    #[test]
    fn adaptive_contrast_and_dyi_island_bridges_work_cleanly() {
        let w = 160;
        let h = 64;
        // Pure-white desktop capture behind DYI island
        let raw_white = vec![
            BgraPixel {
                blue: 255,
                green: 255,
                red: 255,
                alpha: 255,
            };
            (w + 32) * (h + 32)
        ];
        let mut scratch = GlassScratch::default();
        let h1 = GlassScratch::compute_capture_hash(&raw_white, w + 32, h + 32);
        scratch.build_blur_from_raw(&raw_white, w + 32, h + 32, 4);
        assert!(scratch.has_valid_blur);
        assert_ne!(h1, 0);

        let ui = vec![BgraPixel::default(); w * h];
        let mut dst = vec![BgraPixel::default(); w * h];
        let shape = GlassWindowShape::DyiIsland {
            body_kind: 0,
            main_x: 40.0,
            main_y: 12.0,
            main_w: 80.0,
            main_h: 40.0,
            radius_top: 20.0,
            radius_bottom: 20.0,
            ear_size: 0.0,
            chamfer: 0.0,
            trap_slant: 0.0,
            split_left: 1.0,
            sat_l_x: 6.0,
            sat_l_y: 12.0,
            sat_l_w: 28.0,
            sat_l_h: 40.0,
            bridge_l_x: 28.0,
            bridge_l_y: 24.0,
            bridge_l_w: 18.0,
            bridge_l_h: 16.0,
            bridge_l_opacity: 0.85,
            split_right: 0.0,
            sat_r_x: 0.0,
            sat_r_y: 0.0,
            sat_r_w: 0.0,
            sat_r_h: 0.0,
            bridge_r_x: 0.0,
            bridge_r_y: 0.0,
            bridge_r_w: 0.0,
            bridge_r_h: 0.0,
            bridge_r_opacity: 0.0,
            opacity: 1.0,
        };
        let cfg = GlassConfig {
            enabled: true,
            ..Default::default()
        };

        composite_liquid_glass(
            &mut dst,
            &ui,
            w,
            h,
            1.0,
            &shape,
            &cfg,
            &scratch,
            Some((&raw_white, w + 32, h + 32, 16)),
            None,
        );

        // Interior over pure-white screen should be tone-mapped dark enough for crisp white text
        let center = dst[32 * w + 80];
        assert_eq!(center.alpha, 255);
        assert!(center.red < 160 && center.green < 165, "expected legible glass interior, got {:?}", center);

        // Left satellite should also be rendered
        let sat_center = dst[32 * w + 20];
        assert_eq!(sat_center.alpha, 255);

        // Outside the island must remain fully transparent (click-through preserved)
        assert_eq!(dst[0].alpha, 0);
    }
}
