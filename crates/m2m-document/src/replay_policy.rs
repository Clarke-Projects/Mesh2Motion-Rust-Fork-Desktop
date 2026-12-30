//! Shared replay admission for the independent native and browser trust
//! boundaries. Each host retains its actual exact ID/watermark storage;
//! all admission/eviction decisions share this pure policy.
pub const MAX_RECENT_REQUEST_IDS: usize = 4096;
pub const MAX_SESSION_WATERMARKS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayRefusal {
    Duplicate,
    Stale,
    Capacity,
}

/// Generic sequence/count domains preserve native u64/usize and browser
/// f64 comparisons exactly; native sequence integers are never narrowed.
pub fn check_replay<N: PartialOrd, C: PartialOrd>(
    seen: bool,
    known_session: bool,
    watermark: N,
    sequence: N,
    distinct_sessions: C,
    max_sessions: C,
) -> Option<ReplayRefusal> {
    if seen {
        return Some(ReplayRefusal::Duplicate);
    }
    if sequence <= watermark {
        return Some(ReplayRefusal::Stale);
    }
    if !known_session && distinct_sessions >= max_sessions {
        return Some(ReplayRefusal::Capacity);
    }
    None
}
pub fn should_evict_oldest<C: PartialEq>(current: C, limit: C) -> bool {
    current == limit
}
pub fn next_browser_sequence(watermark: f64) -> f64 {
    watermark + 1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_replay_precedence_and_native_u64() {
        use ReplayRefusal::*;
        assert_eq!(
            check_replay(true, false, 0u64, 0, 4096usize, 4096),
            Some(Duplicate)
        );
        assert_eq!(
            check_replay(false, false, 0u64, 0, 4096usize, 4096),
            Some(Stale)
        );
        assert_eq!(
            check_replay(false, false, 0u64, 1, 4096usize, 4096),
            Some(Capacity)
        );
        assert_eq!(
            check_replay(false, true, u64::MAX - 1, u64::MAX, 4096usize, 4096),
            None
        );
        assert_eq!(
            check_replay(false, true, u64::MAX, u64::MAX, 4096usize, 4096),
            Some(Stale)
        );
        assert!(!should_evict_oldest(4095usize, 4096));
        assert!(should_evict_oldest(4096usize, 4096));
    }
    #[test]
    fn exact_browser_number_observations() {
        assert_eq!(check_replay(false, true, f64::NAN, 1.0, 2.0, 2.0), None);
        assert_eq!(
            check_replay(false, false, 0.0, f64::NAN, 2.0, 2.0),
            Some(ReplayRefusal::Capacity)
        );
        assert_eq!(
            check_replay(false, true, -0.0, 0.0, 2.0, 2.0),
            Some(ReplayRefusal::Stale)
        );
        assert!(next_browser_sequence(f64::NAN).is_nan());
        assert_eq!(next_browser_sequence(f64::INFINITY), f64::INFINITY);
        assert_eq!(next_browser_sequence(-0.0), 1.0);
        assert!(!should_evict_oldest(2.0, 2.5));
    }
}
