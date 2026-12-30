//! Conservative, review-only stock donor evidence at a supplied anatomical
//! root. The host owns the verified support-face inventory and the admitted
//! stock bind. This kernel neither discovers the root nor proves anatomy,
//! changes weights, chooses a fade, or commits a branch.
use crate::SkinVertex;
use std::collections::{BTreeMap, BTreeSet};

type V = [f64; 3];
const MAX_FACES: usize = 100_000;
const MAX_SUPPORT: usize = 128;
const MAX_JOINTS: usize = 1024;
#[derive(Clone, Debug)]
pub struct SupportFace {
    pub source_face: u32,
    pub source_points: [u32; 3],
    pub positions_m: [V; 3],
    pub base_skin: [SkinVertex; 3],
}
#[derive(Clone, Copy, Debug)]
pub struct ReviewPolicy {
    pub maximum_gap_m: f64,
    pub support_band_m: f64,
    pub minimum_dominant_fraction: f64,
    pub minimum_margin: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    ResourceLimit,
    DuplicateFace,
    InvalidGeometry,
    InvalidWeights,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Abstention {
    GapTooLarge,
    WeakOrTiedSupport,
    ConflictingSupport,
}
#[derive(Clone, Debug)]
pub struct SupportWitness {
    pub source_face: u32,
    pub source_points: [u32; 3],
    pub barycentric: V,
    pub closest_point_m: V,
    pub gap_m: f64,
    /// All positive actual interpolated stock palette weights, ordered by
    /// decreasing weight then slot solely for presentation. Ties abstain.
    pub weights: Vec<(u32, f64)>,
}
#[derive(Clone, Debug)]
pub struct Report {
    pub nearest_gap_m: f64,
    pub witnesses: Vec<SupportWitness>,
    /// A unique supported slot, NOT a proved anatomical parent.
    pub suggested_slot: Result<u32, Abstention>,
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: V, b: V) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn valid_point(p: V) -> bool {
    p.iter().all(|v| v.is_finite() && v.abs() <= 100_000.)
}
fn evaluate(p: V, tri: [V; 3], bary: V) -> (f64, V, V) {
    let q = std::array::from_fn(|i| (0..3).map(|j| bary[j] * tri[j][i]).sum());
    let delta = sub(q, p);
    (dot(delta, delta), q, bary)
}
/// Exact closest point via plane interior or all three clamped edges. No
/// nearest-vertex/nearest-bone proxy. Degenerate triangles are refused, not
/// silently removed (could conceal the actual nearest surface).
fn closest(p: V, tri: [V; 3]) -> Result<(f64, V, V), Error> {
    let u = sub(tri[1], tri[0]);
    let v = sub(tri[2], tri[0]);
    let w = sub(p, tri[0]);
    let n = cross(u, v);
    let nn = dot(n, n);
    let uu = dot(u, u);
    let vv = dot(v, v);
    if uu <= 0. || vv <= 0. || nn <= uu * vv * 1e-24 || !nn.is_finite() {
        return Err(Error::InvalidGeometry);
    }
    // Oriented area formula avoids catastrophic cancellation uu*vv-uv^2.
    let s = dot(cross(w, v), n) / nn;
    let t = dot(cross(u, w), n) / nn;
    let bary = [1. - s - t, s, t];
    if bary.iter().all(|x| *x >= 0. && *x <= 1.) {
        return Ok(evaluate(p, tri, bary));
    }
    let mut best = None::<(f64, V, V)>;
    for (a, b) in [(0, 1), (1, 2), (2, 0)] {
        let d = sub(tri[b], tri[a]);
        let denom = dot(d, d);
        if denom <= 0. {
            return Err(Error::InvalidGeometry);
        }
        let t = (dot(sub(p, tri[a]), d) / denom).clamp(0., 1.);
        let mut bcs = [0.; 3];
        bcs[a] = 1. - t;
        bcs[b] = t;
        let sample = evaluate(p, tri, bcs);
        if best.as_ref().is_none_or(|x| sample.0 < x.0) {
            best = Some(sample);
        }
    }
    best.ok_or(Error::InvalidGeometry)
}
fn validated_weights(row: SkinVertex, joint_count: usize) -> bool {
    row.joints.iter().all(|&j| (j as usize)<joint_count)
        && row.weights.iter().all(|w| w.is_finite() && (0. ..=1.).contains(w))
        // Same AutoSkin tolerance used by the existing stock skin path.
        && (row.weights.iter().sum::<f64>()-1.).abs() <= 1e-4
}
fn weights(face: &SupportFace, bary: V) -> Vec<(u32, f64)> {
    let mut map = BTreeMap::<u32, f64>::new();
    for (weight, row) in bary.into_iter().zip(face.base_skin) {
        for (j, w) in row.joints.into_iter().zip(row.weights) {
            if weight * w > 0. {
                *map.entry(j).or_default() += weight * w;
            }
        }
    }
    let mut out = map.into_iter().collect::<Vec<_>>();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}
pub fn review_attachment_donor(
    root_m: V,
    support_faces: &[SupportFace],
    joint_count: usize,
    policy: ReviewPolicy,
) -> Result<Report, Error> {
    if support_faces.is_empty()
        || support_faces.len() > MAX_FACES
        || joint_count == 0
        || joint_count > MAX_JOINTS
    {
        return Err(Error::ResourceLimit);
    }
    if !valid_point(root_m)
        || !policy.maximum_gap_m.is_finite()
        || policy.maximum_gap_m <= 0.
        || !policy.support_band_m.is_finite()
        || policy.support_band_m < 0.
        || !policy.minimum_dominant_fraction.is_finite()
        || !(0.5..=1.).contains(&policy.minimum_dominant_fraction)
        || !policy.minimum_margin.is_finite()
        || policy.minimum_margin <= 0.
        || policy.minimum_margin > 1.
    {
        return Err(Error::InvalidInput);
    }
    let mut nearest = f64::INFINITY;
    let mut samples = Vec::with_capacity(support_faces.len());
    let mut faces = BTreeSet::new();
    for f in support_faces {
        if !faces.insert(f.source_face) {
            return Err(Error::DuplicateFace);
        }
        if !f.positions_m.into_iter().all(valid_point)
            || f.source_points[0] == f.source_points[1]
            || f.source_points[1] == f.source_points[2]
            || f.source_points[2] == f.source_points[0]
        {
            return Err(Error::InvalidGeometry);
        }
        if !f
            .base_skin
            .into_iter()
            .all(|row| validated_weights(row, joint_count))
        {
            return Err(Error::InvalidWeights);
        }
        let (distance2, pos, bary) = closest(root_m, f.positions_m)?;
        let d = distance2.sqrt();
        if !d.is_finite() {
            return Err(Error::InvalidGeometry);
        }
        nearest = nearest.min(d);
        samples.push((d, pos, bary));
    }
    if nearest > policy.maximum_gap_m {
        return Ok(Report {
            nearest_gap_m: nearest,
            witnesses: vec![],
            suggested_slot: Err(Abstention::GapTooLarge),
        });
    }
    let mut witnesses = Vec::new();
    // Every face within this band participates, not first face or a chosen
    // best-looking side. The band is explicit and in the reviewed metric.
    let limit = nearest + policy.support_band_m;
    for (face, (gap, closest_point, bary)) in support_faces.iter().zip(samples) {
        if gap > limit {
            continue;
        }
        if witnesses.len() >= MAX_SUPPORT {
            return Err(Error::ResourceLimit);
        }
        witnesses.push(SupportWitness {
            source_face: face.source_face,
            source_points: face.source_points,
            barycentric: bary,
            closest_point_m: closest_point,
            gap_m: gap,
            weights: weights(face, bary),
        });
    }
    witnesses.sort_by_key(|w| w.source_face);
    let mut slot = None;
    let mut weak = false;
    let mut conflict = false;
    for w in &witnesses {
        let Some(&(j, best)) = w.weights.first() else {
            return Err(Error::InvalidWeights);
        };
        let runner = w.weights.get(1).map_or(0., |x| x.1);
        // Actual rows have a documented tolerance, so fraction is evidence
        // normalized by the observed positive sum, not a change to skin.
        let sum = w.weights.iter().map(|x| x.1).sum::<f64>();
        if best / sum < policy.minimum_dominant_fraction
            || (best - runner) / sum < policy.minimum_margin
        {
            weak = true;
        }
        if slot.is_some_and(|s| s != j) {
            conflict = true;
        }
        slot = Some(j);
    }
    let suggested_slot = if conflict {
        Err(Abstention::ConflictingSupport)
    } else if weak {
        Err(Abstention::WeakOrTiedSupport)
    } else {
        slot.ok_or(Abstention::WeakOrTiedSupport)
    };
    Ok(Report {
        nearest_gap_m: nearest,
        witnesses,
        suggested_slot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(j: u32) -> SkinVertex {
        SkinVertex {
            joints: [j, 0, 0, 0],
            weights: [1., 0., 0., 0.],
        }
    }
    fn face(id: u32, z: f64, j: u32) -> SupportFace {
        SupportFace {
            source_face: id,
            source_points: [0, 1, 2],
            positions_m: [[0., 0., z], [1., 0., z], [0., 1., z]],
            base_skin: [row(j); 3],
        }
    }
    fn policy() -> ReviewPolicy {
        ReviewPolicy {
            maximum_gap_m: 0.2,
            support_band_m: 0.02,
            minimum_dominant_fraction: 0.7,
            minimum_margin: 0.2,
        }
    }
    #[test]
    fn exact_barycentric_and_skin_not_nearest_bone() {
        let mut face = face(9, 0., 1);
        face.base_skin[2] = row(2);
        let r = review_attachment_donor([0.2, 0.1, 0.1], &[face], 3, policy()).unwrap();
        assert_eq!(r.suggested_slot, Ok(1));
        assert!((r.witnesses[0].weights[0].1 - 0.9).abs() < 1e-12);
        assert!((r.nearest_gap_m - 0.1).abs() < 1e-12);
        assert_eq!(r.witnesses[0].source_face, 9);
    }
    #[test]
    fn competing_regions_and_ties_refuse_under_permutation() {
        for faces in [
            [face(9, 0., 1), face(3, 0.01, 2)],
            [face(3, 0.01, 2), face(9, 0., 1)],
        ] {
            let r = review_attachment_donor([0.3, 0.3, 0.05], &faces, 3, policy()).unwrap();
            assert_eq!(r.suggested_slot, Err(Abstention::ConflictingSupport));
            assert_eq!(r.witnesses[0].source_face, 3);
        }
        let mut f = face(2, 0., 1);
        f.base_skin = [SkinVertex {
            joints: [1, 2, 0, 0],
            weights: [0.5, 0.5, 0., 0.],
        }; 3];
        assert_eq!(
            review_attachment_donor([0.3, 0.3, 0.], &[f], 3, policy())
                .unwrap()
                .suggested_slot,
            Err(Abstention::WeakOrTiedSupport)
        );
    }
    #[test]
    fn gap_and_edge_projection() {
        let r = review_attachment_donor([0.5, -0.1, 0.], &[face(1, 0., 1)], 3, policy()).unwrap();
        assert_eq!(r.witnesses[0].barycentric, [0.5, 0.5, 0.]);
        assert_eq!(
            review_attachment_donor([0., 0., 0.3], &[face(1, 0., 1)], 3, policy())
                .unwrap()
                .suggested_slot,
            Err(Abstention::GapTooLarge)
        );
    }
    #[test]
    fn invalid_stored_rows_and_geometry_refuse() {
        let mut f = face(2, 0., 1);
        f.base_skin[0].joints[3] = 3;
        assert!(matches!(
            review_attachment_donor([0., 0., 0.], &[f], 3, policy()),
            Err(Error::InvalidWeights)
        ));
        let mut f = face(2, 0., 1);
        f.positions_m[2] = f.positions_m[1];
        assert!(matches!(
            review_attachment_donor([0., 0., 0.], &[f], 3, policy()),
            Err(Error::InvalidGeometry)
        ));
    }
}
