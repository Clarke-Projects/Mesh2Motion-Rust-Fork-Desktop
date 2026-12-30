//! Read-only chain refinement suggestions from bind-space geometry and weighted
//! selected-surface support. No names, model classes, skeleton cardinality,
//! animation edits, weight redistribution or implicit rig mutation.
//!
//! The caller supplies an explicit parent-child path and verifies that the
//! support region is a connected, intended surface (e.g. selected flipper).
//! Use triangle-area/3 per incident vertex for area, and the sum of confirmed
//! chain influence weights for membership. Never use raw vertex count as mass.
use crate::adaptive_chain::Joint;
const MAX_GRAPH: usize = 4096;
const MAX_SUPPORT: usize = 2_000_000;
const MAX_PROPOSALS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportSample {
    pub position: [f64; 3],
    pub area: f64,
    pub membership: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionEvidence {
    /// Explicit selected connected surface, verified by the host's topology.
    ConnectedSelection,
    /// Skin weights alone do not prove which disconnected accessory belongs here.
    Unverified,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Physical maximum proposed segment length in the same units as rest positions.
    pub max_segment_length: f64,
    /// Maximum perpendicular distance from the terminal segment axis.
    pub distal_corridor_radius: f64,
    /// Forward extent at or below this is considered sufficiently covered.
    pub min_tip_extension: f64,
    /// Fraction of total selected area×membership required beyond the tip.
    pub min_tail_mass_fraction: f64,
    /// Reject a terminal direction when too much forward mass lies outside the corridor.
    pub max_off_axis_fraction: f64,
    /// Weighted quantile of corridor support, e.g. .95 (not a max outlier).
    pub tip_quantile: f64,
    /// Largest permitted axial gap between samples from tip to robust endpoint.
    pub max_forward_gap: f64,
    /// Explicit user/host resource budget, bounded independently of graph size.
    pub max_new_joints: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidGraph,
    InvalidPath,
    InvalidOptions,
    InvalidSupport,
    NonFiniteGeometry,
    DegenerateSegment,
    ProposalBudget,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailStatus {
    NoSupport,
    EndpointNotLeaf,
    UnverifiedRegion,
    InsufficientTailMass,
    AmbiguousAxis,
    AlreadyWithinTolerance,
    UnsupportedGap,
    Proposed,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    /// New joint between immutable original IDs in this edge; sorted by fraction.
    Insert {
        parent: usize,
        child: usize,
        fraction: f64,
        position: [f64; 3],
    },
    /// Ordered distal extensions after the original leaf, not actual joint IDs.
    Append {
        original_leaf: usize,
        ordinal: usize,
        position: [f64; 3],
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct TailEvidence {
    pub status: TailStatus,
    pub total_support_mass: f64,
    pub forward_mass_fraction: f64,
    pub corridor_mass_fraction: f64,
    pub off_axis_forward_fraction: f64,
    pub robust_forward_extent: Option<f64>,
    pub max_observed_gap: Option<f64>,
    /// Proposed endpoint estimate, not guaranteed to be a surface point.
    pub estimated_tip: Option<[f64; 3]>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CoveragePlan {
    pub source_joints: Vec<usize>,
    pub segment_lengths: Vec<f64>,
    pub placements: Vec<Placement>,
    pub tail: TailEvidence,
}
fn finite(p: [f64; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}
fn mul(a: [f64; 3], v: f64) -> [f64; 3] {
    a.map(|x| x * v)
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn len(p: [f64; 3]) -> f64 {
    p[0].hypot(p[1]).hypot(p[2])
}
fn interp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    add(a, mul(sub(b, a), t))
}
fn reserve(
    remaining: usize,
    distance: f64,
    max_segment: f64,
    insert: bool,
) -> Result<usize, Error> {
    let ratio = distance / max_segment;
    if !ratio.is_finite() {
        return Err(Error::ProposalBudget);
    }
    let segments = ratio.ceil().max(1.);
    let count = segments - if insert { 1. } else { 0. };
    if count > remaining as f64 {
        return Err(Error::ProposalBudget);
    }
    Ok(count as usize)
}
#[derive(Clone, Copy)]
struct DistalSample {
    forward: f64,
    lateral: [f64; 3],
    mass: f64,
}
/// Invariant: original graph, mesh support, bind and animation state remain
/// untouched. Applying proposals is a SEPARATE explicit graph transaction;
/// without stable joint-ID/index migration, inverse binds, weight transfer,
/// and clip-preservation checks it must not be enabled.
pub fn propose(
    graph: &[Joint],
    chain: &[usize],
    surface: &[SupportSample],
    region: RegionEvidence,
    opt: Options,
) -> Result<CoveragePlan, Error> {
    if graph.is_empty()
        || graph.len() > MAX_GRAPH
        || graph
            .iter()
            .enumerate()
            .any(|(i, j)| !finite(j.rest_position) || j.parent.is_some_and(|p| p >= i))
    {
        return Err(Error::InvalidGraph);
    }
    if chain.len() < 2
        || chain.len() > graph.len()
        || chain.iter().any(|&i| i >= graph.len())
        || chain.windows(2).any(|p| graph[p[1]].parent != Some(p[0]))
    {
        return Err(Error::InvalidPath);
    }
    if [
        opt.max_segment_length,
        opt.distal_corridor_radius,
        opt.max_forward_gap,
    ]
    .iter()
    .any(|x| !x.is_finite() || *x <= 0.)
        || !opt.min_tip_extension.is_finite()
        || opt.min_tip_extension < 0.
        || !(0. ..=1.).contains(&opt.min_tail_mass_fraction)
        || !(0. ..=1.).contains(&opt.max_off_axis_fraction)
        || !(0.5..=1.).contains(&opt.tip_quantile)
        || opt.max_new_joints > MAX_PROPOSALS
    {
        return Err(Error::InvalidOptions);
    }
    if surface.len() > MAX_SUPPORT
        || surface.iter().any(|s| {
            !finite(s.position)
                || !s.area.is_finite()
                || s.area < 0.
                || !(0. ..=1.).contains(&s.membership)
        })
    {
        return Err(Error::InvalidSupport);
    }
    let mut placements = Vec::new();
    let mut segment_lengths = Vec::new();
    for pair in chain.windows(2) {
        let [a, b] = [graph[pair[0]].rest_position, graph[pair[1]].rest_position];
        let length = len(sub(b, a));
        if !length.is_finite() {
            return Err(Error::NonFiniteGeometry);
        }
        if length <= 0. {
            return Err(Error::DegenerateSegment);
        }
        segment_lengths.push(length);
        let count = reserve(
            opt.max_new_joints - placements.len(),
            length,
            opt.max_segment_length,
            true,
        )?;
        for i in 1..=count {
            let fraction = i as f64 / (count + 1) as f64;
            let position = interp(a, b, fraction);
            if !finite(position) {
                return Err(Error::NonFiniteGeometry);
            }
            placements.push(Placement::Insert {
                parent: pair[0],
                child: pair[1],
                fraction,
                position,
            });
        }
    }
    let leaf = *chain.last().unwrap();
    let tip = graph[leaf].rest_position;
    let axis = mul(
        sub(tip, graph[chain[chain.len() - 2]].rest_position),
        1. / segment_lengths.last().unwrap(),
    );
    if !finite(axis) {
        return Err(Error::NonFiniteGeometry);
    }
    let mut all_masses = Vec::new();
    let mut forward_masses = Vec::new();
    let mut samples = Vec::new();
    for s in surface {
        let mass = s.area * s.membership;
        if mass == 0. {
            continue;
        }
        all_masses.push(mass);
        let delta = sub(s.position, tip);
        let forward = dot(delta, axis);
        let lateral = sub(delta, mul(axis, forward));
        let radius = len(lateral);
        if !forward.is_finite() || !radius.is_finite() {
            return Err(Error::NonFiniteGeometry);
        }
        if forward <= 0. {
            continue;
        }
        forward_masses.push(mass);
        if radius <= opt.distal_corridor_radius {
            samples.push(DistalSample {
                forward,
                lateral,
                mass,
            });
        }
    }
    all_masses.sort_by(f64::total_cmp);
    forward_masses.sort_by(f64::total_cmp);
    // Tie-break by actual coordinates and mass, not input order. This also
    // stabilizes the floating-point summation order for the distal estimate.
    samples.sort_by(|a, b| {
        a.forward
            .total_cmp(&b.forward)
            .then(a.lateral[0].total_cmp(&b.lateral[0]))
            .then(a.lateral[1].total_cmp(&b.lateral[1]))
            .then(a.lateral[2].total_cmp(&b.lateral[2]))
            .then(a.mass.total_cmp(&b.mass))
    });
    let total: f64 = all_masses.into_iter().sum();
    let forward_mass: f64 = forward_masses.into_iter().sum();
    let corridor_mass: f64 = samples.iter().map(|s| s.mass).sum();
    if !total.is_finite() || !forward_mass.is_finite() || !corridor_mass.is_finite() {
        return Err(Error::NonFiniteGeometry);
    }
    let fractions = if total > 0. {
        [forward_mass / total, corridor_mass / total]
    } else {
        [0.; 2]
    };
    let off_axis = if forward_mass > 0. {
        ((forward_mass - corridor_mass) / forward_mass).clamp(0., 1.)
    } else {
        0.
    };
    let mut tail = TailEvidence {
        status: TailStatus::NoSupport,
        total_support_mass: total,
        forward_mass_fraction: fractions[0],
        corridor_mass_fraction: fractions[1],
        off_axis_forward_fraction: off_axis,
        robust_forward_extent: None,
        max_observed_gap: None,
        estimated_tip: None,
    };
    if corridor_mass > 0. {
        let threshold = opt.tip_quantile * corridor_mass;
        let mut sum = 0.;
        let q = samples
            .iter()
            .find(|s| {
                sum += s.mass;
                sum >= threshold
            })
            .unwrap_or(samples.last().unwrap())
            .forward;
        let mut previous = 0.;
        let mut gap: f64 = 0.;
        for s in samples.iter().take_while(|s| s.forward <= q) {
            gap = gap.max(s.forward - previous);
            previous = s.forward;
        }
        let mut center = [0.; 3];
        let mut distal_mass = 0.;
        for s in samples.iter().filter(|s| s.forward >= q) {
            // Normalize weight to avoid area*position overflow.
            let weight = s.mass / corridor_mass;
            center = add(center, mul(s.lateral, weight));
            distal_mass += weight;
        }
        if distal_mass <= 0. || !distal_mass.is_finite() {
            return Err(Error::NonFiniteGeometry);
        }
        let endpoint = add(add(tip, mul(axis, q)), mul(center, 1. / distal_mass));
        if !finite(endpoint) {
            return Err(Error::NonFiniteGeometry);
        }
        tail.robust_forward_extent = Some(q);
        tail.max_observed_gap = Some(gap);
        tail.estimated_tip = Some(endpoint);
        tail.status = if graph.iter().any(|j| j.parent == Some(leaf)) {
            TailStatus::EndpointNotLeaf
        } else if region != RegionEvidence::ConnectedSelection {
            TailStatus::UnverifiedRegion
        } else if fractions[1] < opt.min_tail_mass_fraction {
            TailStatus::InsufficientTailMass
        } else if off_axis > opt.max_off_axis_fraction {
            TailStatus::AmbiguousAxis
        } else if q <= opt.min_tip_extension {
            TailStatus::AlreadyWithinTolerance
        } else if gap > opt.max_forward_gap {
            TailStatus::UnsupportedGap
        } else {
            let length = len(sub(endpoint, tip));
            if !length.is_finite() {
                return Err(Error::NonFiniteGeometry);
            }
            let count = reserve(
                opt.max_new_joints - placements.len(),
                length,
                opt.max_segment_length,
                false,
            )?;
            for i in 1..=count {
                let position = interp(tip, endpoint, i as f64 / count as f64);
                if !finite(position) {
                    return Err(Error::NonFiniteGeometry);
                }
                placements.push(Placement::Append {
                    original_leaf: leaf,
                    ordinal: i,
                    position,
                });
            }
            TailStatus::Proposed
        };
    } else if forward_mass > 0. {
        tail.status = TailStatus::AmbiguousAxis;
    } else if total > 0. {
        tail.status = TailStatus::AlreadyWithinTolerance;
    }
    Ok(CoveragePlan {
        source_joints: chain.to_vec(),
        segment_lengths,
        placements,
        tail,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn chain() -> Vec<Joint> {
        vec![
            Joint {
                parent: None,
                rest_position: [0., 0., 0.],
            },
            Joint {
                parent: Some(0),
                rest_position: [1., 0., 0.],
            },
            Joint {
                parent: Some(1),
                rest_position: [2., 0., 0.],
            },
        ]
    }
    fn sample(x: f64, y: f64, area: f64) -> SupportSample {
        SupportSample {
            position: [x, y, 0.],
            area,
            membership: 1.,
        }
    }
    fn opt() -> Options {
        Options {
            max_segment_length: 0.5,
            distal_corridor_radius: 0.4,
            min_tip_extension: 0.01,
            min_tail_mass_fraction: 0.05,
            max_off_axis_fraction: 0.2,
            tip_quantile: 0.95,
            max_forward_gap: 0.5,
            max_new_joints: 20,
        }
    }
    #[test]
    fn retains_existing_joints_and_refines_interior_and_distal() {
        let g = chain();
        let before = g
            .iter()
            .map(|j| (j.parent, j.rest_position))
            .collect::<Vec<_>>();
        let s = [
            sample(1., 0., 2.),
            sample(2.2, 0.1, 1.),
            sample(2.5, 0.1, 1.),
            sample(2.8, 0.1, 1.),
            sample(3., 0.1, 1.),
        ];
        let p = propose(
            &g,
            &[0, 1, 2],
            &s,
            RegionEvidence::ConnectedSelection,
            opt(),
        )
        .unwrap();
        assert_eq!(p.tail.status, TailStatus::Proposed);
        assert_eq!(p.segment_lengths, [1., 1.]);
        assert_eq!(
            p.placements[0],
            Placement::Insert {
                parent: 0,
                child: 1,
                fraction: 0.5,
                position: [0.5, 0., 0.]
            }
        );
        assert_eq!(p.placements.len(), 5);
        assert!(
            matches!(p.placements.last(),Some(Placement::Append{original_leaf:2,ordinal:3,position}) if (position[0]-3.).abs()<1e-12&&(position[1]-0.1).abs()<1e-12)
        );
        assert_eq!(
            before,
            g.iter()
                .map(|j| (j.parent, j.rest_position))
                .collect::<Vec<_>>()
        );
    }
    #[test]
    fn rejects_detached_gap_and_unverified_region() {
        let g = chain();
        let s = [sample(1., 0., 1.), sample(4., 0., 1.), sample(4.1, 0., 1.)];
        assert_eq!(
            propose(
                &g,
                &[0, 1, 2],
                &s,
                RegionEvidence::ConnectedSelection,
                opt()
            )
            .unwrap()
            .tail
            .status,
            TailStatus::UnsupportedGap
        );
        assert_eq!(
            propose(&g, &[0, 1, 2], &s, RegionEvidence::Unverified, opt())
                .unwrap()
                .tail
                .status,
            TailStatus::UnverifiedRegion
        );
    }
    #[test]
    fn rejects_wrong_axis_and_low_area_outlier() {
        let g = chain();
        let off = [sample(1., 0., 2.), sample(2.5, 0.1, 1.), sample(3., 2., 3.)];
        assert_eq!(
            propose(
                &g,
                &[0, 1, 2],
                &off,
                RegionEvidence::ConnectedSelection,
                opt()
            )
            .unwrap()
            .tail
            .status,
            TailStatus::AmbiguousAxis
        );
        let tiny = [sample(1., 0., 100.), sample(2.5, 0.1, 0.001)];
        assert_eq!(
            propose(
                &g,
                &[0, 1, 2],
                &tiny,
                RegionEvidence::ConnectedSelection,
                opt()
            )
            .unwrap()
            .tail
            .status,
            TailStatus::InsufficientTailMass
        );
    }
    #[test]
    fn robust_weighted_quantile_and_input_order() {
        let g = chain();
        let mut s = vec![
            sample(1., 0., 2.),
            sample(2.2, 0., 1.),
            sample(2.4, 0., 1.),
            sample(2.6, 0., 10.),
            sample(100., 0., 0.01),
        ];
        let p = propose(
            &g,
            &[0, 1, 2],
            &s,
            RegionEvidence::ConnectedSelection,
            opt(),
        )
        .unwrap();
        assert!((p.tail.robust_forward_extent.unwrap() - 0.6).abs() < 1e-12);
        assert_eq!(p.tail.status, TailStatus::Proposed);
        s.reverse();
        assert_eq!(
            p,
            propose(
                &g,
                &[0, 1, 2],
                &s,
                RegionEvidence::ConnectedSelection,
                opt()
            )
            .unwrap()
        );
    }
    #[test]
    fn no_support_does_not_invent_tip_and_nonleaf_refuses_append() {
        let mut g = chain();
        assert_eq!(
            propose(
                &g,
                &[0, 1, 2],
                &[],
                RegionEvidence::ConnectedSelection,
                opt()
            )
            .unwrap()
            .tail
            .status,
            TailStatus::NoSupport
        );
        g.push(Joint {
            parent: Some(2),
            rest_position: [3., 0., 0.],
        });
        let p = propose(
            &g,
            &[0, 1, 2],
            &[sample(2.3, 0., 1.)],
            RegionEvidence::ConnectedSelection,
            opt(),
        )
        .unwrap();
        assert_eq!(p.tail.status, TailStatus::EndpointNotLeaf);
        assert!(p
            .placements
            .iter()
            .all(|v| matches!(v, Placement::Insert { .. })));
    }
    #[test]
    fn invalid_inputs_and_budget_refuse_atomically() {
        let g = chain();
        let mut o = opt();
        o.max_new_joints = 1;
        assert_eq!(
            propose(&g, &[0, 1, 2], &[], RegionEvidence::ConnectedSelection, o),
            Err(Error::ProposalBudget)
        );
        assert_eq!(
            propose(&g, &[0, 2], &[], RegionEvidence::ConnectedSelection, opt()),
            Err(Error::InvalidPath)
        );
        assert_eq!(
            propose(
                &g,
                &[0, 1, 2],
                &[sample(f64::NAN, 0., 1.)],
                RegionEvidence::ConnectedSelection,
                opt()
            ),
            Err(Error::InvalidSupport)
        );
        let mut bad = chain();
        bad[1].rest_position = bad[0].rest_position;
        assert_eq!(
            propose(
                &bad,
                &[0, 1, 2],
                &[],
                RegionEvidence::ConnectedSelection,
                opt()
            ),
            Err(Error::DegenerateSegment)
        );
    }
}
