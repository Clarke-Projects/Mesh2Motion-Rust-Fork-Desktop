//! Qualified one-joint swing/twist and pelvis-position slice of Retargeter.
//! No clip bake, armature traversal, sampling, chain or editor mutation.
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
pub type Vec3 = [f64; 3];
pub type Quat = [f64; 4];
/// Column-vector affine, contiguous 3-component columns, translation at 9..12.
pub type Affine = [f64; 12];
// Shipped meshopt/SNORM tracks produce small posed basis errors (observed
// max scale spread 3.55e-5, normalized column dot 2.8e-5). Permit a bounded
// numeric projection only, not substantive nonuniform scale/shear.
const MATRIX_TOLERANCE: f64 = 1e-4;
const AXIS_TOLERANCE: f64 = 1e-4;
const MIN_SCALE: f64 = 1e-10;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionError {
    DuplicateSourceId,
    DuplicateTargetId,
    UnknownSourceId,
    UnknownTargetId,
    DuplicateSourceBinding,
    DuplicateTargetBinding,
    UnmappedPair,
    NonFinite,
    Singular,
    NonUniformScale,
    Sheared,
    Reflection,
    InvalidAxes,
    AmbiguousAntiparallelSwing,
    InvalidHipHeight,
    InconsistentRestEvidence,
}
/// Distinct stable IDs may coincide numerically across the two rigs. A binding
/// proves exact source→target pair membership and one-to-one mapping.
#[derive(Debug, Clone)]
pub struct MotionBindings {
    pairs: BTreeMap<u32, u32>,
    source: BTreeSet<u32>,
    target: BTreeSet<u32>,
}
impl MotionBindings {
    pub fn new(source: &[u32], target: &[u32], pairs: &[(u32, u32)]) -> Result<Self, MotionError> {
        let s: BTreeSet<_> = source.iter().copied().collect();
        let t: BTreeSet<_> = target.iter().copied().collect();
        if s.len() != source.len() {
            return Err(MotionError::DuplicateSourceId);
        }
        if t.len() != target.len() {
            return Err(MotionError::DuplicateTargetId);
        }
        let mut p = BTreeMap::new();
        let mut used = BTreeSet::new();
        for &(si, ti) in pairs {
            if !s.contains(&si) {
                return Err(MotionError::UnknownSourceId);
            }
            if !t.contains(&ti) {
                return Err(MotionError::UnknownTargetId);
            }
            if p.insert(si, ti).is_some() {
                return Err(MotionError::DuplicateSourceBinding);
            }
            if !used.insert(ti) {
                return Err(MotionError::DuplicateTargetBinding);
            }
        }
        Ok(Self {
            pairs: p,
            source: s,
            target: t,
        })
    }
    fn check(&self, s: u32, t: u32) -> Result<(), MotionError> {
        if !self.source.contains(&s) {
            return Err(MotionError::UnknownSourceId);
        }
        if !self.target.contains(&t) {
            return Err(MotionError::UnknownTargetId);
        }
        if self.pairs.get(&s) != Some(&t) {
            return Err(MotionError::UnmappedPair);
        }
        Ok(())
    }
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn scale(v: Vec3, s: f64) -> Vec3 {
    v.map(|x| x * s)
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn length(v: Vec3) -> f64 {
    dot(v, v).sqrt()
}
fn finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite())
}
fn qnorm(q: Quat) -> Result<Quat, MotionError> {
    if !finite(&q) {
        return Err(MotionError::NonFinite);
    }
    let len = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    if !len.is_finite() || len < MIN_SCALE {
        return Err(MotionError::Singular);
    }
    Ok(q.map(|x| x / len))
}
fn qmul(a: Quat, b: Quat) -> Quat {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        ax * bw + aw * bx + ay * bz - az * by,
        ay * bw + aw * by + az * bx - ax * bz,
        az * bw + aw * bz + ax * by - ay * bx,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}
