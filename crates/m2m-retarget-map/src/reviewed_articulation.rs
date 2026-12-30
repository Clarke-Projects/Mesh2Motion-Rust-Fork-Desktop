//! Explicit authored secondary hinge articulation. Joint names and anatomy
//! are deliberately absent. A hinge may be a jaw, beak, claw or mechanical
//! part. This adds only reviewed local rotation offsets; it cannot extract
//! nonexistent original motion, infer facial semantics or prove collision
//! freedom. The host must bind review to actual immutable rig, bind transform,
//! weighted geometry and selected base clip before constructing a plan.
use crate::retarget_quat::quat_mul;
use std::collections::BTreeSet;

const MAX_JOINTS: usize = 4096;
const MAX_HINGES: usize = 64;
const MAX_CURVE_KEYS: usize = 16_384;
const LOCAL_QUAT_ROUNDING: f64 = 1e-6;
type Q = [f64; 4];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Graph,
    Hinge,
    Scope,
    Support,
    Isolation,
    Witness,
    Axis,
    Range,
    Curve,
    Budget,
    Sample,
    Quaternion,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AngleKey {
    pub time: f64,
    pub radians: f64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CurveMode {
    Linear,
    Step,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewedHinge {
    pub joint: usize,
    /// Exact parent observed in the reviewed rig; never a guessed root.
    pub parent: usize,
    /// Complete affected subtree including the driven joint itself, in
    /// ascending stable palette order. All descendants inherit world motion.
    pub confirmed_affected: Vec<usize>,
    /// Axis in the base local rotation's pre-scale coordinates, XY Z,
    /// right-hand positive. This is not a world-space axis.
    pub local_axis: [f64; 3],
    /// Explicit allowable signed offset around zero. Not a learned range.
    pub range: [f64; 2],
    /// Direct area×weight support inside the explicitly reviewed source
    /// face region, in the same coordinates and palette as total support.
    /// No implicit region selection from colors, names or topology.
    pub region_support: Vec<f64>,
    /// Confirmed maximum fraction of this affected subtree's total weighted
    /// support outside the selected source face region. This is only an
    /// isolation screen, not proof of safe motion.
    pub max_outside_support_fraction: f64,
    pub mode: CurveMode,
    pub keys: Vec<AngleKey>,
}
#[derive(Clone, Debug, PartialEq)]
struct Hinge {
    reviewed: ReviewedHinge,
    axis: [f64; 3],
    outside_support_fraction: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    duration: f64,
    joint_count: usize,
    hinges: Vec<Hinge>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationEdit {
    pub joint: usize,
    pub offset_radians: f64,
    pub value_xyzw: Q,
}
fn norm(q: Q) -> f64 {
    q[0].hypot(q[1]).hypot(q[2]).hypot(q[3])
}
fn unit(q: Q) -> Result<Q, Error> {
    let n = norm(q);
    if !n.is_finite() || (n - 1.).abs() > LOCAL_QUAT_ROUNDING {
        return Err(Error::Quaternion);
    }
    Ok(q.map(|v| v / n))
}
impl Plan {
    /// Build atomically from a reviewed graph and area×weight support for
    /// one qualified immutable mesh binding. Support is evidence that the
    /// subtree influences real geometry, not an assignment of anatomy.
    /// No overlapping subtrees: nested explicit articulation composition
    /// requires separate sequencing/qualification, rather than double drive.
    pub fn new(
        parents: &[Option<usize>],
        direct_support: &[f64],
        duration: f64,
        hinges: Vec<ReviewedHinge>,
    ) -> Result<Self, Error> {
        if parents.is_empty()
            || parents.len() > MAX_JOINTS
            || parents
                .iter()
                .enumerate()
                .any(|(i, p)| p.is_some_and(|p| p >= i))
        {
            return Err(Error::Graph);
        }
        let total_support = direct_support.iter().sum::<f64>();
        if direct_support.len() != parents.len()
            || direct_support.iter().any(|x| !x.is_finite() || *x < 0.)
            || !total_support.is_finite()
            || total_support <= 0.
        {
            return Err(Error::Support);
        }
        if !duration.is_finite() || duration <= 0. {
            return Err(Error::Curve);
        }
        if hinges.is_empty() || hinges.len() > MAX_HINGES {
            return Err(Error::Budget);
        }
        let mut keys = 0usize;
        let mut occupied = BTreeSet::new();
        let mut out = Vec::with_capacity(hinges.len());
        for h in hinges {
            if parents.get(h.joint).copied().flatten() != Some(h.parent) {
                return Err(Error::Hinge);
            }
            let mut in_scope = vec![false; parents.len()];
            for (i, p) in parents.iter().enumerate() {
                in_scope[i] = i == h.joint || p.is_some_and(|j| in_scope[j]);
            }
            let actual = in_scope
                .iter()
                .enumerate()
                .filter_map(|(i, &v)| v.then_some(i))
                .collect::<Vec<_>>();
            if actual != h.confirmed_affected || actual.iter().any(|i| !occupied.insert(*i)) {
                return Err(Error::Scope);
            }
            let affected_total = actual.iter().map(|&i| direct_support[i]).sum::<f64>();
            if affected_total <= 0. {
                return Err(Error::Support);
            }
            if h.region_support.len() != direct_support.len()
                || h.region_support
                    .iter()
                    .zip(direct_support)
                    .any(|(&inside, &total)| !inside.is_finite() || inside < 0. || inside > total)
                || !h.max_outside_support_fraction.is_finite()
                || !(0. ..1.).contains(&h.max_outside_support_fraction)
            {
                return Err(Error::Isolation);
            }
            let inside = actual.iter().map(|&i| h.region_support[i]).sum::<f64>();
            let outside_support_fraction = (affected_total - inside) / affected_total;
            if inside <= 0.
                || !outside_support_fraction.is_finite()
                || outside_support_fraction > h.max_outside_support_fraction
            {
                return Err(Error::Isolation);
            }
            let [x, y, z] = h.local_axis;
            let n = x.hypot(y).hypot(z);
            if !n.is_finite() || n <= 0. {
                return Err(Error::Axis);
            }
            let axis = h.local_axis.map(|v| v / n);
            let [min, max] = h.range;
            if !min.is_finite()
                || !max.is_finite()
                || min < -std::f64::consts::PI
                || max > std::f64::consts::PI
                || min > 0.
                || max < 0.
                || min == max
            {
                return Err(Error::Range);
            }
            keys = keys.checked_add(h.keys.len()).ok_or(Error::Budget)?;
            if keys > MAX_CURVE_KEYS {
                return Err(Error::Budget);
            }
            // Require explicit coverage of the entire selected clip. No
            // inferred looping, implicit neutral endpoint or extrapolation.
            if h.keys.len() < 2
                || h.keys.first().map(|k| k.time) != Some(0.)
                || h.keys.last().map(|k| k.time) != Some(duration)
                || h.keys.iter().any(|k| {
                    !k.time.is_finite()
                        || !k.radians.is_finite()
                        || k.radians < min
                        || k.radians > max
                })
                || h.keys.windows(2).any(|k| k[0].time >= k[1].time)
            {
                return Err(Error::Curve);
            }
            out.push(Hinge {
                reviewed: h,
                axis,
                outside_support_fraction,
            });
        }
        Ok(Self {
            duration,
            joint_count: parents.len(),
            hinges: out,
        })
    }
    pub fn hinges(&self) -> impl Iterator<Item = &ReviewedHinge> {
        self.hinges.iter().map(|h| &h.reviewed)
    }
    pub fn outside_support_fractions(&self) -> impl Iterator<Item = f64> + '_ {
        self.hinges.iter().map(|h| h.outside_support_fraction)
    }
    /// Evaluate only selected rotation channels against this frame's actual
    /// base pose. Offsets are additive, not a replacement of head/gait motion.
    /// Disabled/neutral offset preserves the selected input bit-for-bit;
    /// all unselected tracks, positions, scales, keys and metadata are host
    /// responsibility and must remain unchanged.
    pub fn sample(&self, time: f64, base_xyzw: &[Q]) -> Result<Vec<RotationEdit>, Error> {
        if !time.is_finite()
            || time < 0.
            || time > self.duration
            || base_xyzw.len() != self.joint_count
        {
            return Err(Error::Sample);
        }
        let mut edits = Vec::with_capacity(self.hinges.len());
        for h in &self.hinges {
            let r = &h.reviewed;
            let upper = r.keys.partition_point(|k| k.time <= time);
            let a = r.keys[upper - 1];
            let angle = match (r.mode, r.keys.get(upper)) {
                (CurveMode::Linear, Some(b)) => {
                    let u = (time - a.time) / (b.time - a.time);
                    // Bound rounding at endpoints only; source values are
                    // already strictly validated against the declared range.
                    (a.radians + u * (b.radians - a.radians)).clamp(r.range[0], r.range[1])
                }
                _ => a.radians,
            };
            let base = base_xyzw[r.joint];
            let validated = unit(base)?;
            let value_xyzw = if angle == 0. {
                base
            } else {
                let (s, c) = (angle * 0.5).sin_cos();
                let [x, y, z] = h.axis;
                unit(quat_mul(validated, [x * s, y * s, z * s, c]))?
            };
            edits.push(RotationEdit {
                joint: r.joint,
                offset_radians: angle,
                value_xyzw,
            });
        }
        Ok(edits)
    }
}
/// A reviewed pair of actual post-skin landmark points must have its
/// nonnegative distance inside the explicit interval at this sample. Actual
/// immutable source IDs, sample time, and baseline/edited scene identity
/// are host responsibility. This test does not claim penetration freedom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GapWitness {
    pub a: [f64; 3],
    pub b: [f64; 3],
    pub allowed: [f64; 2],
}
/// Measured protected surface landmark before/after this articulation,
/// using the same actual base gait time, not bind pose as a substitute.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldOutWitness {
    pub before: [f64; 3],
    pub after: [f64; 3],
    pub max_displacement: f64,
}
fn distance(a: [f64; 3], b: [f64; 3]) -> Result<f64, Error> {
    let v = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
    if !v.is_finite() {
        return Err(Error::Witness);
    }
    Ok(v)
}
/// Screen an explicitly selected surface witness set. Require both types:
/// articulation gap/range AND protected geometry comparison. A caller must
/// not infer whole-mesh safety from these bounded sampled distances.
pub fn verify_surface_witnesses(
    gaps: &[GapWitness],
    held_out: &[HeldOutWitness],
) -> Result<(), Error> {
    if gaps.is_empty()
        || held_out.is_empty()
        || gaps.len().saturating_add(held_out.len()) > 1_000_000
    {
        return Err(Error::Witness);
    }
    for g in gaps {
        let [lo, hi] = g.allowed;
        if !lo.is_finite() || !hi.is_finite() || lo < 0. || lo > hi {
            return Err(Error::Witness);
        }
        let d = distance(g.a, g.b)?;
        if d < lo || d > hi {
            return Err(Error::Witness);
        }
    }
    for h in held_out {
        if !h.max_displacement.is_finite()
            || h.max_displacement < 0.
            || distance(h.before, h.after)? > h.max_displacement
        {
            return Err(Error::Witness);
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    const PARENTS: [Option<usize>; 6] = [None, Some(0), Some(1), Some(2), Some(1), Some(4)];
    const SUPPORT: [f64; 6] = [1., 1., 0.4, 0.1, 0.2, 0.3];
    fn hinge() -> ReviewedHinge {
        ReviewedHinge {
            joint: 2,
            parent: 1,
            confirmed_affected: vec![2, 3],
            local_axis: [2., 0., 0.],
            range: [-1., 1.],
            region_support: vec![0., 0., 0.4, 0.1, 0.2, 0.3],
            max_outside_support_fraction: 0.1,
            mode: CurveMode::Linear,
            keys: vec![
                AngleKey {
                    time: 0.,
                    radians: 0.,
                },
                AngleKey {
                    time: 0.5,
                    radians: 1.,
                },
                AngleKey {
                    time: 1.,
                    radians: 0.,
                },
            ],
        }
    }
    #[test]
    fn exact_neutral_and_noncommuting_local_additive() {
        let p = Plan::new(&PARENTS, &SUPPORT, 1., vec![hinge()]).unwrap();
        let n = std::f64::consts::FRAC_1_SQRT_2;
        let mut q = [[0., 0., 0., 1.]; 6];
        // Nonidentity base: 90 degrees about Z.
        q[2] = [-0., 0., n, n];
        let neutral = p.sample(0., &q).unwrap()[0];
        assert_eq!(neutral.value_xyzw.map(f64::to_bits), q[2].map(f64::to_bits));
        let edit = p.sample(0.25, &q).unwrap()[0];
        assert_eq!(edit.joint, 2);
        assert_eq!(edit.offset_radians, 0.5);
        let (s, c) = (0.25_f64).sin_cos();
        // Direct hand-derived Rz * Rx (the reverse has negative y).
        for (a, b) in edit
            .value_xyzw
            .into_iter()
            .zip([n * s, n * s, n * c, n * c])
        {
            assert!((a - b).abs() < 1e-14);
        }
        assert_eq!(p.sample(1., &q).unwrap()[0], neutral);
    }
    #[test]
    fn two_independent_weighted_subtrees_and_step_are_explicit() {
        let mut second = hinge();
        second.joint = 4;
        second.confirmed_affected = vec![4, 5];
        second.local_axis = [0., 0., 1.];
        second.mode = CurveMode::Step;
        second.keys[1].radians = -0.5;
        let p = Plan::new(&PARENTS, &SUPPORT, 1., vec![hinge(), second]).unwrap();
        let q = [[0., 0., 0., 1.]; 6];
        let edits = p.sample(0.75, &q).unwrap();
        assert_eq!(
            edits
                .iter()
                .map(|e| (e.joint, e.offset_radians))
                .collect::<Vec<_>>(),
            vec![(2, 0.5), (4, -0.5)]
        );
        assert!(edits[1].value_xyzw[2] < 0.);
        assert_eq!(p.hinges().count(), 2);
    }
    #[test]
    fn measured_gap_and_protected_landmarks_are_both_required() {
        let mut gap = GapWitness {
            a: [0.; 3],
            b: [0., 0.2, 0.],
            allowed: [0.19, 0.21],
        };
        let mut held = HeldOutWitness {
            before: [1., 0., 0.],
            after: [1., 0., 0.],
            max_displacement: 0.01,
        };
        assert_eq!(verify_surface_witnesses(&[gap], &[held]), Ok(()));
        assert_eq!(verify_surface_witnesses(&[gap], &[]), Err(Error::Witness));
        gap.b = [0., 0.1, 0.];
        assert_eq!(
            verify_surface_witnesses(&[gap], &[held]),
            Err(Error::Witness)
        );
        gap.b = [0., 0.2, 0.];
        held.after = [1.02, 0., 0.];
        assert_eq!(
            verify_surface_witnesses(&[gap], &[held]),
            Err(Error::Witness)
        );
    }
    #[test]
    fn malformed_or_unsupported_articulation_refused() {
        let mut h = hinge();
        h.confirmed_affected = vec![2];
        assert_eq!(
            Plan::new(&PARENTS, &SUPPORT, 1., vec![h]),
            Err(Error::Scope)
        );
        assert_eq!(
            Plan::new(&PARENTS, &SUPPORT, 1., vec![hinge(), hinge()]),
            Err(Error::Scope)
        );
        let mut h = hinge();
        h.region_support[2] = 0.05;
        assert_eq!(
            Plan::new(&PARENTS, &SUPPORT, 1., vec![h]),
            Err(Error::Isolation)
        );
        let mut support = SUPPORT;
        support[2] = 0.;
        support[3] = 0.;
        assert_eq!(
            Plan::new(&PARENTS, &support, 1., vec![hinge()]),
            Err(Error::Support)
        );
        let mut h = hinge();
        h.local_axis = [0.; 3];
        assert_eq!(Plan::new(&PARENTS, &SUPPORT, 1., vec![h]), Err(Error::Axis));
        let mut h = hinge();
        h.keys[1].radians = 2.;
        assert_eq!(
            Plan::new(&PARENTS, &SUPPORT, 1., vec![h]),
            Err(Error::Curve)
        );
        let mut h = hinge();
        h.keys[2].time = 0.75;
        assert_eq!(
            Plan::new(&PARENTS, &SUPPORT, 1., vec![h]),
            Err(Error::Curve)
        );
        let p = Plan::new(&PARENTS, &SUPPORT, 1., vec![hinge()]).unwrap();
        let mut q = [[0., 0., 0., 1.]; 6];
        q[2] = [0.; 4];
        assert_eq!(p.sample(0.5, &q), Err(Error::Quaternion));
        assert_eq!(p.sample(-0.1, &q), Err(Error::Sample));
    }
}
