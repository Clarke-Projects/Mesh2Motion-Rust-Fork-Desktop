//! Independent admission of an arbitrary candidate in one source primitive.
//! No anatomical intent, skin weights or animation is inferred. Caller must
//! authenticate the immutable mesh instance/primitive and common metre space;
//! no cross-primitive component or intentional near-gap repair is inferred.
use super::{add, cross, dot, finite, norm, scale, sub, unit, Error, Mesh, Refusal, V};
use crate::{mesh_topology_review::distance_groups, Primitive, TopologyReviewError};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ROWS: usize = 200_000;
const MAX_PAIR_CHECKS: usize = 8_000_000;
const MAX_JOINTS: usize = 4096;

#[derive(Clone, Debug)]
pub struct DetachedComponent {
    /// Complete referenced source control-point and corner IDs. Order is
    /// irrelevant. No duplicate, missing, unreferenced or outside rows.
    pub positions: Vec<u32>,
    pub corners: Vec<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CandidateError {
    Budget,
    InvalidInput,
    Topology(TopologyReviewError),
    OpenOrAmbiguousSeam,
    IncompleteMembership,
    Disconnected,
    NonmanifoldVertex,
    SurfaceIntersectionOrUnresolved,
    Mesh(Error),
    Center { index: usize, reason: Refusal },
    Segment { edge: [usize; 2], reason: Refusal },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateReport {
    pub positions: usize,
    pub corners: usize,
    pub faces: usize,
    pub centers: usize,
    pub segments: usize,
    pub triangle_tests: usize,
}
fn unique(rows: &[u32], bound: usize) -> Result<BTreeSet<u32>, CandidateError> {
    let set = rows.iter().copied().collect::<BTreeSet<_>>();
    if set.is_empty() || set.len() != rows.len() || set.iter().any(|&v| v as usize >= bound) {
        return Err(CandidateError::InvalidInput);
    }
    Ok(set)
}
fn connected(graph: &BTreeMap<u32, BTreeSet<u32>>) -> bool {
    let Some((&start, _)) = graph.first_key_value() else {
        return false;
    };
    let mut visit = BTreeSet::new();
    let mut todo = vec![start];
    while let Some(v) = todo.pop() {
        if visit.insert(v) {
            todo.extend(graph.get(&v).into_iter().flatten().copied());
        }
    }
    visit.len() == graph.len()
}
fn link_edge(graph: &mut BTreeMap<u32, BTreeSet<u32>>, a: u32, b: u32) {
    graph.entry(a).or_default().insert(b);
    graph.entry(b).or_default().insert(a);
}
fn validate_links(faces: &[[u32; 3]]) -> Result<(), CandidateError> {
    let mut graph = BTreeMap::new();
    let mut links = BTreeMap::<u32, BTreeMap<u32, BTreeSet<u32>>>::new();
    for &[a, b, c] in faces {
        for (v, x, y) in [(a, b, c), (b, c, a), (c, a, b)] {
            if v == x || x == y || y == v {
                return Err(CandidateError::NonmanifoldVertex);
            }
            link_edge(&mut graph, v, x);
            let link = links.entry(v).or_default();
            if link.get(&x).is_some_and(|s| s.contains(&y)) {
                return Err(CandidateError::NonmanifoldVertex);
            }
            link_edge(link, x, y);
        }
    }
    if !connected(&graph) {
        return Err(CandidateError::Disconnected);
    }
    if links
        .values()
        .any(|g| g.values().any(|n| n.len() != 2) || !connected(g))
    {
        return Err(CandidateError::NonmanifoldVertex);
    }
    Ok(())
}
#[derive(Clone, Copy)]
struct Face {
    ids: [u32; 3],
    p: [V; 3],
    lo: V,
    hi: V,
}
impl Face {
    fn new(ids: [u32; 3], positions: &[V]) -> Self {
        let p = ids.map(|i| positions[i as usize]);
        Self {
            ids,
            p,
            lo: std::array::from_fn(|i| p.iter().map(|v| v[i]).fold(f64::INFINITY, f64::min)),
            hi: std::array::from_fn(|i| p.iter().map(|v| v[i]).fold(f64::NEG_INFINITY, f64::max)),
        }
    }
    fn edges(self) -> [V; 3] {
        [
            sub(self.p[1], self.p[0]),
            sub(self.p[2], self.p[1]),
            sub(self.p[0], self.p[2]),
        ]
    }
}
/// A strictly positive projection of all signed rays certifies a
/// separating plane through the shared vertex. Nearly coplanar rays can
/// cancel the earlier sum of oriented cross products. Independently try
/// the closest-to-origin candidates on the convex hull of ray endpoints:
/// vertex, edge-line projection, and supporting triangle normals. Convex
/// hull geometry suggests directions only; every final direction must
/// pass the *same* strict signed clearance on all four actual rays.
fn has_strict_vertex_separator(rows: &[V], old_sum: V, tol: f64) -> bool {
    let proves = |v| unit(v, 1e-30).is_some_and(|n| rows.iter().all(|&r| dot(r, n) > tol));
    if proves(old_sum) {
        return true;
    }
    for (i, &a) in rows.iter().enumerate() {
        if proves(a) {
            return true;
        }
        for j in i + 1..rows.len() {
            let b = rows[j];
            let d = sub(b, a);
            let d2 = dot(d, d);
            if d2.is_finite() && d2 > 0. && proves(sub(a, scale(d, dot(a, d) / d2))) {
                return true;
            }
            for &c in &rows[j + 1..] {
                let n = cross(d, sub(c, a));
                if proves(n) || proves(scale(n, -1.)) {
                    return true;
                }
            }
        }
    }
    false
}
fn separated(a: Face, b: Face, tol: f64) -> bool {
    let ea = a.edges();
    let eb = b.edges();
    let na = cross(ea[0], ea[1]);
    let nb = cross(eb[0], eb[1]);
    let shared = a
        .ids
        .into_iter()
        .filter(|v| b.ids.contains(v))
        .collect::<Vec<_>>();
    if shared.len() == 3 {
        return false;
    }
    if shared.len() == 2 {
        // Both triangles share the entire edge. Their other-vertex rays
        // in the plane normal to that edge must not point the same way.
        let origin = a.p[a.ids.iter().position(|v| *v == shared[0]).unwrap()];
        let end = a.p[a.ids.iter().position(|v| *v == shared[1]).unwrap()];
        let Some(axis) = unit(sub(end, origin), tol) else {
            return false;
        };
        let off = |f: Face| {
            let v = sub(
                f.p[f.ids.iter().position(|v| !shared.contains(v)).unwrap()],
                origin,
            );
            sub(v, scale(axis, dot(v, axis)))
        };
        let (Some(u), Some(v)) = (unit(off(a), tol), unit(off(b), tol)) else {
            return false;
        };
        // Strictly different directions give intersection only on common
        // line; tolerance-near overlap is refused, not repaired.
        return dot(u, v) < 1. - 1e-10;
    }
    if shared.len() == 1 {
        // A certified separating plane through the common point, with
        // all four remaining vertices strictly on their own side.
        let origin = a.p[a.ids.iter().position(|v| *v == shared[0]).unwrap()];
        let rows = a
            .ids
            .into_iter()
            .zip(a.p)
            .filter(|(id, _)| *id != shared[0])
            .map(|(_, p)| sub(p, origin))
            .chain(
                b.ids
                    .into_iter()
                    .zip(b.p)
                    .filter(|(id, _)| *id != shared[0])
                    .map(|(_, p)| sub(origin, p)),
            )
            .collect::<Vec<_>>();
        let mut normals = Vec::new();
        for i in 0..rows.len() {
            for j in i + 1..rows.len() {
                if let Some(axis) = unit(cross(rows[i], rows[j]), 1e-30) {
                    for s in [-1., 1.] {
                        let n = scale(axis, s);
                        if rows.iter().all(|&v| dot(v, n) >= -tol) {
                            normals.push(n);
                        }
                    }
                }
            }
        }
        let sum = normals.into_iter().fold([0.; 3], add);
        return has_strict_vertex_separator(&rows, sum, tol);
    }
    // Ordinary disjoint triangle pair: a strict separating axis proves
    // disjointness. Also include in-plane face normals crossed with edges
    // for coplanar triangles. Unproven (including touching) refuses.
    let mut axes = vec![na, nb];
    for x in ea {
        axes.push(cross(na, x));
        for y in eb {
            axes.push(cross(x, y));
        }
    }
    for y in eb {
        axes.push(cross(nb, y));
    }
    axes.into_iter().filter_map(|n| unit(n, 1e-30)).any(|n| {
        let interval = |f: Face| {
            f.p.into_iter()
                .map(|v| dot(sub(v, a.p[0]), n))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        };
        let (al, ah) = interval(a);
        let (bl, bh) = interval(b);
        bh < al - tol || ah < bl - tol
    })
}
fn verify_surface(faces: &[[u32; 3]], positions: &[V], tol: f64) -> Result<(), CandidateError> {
    let mut rows = faces
        .iter()
        .map(|&f| Face::new(f, positions))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| a.lo[0].total_cmp(&b.lo[0]));
    let mut checks = 0usize;
    for (i, &a) in rows.iter().enumerate() {
        for &b in &rows[i + 1..] {
            if b.lo[0] > a.hi[0] + tol {
                break;
            }
            checks = checks.checked_add(1).ok_or(CandidateError::Budget)?;
            if checks > MAX_PAIR_CHECKS {
                return Err(CandidateError::Budget);
            }
            if (1..3).any(|k| b.lo[k] > a.hi[k] + tol || a.lo[k] > b.hi[k] + tol) {
                continue;
            }
            if !separated(a, b, tol) {
                return Err(CandidateError::SurfaceIntersectionOrUnresolved);
            }
        }
    }
    Ok(())
}
/// Verify complete exact detached membership before testing proposed joints
/// and full segments. No inferred welding: diagnostic proximity classes must
/// be complete and selected class members must share exact coordinates.
/// Returned evidence applies only in the authenticated source primitive.
pub fn verify_detached_candidate(
    source: &Primitive,
    component: &DetachedComponent,
    centers: &[V],
    edges: &[[usize; 2]],
    tol: f64,
) -> Result<CandidateReport, CandidateError> {
    if source.positions.len() > MAX_ROWS
        || source.triangles.len() > MAX_ROWS
        || source.corner_to_position.len() > 3 * MAX_ROWS
        || component.positions.len() > MAX_ROWS
        || component.corners.len() > 3 * MAX_ROWS
        || centers.len() > MAX_JOINTS
        || edges.len() > MAX_JOINTS
    {
        return Err(CandidateError::Budget);
    }
    if !tol.is_finite()
        || !(1e-12..=1e-2).contains(&tol)
        || centers.is_empty()
        || centers.iter().any(|&p| !finite(p))
    {
        return Err(CandidateError::InvalidInput);
    }
    let positions = unique(&component.positions, source.positions.len())?;
    let corners = unique(&component.corners, source.corner_to_position.len())?;
    let groups = distance_groups(&source.positions, tol).map_err(CandidateError::Topology)?;
    if groups.ambiguous != 0 {
        return Err(CandidateError::OpenOrAmbiguousSeam);
    }
    let mut referenced = BTreeSet::new();
    let mut referenced_corners = BTreeSet::new();
    let mut faces = Vec::new();
    let mut seen = BTreeSet::new();
    for tri in &source.triangles {
        let [Some(a), Some(b), Some(c)] =
            tri.map(|k| source.corner_to_position.get(k as usize).copied())
        else {
            return Err(CandidateError::InvalidInput);
        };
        let ids = [a, b, c];
        if ids.iter().any(|&k| k as usize >= source.positions.len()) {
            return Err(CandidateError::InvalidInput);
        }
        let selected = ids.iter().filter(|p| positions.contains(*p)).count();
        if selected == 0 {
            if tri.iter().any(|p| corners.contains(p)) {
                return Err(CandidateError::IncompleteMembership);
            }
            continue;
        }
        if selected != 3 || !tri.iter().all(|p| corners.contains(p)) {
            return Err(CandidateError::IncompleteMembership);
        }
        referenced.extend(ids);
        referenced_corners.extend(tri.iter().copied());
        let mapped = ids.map(|k| groups.representatives[k as usize]);
        let mut key = mapped;
        key.sort_unstable();
        if !seen.insert(key) {
            return Err(CandidateError::OpenOrAmbiguousSeam);
        }
        faces.push(mapped);
    }
    if referenced != positions || referenced_corners != corners {
        return Err(CandidateError::IncompleteMembership);
    }
    let chosen_reps = positions
        .iter()
        .map(|&v| groups.representatives[v as usize])
        .collect::<BTreeSet<_>>();
    for (i, &rep) in groups.representatives.iter().enumerate() {
        if chosen_reps.contains(&rep) {
            if !positions.contains(&(i as u32)) {
                return Err(CandidateError::IncompleteMembership);
            }
            if source.positions[i] != source.positions[rep as usize] {
                return Err(CandidateError::OpenOrAmbiguousSeam);
            }
        }
    }
    validate_links(&faces)?;
    // Compact representative IDs without modifying geometry or source.
    let remap = chosen_reps
        .iter()
        .enumerate()
        .map(|(i, &r)| (r, i as u32))
        .collect::<BTreeMap<_, _>>();
    let compact = chosen_reps
        .iter()
        .map(|&r| source.positions[r as usize])
        .collect::<Vec<_>>();
    let faces = faces
        .into_iter()
        .map(|f| f.map(|r| remap[&r]))
        .collect::<Vec<_>>();
    let mesh_primitive = Primitive {
        positions: compact.clone(),
        corner_to_position: (0..compact.len() as u32).collect(),
        triangles: faces.clone(),
        corner_normals: None,
        corner_tangents: None,
        color_sets: vec![],
        uv_sets: vec![],
        morph_targets: vec![],
        material: None,
    };
    let mut mesh = Mesh::new(&mesh_primitive, tol).map_err(CandidateError::Mesh)?;
    verify_surface(&faces, &compact, tol)?;
    let axes = [
        [1., 0.314159, 0.271828],
        [0.141421, 1., 0.618034],
        [7., 5., 13.],
    ];
    for (index, &center) in centers.iter().enumerate() {
        for axis in axes {
            let direction = unit(axis, 0.).ok_or(CandidateError::InvalidInput)?;
            mesh.chord_interval(center, direction, true)
                .map_err(|reason| CandidateError::Center { index, reason })?;
        }
    }
    let mut unique_edges = BTreeSet::new();
    for &[a, b] in edges {
        if a >= centers.len() || b >= centers.len() || a == b {
            return Err(CandidateError::InvalidInput);
        }
        let edge = [a.min(b), a.max(b)];
        if !unique_edges.insert(edge) {
            return Err(CandidateError::InvalidInput);
        }
        let v = sub(centers[edge[1]], centers[edge[0]]);
        let len = norm(v);
        let direction = unit(v, tol).ok_or(CandidateError::Segment {
            edge,
            reason: Refusal::DegenerateTemplateSegment,
        })?;
        let mid = add(centers[edge[0]], scale(v, 0.5));
        let (lo, hi) = mesh
            .chord_interval(mid, direction, true)
            .map_err(|reason| CandidateError::Segment { edge, reason })?;
        if lo >= -0.5 * len - tol || hi <= 0.5 * len + tol {
            return Err(CandidateError::Segment {
                edge,
                reason: Refusal::SegmentOutside,
            });
        }
    }
    Ok(CandidateReport {
        positions: positions.len(),
        corners: corners.len(),
        faces: faces.len(),
        centers: centers.len(),
        segments: edges.len(),
        triangle_tests: mesh.tests,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cube() -> Primitive {
        Primitive {
            positions: vec![
                [-1., -1., -1.],
                [1., -1., -1.],
                [1., 1., -1.],
                [-1., 1., -1.],
                [-1., -1., 1.],
                [1., -1., 1.],
                [1., 1., 1.],
                [-1., 1., 1.],
            ],
            corner_to_position: (0..8).collect(),
            triangles: vec![
                [0, 2, 1],
                [0, 3, 2],
                [4, 5, 6],
                [4, 6, 7],
                [0, 1, 5],
                [0, 5, 4],
                [3, 7, 6],
                [3, 6, 2],
                [0, 4, 7],
                [0, 7, 3],
                [1, 2, 6],
                [1, 6, 5],
            ],
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        }
    }
    #[test]
    fn coplanar_shared_vertex_has_strict_in_plane_separator() {
        // Both actual triangles touch only at the origin. Their cross-ray
        // normal candidates are +/-Z and cancel; an in-plane separator
        // has positive signed clearance on all four nonshared vertices.
        let points = [
            [0.; 3],
            [1., 0., 0.],
            [1., 1., 0.],
            [-1., 0., 0.],
            [-1., -1., 0.],
        ];
        assert!(separated(
            Face::new([0, 1, 2], &points),
            Face::new([0, 3, 4], &points),
            1e-6
        ));
        let overlap = [
            [0.; 3],
            [1., 0., 0.],
            [1., 1., 0.],
            [0.5, 0.2, 0.],
            [1.5, 0.5, 0.],
        ];
        assert!(!separated(
            Face::new([0, 1, 2], &overlap),
            Face::new([0, 3, 4], &overlap),
            1e-6
        ));
    }
    fn all(p: &Primitive) -> DetachedComponent {
        DetachedComponent {
            positions: (0..p.positions.len() as u32).collect(),
            corners: (0..p.corner_to_position.len() as u32).collect(),
        }
    }
    #[test]
    fn exact_closed_candidate_permutation_and_outside() {
        let mut p = cube();
        let mut c = all(&p);
        let points = [[0.1, 0.2, 0.3], [0.4, 0.3, 0.2]];
        let r = verify_detached_candidate(&p, &c, &points, &[[0, 1]], 1e-6).unwrap();
        p.triangles.reverse();
        c.positions.reverse();
        c.corners.reverse();
        assert_eq!(
            verify_detached_candidate(&p, &c, &points, &[[1, 0]], 1e-6).unwrap(),
            r
        );
        assert!(verify_detached_candidate(&p, &c, &[[2., 0.2, 0.3]], &[], 1e-6).is_err());
        assert!(verify_detached_candidate(&p, &c, &[[1., 0.2, 0.3]], &[], 1e-6).is_err());
        assert!(verify_detached_candidate(&p, &c, &points, &[[0, 0]], 1e-6).is_err());
    }
    #[test]
    fn missing_faces_and_seam_incomplete_refuse() {
        let mut p = cube();
        let c = all(&p);
        p.triangles.pop();
        assert!(verify_detached_candidate(&p, &c, &[[0.; 3]], &[], 1e-6).is_err());
        let mut p = cube();
        p.positions.push(p.positions[0]);
        p.corner_to_position.push(8);
        p.triangles[0][0] = 8;
        let c = all(&p);
        assert!(verify_detached_candidate(&p, &c, &[[0.1, 0.2, 0.3]], &[], 1e-6).is_ok());
        let mut missing = c.clone();
        missing.positions.pop();
        missing.corners.pop();
        assert_eq!(
            verify_detached_candidate(&p, &missing, &[[0.; 3]], &[], 1e-6),
            Err(CandidateError::IncompleteMembership)
        );
        p.positions[8][0] += 1e-7;
        assert_eq!(
            verify_detached_candidate(&p, &c, &[[0.; 3]], &[], 1e-6),
            Err(CandidateError::OpenOrAmbiguousSeam)
        );
    }
    #[test]
    fn nonmanifold_vertex_and_disconnected_refuse() {
        assert_eq!(
            validate_links(&[
                [0, 1, 2],
                [0, 2, 3],
                [0, 3, 1],
                [1, 3, 2],
                [0, 4, 5],
                [0, 5, 6],
                [0, 6, 4],
                [4, 6, 5]
            ]),
            Err(CandidateError::NonmanifoldVertex)
        );
        assert_eq!(
            validate_links(&[
                [0, 1, 2],
                [0, 2, 3],
                [0, 3, 1],
                [1, 3, 2],
                [4, 5, 6],
                [4, 6, 7],
                [4, 7, 5],
                [5, 7, 6]
            ]),
            Err(CandidateError::Disconnected)
        );
    }
}
