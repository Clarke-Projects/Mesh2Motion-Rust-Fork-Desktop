//! Pure proposal for an explicitly reviewed component and ordered branch
//! chain. No component discovery, palette extension, geometry welding,
//! scene mutation or claim of improved deformation under animation.
use crate::SkinVertex;
use std::collections::{BTreeMap, BTreeSet};

type Point = [f64; 3];
const MAX_ROWS: usize = 200_000;
const MAX_CHAIN_NODES: usize = 256;
const MAX_EQUIVALENCE_MEMBERS: usize = 64;
const MAX_WORK: usize = 8_000_000;
// Match the existing AutoSkin validation tolerance without modifying source.
const SOURCE_SUM_TOL: f64 = 1e-4;

#[derive(Clone, Copy, Debug)]
pub struct ChainJoint {
    /// Existing, verified palette slot, not a scene node ID.
    pub slot: u32,
    /// Rest-space position in the same coordinate system as positions.
    pub position: Point,
}

#[derive(Clone, Copy, Debug)]
pub struct BaseAttachment {
    /// Explicit non-chain body/attachment palette slot.
    pub slot: u32,
    /// Along-chain arclength over which body weight falls from 1 to 0.
    /// Must lie in (0, total chain length].
    pub fade_distance: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ProjectionPolicy {
    /// Refuse coincident/too-short chain segments and duplicate rest points.
    pub min_segment_length: f64,
    /// Maximum distance from a selected vertex to its clamped projection.
    pub max_projection_distance: f64,
    /// Treat distances this close as tied, rather than picking by array order.
    pub distance_tie_tolerance: f64,
    /// Only a shared endpoint of adjacent segments within this arc tolerance
    /// is an admissible tie. Also bounds arc differences in reviewed seams.
    /// Must be strictly less than half min_segment_length.
    pub arclength_tolerance: f64,
    /// All pairwise distances within a supplied equivalent group must be
    /// within this explicit tolerance; no transitive distance welding.
    pub equivalence_tolerance: f64,
}

#[derive(Debug)]
pub struct BranchWeightInput<'a> {
    /// Unchanged original vertex rows; not welded or reindexed.
    pub positions: &'a [Point],
    pub source: &'a [SkinVertex],
    /// Explicit complete reviewed membership of the one component to edit.
    /// No implicit expansion, even for coincident coordinates.
    pub reviewed_rows: &'a [u32],
    /// Optional topology-confirmed vertex equivalence groups. Groups must
    /// be disjoint; any group touching reviewed_rows must be wholly included.
    /// Caller is responsible for completeness of seam evidence.
    pub equivalent_groups: &'a [Vec<u32>],
    /// Ordered, verified chain from attachment/base toward its tip.
    pub chain: &'a [ChainJoint],
    pub joint_count: usize,
    pub base_attachment: Option<BaseAttachment>,
    pub policy: ProjectionPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchWeightError {
    ResourceLimit,
    InvalidShape,
    EmptySelection,
    InvalidPolicy,
    InvalidPalette,
    DuplicatePaletteSlot { slot: u32 },
    InvalidAttachment,
    InvalidSourceRow { row: u32 },
    InvalidPosition { row: u32 },
    RowOutOfRange { row: u32 },
    DuplicateSelectedRow { row: u32 },
    InvalidEquivalenceGroup { group: usize },
    SplitEquivalenceGroup { group: usize },
    InconsistentEquivalenceProjection { group: usize },
    InvalidRestPoint { joint: usize },
    CoincidentRestPoints { first: usize, second: usize },
    DegenerateSegment { segment: usize },
    NonfiniteProjection { row: u32 },
    AmbiguousProjection { row: u32 },
    OutsideProjectionBound { row: u32 },
}

#[derive(Clone, Copy)]
struct Segment {
    base: Point,
    unit: Point,
    length: f64,
    start: f64,
}

#[derive(Clone, Copy)]
struct Projection {
    arc: f64,
    distance: f64,
    segment: usize,
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn finite(v: Point) -> bool {
    v.iter().all(|n| n.is_finite())
}

fn length(v: Point) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}

fn point_distance(a: Point, b: Point) -> f64 {
    length(sub(a, b))
}

fn project(point: Point, segment: Segment, index: usize) -> Option<Projection> {
    let relative = sub(point, segment.base);
    if !finite(relative) {
        return None;
    }
    let along: f64 = relative.iter().zip(segment.unit).map(|(a, b)| a * b).sum();
    if !along.is_finite() {
        return None;
    }
    let offset = along.clamp(0., segment.length);
    // Compare in local coordinates; no addition of a potentially large origin.
    let distance = length(std::array::from_fn(|i| {
        relative[i] - offset * segment.unit[i]
    }));
    let arc = segment.start + offset;
    (distance.is_finite() && arc.is_finite()).then_some(Projection {
        arc,
        distance,
        segment: index,
    })
}

fn project_row(
    point: Point,
    segments: &[Segment],
    policy: ProjectionPolicy,
    row: u32,
) -> Result<f64, BranchWeightError> {
    let mut best: Option<Projection> = None;
    for (index, &segment) in segments.iter().enumerate() {
        let p =
            project(point, segment, index).ok_or(BranchWeightError::NonfiniteProjection { row })?;
        if best.is_none_or(|b| p.distance < b.distance) {
            best = Some(p);
        }
    }
    // A validated chain has at least one segment.
    let best = best.ok_or(BranchWeightError::InvalidShape)?;
    if best.distance > policy.max_projection_distance {
        return Err(BranchWeightError::OutsideProjectionBound { row });
    }
    let mut arc = best.arc;
    for (index, &segment) in segments.iter().enumerate() {
        if index == best.segment {
            continue;
        }
        let p =
            project(point, segment, index).ok_or(BranchWeightError::NonfiniteProjection { row })?;
        if (p.distance - best.distance).abs() > policy.distance_tie_tolerance {
            continue;
        }
        // No arbitrary earlier/later branch choice. Adjacent segments may
        // tie only at their shared chain endpoint, which has one palette slot.
        if index.abs_diff(best.segment) != 1 {
            return Err(BranchWeightError::AmbiguousProjection { row });
        }
        let boundary = segments[index.max(best.segment)].start;
        if (p.arc - boundary).abs() > policy.arclength_tolerance
            || (best.arc - boundary).abs() > policy.arclength_tolerance
        {
            return Err(BranchWeightError::AmbiguousProjection { row });
        }
        arc = boundary;
    }
    Ok(arc)
}

fn row_for_arc(
    arc: f64,
    chain: &[ChainJoint],
    knots: &[f64],
    attachment: Option<BaseAttachment>,
) -> SkinVertex {
    // All lengths are strictly positive. Select the interval enclosing arc,
    // including the last interval for the exact tip.
    let i = knots
        .partition_point(|v| *v <= arc)
        .saturating_sub(1)
        .min(chain.len() - 2);
    let t = ((arc - knots[i]) / (knots[i + 1] - knots[i])).clamp(0., 1.);
    let branch = attachment.map_or(1., |a| (arc / a.fade_distance).clamp(0., 1.));
    let mut pairs = [
        (chain[i].slot, branch * (1. - t)),
        (chain[i + 1].slot, branch * t),
        (attachment.map_or(0, |a| a.slot), 1. - branch),
    ];
    // Deterministic ascending palette order, no duplicate positive support.
    pairs.sort_by_key(|(slot, _)| *slot);
    let mut out = SkinVertex {
        joints: [0; 4],
        weights: [0.; 4],
    };
    for (index, (slot, weight)) in pairs.into_iter().filter(|(_, w)| *w > 0.).enumerate() {
        out.joints[index] = slot;
        out.weights[index] = weight;
    }
    out
}

/// Return only the explicitly reviewed row replacements, sorted by original
/// vertex index. Error means no edits; source and geometry cannot be mutated.
/// This interpolation supports at most three positive joint slots (two
/// neighboring chain joints and optional base attachment). It never drops
/// or rewrites an existing held-out row. Input validation checks source
/// normalization and palette indices rather than silently normalizing them.
///
/// Geometry must be independently reviewed (component identity, chain
/// order, coordinate space, seam evidence); this function does not infer
/// anatomy or prove independent branch motion. Consumers must restrict use
/// to ordinary normalized LBS with supported four-slot input and separately
/// verify bind palette/evidence and animation/held-out deformation.
pub fn propose_branch_weights(
    input: &BranchWeightInput<'_>,
) -> Result<Vec<(u32, SkinVertex)>, BranchWeightError> {
    let n = input.positions.len();
    let m = input.chain.len();
    if n > MAX_ROWS
        || m > MAX_CHAIN_NODES
        || input.reviewed_rows.len() > MAX_ROWS
        || input.equivalent_groups.len() > MAX_ROWS
    {
        return Err(BranchWeightError::ResourceLimit);
    }
    if n != input.source.len() || m < 2 {
        return Err(BranchWeightError::InvalidShape);
    }
    if input.reviewed_rows.is_empty() {
        return Err(BranchWeightError::EmptySelection);
    }
    let p = input.policy;
    if ![
        p.min_segment_length,
        p.max_projection_distance,
        p.distance_tie_tolerance,
        p.arclength_tolerance,
        p.equivalence_tolerance,
    ]
    .iter()
    .all(|v| v.is_finite() && *v >= 0.)
        || p.min_segment_length <= 0.
        || p.arclength_tolerance >= p.min_segment_length / 2.
    {
        return Err(BranchWeightError::InvalidPolicy);
    }
    if !(1..=65536).contains(&input.joint_count) {
        return Err(BranchWeightError::InvalidPalette);
    }
    let valid_slot = |slot: u32| (slot as usize) < input.joint_count;
    let mut palette = BTreeSet::new();
    for (joint, entry) in input.chain.iter().enumerate() {
        if !valid_slot(entry.slot) {
            return Err(BranchWeightError::InvalidPalette);
        }
        if !palette.insert(entry.slot) {
            return Err(BranchWeightError::DuplicatePaletteSlot { slot: entry.slot });
        }
        if !finite(entry.position) {
            return Err(BranchWeightError::InvalidRestPoint { joint });
        }
    }
    // Check repeated rest positions anywhere in the chain, not just
    // adjacent zero-length segments.
    for j in 1..m {
        for i in 0..j {
            let d = point_distance(input.chain[i].position, input.chain[j].position);
            if !d.is_finite() {
                return Err(BranchWeightError::InvalidRestPoint { joint: j });
            }
            if d <= p.min_segment_length {
                return Err(if j == i + 1 {
                    BranchWeightError::DegenerateSegment { segment: i }
                } else {
                    BranchWeightError::CoincidentRestPoints {
                        first: i,
                        second: j,
                    }
                });
            }
        }
    }
    let mut knots = vec![0.];
    let mut segments = Vec::with_capacity(m - 1);
    for (i, pair) in input.chain.windows(2).enumerate() {
        let delta = sub(pair[1].position, pair[0].position);
        let len = length(delta);
        let start = knots[i];
        let end = start + len;
        if !end.is_finite() || end <= start || !len.is_finite() || len <= p.min_segment_length {
            return Err(BranchWeightError::DegenerateSegment { segment: i });
        }
        let unit = delta.map(|v| v / len);
        if !finite(unit) {
            return Err(BranchWeightError::DegenerateSegment { segment: i });
        }
        segments.push(Segment {
            base: pair[0].position,
            unit,
            length: len,
            start,
        });
        knots.push(end);
    }
    if let Some(a) = input.base_attachment {
        if !valid_slot(a.slot)
            || palette.contains(&a.slot)
            || !a.fade_distance.is_finite()
            || a.fade_distance <= 0.
            || a.fade_distance > knots[m - 1]
        {
            return Err(BranchWeightError::InvalidAttachment);
        }
    }

    // Explicit membership validation before any projection.
    let mut selected = BTreeSet::new();
    for &row in input.reviewed_rows {
        if row as usize >= n {
            return Err(BranchWeightError::RowOutOfRange { row });
        }
        if !selected.insert(row) {
            return Err(BranchWeightError::DuplicateSelectedRow { row });
        }
        if !finite(input.positions[row as usize]) {
            return Err(BranchWeightError::InvalidPosition { row });
        }
    }
    // Validate without touching authored source arrays. Refuse rather than
    // altering old invalid/unnormalized influences.
    for (i, row) in input.source.iter().enumerate() {
        if row.joints.iter().any(|&slot| !valid_slot(slot))
            || row
                .weights
                .iter()
                .any(|&w| !w.is_finite() || !(0. ..=1.).contains(&w))
            || (row.weights.iter().sum::<f64>() - 1.).abs() > SOURCE_SUM_TOL
        {
            return Err(BranchWeightError::InvalidSourceRow { row: i as u32 });
        }
    }

    // Two passes per selected row, plus all-pairs rest and equivalent-group
    // validation. Bound work before the geometry passes.
    let mut work = selected.len() * (m - 1) * 2 + m * (m - 1) / 2;
    let mut grouped = BTreeSet::new();
    for (group, members) in input.equivalent_groups.iter().enumerate() {
        if members.len() > MAX_EQUIVALENCE_MEMBERS {
            return Err(BranchWeightError::ResourceLimit);
        }
        if members.len() < 2 {
            return Err(BranchWeightError::InvalidEquivalenceGroup { group });
        }
        work += members.len() * (members.len() - 1) / 2;
        if work > MAX_WORK {
            return Err(BranchWeightError::ResourceLimit);
        }
        let mut in_selection = 0;
        for &row in members {
            if row as usize >= n {
                return Err(BranchWeightError::RowOutOfRange { row });
            }
            if !grouped.insert(row) || !finite(input.positions[row as usize]) {
                return Err(BranchWeightError::InvalidEquivalenceGroup { group });
            }
            in_selection += usize::from(selected.contains(&row));
        }
        if in_selection != 0 && in_selection != members.len() {
            return Err(BranchWeightError::SplitEquivalenceGroup { group });
        }
        for j in 1..members.len() {
            for i in 0..j {
                let d = point_distance(
                    input.positions[members[i] as usize],
                    input.positions[members[j] as usize],
                );
                if !d.is_finite() || d > p.equivalence_tolerance {
                    return Err(BranchWeightError::InvalidEquivalenceGroup { group });
                }
            }
        }
    }
    if work > MAX_WORK {
        return Err(BranchWeightError::ResourceLimit);
    }

    let mut arcs = BTreeMap::new();
    for &row in &selected {
        arcs.insert(
            row,
            project_row(input.positions[row as usize], &segments, p, row)?,
        );
    }
    // Only caller-supplied equivalent groups are tied. Use the smallest
    // original row as deterministic representative, after proving every
    // selected group member's own projection is within the arc tolerance.
    for (group, members) in input.equivalent_groups.iter().enumerate() {
        let Some(&representative) = members.iter().min() else {
            return Err(BranchWeightError::InvalidEquivalenceGroup { group });
        };
        let Some(&arc) = arcs.get(&representative) else {
            continue;
        };
        let (mut min, mut max) = (arc, arc);
        for row in members {
            let a = *arcs
                .get(row)
                .ok_or(BranchWeightError::SplitEquivalenceGroup { group })?;
            min = min.min(a);
            max = max.max(a);
        }
        if max - min > p.arclength_tolerance {
            return Err(BranchWeightError::InconsistentEquivalenceProjection { group });
        }
        for &row in members {
            arcs.insert(row, arc);
        }
    }
    Ok(arcs
        .into_iter()
        .map(|(row, arc)| {
            (
                row,
                row_for_arc(arc, input.chain, &knots, input.base_attachment),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    const BODY: u32 = 0;
    const ROW: SkinVertex = SkinVertex {
        joints: [BODY; 4],
        weights: [1., 0., 0., 0.],
    };
    const CHAIN: [ChainJoint; 3] = [
        ChainJoint {
            slot: 2,
            position: [0., 0., 0.],
        },
        ChainJoint {
            slot: 4,
            position: [2., 0., 0.],
        },
        ChainJoint {
            slot: 1,
            position: [4., 0., 0.],
        },
    ];
    const POLICY: ProjectionPolicy = ProjectionPolicy {
        min_segment_length: 0.01,
        max_projection_distance: 2.,
        distance_tie_tolerance: 1e-9,
        arclength_tolerance: 1e-8,
        equivalence_tolerance: 1e-7,
    };

    fn input<'a>(
        positions: &'a [Point],
        source: &'a [SkinVertex],
        reviewed_rows: &'a [u32],
    ) -> BranchWeightInput<'a> {
        BranchWeightInput {
            positions,
            source,
            reviewed_rows,
            equivalent_groups: &[],
            chain: &CHAIN,
            joint_count: 5,
            policy: POLICY,
            base_attachment: None,
        }
    }
    fn weight(row: SkinVertex, slot: u32) -> f64 {
        row.joints
            .iter()
            .zip(row.weights)
            .filter(|(s, _)| **s == slot)
            .map(|(_, w)| w)
            .sum()
    }
    fn normalized(row: SkinVertex) {
        assert!((row.weights.iter().sum::<f64>() - 1.).abs() <= 1e-12);
        assert!(row.weights.iter().all(|&w| (0. ..=1.).contains(&w)));
    }

    #[test]
    fn only_reviewed_rows_change_and_endpoint_ties_are_shared_knots() {
        let pos = [
            [3., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [2., 1., 0.],
            [4., 1., 0.],
        ];
        let source = [ROW; 5];
        let result = propose_branch_weights(&input(&pos, &source, &[4, 2, 1, 3])).unwrap();
        let indices: Vec<_> = result.iter().map(|(r, _)| *r).collect();
        assert_eq!(indices, [1, 2, 3, 4]);
        assert_eq!(weight(result[0].1, 2), 1.);
        assert_eq!(weight(result[1].1, 2), 0.5);
        assert_eq!(weight(result[1].1, 4), 0.5);
        assert_eq!(weight(result[2].1, 4), 1.);
        assert_eq!(weight(result[3].1, 1), 1.);
        for (_, row) in result {
            normalized(row);
        }
        assert_eq!(source, [ROW; 5]);
    }

    #[test]
    fn base_attachment_is_explicit_and_fades_by_arc() {
        let positions = [[0., 0., 0.], [1., 0., 0.], [2., 0., 0.], [3., 0., 0.]];
        let source = [ROW; 4];
        let mut request = input(&positions, &source, &[0, 1, 2, 3]);
        request.base_attachment = Some(BaseAttachment {
            slot: BODY,
            fade_distance: 2.,
        });
        let result = propose_branch_weights(&request).unwrap();
        assert_eq!(weight(result[0].1, BODY), 1.);
        assert_eq!(weight(result[1].1, BODY), 0.5);
        assert_eq!(weight(result[1].1, 2), 0.25);
        assert_eq!(weight(result[1].1, 4), 0.25);
        assert_eq!(weight(result[2].1, BODY), 0.);
        assert_eq!(weight(result[3].1, 1), 0.5);
        for (_, row) in result {
            normalized(row);
        }
    }

    #[test]
    fn supplied_seams_tie_selected_rows_but_do_not_expand_membership() {
        let positions = [
            [1., 0., 0.],
            [1. + 1e-9, 0., 0.],
            [1., 0., 0.],
            [3., 0., 0.],
            [3., 0., 0.],
        ];
        let source = [ROW; 5];
        let groups = [vec![1, 0], vec![4, 3]];
        let mut request = input(&positions, &source, &[1, 0]);
        request.equivalent_groups = &groups;
        let result = propose_branch_weights(&request).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].1, result[1].1);
        assert_eq!(result[0].0, 0);
        assert_eq!(result[1].0, 1);
        request.reviewed_rows = &[0];
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::SplitEquivalenceGroup { group: 0 })
        );
    }

