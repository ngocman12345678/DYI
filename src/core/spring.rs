/// Pure Rust damped harmonic oscillator (Spring Physics Engine).
/// Sub-stepped for unconditional numerical stability at high stiffness or lag spikes.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

impl SpringParams {
    /// Crisp, responsive Apple Dynamic Island feel.
    pub const APPLE_SNAPPY: Self = Self {
        stiffness: 320.0,
        damping: 27.0,
        mass: 0.85,
    };

    /// Expressive, playful overshoot and organic rebound.
    pub const LIQUID_BOUNCY: Self = Self {
        stiffness: 265.0,
        damping: 15.5,
        mass: 0.90,
    };

    /// Smooth, critically-damped glass motion (minimal overshoot).
    pub const GLASS_SMOOTH: Self = Self {
        stiffness: 220.0,
        damping: 28.0,
        mass: 0.85,
    };

    /// Weighted, deliberate slow-morph feel.
    pub const HEAVY_SLOW: Self = Self {
        stiffness: 130.0,
        damping: 19.0,
        mass: 1.45,
    };

    pub fn from_preset_index(idx: i32) -> Self {
        match idx {
            0 => Self::APPLE_SNAPPY,
            1 => Self::LIQUID_BOUNCY,
            2 => Self::GLASS_SMOOTH,
            3 => Self::HEAVY_SLOW,
            _ => Self::APPLE_SNAPPY,
        }
    }

    pub fn sanitized(self) -> Self {
        Self {
            stiffness: self.stiffness.clamp(20.0, 1200.0),
            damping: self.damping.clamp(2.0, 120.0),
            mass: self.mass.clamp(0.15, 5.0),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring {
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Advance spring state by `dt` seconds using fixed-size substeps (max 4ms)
    /// so semi-implicit Euler stays unconditionally stable even on frame drops.
    pub fn step(&mut self, dt: f32, params: SpringParams) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        let p = params.sanitized();
        let clamped_dt = dt.min(0.064);
        const MAX_SUBSTEP: f32 = 0.004;

        let mut remaining = clamped_dt;
        while remaining > 0.0 {
            let h = remaining.min(MAX_SUBSTEP);
            let displacement = self.value - self.target;
            let spring_force = -p.stiffness * displacement;
            let damping_force = -p.damping * self.velocity;
            let acceleration = (spring_force + damping_force) / p.mass;

            // Semi-implicit (symplectic) Euler: update velocity first, then position.
            self.velocity += acceleration * h;
            self.value += self.velocity * h;
            remaining -= h;
        }

        if self.is_settled(0.04, 0.25) {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn is_settled(&self, pos_eps: f32, vel_eps: f32) -> bool {
        (self.value - self.target).abs() <= pos_eps && self.velocity.abs() <= vel_eps
    }

    pub fn energy(&self) -> f32 {
        (self.value - self.target).abs() + self.velocity.abs() * 0.05
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converges_to_target() {
        let mut s = Spring::new(0.0);
        s.set_target(220.0);
        for _ in 0..300 {
            s.step(1.0 / 120.0, SpringParams::APPLE_SNAPPY);
        }
        assert!((s.value - 220.0).abs() < 0.1, "got {}", s.value);
        assert!(s.velocity.abs() < 0.5, "vel {}", s.velocity);
    }

    #[test]
    fn preserves_velocity_on_midflight_retarget() {
        let mut s = Spring::new(0.0);
        s.set_target(400.0);
        for _ in 0..10 {
            s.step(1.0 / 120.0, SpringParams::APPLE_SNAPPY);
        }
        let vel_before = s.velocity;
        assert!(vel_before > 10.0, "expected positive velocity, got {vel_before}");

        // Interrupt mid-flight back to 100.0
        s.set_target(100.0);
        assert_eq!(s.velocity, vel_before);
        s.step(1.0 / 120.0, SpringParams::APPLE_SNAPPY);
        assert!(s.value.is_finite());
    }

    #[test]
    fn stable_at_extreme_stiffness_and_large_dt() {
        let mut s = Spring::new(0.0);
        s.set_target(500.0);
        let extreme = SpringParams {
            stiffness: 1200.0,
            damping: 8.0,
            mass: 0.2,
        };
        for _ in 0..200 {
            s.step(0.05, extreme);
            assert!(s.value.is_finite() && s.velocity.is_finite());
        }
    }
}
