//! Optional, model-independent correspondence suggestions BETWEEN confirmed
//! functional anchors. The caller owns explicit user confirmation. Neither
//! bone names nor the number of fingers, claws, tentacles, etc. are assumed.
//! Unmatched intermediate joints are allowed; no suggestion crosses anchors.
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug)]
pub struct Joint {
    pub parent: Option<usize>,
    pub rest_position: [f64; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    InteriorArc,
    OpenEndpoint,
    BilateralHub,
    MirroredCounterpart,
    AxialInterior,
    AxialBranchStart,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub source: usize,
    pub target: usize,
    /// Difference between normalized cumulative bind-space chain lengths.
    /// This is a geometric mismatch, NOT a calibrated probability.
    pub arc_error: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidGraph,
    InvalidAnchor,
    AmbiguousAnchor,
}

fn validate(graph: &[Joint]) -> Result<(), Error> {
    if graph.is_empty() || graph.len() > 4096 {
        return Err(Error::InvalidGraph);
    }
    for (i, j) in graph.iter().enumerate() {
        // This contract deliberately uses parent-first source/target order,
        // already guaranteed by native retarget admission.
        if j.parent.is_some_and(|p| p >= i) || !j.rest_position.iter().all(|v| v.is_finite()) {
            return Err(Error::InvalidGraph);
        }
    }
    Ok(())
}

fn anchor_path(graph: &[Joint], mapped: &BTreeMap<usize, usize>, end: usize) -> Option<Vec<usize>> {
    let mut path = vec![end];
    let mut parent = graph[end].parent;
    while let Some(p) = parent {
        path.push(p);
        if mapped.contains_key(&p) {
            path.reverse();
            return Some(path);
        }
        parent = graph[p].parent;
    }
    None
}

fn arc(graph: &[Joint], path: &[usize]) -> Option<Vec<(usize, f64)>> {
    let mut length = 0.;
    let mut result = vec![(path[0], 0.)];
    for pair in path.windows(2) {
        let a = graph[pair[0]].rest_position;
        let b = graph[pair[1]].rest_position;
        let distance = a
            .iter()
            .zip(b)
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f64>()
            .sqrt();
        // Coincident helpers do not have a geometrically distinguishable
        // location. Do not rank them via index or silently pick one.
        if !distance.is_finite() || distance <= 1e-10 {
            return None;
        }
        length += distance;
        result.push((pair[1], length));
    }
    if !length.is_finite() || length <= 1e-10 {
        return None;
    }
    for (_, value) in &mut result {
        *value /= length;
    }
    Some(result)
}

/// Explicit authored-motion association; stable caller-owned identity,
/// source clip digest, immutable target receipt, and actual local-motion
/// measurements must be authenticated by the application before use.
/// The planner has no authority to infer anatomy or select a donor.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewedArcDrive {
    pub target: usize,
    pub source_first: usize,
    pub source_last: usize,
    pub blend: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewedArcPlan {
    pub source: Vec<(usize, f64)>,
    pub target: Vec<(usize, f64)>,
    pub drives: Vec<ReviewedArcDrive>,
    pub max_authored_source_excursion_radians: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewedArcError {
    InvalidGraph,
    InvalidPath,
    DegenerateArc,
    ConflictingAnchors,
    UnknownSourceMotion,
    InvalidSourceMotion,
    NoAuthoredSourceMotion,
}
fn explicit_arc(graph: &[Joint], path: &[usize]) -> Result<Vec<(usize, f64)>, ReviewedArcError> {
    validate(graph).map_err(|_| ReviewedArcError::InvalidGraph)?;
    if path.len()<2 || path.len()>graph.len() || path.iter().any(|&i|i>=graph.len())
        || path.windows(2).any(|p|graph[p[1]].parent!=Some(p[0]))
    {
        return Err(ReviewedArcError::InvalidPath);
    }
    let arc=arc(graph,path).ok_or(ReviewedArcError::DegenerateArc)?;
    if arc.first().is_none_or(|p|p.1!=0.) || arc.last().is_none_or(|p|p.1!=1.)
        || arc.windows(2).any(|p|p[0].1>=p[1].1)
    {
        return Err(ReviewedArcError::DegenerateArc);
    }
    Ok(arc)
}
/// The exact adaptive-retarget arc-knot policy generalized to explicitly
/// reviewed parent→child paths, without Human functional role restrictions.
/// Endpoints and existing ordered anchors are hard knots; intermediate target
/// samples interpolate adjacent source normalized rest-arc coordinates.
/// No midpoint/index shortcut, crossing, extrapolation or source animation
/// evaluation. Source excursion is measured from actual local rotation keys,
/// not inherited body motion or track presence. Unknown/no motion refuses.
pub fn review_authored_arc(
    source_graph: &[Joint], source_path: &[usize],
    target_graph: &[Joint], target_path: &[usize],
    confirmed_pairs: &[(usize,usize)],
    source_local_excursion_radians: &[Option<f64>],
    minimum_reviewed_excursion_radians: f64,
)->Result<ReviewedArcPlan,ReviewedArcError>{
    let source=explicit_arc(source_graph,source_path)?;
    let target=explicit_arc(target_graph,target_path)?;
    if source_local_excursion_radians.len()!=source_graph.len()
        || !minimum_reviewed_excursion_radians.is_finite()
        || !(0. ..=std::f64::consts::PI).contains(&minimum_reviewed_excursion_radians)
    {return Err(ReviewedArcError::InvalidSourceMotion);}
    let mut max_authored_source_excursion_radians: f64=0.;
    for &i in source_path{
        let v=source_local_excursion_radians[i].ok_or(ReviewedArcError::UnknownSourceMotion)?;
        if !v.is_finite() || !(0. ..=std::f64::consts::PI).contains(&v){
            return Err(ReviewedArcError::InvalidSourceMotion);
        }
        max_authored_source_excursion_radians=max_authored_source_excursion_radians.max(v);
    }
    if max_authored_source_excursion_radians<=minimum_reviewed_excursion_radians{
        return Err(ReviewedArcError::NoAuthoredSourceMotion);
    }
    // Same hard-knot interpolation policy as legacy adaptive bake's
    // build_drives, expressed independently of the host's Role enum.
    let mut knots=BTreeMap::from([(0usize,0usize),(target.len()-1,source.len()-1)]);
    for &(ti,si) in confirmed_pairs{
        if ti>=target_graph.len() || si>=source_graph.len(){
            return Err(ReviewedArcError::ConflictingAnchors);
        }
        match (target_path.iter().position(|&i|i==ti),source_path.iter().position(|&i|i==si)){
            (None,None)=>{},
            (Some(t),Some(s))=>{
                if knots.insert(t,s).is_some_and(|old|old!=s){
                    return Err(ReviewedArcError::ConflictingAnchors);
                }
            }
            _=>return Err(ReviewedArcError::ConflictingAnchors),
        }
    }
    let knots=knots.into_iter().collect::<Vec<_>>();
    if knots.windows(2).any(|p|p[0].1>=p[1].1){
        return Err(ReviewedArcError::ConflictingAnchors);
    }
    let mut drives=Vec::with_capacity(target.len());
    for (i,&(j,arc)) in target.iter().enumerate(){
        let (first,last,blend)=if let Some(&(_,s))=knots.iter().find(|&&(t,_)|t==i){
            (s,s,0.)
        }else{
            let [(t0,s0),(t1,s1)]=knots.windows(2).find(|p|p[0].0<i&&i<p[1].0)
                .ok_or(ReviewedArcError::ConflictingAnchors)? else{
                return Err(ReviewedArcError::ConflictingAnchors);
            };
            let t=(arc-target[*t0].1)/(target[*t1].1-target[*t0].1);
            let ss=source[*s0].1+t*(source[*s1].1-source[*s0].1);
            let k=source[*s0..=*s1].partition_point(|&(_,v)|v<ss)+*s0;
            if k<=*s0{(*s0,*s0,0.)}else if k>*s1{(*s1,*s1,0.)}else{
                let b=((ss-source[k-1].1)/(source[k].1-source[k-1].1)).clamp(0.,1.);
                (k-1,k,b)
            }
        };
        drives.push(ReviewedArcDrive{target:j,source_first:source[first].0,source_last:source[last].0,blend});
    }
    Ok(ReviewedArcPlan{source,target,drives,max_authored_source_excursion_radians})
}

#[cfg(test)]
mod reviewed_arc_tests{
    use super::*;
    fn chain(x:&[f64])->Vec<Joint>{
        x.iter().enumerate().map(|(i,&x)|Joint{parent:i.checked_sub(1),rest_position:[x,0.,0.]}).collect()
    }
    #[test]
    fn two_segments_to_five_stations_with_measured_motion(){
        let s=chain(&[0.,1.,3.]);let t=chain(&[0.,0.5,1.5,2.,4.]);
        let plan=review_authored_arc(&s,&[0,1,2],&t,&[0,1,2,3,4],&[],
            &[Some(0.),Some(0.1),Some(0.2)],1e-6).unwrap();
        assert_eq!(plan.drives[0],ReviewedArcDrive{target:0,source_first:0,source_last:0,blend:0.});
        assert_eq!(plan.drives[4],ReviewedArcDrive{target:4,source_first:2,source_last:2,blend:0.});
        assert_eq!((plan.drives[1].source_first,plan.drives[1].source_last),(0,1));
        assert!((plan.drives[1].blend-0.375).abs()<1e-12);
        assert_eq!((plan.drives[2].source_first,plan.drives[2].source_last),(1,2));
        assert!((plan.drives[2].blend-0.0625).abs()<1e-12);
        let anchored=review_authored_arc(&s,&[0,1,2],&t,&[0,1,2,3,4],&[(2,1)],
            &[Some(0.),Some(0.1),Some(0.2)],1e-6).unwrap();
        assert_eq!(anchored.drives[2],ReviewedArcDrive{target:2,source_first:1,source_last:1,blend:0.});
    }
    #[test]
    fn refuses_unknown_static_and_crossed_source_without_fallback(){
        let s=chain(&[0.,1.,3.]);let t=chain(&[0.,1.,2.,3.,4.]);
        let input=|pairs:&[(usize,usize)],motion:&[Option<f64>]|review_authored_arc(&s,&[0,1,2],&t,&[0,1,2,3,4],pairs,motion,1e-6);
        assert_eq!(input(&[],&[Some(0.),None,Some(0.1)]),Err(ReviewedArcError::UnknownSourceMotion));
        assert_eq!(input(&[],&[Some(0.);3]),Err(ReviewedArcError::NoAuthoredSourceMotion));
        assert_eq!(input(&[(1,2)],&[Some(0.),Some(0.1),Some(0.2)]),Err(ReviewedArcError::ConflictingAnchors));
        assert_eq!(review_authored_arc(&s,&[0,2],&t,&[0,1,2,3,4],&[],&[Some(0.1);3],1e-6),Err(ReviewedArcError::InvalidPath));
    }
}

fn nearest(positions: &[(usize, f64)], value: f64) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64)> = None;
    let mut second_error = f64::INFINITY;
    for &(i, x) in positions {
        let error = (x - value).abs();
        if best.is_none_or(|b| error < b.1) {
            if let Some(b) = best {
                second_error = b.1;
            }
            best = Some((i, error));
        } else {
            second_error = second_error.min(error);
        }
    }
    let best = best?;
    if best.1 > 0.18 || second_error - best.1 < 0.035 {
        None
    } else {
        Some(best)
    }
}

