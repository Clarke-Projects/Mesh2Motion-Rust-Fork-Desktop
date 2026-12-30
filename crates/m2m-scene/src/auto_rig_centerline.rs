//! Conservative, geometry-driven fitting of template chain interior joints.
//! Names, humanoid-specific anatomy, skin weights and camera are irrelevant.
//! Endpoints/forks remain locked at the current reviewed template positions.
//! A proposal is not an edit or a proof of semantics, full solid closure,
//! collision-free animation or a completed rig. Ambiguous geometry abstains.
use crate::{review_mesh_topology, Primitive, TopologyReviewError};
use std::collections::BTreeSet;

#[path = "auto_rig_candidate.rs"]
mod candidate;
pub use candidate::{
    verify_detached_candidate, CandidateError, CandidateReport, DetachedComponent,
};

const MAX_JOINTS: usize = 4096;
const MAX_CHAINS: usize = 128;
const MAX_PATH: usize = 128;
const MAX_TRIANGLES: usize = 200_000;
const MAX_TRIANGLE_TESTS: usize = 32_000_000;
const MAX_CENTER_STEPS: usize = 4;
const BARY_EPS: f64 = 1e-10;
const ANGULAR_EPS: f64 = 1e-10;
type V = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemplateJoint {
    /// Index in the current template joint palette. Parent order is arbitrary.
    pub parent: Option<usize>,
    pub position: V,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainPath {
    /// Direct parent→child path; first/last positions locked. Interior
    /// joints must be nonforking (exactly one template child).
    pub joints: Vec<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Explicit diagnostic seam grouping tolerance, metres. Source geometry
    /// is not welded or changed. Small unresolved openings may still exist.
    pub topology_tolerance_m: f64,
    /// Relative to the shorter adjacent template segment.
    pub max_shift_fraction: f64,
    pub min_segment_ratio: f64,
    pub max_segment_ratio: f64,
    /// Cosine between corresponding directed original/proposed segments.
    pub min_direction_cos: f64,
    /// Maximum absolute chord-midpoint residual / local chord half-width.
    /// This is a geometric quality witness, NOT anatomical confidence.
    pub max_center_residual_fraction: f64,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            topology_tolerance_m: 1e-6,
            max_shift_fraction: 0.35,
            min_segment_ratio: 0.7,
            max_segment_ratio: 1.35,
            min_direction_cos: 0.5,
            max_center_residual_fraction: 0.15,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidGraph,
    InvalidOptions,
    InvalidGeometry,
    Topology(TopologyReviewError),
    OpenOrAmbiguousTopology,
    InvalidPath,
    OverlappingPaths,
    Budget,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    DegenerateTemplateSegment,
    MissingSurface,
    TangentOrAmbiguousCrossing,
    MultipleSurfaceIntervals,
    SeedOutside,
    DisplacementLimit,
    CenterResidual,
    SegmentLength,
    SegmentDirection,
    SegmentOutside,
    Budget,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointProposal {
    pub joint: usize,
    pub original: V,
    pub proposed: V,
    /// Three final transverse chord half-widths in metres.
    pub half_widths: [f64; 3],
    pub max_center_residual_fraction: f64,
    pub displacement: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChainReview {
    pub path: ChainPath,
    /// A complete path is accepted or refused atomically. No partial fit or
    /// silent fallback. The host can preview/confirm individual whole paths.
    pub result: Result<Vec<JointProposal>, Refusal>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub chains: Vec<ChainReview>,
    pub topology_tolerance_m: f64,
    pub triangle_tests: usize,
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn scale(a: V, s: f64) -> V {
    a.map(|v| v * s)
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
fn norm(a: V) -> f64 {
    a[0].hypot(a[1]).hypot(a[2])
}
fn finite(a: V) -> bool {
    a.iter().all(|v| v.is_finite())
}
fn unit(a: V, tol: f64) -> Option<V> {
    let n = norm(a);
    (n.is_finite() && n > tol).then(|| scale(a, 1. / n))
}
fn children(template: &[TemplateJoint]) -> Result<Vec<Vec<usize>>, Error> {
    if template.is_empty()
        || template.len() > MAX_JOINTS
        || template.iter().any(|j| !finite(j.position))
    {
        return Err(Error::InvalidGraph);
    }
    let mut children = vec![Vec::new(); template.len()];
    let mut roots = Vec::new();
    for (i, j) in template.iter().enumerate() {
        if let Some(p) = j.parent {
            if p == i || p >= template.len() {
                return Err(Error::InvalidGraph);
            }
            children[p].push(i);
        } else {
            roots.push(i);
        }
    }
    let mut count = 0usize;
    while let Some(i) = roots.pop() {
        count += 1;
        roots.extend(&children[i]);
    }
    if count != template.len() {
        return Err(Error::InvalidGraph);
    }
    Ok(children)
}
/// Discover maximal nonforking chains across the whole template, with no
/// names or assumed semantic sides. Root/fork/leaf endpoints remain fixed.
/// Short edges without an interior joint need no centerline proposal.
pub fn discover_paths(template: &[TemplateJoint]) -> Result<Vec<ChainPath>, Error> {
    let kids = children(template)?;
    let mut paths = Vec::new();
    for (start, child) in kids.iter().enumerate() {
        if template[start].parent.is_some() && child.len() == 1 {
            continue;
        }
        for &next in child {
            let mut ids = vec![start, next];
            let mut i = next;
            while kids[i].len() == 1 {
                i = kids[i][0];
                ids.push(i);
                if ids.len() > MAX_PATH {
                    return Err(Error::Budget);
                }
            }
            if ids.len() >= 3 {
                if paths.len() >= MAX_CHAINS {
                    return Err(Error::Budget);
                }
                paths.push(ChainPath { joints: ids });
            }
        }
    }
    Ok(paths)
}
fn validate_paths(
    template: &[TemplateJoint],
    kids: &[Vec<usize>],
    paths: &[ChainPath],
) -> Result<(), Error> {
    if paths.len() > MAX_CHAINS {
        return Err(Error::Budget);
    }
    let mut moving = BTreeSet::new();
    let mut locked = BTreeSet::new();
    for p in paths {
        let v = &p.joints;
        if v.len() < 3
            || v.len() > MAX_PATH
            || v.iter().any(|&i| i >= template.len())
            || v.windows(2).any(|w| template[w[1]].parent != Some(w[0]))
            || v[1..v.len() - 1].iter().any(|&i| kids[i].len() != 1)
        {
            return Err(Error::InvalidPath);
        }
        locked.insert(v[0]);
        locked.insert(v[v.len() - 1]);
        if v[1..v.len() - 1].iter().any(|&i| !moving.insert(i)) {
            return Err(Error::OverlappingPaths);
        }
    }
    if !moving.is_disjoint(&locked) {
        return Err(Error::OverlappingPaths);
    }
    Ok(())
}
#[derive(Clone, Copy)]
struct Tri {
    a: V,
    e1: V,
    e2: V,
    twice_area: f64,
}
struct Mesh {
    tris: Vec<Tri>,
    tol: f64,
    tests: usize,
}
#[derive(Clone, Copy)]
struct Hit {
    t: f64,
    orientation: bool,
    edge: bool,
}
impl Mesh {
    fn new(p: &Primitive, tol: f64) -> Result<Self, Error> {
        if p.positions.is_empty()
            || p.triangles.is_empty()
            || p.positions.iter().any(|&x| !finite(x))
        {
            return Err(Error::InvalidGeometry);
        }
        if p.triangles.len() > MAX_TRIANGLES {
            return Err(Error::Budget);
        }
        let mut tris = Vec::with_capacity(p.triangles.len());
        for tri in &p.triangles {
            let corners = tri.map(|c| {
                p.corner_to_position
                    .get(c as usize)
                    .and_then(|&i| p.positions.get(i as usize))
                    .copied()
            });
            let [Some(a), Some(b), Some(c)] = corners else {
                return Err(Error::InvalidGeometry);
            };
            let e1 = sub(b, a);
            let e2 = sub(c, a);
            let twice_area = norm(cross(e1, e2));
            if !twice_area.is_finite() || twice_area <= 0. {
                return Err(Error::InvalidGeometry);
            }
            tris.push(Tri {
                a,
                e1,
                e2,
                twice_area,
            });
        }
        let topology = review_mesh_topology(p, tol).map_err(Error::Topology)?;
        if !topology.resolved_closed_edge_manifold() {
            return Err(Error::OpenOrAmbiguousTopology);
        }
        Ok(Self {
            tris,
            tol,
            tests: 0,
        })
    }
    /// Signed crossings of the entire line, not merely first/last visible
    /// ray hits. Accept exactly one interval bracketing the seed, with
    /// opposite crossing orientation. Coincident face-edge hits must agree
    /// in orientation; mixed or isolated edge events refuse.
    fn chord(&mut self, origin: V, direction: V) -> Result<(f64, f64), Refusal> {
        let (lo, hi) = self.chord_interval(origin, direction, false)?;
        Ok((0.5 * (lo + hi), 0.5 * (hi - lo)))
    }

    fn chord_interval(
        &mut self,
        origin: V,
        direction: V,
        strict: bool,
    ) -> Result<(f64, f64), Refusal> {
        self.tests = self
            .tests
            .checked_add(self.tris.len())
            .ok_or(Refusal::Budget)?;
        if self.tests > MAX_TRIANGLE_TESTS {
            return Err(Refusal::Budget);
        }
        let mut hits = Vec::new();
        for tri in &self.tris {
            let p = cross(direction, tri.e2);
            let d = dot(tri.e1, p);
            if !d.is_finite() {
                return Err(Refusal::TangentOrAmbiguousCrossing);
            }
            if d.abs() <= ANGULAR_EPS * tri.twice_area {
                if strict {
                    let plane = dot(sub(origin, tri.a), cross(tri.e1, tri.e2));
                    // A truly parallel disjoint line is safe. Near-parallel
                    // nonzero determinant or coplanar contact is unresolved.
                    if d != 0. || !plane.is_finite() || plane.abs() <= self.tol * tri.twice_area {
                        return Err(Refusal::TangentOrAmbiguousCrossing);
                    }
                }
                continue;
            }
            let delta = sub(origin, tri.a);
            let u = dot(delta, p) / d;
            let q = cross(delta, tri.e1);
            let v = dot(direction, q) / d;
            if !u.is_finite() || !v.is_finite() {
                return Err(Refusal::TangentOrAmbiguousCrossing);
            }
            let w = 1. - u - v;
            if u < -BARY_EPS || v < -BARY_EPS || w < -BARY_EPS {
                continue;
            }
            let t = dot(tri.e2, q) / d;
            if !t.is_finite() {
                return Err(Refusal::TangentOrAmbiguousCrossing);
            }
            if hits.len() >= 1024 {
                return Err(Refusal::MultipleSurfaceIntervals);
            }
            hits.push(Hit {
                t,
                orientation: d > 0.,
                edge: u.min(v).min(w) <= BARY_EPS,
            });
        }
        hits.sort_by(|a, b| a.t.total_cmp(&b.t));
        let mut crossings = Vec::<(Hit, f64)>::new();
        let mut i = 0;
        while i < hits.len() {
            let first = hits[i];
            let mut end = i + 1;
            // Group only hits within first hit tolerance, not transitive
            // proximity. Distinct near interior hits are ambiguous sheets.
            while end < hits.len() && hits[end].t - first.t <= self.tol {
                end += 1;
            }
            let group = &hits[i..end];
            if group.len() > 1 {
                if group
                    .iter()
                    .any(|h| h.orientation != first.orientation || !h.edge)
                {
                    return Err(Refusal::TangentOrAmbiguousCrossing);
                }
            } else if first.edge {
                return Err(Refusal::TangentOrAmbiguousCrossing);
            }
            crossings.push((first, hits[end - 1].t));
            i = end;
            if !strict && crossings.len() > 2 {
                return Err(Refusal::MultipleSurfaceIntervals);
            }
        }
        if strict {
            return strict_containing_interval(&crossings, self.tol);
        }
        let crossings = crossings.iter().map(|(hit, _)| *hit).collect::<Vec<_>>();
        if crossings.is_empty() {
            return Err(Refusal::MissingSurface);
        }
        if crossings.len() != 2 || crossings[0].orientation == crossings[1].orientation {
            return Err(Refusal::TangentOrAmbiguousCrossing);
        }
        let lo = crossings[0].t;
        let hi = crossings[1].t;
        if lo >= -self.tol || hi <= self.tol {
            return Err(Refusal::SeedOutside);
        }
        Ok((lo, hi))
    }
}
/// For an independently authenticated closed embedded oriented surface,
/// an infinite line starts and ends outside. Disjoint interior intervals
/// are legitimate for concave geometry. Require every crossing to be
/// unambiguous and every adjacent orientation to alternate, then choose
/// the unique pair bracketing the seed. Use the innermost bounds of an
/// edge-hit group, not a favorable first-hit approximation.
fn strict_containing_interval(crossings: &[(Hit, f64)], tol: f64) -> Result<(f64, f64), Refusal> {
    if crossings.is_empty() {
        return Err(Refusal::MissingSurface);
    }
    if !crossings.len().is_multiple_of(2)
        || crossings
            .windows(2)
            .any(|p| p[0].0.orientation == p[1].0.orientation || p[1].0.t - p[0].1 <= tol)
    {
        return Err(Refusal::TangentOrAmbiguousCrossing);
    }
    for pair in crossings.as_chunks::<2>().0 {
        let lo = pair[0].1;
        let hi = pair[1].0.t;
        if lo < -tol && hi > tol {
            return Ok((lo, hi));
        }
    }
    Err(Refusal::SeedOutside)
}
/// Three deterministic equally-spaced directions in the plane normal to the
/// template tangent. Their projection sum is (3/2)I in that plane, giving
/// the least-squares transverse correction from chord midpoints.
fn directions(tangent: V, tol: f64) -> Option<[V; 3]> {
    let t = unit(tangent, tol)?;
    let k = (0..3).min_by(|&a, &b| t[a].abs().total_cmp(&t[b].abs()))?;
    let mut axis = [0.; 3];
    axis[k] = 1.;
    let x = unit(cross(t, axis), ANGULAR_EPS)?;
    let y = cross(t, x);
    Some(std::array::from_fn(|i| {
        let angle = 0.2718281828459045 + i as f64 * std::f64::consts::PI / 3.;
        let (s, c) = angle.sin_cos();
        add(scale(x, c), scale(y, s))
    }))
}
fn checked_options(o: Options) -> bool {
    o.topology_tolerance_m.is_finite()
        && (1e-12..=1e-2).contains(&o.topology_tolerance_m)
        && o.max_shift_fraction.is_finite()
        && (0. ..=0.75).contains(&o.max_shift_fraction)
        && o.min_segment_ratio.is_finite()
        && (0.25..=1.).contains(&o.min_segment_ratio)
        && o.max_segment_ratio.is_finite()
        && (1. ..=4.).contains(&o.max_segment_ratio)
        && o.min_direction_cos.is_finite()
        && (0. ..=1.).contains(&o.min_direction_cos)
        && o.max_center_residual_fraction.is_finite()
        && (0. ..=0.5).contains(&o.max_center_residual_fraction)
}
fn fit_path(
    mesh: &mut Mesh,
    template: &[TemplateJoint],
    path: &ChainPath,
    o: Options,
) -> Result<Vec<JointProposal>, Refusal> {
    let old = path
        .joints
        .iter()
        .map(|&i| template[i].position)
        .collect::<Vec<_>>();
    let mut next = old.clone();
    let mut results = Vec::new();
    for i in 1..old.len() - 1 {
        let basis = directions(sub(old[i + 1], old[i - 1]), mesh.tol)
            .ok_or(Refusal::DegenerateTemplateSegment)?;
        let local_length = norm(sub(old[i], old[i - 1])).min(norm(sub(old[i + 1], old[i])));
        if local_length <= mesh.tol || !local_length.is_finite() {
            return Err(Refusal::DegenerateTemplateSegment);
        }
        let mut pos = old[i];
        let mut final_result = None;
        for step in 0..=MAX_CENTER_STEPS {
            let mut widths = [0.; 3];
            let mut residual = 0.0_f64;
            let mut delta = [0.; 3];
            for j in 0..3 {
                let (mid, half) = mesh.chord(pos, basis[j])?;
                widths[j] = half;
                residual = residual.max(mid.abs() / half);
                delta = add(delta, scale(basis[j], mid * 2. / 3.));
            }
            let displacement = norm(sub(pos, old[i]));
            if displacement > o.max_shift_fraction * local_length {
                return Err(Refusal::DisplacementLimit);
            }
            if residual <= o.max_center_residual_fraction {
                final_result = Some(JointProposal {
                    joint: path.joints[i],
                    original: old[i],
                    proposed: pos,
                    half_widths: widths,
                    max_center_residual_fraction: residual,
                    displacement,
                });
                break;
            }
            if step == MAX_CENTER_STEPS {
                break;
            }
            pos = add(pos, delta);
            if !finite(pos) {
                return Err(Refusal::CenterResidual);
            }
        }
        let row = final_result.ok_or(Refusal::CenterResidual)?;
        next[i] = row.proposed;
        results.push(row);
    }
    // Preserve template segment intent. Endpoints are locked; all joints
    // influenced by a path are evaluated as one candidate, not independently
    // accepted edits that can collectively collapse or cross a segment.
    for (a, b) in old.windows(2).zip(next.windows(2)) {
        let u = sub(a[1], a[0]);
        let v = sub(b[1], b[0]);
        let l = norm(u);
        let m = norm(v);
        if !l.is_finite() || l <= mesh.tol || !m.is_finite() || m <= mesh.tol {
            return Err(Refusal::DegenerateTemplateSegment);
        }
        let r = m / l;
        if r < o.min_segment_ratio || r > o.max_segment_ratio {
            return Err(Refusal::SegmentLength);
        }
        if dot(scale(u, 1. / l), scale(v, 1. / m)) < o.min_direction_cos {
            return Err(Refusal::SegmentDirection);
        }
        // Additional finite sampled interior checks along the actual new
        // segments. They do not prove whole-segment or animated safety.
        let basis = directions(v, mesh.tol).ok_or(Refusal::DegenerateTemplateSegment)?;
        for t in [0.25, 0.5, 0.75] {
            let point = add(b[0], scale(v, t));
            for axis in basis {
                mesh.chord(point, axis).map_err(|e| {
                    if e == Refusal::Budget {
                        e
                    } else {
                        Refusal::SegmentOutside
                    }
                })?;
            }
        }
    }
    Ok(results)
}
/// Proposal only. The caller must authenticate source, aligned template
/// snapshot and chosen endpoint locks before preview or one undoable apply.
/// An empty explicit path list discovers all eligible template chains.
pub fn propose(
    primitive: &Primitive,
    template: &[TemplateJoint],
    paths: &[ChainPath],
    o: Options,
) -> Result<Report, Error> {
    if !checked_options(o) {
        return Err(Error::InvalidOptions);
    }
    let kids = children(template)?;
    let discovered = if paths.is_empty() {
        discover_paths(template)?
    } else {
        vec![]
    };
    let paths = if paths.is_empty() { &discovered } else { paths };
    validate_paths(template, &kids, paths)?;
    let mut mesh = Mesh::new(primitive, o.topology_tolerance_m)?;
    let chains = paths
        .iter()
        .map(|path| ChainReview {
            path: path.clone(),
            result: fit_path(&mut mesh, template, path, o),
        })
        .collect();
    Ok(Report {
        chains,
        topology_tolerance_m: o.topology_tolerance_m,
        triangle_tests: mesh.tests.min(MAX_TRIANGLE_TESTS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cuboid(offset: V) -> Primitive {
        let positions = [
            [-0.5, -2., -0.4],
            [0.5, -2., -0.4],
            [0.5, 2., -0.4],
            [-0.5, 2., -0.4],
            [-0.5, -2., 0.4],
            [0.5, -2., 0.4],
            [0.5, 2., 0.4],
            [-0.5, 2., 0.4],
        ]
        .map(|x| add(x, offset))
        .to_vec();
        let triangles = vec![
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
        ];
        Primitive {
            positions,
            corner_to_position: (0..8).collect(),
            triangles,
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        }
    }
    fn chain(x: f64) -> Vec<TemplateJoint> {
        // Parent order intentionally not topological.
        vec![
            TemplateJoint {
                parent: Some(2),
                position: [x, 0.15, 0.02],
            },
            TemplateJoint {
                parent: Some(0),
                position: [0., 1.4, 0.],
            },
            TemplateJoint {
                parent: None,
                position: [0., -1.4, 0.],
            },
        ]
    }
    #[test]
    fn strict_concave_intervals_choose_only_the_containing_pair() {
        let hit = |t, orientation| {
            (
                Hit {
                    t,
                    orientation,
                    edge: false,
                },
                t,
            )
        };
        let four = [
            hit(-9., true),
            hit(-6., false),
            hit(-2., true),
            hit(1.5, false),
        ];
        assert_eq!(strict_containing_interval(&four, 1e-6), Ok((-2., 1.5)));
        let gap = [
            hit(-9., true),
            hit(-2., false),
            hit(1., true),
            hit(3., false),
        ];
        assert_eq!(
            strict_containing_interval(&gap, 1e-6),
            Err(Refusal::SeedOutside)
        );
        let bad = [
            hit(-9., true),
            hit(-6., true),
            hit(-2., false),
            hit(1.5, false),
        ];
        assert_eq!(
            strict_containing_interval(&bad, 1e-6),
            Err(Refusal::TangentOrAmbiguousCrossing)
        );
        assert_eq!(
            strict_containing_interval(&four[..3], 1e-6),
            Err(Refusal::TangentOrAmbiguousCrossing)
        );
        let close = [
            hit(-9., true),
            hit(-2.0000005, false),
            hit(-2., true),
            hit(1.5, false),
        ];
        assert_eq!(
            strict_containing_interval(&close, 1e-6),
            Err(Refusal::TangentOrAmbiguousCrossing)
        );
        let mut group = four;
        group[2].1 += 0.0000003;
        assert_eq!(
            strict_containing_interval(&group, 1e-6),
            Ok((-1.9999997, 1.5))
        );
    }
    #[test]
    fn actual_closed_geometry_moves_not_just_bounds() {
        let mesh = cuboid([0.08, 0., 0.04]);
        let template = chain(0.24);
        let paths = discover_paths(&template).unwrap();
        assert_eq!(paths[0].joints, vec![2, 0, 1]);
        let report = propose(&mesh, &template, &[], Options::default()).unwrap();
        let row = report.chains[0].result.as_ref().unwrap()[0];
        assert_eq!(row.joint, 0);
        assert!(row.displacement > 0.08);
        assert!((row.proposed[0] - 0.08).abs() < 0.06);
        assert!((row.proposed[2] - 0.04).abs() < 0.06);
        assert_eq!(row.original, template[0].position);
        assert!(
            row.max_center_residual_fraction <= Options::default().max_center_residual_fraction
        );
    }
    #[test]
    fn open_shell_outside_and_second_shell_abstain() {
        let mut mesh = cuboid([0.; 3]);
        let template = chain(0.24);
        mesh.triangles.pop();
        assert_eq!(
            propose(&mesh, &template, &[], Options::default()),
            Err(Error::OpenOrAmbiguousTopology)
        );
        let mut mesh = cuboid([0.; 3]);
        let r = propose(&mesh, &chain(1.), &[], Options::default()).unwrap();
        assert!(r.chains[0].result.is_err());
        let other = cuboid([1.25, 0., 0.]);
        mesh.positions.extend(other.positions);
        mesh.corner_to_position = (0..16).collect();
        mesh.triangles
            .extend(other.triangles.into_iter().map(|t| t.map(|i| i + 8)));
        let r = propose(&mesh, &template, &[], Options::default()).unwrap();
        assert_eq!(r.chains[0].result, Err(Refusal::MultipleSurfaceIntervals));
    }
    #[test]
    fn path_boundaries_and_displacement_are_not_silently_relaxed() {
        let mut template = chain(0.24);
        template.push(TemplateJoint {
            parent: Some(0),
            position: [0.3, 1., 0.],
        });
        assert!(discover_paths(&template).unwrap().is_empty());
        let path = ChainPath {
            joints: vec![2, 0, 1],
        };
        assert_eq!(
            propose(&cuboid([0.; 3]), &template, &[path], Options::default()),
            Err(Error::InvalidPath)
        );
        let options = Options {
            max_shift_fraction: 0.01,
            ..Options::default()
        };
        let r = propose(&cuboid([0.; 3]), &chain(0.24), &[], options).unwrap();
        assert_eq!(r.chains[0].result, Err(Refusal::DisplacementLimit));
        let mut looped = chain(0.24);
        looped[2].parent = Some(1);
        assert_eq!(discover_paths(&looped), Err(Error::InvalidGraph));
    }
}
