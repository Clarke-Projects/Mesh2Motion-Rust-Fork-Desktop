//! Geometry-only detached lamina root/tip review, not anatomy recognition.
//! Uses exact source primitive positions/corners and explicitly supplied
//! support faces (e.g. body). No name, material or skeleton is consulted.
//! Opposing-surface thickness, support proximity, graph distance and
//! station breadth are diagnostics. Every proposed path must pass the
//! independent complete-source detached interior/full-segment verifier.
//! No automatic attachment, skin assignment or scene mutation.
use crate::{
    auto_rig_centerline::{
        verify_detached_candidate, CandidateError, CandidateReport, DetachedComponent,
    },
    triangle_bvh::{Error as BvhError, TriangleBvh, Work as BvhWork},
    Primitive,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

type V = [f64; 3];
const MAX_ROWS: usize = 200_000;
const MAX_PAIR_CHECKS: usize = 64_000_000;
const MAX_STATIONS: usize = 32;
const MAX_SCALES: usize = 8;
#[derive(Clone, Debug)]
pub struct LaminaPolicy {
    /// Explicit source metric tolerance passed unchanged to independent verifier.
    pub topology_tolerance_m: f64,
    pub ray_offset_m: f64,
    pub maximum_opposed_distance_m: f64,
    /// Opposing face normal dot must be <= -minimum_opposed_normal_cos.
    pub minimum_opposed_normal_cos: f64,
    pub minimum_opposed_coverage: f64,
    /// Ascending positive factors of measured median thickness.
    pub root_proximity_scales: Vec<f64>,
    /// Normalized geodesic levels, including 0 and 1, strictly ascending.
    pub stations: Vec<f64>,
    pub station_band_half_width: f64,
    /// Maximum first/last station drift across scales relative to the
    /// shortest root-to-farthest geodesic extent.
    pub max_root_tip_drift_fraction: f64,
    /// Explicit bound no larger than the implementation cap.
    pub max_pair_checks: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub level: f64,
    pub center_m: V,
    pub rms_breadth_m: f64,
    /// Exact representative source position IDs used by the station.
    pub representative_rows: Vec<u32>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ScaleReview {
    pub proximity_factor: f64,
    pub root_representative_rows: Vec<u32>,
    pub farthest_geodesic_m: f64,
    pub stations: Vec<Station>,
    /// Strict independent continuous-segment/interior verifier verdict.
    /// A success qualifies a review candidate only, not ownership or fit.
    /// A refusal retains the geometric diagnostics, never a qualified path.
    pub verification: Result<CandidateReport, CandidateError>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct LaminaReview {
    pub opposing_faces: usize,
    pub region_faces: usize,
    pub median_thickness_m: f64,
    pub scales: Vec<ScaleReview>,
    /// Actual leaf callback visits, including skipped self rays.
    pub pair_checks: usize,
    pub bvh_node_visits: usize,
    /// Original exhaustive comparison count, diagnostic only.
    pub exhaustive_pair_checks: usize,
}
impl LaminaReview {
    /// Explicit qualification gate: success of the measurement function
    /// itself does NOT authorize a path. Every scale must have independently
    /// passed complete-source continuous segment admission.
    pub fn qualified_paths(&self) -> Result<&[ScaleReview], LaminaError> {
        for (scale, row) in self.scales.iter().enumerate() {
            if let Err(error) = &row.verification {
                return Err(LaminaError::Verifier {
                    scale,
                    error: error.clone(),
                });
            }
        }
        Ok(&self.scales)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaminaError {
    Policy,
    Geometry,
    Membership,
    Support,
    Budget,
    OpposedCoverage,
    AmbiguousRoot { scale: usize },
    Disconnected,
    EmptyStation { scale: usize, station: usize },
    UnstableRootTip,
    Verifier { scale: usize, error: CandidateError },
}

fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn mul(a: V, s: f64) -> V {
    a.map(|x| x * s)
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
    a.into_iter().all(f64::is_finite)
}
fn key(a: V) -> [u64; 3] {
    a.map(|v| if v == 0. { 0 } else { v.to_bits() })
}
fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.
}
fn bvh_error(error: BvhError) -> LaminaError {
    match error {
        BvhError::Budget => LaminaError::Budget,
        BvhError::Input => LaminaError::Geometry,
    }
}
fn valid_policy(p: &LaminaPolicy) -> bool {
    (1e-12..=1e-2).contains(&p.topology_tolerance_m)
        && positive(p.ray_offset_m)
        && positive(p.maximum_opposed_distance_m)
        && p.ray_offset_m < p.maximum_opposed_distance_m
        && (0. ..=1.).contains(&p.minimum_opposed_normal_cos)
        && p.minimum_opposed_coverage > 0.
        && (0. ..=1.).contains(&p.minimum_opposed_coverage)
        && (2..=MAX_SCALES).contains(&p.root_proximity_scales.len())
        && p.root_proximity_scales.iter().copied().all(positive)
        && p.root_proximity_scales.windows(2).all(|p| p[0] < p[1])
        && (2..=MAX_STATIONS).contains(&p.stations.len())
        && p.stations.first() == Some(&0.)
        && p.stations.last() == Some(&1.)
        && p.stations.windows(2).all(|p| p[0] < p[1])
        && positive(p.station_band_half_width)
        && p.station_band_half_width <= 0.5
        && positive(p.max_root_tip_drift_fraction)
        && p.max_root_tip_drift_fraction <= 1.
        && (1..=MAX_PAIR_CHECKS).contains(&p.max_pair_checks)
}
fn ids(rows: &[u32], bound: usize) -> Option<BTreeSet<u32>> {
    let s = rows.iter().copied().collect::<BTreeSet<_>>();
    (!s.is_empty() && s.len() == rows.len() && s.iter().all(|&x| (x as usize) < bound)).then_some(s)
}
fn triangle(p: &Primitive, tid: usize) -> Option<([u32; 3], [u32; 3], [V; 3])> {
    let c = *p.triangles.get(tid)?;
    let [a, b, d] = c.map(|i| p.corner_to_position.get(i as usize).copied());
    let row = [a?, b?, d?];
    let [a, b, d] = row.map(|i| p.positions.get(i as usize).copied());
    Some((c, row, [a?, b?, d?]))
}
#[derive(Clone, Copy)]
struct Face {
    p: [V; 3],
    n: V,
    area: f64,
}
impl Face {
    fn new(p: [V; 3]) -> Option<Self> {
        if !p.iter().copied().all(finite) {
            return None;
        }
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let l = norm(n);
        positive(l).then(|| Self {
            p,
            n: mul(n, 1. / l),
            area: l * 0.5,
        })
    }
    fn center(self) -> V {
        mul(add(add(self.p[0], self.p[1]), self.p[2]), 1. / 3.)
    }
}
/// Closest distance to triangle plane interior or any of its three segments;
/// supports distance-only degenerate source support triangles without
/// interpreting the support as a closed solid.
fn point_triangle(p: V, t: [V; 3]) -> f64 {
    let u = sub(t[1], t[0]);
    let w = sub(t[2], t[0]);
    let a = sub(p, t[0]);
    let uu = dot(u, u);
    let uw = dot(u, w);
    let ww = dot(w, w);
    let det = uu * ww - uw * uw;
    let mut best = f64::INFINITY;
    if positive(det) {
        let s = (dot(a, u) * ww - dot(a, w) * uw) / det;
        let r = (dot(a, w) * uu - dot(a, u) * uw) / det;
        if s >= 0. && r >= 0. && s + r <= 1. {
            best = norm(sub(add(t[0], add(mul(u, s), mul(w, r))), p));
        }
    }
    for i in 0..3 {
        let d = sub(t[(i + 1) % 3], t[i]);
        let dd = dot(d, d);
        let x = if dd > 0. {
            (dot(sub(p, t[i]), d) / dd).clamp(0., 1.)
        } else {
            0.
        };
        best = best.min(norm(sub(add(t[i], mul(d, x)), p)));
    }
    best
}
/// Actual nearest ray/triangle intersection. Numerically ambiguous grazing
/// is not positive opposing-thickness evidence; no guessed interior label.
fn ray(origin: V, d: V, t: [V; 3], eps: f64, max: f64) -> Option<f64> {
    let a = sub(t[1], t[0]);
    let b = sub(t[2], t[0]);
    let h = cross(d, b);
    let det = dot(a, h);
    // Relative determinant and inclusive barycentric arithmetic with fixed
    // machine-precision allowance; geometry-scale thresholds are policy.
    if det.abs() <= 64. * f64::EPSILON * norm(a) * norm(b) {
        return None;
    }
    let s = sub(origin, t[0]);
    let u = dot(s, h) / det;
    let q = cross(s, a);
    let v = dot(d, q) / det;
    let t = dot(b, q) / det;
    let e = 64. * f64::EPSILON;
    (u >= -e && v >= -e && u + v <= 1. + e && t > eps && t <= max && t.is_finite()).then_some(t)
}
#[derive(Clone, Copy, Debug)]
struct Queue {
    distance: f64,
    row: usize,
}
impl Eq for Queue {}
impl PartialEq for Queue {
    fn eq(&self, o: &Self) -> bool {
        self.distance.to_bits() == o.distance.to_bits() && self.row == o.row
    }
}
impl Ord for Queue {
    fn cmp(&self, o: &Self) -> Ordering {
        o.distance
            .total_cmp(&self.distance)
            .then_with(|| o.row.cmp(&self.row))
    }
}
impl PartialOrd for Queue {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
fn geodesic(graph: &[BTreeMap<usize, f64>], roots: &[usize]) -> Vec<f64> {
    let mut dist = vec![f64::INFINITY; graph.len()];
    let mut q = BinaryHeap::new();
    for &r in roots {
        dist[r] = 0.;
        q.push(Queue {
            distance: 0.,
            row: r,
        });
    }
    while let Some(Queue { distance, row }) = q.pop() {
        if distance != dist[row] {
            continue;
        }
        for (&j, &l) in &graph[row] {
            let d = distance + l;
            if d < dist[j] {
                dist[j] = d;
                q.push(Queue {
                    distance: d,
                    row: j,
                });
            }
        }
    }
    dist
}
fn root_connected(graph: &[BTreeMap<usize, f64>], roots: &[usize]) -> bool {
    let Some(&first) = roots.first() else {
        return false;
    };
    let allowed = roots.iter().copied().collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    let mut todo = vec![first];
    while let Some(i) = todo.pop() {
        if seen.insert(i) {
            todo.extend(graph[i].keys().filter(|&&j| allowed.contains(&j)).copied());
        }
    }
    seen.len() == roots.len()
}
/// Review detached candidate against explicitly supplied actual support face IDs.
/// Stable source correspondence retained, no sampling or graph shortcut grants
/// acceptance. Each scale's complete path independently verified; call
/// qualified_paths() to obtain all-pass review qualification. Geometry failure
/// refuses measurement; verifier refusal remains an explicit diagnostic.
pub fn review_detached_lamina(
    source: &Primitive,
    component: &DetachedComponent,
    support_faces: &[u32],
    policy: &LaminaPolicy,
) -> Result<LaminaReview, LaminaError> {
    use LaminaError::*;
    if !valid_policy(policy) {
        return Err(Policy);
    }
    if source.positions.len() > MAX_ROWS
        || source.triangles.len() > MAX_ROWS
        || source.corner_to_position.len() > 3 * MAX_ROWS
        || component.positions.len() > MAX_ROWS
        || component.corners.len() > 3 * MAX_ROWS
        || support_faces.len() > MAX_ROWS
    {
        return Err(Budget);
    }
    let ps = ids(&component.positions, source.positions.len()).ok_or(Membership)?;
    let cs = ids(&component.corners, source.corner_to_position.len()).ok_or(Membership)?;
    let support = ids(support_faces, source.triangles.len()).ok_or(Support)?;
    let mut point_keys = BTreeMap::<[u64; 3], usize>::new();
    let mut rows = Vec::new();
    let mut points = Vec::new();
    let mut local = BTreeMap::new();
    for &i in &ps {
        let p = source.positions[i as usize];
        if !finite(p) {
            return Err(Geometry);
        }
        let j = *point_keys.entry(key(p)).or_insert_with(|| {
            let j = points.len();
            points.push(p);
            rows.push(i);
            j
        });
        local.insert(i, j);
    }
    let mut graph = vec![BTreeMap::new(); points.len()];
    let mut weights = vec![0.; points.len()];
    let mut region = Vec::new();
    let mut other = Vec::new();
    let mut seen_p = BTreeSet::new();
    let mut seen_c = BTreeSet::new();
    for i in 0..source.triangles.len() {
        let (corners, pos, pts) = triangle(source, i).ok_or(Geometry)?;
        let n = pos.iter().filter(|p| ps.contains(*p)).count();
        if n > 0 {
            if n != 3 || !corners.iter().all(|c| cs.contains(c)) || support.contains(&(i as u32)) {
                return Err(Membership);
            }
            let face = Face::new(pts).ok_or(Geometry)?;
            let ls = pos.map(|p| local[&p]);
            if ls[0] == ls[1] || ls[1] == ls[2] || ls[2] == ls[0] {
                return Err(Geometry);
            }
            for j in 0..3 {
                weights[ls[j]] += face.area / 3.;
                let a = ls[j];
                let b = ls[(j + 1) % 3];
                let d = norm(sub(points[a], points[b]));
                if !positive(d) {
                    return Err(Geometry);
                }
                graph[a].insert(b, d);
                graph[b].insert(a, d);
            }
            region.push(face);
            seen_p.extend(pos);
            seen_c.extend(corners);
        } else {
            if corners.iter().any(|c| cs.contains(c)) {
                return Err(Membership);
            }
            if support.contains(&(i as u32)) {
                if pts
                    .iter()
                    .any(|&p| !finite(p) || point_keys.contains_key(&key(p)))
                {
                    return Err(Support);
                }
                other.push(pts);
            }
        }
    }
    if seen_p != ps || seen_c != cs || region.is_empty() || other.len() != support.len() {
        return Err(Membership);
    }
    // Actual bounded work rather than requiring the full source-pair
    // Cartesian product. Record exhaustive cost diagnostically. Even if
    // pruning degenerates, actual visits/pair budgets refuse, never fallback
    // to sampled nearest vertices or accept incomplete nearest evidence.
    let exhaustive_pair_checks = region
        .len()
        .checked_mul(region.len() - 1)
        .and_then(|v| {
            points
                .len()
                .checked_mul(other.len())
                .and_then(|n| v.checked_add(n))
        })
        .ok_or(Budget)?;
    let mut work = BvhWork::new(
        policy.max_pair_checks,
        policy.max_pair_checks.checked_mul(4).ok_or(Budget)?,
    );
    let region_tris = region.iter().map(|f| f.p).collect::<Vec<_>>();
    let region_bvh =
        TriangleBvh::new(&region_tris, policy.topology_tolerance_m).map_err(bvh_error)?;
    let support_bvh = TriangleBvh::new(&other, policy.topology_tolerance_m).map_err(bvh_error)?;
    let mut thickness = Vec::new();
    for (i, &f) in region.iter().enumerate() {
        let origin = sub(f.center(), mul(f.n, policy.ray_offset_m));
        let d = mul(f.n, -1.);
        let mut nearest = None::<(f64, f64)>;
        region_bvh
            .ray_candidates(
                origin,
                d,
                policy.ray_offset_m,
                policy.maximum_opposed_distance_m,
                &mut work,
                |j| {
                    if i == j {
                        return;
                    }
                    let g = region[j];
                    if let Some(t) = ray(
                        origin,
                        d,
                        g.p,
                        policy.ray_offset_m,
                        policy.maximum_opposed_distance_m,
                    ) {
                        let nd = dot(f.n, g.n);
                        if nearest.is_none_or(|(old, n)| t < old || (t == old && nd > n)) {
                            nearest = Some((t, nd));
                        }
                    }
                },
            )
            .map_err(bvh_error)?;
        if let Some((t, nd)) = nearest {
            if nd <= -policy.minimum_opposed_normal_cos {
                thickness.push(t + policy.ray_offset_m);
            }
        }
    }
    if thickness.is_empty()
        || (thickness.len() as f64) / (region.len() as f64) < policy.minimum_opposed_coverage
    {
        return Err(OpposedCoverage);
    }
    thickness.sort_by(f64::total_cmp);
    let m = thickness.len() / 2;
    let median = if thickness.len().is_multiple_of(2) {
        0.5 * thickness[m - 1] + 0.5 * thickness[m]
    } else {
        thickness[m]
    };
    if !positive(median) {
        return Err(Geometry);
    }
    let mut proximity = Vec::with_capacity(points.len());
    for &p in &points {
        proximity.push(
            support_bvh
                .nearest_distance(p, &mut work, |j| point_triangle(p, other[j]))
                .map_err(bvh_error)?,
        );
    }
    let mut provisional = Vec::new();
    for (scale, &factor) in policy.root_proximity_scales.iter().enumerate() {
        let limit = median * factor;
        if !positive(limit) {
            return Err(Policy);
        }
        let roots = proximity
            .iter()
            .enumerate()
            .filter_map(|(i, &d)| (d <= limit).then_some(i))
            .collect::<Vec<_>>();
        if !root_connected(&graph, &roots) || roots.len() == points.len() {
            return Err(AmbiguousRoot { scale });
        }
        let dist = geodesic(&graph, &roots);
        if dist.iter().any(|d| !d.is_finite()) {
            return Err(Disconnected);
        }
        let extent = dist.iter().copied().fold(0., f64::max);
        if !positive(extent) {
            return Err(Disconnected);
        }
        let mut stations = Vec::new();
        for (station, &level) in policy.stations.iter().enumerate() {
            let members = dist
                .iter()
                .enumerate()
                .filter_map(|(i, &d)| {
                    ((d / extent - level).abs() <= policy.station_band_half_width).then_some(i)
                })
                .collect::<Vec<_>>();
            let weight = members.iter().map(|&i| weights[i]).sum::<f64>();
            if !positive(weight) {
                return Err(EmptyStation { scale, station });
            }
            let center = mul(
                members
                    .iter()
                    .fold([0.; 3], |a, &i| add(a, mul(points[i], weights[i]))),
                1. / weight,
            );
            let spread = (members
                .iter()
                .map(|&i| dot(sub(points[i], center), sub(points[i], center)) * weights[i])
                .sum::<f64>()
                / weight)
                .sqrt();
            if !finite(center) || !spread.is_finite() {
                return Err(Geometry);
            }
            stations.push(Station {
                level,
                center_m: center,
                rms_breadth_m: spread,
                representative_rows: members.iter().map(|&i| rows[i]).collect(),
            });
        }
        provisional.push((factor, roots, extent, stations));
    }
    let shortest = provisional
        .iter()
        .map(|x| x.2)
        .fold(f64::INFINITY, f64::min);
    for (_, _, _, a) in &provisional {
        for (_, _, _, b) in &provisional {
            if [0, a.len() - 1].into_iter().any(|i| {
                norm(sub(a[i].center_m, b[i].center_m))
                    > shortest * policy.max_root_tip_drift_fraction
            }) {
                return Err(UnstableRootTip);
            }
        }
    }
    let mut scales = Vec::new();
    for (factor, roots, extent, stations) in provisional {
        let centers = stations.iter().map(|s| s.center_m).collect::<Vec<_>>();
        let edges = (0..centers.len() - 1)
            .map(|i| [i, i + 1])
            .collect::<Vec<_>>();
        let verification = verify_detached_candidate(
            source,
            component,
            &centers,
            &edges,
            policy.topology_tolerance_m,
        );
        scales.push(ScaleReview {
            proximity_factor: factor,
            root_representative_rows: roots.iter().map(|&i| rows[i]).collect(),
            farthest_geodesic_m: extent,
            stations,
            verification,
        });
    }
    Ok(LaminaReview {
        opposing_faces: thickness.len(),
        region_faces: region.len(),
        median_thickness_m: median,
        scales,
        pair_checks: work.pairs,
        bvh_node_visits: work.nodes,
        exhaustive_pair_checks,
    })
}
