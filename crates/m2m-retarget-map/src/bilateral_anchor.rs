//! Review-only recovery of bilateral fork hubs and missing counterpart anchors.
//! No bone names, preferred world axis, anatomy template, probability, or
//! automatic mutation. A declared pair establishes local correspondence only.
use crate::adaptive_chain::{suggest_between_anchors, Error, Joint};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    ConfirmedBilateralHub,
    MirroredCounterpart,
    MirroredBilateralHub,
    AxialInterior,
    AxialBranchStart,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Candidate {
    pub target: usize,
    pub source: usize,
    pub kind: Kind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxialConflict {
    pub first: (usize, usize),
    pub second: (usize, usize),
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    pub candidates: Vec<Candidate>,
    /// A valid local pair of hubs may have different ancestry. No interior
    /// proposal is emitted across that discrepancy; display it for review.
    pub axial_conflicts: Vec<AxialConflict>,
    /// A valid large graph can exceed this optional review pass budget.
    pub budget_limited: bool,
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm(a);
    (n.is_finite() && n > 0.).then(|| a.map(|x| x / n))
}
fn reflect(a: [f64; 3], axis: [f64; 3]) -> [f64; 3] {
    let p = 2. * dot(a, axis);
    std::array::from_fn(|i| a[i] - p * axis[i])
}
fn ratios(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && a > 0. && b > 0. && (0.5..=2.).contains(&(a / b))
}
struct Graph<'a> {
    joints: &'a [Joint],
    children: Vec<Vec<usize>>,
    scale: f64,
}
impl<'a> Graph<'a> {
    fn new(joints: &'a [Joint]) -> Result<Self, Error> {
        if joints.is_empty() || joints.len() > 4096 {
            return Err(Error::InvalidGraph);
        }
        let mut children = vec![vec![]; joints.len()];
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for (i, j) in joints.iter().enumerate() {
            if j.parent.is_some_and(|p| p >= i) || j.rest_position.iter().any(|v| !v.is_finite()) {
                return Err(Error::InvalidGraph);
            }
            if let Some(p) = j.parent {
                children[p].push(i);
            }
            for k in 0..3 {
                min[k] = min[k].min(j.rest_position[k]);
                max[k] = max[k].max(j.rest_position[k]);
            }
        }
        let scale = norm(sub(max, min));
        if !scale.is_finite() {
            return Err(Error::InvalidGraph);
        }
        Ok(Self {
            joints,
            children,
            scale,
        })
    }
    fn point(&self, i: usize) -> [f64; 3] {
        self.joints[i].rest_position
    }
    fn parent(&self, i: usize) -> Option<usize> {
        self.joints[i].parent
    }
    fn ancestor(&self, a: usize, mut b: usize) -> bool {
        while let Some(p) = self.parent(b) {
            if p == a {
                return true;
            }
            b = p;
        }
        false
    }
    /// A confirmed branch may begin with coincident helper joints. Resolve
    /// its first noncoincident *unique continuation*, never select an arm of
    /// a fork by index. Insignificant digit-scale anchors cannot define a frame.
    fn departure(&self, start: usize) -> Option<[f64; 3]> {
        let mut at = start;
        while let [child] = self.children[at].as_slice() {
            at = *child;
            let d = sub(self.point(at), self.point(start));
            if norm(d) > self.scale * 1e-8 {
                return Some(d);
            }
        }
        None
    }
    fn frame(&self, a: usize, b: usize) -> Option<[f64; 3]> {
        let (a, b) = (self.departure(a)?, self.departure(b)?);
        if norm(a) < self.scale * 0.04 || norm(b) < self.scale * 0.04 || !ratios(norm(a), norm(b)) {
            return None;
        }
        let (a, b) = (unit(a)?, unit(b)?);
        let axis = unit(sub(a, b))?;
        if dot(a, axis) < 0.25 || dot(b, axis) > -0.25 || dot(reflect(a, axis), b) < 0.8 {
            return None;
        }
        Some(axis)
    }
    /// Use the root position relative to its fork when sufficiently lateral.
    /// When both branch roots are coincident/central, inspect only their
    /// first unique noncoincident continuation; a distant wandering branch
    /// cannot pretend to be a counterpart merely by ending on the other side.
    fn lateral(&self, start: usize, axis: [f64; 3]) -> Option<[f64; 3]> {
        let parent = self.parent(start)?;
        let base = sub(self.point(start), self.point(parent));
        let sided = |v: [f64; 3]| {
            norm(v) > self.scale * 1e-8 && unit(v).is_some_and(|u| dot(u, axis).abs() >= 0.25)
        };
        if sided(base) {
            return Some(base);
        }
        let d = self.departure(start)?;
        let v = std::array::from_fn(|i| base[i] + d[i]);
        sided(v).then_some(v)
    }
    fn chain_extent(&self, start: usize) -> Option<(f64, [f64; 3], bool)> {
        let mut at = start;
        let mut len = 0.;
        while let [child] = self.children[at].as_slice() {
            len += norm(sub(self.point(*child), self.point(at)));
            at = *child;
        }
        let span = sub(self.point(at), self.point(start));
        if !len.is_finite() || len < self.scale * 0.04 || norm(span) < self.scale * 0.02 {
            return None;
        }
        Some((len, unit(span)?, self.children[at].is_empty()))
    }
    fn mirror(&self, known: usize, axis: [f64; 3], assigned: &BTreeSet<usize>) -> Option<usize> {
        let parent = self.parent(known)?;
        let d = self.lateral(known, axis)?;
        let side = dot(unit(d)?, axis);
        let (length, span, leaf) = self.chain_extent(known)?;
        let mut found = None;
        for &candidate in &self.children[parent] {
            if candidate == known {
                continue;
            }
            let Some(other) = self.lateral(candidate, axis) else {
                continue;
            };
            let Some(un) = unit(other) else {
                continue;
            };
            let Some((l, s, terminal)) = self.chain_extent(candidate) else {
                continue;
            };
            if side * dot(un, axis) >= 0.
                || !ratios(norm(d), norm(other))
                || dot(unit(reflect(d, axis))?, un) < 0.8
                || !ratios(length, l)
                || dot(reflect(span, axis), s) < 0.75
                || leaf != terminal
            {
                continue;
            }
            if found.is_some() {
                return None;
            } // no winner when another plausible counterpart exists
            found = Some(candidate);
        }
        found.filter(|candidate| !assigned.contains(candidate))
    }
}
fn outward_axial(
    g: &Graph<'_>,
    hub: usize,
    other: usize,
    lateral: [f64; 3],
    blocked: &BTreeSet<usize>,
) -> Option<usize> {
    let delta = sub(g.point(hub), g.point(other));
    let side = dot(delta, lateral);
    let central = unit(std::array::from_fn(|i| delta[i] - side * lateral[i]))?;
    if norm(delta) < g.scale * 0.04 {
        return None;
    }
    let mut found = None;
    for &child in &g.children[hub] {
        if blocked.contains(&child) || g.children[child].is_empty() {
            continue;
        }
        let d = sub(g.point(child), g.point(hub));
        if norm(d) <= g.scale * 1e-8 {
            continue;
        }
        let u = unit(d)?;
        if dot(u, central) < 0.8 || dot(u, lateral).abs() > 0.35 {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(child);
    }
    found
}
fn candidate(t: usize, s: usize, kind: Kind) -> Candidate {
    Candidate {
        target: t,
        source: s,
        kind,
    }
}

/// The `anchors` are caller-declared one-to-one (target,source) pairs. A pair
/// of siblings must share a fork on both graphs and establish a geometrically
/// compatible local bilateral frame. New candidates are only fork hubs and
/// independently unique mirrored siblings. No open accessory or digit chain
/// is traversed to infer semantics. Axial interior proposals require both
/// local fork hubs, same directed ancestry, and existing arc policy.
pub fn recover(
    source: &[Joint],
    target: &[Joint],
    anchors: &[(usize, usize)],
) -> Result<Recovery, Error> {
    let (s, t) = (Graph::new(source)?, Graph::new(target)?);
    let mut assigned_s = BTreeSet::new();
    let mut assigned_t = BTreeSet::new();
    let mut groups = BTreeMap::<(usize, usize), Vec<(usize, usize)>>::new();
    for &(ti, si) in anchors {
        if ti >= target.len() || si >= source.len() {
            return Err(Error::InvalidAnchor);
        }
        if !assigned_s.insert(si) || !assigned_t.insert(ti) {
            return Err(Error::AmbiguousAnchor);
        }
        if let (Some(tp), Some(sp)) = (t.parent(ti), s.parent(si)) {
            groups.entry((tp, sp)).or_default().push((ti, si));
        }
    }
    if anchors.len() > 256 {
        return Ok(Recovery {
            budget_limited: true,
            ..Default::default()
        });
    }
    if s.scale == 0. || t.scale == 0. {
        return Ok(Recovery::default());
    }
    let compatible_hub = |tp, sp| {
        anchors.contains(&(tp, sp)) || (!assigned_t.contains(&tp) && !assigned_s.contains(&sp))
    };
    let mut frame: Option<([f64; 3], [f64; 3])> = None;
    let mut declared = BTreeSet::new();
    let mut lateral_t = BTreeSet::new();
    let mut lateral_s = BTreeSet::new();
    let mut hubs = BTreeSet::new();
    let mut proposals = vec![];
    for (&(tp, sp), pairs) in &mut groups {
        pairs.sort_unstable();
        let [(t0, s0), (t1, s1)] = pairs.as_slice() else {
            continue;
        };
        let (Some(sa), Some(ta)) = (s.frame(*s0, *s1), t.frame(*t0, *t1)) else {
            continue;
        };
        if let Some((old_s, old_t)) = frame {
            let (ds, dt) = (dot(old_s, sa), dot(old_t, ta));
            if ds.abs() < 0.8 || dt.abs() < 0.8 || ds * dt <= 0. {
                return Ok(Recovery::default());
            }
        } else {
            frame = Some((sa, ta));
        }
        declared.extend([(*t0, *s0), (*t1, *s1)]);
        lateral_t.extend([*t0, *t1]);
        lateral_s.extend([*s0, *s1]);
        if compatible_hub(tp, sp) {
            hubs.insert((tp, sp));
        }
        if !assigned_t.contains(&tp) && !assigned_s.contains(&sp) {
            proposals.push(candidate(tp, sp, Kind::ConfirmedBilateralHub));
        }
    }
    let Some((sa, ta)) = frame else {
        return Ok(Recovery::default());
    };
    let mut ordered = anchors.to_vec();
    ordered.sort_unstable();
    for (ti, si) in ordered {
        if declared.contains(&(ti, si)) {
            continue;
        }
        let (Some(sd), Some(td)) = (s.lateral(si, sa), t.lateral(ti, ta)) else {
            continue;
        };
        // Both declared branches must occupy the same correspondence side,
        // even when one model has mirrored world coordinates.
        if dot(sd, sa) * dot(td, ta) <= 0. {
            continue;
        }
        let (Some(other_s), Some(other_t)) =
            (s.mirror(si, sa, &assigned_s), t.mirror(ti, ta, &assigned_t))
        else {
            continue;
        };
        proposals.push(candidate(other_t, other_s, Kind::MirroredCounterpart));
        lateral_t.extend([ti, other_t]);
        lateral_s.extend([si, other_s]);
        if let (Some(tp), Some(sp)) = (t.parent(ti), s.parent(si)) {
            if compatible_hub(tp, sp) {
                hubs.insert((tp, sp));
            }
            if !assigned_t.contains(&tp) && !assigned_s.contains(&sp) {
                proposals.push(candidate(tp, sp, Kind::MirroredBilateralHub));
            }
        }
    }
    if hubs.len() > 16 {
        return Ok(Recovery {
            budget_limited: true,
            ..Default::default()
        });
    }
    let mut result = Recovery::default();
    let hubs = hubs.into_iter().collect::<Vec<_>>();
    // Only an unambiguous two-fork frame has a unique axis of elongation.
    // An outgoing axial start is a *separate* local proposal, not a path
    // spanning incompatible fork ancestry. Exclude every lateral anchor.
    if let [a, b] = hubs.as_slice() {
        let blocked_t = lateral_t;
        let blocked_s = lateral_s;
        for (h, o) in [(a, b), (b, a)] {
            if h.0 == o.0 || h.1 == o.1 {
                continue;
            }
            if let (Some(ti), Some(si)) = (
                outward_axial(&t, h.0, o.0, ta, &blocked_t),
                outward_axial(&s, h.1, o.1, sa, &blocked_s),
            ) {
                proposals.push(candidate(ti, si, Kind::AxialBranchStart));
            }
        }
    }
    for (i, &first) in hubs.iter().enumerate() {
        for &second in &hubs[i + 1..] {
            if first.0 == second.0 || first.1 == second.1 {
                continue;
            }
            let tr = (t.ancestor(first.0, second.0), t.ancestor(second.0, first.0));
            let sr = (s.ancestor(first.1, second.1), s.ancestor(second.1, first.1));
            if tr != sr {
                result.axial_conflicts.push(AxialConflict { first, second });
                continue;
            }
            if !tr.0 && !tr.1 {
                continue;
            }
            let mut closed = anchors.to_vec();
            for p in [first, second] {
                if !closed.contains(&p) {
                    closed.push(p);
                }
            }
            // Existing pairs which disagree with a proposed hub block this span.
            if let Ok(interior) = suggest_between_anchors(source, target, &closed) {
                for q in interior {
                    if (t.ancestor(first.0, q.target)
                        && t.ancestor(q.target, second.0)
                        && s.ancestor(first.1, q.source)
                        && s.ancestor(q.source, second.1))
                        || (t.ancestor(second.0, q.target)
                            && t.ancestor(q.target, first.0)
                            && s.ancestor(second.1, q.source)
                            && s.ancestor(q.source, first.1))
                    {
                        proposals.push(candidate(q.target, q.source, Kind::AxialInterior));
                    }
                }
            }
        }
    }
    // Refuse ambiguous source/target pairs across all recovered hubs/branches.
    let mut by_t = BTreeMap::<usize, BTreeSet<usize>>::new();
    let mut by_s = BTreeMap::<usize, BTreeSet<usize>>::new();
    for p in &proposals {
        by_t.entry(p.target).or_default().insert(p.source);
        by_s.entry(p.source).or_default().insert(p.target);
    }
    proposals.retain(|p| {
        !assigned_t.contains(&p.target)
            && !assigned_s.contains(&p.source)
            && by_t[&p.target].len() == 1
            && by_s[&p.source].len() == 1
    });
    proposals.sort_unstable();
    proposals.dedup_by_key(|p| (p.target, p.source));
    result.candidates = proposals;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graph() -> Vec<Joint> {
        let rows = [
            (None, [0., 0., 0.]),
            (Some(0), [0., 1., 0.]),
            (Some(1), [0., 2., 0.]),
            (Some(2), [0.1, 2., 0.]),
            (Some(3), [1., 2., 0.]),
            (Some(4), [2., 2., 0.]),
            (Some(2), [-0.1, 2., 0.]),
            (Some(6), [-1., 2., 0.]),
            (Some(7), [-2., 2., 0.]),
            (Some(0), [0.3, 0., 0.]),
            (Some(9), [0.4, -1., 0.]),
            (Some(10), [0.4, -2., 0.]),
            (Some(0), [-0.3, 0., 0.]),
            (Some(12), [-0.4, -1., 0.]),
            (Some(13), [-0.4, -2., 0.]),
            (Some(2), [0., 3., 0.]),
            (Some(15), [0., 4., 0.]),
        ];
        rows.into_iter()
            .map(|(parent, rest_position)| Joint {
                parent,
                rest_position,
            })
            .collect()
    }
    fn mirrored(s: &[Joint]) -> Vec<Joint> {
        let mut t = s.to_vec();
        for j in &mut t {
            let [x, y, z] = j.rest_position;
            j.rest_position = [-x * 2. + 4., y * 2. - 7., z * 2. + 12.];
        }
        // Both corresponding lower and upper branch roots coincide; only
        // actual continuation makes their laterality observable.
        for i in [3, 6] {
            t[i].rest_position = t[2].rest_position;
        }
        for i in [9, 12] {
            t[i].rest_position = t[0].rest_position;
        }
        t
    }
    const ANCHORS: [(usize, usize); 3] = [(3, 3), (6, 6), (12, 12)];
    #[test]
    fn reflected_and_scaled_adaptive_graph_recovers_two_hubs_and_safe_axial_support() {
        let s = graph();
        let t = mirrored(&s);
        let r = recover(&s, &t, &ANCHORS).unwrap();
        for p in [
            candidate(2, 2, Kind::ConfirmedBilateralHub),
            candidate(9, 9, Kind::MirroredCounterpart),
            candidate(0, 0, Kind::MirroredBilateralHub),
            candidate(1, 1, Kind::AxialInterior),
            candidate(15, 15, Kind::AxialBranchStart),
        ] {
            assert!(
                r.candidates.contains(&p),
                "missing {p:?}; actual {:?}",
                r.candidates
            );
        }
        assert_eq!(r.candidates.len(), 5);
        assert!(r.axial_conflicts.is_empty());
        let mut changed = t.clone();
        changed[2].parent = Some(0); // independent adapted shoulder fork, same geometry
        changed[0].parent = None;
        // Make the lower hub a separate sibling tree, not the upper ancestor.
        changed[2].parent = None;
        let r = recover(&s, &changed, &ANCHORS).unwrap();
        assert!(!r.axial_conflicts.is_empty());
        assert!(!r.candidates.iter().any(|p| p.kind == Kind::AxialInterior));
    }
    #[test]
    fn plausible_duplicate_accessory_or_central_fork_refuses_guessing() {
        let s = graph();
        let mut t = mirrored(&s);
        // A second equally plausible mirrored branch, no name/ordinal tie-break.
        let k = t.len();
        t.push(Joint {
            parent: Some(0),
            rest_position: t[9].rest_position,
        });
        t.push(Joint {
            parent: Some(k),
            rest_position: t[10].rest_position,
        });
        t.push(Joint {
            parent: Some(k + 1),
            rest_position: t[11].rest_position,
        });
        let r = recover(&s, &t, &ANCHORS).unwrap();
        assert_eq!(
            r.candidates,
            vec![candidate(2, 2, Kind::ConfirmedBilateralHub)]
        );
        let mut t = mirrored(&s);
        let k = t.len();
        t.push(Joint {
            parent: Some(2),
            rest_position: t[15].rest_position,
        });
        t.push(Joint {
            parent: Some(k),
            rest_position: t[16].rest_position,
        });
        let r = recover(&s, &t, &ANCHORS).unwrap();
        assert!(!r
            .candidates
            .iter()
            .any(|p| p.kind == Kind::AxialBranchStart));
    }
    #[test]
    fn weak_conflicting_or_malformed_anchors_never_create_correspondence() {
        let s = graph();
        let t = mirrored(&s);
        assert!(recover(&s, &t, &[(3, 3)]).unwrap().candidates.is_empty());
        assert_eq!(
            recover(&s, &t, &[(3, 3), (6, 3)]),
            Err(Error::AmbiguousAnchor)
        );
        assert_eq!(recover(&s, &t, &[(99, 3)]), Err(Error::InvalidAnchor));
        let r = recover(&s, &t, &[(3, 3), (6, 6), (9, 12)]).unwrap();
        assert_eq!(
            r.candidates,
            vec![candidate(2, 2, Kind::ConfirmedBilateralHub)]
        );
        let mut t = t;
        t[3].parent = Some(3);
        assert_eq!(recover(&s, &t, &ANCHORS), Err(Error::InvalidGraph));
    }
}
