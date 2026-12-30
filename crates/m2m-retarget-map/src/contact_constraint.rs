//! Candidate pure contact correction. Coordinates must be observed under a
//! verified rigid/uniformly scaled chain. No asset-, clip- or mesh-specific
//! offsets; the caller owns measured, explicitly authorized contact intent.
use crate::motion::{Quat, Vec3};
use crate::retarget_math::{add, cross, dist, dot, from_quat, len, scale, sub};
use crate::retarget_quat::{quat_invert, quat_mul, quat_norm};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactError {
    NonFinite,
    DegeneratePalm,
    DegenerateChain,
    InvalidLimits,
    Unreachable,
    SingularPole,
    AmbiguousSwing,
    AngularLimit,
    InvalidRotation,
    InsufficientSurfaceEvidence,
    SurfaceLimit,
}
#[derive(Debug, Clone, Copy)]
pub struct Palm {
    pub wrist: Vec3,
    pub middle: Vec3,
    pub index: Vec3,
    pub pinky: Vec3,
}
#[derive(Debug, Clone, Copy)]
pub struct PalmFrame {
    pub center: Vec3,
    pub long: Vec3,
    pub across: Vec3,
    pub normal: Vec3,
    pub width: f64,
    pub length: f64,
}
fn finite(p: Vec3) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn unit(v: Vec3, error: ContactError) -> Result<Vec3, ContactError> {
    let n = len(v);
    if !n.is_finite() || n <= 1e-10 {
        return Err(error);
    }
    Ok(scale(v, n.recip()))
}
impl PalmFrame {
    pub fn from_landmarks(palm: Palm) -> Result<Self, ContactError> {
        if ![palm.wrist, palm.middle, palm.index, palm.pinky]
            .into_iter()
            .all(finite)
        {
            return Err(ContactError::NonFinite);
        }
        let v = sub(palm.middle, palm.wrist);
        let length = len(v);
        let long = unit(v, ContactError::DegeneratePalm)?;
        let raw_across = sub(palm.index, palm.pinky);
        let v = sub(raw_across, scale(long, dot(raw_across, long)));
        let width = len(v);
        let across = unit(v, ContactError::DegeneratePalm)?;
        let normal = unit(cross(across, long), ContactError::DegeneratePalm)?;
        let center = add(palm.wrist, scale(sub(palm.middle, palm.wrist), 0.65));
        if !finite(center) {
            return Err(ContactError::NonFinite);
        }
        Ok(Self {
            center,
            long,
            across,
            normal,
            width,
            length,
        })
    }
    pub fn normalized_landmark(&self, point: Vec3) -> Result<Vec3, ContactError> {
        let v = sub(point, self.center);
        let normalized = [
            dot(v, self.across) / self.width,
            dot(v, self.long) / self.length,
            dot(v, self.normal) / self.width,
        ];
        if !finite(normalized) {
            return Err(ContactError::NonFinite);
        }
        Ok(normalized)
    }
    pub fn world_landmark(&self, coordinate: Vec3) -> Result<Vec3, ContactError> {
        if !finite(coordinate) {
            return Err(ContactError::NonFinite);
        }
        let p = add(
            add(
                add(self.center, scale(self.across, coordinate[0] * self.width)),
                scale(self.long, coordinate[1] * self.length),
            ),
            scale(self.normal, coordinate[2] * self.width),
        );
        if !finite(p) {
            return Err(ContactError::NonFinite);
        }
        Ok(p)
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Arm {
    pub shoulder: Vec3,
    pub elbow: Vec3,
    pub wrist: Vec3,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Fraction of current combined arm length below which the old pose is exact identity.
    pub identity_fraction: f64,
    pub max_upper_radians: f64,
    pub max_lower_radians: f64,
}
#[derive(Debug, Clone, Copy)]
pub enum ContactCorrection {
    Unchanged,
    /// Host applies upper world delta, then lower world delta; restore original
    /// wrist world rotation. Host must verify lengths, FE surface and joint bounds.
    Corrected {
        elbow: Vec3,
        wrist: Vec3,
        upper_swing: Quat,
        lower_swing: Quat,
        upper_radians: f64,
        lower_radians: f64,
    },
}
fn swing(from: Vec3, to: Vec3, bound: f64) -> Result<(Quat, f64), ContactError> {
    let a = unit(from, ContactError::DegenerateChain)?;
    let b = unit(to, ContactError::DegenerateChain)?;
    let cosine = dot(a, b).clamp(-1., 1.);
    if cosine < -1. + 1e-9 {
        return Err(ContactError::AmbiguousSwing);
    }
    let radians = cosine.acos();
    if radians > bound {
        return Err(ContactError::AngularLimit);
    }
    // The generic legacy swing helper deliberately snaps near-parallel axes.
    // Contact needs the non-snapping normalized shortest arc.
    let v = cross(a, b);
    let q = quat_norm([v[0], v[1], v[2], 1. + cosine]);
    if !q.iter().all(|v| v.is_finite()) {
        return Err(ContactError::NonFinite);
    }
    Ok((q, radians))
}
pub fn solve_target(
    arm: Arm,
    target: Vec3,
    limits: Limits,
) -> Result<ContactCorrection, ContactError> {
    if ![arm.shoulder, arm.elbow, arm.wrist, target]
        .into_iter()
        .all(finite)
    {
        return Err(ContactError::NonFinite);
    }
    if !limits.identity_fraction.is_finite()
        || !(0. ..=0.01).contains(&limits.identity_fraction)
        || ![limits.max_upper_radians, limits.max_lower_radians]
            .into_iter()
            .all(|v| v.is_finite() && v > 0. && v <= std::f64::consts::PI)
    {
        return Err(ContactError::InvalidLimits);
    }
    let upper = sub(arm.elbow, arm.shoulder);
    let lower = sub(arm.wrist, arm.elbow);
    let l1 = len(upper);
    let l2 = len(lower);
    if !l1.is_finite() || !l2.is_finite() || l1 <= 1e-10 || l2 <= 1e-10 {
        return Err(ContactError::DegenerateChain);
    }
    if dist(target, arm.wrist) <= limits.identity_fraction * (l1 + l2) {
        return Ok(ContactCorrection::Unchanged);
    }
    let d = sub(target, arm.shoulder);
    let distance = len(d);
    let epsilon = (l1 + l2) * 1e-6;
    if !distance.is_finite()
        || distance >= l1 + l2 - epsilon
        || distance <= (l1 - l2).abs() + epsilon
    {
        return Err(ContactError::Unreachable);
    }
    let axis = unit(d, ContactError::Unreachable)?;
    let pole = unit(
        sub(upper, scale(axis, dot(upper, axis))),
        ContactError::SingularPole,
    )?;
    let along = (l1 * l1 - l2 * l2 + distance * distance) / (2. * distance);
    let height = (l1 * l1 - along * along).max(0.).sqrt();
    let new_upper = add(scale(axis, along), scale(pole, height));
    let elbow = add(arm.shoulder, new_upper);
    let (upper_swing, upper_radians) = swing(upper, new_upper, limits.max_upper_radians)?;
    let swung_lower = from_quat(upper_swing, lower);
    let (lower_swing, lower_radians) =
        swing(swung_lower, sub(target, elbow), limits.max_lower_radians)?;
    if !finite(elbow) {
        return Err(ContactError::NonFinite);
    }
    Ok(ContactCorrection::Corrected {
        elbow,
        wrist: target,
        upper_swing,
        lower_swing,
        upper_radians,
        lower_radians,
    })
}
pub fn solve_landmark(
    arm: Arm,
    target_palm: &PalmFrame,
    source_coordinate: Vec3,
    target_fist: Vec3,
    gap_delta_normalized: f64,
    limits: Limits,
) -> Result<ContactCorrection, ContactError> {
    if !finite(target_fist) || !gap_delta_normalized.is_finite() {
        return Err(ContactError::NonFinite);
    }
    let mut coordinate = source_coordinate;
    coordinate[2] += gap_delta_normalized;
    let desired = target_palm.world_landmark(coordinate)?;
    solve_target(arm, add(arm.wrist, sub(desired, target_fist)), limits)
}

/// Independent host observation of actual deformed surface rays. Decisions
/// and error classification are owned by Rust; no mesh-specific magic offsets.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceEvidence {
    pub overlapping_rays: u32,
    pub total_rays: u32,
    pub minimum: f64,
    pub p10: f64,
    pub median: f64,
    pub maximum: f64,
}
pub fn surface_normal_refinement(
    source: SurfaceEvidence,
    target: SurfaceEvidence,
    maximum_adjustment: f64,
) -> Result<f64, ContactError> {
    fn valid(s: SurfaceEvidence) -> bool {
        s.overlapping_rays >= 16
            && s.overlapping_rays <= s.total_rays
            && s.total_rays <= 4096
            && [s.minimum, s.p10, s.median, s.maximum]
                .iter()
                .all(|v| v.is_finite())
            && s.minimum <= s.p10
            && s.p10 <= s.median
            && s.median <= s.maximum
    }
    if !valid(source) || !valid(target) {
        return Err(ContactError::InsufficientSurfaceEvidence);
    }
    if !maximum_adjustment.is_finite() || !(0. ..=1.).contains(&maximum_adjustment) {
        return Err(ContactError::InvalidLimits);
    }
    let delta = source.p10 - target.p10;
    if !delta.is_finite() || delta.abs() > maximum_adjustment {
        return Err(ContactError::SurfaceLimit);
    }
    Ok(delta)
}

/// Observed source world and parent world rotations, with original local
/// rotations for exact unchanged poses. Host must prove all three joints
/// occupy an ancestor chain and no intervening non-rigid transform exists.
#[derive(Clone, Copy, Debug)]
pub struct ArmRotations {
    pub original_local: [Quat; 3],
    pub world: [Quat; 3],
    pub parent_world: [Quat; 3],
}
fn checked_rotation(q: Quat) -> Result<Quat, ContactError> {
    let n: f64 = q.iter().map(|v| v * v).sum();
    if !n.is_finite() || (n - 1.).abs() > 1e-3 {
        return Err(ContactError::InvalidRotation);
    }
    Ok(quat_norm(q))
}
fn normalized_mul(a: Quat, b: Quat) -> Quat {
    quat_norm(quat_mul(a, b))
}
pub fn corrected_local_rotations(
    observed: ArmRotations,
    correction: ContactCorrection,
) -> Result<[Quat; 3], ContactError> {
    for q in observed.original_local {
        checked_rotation(q)?;
    }
    match correction {
        ContactCorrection::Unchanged => Ok(observed.original_local),
        ContactCorrection::Corrected {
            upper_swing,
            lower_swing,
            ..
        } => {
            let up = checked_rotation(upper_swing)?;
            let lo = checked_rotation(lower_swing)?;
            let world = observed.world.map(checked_rotation);
            let [w0, w1, w2] = world;
            let [p0, p1, p2] = observed.parent_world.map(checked_rotation);
            let w0 = w0?;
            let w1 = w1?;
            let w2 = w2?;
            let p0 = p0?;
            let p1 = p1?;
            let p2 = p2?;
            let swing_both = normalized_mul(lo, up);
            let new_upper_world = normalized_mul(up, w0);
            let new_lower_world = normalized_mul(swing_both, w1);
            let new_lower_parent = normalized_mul(up, p1);
            let new_wrist_parent = normalized_mul(swing_both, p2);
            let out = [
                normalized_mul(quat_invert(p0), new_upper_world),
                normalized_mul(quat_invert(new_lower_parent), new_lower_world),
                normalized_mul(quat_invert(new_wrist_parent), w2),
            ];
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn limits() -> Limits {
        Limits {
            identity_fraction: 1e-4,
            max_upper_radians: 1.5,
            max_lower_radians: 1.5,
        }
    }
    fn arm() -> Arm {
        Arm {
            shoulder: [0., 0., 0.],
            elbow: [0.5, 0.5, 0.],
            wrist: [1., 0., 0.],
        }
    }
    #[test]
    fn exact_identity_and_refusals() {
        assert!(matches!(
            solve_target(arm(), arm().wrist, limits()),
            Ok(ContactCorrection::Unchanged)
        ));
        assert!(matches!(
            solve_target(arm(), [3., 0., 0.], limits()),
            Err(ContactError::Unreachable)
        ));
        assert!(matches!(
            solve_target(arm(), [f64::NAN, 0., 0.], limits()),
            Err(ContactError::NonFinite)
        ));
        assert!(matches!(
            solve_target(arm(), [0.5, 0.5, 0.], limits()),
            Err(ContactError::SingularPole)
        ));
    }
    #[test]
    fn corrected_chain_preserves_lengths_and_world_endpoint() {
        let a = arm();
        let t = [0.8, 0.1, 0.2];
        let ContactCorrection::Corrected {
            elbow,
            wrist,
            upper_swing,
            lower_swing,
            ..
        } = solve_target(a, t, limits()).unwrap()
        else {
            panic!("expected correction")
        };
        assert!(
            dist(
                add(a.shoulder, from_quat(upper_swing, sub(a.elbow, a.shoulder))),
                elbow
            ) < 1e-8
        );
        assert!(
            dist(
                add(
                    elbow,
                    from_quat(lower_swing, from_quat(upper_swing, sub(a.wrist, a.elbow)))
                ),
                wrist
            ) < 1e-8
        );
        assert!((dist(a.shoulder, elbow) - dist(a.shoulder, a.elbow)).abs() < 1e-8);
        assert!((dist(elbow, wrist) - dist(a.elbow, a.wrist)).abs() < 1e-8);
    }
    #[test]
    fn normalized_palm_coordinates_roundtrip() {
        let frame = PalmFrame::from_landmarks(Palm {
            wrist: [0., 0., 0.],
            middle: [0., 1., 0.],
            index: [1., 1., 0.],
            pinky: [-1., 1., 0.],
        })
        .unwrap();
        let p = [0.3, 1.1, 0.8];
        let coord = frame.normalized_landmark(p).unwrap();
        assert!(dist(frame.world_landmark(coord).unwrap(), p) < 1e-12);
    }
}
