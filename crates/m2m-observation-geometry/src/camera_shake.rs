//! Camera shake transition. The caller observes and applies the actual camera;
//! this module owns only the effect state and its deterministic motion.
use crate::Vec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraShakeState {
    pub active: bool,
    pub elapsed: f64,
    pub duration: f64,
    pub intensity: f64,
    pub origin: Vec3,
}

impl CameraShakeState {
    pub fn start(origin: Vec3, intensity: f64, duration: f64) -> Self {
        Self {
            active: true,
            elapsed: 0.0,
            duration,
            intensity,
            origin,
        }
    }

    /// None means inactive: leave the actual camera untouched. A restart
    /// captures the current position, including any previous shake offset.
    pub fn update(&mut self, delta: f64) -> Option<Vec3> {
        if !self.active {
            return None;
        }
        self.elapsed += delta;
        // JavaScript Math.min propagates NaN; Rust f64::min does not.
        // Preserve the original zero-duration/zero-delta transition exactly.
        let ratio = self.elapsed / self.duration;
        let progress = if ratio.is_nan() {
            ratio
        } else {
            ratio.min(1.0)
        };
        if progress >= 1.0 {
            self.active = false;
            return Some(self.origin);
        }
        let strength = self.intensity * (1.0 - progress);
        let t = self.elapsed * 2.0 * std::f64::consts::PI;
        Some([
            self.origin[0] + (t * 3.1).sin() * strength,
            self.origin[1] + (t * 4.7).sin() * strength,
            self.origin[2] + (t * 2.3).sin() * strength,
        ])
    }
}
