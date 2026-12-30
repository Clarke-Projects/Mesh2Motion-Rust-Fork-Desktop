//! Constrained local seam-weight proposal; no geometry or source mutation.
//! Uses actual multi-pose normalized-linear skin matrices. Selected split
//! boundary groups share one simplex weight row. All other editable vertices
//! remain individual variables; unselected anchors retain exact source rows.
//! Caller must provide topology-confirmed seam groups and explicitly reviewed
//! neighborhood. No bone-name heuristics, global coordinate weld or auto-commit.
use crate::{
    normalize_weights, vertex_adjacency, AdjacencyBudget, NormalizePolicy, SkinVertex, Triangles,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_EDITABLE: usize = 128;
const MAX_LOCAL_POINTS: usize = 512;
const MAX_POSES: usize = 64;
const MAX_ITERATIONS: usize = 128;
const MAX_EVALUATIONS: usize = 1024;
const MAX_LOCAL_EDGES: usize = 4096;
const MAX_WORK: usize = 64_000_000;
const TOL: f64 = 1e-6;
const GAP_EPS: f64 = 1e-5;
const RATIO_EPS: f64 = 0.01;
const MIN_EDGE: f64 = 1e-5;
type Point = [f64; 3];
/// Column-major 3x4 world-times-inverse-bind matrix, exact actual pose slot.
pub type SeamSkinMatrix = [f64; 12];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileError {
    InvalidInput,
    ResourceLimit,
    UnsupportedSupport,
    UnrelatedEditablePoint,
    InvalidSeamGroup,
    UninformativeHoldout,
    NonfiniteObjective,
}
#[derive(Clone, Debug)]
pub struct ReconcileInput<'a> {
    pub positions: &'a [Point],
    pub indices: &'a [u32],
    pub source: &'a [SkinVertex],
    /// Exact pre-reviewed, pairwise-close source position ID groups.
    pub seam_groups: &'a [Vec<u32>],
    /// All topology-confirmed paired seam endpoints touching this region.
    /// Additional unselected split pairs are observed, never silently tied.
    pub paired_seam_endpoints: &'a [[u32; 2]],
    /// Explicit owner-reviewed local editable region, including group members.
    /// No implicit expansion beyond these vertices; outside region is anchored.
    pub editable: &'a [u32],
    /// Actual native skin palettes, disjoint training and held-out poses.
    pub training: &'a [Vec<SeamSkinMatrix>],
    pub held_out: &'a [Vec<SeamSkinMatrix>],
    pub iterations: usize,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReconcileQuality {
    pub samples: usize,
    pub max_gap_before: f64,
    pub max_gap_after: f64,
    pub max_incident_ratio_before: f64,
    pub max_incident_ratio_after: f64,
    pub worsened_gap_pairs: usize,
    pub improved_gap_pairs: usize,
    pub improved_selected_gap_pairs: usize,
    pub worsened_stretch_edges: usize,
    pub worsened_compression_edges: usize,
    pub worsened_short_edges: usize,
    pub max_displacement: f64,
}
impl ReconcileQuality {
    fn worsened(&self) -> bool {
        self.worsened_gap_pairs
            + self.worsened_stretch_edges
            + self.worsened_compression_edges
            + self.worsened_short_edges
            > 0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileStatus {
    RefusedWorsened,
    RefusedNoHeldOutImprovement,
    EligibleForReview,
}
#[derive(Clone, Debug)]
pub struct ReconcileProposal {
    /// Explicit private rows only. Even a numerically improved proposal is
    /// eligible for human review, never automatic apply.
    pub edits: Vec<(u32, SkinVertex)>,
    pub training: ReconcileQuality,
    pub held_out: ReconcileQuality,
    pub status: ReconcileStatus,
    pub initial_objective: f64,
    pub final_objective: f64,
    pub iterations: usize,
    pub limited_neighbor_supports: usize,
}
fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] + b[i])
}
fn scale(a: Point, s: f64) -> Point {
    a.map(|v| v * s)
}
fn dot(a: Point, b: Point) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn len(a: Point) -> f64 {
    dot(a, a).sqrt()
}
fn distance(a: Point, b: Point) -> f64 {
    len(sub(a, b))
}
fn transform(m: &SeamSkinMatrix, p: Point) -> Point {
    std::array::from_fn(|r| m[r] * p[0] + m[3 + r] * p[1] + m[6 + r] * p[2] + m[9 + r])
}
fn transformed(row: &SkinVertex, p: Point, palette: &[SeamSkinMatrix]) -> Point {
    row.joints
        .iter()
        .zip(row.weights)
        .fold([0.; 3], |q, (&j, w)| {
            add(q, scale(transform(&palette[j as usize], p), w))
        })
}
fn support(row: &SkinVertex) -> impl Iterator<Item = u32> + '_ {
    row.joints
        .iter()
        .copied()
        .zip(row.weights)
        .filter(|(_, w)| *w > 0.)
        .map(|(j, _)| j)
}
#[derive(Clone, Debug)]
struct Variable {
    members: Vec<usize>,
    slots: Vec<u32>,
    initial: Vec<f64>,
}
#[derive(Clone, Debug)]
struct Edge {
    a: usize,
    b: usize,
    rest: f64,
}
struct Plan {
    vars: Vec<Variable>,
    points: Vec<usize>,
    point_var: Vec<Option<usize>>,
    edges: Vec<Edge>,
    seams: Vec<[usize; 2]>,
    selected_seams: BTreeSet<[usize; 2]>,
    length_scale: f64,
    limited: usize,
}
fn row_weights(row: &SkinVertex, slots: &[u32]) -> Vec<f64> {
    slots
        .iter()
        .map(|j| {
            row.joints
                .iter()
                .zip(row.weights)
                .filter(|(k, _)| *k == j)
                .map(|(_, w)| w)
                .sum()
        })
        .collect()
}
/// Euclidean projection onto nonnegative sum-one simplex. This is a new
/// constrained optimizer step rather than the historical proportional paint
/// normalizer (which preserves valid old rows within its caller tolerance).
fn project(values: &[f64]) -> Result<Vec<f64>, ReconcileError> {
    if values.is_empty() || values.len() > 4 || values.iter().any(|v| !v.is_finite()) {
        return Err(ReconcileError::NonfiniteObjective);
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let mut sum = 0.;
    let mut theta = 0.;
    for (i, &v) in sorted.iter().enumerate() {
        sum += v;
        let t = (sum - 1.) / (i + 1) as f64;
        if v > t {
            theta = t;
        }
    }
    let mut out = values
        .iter()
        .map(|v| (v - theta).max(0.))
        .collect::<Vec<_>>();
    let n = out.iter().sum::<f64>();
    if !n.is_finite() || n <= 0. {
        return Err(ReconcileError::NonfiniteObjective);
    }
    out.iter_mut().for_each(|v| *v /= n);
    Ok(out)
}
fn plan(input: &ReconcileInput<'_>) -> Result<Plan, ReconcileError> {
    let n = input.positions.len();
    let slots = input
        .training
        .first()
        .ok_or(ReconcileError::InvalidInput)?
        .len();
    if input.source.len() != n
        || n == 0
        || n > 200_000
        || input.indices.len() > 600_000
        || input.paired_seam_endpoints.len() > 8192
        || slots == 0
        || slots > 65536
        || input.editable.is_empty()
        || input.editable.len() > MAX_EDITABLE
        || input.seam_groups.is_empty()
        || input.training.is_empty()
        || input.held_out.is_empty()
        || input.training.len() > MAX_POSES
        || input.held_out.len() > MAX_POSES
        || input.iterations == 0
        || input.iterations > MAX_ITERATIONS
    {
        return Err(ReconcileError::ResourceLimit);
    }
    if input.positions.iter().flatten().any(|v| !v.is_finite()) {
        return Err(ReconcileError::InvalidInput);
    }
    normalize_weights(input.source, slots, NormalizePolicy::Paint)
        .map_err(|_| ReconcileError::InvalidInput)?;
    // Validate without changing even tolerated source rows/anchors.
    if input
        .source
        .iter()
        .any(|r| (r.weights.iter().sum::<f64>() - 1.).abs() > 1e-5)
    {
        return Err(ReconcileError::InvalidInput);
    }
    for p in input.training.iter().chain(input.held_out) {
        if p.len() != slots || p.iter().flatten().any(|v| !v.is_finite()) {
            return Err(ReconcileError::InvalidInput);
        }
    }
    if !input.held_out.iter().any(|p| !input.training.contains(p)) {
        return Err(ReconcileError::UninformativeHoldout);
    }
    let editable = input
        .editable
        .iter()
        .map(|&v| v as usize)
        .collect::<BTreeSet<_>>();
    if editable.len() != input.editable.len() || editable.iter().any(|&v| v >= n) {
        return Err(ReconcileError::InvalidInput);
    }
    let adj = vertex_adjacency(
        n,
        Triangles::Indexed(input.indices),
        AdjacencyBudget {
            max_vertices: 200_000,
            max_triangles: 200_000,
            max_directed_edges: 1_200_000,
        },
    )
    .map_err(|_| ReconcileError::ResourceLimit)?;
    let mut vars = Vec::new();
    let mut seeds = BTreeSet::new();
    let mut group_slots = BTreeMap::<usize, Vec<u32>>::new();
    for group in input.seam_groups {
        let members = group.iter().map(|&v| v as usize).collect::<BTreeSet<_>>();
        if members.len() < 2
            || members.len() != group.len()
            || members.len() > 64
            || members
                .iter()
                .any(|v| !editable.contains(v) || !seeds.insert(*v))
        {
            return Err(ReconcileError::InvalidSeamGroup);
        }
        let members = members.into_iter().collect::<Vec<_>>();
        if members.iter().enumerate().any(|(i, &a)| {
            members[i + 1..]
                .iter()
                .any(|&b| distance(input.positions[a], input.positions[b]) > TOL)
        }) {
            return Err(ReconcileError::InvalidSeamGroup);
        }
        let allowed_pairs = input
            .paired_seam_endpoints
            .iter()
            .filter_map(|&[a, b]| {
                let (a, b) = (a as usize, b as usize);
                (members.contains(&a) && members.contains(&b)).then_some((a, b))
            })
            .collect::<Vec<_>>();
        let mut reached_group = BTreeSet::from([members[0]]);
        loop {
            let old_len = reached_group.len();
            for &(a, b) in &allowed_pairs {
                if reached_group.contains(&a) {
                    reached_group.insert(b);
                }
                if reached_group.contains(&b) {
                    reached_group.insert(a);
                }
            }
            if reached_group.len() == old_len {
                break;
            }
        }
        if reached_group.len() != members.len() {
            return Err(ReconcileError::InvalidSeamGroup);
        }
        let support = members
            .iter()
            .flat_map(|&v| support(&input.source[v]))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        // No silently discarded authored lane.
        if support.is_empty() || support.len() > 4 {
            return Err(ReconcileError::UnsupportedSupport);
        }
        let mut initial = vec![0.; support.len()];
        for &v in &members {
            for (i, w) in row_weights(&input.source[v], &support)
                .into_iter()
                .enumerate()
            {
                initial[i] += w / members.len() as f64;
            }
            group_slots.insert(v, support.clone());
        }
        vars.push(Variable {
            members,
            slots: support,
            initial: project(&initial)?,
        });
    }
    // All editable points must lie within the explicit local 3-ring region of
    // selected groups; no unrelated disconnected component or arbitrary edits.
    let mut reached = seeds
        .iter()
        .map(|&v| (v, 0usize))
        .collect::<BTreeMap<_, _>>();
    let mut queue = seeds.iter().copied().collect::<VecDeque<_>>();
    while let Some(v) = queue.pop_front() {
        let depth = reached[&v];
        if depth == 3 {
            continue;
        }
        for &u in &adj[v] {
            let u = u as usize;
            if editable.contains(&u) && !reached.contains_key(&u) {
                reached.insert(u, depth + 1);
                queue.push_back(u);
            }
        }
    }
    if reached.len() != editable.len() {
        return Err(ReconcileError::UnrelatedEditablePoint);
    }
    let mut limited = 0;
    for &v in editable.difference(&seeds) {
        let old = support(&input.source[v]).collect::<BTreeSet<_>>();
        let mut proposed = old.clone();
        for &u in &adj[v] {
            let u = u as usize;
            if editable.contains(&u) {
                if let Some(s) = group_slots.get(&u) {
                    proposed.extend(s.iter().copied());
                } else {
                    proposed.extend(support(&input.source[u]));
                }
            }
        }
        let support = if proposed.len() > 4 {
            limited += 1;
            old
        } else {
            proposed
        }
        .into_iter()
        .collect::<Vec<_>>();
        let initial = project(&row_weights(&input.source[v], &support))?;
        vars.push(Variable {
            members: vec![v],
            slots: support,
            initial,
        });
    }
    let mut points = editable.clone();
    let mut e = BTreeSet::new();
    for &v in &editable {
        for &u in &adj[v] {
            let u = u as usize;
            points.insert(u);
            e.insert([v.min(u), v.max(u)]);
        }
    }

    let mut observed_pairs = BTreeSet::new();
    for &[a, b] in input.paired_seam_endpoints {
        let (a, b) = (a as usize, b as usize);
        if a >= n || b >= n || a == b || distance(input.positions[a], input.positions[b]) > TOL {
            return Err(ReconcileError::InvalidSeamGroup);
        }
        if editable.contains(&a) || editable.contains(&b) {
            points.insert(a);
            points.insert(b);
            observed_pairs.insert([a.min(b), a.max(b)]);
        }
    }
    if points.len() > MAX_LOCAL_POINTS || e.is_empty() || e.len() > MAX_LOCAL_EDGES {
        return Err(ReconcileError::ResourceLimit);
    }
    let points = points.into_iter().collect::<Vec<_>>();
    let local = points
        .iter()
        .enumerate()
        .map(|(i, &v)| (v, i))
        .collect::<BTreeMap<_, _>>();
    let mut point_var = vec![None; points.len()];
    let mut seam_set = BTreeSet::new();
    for (i, v) in vars.iter().enumerate() {
        for &p in &v.members {
            point_var[local[&p]] = Some(i);
        }
        if v.members.len() > 1 {
            for (k, &a) in v.members.iter().enumerate() {
                for &b in &v.members[k + 1..] {
                    seam_set.insert([local[&a], local[&b]]);
                }
            }
        }
    }
    let selected_seams = seam_set.clone();
    for [a, b] in observed_pairs {
        seam_set.insert([local[&a], local[&b]]);
    }
    let seams = seam_set.into_iter().collect::<Vec<_>>();
    let edges = e
        .into_iter()
        .map(|[a, b]| Edge {
            a: local[&a],
            b: local[&b],
            rest: distance(input.positions[a], input.positions[b]),
        })
        .collect::<Vec<_>>();
    let mut lengths = edges
        .iter()
        .map(|e| e.rest)
        .filter(|&v| v >= MIN_EDGE)
        .collect::<Vec<_>>();
    lengths.sort_by(f64::total_cmp);
    let length_scale = *lengths
        .get(lengths.len() / 2)
        .ok_or(ReconcileError::InvalidInput)?;
    if !length_scale.is_finite() {
        return Err(ReconcileError::NonfiniteObjective);
    }
    Ok(Plan {
        vars,
        points,
        point_var,
        edges,
        seams,
        selected_seams,
        length_scale,
        limited,
    })
}
struct Frame {
    base: Vec<Point>,
    features: Vec<Vec<Point>>,
    edge_target: Vec<Point>,
    seam_target: Vec<Point>,
}
fn frame(input: &ReconcileInput<'_>, p: &Plan, palette: &[SeamSkinMatrix]) -> Frame {
    let base = p
        .points
        .iter()
        .map(|&v| transformed(&input.source[v], input.positions[v], palette))
        .collect::<Vec<_>>();
    let features = p
        .points
        .iter()
        .zip(&p.point_var)
        .map(|(&v, var)| {
            var.map_or_else(Vec::new, |i| {
                p.vars[i]
                    .slots
                    .iter()
                    .map(|&j| transform(&palette[j as usize], input.positions[v]))
                    .collect()
            })
        })
        .collect();
    let edge_target = p
        .edges
        .iter()
        .map(|e| {
            let v = sub(base[e.a], base[e.b]);
            let length = len(v);
            // Preserve actual edge direction but softly discourage extreme strain.
            // Never rotate an edge based on inferred anatomical direction.
            if length > MIN_EDGE && e.rest > MIN_EDGE {
                scale(v, length.clamp(e.rest * 0.85, e.rest * 1.15) / length)
            } else {
                v
            }
        })
        .collect();
    let seam_target = p
        .seams
        .iter()
        .map(|&[a, b]| {
            if p.selected_seams.contains(&[a, b]) {
                [0.; 3]
            } else {
                sub(base[a], base[b])
            }
        })
        .collect();
    Frame {
        base,
        features,
        edge_target,
        seam_target,
    }
}
fn positions(f: &Frame, p: &Plan, x: &[Vec<f64>]) -> Vec<Point> {
    p.point_var
        .iter()
        .enumerate()
        .map(|(i, v)| {
            v.map_or(f.base[i], |var| {
                f.features[i]
                    .iter()
                    .zip(&x[var])
                    .fold([0.; 3], |a, (&q, &w)| add(a, scale(q, w)))
            })
        })
        .collect()
}
fn eval(
    input: &ReconcileInput<'_>,
    p: &Plan,
    frames: &[Frame],
    x: &[Vec<f64>],
) -> Result<(f64, Vec<Vec<f64>>), ReconcileError> {
    let mut objective = 0.;
    let mut grad = x.iter().map(|v| vec![0.; v.len()]).collect::<Vec<_>>();
    let count = frames.len() as f64;
    let disp_weight = 1. / (count * p.length_scale * p.length_scale);
    for f in frames {
        let pts = positions(f, p, x);
        let mut point_grad = vec![[0.; 3]; pts.len()];
        for (i, var) in p.point_var.iter().enumerate() {
            if var.is_some() {
                let r = sub(pts[i], f.base[i]);
                objective += disp_weight * dot(r, r);
                point_grad[i] = scale(r, 2. * disp_weight);
            }
        }
        for (i, e) in p.edges.iter().enumerate() {
            let w = 2. / (count * e.rest.max(p.length_scale * 0.1).powi(2));
            let r = sub(sub(pts[e.a], pts[e.b]), f.edge_target[i]);
            objective += w * dot(r, r);
            point_grad[e.a] = add(point_grad[e.a], scale(r, 2. * w));
            point_grad[e.b] = sub(point_grad[e.b], scale(r, 2. * w));
        }
        // Preserve unselected neighboring seam displacement vectors;
        // selected groups share an equality variable and target zero gap.
        let seam_weight = 8. / (count * p.length_scale * p.length_scale);
        for (i, &[a, b]) in p.seams.iter().enumerate() {
            let r = sub(sub(pts[a], pts[b]), f.seam_target[i]);
            objective += seam_weight * dot(r, r);
            point_grad[a] = add(point_grad[a], scale(r, 2. * seam_weight));
            point_grad[b] = sub(point_grad[b], scale(r, 2. * seam_weight));
        }
        for (i, var) in p.point_var.iter().enumerate() {
            if let Some(var) = var {
                for (k, &q) in f.features[i].iter().enumerate() {
                    grad[*var][k] += dot(q, point_grad[i]);
                }
            }
        }
    }
    // Mild source-row regularization, per source member not per coordinate.
    for (var, v) in p.vars.iter().enumerate() {
        for &m in &v.members {
            let old = row_weights(&input.source[m], &v.slots);
            for (k, &w) in x[var].iter().enumerate() {
                let d = w - old[k];
                objective += 0.1 * d * d;
                grad[var][k] += 0.2 * d;
            }
        }
    }
    if !objective.is_finite() || grad.iter().flatten().any(|v| !v.is_finite()) {
        return Err(ReconcileError::NonfiniteObjective);
    }
    Ok((objective, grad))
}
fn quality(p: &Plan, frames: &[Frame], x: &[Vec<f64>]) -> Result<ReconcileQuality, ReconcileError> {
    let mut q = ReconcileQuality {
        samples: frames.len(),
        ..Default::default()
    };
    for f in frames {
        let out = positions(f, p, x);
        if out.iter().chain(&f.base).flatten().any(|v| !v.is_finite()) {
            return Err(ReconcileError::NonfiniteObjective);
        }
        for &[a, b] in &p.seams {
            let x = distance(f.base[a], f.base[b]);
            let y = distance(out[a], out[b]);
            if !x.is_finite() || !y.is_finite() {
                return Err(ReconcileError::NonfiniteObjective);
            }
            q.max_gap_before = q.max_gap_before.max(x);
            q.max_gap_after = q.max_gap_after.max(y);
            q.worsened_gap_pairs += usize::from(y > x + GAP_EPS);
            q.improved_gap_pairs += usize::from(y + GAP_EPS < x);
            q.improved_selected_gap_pairs +=
                usize::from(p.selected_seams.contains(&[a, b]) && y + GAP_EPS < x);
        }
        for e in &p.edges {
            let a = distance(f.base[e.a], f.base[e.b]);
            let b = distance(out[e.a], out[e.b]);
            if !a.is_finite() || !b.is_finite() {
                return Err(ReconcileError::NonfiniteObjective);
            }
            if e.rest < MIN_EDGE {
                q.worsened_short_edges +=
                    usize::from((b - e.rest).abs() > (a - e.rest).abs() + GAP_EPS);
                continue;
            }
            let eps = RATIO_EPS.max(GAP_EPS / e.rest);
            let a = a / e.rest;
            let b = b / e.rest;
            q.max_incident_ratio_before = q.max_incident_ratio_before.max(a);
            q.max_incident_ratio_after = q.max_incident_ratio_after.max(b);
            q.worsened_stretch_edges += usize::from((b - 1.).max(0.) > (a - 1.).max(0.) + eps);
            q.worsened_compression_edges += usize::from((1. - b).max(0.) > (1. - a).max(0.) + eps);
        }
        for (i, v) in p.point_var.iter().enumerate() {
            if v.is_some() {
                q.max_displacement = q.max_displacement.max(distance(f.base[i], out[i]));
            }
        }
    }
    Ok(q)
}
/// Quadratic multi-pose displacement/edge-strain objective, shared selected
/// simplex variables, projected gradient with monotonic backtracking. The
/// held-out pose gate is separate from objective training; worsening refuses
/// and never straight-through applies rows. No continuous-time guarantee.
pub fn propose_seam_reconciliation(
    input: &ReconcileInput<'_>,
) -> Result<ReconcileProposal, ReconcileError> {
    let p = plan(input)?;
    let work_per_eval = input
        .training
        .len()
        .checked_mul(p.points.len() + p.edges.len() + p.seams.len())
        .ok_or(ReconcileError::ResourceLimit)?;
    let max_evaluations = MAX_EVALUATIONS.min(MAX_WORK / work_per_eval.max(1));
    if max_evaluations < 2 {
        return Err(ReconcileError::ResourceLimit);
    }
    let frames = input
        .training
        .iter()
        .map(|m| frame(input, &p, m))
        .collect::<Vec<_>>();
    let mut x = p.vars.iter().map(|v| v.initial.clone()).collect::<Vec<_>>();
    let (initial, mut gradient) = eval(input, &p, &frames, &x)?;
    let mut objective = initial;
    let mut step = 1.;
    let mut evaluations = 1;
    let mut iterations = 0;
    for _ in 0..input.iterations {
        let mut improved = false;
        for _ in 0..24 {
            if evaluations >= max_evaluations {
                break;
            }
            let trial = x
                .iter()
                .zip(&gradient)
                .map(|(x, g)| {
                    project(
                        &x.iter()
                            .zip(g)
                            .map(|(x, g)| x - step * g)
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let (loss, g) = eval(input, &p, &frames, &trial)?;
            evaluations += 1;
            if loss < objective - 1e-12 * objective.max(1.) {
                x = trial;
                objective = loss;
                gradient = g;
                iterations += 1;
                step = (step * 1.5).min(1.);
                improved = true;
                break;
            }
            step *= 0.5;
        }
        if !improved {
            break;
        }
    }
    let training = quality(&p, &frames, &x)?;
    let held = input
        .held_out
        .iter()
        .map(|m| frame(input, &p, m))
        .collect::<Vec<_>>();
    let held_out = quality(&p, &held, &x)?;
    let status = if training.worsened() || held_out.worsened() {
        ReconcileStatus::RefusedWorsened
    } else if held_out.improved_selected_gap_pairs == 0 {
        ReconcileStatus::RefusedNoHeldOutImprovement
    } else {
        ReconcileStatus::EligibleForReview
    };
    let mut edits = Vec::new();
    for (i, var) in p.vars.iter().enumerate() {
        let mut joints = [var.slots[0]; 4];
        let mut weights = [0.; 4];
        for (k, &j) in var.slots.iter().enumerate() {
            joints[k] = j;
            weights[k] = x[i][k];
        }
        let row = SkinVertex { joints, weights };
        for &m in &var.members {
            edits.push((m as u32, row));
        }
    }
    edits.sort_by_key(|(id, _)| *id);
    Ok(ReconcileProposal {
        edits,
        training,
        held_out,
        status,
        initial_objective: initial,
        final_objective: objective,
        iterations,
        limited_neighbor_supports: p.limited,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn m(x: f64) -> SeamSkinMatrix {
        [1., 0., 0., 0., 1., 0., 0., 0., 1., x, 0., 0.]
    }
    #[test]
    fn exact_equal_seam_nonnegative_normalized_owned_region_and_heldout_refusal() {
        let positions = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 0.],
            [-1., 0., 0.],
            [0., -1., 0.],
        ];
        let rows = [0, 0, 0, 1, 1, 1].map(|j| SkinVertex {
            joints: [j; 4],
            weights: [1., 0., 0., 0.],
        });
        let training = vec![vec![m(0.), m(0.1)], vec![m(0.), m(-0.15)]];
        let held = vec![vec![m(0.), m(0.3)]];
        let groups = vec![vec![0, 3]];
        let input = ReconcileInput {
            positions: &positions,
            indices: &[0, 1, 2, 3, 4, 5],
            source: &rows,
            seam_groups: &groups,
            paired_seam_endpoints: &[[0, 3]],
            editable: &[0, 3],
            training: &training,
            held_out: &held,
            iterations: 64,
        };
        let p = propose_seam_reconciliation(&input).unwrap();
        assert_eq!(p.edits.len(), 2);
        assert_eq!(p.edits[0].1, p.edits[1].1);
        assert!(p.edits[0].1.weights.iter().all(|w| *w >= 0.));
        assert!((p.edits[0].1.weights.iter().sum::<f64>() - 1.).abs() < 1e-12);
        assert_eq!(p.held_out.max_gap_after, 0.);
        assert_eq!(p.status, ReconcileStatus::RefusedWorsened);
        assert_eq!(rows[0].joints[0], 0);
        assert_eq!(rows[3].joints[0], 1);
    }
}
