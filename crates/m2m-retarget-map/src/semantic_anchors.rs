//! Conservative review-only semantic interior anchors from existing
//! functional paths, not names or assumed anatomy. Bilateral proposals are
//! paired (same declared role, similar normalized arc). Whole-branch and
//! terminal semantics remain explicit user decisions. Weighted support and
//! authored motion are reported as evidence, not probabilities or limits.
use crate::{
    adaptive_chain::Joint,
    functional_chains::{Boundary, Path, Proposal, Review, Role},
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_JOINTS: usize = 4096;
const MAX_GROUPS: usize = 128;
const MAX_PATH_JOINTS: usize = 128;
const MAX_PAIR_CHECKS: usize = 250_000;
const MAX_ALTERNATIVES: usize = 32;
const MAX_ARC_ERROR: f64 = 0.18;
const SIDE_ARC_AGREEMENT: f64 = 0.08;
const AMBIGUITY_WINDOW: f64 = 0.09;
const MIN_SUPPORT_FRACTION: f64 = 0.01;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidGraph,
    InvalidEvidence,
    InvalidAccepted,
    InvalidPath,
    Budget,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointEvidence {
    /// Area-weighted direct skin support within the path, not descendant area.
    pub direct_support_fraction: Option<f64>,
    /// Maximum authored local key excursion, not physical range or motion limit.
    pub authored_excursion_rad: Option<f64>,
    /// Angle between incoming/outgoing rest segments; no invented endpoint.
    pub bend_rad: Option<f64>,
    /// Direct children branching away from this reviewed path.
    pub outside_path_children: usize,
    /// Sum of off-path subtree direct support / total mesh support.
    pub outside_path_support_fraction: Option<f64>,
    /// Maximum measured authored excursion among off-path descendants.
    pub outside_path_authored_excursion_rad: Option<f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Alternative {
    /// Each pair (target,source) is a review candidate, not an accepted map.
    pub pairs: Vec<(usize, usize)>,
    pub max_arc_error: f64,
    pub target_side_arc_difference: Option<f64>,
    pub source_evidence: Vec<JointEvidence>,
    pub target_evidence: Vec<JointEvidence>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// One well-separated geometrically compatible alternative and direct
    /// skin support on all involved joints. Still requires explicit review.
    UniqueSupportedReview,
    /// An otherwise plausible interior has a non-path target branch.
    /// Driving it also drives that attachment world transform; manual
    /// anatomy/inheritance review required even if its own motion is zero.
    AttachmentBranchReview,
    /// Unavailable/weak skin evidence; illustrative geometry, not selectable.
    GeometryOnly,
    AmbiguousAlternatives,
    /// Another source anchor group could select the same target. Never offer
    /// an independently actionable one-to-one mapping in that case.
    CrossAnchorConflict,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub roles: Vec<Role>,
    pub source_joints: Vec<usize>,
    pub status: Status,
    pub alternatives: Vec<Alternative>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorReview {
    pub groups: Vec<Group>,
    pub topology_conflicts: Vec<Role>,
    /// Endpoints omitted intentionally, not automatic "unmapped errors".
    pub terminal_decisions: Vec<Role>,
}
struct Evidence<'a> {
    g: &'a [Joint],
    support: Option<&'a [f64]>,
    motion: Option<&'a [Option<f64>]>,
    children: Vec<Vec<usize>>,
    subtree_support: Option<Vec<f64>>,
    subtree_motion: Option<Vec<Option<f64>>>,
}
impl<'a> Evidence<'a> {
    fn new(
        g: &'a [Joint],
        support: Option<&'a [f64]>,
        motion: Option<&'a [Option<f64>]>,
    ) -> Result<Self, Error> {
        if g.is_empty()
            || g.len() > MAX_JOINTS
            || g.iter().enumerate().any(|(i, j)| {
                j.parent.is_some_and(|p| p >= i) || j.rest_position.iter().any(|v| !v.is_finite())
            })
        {
            return Err(Error::InvalidGraph);
        }
        if support.is_some_and(|v| {
            v.len() != g.len()
                || v.iter().any(|x| !x.is_finite() || *x < 0.)
                || !v.iter().sum::<f64>().is_finite()
        }) || motion.is_some_and(|v| {
            v.len() != g.len()
                || v.iter()
                    .flatten()
                    .any(|x| !x.is_finite() || !(0. ..=std::f64::consts::PI).contains(x))
        }) {
            return Err(Error::InvalidEvidence);
        }
        let mut children = vec![vec![]; g.len()];
        for (i, j) in g.iter().enumerate() {
            if let Some(p) = j.parent {
                children[p].push(i)
            }
        }
        let mut subtree_support = support.map(<[f64]>::to_vec);
        let mut subtree_motion = motion.map(<[Option<f64>]>::to_vec);
        for (i, j) in g.iter().enumerate().rev() {
            if let Some(p) = j.parent {
                if let Some(v) = &mut subtree_support {
                    v[p] += v[i];
                }
                if let Some(v) = &mut subtree_motion {
                    if let Some(m) = v[i] {
                        v[p] = Some(v[p].map_or(m, |n| n.max(m)));
                    }
                }
            }
        }
        Ok(Self {
            g,
            support,
            motion,
            children,
            subtree_support,
            subtree_motion,
        })
    }
    fn path(&self, p: &Path) -> Result<(), Error> {
        if p.joints.len() > MAX_PATH_JOINTS {
            return Err(Error::Budget);
        }
        if p.joints.len() < 2
            || p.joints.len() != p.arc.len()
            || p.joints.iter().any(|&i| i >= self.g.len())
            || p.arc.first() != Some(&0.)
            || p.arc.last() != Some(&1.)
            || p.arc.iter().any(|v| !v.is_finite())
            || p.arc.windows(2).any(|e| e[1] < e[0])
            || p.joints.iter().collect::<BTreeSet<_>>().len() != p.joints.len()
        {
            return Err(Error::InvalidPath);
        }
        if p.boundary != Boundary::TopologyConflict
            && p.joints
                .windows(2)
                .any(|e| self.g[e[1]].parent != Some(e[0]))
        {
            return Err(Error::InvalidPath);
        }
        let mut arc = vec![0.];
        for e in p.joints.windows(2) {
            let a = self.g[e[0]].rest_position;
            let b = self.g[e[1]].rest_position;
            arc.push(
                arc.last().copied().unwrap() + (b[0] - a[0]).hypot(b[1] - a[1]).hypot(b[2] - a[2]),
            );
        }
        let total = *arc.last().unwrap();
        if !total.is_finite()
            || total <= 0.
            || !p.length.is_finite()
            || (p.length - total).abs() > 1e-10 * total
            || arc
                .iter()
                .zip(&p.arc)
                .any(|(a, b)| (a / total - b).abs() > 1e-10)
        {
            return Err(Error::InvalidPath);
        }
        Ok(())
    }
    fn row(&self, p: &Path, idx: usize) -> JointEvidence {
        let id = p.joints[idx];
        let direct_support_fraction = self.support.and_then(|m| {
            let total = p.joints.iter().map(|&i| m[i]).sum::<f64>();
            (total > 0.).then(|| m[id] / total)
        });
        let bend_rad = if idx > 0 && idx + 1 < p.joints.len() {
            let a = self.g[p.joints[idx - 1]].rest_position;
            let b = self.g[id].rest_position;
            let c = self.g[p.joints[idx + 1]].rest_position;
            let u: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
            let v: [f64; 3] = std::array::from_fn(|i| c[i] - b[i]);
            let l = u[0].hypot(u[1]).hypot(u[2]);
            let r = v[0].hypot(v[1]).hypot(v[2]);
            if l > 0. && r > 0. && l.is_finite() && r.is_finite() {
                Some(
                    u.into_iter()
                        .zip(v)
                        .map(|(x, y)| (x / l) * (y / r))
                        .sum::<f64>()
                        .clamp(-1., 1.)
                        .acos(),
                )
            } else {
                None
            }
        } else {
            None
        };
        let next = p.joints.get(idx + 1).copied();
        let outside = self.children[id]
            .iter()
            .copied()
            .filter(|&i| Some(i) != next)
            .collect::<Vec<_>>();
        let outside_path_support_fraction = self.subtree_support.as_ref().and_then(|sub| {
            let total = self.support?.iter().sum::<f64>();
            (total > 0.).then(|| outside.iter().map(|&i| sub[i]).sum::<f64>() / total)
        });
        let outside_path_authored_excursion_rad = self
            .subtree_motion
            .as_ref()
            .and_then(|sub| outside.iter().filter_map(|&i| sub[i]).reduce(f64::max));
        JointEvidence {
            direct_support_fraction,
            authored_excursion_rad: self.motion.and_then(|m| m[id]),
            bend_rad,
            outside_path_children: outside.len(),
            outside_path_support_fraction,
            outside_path_authored_excursion_rad,
        }
    }
}
fn eligible_positions<'a>(
    path: &'a Path,
    arc: f64,
    occupied: &'a BTreeSet<usize>,
) -> impl Iterator<Item = usize> + 'a {
    // At repeated coincident arc coordinates geometry is insufficient.
    (1..path.joints.len() - 1).filter(move |&i| {
        !occupied.contains(&path.joints[i])
            && (path.arc[i] - arc).abs() <= MAX_ARC_ERROR
            && path.arc[i] > path.arc[i - 1]
            && path.arc[i] < path.arc[i + 1]
    })
}
fn supported(a: &Alternative) -> bool {
    a.source_evidence.iter().chain(&a.target_evidence).all(|e| {
        e.direct_support_fraction
            .is_some_and(|v| v >= MIN_SUPPORT_FRACTION)
    })
}
fn finish(
    roles: Vec<Role>,
    source_joints: Vec<usize>,
    mut alternatives: Vec<Alternative>,
) -> Option<Group> {
    alternatives.sort_by(|a, b| {
        a.max_arc_error
            .total_cmp(&b.max_arc_error)
            .then(a.pairs.cmp(&b.pairs))
    });
    let best = alternatives.first()?.max_arc_error;
    alternatives.retain(|a| a.max_arc_error <= best + AMBIGUITY_WINDOW);
    let status = if alternatives.len() > 1 {
        Status::AmbiguousAlternatives
    } else if alternatives[0]
        .target_evidence
        .iter()
        .any(|e| e.outside_path_children > 0)
    {
        Status::AttachmentBranchReview
    } else if supported(&alternatives[0]) {
        Status::UniqueSupportedReview
    } else {
        Status::GeometryOnly
    };
    Some(Group {
        roles,
        source_joints,
        status,
        alternatives,
    })
}
#[derive(Clone, Copy, Default)]
pub struct SkinMotionEvidence<'a> {
    pub support: Option<&'a [f64]>,
    pub motion: Option<&'a [Option<f64>]>,
}

