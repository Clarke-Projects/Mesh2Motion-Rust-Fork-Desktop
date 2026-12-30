//! Explicit one-sided local contact against an oriented source triangle patch.
//! Does not classify the inside of an open mesh, infer anatomy, perform
//! triangle/triangle CCD, or prove that unsampled portions are collision-free.
pub type Point = [f64; 3];
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactError {
    InvalidGeometry,
    InvalidPolicy,
    DegenerateTriangle,
    AmbiguousClosestSurface,
    OutsideReviewedPatch,
    OverBudget,
}
#[derive(Clone, Copy, Debug)]
pub struct Triangle {
    pub id: usize,
    pub point_ids: [usize; 3],
    pub points: [Point; 3],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactWitness {
    pub triangle_id: usize,
    pub closest: Point,
    pub barycentric: [f64; 3],
    /// Signed-distance gradient. Interior face: oriented normal; a verified
    /// interior edge/vertex: signed radial direction of the finite witness.
    pub outward: Point,
    /// Signed Euclidean distance only in the verified local normal domain.
    pub clearance_m: f64,
}
fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] + b[i])
}
fn mul(v: Point, s: f64) -> Point {
    v.map(|x| x * s)
}
fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}
fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(v: Point) -> f64 {
    v.iter().fold(0., |a, b| a.hypot(*b))
}
fn finite(v: Point) -> bool {
    v.iter().all(|v| v.is_finite())
}
/// Closest point on a finite triangle, including edge/vertex cases. An
/// out-of-domain closest point must not masquerade as an infinite plane.
fn closest(point: Point, t: Triangle, reverse: bool) -> Result<ContactWitness, ContactError> {
    let [a, b, c] = t.points;
    if !finite(point) || !finite(a) || !finite(b) || !finite(c) {
        return Err(ContactError::InvalidGeometry);
    }
    let ab = sub(b, a);
    let ac = sub(c, a);
    let n = cross(ab, ac);
    let scale = length(ab).max(length(ac)).max(length(sub(c, b)));
    let area = length(n);
    if scale <= 1e-10 || !area.is_finite() || area <= scale * scale * 1e-10 {
        return Err(ContactError::DegenerateTriangle);
    }
    let outward = mul(n, if reverse { -1. / area } else { 1. / area });
    let ap = sub(point, a);
    let d = dot(ap, outward);
    let projected = sub(point, mul(outward, d));
    let v = sub(projected, a);
    let aa = dot(ab, ab);
    let bb = dot(ab, ac);
    let cc = dot(ac, ac);
    let det = aa * cc - bb * bb;
    if !det.is_finite() || det <= 0. {
        return Err(ContactError::DegenerateTriangle);
    }
    let beta = (cc * dot(v, ab) - bb * dot(v, ac)) / det;
    let gamma = (aa * dot(v, ac) - bb * dot(v, ab)) / det;
    let mut bary = [1. - beta - gamma, beta, gamma];
    let mut q = projected;
    if bary.iter().any(|&w| w < 0.) {
        let mut best = f64::INFINITY;
        for (u, v) in [(0, 1), (1, 2), (2, 0)] {
            let start = t.points[u];
            let e = sub(t.points[v], start);
            let f = (dot(sub(point, start), e) / dot(e, e)).clamp(0., 1.);
            let p = add(start, mul(e, f));
            let dist = length(sub(point, p));
            if dist < best {
                best = dist;
                q = p;
                bary = [0.; 3];
                bary[u] = 1. - f;
                bary[v] = f;
            }
        }
    }
    let distance = length(sub(point, q));
    if !distance.is_finite() || bary.iter().any(|x| !x.is_finite()) {
        return Err(ContactError::InvalidGeometry);
    }
    Ok(ContactWitness {
        triangle_id: t.id,
        closest: q,
        barycentric: bary,
        outward,
        clearance_m: if d < 0. { -distance } else { distance },
    })
}
/// An explicitly oriented bounded patch, not a closed-volume assumption.
/// Interior face projection is exact. A nearest edge or vertex is qualified
/// only when the reviewed source topology provides its complete local
/// manifold incidence (two opposite edge windings or a closed vertex ring),
/// and every incident posed face agrees on the signed side. Patch exterior
/// and UV-split/torn unmatched topology refuse rather than infer a volume.
pub fn signed_contact(
    point: Point,
    triangles: &[Triangle],
    reverse: bool,
    max_distance_m: f64,
) -> Result<ContactWitness, ContactError> {
    use std::collections::{BTreeMap, BTreeSet};
    if triangles.is_empty() || !max_distance_m.is_finite() || max_distance_m <= 0. {
        return Err(ContactError::InvalidPolicy);
    }
    if triangles.len() > 4096 {
        return Err(ContactError::OverBudget);
    }
    let mut ids = BTreeSet::new();
    let mut evaluated = Vec::with_capacity(triangles.len());
    for &tri in triangles {
        if !ids.insert(tri.id) || tri.point_ids.iter().collect::<BTreeSet<_>>().len() != 3 {
            return Err(ContactError::InvalidGeometry);
        }
        evaluated.push((tri, closest(point, tri, reverse)?));
    }
    let (tri, mut best) = *evaluated
        .iter()
        .min_by(|(a, x), (b, y)| {
            x.clearance_m
                .abs()
                .total_cmp(&y.clearance_m.abs())
                .then(a.id.cmp(&b.id))
        })
        .ok_or(ContactError::InvalidGeometry)?;
    let distance = best.clearance_m.abs();
    if distance > max_distance_m {
        return Err(ContactError::OutsideReviewedPatch);
    }
    let ties = evaluated
        .iter()
        .filter(|(_, w)| (w.clearance_m.abs() - distance).abs() <= 1e-9)
        .collect::<Vec<_>>();
    if ties
        .iter()
        .any(|(_, w)| length(sub(w.closest, best.closest)) > 1e-8)
    {
        return Err(ContactError::AmbiguousClosestSurface);
    }
    let feature = tri
        .point_ids
        .into_iter()
        .zip(best.barycentric)
        .filter(|(_, w)| *w > 1e-7)
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    if feature.len() == 3 {
        if ties.iter().any(|(_, w)| {
            dot(w.outward, best.outward) < 1. - 1e-7
                || (w.clearance_m - best.clearance_m).abs() > 1e-8
        }) {
            return Err(ContactError::AmbiguousClosestSurface);
        }
        return Ok(best);
    }
    if distance <= 1e-9 || feature.is_empty() {
        return Err(ContactError::AmbiguousClosestSurface);
    }
    let incident = evaluated
        .iter()
        .filter(|(t, _)| feature.iter().all(|id| t.point_ids.contains(id)))
        .collect::<Vec<_>>();
    if incident.len() != ties.len()
        || incident
            .iter()
            .any(|(t, _)| !ties.iter().any(|(u, _)| u.id == t.id))
    {
        return Err(ContactError::OutsideReviewedPatch);
    }
    // A real interior edge has exactly two source faces with opposite
    // directed edge. A vertex requires one connected closed oriented ring.
    let directed = |t: &Triangle, a: usize, b: usize| {
        (0..3).any(|i| t.point_ids[i] == a && t.point_ids[(i + 1) % 3] == b)
    };
    if feature.len() == 2 {
        if incident.len() != 2
            || directed(&incident[0].0, feature[0], feature[1])
                == directed(&incident[1].0, feature[0], feature[1])
        {
            return Err(ContactError::OutsideReviewedPatch);
        }
    } else {
        let center = feature[0];
        let mut radial = BTreeMap::<usize, (usize, usize)>::new();
        let mut links = BTreeMap::<usize, Vec<usize>>::new();
        for (t, _) in &incident {
            let neighbors = t
                .point_ids
                .into_iter()
                .filter(|id| *id != center)
                .collect::<Vec<_>>();
            if neighbors.len() != 2 {
                return Err(ContactError::InvalidGeometry);
            }
            for &n in &neighbors {
                let pair = radial.entry(n).or_default();
                if directed(t, center, n) {
                    pair.0 += 1;
                } else {
                    pair.1 += 1;
                }
            }
            links.entry(neighbors[0]).or_default().push(neighbors[1]);
            links.entry(neighbors[1]).or_default().push(neighbors[0]);
        }
        if incident.len() < 3 || radial.values().any(|v| *v != (1, 1)) {
            return Err(ContactError::OutsideReviewedPatch);
        }
        let mut seen = BTreeSet::new();
        let mut queue = vec![*links
            .keys()
            .next()
            .ok_or(ContactError::OutsideReviewedPatch)?];
        while let Some(n) = queue.pop() {
            if seen.insert(n) {
                queue.extend(links[&n].iter().copied());
            }
        }
        if seen.len() != links.len() {
            return Err(ContactError::OutsideReviewedPatch);
        }
    }
    let delta = sub(point, best.closest);
    let dot_sign = dot(delta, best.outward);
    // Strict same-side local normal cone; if one face is tangent or
    // contradicts the other, signed distance isn't established.
    if dot_sign.abs() <= distance * 1e-7
        || incident
            .iter()
            .any(|(_, w)| dot(delta, w.outward) * dot_sign.signum() <= distance * 1e-7)
    {
        return Err(ContactError::AmbiguousClosestSurface);
    }
    let sign = dot_sign.signum();
    best.clearance_m = sign * distance;
    best.outward = mul(delta, sign / distance);
    Ok(best)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tri() -> Triangle {
        Triangle {
            id: 7,
            point_ids: [0, 1, 2],
            points: [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        }
    }
    #[test]
    fn exact_signed_interior_and_reversed_winding() {
        let a = signed_contact([0.2, 0.3, -0.05], &[tri()], false, 0.2).unwrap();
        assert_eq!(a.triangle_id, 7);
        assert!((a.clearance_m + 0.05).abs() < 1e-12);
        assert!((a.barycentric[0] - 0.5).abs() < 1e-12);
        assert_eq!(a.outward, [0., 0., 1.]);
        assert_eq!(
            signed_contact([0.2, 0.3, -0.05], &[tri()], true, 0.2)
                .unwrap()
                .clearance_m,
            0.05
        );
    }
    #[test]
    fn refuses_open_boundary_far_and_conflicting_tie() {
        assert_eq!(
            signed_contact([1.2, 0.2, -0.05], &[tri()], false, 2.),
            Err(ContactError::OutsideReviewedPatch)
        );
        assert_eq!(
            signed_contact([0.2, 0.3, 1.], &[tri()], false, 0.2),
            Err(ContactError::OutsideReviewedPatch)
        );
        let mut t = tri();
        t.id = 9;
        t.points.swap(1, 2);
        t.point_ids.swap(1, 2);
        assert_eq!(
            signed_contact([0.2, 0.3, 0.05], &[tri(), t], false, 0.2),
            Err(ContactError::AmbiguousClosestSurface)
        );
    }
    #[test]
    fn chooses_actual_finite_closest_not_distant_infinite_plane() {
        let mut t = tri();
        t.id = 3;
        t.points.iter_mut().for_each(|p| p[2] = 0.1);
        assert_eq!(
            signed_contact([0.2, 0.3, 0.08], &[tri(), t], false, 0.2)
                .unwrap()
                .triangle_id,
            3
        );
    }
    #[test]
    fn interior_shared_edge_and_closed_vertex_ring_are_valid_but_exterior_refuses() {
        let a = tri();
        let b = Triangle {
            id: 8,
            point_ids: [2, 1, 3],
            points: [[0., 1., 0.], [1., 0., 0.], [1., 1., 0.]],
        };
        let w = signed_contact([0.5, 0.5, -0.05], &[a, b], false, 0.2).unwrap();
        assert!((w.clearance_m + 0.05).abs() < 1e-12);
        assert_eq!(w.outward, [0., 0., 1.]);
        assert_eq!(
            signed_contact([0.5, 0.5, -0.05], &[a], false, 0.2),
            Err(ContactError::OutsideReviewedPatch)
        );
        let c = Triangle {
            id: 9,
            point_ids: [0, 2, 4],
            points: [[0., 0., 0.], [0., 1., 0.], [-1., 0., 0.]],
        };
        let e = Triangle {
            id: 10,
            point_ids: [0, 4, 5],
            points: [[0., 0., 0.], [-1., 0., 0.], [0., -1., 0.]],
        };
        let f = Triangle {
            id: 11,
            point_ids: [0, 5, 1],
            points: [[0., 0., 0.], [0., -1., 0.], [1., 0., 0.]],
        };
        assert_eq!(
            signed_contact([0., 0., -0.02], &[a, c, e, f], false, 0.2)
                .unwrap()
                .clearance_m,
            -0.02
        );
        assert_eq!(
            signed_contact([0., 0., -0.02], &[a, c, e], false, 0.2),
            Err(ContactError::OutsideReviewedPatch)
        );
    }
}
