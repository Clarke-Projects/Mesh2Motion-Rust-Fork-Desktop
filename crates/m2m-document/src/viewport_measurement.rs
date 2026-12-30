//! Numerical policy for the browser/WebGL viewport only. The actual container,
//! renderer, camera, observer/listener lifecycle and native wgpu surface remain
//! in their respective hosts; no resolution reduction or fallback change.
pub const MAX_PIXEL_RATIO: f64 = 2.0;

pub fn has_extent(raw_width: f64, raw_height: f64) -> bool {
    !(raw_width <= 0.0 || raw_height <= 0.0)
}

pub fn extent(raw: f64) -> f64 {
    // JS Math.max(1, Math.floor(raw)) propagates NaN.
    if raw.is_nan() {
        f64::NAN
    } else {
        raw.floor().max(1.0)
    }
}

pub fn pixel_ratio(observed: f64) -> f64 {
    let value = if observed == 0.0 || observed.is_nan() {
        1.0
    } else {
        observed
    };
    value.clamp(1.0, MAX_PIXEL_RATIO)
}

pub fn aspect(width: f64, height: f64) -> f64 {
    width / height
}

pub fn size_changed(width: f64, height: f64, previous_width: f64, previous_height: f64) -> bool {
    width != previous_width || height != previous_height
}
