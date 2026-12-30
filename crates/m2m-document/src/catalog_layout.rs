/// Pure virtualized catalog geometry. The host retains DOM measurements,
/// element identities, actual mounting/focus/repaint and scroll callbacks.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0. && b == 0. {
        if a.is_sign_negative() && b.is_sign_negative() {
            -0.
        } else {
            0.
        }
    } else {
        a.max(b)
    }
}
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0. && b == 0. {
        if a.is_sign_negative() || b.is_sign_negative() {
            -0.
        } else {
            0.
        }
    } else {
        a.min(b)
    }
}
pub fn overscan(n: f64) -> f64 {
    js_max(0., js_min(n, 4.))
}
pub fn effective_width(client: f64, padding: f64) -> f64 {
    js_max(0., client - padding)
}
pub fn columns(width: f64, desired: f64, fallback_width: f64, gap: f64) -> f64 {
    if desired > 0. && width > 0. {
        js_max(1., js_min(desired, ((width + gap) / (88. + gap)).floor()))
    } else {
        js_max(1., ((width + gap) / (fallback_width + gap)).floor())
    }
}
pub fn adaptive_width(width: f64, columns: f64, gap: f64) -> f64 {
    js_max(1., ((width - gap * (columns - 1.)) / columns).floor())
}
pub fn adaptive_height(width: f64) -> f64 {
    let raw = width * 0.9 + 34.;
    js_max(135., js_min(235., raw.round()))
}
pub fn total_height(count: f64, columns: f64, row_height: f64, gap: f64) -> f64 {
    let rows = (count / columns).ceil();
    js_max(0., rows * row_height - if rows > 0. { gap } else { 0. })
}
pub fn first_visible(scroll: f64, row_height: f64, columns: f64, count: f64) -> f64 {
    let row = js_max(0., (scroll / row_height).floor());
    js_min(row * columns, js_max(0., count - 1.))
}
pub fn first_index(scroll: f64, row_height: f64, overscan: f64, columns: f64) -> f64 {
    js_max(0., (scroll / row_height).floor() - overscan) * columns
}
pub fn last_index(
    view_height: f64,
    row_height: f64,
    overscan: f64,
    columns: f64,
    count: f64,
    first: f64,
) -> f64 {
    let visible_rows = (view_height / row_height).ceil() + overscan * 2.;
    js_min(count, first + visible_rows * columns)
}