/// Ordered, deterministic proposals for unmapped joints. Anchors are (target,
/// source) pairs; they must be one-to-one. The nearest preceding confirmed
/// anchor on both hierarchies must be the same pair. A conflicting branch,
/// missing anchor or degenerate chain produces no proposal.
pub fn suggest_between_anchors(
    source: &[Joint],
    target: &[Joint],
    anchors: &[(usize, usize)],
) -> Result<Vec<Suggestion>, Error> {
    validate(source)?;
    validate(target)?;
    let mut target_anchors = BTreeMap::new();
    let mut source_anchors = BTreeMap::new();
    for &(t, s) in anchors {
        if t >= target.len() || s >= source.len() {
            return Err(Error::InvalidAnchor);
        }
        if target_anchors.insert(t, s).is_some() || source_anchors.insert(s, t).is_some() {
            return Err(Error::AmbiguousAnchor);
        }
    }
    let mut proposals = Vec::new();
    for (&t, &s) in &target_anchors {
        let Some(tp) = anchor_path(target, &target_anchors, t) else {
            continue;
        };
        let Some(sp) = anchor_path(source, &source_anchors, s) else {
            continue;
        };
        if target_anchors.get(&tp[0]) != Some(&sp[0]) || tp.len() < 3 || sp.len() < 3 {
            continue;
        }
        let (Some(ta), Some(sa)) = (arc(target, &tp), arc(source, &sp)) else {
            continue;
        };
        let (ta, sa) = (&ta[1..ta.len() - 1], &sa[1..sa.len() - 1]);
        for &(ti, tv) in ta {
            let Some((si, error)) = nearest(sa, tv) else {
                continue;
            };
            let Some((_, sv)) = sa.iter().find(|(i, _)| *i == si) else {
                continue;
            };
            if nearest(ta, *sv).is_some_and(|(best, _)| best == ti) {
                proposals.push(Suggestion {
                    kind: SuggestionKind::InteriorArc,
                    source: si,
                    target: ti,
                    arc_error: error,
                });
            }
        }
    }
    // Shared upstream paths can appear in more than one anchor interval.
    // Repeated identical suggestions are fine; contradictory ones are not.
    let mut by_target: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut by_source: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for p in &proposals {
        by_target.entry(p.target).or_default().insert(p.source);
        by_source.entry(p.source).or_default().insert(p.target);
    }
    proposals.retain(|p| by_target[&p.target].len() == 1 && by_source[&p.source].len() == 1);
    proposals.sort_by(|a, b| {
        (a.target, a.source)
            .cmp(&(b.target, b.source))
            .then(a.arc_error.total_cmp(&b.arc_error))
    });
    proposals.dedup_by_key(|p| (p.target, p.source));
    Ok(proposals)
}