fn qinv(q: Quat) -> Quat {
    [-q[0], -q[1], -q[2], q[3]]
}
fn rotate(q: Quat, v: Vec3) -> Vec3 {
    let p = [q[0], q[1], q[2]];
    let u = cross(p, v);
    let uu = cross(p, u);
    add(v, scale(add(scale(u, q[3]), uu), 2.))
}
// Conventional Three-compatible matrix→quaternion, with normalization of the
// bounded numerical residual. Never called on a rejected affine.
fn rotation_of(c: [Vec3; 3]) -> Result<Quat, MotionError> {
    let [m11, m21, m31] = c[0];
    let [m12, m22, m32] = c[1];
    let [m13, m23, m33] = c[2];
    let trace = m11 + m22 + m33;
    let q = if trace > 0. {
        let s = 0.5 / (trace + 1.).sqrt();
        [(m32 - m23) * s, (m13 - m31) * s, (m21 - m12) * s, 0.25 / s]
    } else if m11 > m22 && m11 > m33 {
        let s = 2. * (1. + m11 - m22 - m33).sqrt();
        [0.25 * s, (m12 + m21) / s, (m13 + m31) / s, (m32 - m23) / s]
    } else if m22 > m33 {
        let s = 2. * (1. + m22 - m11 - m33).sqrt();
        [(m12 + m21) / s, 0.25 * s, (m23 + m32) / s, (m13 - m31) / s]
    } else {
        let s = 2. * (1. + m33 - m11 - m22).sqrt();
        [(m13 + m31) / s, (m23 + m32) / s, 0.25 * s, (m21 - m12) / s]
    };
    qnorm(q)
}
#[derive(Debug, Clone, Copy)]
pub struct Similarity {
    rotation: Quat,
    translation: Vec3,
    scale: f64,
}
impl Similarity {
    /// Require positive proper near-similarity; reject shear, meaningful scale
    /// anisotropy, reflection and singular/nonfinite evidence. No matrix fallback.
    pub fn from_affine(m: Affine) -> Result<Self, MotionError> {
        if !finite(&m) {
            return Err(MotionError::NonFinite);
        }
        let cols = [[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]];
        let ls = cols.map(length);
        if ls.iter().any(|l| !l.is_finite() || *l < MIN_SCALE) {
            return Err(MotionError::Singular);
        }
        let unit: [Vec3; 3] = std::array::from_fn(|i| scale(cols[i], 1. / ls[i]));
        let det = dot(unit[0], cross(unit[1], unit[2]));
        if !det.is_finite() || det.abs() < MIN_SCALE {
            return Err(MotionError::Singular);
        }
        if det < 0. {
            return Err(MotionError::Reflection);
        }
        let lo = ls[0].min(ls[1]).min(ls[2]);
        let hi = ls[0].max(ls[1]).max(ls[2]);
        if (hi - lo) / hi > MATRIX_TOLERANCE {
            return Err(MotionError::NonUniformScale);
        }
        if dot(unit[0], unit[1])
            .abs()
            .max(dot(unit[0], unit[2]).abs())
            .max(dot(unit[1], unit[2]).abs())
            > MATRIX_TOLERANCE
        {
            return Err(MotionError::Sheared);
        }
        Ok(Self {
            rotation: rotation_of(unit)?,
            translation: [m[9], m[10], m[11]],
            scale: (ls[0] + ls[1] + ls[2]) / 3.,
        })
    }
    pub fn rotation(self) -> Quat {
        self.rotation
    }
    pub fn translation(self) -> Vec3 {
        self.translation
    }
    pub fn to_local_position(self, world: Vec3) -> Result<Vec3, MotionError> {
        if !finite(&world) {
            return Err(MotionError::NonFinite);
        }
        let p = scale(
            rotate(qinv(self.rotation), sub(world, self.translation)),
            1. / self.scale,
        );
        if !finite(&p) {
            return Err(MotionError::NonFinite);
        }
        Ok(p)
    }
    fn to_world_position(self, local: Vec3) -> Vec3 {
        add(
            self.translation,
            rotate(self.rotation, scale(local, self.scale)),
        )
    }
}
fn axes(a: Vec3, b: Vec3) -> Result<(Vec3, Vec3), MotionError> {
    if !finite(&a) || !finite(&b) {
        return Err(MotionError::NonFinite);
    }
    let la = length(a);
    let lb = length(b);
    if (la - 1.).abs() > AXIS_TOLERANCE
        || (lb - 1.).abs() > AXIS_TOLERANCE
        || dot(a, b).abs() > AXIS_TOLERANCE
    {
        return Err(MotionError::InvalidAxes);
    }
    Ok((scale(a, 1. / la), scale(b, 1. / lb)))
}
fn swing(a: Vec3, b: Vec3) -> Result<Quat, MotionError> {
    let d = dot(a, b);
    if d < -0.999999 {
        return Err(MotionError::AmbiguousAntiparallelSwing);
    }
    if d > 0.999999 {
        return Ok([0., 0., 0., 1.]);
    }
    let c = cross(a, b);
    qnorm([c[0], c[1], c[2], 1. + d])
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JointRotationRequest {
    pub source_id: u32,
    pub target_id: u32,
    pub source_world: Affine,
    pub target_parent: Affine,
    pub target_rest: Affine,
    pub source_swing: Vec3,
    pub source_twist: Vec3,
    pub target_swing: Vec3,
    pub target_twist: Vec3,
}
/// TS applyChain's single-joint branch in qualified positive uniform space.
/// Source axes/target axes are explicit rig-item rest axes; hierarchy and
/// chain membership must already be qualified. Antiparallel swing ambiguity is
/// intentionally rejected instead of choosing TS's arbitrary fallback axis.
pub fn retarget_joint(b: &MotionBindings, r: &JointRotationRequest) -> Result<Quat, MotionError> {
    b.check(r.source_id, r.target_id)?;
    let source = Similarity::from_affine(r.source_world)?;
    let parent = Similarity::from_affine(r.target_parent)?;
    let rest = Similarity::from_affine(r.target_rest)?;
    let (ss, st) = axes(r.source_swing, r.source_twist)?;
    let (ts, tt) = axes(r.target_swing, r.target_twist)?;
    let source_swing = rotate(source.rotation, ss);
    let source_twist = rotate(source.rotation, st);
    let neutral = qnorm(qmul(parent.rotation, rest.rotation))?;
    let swing_rot = qnorm(qmul(swing(rotate(neutral, ts), source_swing)?, neutral))?;
    let world = qnorm(qmul(swing(rotate(swing_rot, tt), source_twist)?, swing_rot))?;
    qnorm(qmul(qinv(parent.rotation), world))
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PelvisRequest {
    pub source_id: u32,
    pub target_id: u32,
    pub source_animated: Vec3,
    pub source_rest_actual: Affine,
    pub target_rest_actual: Affine,
    pub target_rest_parent_actual: Affine,
    pub source_rest: Vec3,
    pub source_scalar: f64,
    pub target_scalar: f64,
    pub target_parent: Affine,
    pub target_rest_local: Vec3,
}
/// Explicit pelvis chain only: actual source rest and target rest world
/// evidence are distinct from current parent pose. Scalar is the actual
/// positive rest pelvis height (TS Rig.scalar), no name or zero/default guess.
/// No root-motion bone fallback, root correction, or per-frame bake.
pub fn retarget_pelvis(b: &MotionBindings, r: &PelvisRequest) -> Result<Vec3, MotionError> {
    b.check(r.source_id, r.target_id)?;
    if !finite(&r.source_animated)
        || !finite(&r.source_rest)
        || !finite(&r.target_rest_local)
        || !r.source_scalar.is_finite()
        || !r.target_scalar.is_finite()
    {
        return Err(MotionError::NonFinite);
    }
    if r.source_scalar <= MIN_SCALE || r.target_scalar <= MIN_SCALE {
        return Err(MotionError::InvalidHipHeight);
    }
    let source_rest = Similarity::from_affine(r.source_rest_actual)?;
    let target_rest = Similarity::from_affine(r.target_rest_actual)?;
    let target_rest_parent = Similarity::from_affine(r.target_rest_parent_actual)?;
    let close = |a: f64, b: f64| (a - b).abs() <= MATRIX_TOLERANCE * a.abs().max(b.abs()).max(1.);
    if !r
        .source_rest
        .iter()
        .zip(source_rest.translation)
        .all(|(&a, b)| close(a, b))
        || !close(r.source_scalar, source_rest.translation[1])
        || !close(r.target_scalar, target_rest.translation[1])
        || !target_rest_parent
            .to_world_position(r.target_rest_local)
            .iter()
            .zip(target_rest.translation)
            .all(|(&a, b)| close(a, b))
    {
        return Err(MotionError::InconsistentRestEvidence);
    }
    let parent = Similarity::from_affine(r.target_parent)?;
    let offset = scale(
        sub(r.source_animated, r.source_rest),
        r.target_scalar / r.source_scalar,
    );
    let world = add(parent.to_world_position(r.target_rest_local), offset);
    parent.to_local_position(world)
}
