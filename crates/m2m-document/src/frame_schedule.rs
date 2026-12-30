//! Shared represented Float32 keyframe schedule for offline animation sampling.
pub const MAX_FRAME_INTERVALS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameScheduleError {
    InvalidDuration,
    InvalidFrameRate,
    UnrepresentableDuration,
    FrameLimit,
}

/// Build strictly increasing represented key times, retaining the positive
/// endpoint exactly once. Source sampling at the exact (unrounded) duration
/// remains the caller's responsibility.
pub fn frame_times(duration: f64, fps: f64) -> Result<Vec<f32>, FrameScheduleError> {
    if !duration.is_finite() || duration < 0.0 {
        return Err(FrameScheduleError::InvalidDuration);
    }
    if !fps.is_finite() || fps <= 0.0 {
        return Err(FrameScheduleError::InvalidFrameRate);
    }
    let endpoint = duration as f32;
    if !endpoint.is_finite() || (duration > 0.0 && endpoint == 0.0) {
        return Err(FrameScheduleError::UnrepresentableDuration);
    }
    let count = (duration * fps)
        .ceil()
        .max(if duration > 0.0 { 1.0 } else { 0.0 });
    if !count.is_finite() || count > MAX_FRAME_INTERVALS as f64 {
        return Err(FrameScheduleError::FrameLimit);
    }
    let count = count as usize;
    let mut times = Vec::with_capacity(count + 1);
    let mut previous = 0.0;
    times.push(previous);
    for frame in 1..count {
        let time = (frame as f64 / fps) as f32;
        if time > previous && time < endpoint {
            times.push(time);
            previous = time;
        }
    }
    if endpoint > 0.0 {
        times.push(endpoint);
    }
    Ok(times)
}