/// First-stage assistance from a mapped start joint. Follow the unambiguous
/// single-child path until the next fork or leaf, without assuming matching
/// joint counts, bone names, or that a hand must have fingers. The endpoint
/// is a topology-only candidate, not an anatomically verified assignment.
/// If either path encounters an already assigned joint, it is closed and is
/// handled by suggest_between_anchors instead. Branch choices require review.
pub fn suggest_from_anchors(
    source: &[Joint],
    target: &[Joint],
    anchors: &[(usize, usize)],
) -> Result<Vec<Suggestion>, Error> {
    let mut result = suggest_between_anchors(source, target, anchors)?;
    let source_assigned: BTreeSet<_> = anchors.iter().map(|p| p.1).collect();
    let target_assigned: BTreeSet<_> = anchors.iter().map(|p| p.0).collect();
    fn children(graph: &[Joint]) -> Vec<Vec<usize>> {
        let mut result = vec![vec![]; graph.len()];
        for (i, j) in graph.iter().enumerate() {
            if let Some(p) = j.parent {
                result[p].push(i);
            }
        }
        result
    }
    fn end(children: &[Vec<usize>], assigned: &BTreeSet<usize>, start: usize) -> Option<usize> {
        let mut at = start;
        while let [child] = children[at].as_slice() {
            if assigned.contains(child) {
                return None;
            }
            at = *child;
        }
        (at != start).then_some(at)
    }
    let sc = children(source);
    let tc = children(target);
    for &(t, s) in anchors {
        let (Some(tip_t), Some(tip_s)) =
            (end(&tc, &target_assigned, t), end(&sc, &source_assigned, s))
        else {
            continue;
        };
        if !result
            .iter()
            .any(|r| r.source == tip_s || r.target == tip_t)
        {
            result.push(Suggestion {
                kind: SuggestionKind::OpenEndpoint,
                source: tip_s,
                target: tip_t,
                arc_error: 0.,
            });
        }
    }
    // A tree's unique-child paths cannot converge from different starts,
    // but sorting still keeps the review order stable.
    result.sort_by_key(|r| (r.target, r.source));
    Ok(result)
}
/// A differing nearest mapped ancestor is a relationship to review, not
/// proof of a bad map: a bipedal source hip may legitimately be attached to a
/// different torso joint in an adapted target. Never alter the user's pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AncestorDifference {
    pub target: usize,
    pub source: usize,
    pub target_ancestor: Option<usize>,
    pub source_for_target_ancestor: Option<usize>,
    pub source_ancestor: Option<usize>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappingReview {
    pub ancestry: Vec<AncestorDifference>,
    /// Manual legacy mapping allows source reuse. Report it rather than
    /// pretending a one-to-one inferred chain is valid.
    pub reused_sources: Vec<usize>,
    pub unmapped_targets: usize,
    pub unused_sources: usize,
}
pub fn review_mapping(
    source: &[Joint],
    target: &[Joint],
    pairs: &[(usize, usize)],
) -> Result<MappingReview, Error> {
    validate(source)?;
    validate(target)?;
    let mut target_to_source = BTreeMap::new();
    let mut source_counts = BTreeMap::<usize, usize>::new();
    for &(t, s) in pairs {
        if t >= target.len() || s >= source.len() {
            return Err(Error::InvalidAnchor);
        }
        if target_to_source.insert(t, s).is_some() {
            return Err(Error::AmbiguousAnchor);
        }
        *source_counts.entry(s).or_default() += 1;
    }
    // Parent-first linear scan: skip any number of unassigned accessory or
    // helper joints when identifying the closest confirmed ancestor.
    fn nearest(graph: &[Joint], mapped: &BTreeSet<usize>) -> Vec<Option<usize>> {
        let mut nearest = vec![None; graph.len()];
        for (i, joint) in graph.iter().enumerate() {
            if let Some(p) = joint.parent {
                nearest[i] = if mapped.contains(&p) {
                    Some(p)
                } else {
                    nearest[p]
                };
            }
        }
        nearest
    }
    let sn = nearest(source, &source_counts.keys().copied().collect());
    let tn = nearest(target, &target_to_source.keys().copied().collect());
    let ancestry = target_to_source
        .iter()
        .filter_map(|(&t, &s)| {
            let target_ancestor = tn[t];
            let source_for_target_ancestor = target_ancestor.map(|i| target_to_source[&i]);
            let source_ancestor = sn[s];
            (source_for_target_ancestor != source_ancestor).then_some(AncestorDifference {
                target: t,
                source: s,
                target_ancestor,
                source_for_target_ancestor,
                source_ancestor,
            })
        })
        .collect();
    Ok(MappingReview {
        ancestry,
        reused_sources: source_counts
            .iter()
            .filter_map(|(&s, &count)| (count > 1).then_some(s))
            .collect(),
        unmapped_targets: target.len() - target_to_source.len(),
        unused_sources: source.len() - source_counts.len(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn chain(x: &[f64]) -> Vec<Joint> {
        x.iter()
            .enumerate()
            .map(|(i, x)| Joint {
                parent: i.checked_sub(1),
                rest_position: [*x, 0., 0.],
            })
            .collect()
    }
    #[test]
    fn report_relationship_changes_without_rejecting_adapted_anatomy() {
        let source = chain(&[0., 2., 4., 6.]);
        // Extra helper between matched joints and a branch on a different
        // mapped parent: don't conflate the two cases.
        let mut target = chain(&[0., 1., 2., 4., 6.]);
        target[4].parent = Some(0);
        let review = review_mapping(&source, &target, &[(0, 0), (2, 1), (3, 2), (4, 3)]).unwrap();
        assert_eq!(review.unmapped_targets, 1);
        assert_eq!(review.unused_sources, 0);
        assert_eq!(
            review.ancestry,
            vec![AncestorDifference {
                target: 4,
                source: 3,
                target_ancestor: Some(0),
                source_for_target_ancestor: Some(0),
                source_ancestor: Some(2)
            }]
        );
        assert!(review.reused_sources.is_empty());
        let reused = review_mapping(&source, &target, &[(0, 0), (2, 1), (3, 1)]).unwrap();
        assert_eq!(reused.reused_sources, vec![1]);
        assert_eq!(reused.unused_sources, 2);
        assert_eq!(
            review_mapping(&source, &target, &[(0, 0), (0, 1)]),
            Err(Error::AmbiguousAnchor)
        );
        assert_eq!(
            review_mapping(&source, &target, &[(5, 0)]),
            Err(Error::InvalidAnchor)
        );
    }
    #[test]
    fn longer_flipper_or_claw_chain_leaves_extra_joint_unmatched() {
        let source = chain(&[0., 4., 7., 10.]);
        let target = chain(&[0., 1., 4., 7., 10.]);
        let out = suggest_between_anchors(&source, &target, &[(0, 0), (4, 3)]).unwrap();
        assert_eq!(
            out.iter().map(|p| (p.target, p.source)).collect::<Vec<_>>(),
            vec![(2, 1), (3, 2)]
        );
        // No fingers demanded from the target.
        let claw = chain(&[0., 4., 10.]);
        assert_eq!(
            suggest_between_anchors(&source, &claw, &[(0, 0), (2, 3)]).unwrap()[0].source,
            1
        );
    }
    #[test]
    fn scaled_different_axis_chain_is_geometry_independent() {
        let source = chain(&[0., 4., 10.]);
        let mut target = chain(&[0., 8., 20.]);
        for j in &mut target {
            j.rest_position = [9., -j.rest_position[0], 2.];
        }
        let out = suggest_between_anchors(&source, &target, &[(0, 0), (2, 2)]).unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].arc_error < 1e-10);
    }
    #[test]
    fn no_guess_between_equal_candidates_or_coincident_helpers() {
        let source = chain(&[0., 5., 10.]);
        let target = chain(&[0., 4., 6., 10.]);
        assert!(suggest_between_anchors(&source, &target, &[(0, 0), (3, 2)])
            .unwrap()
            .is_empty());
        let target = chain(&[0., 4., 4., 10.]);
        assert!(suggest_between_anchors(&source, &target, &[(0, 0), (3, 2)])
            .unwrap()
            .is_empty());
    }
    #[test]
    fn open_anchor_can_suggest_claw_endpoint_without_guessing_fingers() {
        let mut source = chain(&[0., 4., 7., 10.]);
        // Source hand forks into two fingers. The destination has a single
        // claw tip and extra intermediates; neither finger gets a mapping.
        source.push(Joint {
            parent: Some(3),
            rest_position: [11., 1., 0.],
        });
        source.push(Joint {
            parent: Some(3),
            rest_position: [11., -1., 0.],
        });
        let target = chain(&[0., 2., 4., 7., 10.]);
        let out = suggest_from_anchors(&source, &target, &[(0, 0)]).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].target, out[0].source, out[0].kind),
            (4, 3, SuggestionKind::OpenEndpoint)
        );
        let out = suggest_from_anchors(&source, &target, &[(0, 0), (4, 3)]).unwrap();
        assert_eq!(
            out.iter().map(|p| (p.target, p.source)).collect::<Vec<_>>(),
            vec![(2, 1), (3, 2)]
        );
        assert!(out.iter().all(|p| p.kind == SuggestionKind::InteriorArc));
        // A fork at the original anchor is genuinely ambiguous: no guess.
        let mut fork = target.clone();
        fork.push(Joint {
            parent: Some(0),
            rest_position: [-3., 0., 0.],
        });
        assert!(suggest_from_anchors(&source, &fork, &[(0, 0)])
            .unwrap()
            .is_empty());
    }
    #[test]
    fn conflicting_or_noncorresponding_anchor_paths_do_not_mutate() {
        let source = chain(&[0., 3., 6., 10.]);
        let target = chain(&[0., 3., 6., 10.]);
        assert_eq!(
            suggest_between_anchors(&source, &target, &[(0, 0), (2, 0)]),
            Err(Error::AmbiguousAnchor)
        );
        assert!(suggest_between_anchors(&source, &target, &[(0, 3), (3, 0)])
            .unwrap()
            .is_empty());
        assert!(suggest_between_anchors(&source, &target, &[(0, 0)])
            .unwrap()
            .is_empty());
    }
}
