//! Experimental, opt-in anatomical registration and its world rotation
//! delta transport. No pose mutation, inference of parity, chain construction,
//! constraint bypass, or legacy route changes. Input orientations are XYZW;
//! caller must provide finite rotations from a verified rigid pose frame.
use crate::retarget_humanchain::build_mapped_chain_configs;
use std::collections::{BTreeMap, BTreeSet};

pub type Vec3 = [f64; 3];
pub type Quat = [f64; 4];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidAxis,
    AmbiguousFrame,
    InvalidQuaternion,
    InvalidGraph,
    InvalidMapping,
    InvalidChain,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parity {
    Proper,
    Reflected,
}
/// Three independently observed corresponding directed anatomical axes.
/// Forward is necessary to disambiguate reflection from a 180° rotation.
/// No default world fallback, and callers must resolve conflicting evidence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameEvidence {
    pub side: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    axes: [Vec3; 3],
    sign: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Registration {
    source: Frame,
    target: Frame,
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn scale(a: Vec3, m: f64) -> Vec3 {
    a.map(|v| v * m)
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(v: Vec3) -> Result<Vec3, Error> {
    if v.iter().any(|v| !v.is_finite()) {
        return Err(Error::InvalidAxis);
    }
    let n = v[0].hypot(v[1]).hypot(v[2]);
    if n <= 0. || !n.is_finite() {
        return Err(Error::InvalidAxis);
    }
    Ok(v.map(|x| x / n))
}
fn frame(e: FrameEvidence) -> Result<Frame, Error> {
    let x = unit(e.side)?;
    let v = unit(e.up)?;
    let f = unit(e.forward)?;
    let u = sub(v, scale(x, dot(v, x)));
    // Orthogonal evidence cannot be inferred from nearly collinear axes.
    if dot(u, u) < 0.25 {
        return Err(Error::AmbiguousFrame);
    }
    let y = unit(u)?;
    let normal = unit(cross(x, y))?;
    let alignment = dot(normal, f);
    // Independently observed forward must resolve the normal's sign strongly.
    if alignment.abs() < 0.5 {
        return Err(Error::AmbiguousFrame);
    }
    let sign = alignment.signum();
    Ok(Frame {
        axes: [x, y, scale(normal, sign)],
        sign,
    })
}
fn qnorm(q: Quat) -> Result<Quat, Error> {
    if q.iter().any(|x| !x.is_finite()) {
        return Err(Error::InvalidQuaternion);
    }
    let n = q[0].hypot(q[1]).hypot(q[2]).hypot(q[3]);
    if !n.is_finite() || n <= 0. {
        return Err(Error::InvalidQuaternion);
    }
    Ok(q.map(|x| x / n))
}
fn inverse(q: Quat) -> Quat {
    [-q[0], -q[1], -q[2], q[3]]
}
fn mul(a: Quat, b: Quat) -> Quat {
    let [x, y, z, w] = a;
    let [i, j, k, r] = b;
    [
        w * i + x * r + y * k - z * j,
        w * j - x * k + y * r + z * i,
        w * k + x * j - y * i + z * r,
        w * r - x * i - y * j - z * k,
    ]
}
impl Registration {
    pub fn from_evidence(source: FrameEvidence, target: FrameEvidence) -> Result<Self, Error> {
        Ok(Self {
            source: frame(source)?,
            target: frame(target)?,
        })
    }
    pub fn parity(&self) -> Parity {
        if self.source.sign == self.target.sign {
            Parity::Proper
        } else {
            Parity::Reflected
        }
    }
    /// B=T*S^t is orthogonal, potentially improper. Corresponding polar
    /// direction transport; callers must separately decide translation scale.
    pub fn direction(&self, v: Vec3) -> Result<Vec3, Error> {
        if v.iter().any(|x| !x.is_finite()) {
            return Err(Error::InvalidAxis);
        }
        let coeff = self.source.axes.map(|a| dot(a, v));
        let out = std::array::from_fn(|i| {
            (0..3)
                .map(|j| self.target.axes[j][i] * coeff[j])
                .sum::<f64>()
        });
        if out.iter().any(|x| !x.is_finite()) {
            return Err(Error::InvalidAxis);
        }
        Ok(out)
    }
    /// For an orthogonal B, R'=B R B^t has quaternion pseudovector
    /// det(B)*B*q.xyz, with unchanged scalar. Even for a reflected B,
    /// the result is a proper rotation (not a reflected skeleton).
    pub fn delta(&self, q: Quat) -> Result<Quat, Error> {
        let q = qnorm(q)?;
        let sign = self.source.sign * self.target.sign;
        let v = scale(self.direction([q[0], q[1], q[2]])?, sign);
        qnorm([v[0], v[1], v[2], q[3]])
    }
    /// Target desired local orientation. Parent CURRENT world orientation
    /// is required, including explicit identity for a root. No guessed
    /// identity parent and no changes to target local position or scale.
    /// This is orientation transport, not endpoint/contact IK or a limiter.
    pub fn local_rotation(
        &self,
        source_rest: Quat,
        source_current: Quat,
        target_rest: Quat,
        target_parent_current: Quat,
    ) -> Result<Quat, Error> {
        let s0 = qnorm(source_rest)?;
        let s = qnorm(source_current)?;
        let t0 = qnorm(target_rest)?;
        let p = qnorm(target_parent_current)?;
        let d = self.delta(mul(s, inverse(s0)))?;
        qnorm(mul(inverse(p), mul(d, t0)))
    }
}
const MAX_JOINTS: usize = 4096;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RotationDriver {
    /// Actual ordinary chain slot pair (including single-joint spine).
    Direct { source: usize },
    /// Actual multi-slot spine interpolation using first/last source worlds.
    SpineEnds { first: usize, last: usize },
    /// No explicit local rotation write by this route.
    None,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoverageRow {
    pub target: usize,
    /// Accepted map ID, independent of whether the legacy chain uses it.
    pub mapped_source: Option<usize>,
    pub rotation: RotationDriver,
    pub pelvis_translation: Option<usize>,
    /// Nearest ancestor whose local rotation/translation is explicitly driven.
    /// This is structural inheritance, not evidence of nonzero motion.
    pub driven_ancestor: Option<usize>,
}
/// Exact structural coverage for the existing non-identity Human custom route:
/// use the actual ordered frozen chain builder and simulate the resolved slots
/// in apply_frame. Unique display names and topologically sorted palettes are
/// required; refuse ambiguities instead of asserting wrong joint identities.
/// This reports scheduled writes, not actual motion magnitude or quality.
pub fn legacy_coverage(
    source_names: &[&str],
    target_names: &[&str],
    target_parents: &[Option<usize>],
    mapping: &[(usize, usize)],
) -> Result<Vec<CoverageRow>, Error> {
    if source_names.is_empty()
        || target_names.is_empty()
        || source_names.len() > MAX_JOINTS
        || target_names.len() > MAX_JOINTS
        || target_parents.len() != target_names.len()
        || target_parents
            .iter()
            .enumerate()
            .any(|(i, p)| p.is_some_and(|p| p >= i))
    {
        return Err(Error::InvalidGraph);
    }
    fn index<'a>(names: &[&'a str]) -> Result<BTreeMap<&'a str, usize>, Error> {
        let mut out = BTreeMap::new();
        for (i, &n) in names.iter().enumerate() {
            if n.is_empty() || out.insert(n, i).is_some() {
                return Err(Error::InvalidGraph);
            }
        }
        Ok(out)
    }
    let s = index(source_names)?;
    let t = index(target_names)?;
    let mut rows: Vec<_> = (0..target_names.len())
        .map(|target| CoverageRow {
            target,
            mapped_source: None,
            rotation: RotationDriver::None,
            pelvis_translation: None,
            driven_ancestor: None,
        })
        .collect();
    if mapping.len() > target_names.len() {
        return Err(Error::InvalidMapping);
    }
    let mut pairs = Vec::with_capacity(mapping.len());
    for &(ti, si) in mapping {
        let row = rows.get_mut(ti).ok_or(Error::InvalidMapping)?;
        if row.mapped_source.replace(si).is_some() {
            return Err(Error::InvalidMapping);
        }
        pairs.push((
            target_names[ti],
            *source_names.get(si).ok_or(Error::InvalidMapping)?,
        ));
    }
    let (src, tar) = build_mapped_chain_configs(&pairs);
    let resolve = |names: &[String], index: &BTreeMap<&str, usize>| {
        names
            .iter()
            .filter_map(|n| index.get(n.as_str()).copied())
            .collect::<Vec<_>>()
    };
    let mut writes = BTreeSet::new();
    for ((k, sn), (tk, tn)) in src.iter().zip(&tar) {
        if k != tk {
            return Err(Error::InvalidChain);
        }
        if sn.iter().all(String::is_empty) {
            continue;
        }
        let a = resolve(sn, &s);
        let b = resolve(tn, &t);
        if k == "pelvis" {
            let (&i, &j) = (
                a.first().ok_or(Error::InvalidChain)?,
                b.first().ok_or(Error::InvalidChain)?,
            );
            rows[j].pelvis_translation = Some(i);
        }
        let drivers: Vec<_> = if k == "spine" && b.len() > 1 {
            let (&first, &last) = (
                a.first().ok_or(Error::InvalidChain)?,
                a.last().ok_or(Error::InvalidChain)?,
            );
            b.into_iter()
                .map(|j| (j, RotationDriver::SpineEnds { first, last }))
                .collect()
        } else {
            a.into_iter()
                .zip(b)
                .map(|(source, j)| (j, RotationDriver::Direct { source }))
                .collect()
        };
        for (j, driver) in drivers {
            if !writes.insert(j) {
                return Err(Error::InvalidChain);
            }
            rows[j].rotation = driver;
        }
    }
    for i in 0..rows.len() {
        rows[i].driven_ancestor = target_parents[i].and_then(|p| {
            if rows[p].rotation != RotationDriver::None || rows[p].pelvis_translation.is_some() {
                Some(p)
            } else {
                rows[p].driven_ancestor
            }
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    const E: FrameEvidence = FrameEvidence {
        side: [1., 0., 0.],
        up: [0., 1., 0.],
        forward: [0., 0., 1.],
    };
    const I: Quat = [0., 0., 0., 1.];
    fn close(a: Quat, b: Quat) {
        let d: f64 = a.into_iter().zip(b).map(|(x, y)| x * y).sum();
        assert!((d.abs() - 1.).abs() < 1e-12, "{a:?} {b:?}");
    }
    fn rotate(q: Quat, v: Vec3) -> Vec3 {
        let r = mul(mul(q, [v[0], v[1], v[2], 0.]), inverse(q));
        [r[0], r[1], r[2]]
    }
    #[test]
    fn reflected_pseudovector_conjugates_vectors() {
        let r = Registration::from_evidence(
            E,
            FrameEvidence {
                side: [-7., 0., 0.],
                ..E
            },
        )
        .unwrap();
        assert_eq!(r.parity(), Parity::Reflected);
        let q = qnorm([0.3, 0.2, 0.4, 0.6]).unwrap();
        let v = [2., 4., -1.];
        let a = rotate(r.delta(q).unwrap(), r.direction(v).unwrap());
        let b = r.direction(rotate(q, v)).unwrap();
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-12);
        }
        close(r.delta(q).unwrap(), [q[0], -q[1], -q[2], q[3]]);
    }
    #[test]
    fn proper_rotated_basis_and_rest_parent() {
        let r = Registration::from_evidence(
            E,
            FrameEvidence {
                side: [0., 0., -2.],
                up: [0., 3., 0.],
                forward: [9., 0., 0.],
            },
        )
        .unwrap();
        assert_eq!(r.parity(), Parity::Proper);
        assert_eq!(r.direction([1., 0., 0.]).unwrap(), [0., 0., -1.]);
        let s = qnorm([0.2, 0.3, 0.4, 0.8]).unwrap();
        let t = qnorm([0.1, 0.4, 0.3, 0.7]).unwrap();
        let p = qnorm([0.1, 0.3, 0.4, 0.9]).unwrap();
        close(r.local_rotation(s, s, t, p).unwrap(), mul(inverse(p), t));
        close(r.local_rotation(I, I, I, I).unwrap(), I);
        let q = qnorm([0.1, 0.2, 0.3, 0.5]).unwrap();
        close(
            r.local_rotation(s, mul(q, s), t, p).unwrap(),
            mul(inverse(p), mul(r.delta(q).unwrap(), t)),
        );
    }
    #[test]
    fn ambiguous_and_nonfinite_refuse() {
        assert_eq!(
            Registration::from_evidence(
                E,
                FrameEvidence {
                    forward: [1., 1., 0.],
                    ..E
                }
            ),
            Err(Error::AmbiguousFrame)
        );
        assert_eq!(
            Registration::from_evidence(E, FrameEvidence { up: E.side, ..E }),
            Err(Error::AmbiguousFrame)
        );
        assert_eq!(
            Registration::from_evidence(
                E,
                FrameEvidence {
                    side: [f64::NAN, 0., 0.],
                    ..E
                }
            ),
            Err(Error::InvalidAxis)
        );
        let r = Registration::from_evidence(E, E).unwrap();
        assert_eq!(
            r.local_rotation(I, I, I, [0.; 4]),
            Err(Error::InvalidQuaternion)
        );
    }
    #[test]
    fn mapped_but_not_driven_and_inherited_rows() {
        let s = [
            "pelvis",
            "spine_01",
            "spine_03",
            "clavicle_l",
            "upperarm_l",
            "hand_l",
        ];
        let t = [
            "root",
            "body",
            "spineA",
            "spineB",
            "shoulder",
            "arm",
            "helper",
            "tip",
            "accessory",
        ];
        let p = [
            None,
            Some(0),
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            Some(5),
            Some(6),
            Some(3),
        ];
        let m = [(1, 0), (2, 1), (3, 2), (4, 3), (5, 4), (7, 5)];
        let r = legacy_coverage(&s, &t, &p, &m).unwrap();
        assert_eq!(r[1].pelvis_translation, Some(0));
        assert_eq!(
            r[2].rotation,
            RotationDriver::SpineEnds { first: 1, last: 2 }
        );
        assert_eq!(r[3].rotation, r[2].rotation);
        assert_eq!(r[4].mapped_source, Some(3));
        assert_eq!(r[4].rotation, RotationDriver::None);
        assert_eq!(r[4].driven_ancestor, Some(3));
        assert_eq!(r[7].rotation, RotationDriver::Direct { source: 5 });
        assert_eq!(r[6].driven_ancestor, Some(5));
        assert_eq!(r[8].mapped_source, None);
        assert_eq!(r[8].driven_ancestor, Some(3));
        let single = legacy_coverage(&s, &t, &p, &[(2, 2), (5, 4), (7, 4)]).unwrap();
        assert_eq!(single[2].rotation, RotationDriver::Direct { source: 2 });
        assert_eq!(single[7].mapped_source, Some(4));
        assert_eq!(single[7].rotation, RotationDriver::None);
        assert_eq!(
            legacy_coverage(&s, &t, &p, &[(1, 0), (1, 1)]),
            Err(Error::InvalidMapping)
        );
        assert_eq!(
            legacy_coverage(&["a", "a"], &t, &p, &[]),
            Err(Error::InvalidGraph)
        );
    }
}
