//! Exact geometry-domain comparative seam sampling. No pose inference, weight
//! mutation or repair acceptance. Paired edges follow the same unique
//! opposite-winding distance grouping as skin_seam_review.
use crate::{
    mesh_topology_review::{distance, distance_groups},
    Primitive,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_TRIANGLES: usize = 200_000;
pub const SEAM_GAP_EPSILON: f64 = 1e-5;
pub const SEAM_EDGE_MIN_LENGTH: f64 = 1e-5;
pub const SEAM_STRETCH_RELATIVE_EPSILON: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamMetricError {
    InvalidGeometry,
    InvalidSelection,
    ResourceLimit,
    NonfiniteSample,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairedBoundaryEdge {
    pub first: [usize; 2],
    pub second: [usize; 2],
}
#[derive(Clone, Debug)]
pub struct SeamMetricPlan {
    pub paired_edges: Vec<PairedBoundaryEdge>,
    pub local_paired_edges: Vec<PairedBoundaryEdge>,
    /// Original source position indices for unique incident edges.
    pub local_edges: Vec<[usize; 2]>,
    pub required_points: Vec<usize>,
    /// Very short incident edges are counted and excluded from ratios only.
    pub short_local_edges: usize,
    pub short_edges: Vec<[usize; 2]>,
    pub short_rest_lengths: Vec<f64>,
    /// Position-domain rest lengths for local_edges, same order.
    pub rest_lengths: Vec<f64>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GapMetric {
    pub max: f64,
    pub p95: f64,
    pub count: usize,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StretchMetric {
    pub max_ratio: f64,
    pub p95_ratio: f64,
    pub min_ratio: f64,
    pub p95_absolute_deviation: f64,
    pub count: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SeamFrameComparison {
    pub gap_before: GapMetric,
    pub gap_after: GapMetric,
    pub local_gap_before: GapMetric,
    pub local_gap_after: GapMetric,
    pub local_stretch_before: StretchMetric,
    pub local_stretch_after: StretchMetric,
    pub worsened_gap_pairs: usize,
    pub improved_local_gap_pairs: usize,
    pub worsened_stretch_edges: usize,
    pub worsened_compression_edges: usize,
    pub worsened_short_edges: usize,
}
fn percentile95(sorted: &[f64]) -> f64 {
    if sorted.is_empty() {
        0.
    } else {
        sorted[(sorted.len() * 95).div_ceil(100) - 1]
    }
}
fn gap(mut v: Vec<f64>) -> GapMetric {
    v.sort_by(f64::total_cmp);
    GapMetric {
        max: v.last().copied().unwrap_or(0.),
        p95: percentile95(&v),
        count: v.len(),
    }
}
fn stretch(mut v: Vec<f64>) -> StretchMetric {
    v.sort_by(f64::total_cmp);
    let mut deviation = v.iter().map(|x| (x - 1.).abs()).collect::<Vec<_>>();
    deviation.sort_by(f64::total_cmp);
    StretchMetric {
        max_ratio: v.last().copied().unwrap_or(1.),
        min_ratio: v.first().copied().unwrap_or(1.),
        p95_ratio: if v.is_empty() { 1. } else { percentile95(&v) },
        p95_absolute_deviation: percentile95(&deviation),
        count: v.len(),
    }
}
/// Plan paired source seam gaps across the primitive and local incident
/// edges only for explicitly selected source vertex IDs. All points needed
/// by the evaluator are returned; no full mesh deformation is required.
/// rest is actual source default/morph rest geometry, not a proxy.
pub fn plan_seam_metrics(
    primitive: &Primitive,
    rest: &[[f64; 3]],
    selected: &[u32],
    tolerance: f64,
) -> Result<SeamMetricPlan, SeamMetricError> {
    plan_surface_impl(primitive, rest, selected, tolerance, true)
}

/// Same source topology, local incident edge and paired-gap plan, but for
/// general surface review an actual local paired seam is optional. Existing
/// seam review retains its stricter selection prerequisite.
pub fn plan_surface_metrics(
    primitive: &Primitive,
    rest: &[[f64; 3]],
    selected: &[u32],
    tolerance: f64,
) -> Result<SeamMetricPlan, SeamMetricError> {
    plan_surface_impl(primitive, rest, selected, tolerance, false)
}

fn plan_surface_impl(
    primitive: &Primitive,
    rest: &[[f64; 3]],
    selected: &[u32],
    tolerance: f64,
    require_local_seam: bool,
) -> Result<SeamMetricPlan, SeamMetricError> {
    if primitive.triangles.len() > MAX_TRIANGLES {
        return Err(SeamMetricError::ResourceLimit);
    }
    if rest.len() != primitive.positions.len() || rest.iter().flatten().any(|v| !v.is_finite()) {
        return Err(SeamMetricError::InvalidGeometry);
    }
    let selected = selected
        .iter()
        .map(|&i| i as usize)
        .collect::<BTreeSet<_>>();
    if selected.is_empty() || selected.iter().any(|&i| i >= rest.len()) {
        return Err(SeamMetricError::InvalidSelection);
    }
    let groups = distance_groups(&primitive.positions, tolerance).map_err(|e| match e {
        crate::TopologyReviewError::ResourceLimit => SeamMetricError::ResourceLimit,
        _ => SeamMetricError::InvalidGeometry,
    })?;
    if groups.ambiguous != 0 {
        return Err(SeamMetricError::InvalidGeometry);
    }
    let mut raw = BTreeMap::<[usize; 2], (usize, [usize; 2])>::new();
    for f in &primitive.triangles {
        let mut p = [0; 3];
        for (i, &c) in f.iter().enumerate() {
            p[i] = *primitive
                .corner_to_position
                .get(c as usize)
                .ok_or(SeamMetricError::InvalidGeometry)? as usize;
            if p[i] >= rest.len() {
                return Err(SeamMetricError::InvalidGeometry);
            }
        }
        for [a, b] in [[p[0], p[1]], [p[1], p[2]], [p[2], p[0]]] {
            if a == b {
                continue;
            }
            let r = raw.entry([a.min(b), a.max(b)]).or_insert((0, [a, b]));
            r.0 += 1;
        }
    }
    let mut buckets = BTreeMap::<[u32; 2], Vec<([usize; 2], bool)>>::new();
    let mut local_edges = Vec::new();
    let mut rest_lengths = Vec::new();
    let mut short_local_edges = 0;
    let mut short_edges = Vec::new();
    let mut short_rest_lengths = Vec::new();
    for (edge, (n, [a, b])) in raw {
        if selected.contains(&a) || selected.contains(&b) {
            let length = distance(rest[a], rest[b]);
            if !length.is_finite() {
                return Err(SeamMetricError::NonfiniteSample);
            }
            if length < SEAM_EDGE_MIN_LENGTH {
                short_local_edges += 1;
                short_edges.push(edge);
                short_rest_lengths.push(length);
            } else {
                local_edges.push(edge);
                rest_lengths.push(length);
            }
        }
        if n != 1 {
            continue;
        }
        let x = groups.representatives[a];
        let y = groups.representatives[b];
        if x == y {
            continue;
        }
        let (key, ends, direction) = if x < y {
            ([x, y], [a, b], true)
        } else {
            ([y, x], [b, a], false)
        };
        buckets.entry(key).or_default().push((ends, direction));
    }
    let mut paired_edges = Vec::new();
    let mut local_paired_edges = Vec::new();
    let mut required = BTreeSet::new();
    for v in buckets.into_values() {
        if v.len() != 2 || v[0].1 == v[1].1 {
            continue;
        }
        let (a, b) = (v[0].0, v[1].0);
        if a.iter()
            .zip(b)
            .any(|(&i, j)| distance(primitive.positions[i], primitive.positions[j]) > tolerance)
        {
            continue;
        }
        let edge = PairedBoundaryEdge {
            first: a,
            second: b,
        };
        required.extend(a);
        required.extend(b);
        if a.iter().chain(&b).any(|i| selected.contains(i)) {
            local_paired_edges.push(edge);
        }
        paired_edges.push(edge);
    }
    for &edge in local_edges.iter().chain(&short_edges) {
        required.extend(edge);
    }
    if (require_local_seam && local_paired_edges.is_empty()) || local_edges.is_empty() {
        return Err(SeamMetricError::InvalidSelection);
    }
    Ok(SeamMetricPlan {
        paired_edges,
        local_paired_edges,
        local_edges,
        required_points: required.into_iter().collect(),
        short_local_edges,
        short_edges,
        short_rest_lengths,
        rest_lengths,
    })
}
fn gap_at(e: PairedBoundaryEdge, p: &BTreeMap<usize, [f64; 3]>) -> Result<f64, SeamMetricError> {
    let a = distance(
        *p.get(&e.first[0]).ok_or(SeamMetricError::InvalidGeometry)?,
        *p.get(&e.second[0])
            .ok_or(SeamMetricError::InvalidGeometry)?,
    );
    let b = distance(
        *p.get(&e.first[1]).ok_or(SeamMetricError::InvalidGeometry)?,
        *p.get(&e.second[1])
            .ok_or(SeamMetricError::InvalidGeometry)?,
    );
    if !a.is_finite() || !b.is_finite() {
        return Err(SeamMetricError::NonfiniteSample);
    }
    Ok(a.max(b))
}
/// Before/after points are actual evaluator results in the same world pose,
/// keyed by required source IDs. Percentile is nearest-rank 95th. Refusal
/// counters compare individual paired edges/endpoints, not averages alone.
pub fn compare_seam_frame(
    plan: &SeamMetricPlan,
    before: &BTreeMap<usize, [f64; 3]>,
    after: &BTreeMap<usize, [f64; 3]>,
) -> Result<SeamFrameComparison, SeamMetricError> {
    if plan.local_edges.len() != plan.rest_lengths.len()
        || plan.short_edges.len() != plan.short_rest_lengths.len()
        || plan
            .rest_lengths
            .iter()
            .any(|r| !r.is_finite() || *r < SEAM_EDGE_MIN_LENGTH)
        || plan
            .short_rest_lengths
            .iter()
            .any(|r| !r.is_finite() || *r < 0. || *r >= SEAM_EDGE_MIN_LENGTH)
    {
        return Err(SeamMetricError::InvalidGeometry);
    }
    let mut gb = Vec::new();
    let mut ga = Vec::new();
    let mut lb = Vec::new();
    let mut la = Vec::new();
    let mut worsened_gap_pairs = 0;
    let mut improved_local_gap_pairs = 0;
    for &p in &plan.paired_edges {
        let a = gap_at(p, before)?;
        let b = gap_at(p, after)?;
        gb.push(a);
        ga.push(b);
        // Compare both endpoints, not just maximum edge gap; one endpoint
        // improving must not conceal the other endpoint opening.
        let mut worsened = false;
        for i in 0..2 {
            let q = distance(before[&p.first[i]], before[&p.second[i]]);
            let r = distance(after[&p.first[i]], after[&p.second[i]]);
            if r > q + SEAM_GAP_EPSILON {
                worsened = true;
            }
        }
        if worsened {
            worsened_gap_pairs += 1;
        }
    }
    for &p in &plan.local_paired_edges {
        let a = gap_at(p, before)?;
        let b = gap_at(p, after)?;
        lb.push(a);
        la.push(b);
        if b + SEAM_GAP_EPSILON < a {
            improved_local_gap_pairs += 1;
        }
    }
    let mut rb = Vec::new();
    let mut ra = Vec::new();
    let mut worsened_stretch_edges = 0;
    let mut worsened_compression_edges = 0;
    for (&[i, j], &rest) in plan.local_edges.iter().zip(&plan.rest_lengths) {
        let a = distance(
            *before.get(&i).ok_or(SeamMetricError::InvalidGeometry)?,
            *before.get(&j).ok_or(SeamMetricError::InvalidGeometry)?,
        ) / rest;
        let b = distance(
            *after.get(&i).ok_or(SeamMetricError::InvalidGeometry)?,
            *after.get(&j).ok_or(SeamMetricError::InvalidGeometry)?,
        ) / rest;
        if !a.is_finite() || !b.is_finite() {
            return Err(SeamMetricError::NonfiniteSample);
        }
        let epsilon = SEAM_STRETCH_RELATIVE_EPSILON.max(SEAM_GAP_EPSILON / rest);
        if (b - 1.).max(0.) > (a - 1.).max(0.) + epsilon {
            worsened_stretch_edges += 1;
        }
        if (1. - b).max(0.) > (1. - a).max(0.) + epsilon {
            worsened_compression_edges += 1;
        }
        rb.push(a);
        ra.push(b);
    }
    let mut worsened_short_edges = 0;
    for (&[i, j], &rest) in plan.short_edges.iter().zip(&plan.short_rest_lengths) {
        let a = distance(
            *before.get(&i).ok_or(SeamMetricError::InvalidGeometry)?,
            *before.get(&j).ok_or(SeamMetricError::InvalidGeometry)?,
        );
        let b = distance(
            *after.get(&i).ok_or(SeamMetricError::InvalidGeometry)?,
            *after.get(&j).ok_or(SeamMetricError::InvalidGeometry)?,
        );
        if !a.is_finite() || !b.is_finite() {
            return Err(SeamMetricError::NonfiniteSample);
        }
        if (b - rest).abs() > (a - rest).abs() + SEAM_GAP_EPSILON {
            worsened_short_edges += 1;
        }
    }
    Ok(SeamFrameComparison {
        gap_before: gap(gb),
        gap_after: gap(ga),
        local_gap_before: gap(lb),
        local_gap_after: gap(la),
        local_stretch_before: stretch(rb),
        local_stretch_after: stretch(ra),
        worsened_gap_pairs,
        improved_local_gap_pairs,
        worsened_stretch_edges,
        worsened_compression_edges,
        worsened_short_edges,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_a_split_does_not_hide_new_incident_edge_stretch() {
        let plan = SeamMetricPlan {
            paired_edges: vec![PairedBoundaryEdge {
                first: [0, 1],
                second: [2, 3],
            }],
            local_paired_edges: vec![PairedBoundaryEdge {
                first: [0, 1],
                second: [2, 3],
            }],
            local_edges: vec![[2, 4]],
            required_points: vec![0, 1, 2, 3, 4],
            short_local_edges: 0,
            short_edges: vec![],
            short_rest_lengths: vec![],
            rest_lengths: vec![1.],
        };
        let before = BTreeMap::from([
            (0, [0., 0., 0.]),
            (1, [1., 0., 0.]),
            (2, [0., 1., 0.]),
            (3, [1., 0., 0.]),
            (4, [0., 2., 0.]),
        ]);
        let mut after = before.clone();
        after.insert(2, [0., 0., 0.]);
        let r = compare_seam_frame(&plan, &before, &after).unwrap();
        assert_eq!(r.gap_before.max, 1.);
        assert_eq!(r.gap_after.max, 0.);
        assert_eq!(r.improved_local_gap_pairs, 1);
        assert_eq!(r.local_stretch_before.max_ratio, 1.);
        assert_eq!(r.local_stretch_after.max_ratio, 2.);
        assert_eq!(r.worsened_stretch_edges, 1);
        after.remove(&4);
        assert!(compare_seam_frame(&plan, &before, &after).is_err());
    }
    #[test]
    fn surface_plan_supports_ordinary_geometry_without_a_paired_seam() {
        let p=Primitive{
            positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],
            corner_to_position:vec![0,1,2],
            triangles:vec![[0,1,2]],
            corner_normals:None,corner_tangents:None,color_sets:vec![],uv_sets:vec![],morph_targets:vec![],material:None,
        };
        assert_eq!(plan_seam_metrics(&p,&p.positions,&[0],1e-6).unwrap_err(),SeamMetricError::InvalidSelection);
        let plan=plan_surface_metrics(&p,&p.positions,&[0],1e-6).unwrap();
        assert_eq!(plan.local_edges,vec![[0,1],[0,2]]);
        assert!(plan.paired_edges.is_empty());
        let points=p.positions.iter().copied().enumerate().collect::<BTreeMap<_,_>>();
        let r=compare_seam_frame(&plan,&points,&points).unwrap();
        assert_eq!(r.worsened_gap_pairs,0);
        assert_eq!(r.worsened_stretch_edges,0);
    }

}
