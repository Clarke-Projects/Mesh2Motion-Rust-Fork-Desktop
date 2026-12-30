//! Shared snapshot sequence numeric policy; actual storage and lifecycle
//! remain in their originating webview. This deliberately preserves the
//! original saturation at MAX_SAFE_INTEGER, not a new replay policy.
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

pub fn recover_sequence(observed: f64) -> f64 {
    if (0.0..=MAX_SAFE).contains(&observed) && observed.trunc() == observed {
        observed
    } else {
        0.0
    }
}

pub fn advance_sequence(current: f64) -> f64 {
    if current < MAX_SAFE {
        current + 1.0
    } else {
        current
    }
}
