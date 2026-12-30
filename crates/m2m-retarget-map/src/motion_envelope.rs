//! Measured local-rotation evidence and explicit, opt-in retarget motion limits.
//!
//! Observations are *not* anatomical limits: a stationary, missing, or sparsely
//! sampled authored track does not imply a joint cannot rotate. Callers select
//! a stable target joint, authored takes, and the final policy independently.
//! No names, mapping, mesh/skin changes, attachment routing, or I/O occur here.
//! Input/output keys use the target's local XYZW rotations and seconds. All
//! continuous guarantees cover normalized shortest-arc quaternion interpolation
//! (SLERP with the native retarget sampler's normalized-lerp threshold, dot
//! at least 0.9995) or explicitly declared STEP holds. Adaptation is SLERP-only;
//! cubic splines, world-space rotations, and collision-free deformation are
//! not represented. Raw Float32 endpoints in m2m-remix can deviate slightly from
//! the ideal unit curve; hosts must revalidate serialized output and sampled
//! deformation with explicit numeric tolerances.
use std::f64::consts::PI;

pub type LocalRotation = [f64; 4];
const MAX_KEYS: usize = 1_000_000;
const MAX_TAKES: usize = 4096;
const ANGLE_TOL: f64 = 1e-10;
// m2m-remix/src/lib.rs::sample qualified Float32 retarget threshold.
const NLERP_DOT_THRESHOLD: f64 = 0.9995;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationKey {
    pub time_seconds: f64,
    pub local_xyzw: LocalRotation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RotationInterpolation {
    Slerp,
    Step,
}

#[derive(Clone, Copy, Debug)]
pub struct RotationTrack<'a> {
    pub keys: &'a [RotationKey],
    pub interpolation: RotationInterpolation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeError {
    EmptyTrack,
    BudgetExceeded,
    InvalidTime,
    NonFiniteRotation,
    ZeroRotation,
    InvalidPolicy,
    NonFiniteMeasurement,
    NumericalLimitFailure,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionObservation {
    pub key_count: usize,
    pub interval_count: usize,
    /// STEP orientation jumps above 1e-10 rad. Such a track has no finite
    /// angular-speed envelope; never disguise a jump as finite interpolation.
    pub step_discontinuities: usize,
    /// Largest STEP key orientation change, radians. None for SLERP or an
    /// unobserved (singleton) interval. Preserve this even below jump tolerance
    /// so the host can distinguish quantization-scale changes from real jumps.
    pub max_step_jump_rad: Option<f64>,
    /// Maximum geodesic distance from local bind rotation, including the
    /// interior of every shortest-SLERP interval. Radians, in [0, pi].
    pub max_excursion_rad: f64,
    /// Maximum angular velocity of the normalized piecewise interpolator, rad/s.
    /// Includes the normalized-lerp fallback peak at the segment midpoint.
    /// A single key supplies no velocity evidence.
    pub max_speed_rad_per_second: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AuthoredEvidence {
    pub selected_takes: usize,
    pub measured_takes: usize,
    pub missing_takes: usize,
    pub speed_measured_takes: usize,
    /// Authored STEP tracks with real orientation jumps; excluded from the
    /// finite speed maximum. Callers must inspect this before choosing limits.
    pub discontinuous_takes: usize,
    pub max_step_jump_rad: Option<f64>,
    pub total_keys: usize,
    /// None means no supplied track at all. Some(0) means observed stillness,
    /// not a lock or an automatically inferred zero-motion limit.
    pub max_excursion_rad: Option<f64>,
    pub max_speed_rad_per_second: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionLimits {
    pub max_excursion_rad: Option<f64>,
    pub max_speed_rad_per_second: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AdaptedTrack {
    pub keys: Vec<RotationKey>,
    pub before: MotionObservation,
    pub after: MotionObservation,
    pub excursion_limited_keys: usize,
    pub speed_limited_keys: usize,
    /// A shortest path between two valid endpoints can cross the SO(3)
    /// cut locus, exceeding the excursion cap. In that case the algorithm
    /// takes a bounded step toward rest instead of entering the invalid arc.
    pub cut_avoided_intervals: usize,
}

fn dot(a: LocalRotation, b: LocalRotation) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn neg(q: LocalRotation) -> LocalRotation {
    q.map(|x| -x)
}

fn unit(q: LocalRotation) -> Result<LocalRotation, EnvelopeError> {
    if q.iter().any(|v| !v.is_finite()) {
        return Err(EnvelopeError::NonFiniteRotation);
    }
    let scale = q.iter().map(|x| x.abs()).fold(0., f64::max);
    if scale == 0. {
        return Err(EnvelopeError::ZeroRotation);
    }
    let scaled = q.map(|x| x / scale);
    let len = dot(scaled, scaled).sqrt();
    Ok(scaled.map(|x| x / len))
}
fn nearest(a: LocalRotation, b: LocalRotation) -> LocalRotation {
    let d = dot(a, b);
    // Preserve the supplied sign at exactly dot=0, matching the native
    // sampler's strict <0 test. Two equal shortest arcs are possible there.
    if d < 0. {
        neg(b)
    } else {
        b
    }
}

// 4*atan2(chord difference, chord sum) avoids acos precision loss near zero.
fn distance(a: LocalRotation, b: LocalRotation) -> f64 {
    let b = nearest(a, b);
    let d = a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f64>();
    let s = a.iter().zip(b).map(|(x, y)| (x + y).powi(2)).sum::<f64>();
    (4. * d.sqrt().atan2(s.sqrt())).min(PI)
}

fn normalize_track(keys: &[RotationKey]) -> Result<Vec<RotationKey>, EnvelopeError> {
    if keys.is_empty() {
        return Err(EnvelopeError::EmptyTrack);
    }
    if keys.len() > MAX_KEYS {
        return Err(EnvelopeError::BudgetExceeded);
    }
    let mut result = Vec::with_capacity(keys.len());
    let mut last_time = None;
    for key in keys {
        let t = key.time_seconds;
        if !t.is_finite() || t < 0. || last_time.is_some_and(|last| t <= last) {
            return Err(EnvelopeError::InvalidTime);
        }
        let q = unit(key.local_xyzw)?;
        result.push(RotationKey {
            time_seconds: t,
            local_xyzw: q,
        });
        last_time = Some(t);
    }
    Ok(result)
}

// On the short quaternion arc, dot(rest, q(t)) is a positive sine-weighted
// sum of the endpoint dots. With the same sign its magnitude cannot be lower
// than both endpoint magnitudes (weights sum to >=1). Opposite signs imply
// crossing zero, giving a rotation at distance pi from rest.
fn interval_excursion(rest: LocalRotation, a: LocalRotation, b: LocalRotation) -> f64 {
    let b = nearest(a, b);
    let x = dot(rest, a);
    let y = dot(rest, b);
    if x == 0. || y == 0. || (x < 0.) != (y < 0.) {
        PI
    } else {
        distance(rest, a).max(distance(rest, b))
    }
}

// For normalized linear interpolation, ||(1-t)a+tb||² has its minimum
// at t=1/2, so the SO(3) speed has peak 4*tan(angle/4)/dt rather than
// the constant SLERP rate angle/dt. Both traverse the same geometric arc.
fn angular_rate(a: LocalRotation, b: LocalRotation, dt: f64) -> f64 {
    let angle = distance(a, b);
    let travel = if dot(a, b).abs() >= NLERP_DOT_THRESHOLD {
        4. * (angle / 4.).tan()
    } else {
        angle
    };
    travel / dt
}

fn allowed_step(speed: f64, dt: f64) -> f64 {
    let budget = speed * dt;
    let nlerp_boundary = 4. * (NLERP_DOT_THRESHOLD.acos() / 2.).tan();
    if budget < nlerp_boundary {
        // Conservative inversion of the nlerp peak-speed formula; in the
        // narrow transition interval it may be infinitesimally restrictive.
        4. * (budget / 4.).atan()
    } else {
        budget.min(PI)
    }
}

fn measure_unit(
    rest: LocalRotation,
    keys: &[RotationKey],
) -> Result<MotionObservation, EnvelopeError> {
    let mut excursion = distance(rest, keys[0].local_xyzw);
    let mut speed: Option<f64> = None;
    for pair in keys.windows(2) {
        let a = pair[0];
        let b = pair[1];
        excursion = excursion.max(interval_excursion(rest, a.local_xyzw, b.local_xyzw));
        let v = angular_rate(a.local_xyzw, b.local_xyzw, b.time_seconds - a.time_seconds);
        if !v.is_finite() {
            return Err(EnvelopeError::NonFiniteMeasurement);
        }
        speed = Some(speed.map_or(v, |old| old.max(v)));
    }
    Ok(MotionObservation {
        key_count: keys.len(),
        interval_count: keys.len() - 1,
        step_discontinuities: 0,
        max_step_jump_rad: None,
        max_excursion_rad: excursion,
        max_speed_rad_per_second: speed,
    })
}

pub fn observe(
    rest: LocalRotation,
    keys: &[RotationKey],
) -> Result<MotionObservation, EnvelopeError> {
    measure_unit(unit(rest)?, &normalize_track(keys)?)
}

fn measure_step_unit(rest: LocalRotation, keys: &[RotationKey]) -> MotionObservation {
    let excursion = keys
        .iter()
        .map(|k| distance(rest, k.local_xyzw))
        .fold(0., f64::max);
    let mut jumps = 0;
    let mut max_jump: Option<f64> = None;
    for pair in keys.windows(2) {
        let angle = distance(pair[0].local_xyzw, pair[1].local_xyzw);
        if angle > ANGLE_TOL {
            jumps += 1;
        }
        max_jump = Some(max_jump.map_or(angle, |old| old.max(angle)));
    }
    MotionObservation {
        key_count: keys.len(),
        interval_count: keys.len() - 1,
        step_discontinuities: jumps,
        max_step_jump_rad: max_jump,
        max_excursion_rad: excursion,
        // Stationary STEP holds have speed zero, not missing evidence.
        max_speed_rad_per_second: (keys.len() > 1 && jumps == 0).then_some(0.),
    }
}

/// Exact geometric excursion for either qualified interpolation mode; STEP
/// is observed as holds and possible discontinuities, never as fake SLERP.
pub fn observe_track(
    rest: LocalRotation,
    track: RotationTrack<'_>,
) -> Result<MotionObservation, EnvelopeError> {
    let rest = unit(rest)?;
    let keys = normalize_track(track.keys)?;
    match track.interpolation {
        RotationInterpolation::Slerp => measure_unit(rest, &keys),
        RotationInterpolation::Step => Ok(measure_step_unit(rest, &keys)),
    }
}

/// One entry per caller-selected authored take for the same stable target
/// joint. Missing rotation tracks must be represented by None, never a fake
/// rest-only track; invalid supplied tracks are explicit errors.
pub fn authored_evidence(
    rest: LocalRotation,
    tracks: &[Option<&[RotationKey]>],
) -> Result<AuthoredEvidence, EnvelopeError> {
    if tracks.len() > MAX_TAKES {
        return Err(EnvelopeError::BudgetExceeded);
    }
    let declared: Vec<_> = tracks
        .iter()
        .map(|keys| {
            keys.map(|keys| RotationTrack {
                keys,
                interpolation: RotationInterpolation::Slerp,
            })
        })
        .collect();
    authored_evidence_mixed(rest, &declared)
}

/// One entry per selected authored take; preserve explicit interpolation and
/// missingness. An observed stationary STEP track does not imply a joint lock.
pub fn authored_evidence_mixed(
    rest: LocalRotation,
    tracks: &[Option<RotationTrack<'_>>],
) -> Result<AuthoredEvidence, EnvelopeError> {
    let rest = unit(rest)?;
    if tracks.len() > MAX_TAKES {
        return Err(EnvelopeError::BudgetExceeded);
    }
    let mut evidence = AuthoredEvidence {
        selected_takes: tracks.len(),
        measured_takes: 0,
        missing_takes: 0,
        speed_measured_takes: 0,
        discontinuous_takes: 0,
        max_step_jump_rad: None,
        total_keys: 0,
        max_excursion_rad: None,
        max_speed_rad_per_second: None,
    };
    for track in tracks {
        let Some(track) = track else {
            evidence.missing_takes += 1;
            continue;
        };
        evidence.total_keys = evidence
            .total_keys
            .checked_add(track.keys.len())
            .filter(|&n| n <= MAX_KEYS)
            .ok_or(EnvelopeError::BudgetExceeded)?;
        let m = observe_track(rest, *track)?;
        evidence.measured_takes += 1;
        if m.step_discontinuities > 0 {
            evidence.discontinuous_takes += 1;
        }
        if let Some(angle) = m.max_step_jump_rad {
            evidence.max_step_jump_rad = Some(
                evidence
                    .max_step_jump_rad
                    .map_or(angle, |old| old.max(angle)),
            );
        }
        evidence.max_excursion_rad = Some(
            evidence
                .max_excursion_rad
                .map_or(m.max_excursion_rad, |old| old.max(m.max_excursion_rad)),
        );
        if let Some(v) = m.max_speed_rad_per_second {
            evidence.speed_measured_takes += 1;
            evidence.max_speed_rad_per_second = Some(
                evidence
                    .max_speed_rad_per_second
                    .map_or(v, |old| old.max(v)),
            );
        }
    }
    Ok(evidence)
}

// Move along the shortest quaternion arc by at most max_angle radians in
// rotation space. Both inputs are normalized. Continuity sign is retained.
fn toward(
    a: LocalRotation,
    b: LocalRotation,
    max_angle: f64,
) -> Result<LocalRotation, EnvelopeError> {
    let b = nearest(a, b);
    let angle = distance(a, b);
    if max_angle == 0. {
        return Ok(a);
    }
    if angle <= max_angle {
        return Ok(b);
    }
    let t = max_angle / angle;
    let half = angle / 2.;
    let s = half.sin();
    let x = ((1. - t) * half).sin() / s;
    let y = (t * half).sin() / s;
    let q = std::array::from_fn(|i| x * a[i] + y * b[i]);
    Ok(nearest(a, unit(q)?))
}

fn validate_limits(limits: MotionLimits) -> Result<(), EnvelopeError> {
    if (limits.max_excursion_rad.is_none() && limits.max_speed_rad_per_second.is_none())
        || limits
            .max_excursion_rad
            .is_some_and(|x| !x.is_finite() || !(0. ..=PI).contains(&x))
        || limits
            .max_speed_rad_per_second
            .is_some_and(|x| !x.is_finite() || x < 0.)
    {
        return Err(EnvelopeError::InvalidPolicy);
    }
    Ok(())
}

/// Apply only to explicitly selected target-joint tracks using caller-approved
/// limits. Does not read authored evidence or derive limits implicitly. Keys
/// retain exact time; the first has no preceding speed constraint. Subsequent
/// keys are radial-clamped then speed-clamped from the previous output key.
/// If the connecting SLERP leaves the rest-angle ball, move toward rest with
/// the same speed cap instead. Deterministic forward pass, not an optimal
/// smoothing solver; does not force loop closure or change translation/scale,
/// joint axes, weights, parent hierarchy, or other joints. Refuses results
/// whose measured envelope does not satisfy the explicit policy.
pub fn adapt(
    rest: LocalRotation,
    keys: &[RotationKey],
    limits: MotionLimits,
) -> Result<AdaptedTrack, EnvelopeError> {
    validate_limits(limits)?;
    let rest = unit(rest)?;
    let input = normalize_track(keys)?;
    let before = measure_unit(rest, &input)?;
    let mut out: Vec<RotationKey> = Vec::with_capacity(input.len());
    let mut excursion_limited_keys = 0;
    let mut speed_limited_keys = 0;
    let mut cut_avoided_intervals = 0;
    let max_angle = limits.max_excursion_rad.unwrap_or(PI);
    for mut key in input {
        if distance(rest, key.local_xyzw) > max_angle {
            key.local_xyzw = toward(rest, key.local_xyzw, max_angle)?;
            excursion_limited_keys += 1;
        }
        if let Some(prev) = out.last() {
            let dt = key.time_seconds - prev.time_seconds;
            let max_step = limits
                .max_speed_rad_per_second
                .map_or(PI, |v| allowed_step(v, dt));
            if distance(prev.local_xyzw, key.local_xyzw) > max_step {
                key.local_xyzw = toward(prev.local_xyzw, key.local_xyzw, max_step)?;
                speed_limited_keys += 1;
            }
            if interval_excursion(rest, prev.local_xyzw, key.local_xyzw) > max_angle + ANGLE_TOL {
                key.local_xyzw = toward(prev.local_xyzw, rest, max_step)?;
                cut_avoided_intervals += 1;
            }
            key.local_xyzw = nearest(prev.local_xyzw, key.local_xyzw);
        }
        out.push(key);
    }
    let after = measure_unit(rest, &out)?;
    if after.max_excursion_rad > max_angle + ANGLE_TOL
        || limits
            .max_speed_rad_per_second
            .zip(after.max_speed_rad_per_second)
            .is_some_and(|(cap, speed)| speed > cap + cap.abs().max(1.) * ANGLE_TOL)
    {
        return Err(EnvelopeError::NumericalLimitFailure);
    }
    Ok(AdaptedTrack {
        keys: out,
        before,
        after,
        excursion_limited_keys,
        speed_limited_keys,
        cut_avoided_intervals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const REST: LocalRotation = [0., 0., 0., 1.];
    fn z(degrees: f64) -> LocalRotation {
        let half = degrees.to_radians() / 2.;
        [0., 0., half.sin(), half.cos()]
    }
    fn k(t: f64, q: LocalRotation) -> RotationKey {
        RotationKey {
            time_seconds: t,
            local_xyzw: q,
        }
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-10, "{a} != {b}");
    }

    #[test]
    fn exact_shortest_arc_and_continuous_cut_crossing() {
        let keys = [k(0., z(170.)), k(0.5, neg(z(-170.)))];
        let m = observe(REST, &keys).unwrap();
        close(m.max_excursion_rad, PI);
        close(m.max_speed_rad_per_second.unwrap(), 40_f64.to_radians());
        let ordinary = observe(REST, &[k(0., REST), k(1., neg(z(30.))), k(2., z(-10.))]).unwrap();
        close(ordinary.max_excursion_rad, 30_f64.to_radians());
        close(
            ordinary.max_speed_rad_per_second.unwrap(),
            40_f64.to_radians(),
        );
        let tiny = observe(REST, &[k(0., REST), k(1., z(1e-8))]).unwrap();
        close(
            tiny.max_speed_rad_per_second.unwrap(),
            1e-8_f64.to_radians(),
        );
    }

    #[test]
    fn native_half_turn_tie_and_nlerp_peak_rate() {
        let start = [0., 0., 0., 1.];
        let end = [0., 0., 1., 0.];
        let rest = z(90.);
        let positive = observe(rest, &[k(0., start), k(1., end)]).unwrap();
        let negative = observe(rest, &[k(0., start), k(1., neg(end))]).unwrap();
        close(positive.max_excursion_rad, PI / 2.);
        close(negative.max_excursion_rad, PI);
        let short = [k(0., REST), k(0.1, z(3.))];
        let m = observe(REST, &short).unwrap();
        close(
            m.max_speed_rad_per_second.unwrap(),
            40. * (3_f64.to_radians() / 4.).tan(),
        );
        assert!(m.max_speed_rad_per_second.unwrap() > 30_f64.to_radians());
        let cap = MotionLimits {
            max_excursion_rad: None,
            max_speed_rad_per_second: Some(0.2),
        };
        let a = adapt(REST, &short, cap).unwrap();
        close(a.after.max_speed_rad_per_second.unwrap(), 0.2);
    }

    #[test]
    fn missing_stationary_and_singleton_evidence_are_distinct() {
        let one = [k(0., z(30.))];
        let still = [k(0., REST), k(2., neg(REST))];
        let e = authored_evidence(REST, &[None, Some(&one), Some(&still)]).unwrap();
        assert_eq!(
            (
                e.selected_takes,
                e.measured_takes,
                e.missing_takes,
                e.speed_measured_takes,
                e.total_keys
            ),
            (3, 2, 1, 1, 3)
        );
        close(e.max_excursion_rad.unwrap(), 30_f64.to_radians());
        assert_eq!(e.max_speed_rad_per_second, Some(0.));
        assert_eq!(
            authored_evidence(REST, &[None]).unwrap().max_excursion_rad,
            None
        );
        assert_eq!(
            authored_evidence(REST, &[Some(&one)])
                .unwrap()
                .max_speed_rad_per_second,
            None
        );
        assert_eq!(
            authored_evidence(REST, &[Some(&still)])
                .unwrap()
                .max_excursion_rad,
            Some(0.)
        );
    }

    #[test]
    fn step_is_held_not_interpolated_and_discontinuity_is_not_finite_speed() {
        let moving_step = [k(0., z(170.)), k(1., z(-170.))];
        let stationary_step = [k(0., REST), k(1., neg(REST))];
        let moving = RotationTrack {
            keys: &moving_step,
            interpolation: RotationInterpolation::Step,
        };
        let still = RotationTrack {
            keys: &stationary_step,
            interpolation: RotationInterpolation::Step,
        };
        let m = observe_track(REST, moving).unwrap();
        close(m.max_excursion_rad, 170_f64.to_radians());
        assert_eq!(m.max_speed_rad_per_second, None);
        assert_eq!(m.step_discontinuities, 1);
        close(m.max_step_jump_rad.unwrap(), 20_f64.to_radians());
        let e = authored_evidence_mixed(REST, &[Some(moving), Some(still), None]).unwrap();
        assert_eq!(
            (
                e.measured_takes,
                e.speed_measured_takes,
                e.discontinuous_takes,
                e.missing_takes
            ),
            (2, 1, 1, 1)
        );
        assert_eq!(e.max_speed_rad_per_second, Some(0.));
        close(e.max_excursion_rad.unwrap(), 170_f64.to_radians());
        close(e.max_step_jump_rad.unwrap(), 20_f64.to_radians());
        assert_eq!(observe_track(REST, still).unwrap().step_discontinuities, 0);
    }

    #[test]
    fn explicit_cap_suppresses_excess_rotation_without_freezing() {
        let keys = [k(0., REST), k(0.1, z(158.)), k(0.3, z(-120.)), k(1., REST)];
        let cap = MotionLimits {
            max_excursion_rad: Some(40_f64.to_radians()),
            max_speed_rad_per_second: Some(90_f64.to_radians()),
        };
        let a = adapt(REST, &keys, cap).unwrap();
        assert!(a.before.max_excursion_rad > 150_f64.to_radians());
        assert!(a.after.max_excursion_rad <= 40_f64.to_radians() + 1e-10);
        close(
            a.after.max_speed_rad_per_second.unwrap(),
            90_f64.to_radians(),
        );
        assert!(a.after.max_excursion_rad > 1e-3);
        assert!(a.excursion_limited_keys >= 2 && a.speed_limited_keys >= 2);
        for (i, key) in a.keys.iter().enumerate() {
            assert_eq!(key.time_seconds, keys[i].time_seconds);
            close(dot(key.local_xyzw, key.local_xyzw), 1.);
        }
    }

    #[test]
    fn cut_avoidance_checks_entire_interpolated_path() {
        let keys = [k(0., z(170.)), k(1., z(-170.)), k(2., z(-140.))];
        let limits = MotionLimits {
            max_excursion_rad: Some(175_f64.to_radians()),
            max_speed_rad_per_second: Some(20_f64.to_radians()),
        };
        let a = adapt(REST, &keys, limits).unwrap();
        assert!(a.cut_avoided_intervals >= 1);
        assert!(a.after.max_excursion_rad <= 175_f64.to_radians() + 1e-10);
        assert!(a.after.max_speed_rad_per_second.unwrap() <= 20_f64.to_radians() + 1e-10);
    }

    #[test]
    fn explicit_zero_and_no_implicit_freezing() {
        let keys = [k(0., z(15.)), k(1., z(30.))];
        let none = MotionLimits {
            max_excursion_rad: None,
            max_speed_rad_per_second: None,
        };
        assert_eq!(adapt(REST, &keys, none), Err(EnvelopeError::InvalidPolicy));
        let zero = MotionLimits {
            max_excursion_rad: Some(0.),
            max_speed_rad_per_second: None,
        };
        let a = adapt(REST, &keys, zero).unwrap();
        assert_eq!(a.after.max_excursion_rad, 0.);
        let speed_zero = MotionLimits {
            max_excursion_rad: None,
            max_speed_rad_per_second: Some(0.),
        };
        let a = adapt(REST, &keys, speed_zero).unwrap();
        close(a.after.max_excursion_rad, 15_f64.to_radians());
        assert_eq!(a.after.max_speed_rad_per_second, Some(0.));
    }

    #[test]
    fn sign_and_scale_invariance() {
        let keys = [k(0., z(20.)), k(0.5, z(90.)), k(1., z(-50.))];
        let changed = keys.map(|mut key| {
            key.local_xyzw = key.local_xyzw.map(|x| -3. * x);
            key
        });
        let cap = MotionLimits {
            max_excursion_rad: Some(0.7),
            max_speed_rad_per_second: Some(1.),
        };
        let a = adapt(REST, &keys, cap).unwrap();
        let b = adapt(neg(REST), &changed, cap).unwrap();
        for (x, y) in a.keys.iter().zip(b.keys) {
            close(distance(x.local_xyzw, y.local_xyzw), 0.);
        }
        close(a.after.max_excursion_rad, b.after.max_excursion_rad);
    }

    #[test]
    fn invalid_time_rotation_and_limits_refuse() {
        let keys = [k(0., REST), k(0., z(10.))];
        assert_eq!(observe(REST, &keys), Err(EnvelopeError::InvalidTime));
        assert_eq!(
            observe(REST, &[k(f64::NAN, REST)]),
            Err(EnvelopeError::InvalidTime)
        );
        assert_eq!(
            observe(REST, &[k(0., [0.; 4])]),
            Err(EnvelopeError::ZeroRotation)
        );
        assert_eq!(
            observe(REST, &[k(0., [0., 0., 0., f64::INFINITY])]),
            Err(EnvelopeError::NonFiniteRotation)
        );
        assert_eq!(observe(REST, &[]), Err(EnvelopeError::EmptyTrack));
        let good = [k(0., REST)];
        for bad in [
            MotionLimits {
                max_excursion_rad: Some(PI + 1.),
                max_speed_rad_per_second: None,
            },
            MotionLimits {
                max_excursion_rad: None,
                max_speed_rad_per_second: Some(-1.),
            },
            MotionLimits {
                max_excursion_rad: Some(f64::NAN),
                max_speed_rad_per_second: None,
            },
        ] {
            assert_eq!(adapt(REST, &good, bad), Err(EnvelopeError::InvalidPolicy));
        }
    }
}
