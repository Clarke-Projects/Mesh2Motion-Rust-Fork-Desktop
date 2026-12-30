//! Review-only functional branch chains from declared source roles and
//! confirmed/recovered root anchors. Names are NOT inputs. No automatic
//! assignment, inferred joint count, mutation, probability or legacy cutover.
//! A branch proposal is not permission to assign an endpoint or a helper.
use crate::{
    adaptive_chain::{Error as AnchorError, Joint},
    adaptive_delta::{FrameEvidence, Parity, Registration},
    bilateral_anchor::{recover, Kind},
};
use std::collections::{BTreeMap, BTreeSet};

type V = [f64; 3];
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Role {
    UpperA,
    UpperB,
    LowerA,
    LowerB,
    Trunk,
    UpperAxial,
}
/// Ordered source-role roots are explicit, not guessed from target names.
/// A/B denote declared anatomically corresponding sides, not world signs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceRoles {
    pub upper: [usize; 2],
    pub lower: [usize; 2],
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Evidence {
    ConfirmedRoot,
    BilateralRecoveredRoot,
    AxialHubs,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Boundary {
    Leaf,
    Fork,
    AxialStop,
    /// Source and target have different fork ancestry. Geometry only;
    /// never feed this into a directed chain or interpolate across it.
    TopologyConflict,
    Hub,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub joints: Vec<usize>,
    /// Cumulative rest-arc divided by total, starts at 0 and ends at 1.
    /// Coincident helpers share arc coordinates and are NOT ranked.
    pub arc: Vec<f64>,
    pub length: f64,
    pub direction: V,
    pub boundary: Boundary,
    /// Optional max local angular excursion supplied by the actual scene
    /// host, not a confidence score and not proof of functional identity.
    pub max_motion_radians: Option<f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub role: Role,
    pub source: Path,
    pub target: Path,
    pub evidence: Evidence,
    /// Relative target/source length is descriptive, not a scaling command.
    pub length_ratio: f64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    MissingRoot,
    ConflictingAnchor,
    AmbiguousBilateral,
    DegeneratePath,
    AmbiguousAxial,
    NoSharedHub,
}
#[derive(Clone, Debug, PartialEq)]
pub struct FrameCandidate {
    pub source: FrameEvidence,
    pub target: FrameEvidence,
    pub parity: Parity,
    /// Based on the separately observed distal directions of the proposed
    /// lower branches. Requires user/host anatomical confirmation.
    pub requires_confirmation: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Review {
    pub proposals: Vec<Proposal>,
    pub refusals: Vec<(Role, Refusal)>,
    /// Target bones outside any *review candidate path* (including
    /// accessories and optional branches). Do not assign these automatically.
    pub outside_proposed_paths: Vec<usize>,
    pub frame_candidate: Option<FrameCandidate>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidGraph,
    InvalidRoles,
    InvalidMotion,
    InvalidAnchors(AnchorError),
    Budget,
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn scale(a: V, s: f64) -> V {
    a.map(|x| x * s)
}
fn dot(a: V, b: V) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn len(v: V) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}
fn unit(v: V) -> Option<V> {
    let n = len(v);
    (n.is_finite() && n > 0.).then(|| v.map(|x| x / n))
}
fn reflected(v: V, axis: V) -> V {
    sub(v, scale(axis, 2. * dot(v, axis)))
}
struct Graph<'a> {
    j: &'a [Joint],
    children: Vec<Vec<usize>>,
    motion: Option<&'a [f64]>,
    scale: f64,
}
impl<'a> Graph<'a> {
    fn new(j: &'a [Joint], motion: Option<&'a [f64]>) -> Result<Self, Error> {
        if j.is_empty()
            || j.len() > 4096
            || j.iter().enumerate().any(|(i, j)| {
                j.parent.is_some_and(|p| p >= i) || j.rest_position.iter().any(|v| !v.is_finite())
            })
        {
            return Err(Error::InvalidGraph);
        }
        if motion.is_some_and(|m| {
            m.len() != j.len()
                || m.iter()
                    .any(|x| !x.is_finite() || *x < 0. || *x > std::f64::consts::PI)
        }) {
            return Err(Error::InvalidMotion);
        }
        let mut children = vec![vec![]; j.len()];
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for (i, p) in j.iter().enumerate() {
            if let Some(k) = p.parent {
                children[k].push(i)
            }
            for k in 0..3 {
                low[k] = low[k].min(p.rest_position[k]);
                high[k] = high[k].max(p.rest_position[k]);
            }
        }
        let scale = len(sub(high, low));
        if !scale.is_finite() || scale <= 0. {
            return Err(Error::InvalidGraph);
        }
        Ok(Self {
            j,
            children,
            motion,
            scale,
        })
    }
    fn point(&self, i: usize) -> V {
        self.j[i].rest_position
    }
    fn parent(&self, i: usize) -> Option<usize> {
        self.j[i].parent
    }
    fn path(&self, joints: Vec<usize>, boundary: Boundary) -> Option<Path> {
        let mut arc = vec![0.];
        let mut total = 0.;
        for e in joints.windows(2) {
            total += len(sub(self.point(e[1]), self.point(e[0])));
            arc.push(total)
        }
        if !total.is_finite() || total <= self.scale * 1e-8 {
            return None;
        }
        let direction = unit(sub(
            self.point(*joints.last()?),
            self.point(*joints.first()?),
        ))?;
        for p in &mut arc {
            *p /= total
        }
        let max_motion_radians = self
            .motion
            .map(|m| joints.iter().map(|&i| m[i]).fold(0., f64::max));
        Some(Path {
            joints,
            arc,
            length: total,
            direction,
            boundary,
            max_motion_radians,
        })
    }
    fn branch(&self, root: usize) -> Option<Path> {
        let mut path = vec![root];
        let mut at = root;
        while let [child] = self.children[at].as_slice() {
            at = *child;
            path.push(at)
        }
        self.path(
            path,
            if self.children[at].is_empty() {
                Boundary::Leaf
            } else {
                Boundary::Fork
            },
        )
    }
    fn bilateral_axis(&self, a: &Path, b: &Path) -> Option<V> {
        let hub = self.parent(a.joints[0])?;
        if self.parent(b.joints[0]) != Some(hub) {
            return None;
        }
        let base = self.point(hub);
        let mut va = sub(self.point(a.joints[0]), base);
        let mut vb = sub(self.point(b.joints[0]), base);
        // Where both branch roots are coincident or effectively central,
        // use their first uniquely continuing joints. Never choose a fork.
        if len(sub(va, vb)) < self.scale * 0.02 {
            let departure = |p: &Path| {
                let origin = self.point(p.joints[0]);
                p.joints
                    .iter()
                    .skip(1)
                    .map(|&i| self.point(i))
                    .find(|&v| len(sub(v, origin)) > self.scale * 1e-8)
                    .map(|v| sub(v, base))
            };
            va = departure(a)?;
            vb = departure(b)?;
        }
        let axis = unit(sub(va, vb))?;
        let da = unit(va)?;
        let db = unit(vb)?;
        if dot(da, axis) < 0.20 || dot(db, axis) > -0.20 || dot(reflected(da, axis), db) < 0.75 {
            return None;
        }
        let ratio = a.length / b.length;
        ((0.5..=2.).contains(&ratio) && dot(reflected(a.direction, axis), b.direction) >= 0.65)
            .then_some(axis)
    }
    fn hub(&self, p: &[Path; 2]) -> Option<usize> {
        let a = self.parent(p[0].joints[0])?;
        (self.parent(p[1].joints[0]) == Some(a)).then_some(a)
    }
    fn ancestry(&self, root: usize) -> Vec<usize> {
        let mut a = vec![root];
        while let Some(p) = self.parent(*a.last().unwrap()) {
            a.push(p)
        }
        a
    }
    fn connector(&self, low: usize, high: usize) -> Option<Path> {
        let l = self.ancestry(low);
        let h = self.ancestry(high);
        let common = l.iter().position(|x| h.contains(x))?;
        let join = l[common];
        let hi = h.iter().position(|&x| x == join)?;
        let mut route = l[..=common].to_vec();
        route.extend(h[..hi].iter().rev().copied());
        self.path(
            route,
            if common == 0 {
                Boundary::Hub
            } else {
                Boundary::TopologyConflict
            },
        )
    }
    fn axial(
        &self,
        start: usize,
        up: V,
        lateral: V,
        exclude: &BTreeSet<usize>,
    ) -> Result<Path, Refusal> {
        let up = unit(up).ok_or(Refusal::DegeneratePath)?;
        let mut route = vec![start];
        let mut at = start;
        loop {
            let candidates = self.children[at]
                .iter()
                .copied()
                .filter(|i| !exclude.contains(i))
                .filter(|&i| {
                    unit(sub(self.point(i), self.point(at)))
                        .is_some_and(|d| dot(d, up) >= 0.55 && dot(d, lateral).abs() <= 0.45)
                })
                .collect::<Vec<_>>();
            match candidates.as_slice() {
                [] => break,
                [i] => {
                    at = *i;
                    route.push(at)
                }
                _ => return Err(Refusal::AmbiguousAxial),
            }
        }
        self.path(route, Boundary::AxialStop)
            .ok_or(Refusal::DegeneratePath)
    }
    fn distal(&self, p: &Path) -> Option<V> {
        p.joints.windows(2).rev().find_map(|e| {
            let v = sub(self.point(e[1]), self.point(e[0]));
            (len(v) > self.scale * 1e-8).then(|| unit(v)).flatten()
        })
    }
}
fn compatible_path(a: &Path, b: &Path, anchors: &[(usize, usize)]) -> bool {
    let mut m = Vec::new();
    for &(ti, si) in anchors {
        match (
            a.joints.iter().position(|&id| id == si),
            b.joints.iter().position(|&id| id == ti),
        ) {
            (Some(i), Some(j)) => m.push((i, j)),
            (None, None) => {}
            _ => return false,
        }
    }
    m.sort_unstable();
    m.windows(2).all(|p| p[0].0 < p[1].0 && p[0].1 < p[1].1)
}
fn proposal(role: Role, source: Path, target: Path, evidence: Evidence) -> Proposal {
    let length_ratio = target.length / source.length;
    Proposal {
        role,
        source,
        target,
        evidence,
        length_ratio,
    }
}
/// Roots established by accepted anchors or existing one-to-one bilateral
/// recovery. Only roots from the declared paired source roles are admitted;
/// an inferred head/axial endpoint is never used as a seed.
pub fn discover(
    source: &[Joint],
    target: &[Joint],
    roles: SourceRoles,
    anchors: &[(usize, usize)],
    source_motion: Option<&[f64]>,
    target_motion: Option<&[f64]>,
) -> Result<Review, Error> {
    let s = Graph::new(source, source_motion)?;
    let t = Graph::new(target, target_motion)?;
    let roots = [
        roles.upper[0],
        roles.upper[1],
        roles.lower[0],
        roles.lower[1],
    ];
    let unique = roots.into_iter().collect::<BTreeSet<_>>();
    if unique.len() != 4
        || roots.iter().any(|&i| i >= source.len())
        || s.parent(roots[0]).is_none()
        || s.parent(roots[0]) != s.parent(roots[1])
        || s.parent(roots[2]).is_none()
        || s.parent(roots[2]) != s.parent(roots[3])
        || s.parent(roots[0]) == s.parent(roots[2])
    {
        return Err(Error::InvalidRoles);
    }
    let recovered = recover(source, target, anchors).map_err(Error::InvalidAnchors)?;
    if recovered.budget_limited {
        return Err(Error::Budget);
    }
    let mut map = anchors
        .iter()
        .map(|&(t, s)| (s, (t, Evidence::ConfirmedRoot)))
        .collect::<BTreeMap<_, _>>();
    for p in recovered
        .candidates
        .iter()
        .filter(|p| p.kind == Kind::MirroredCounterpart && unique.contains(&p.source))
    {
        map.entry(p.source)
            .or_insert((p.target, Evidence::BilateralRecoveredRoot));
    }
    let mut review = Review::default();
    let role_pairs = [[Role::UpperA, Role::UpperB], [Role::LowerA, Role::LowerB]];
    type AcceptedBilateralPath = ([Path; 2], [Path; 2], V, V);
    let mut accepted: Vec<Option<AcceptedBilateralPath>> = vec![];
    for (group, rr) in [roles.upper, roles.lower].into_iter().zip(role_pairs) {
        let attempt = (|| -> Result<_, Refusal> {
            let (ta, ea) = *map.get(&group[0]).ok_or(Refusal::MissingRoot)?;
            let (tb, eb) = *map.get(&group[1]).ok_or(Refusal::MissingRoot)?;
            let sp = [
                s.branch(group[0]).ok_or(Refusal::DegeneratePath)?,
                s.branch(group[1]).ok_or(Refusal::DegeneratePath)?,
            ];
            let tp = [
                t.branch(ta).ok_or(Refusal::DegeneratePath)?,
                t.branch(tb).ok_or(Refusal::DegeneratePath)?,
            ];
            if t.hub(&tp).is_none() {
                return Err(Refusal::NoSharedHub);
            }
            for i in 0..2 {
                // Any confirmed interior association crossing either path
                // invalidates this entire paired branch: never displace it.
                if !compatible_path(&sp[i], &tp[i], anchors) {
                    return Err(Refusal::ConflictingAnchor);
                }
            }
            let sa = s
                .bilateral_axis(&sp[0], &sp[1])
                .ok_or(Refusal::AmbiguousBilateral)?;
            let ta = t
                .bilateral_axis(&tp[0], &tp[1])
                .ok_or(Refusal::AmbiguousBilateral)?;
            Ok((sp, tp, sa, ta, [ea, eb]))
        })();
        match attempt {
            Ok((sp, tp, sa, ta, e)) => {
                for i in 0..2 {
                    review
                        .proposals
                        .push(proposal(rr[i], sp[i].clone(), tp[i].clone(), e[i]));
                }
                accepted.push(Some((sp, tp, sa, ta)));
            }
            Err(e) => {
                review.refusals.extend(rr.map(|r| (r, e)));
                accepted.push(None);
            }
        }
    }
    if let [Some((sup, tup, ss, ts)), Some((slo, tlo, ls, lt))] = accepted.as_slice() {
        // The lower pair's ordering must reinforce the declared upper side.
        // Its first excursion may be mostly vertical, so we compare normals
        // only after independent bilateral evidence, not common world X.
        if dot(*ss, *ls) < 0.65 || dot(*ts, *lt) < 0.65 {
            review.refusals.extend([
                (Role::Trunk, Refusal::AmbiguousBilateral),
                (Role::UpperAxial, Refusal::AmbiguousBilateral),
            ]);
        } else if let (Some(sh), Some(sl), Some(th), Some(tl)) =
            (s.hub(sup), s.hub(slo), t.hub(tup), t.hub(tlo))
        {
            let su = sub(s.point(sh), s.point(sl));
            let tu = sub(t.point(th), t.point(tl));
            if let (Some(a), Some(b)) = (s.connector(sl, sh), t.connector(tl, th)) {
                if compatible_path(&a, &b, anchors) {
                    review
                        .proposals
                        .push(proposal(Role::Trunk, a, b, Evidence::AxialHubs));
                } else {
                    review
                        .refusals
                        .push((Role::Trunk, Refusal::ConflictingAnchor));
                }
            } else {
                review.refusals.push((Role::Trunk, Refusal::NoSharedHub));
            }
            let blocked = |paired: &[Path; 2]| {
                paired
                    .iter()
                    .flat_map(|p| p.joints.iter().copied())
                    .collect::<BTreeSet<_>>()
            };
            match (
                s.axial(sh, su, *ss, &blocked(sup)),
                t.axial(th, tu, *ts, &blocked(tup)),
            ) {
                (Ok(a), Ok(b)) => {
                    if !compatible_path(&a, &b, anchors) {
                        review
                            .refusals
                            .push((Role::UpperAxial, Refusal::ConflictingAnchor));
                    } else {
                        review.proposals.push(proposal(
                            Role::UpperAxial,
                            a,
                            b,
                            Evidence::AxialHubs,
                        ));
                    }
                }
                (Err(e), _) | (_, Err(e)) => review.refusals.push((Role::UpperAxial, e)),
            }
            let forward = |g: &Graph<'_>, paths: &[Path; 2], side: V| -> Option<V> {
                let a = g.distal(&paths[0])?;
                let b = g.distal(&paths[1])?;
                (dot(reflected(a, side), b) >= 0.65).then(|| add(a, b))
            };
            if let (Some(sf), Some(tf)) = (forward(&s, slo, *ss), forward(&t, tlo, *ts)) {
                let source = FrameEvidence {
                    side: *ss,
                    up: su,
                    forward: sf,
                };
                let target = FrameEvidence {
                    side: *ts,
                    up: tu,
                    forward: tf,
                };
                if let Ok(reg) = Registration::from_evidence(source, target) {
                    review.frame_candidate = Some(FrameCandidate {
                        source,
                        target,
                        parity: reg.parity(),
                        requires_confirmation: true,
                    });
                }
            }
        }
    } else {
        review.refusals.extend([
            (Role::Trunk, Refusal::MissingRoot),
            (Role::UpperAxial, Refusal::MissingRoot),
        ]);
    }
    let covered = review
        .proposals
        .iter()
        .flat_map(|p| p.target.joints.iter().copied())
        .collect::<BTreeSet<_>>();
    review.outside_proposed_paths = (0..target.len()).filter(|i| !covered.contains(i)).collect();
    Ok(review)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROLES: SourceRoles = SourceRoles {
        upper: [2, 5],
        lower: [8, 11],
    };
    fn graph() -> Vec<Joint> {
        [
            (None, [0., 0., 0.]),
            (Some(0), [0., 2., 0.]),
            (Some(1), [0.2, 2., 0.]),
            (Some(2), [1., 2., 0.]),
            (Some(3), [2., 2., 0.]),
            (Some(1), [-0.2, 2., 0.]),
            (Some(5), [-1., 2., 0.]),
            (Some(6), [-2., 2., 0.]),
            (Some(0), [0.2, 0., 0.]),
            (Some(8), [0.2, -1., 0.]),
            (Some(9), [0.2, -1., 0.5]),
            (Some(0), [-0.2, 0., 0.]),
            (Some(11), [-0.2, -1., 0.]),
            (Some(12), [-0.2, -1., 0.5]),
            (Some(1), [0., 3., 0.]),
            (Some(14), [0., 4., 0.]),
            (Some(14), [1., 3., 0.]),
        ]
        .into_iter()
        .map(|(parent, rest_position)| Joint {
            parent,
            rest_position,
        })
        .collect()
    }
    fn seeds() -> [(usize, usize); 4] {
        [(2, 2), (5, 5), (8, 8), (11, 11)]
    }
    #[test]
    fn arbitrary_reflection_scale_and_accessory_preservation() {
        let s = graph();
        let t = s
            .iter()
            .map(|j| Joint {
                parent: j.parent,
                rest_position: [
                    -2. * j.rest_position[0] + 4.,
                    2. * j.rest_position[1] - 3.,
                    2. * j.rest_position[2] + 2.,
                ],
            })
            .collect::<Vec<_>>();
        let mut motion = vec![0.; t.len()];
        motion[16] = 2.;
        motion[4] = 0.7;
        let r = discover(&s, &t, ROLES, &seeds(), None, Some(&motion)).unwrap();
        assert_eq!(r.proposals.len(), 6);
        assert!(r.refusals.is_empty());
        assert_eq!(r.outside_proposed_paths, [16]);
        assert_eq!(
            r.frame_candidate.as_ref().unwrap().parity,
            Parity::Reflected
        );
        assert!(r.frame_candidate.unwrap().requires_confirmation);
        let arm = r.proposals.iter().find(|p| p.role == Role::UpperA).unwrap();
        assert_eq!(arm.target.joints, [2, 3, 4]);
        assert_eq!(arm.target.max_motion_radians, Some(0.7));
        assert_eq!(arm.target.arc.first(), Some(&0.));
        assert_eq!(arm.target.arc.last(), Some(&1.));
        assert!((arm.length_ratio - 2.).abs() < 1e-12);
    }
    #[test]
    fn competing_axial_and_crossed_interior_refuse() {
        let s = graph();
        let mut t = s.clone();
        t.push(Joint {
            parent: Some(14),
            rest_position: [0.1, 4., 0.],
        });
        let r = discover(&s, &t, ROLES, &seeds(), None, None).unwrap();
        assert!(r
            .refusals
            .contains(&(Role::UpperAxial, Refusal::AmbiguousAxial)));
        assert!(!r.proposals.iter().any(|p| p.role == Role::UpperAxial));
        let mut a = seeds().to_vec();
        a.extend([(3, 4), (4, 3)]);
        let r = discover(&s, &s, ROLES, &a, None, None).unwrap();
        assert!(r
            .refusals
            .contains(&(Role::UpperA, Refusal::ConflictingAnchor)));
    }
    #[test]
    fn missing_or_duplicate_roots_and_invalid_motion() {
        let s = graph();
        assert!(discover(&s, &s, ROLES, &[(2, 2)], None, None)
            .unwrap()
            .proposals
            .is_empty());
        assert_eq!(
            discover(
                &s,
                &s,
                SourceRoles {
                    lower: [2, 11],
                    ..ROLES
                },
                &seeds(),
                None,
                None
            ),
            Err(Error::InvalidRoles)
        );
        assert_eq!(
            discover(&s, &s, ROLES, &seeds(), None, Some(&[0.])),
            Err(Error::InvalidMotion)
        );
        let mut a = seeds().to_vec();
        a.push((3, 2));
        assert_eq!(
            discover(&s, &s, ROLES, &a, None, None),
            Err(Error::InvalidAnchors(AnchorError::AmbiguousAnchor))
        );
    }
}
