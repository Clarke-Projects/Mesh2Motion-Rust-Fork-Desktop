/// Numeric policy only. The frontend owns its real clock, timers, lifecycle,
/// observation, sink and asynchronous acknowledgement.
pub fn action(now: f64, last: f64, minimum: f64, pending: bool) -> u32 {
    if now - last >= minimum {
        1
    } else if pending {
        0
    } else {
        2
    }
}
pub fn delay(now: f64, last: f64, minimum: f64) -> f64 {
    minimum - (now - last)
}
