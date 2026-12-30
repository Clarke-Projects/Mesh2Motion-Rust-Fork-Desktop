//! Normalized-linear skin seam review and explicit private weight preview.
//! No automatic weld or source mutation. Even uniquely paired opposite-winding
//! boundary edges may be intentionally separate; owner review is required.
use crate::mesh_topology_review::{distance, distance_groups, TopologyReviewError};
use crate::{Influence, Primitive, PrimitiveInfluences, SkinDeformation};
use std::collections::BTreeMap;
const MAX_POSITIONS: usize = 200_000;
const MAX_TRIANGLES: usize = 200_000;
const MAX_ROW: usize = 4096;
const MAX_INFLUENCES: usize = 1_000_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamReviewError {
    ResourceLimit,
    InvalidGeometry,
    InvalidInfluence,
    InvalidTolerance,
    InvalidSelection,
    InfluenceLimit,
    UnsupportedDeformation,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SeamGroup {
    /// Source control-point IDs, sorted.
    pub positions: Vec<u32>,
    pub max_weight_delta: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SeamReview {
    pub boundary_edges: usize,
    pub paired_edges: usize,
    pub ambiguous_edge_groups: usize,
    pub ambiguous_distance_groups: usize,
    pub mismatched_pairs: usize,
    pub groups: Vec<SeamGroup>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeamChoice {
    /// Exact reviewed candidate membership, not a mutable row number.
    pub positions: Vec<u32>,
    /// Explicit source row authority; no inferred attachment or pruning.
    pub copy_from: u32,
}
type Edge = (u32, u32);
#[derive(Clone, Copy)]
struct DirectedEdge {
    endpoints: Edge,
    forward: bool,
}
fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}
fn union(parent: &mut [usize], a: usize, b: usize) {
    let a = find(parent, a);
    let b = find(parent, b);
    if a != b {
        parent[a.max(b)] = a.min(b);
    }
}
fn weights(row: &[Influence]) -> Result<BTreeMap<u32, f64>, SeamReviewError> {
    if row.len() > MAX_ROW {
        return Err(SeamReviewError::ResourceLimit);
    }
    let mut out = BTreeMap::new();
    let mut total = 0.;
    for i in row {
        if !i.weight.is_finite() || i.weight < 0. {
            return Err(SeamReviewError::InvalidInfluence);
        }
        if i.weight != 0. {
            *out.entry(i.joint_slot).or_insert(0.) += i.weight;
            total += i.weight;
        }
    }
    if !total.is_finite() {
        return Err(SeamReviewError::InvalidInfluence);
    }
    if total > 0. {
        out.values_mut().for_each(|w| *w /= total);
    }
    Ok(out)
}
fn delta(a: &BTreeMap<u32, f64>, b: &BTreeMap<u32, f64>) -> f64 {
    a.iter()
        .map(|(j, w)| (w - b.get(j).copied().unwrap_or(0.)).abs())
        .sum::<f64>()
        + b.iter()
            .filter(|(j, _)| !a.contains_key(*j))
            .map(|(_, w)| w)
            .sum::<f64>()
}
/// Single normalized-linear primitive. Grid is in geometry-space units.
/// Radius-confirmed neighbor buckets, all-pairs close groups and unique
/// opposite-winding endpoints admit candidates only. Never weld by position.
pub fn review_linear_skin_seams(
    primitive: &Primitive,
    source: &PrimitiveInfluences,
    deformation: &SkinDeformation,
    grid: f64,
    weight_epsilon: f64,
) -> Result<SeamReview, SeamReviewError> {
    if !matches!(deformation, SkinDeformation::LinearNormalized) {
        return Err(SeamReviewError::UnsupportedDeformation);
    }
    if !grid.is_finite()
        || !(1e-12..=1e-2).contains(&grid)
        || !weight_epsilon.is_finite()
        || !(0.0..=1.0).contains(&weight_epsilon)
    {
        return Err(SeamReviewError::InvalidTolerance);
    }
    if primitive.positions.len() > MAX_POSITIONS || primitive.triangles.len() > MAX_TRIANGLES {
        return Err(SeamReviewError::ResourceLimit);
    }
    if source.rows.len() != primitive.positions.len() {
        return Err(SeamReviewError::InvalidInfluence);
    }
    let total = source
        .rows
        .iter()
        .try_fold(0usize, |n, row| n.checked_add(row.len()));
    if total.is_none_or(|n| n > MAX_INFLUENCES) {
        return Err(SeamReviewError::ResourceLimit);
    }
    let distance_review = distance_groups(&primitive.positions, grid).map_err(|e| match e {
        TopologyReviewError::ResourceLimit => SeamReviewError::ResourceLimit,
        TopologyReviewError::InvalidGeometry => SeamReviewError::InvalidGeometry,
        TopologyReviewError::InvalidTolerance => SeamReviewError::InvalidTolerance,
    })?;
    let ambiguous_distance_groups = distance_review.ambiguous;
    let representatives = distance_review.representatives;
    let weights = source
        .rows
        .iter()
        .map(|r| weights(r))
        .collect::<Result<Vec<_>, _>>()?;
    let mut raw = BTreeMap::<Edge, (usize, Edge)>::new();
    for tri in &primitive.triangles {
        let mut p = [0; 3];
        for (i, &corner) in tri.iter().enumerate() {
            p[i] = *primitive
                .corner_to_position
                .get(corner as usize)
                .filter(|&&id| (id as usize) < representatives.len())
                .ok_or(SeamReviewError::InvalidGeometry)?;
        }
        for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
            if a == b {
                continue;
            }
            let item = raw.entry((a.min(b), a.max(b))).or_insert((0, (a, b)));
            item.0 += 1;
        }
    }
    let mut matched = BTreeMap::<Edge, Vec<DirectedEdge>>::new();
    let mut boundary_edges = 0;
    for (_, (count, (a, b))) in raw {
        if count != 1 {
            continue;
        }
        boundary_edges += 1;
        let x = representatives[a as usize];
        let y = representatives[b as usize];
        if x == y {
            continue;
        }
        let (key, endpoints, forward) = if x < y {
            ((x, y), (a, b), true)
        } else {
            ((y, x), (b, a), false)
        };
        matched
            .entry(key)
            .or_default()
            .push(DirectedEdge { endpoints, forward });
    }
    let mut review = SeamReview {
        boundary_edges,
        paired_edges: 0,
        ambiguous_edge_groups: 0,
        ambiguous_distance_groups,
        mismatched_pairs: 0,
        groups: Vec::new(),
    };
    let mut parent = (0..representatives.len()).collect::<Vec<_>>();
    let mut participating = vec![false; representatives.len()];
    let mut inconsistent = vec![false; representatives.len()];
    for edges in matched.values() {
        if edges.len() != 2 || edges[0].forward == edges[1].forward {
            if edges.len() > 1 {
                review.ambiguous_edge_groups += 1;
            }
            continue;
        }
        let a = edges[0].endpoints;
        let b = edges[1].endpoints;
        let endpoints = [(a.0 as usize, b.0 as usize), (a.1 as usize, b.1 as usize)];
        if endpoints
            .iter()
            .any(|&(i, j)| distance(primitive.positions[i], primitive.positions[j]) > grid)
        {
            continue;
        }
        review.paired_edges += 1;
        let mut mismatched = false;
        for (i, j) in endpoints {
            participating[i] = true;
            participating[j] = true;
            union(&mut parent, i, j);
            if delta(&weights[i], &weights[j]) > weight_epsilon {
                inconsistent[i] = true;
                inconsistent[j] = true;
                mismatched = true;
            }
        }
        if mismatched {
            review.mismatched_pairs += 1;
        }
    }
    let mut groups = BTreeMap::<usize, Vec<u32>>::new();
    for (i, &seen) in participating.iter().enumerate() {
        if seen {
            groups
                .entry(find(&mut parent, i))
                .or_default()
                .push(i as u32);
        }
    }
    for positions in groups.into_values() {
        if positions.len() < 2 || !positions.iter().any(|&i| inconsistent[i as usize]) {
            continue;
        }
        if positions.len() > 64 {
            return Err(SeamReviewError::ResourceLimit);
        }
        let mut maximum = 0_f64;
        for (i, &a) in positions.iter().enumerate() {
            for &b in &positions[i + 1..] {
                maximum = maximum.max(delta(&weights[a as usize], &weights[b as usize]));
            }
        }
        review.groups.push(SeamGroup {
            positions,
            max_weight_delta: maximum,
        });
    }
    // Root ID is the minimum member, so groups are in lexicographic order.
    Ok(review)
}
/// Return a private weight-table preview for explicit, current, reviewed group
/// choices. Copy source authority rows in full; refuse lane overflow rather
/// than silently pruning. Geometry, indexing, normals, textures and UVs are
/// untouched. No owner-source write or automatic acceptance.
pub fn preview_linear_skin_seams(
    primitive: &Primitive,
    source: &PrimitiveInfluences,
    deformation: &SkinDeformation,
    grid: f64,
    weight_epsilon: f64,
    choices: &[SeamChoice],
    max_lanes: usize,
) -> Result<PrimitiveInfluences, SeamReviewError> {
    if max_lanes == 0 || max_lanes > MAX_ROW {
        return Err(SeamReviewError::InfluenceLimit);
    }
    let actual = review_linear_skin_seams(primitive, source, deformation, grid, weight_epsilon)?;
    if choices.len() > actual.groups.len() {
        return Err(SeamReviewError::InvalidSelection);
    }
    // Preflight entire chosen authority expansion against resource budget
    // before copying any rows. No transient unbounded clone multiplication.
    let mut total = source
        .rows
        .iter()
        .try_fold(0usize, |n, r| n.checked_add(r.len()))
        .ok_or(SeamReviewError::ResourceLimit)?;
    let mut selected = vec![false; actual.groups.len()];
    for choice in choices {
        let i = actual
            .groups
            .binary_search_by(|g| g.positions.cmp(&choice.positions))
            .map_err(|_| SeamReviewError::InvalidSelection)?;
        if selected[i] || !choice.positions.contains(&choice.copy_from) {
            return Err(SeamReviewError::InvalidSelection);
        }
        selected[i] = true;
        let authority = &source.rows[choice.copy_from as usize];
        if authority.len() > max_lanes {
            return Err(SeamReviewError::InfluenceLimit);
        }
        for &id in &choice.positions {
            total = total
                .checked_sub(source.rows[id as usize].len())
                .and_then(|n| n.checked_add(authority.len()))
                .ok_or(SeamReviewError::ResourceLimit)?;
        }
    }
    if total > MAX_INFLUENCES {
        return Err(SeamReviewError::ResourceLimit);
    }
    let mut preview = source.clone();
    for choice in choices {
        let authority = &source.rows[choice.copy_from as usize];
        for &id in &choice.positions {
            preview.rows[id as usize].clone_from(authority);
        }
    }
    Ok(preview)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::PrimitiveId;
    fn fixture() -> (Primitive, PrimitiveInfluences) {
        let primitive = Primitive {
            positions: vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [0., 1., 0.],
                [1., 0., 0.],
                [0., 0., 0.],
                [0., -1., 0.],
            ],
            corner_to_position: (0..6).collect(),
            triangles: vec![[0, 1, 2], [3, 4, 5]],
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        };
        let row = |joint_slot| {
            vec![Influence {
                joint_slot,
                weight: 1.,
            }]
        };
        let source = PrimitiveInfluences {
            primitive: PrimitiveId::new(0),
            rows: vec![row(0), row(0), row(0), row(1), row(1), row(1)],
        };
        (primitive, source)
    }
    #[test]
    fn exact_boundary_review_and_only_explicit_private_authority() {
        let (p, s) = fixture();
        let r = review_linear_skin_seams(&p, &s, &SkinDeformation::LinearNormalized, 1e-6, 1e-5)
            .unwrap();
        assert_eq!(
            (r.boundary_edges, r.paired_edges, r.mismatched_pairs),
            (6, 1, 1)
        );
        assert_eq!(
            r.groups
                .iter()
                .map(|g| g.positions.clone())
                .collect::<Vec<_>>(),
            vec![vec![0, 4], vec![1, 3]]
        );
        assert_eq!(r.groups[0].max_weight_delta, 2.);
        let choice = SeamChoice {
            positions: vec![0, 4],
            copy_from: 0,
        };
        let preview = preview_linear_skin_seams(
            &p,
            &s,
            &SkinDeformation::LinearNormalized,
            1e-6,
            1e-5,
            std::slice::from_ref(&choice),
            4,
        )
        .unwrap();
        assert_eq!(preview.rows[4][0].joint_slot, 0);
        assert_eq!(s.rows[4][0].joint_slot, 1);
        assert_eq!(preview.rows[3][0].joint_slot, 1);
        assert_eq!(p.triangles, vec![[0, 1, 2], [3, 4, 5]]);
        assert_eq!(
            review_linear_skin_seams(&p, &preview, &SkinDeformation::LinearNormalized, 1e-6, 1e-5)
                .unwrap()
                .groups
                .len(),
            1
        );
        assert!(preview_linear_skin_seams(
            &p,
            &s,
            &SkinDeformation::LinearNormalized,
            1e-6,
            1e-5,
            &[choice.clone(), choice],
            4
        )
        .is_err());
    }
    #[test]
    fn same_winding_and_ambiguous_edges_do_not_propose_repairs() {
        let (mut p, s) = fixture();
        p.triangles[1] = [4, 3, 5];
        let r = review_linear_skin_seams(&p, &s, &SkinDeformation::LinearNormalized, 1e-6, 1e-5)
            .unwrap();
        assert_eq!(r.paired_edges, 0);
        assert_eq!(r.ambiguous_edge_groups, 1);
        assert!(r.groups.is_empty());
    }
    #[test]
    fn normalized_equivalent_rows_and_lane_refusal() {
        let (p, mut s) = fixture();
        assert_eq!(
            review_linear_skin_seams(&p, &s, &SkinDeformation::LinearTotalOne, 1e-6, 1e-5)
                .unwrap_err(),
            SeamReviewError::UnsupportedDeformation
        );
        s.rows[4] = vec![Influence {
            joint_slot: 0,
            weight: 0.5,
        }];
        assert_eq!(
            review_linear_skin_seams(&p, &s, &SkinDeformation::LinearNormalized, 1e-6, 1e-5)
                .unwrap()
                .groups
                .len(),
            1
        );
        s.rows[3] = vec![
            Influence {
                joint_slot: 1,
                weight: 0.5,
            },
            Influence {
                joint_slot: 2,
                weight: 0.5,
            },
        ];
        let choice = SeamChoice {
            positions: vec![1, 3],
            copy_from: 3,
        };
        assert_eq!(
            preview_linear_skin_seams(
                &p,
                &s,
                &SkinDeformation::LinearNormalized,
                1e-6,
                1e-5,
                &[choice],
                1
            )
            .unwrap_err(),
            SeamReviewError::InfluenceLimit
        );
    }
}
