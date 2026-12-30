/// Numeric render failure policy. Actual frame requests/cancellation and renderer
/// context/failure observations stay with the host. No hot-path success crossings.
pub fn advance(count: f64) -> f64 {
    count + 1.
}
pub fn stops(count: f64, maximum: f64) -> bool {
    count >= maximum
}
