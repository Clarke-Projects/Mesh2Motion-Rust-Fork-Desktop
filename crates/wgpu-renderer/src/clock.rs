//! Bounded frame pacing and failure guarding, independent of any surface.

use std::time::{Duration, Instant};

use crate::RendererError;

/// Caps presentation rate so a native surface never spins faster than needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameClock {
    min_interval: Duration,
    last_frame: Option<Instant>,
}

impl FrameClock {
    pub const MAX_FPS: u32 = 240;

    pub fn new(fps: u32) -> Result<Self, RendererError> {
        if fps == 0 || fps > Self::MAX_FPS {
            return Err(RendererError::InvalidConfig(format!(
                "fps {fps} outside 1..={}",
                Self::MAX_FPS
            )));
        }
        Ok(Self {
            min_interval: Duration::from_micros(1_000_000 / u64::from(fps)),
            last_frame: None,
        })
    }

    pub fn min_interval(&self) -> Duration {
        self.min_interval
    }

    /// True when enough time has elapsed (or no frame has been rendered yet).
    pub fn should_render(&mut self, now: Instant) -> bool {
        match self.last_frame {
            None => {
                self.last_frame = Some(now);
                true
            }
            Some(last) if now.duration_since(last) >= self.min_interval => {
                self.last_frame = Some(now);
                true
            }
            Some(_) => false,
        }
    }

    pub fn reset(&mut self) {
        self.last_frame = None;
    }
}

/// Stops a native render loop after a bounded number of consecutive failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderLoopGuard {
    max_failures: usize,
    consecutive_failures: usize,
    stopped: bool,
}

impl RenderLoopGuard {
    pub fn new(max_failures: usize) -> Result<Self, RendererError> {
        if max_failures == 0 || max_failures > 64 {
            return Err(RendererError::InvalidConfig(format!(
                "max_failures {max_failures} outside 1..=64"
            )));
        }
        Ok(Self {
            max_failures,
            consecutive_failures: 0,
            stopped: false,
        })
    }

    pub fn note_success(&mut self) {
        self.consecutive_failures = 0;
    }

    /// Returns true once the loop must stop.
    pub fn note_failure(&mut self) -> bool {
        if self.stopped {
            return true;
        }
        self.consecutive_failures += 1;
        if self.consecutive_failures >= self.max_failures {
            self.stopped = true;
        }
        self.stopped
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    pub fn failure_count(&self) -> usize {
        self.consecutive_failures
    }

    pub fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.stopped = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_paces_frames_and_resets() {
        let start = Instant::now();
        let mut clock = FrameClock::new(60).unwrap();
        assert!(clock.should_render(start));
        assert!(!clock.should_render(start + Duration::from_millis(8)));
        assert!(clock.should_render(start + Duration::from_millis(17)));
        clock.reset();
        assert!(clock.should_render(start + Duration::from_millis(17)));
    }

    #[test]
    fn clock_rejects_zero_and_excessive_rates() {
        assert!(FrameClock::new(0).is_err());
        assert!(FrameClock::new(FrameClock::MAX_FPS + 1).is_err());
        assert_eq!(
            FrameClock::new(1).unwrap().min_interval(),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn guard_stops_after_bounded_failures_and_success_resets() {
        let mut guard = RenderLoopGuard::new(3).unwrap();
        assert!(!guard.note_failure());
        assert!(!guard.note_failure());
        guard.note_success();
        assert_eq!(guard.failure_count(), 0);
        assert!(!guard.note_failure());
        assert!(!guard.note_failure());
        assert!(guard.note_failure());
        assert!(guard.is_stopped());
        assert!(guard.note_failure());
        guard.reset();
        assert!(!guard.is_stopped());
    }

    #[test]
    fn guard_rejects_invalid_bounds() {
        assert!(RenderLoopGuard::new(0).is_err());
        assert!(RenderLoopGuard::new(65).is_err());
    }
}
