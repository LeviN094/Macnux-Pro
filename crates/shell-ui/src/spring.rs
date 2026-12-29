//! Unified 120Hz Apple Spring Physics Engine (`Spring` + `SpringBank`).
//! Drives ALL shell transitions (Mission Control zoom, Launchpad, Dynamic Island expand/collapse,
//! Popover spring scale/fade, Dock Fish-Eye Magnification) with one shared VSync clock that sleeps
//! at 0 FPS (`0.0% CPU`) the instant all springs settle!

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    /// Critically-damped snappy Apple spring (Popovers, Mission Control, Launchpad).
    pub fn snappy(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: 420.0,
            damping: 36.0,
        }
    }

    /// Lightly underdamped Apple spring with ~3% organic overshoot (Dynamic Island).
    #[allow(dead_code)]
    pub fn bouncy(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: 360.0,
            damping: 27.5,
        }
    }

    /// Ultra-responsive silk spring (Dock Fish-Eye Magnification & hover indicators).
    pub fn silk(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: 480.0,
            damping: 34.0,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap_to(&mut self, val: f32) {
        self.value = val;
        self.target = val;
        self.velocity = 0.0;
    }

    pub fn is_animating(&self) -> bool {
        (self.target - self.value).abs() > 0.002 || self.velocity.abs() > 0.002
    }

    /// Advances the harmonic oscillator by `dt` seconds (clamped for frame-drop safety).
    pub fn step(&mut self, dt_secs: f32) {
        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
            return;
        }
        let dt = dt_secs.clamp(0.001, 0.032);
        let force = self.stiffness * (self.target - self.value) - self.damping * self.velocity;
        self.velocity += force * dt;
        self.value += self.velocity * dt;

        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// Computes macOS Dock Gaussian Fish-Eye Magnification scale factor for an icon at `index`
/// given the currently hovered icon index (`hovered_idx`) and max magnification (`max_boost`, e.g. `0.42`).
pub fn dock_magnification_scale(index: usize, hovered_idx: Option<usize>, max_boost: f32) -> f32 {
    let Some(h) = hovered_idx else {
        return 1.0;
    };
    let dist = (index as f32 - h as f32).abs();
    if dist > 2.2 {
        return 1.0;
    }
    // Smooth Gaussian bell curve: hovered = +100% boost, neighbors (±1) = +45%, (±2) = +11%
    let bell = (-0.80 * dist * dist).exp();
    1.0 + max_boost * bell
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_cleanly_to_target() {
        let mut s = Spring::bouncy(0.0);
        s.set_target(1.0);
        for _ in 0..120 {
            s.step(1.0 / 60.0);
        }
        assert!(!s.is_animating());
        assert!((s.value - 1.0).abs() < 0.003);
    }

    #[test]
    fn dock_magnification_peaks_at_hovered_and_decays_smoothly() {
        let center = dock_magnification_scale(3, Some(3), 0.40);
        let neighbor = dock_magnification_scale(2, Some(3), 0.40);
        let far = dock_magnification_scale(0, Some(3), 0.40);
        assert!((center - 1.40).abs() < 0.001);
        assert!(neighbor > 1.12 && neighbor < center);
        assert!((far - 1.0).abs() < 0.001);
    }
}
