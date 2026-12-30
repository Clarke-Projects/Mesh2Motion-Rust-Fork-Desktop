//! Original normal FBX exporter animation compatibility: Three's actual ZYX
//! quaternion-to-Euler branch, component continuity, original tick conversion.
//! Legacy representation, not an assertion of exact arbitrary Euler/SLERP parity.
use mesh2motion_rust_fork_desktop_fbx::TrackProperty;
#[derive(Debug, PartialEq)]
pub struct LegacyCurveRows {
    pub ticks: Vec<i64>,
    pub axes: [Vec<f32>; 3],
}
#[derive(Debug, PartialEq, Eq)]
pub enum LegacyAnimationError {
    InvalidExtent,
    NonFinite,
    TimeCollision,
    TimeOverflow,
}
const KTIME: i128 = 46_186_158_000;
pub fn legacy_ticks(seconds: f64) -> Result<i64, LegacyAnimationError> {
    if !seconds.is_finite() || seconds < 0. {
        return Err(LegacyAnimationError::NonFinite);
    }
    let micros = (seconds * 1_000_000.).round();
    if micros >= i64::MAX as f64 {
        return Err(LegacyAnimationError::TimeOverflow);
    }
    i64::try_from((micros as i128) * KTIME / 1_000_000)
        .map_err(|_| LegacyAnimationError::TimeOverflow)
}
fn zyx_euler_degrees(q: [f64; 4]) -> [f64; 3] {
    let [x, y, z, w] = q;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    let m11 = 1. - (yy + zz);
    let m12 = xy - wz;
    let m21 = xy + wz;
    let m22 = 1. - (xx + zz);
    let m31 = xz - wy;
    let m32 = yz + wx;
    let m33 = 1. - (xx + yy);
    let b = -m31.clamp(-1., 1.);
    let (a, c) = if m31.abs() < 0.9999999 {
        (m32.atan2(m33), m21.atan2(m11))
    } else {
        (0., (-m12).atan2(m22))
    };
    [a, b.asin(), c].map(|v| v * (180. / std::f64::consts::PI))
}
pub fn plan_legacy_curve_rows(
    property: TrackProperty,
    times: &[f64],
    values: &[f64],
) -> Result<LegacyCurveRows, LegacyAnimationError> {
    let d = property.dim();
    if times.is_empty() || times.len() > 250_000 || times.len().checked_mul(d) != Some(values.len())
    {
        return Err(LegacyAnimationError::InvalidExtent);
    }
    if values
        .iter()
        .any(|v| !v.is_finite() || !(*v as f32).is_finite())
    {
        return Err(LegacyAnimationError::NonFinite);
    }
    let mut ticks = Vec::with_capacity(times.len());
    let mut axes: [Vec<f32>; 3] = std::array::from_fn(|_| Vec::with_capacity(times.len()));
    let mut previous: Option<[f64; 3]> = None;
    for (&time, row) in times.iter().zip(values.chunks_exact(d)) {
        let current = legacy_ticks(time)?;
        if ticks.last().is_some_and(|p| *p >= current) {
            return Err(LegacyAnimationError::TimeCollision);
        }
        ticks.push(current);
        let mut v = if d == 4 {
            zyx_euler_degrees(
                row.try_into()
                    .map_err(|_| LegacyAnimationError::InvalidExtent)?,
            )
        } else {
            row.try_into()
                .map_err(|_| LegacyAnimationError::InvalidExtent)?
        };
        if d == 4 {
            if let Some(prev) = previous {
                for i in 0..3 {
                    while v[i] - prev[i] > 180. {
                        v[i] -= 360.
                    }
                    while v[i] - prev[i] < -180. {
                        v[i] += 360.
                    }
                }
            }
            previous = Some(v);
        }
        for i in 0..3 {
            axes[i].push(v[i] as f32)
        }
    }
    Ok(LegacyCurveRows { ticks, axes })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(serde::Deserialize)]
    struct OracleInput {
        tracks: Vec<Track>,
    }
    #[derive(serde::Deserialize)]
    struct Track {
        property: String,
        times: Vec<f64>,
        values: Vec<f64>,
    }
    #[derive(serde::Deserialize)]
    struct RawCurve {
        ticks: Vec<i64>,
        values: Vec<f32>,
    }
    #[test]
    fn original_exported_multiaxis_and_wrap_curve_bytes() {
        let Some(dir) = std::env::var_os("M2M_FBX_LEGACY_ANIMATION_ORACLE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let input: OracleInput =
            serde_json::from_slice(&std::fs::read(dir.join("input.json")).unwrap()).unwrap();
        let actual: Vec<Vec<RawCurve>> =
            serde_json::from_slice(&std::fs::read(dir.join("curves.json")).unwrap()).unwrap();
        assert_eq!(input.tracks.len(), actual.len());
        for (t, a) in input.tracks.iter().zip(actual) {
            let prop = match t.property.as_str() {
                "quaternion" => TrackProperty::Quaternion,
                "position" => TrackProperty::Position,
                "scale" => TrackProperty::Scale,
                _ => panic!(),
            };
            let rows = plan_legacy_curve_rows(prop, &t.times, &t.values).unwrap();
            assert_eq!(a.len(), 3);
            for (i, c) in a.iter().enumerate() {
                assert_eq!(rows.ticks, c.ticks);
                for (got, want) in rows.axes[i].iter().zip(&c.values) {
                    assert!((got - want).abs() < 2e-5, "{got} != {want}")
                }
            }
        }
    }
    #[test]
    fn no_colliding_microseconds_or_nonfinite() {
        assert_eq!(
            plan_legacy_curve_rows(TrackProperty::Position, &[0., 0.0000001], &[0.; 6]),
            Err(LegacyAnimationError::TimeCollision)
        );
        assert_eq!(
            legacy_ticks(f64::INFINITY),
            Err(LegacyAnimationError::NonFinite)
        );
    }
}