    #[test]
    fn refuses_ambiguous_equidistant_folded_branch_instead_of_guessing() {
        let chain = [
            ChainJoint {
                slot: 1,
                position: [0., 0., 0.],
            },
            ChainJoint {
                slot: 2,
                position: [4., 0., 0.],
            },
            ChainJoint {
                slot: 3,
                position: [4., 2., 0.],
            },
            ChainJoint {
                slot: 4,
                position: [0., 2., 0.],
            },
        ];
        let positions = [[1., 1., 0.]];
        let source = [ROW];
        let mut request = input(&positions, &source, &[0]);
        request.chain = &chain;
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::AmbiguousProjection { row: 0 })
        );
    }

    #[test]
    fn refuses_bad_rows_chain_palette_and_projection_bounds() {
        let positions = [[0., 0., 0.], [1., 3., 0.]];
        let mut source = [ROW; 2];
        let mut request = input(&positions, &source, &[0, 0]);
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::DuplicateSelectedRow { row: 0 })
        );
        request.reviewed_rows = &[0, 1];
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::OutsideProjectionBound { row: 1 })
        );
        request.reviewed_rows = &[0];
        let chain = [
            CHAIN[0],
            ChainJoint {
                slot: CHAIN[0].slot,
                ..CHAIN[1]
            },
        ];
        request.chain = &chain;
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::DuplicatePaletteSlot { slot: 2 })
        );
        let chain = [
            CHAIN[0],
            ChainJoint {
                position: CHAIN[0].position,
                ..CHAIN[1]
            },
        ];
        request.chain = &chain;
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::DegenerateSegment { segment: 0 })
        );
        request.chain = &CHAIN;
        request.base_attachment = Some(BaseAttachment {
            slot: 4,
            fade_distance: 1.,
        });
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::InvalidAttachment)
        );
        source[1].weights = [0.5, 0., 0., 0.];
        assert_eq!(
            propose_branch_weights(&input(&positions, &source, &[0])),
            Err(BranchWeightError::InvalidSourceRow { row: 1 })
        );
    }

    #[test]
    fn rejects_equivalence_group_whose_projections_disagree() {
        let positions = [[1., 0., 0.], [1. + 5e-8, 0., 0.]];
        let source = [ROW; 2];
        let groups = [vec![0, 1]];
        let mut request = input(&positions, &source, &[0, 1]);
        request.equivalent_groups = &groups;
        assert_eq!(
            propose_branch_weights(&request),
            Err(BranchWeightError::InconsistentEquivalenceProjection { group: 0 })
        );
    }
}