/// Original accepted pairs remain untouched. Review paths are provided by
/// existing discover(); graph/arc/ancestry and exact one-to-one accepted
/// identities are checked here. Role paths with different source counts do
/// not establish bilateral semantic pairing without separate source schema.
pub fn suggest(
    review: &Review,
    source: &[Joint],
    target: &[Joint],
    accepted: &[(usize, usize)],
    source_evidence: SkinMotionEvidence<'_>,
    target_evidence: SkinMotionEvidence<'_>,
) -> Result<AnchorReview, Error> {
    let s = Evidence::new(source, source_evidence.support, source_evidence.motion)?;
    let t = Evidence::new(target, target_evidence.support, target_evidence.motion)?;
    if review.proposals.len() > 6 || accepted.len() > MAX_JOINTS {
        return Err(Error::Budget);
    }
    let mut sa = BTreeSet::new();
    let mut ta = BTreeSet::new();
    for &(ti, si) in accepted {
        if si >= source.len() || ti >= target.len() || !sa.insert(si) || !ta.insert(ti) {
            return Err(Error::InvalidAccepted);
        }
    }
    let mut paths = BTreeMap::<Role, &Proposal>::new();
    let mut out = AnchorReview::default();
    for p in &review.proposals {
        s.path(&p.source)?;
        t.path(&p.target)?;
        if paths.insert(p.role, p).is_some() {
            return Err(Error::InvalidPath);
        }
        out.terminal_decisions.push(p.role);
        if p.source.boundary == Boundary::TopologyConflict
            || p.target.boundary == Boundary::TopologyConflict
        {
            out.topology_conflicts.push(p.role)
        }
    }
    let mut budget = MAX_PAIR_CHECKS;
    for [left, right] in [[Role::UpperA, Role::UpperB], [Role::LowerA, Role::LowerB]] {
        let (Some(a), Some(b)) = (paths.get(&left), paths.get(&right)) else {
            continue;
        };
        if out.topology_conflicts.contains(&left)
            || out.topology_conflicts.contains(&right)
            || a.source.joints.len() != b.source.joints.len()
        {
            continue;
        }
        for i in 1..a.source.joints.len() - 1 {
            let (si, sj) = (a.source.joints[i], b.source.joints[i]);
            if sa.contains(&si)
                || sa.contains(&sj)
                || (a.source.arc[i] - b.source.arc[i]).abs() > SIDE_ARC_AGREEMENT
            {
                continue;
            }
            // Accepted anchors must bound candidates without crossing. A
            // candidate between two existing accepted anchors is handled by
            // existing closed-interval review, not duplicated here.
            let mut options = Vec::new();
            for x in eligible_positions(&a.target, a.source.arc[i], &ta) {
                for y in eligible_positions(&b.target, b.source.arc[i], &ta) {
                    budget = budget.checked_sub(1).ok_or(Error::Budget)?;

                    if (a.target.arc[x] - b.target.arc[y]).abs() > SIDE_ARC_AGREEMENT {
                        continue;
                    }
                    let pair_a = (a.target.joints[x], si);
                    let pair_b = (b.target.joints[y], sj);
                    if !respects_anchors(a, pair_a, accepted)
                        || !respects_anchors(b, pair_b, accepted)
                    {
                        continue;
                    }
                    if options.len() == MAX_ALTERNATIVES {
                        return Err(Error::Budget);
                    }
                    options.push(Alternative {
                        pairs: vec![pair_a, pair_b],
                        max_arc_error: (a.source.arc[i] - a.target.arc[x])
                            .abs()
                            .max((b.source.arc[i] - b.target.arc[y]).abs()),
                        target_side_arc_difference: Some((a.target.arc[x] - b.target.arc[y]).abs()),
                        source_evidence: vec![s.row(&a.source, i), s.row(&b.source, i)],
                        target_evidence: vec![t.row(&a.target, x), t.row(&b.target, y)],
                    });
                }
            }
            if let Some(g) = finish(vec![left, right], vec![si, sj], options) {
                out.groups.push(g)
            }
            if out.groups.len() > MAX_GROUPS {
                return Err(Error::Budget);
            }
        }
    }
    for role in [Role::Trunk, Role::UpperAxial] {
        let Some(p) = paths.get(&role) else { continue };
        if out.topology_conflicts.contains(&role) {
            continue;
        }
        for i in 1..p.source.joints.len() - 1 {
            let si = p.source.joints[i];
            if sa.contains(&si) {
                continue;
            }
            let mut options = Vec::new();
            for x in eligible_positions(&p.target, p.source.arc[i], &ta) {
                let pair = (p.target.joints[x], si);
                if !respects_anchors(p, pair, accepted) {
                    continue;
                }
                if options.len() == MAX_ALTERNATIVES {
                    return Err(Error::Budget);
                }
                options.push(Alternative {
                    pairs: vec![pair],
                    max_arc_error: (p.target.arc[x] - p.source.arc[i]).abs(),
                    target_side_arc_difference: None,
                    source_evidence: vec![s.row(&p.source, i)],
                    target_evidence: vec![t.row(&p.target, x)],
                });
            }
            if let Some(g) = finish(vec![role], vec![si], options) {
                out.groups.push(g)
            }
            if out.groups.len() > MAX_GROUPS {
                return Err(Error::Budget);
            }
        }
    }
    // A plausible alternative in a separate group can borrow the same
    // target. Suppress independent unique proposal rather than greedily
    // assigning source semantics by order.
    let mut used = BTreeMap::<usize, BTreeSet<usize>>::new();
    for (i, g) in out.groups.iter().enumerate() {
        for a in &g.alternatives {
            for &(t, _) in &a.pairs {
                used.entry(t).or_default().insert(i);
            }
        }
    }
    for g in &mut out.groups {
        if g.status == Status::UniqueSupportedReview
            && g.alternatives[0]
                .pairs
                .iter()
                .any(|&(t, _)| used[&t].len() > 1)
        {
            g.status = Status::CrossAnchorConflict;
        }
    }
    Ok(out)
}
fn respects_anchors(p: &Proposal, (t, s): (usize, usize), accepted: &[(usize, usize)]) -> bool {
    let Some(ti) = p.target.joints.iter().position(|&i| i == t) else {
        return false;
    };
    let Some(si) = p.source.joints.iter().position(|&i| i == s) else {
        return false;
    };
    let mut before = false;
    let mut after = false;
    for &(a, b) in accepted {
        match (
            p.target.joints.iter().position(|&i| i == a),
            p.source.joints.iter().position(|&i| i == b),
        ) {
            (None, None) => {}
            (Some(x), Some(y)) if x < ti && y < si => before = true,
            (Some(x), Some(y)) if x > ti && y > si => after = true,
            _ => return false,
        }
    }
    // Existing bounded interior-arc review owns fully closed spans.
    !(before && after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::functional_chains::Evidence as Provenance;
    fn graph(at: f64, attachment: bool) -> Vec<Joint> {
        let mut j = vec![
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
                rest_position: [1. + at, 0., 0.],
            },
            Joint {
                parent: Some(2),
                rest_position: [2., 0., 0.],
            },
            Joint {
                parent: Some(0),
                rest_position: [-1., 0., 0.],
            },
            Joint {
                parent: Some(4),
                rest_position: [-1. - at, 0., 0.],
            },
            Joint {
                parent: Some(5),
                rest_position: [-2., 0., 0.],
            },
        ];
        if attachment {
            j.push(Joint {
                parent: Some(2),
                rest_position: [1. + at, 1., 0.],
            });
        }
        j
    }
    fn paths(a: f64, b: f64) -> Review {
        let path = |joints: Vec<usize>, arc: f64| Path {
            joints,
            arc: vec![0., arc, 1.],
            length: 1.,
            direction: [1., 0., 0.],
            boundary: Boundary::Leaf,
            max_motion_radians: None,
        };
        Review {
            proposals: vec![
                Proposal {
                    role: Role::UpperA,
                    source: path(vec![1, 2, 3], a),
                    target: path(vec![1, 2, 3], b),
                    evidence: Provenance::ConfirmedRoot,
                    length_ratio: 1.,
                },
                Proposal {
                    role: Role::UpperB,
                    source: path(vec![4, 5, 6], a),
                    target: path(vec![4, 5, 6], b),
                    evidence: Provenance::ConfirmedRoot,
                    length_ratio: 1.,
                },
            ],
            ..Default::default()
        }
    }
    #[test]
    fn supported_pair_and_attachment_motion_warning() {
        let s = graph(0.5, false);
        let t = graph(0.55, true);
        let mut motion = vec![None; t.len()];
        motion[2] = Some(0.);
        motion[7] = Some(0.9);
        let r = suggest(
            &paths(0.5, 0.55),
            &s,
            &t,
            &[(1, 1), (4, 4)],
            SkinMotionEvidence {
                support: Some(&vec![1.; s.len()]),
                motion: None,
            },
            SkinMotionEvidence {
                support: Some(&vec![1.; t.len()]),
                motion: Some(&motion),
            },
        )
        .unwrap();
        assert_eq!(r.groups.len(), 1);
        let g = &r.groups[0];
        assert_eq!(g.status, Status::AttachmentBranchReview);
        assert_eq!(g.alternatives[0].pairs, [(2, 2), (5, 5)]);
        let e = &g.alternatives[0].target_evidence[0];
        assert_eq!(e.authored_excursion_rad, Some(0.));
        assert_eq!(e.outside_path_children, 1);
        assert_eq!(e.outside_path_authored_excursion_rad, Some(0.9));
        assert_eq!(e.outside_path_support_fraction, Some(0.125));
        assert_eq!(
            g.alternatives[0].target_evidence[1].authored_excursion_rad,
            None
        );
        let t = graph(0.55, false);
        let r = suggest(
            &paths(0.5, 0.55),
            &s,
            &t,
            &[(1, 1), (4, 4)],
            SkinMotionEvidence {
                support: Some(&[1.; 7]),
                motion: None,
            },
            SkinMotionEvidence {
                support: Some(&[1.; 7]),
                motion: None,
            },
        )
        .unwrap();
        assert_eq!(r.groups[0].status, Status::UniqueSupportedReview);
        let r = suggest(
            &paths(0.5, 0.55),
            &s,
            &t,
            &[(1, 1), (4, 4)],
            SkinMotionEvidence::default(),
            SkinMotionEvidence::default(),
        )
        .unwrap();
        assert_eq!(r.groups[0].status, Status::GeometryOnly);
    }
    #[test]
    fn forged_arc_or_invalid_evidence_refuses() {
        let s = graph(0.5, false);
        assert_eq!(
            suggest(
                &paths(0.2, 0.5),
                &s,
                &s,
                &[],
                SkinMotionEvidence::default(),
                SkinMotionEvidence::default()
            ),
            Err(Error::InvalidPath)
        );
        assert_eq!(
            suggest(
                &paths(0.5, 0.5),
                &s,
                &s,
                &[(1, 1), (1, 4)],
                SkinMotionEvidence::default(),
                SkinMotionEvidence::default()
            ),
            Err(Error::InvalidAccepted)
        );
        assert_eq!(
            suggest(
                &paths(0.5, 0.5),
                &s,
                &s,
                &[],
                SkinMotionEvidence {
                    support: Some(&[1.]),
                    motion: None
                },
                SkinMotionEvidence::default()
            ),
            Err(Error::InvalidEvidence)
        );
        // Existing closed intervals retain their established review route.
        assert!(suggest(
            &paths(0.5, 0.5),
            &s,
            &s,
            &[(1, 1), (3, 3), (4, 4), (6, 6)],
            SkinMotionEvidence {
                support: Some(&[1.; 7]),
                motion: None
            },
            SkinMotionEvidence {
                support: Some(&[1.; 7]),
                motion: None
            }
        )
        .unwrap()
        .groups
        .is_empty());
    }
}
