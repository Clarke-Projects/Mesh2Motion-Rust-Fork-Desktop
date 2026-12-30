//! Explicit adaptive chain bake route. It consumes reviewed stable paths and
//! a separately confirmed anatomical registration; no target-name anatomy,
//! guessed parity, automatic mapping, mesh mutation or legacy fallback.
use super::{normalize, pose, Clip, NativeRetarget, RetargetBake};
use m2m_document::{AnimationProperty, Interpolation};
use m2m_glb_animation_export::{PreparedClip, PreparedTrack};
use m2m_remix::{Property, RigBinding, SourceClip, Track, TrackMode, ValidatedSource};
use m2m_retarget_map::{
    adaptive_delta::{FrameEvidence, Parity, Registration},
    functional_chains::{Boundary, Path, Role},
    retarget_pose::Pose,
    retarget_quat::{quat_invert, quat_mul},
    retarget_transform::Transform,
    GraphMapping, MappingType,
};
use m2m_rig_catalog::SkeletonType;
use m2m_scene::{
    affine_polar::{local_rotation_matrix_for_world_polar, proper_polar_matrix},
    local_trs_for_world, Affine64, RepresentableTrs,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Q = [f64; 4];
/// These opt-in routes do not establish whole-body anatomical correctness.
/// Selected-only rest-holds unselected joints. Override preserves the exact
/// raw qualified Human legacy locals on every unselected joint, not a
/// claim that the legacy mapping drove every accepted correspondence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdaptiveScope {
    SelectedChainsOnly,
    SelectedChainOverrideExistingMappedMotion,
}
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveChainSelection {
    pub role: Role,
    /// Full ordered stable joint IDs, exactly as the current review.
    pub source_ids: Vec<String>,
    pub target_ids: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfirmedAnatomicalFrame {
    pub source: FrameEvidence,
    pub target: FrameEvidence,
    /// Explicitly checked by caller from independent anatomy observations.
    pub expected_parity: Parity,
    pub independently_confirmed: bool,
}
pub type AdaptiveSelectionRef<'a> = (
    &'a [AdaptiveChainSelection],
    AdaptiveScope,
    ConfirmedAnatomicalFrame,
);
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveDrivenJoint {
    pub role: Role,
    pub target_id: String,
    pub source_first_id: String,
    pub source_last_id: String,
    pub arc_fraction: f64,
}
/// An exact legacy local track was preserved, but its world transform may
/// change through an explicitly selected ancestor. Scheduled means route
/// structure, not measured nonzero animation or correct anatomy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdaptiveLegacyLocal {
    pub target_id: String,
    pub mapped: bool,
    pub legacy_rotation_scheduled: bool,
    pub legacy_translation_scheduled: bool,
    pub selected_ancestor: Option<String>,
}
#[derive(Clone, Debug)]
struct Drive {
    role: Role,
    target: usize,
    first: usize,
    last: usize,
    blend: f64,
}
#[derive(Clone)]
pub(super) struct AdaptivePolicy {
    target_fingerprint: String,
    source_fingerprint: String,
    mapping: GraphMapping,
    selections: Vec<AdaptiveChainSelection>,
    scope: AdaptiveScope,
    frame: ConfirmedAnatomicalFrame,
    registration: Registration,
    drives: Vec<Drive>,
}
impl AdaptivePolicy {
    fn current(&self, owner: &NativeRetarget) -> bool {
        self.target_fingerprint == owner.trusted.rig.fingerprint
            && self.source_fingerprint == owner.source_fingerprint
            && self.mapping == owner.mapping
            && owner.source_family == SkeletonType::Human
            && owner.mapping.kind != MappingType::Mesh2Motion
            && !owner.mapping.report.pairs.is_empty()
    }
}
// Source/renderer locals are finite TRS. Keep original signed scale and
// translations; only selected proper world orientation is constrained.
// The output check covers Float32 serialization error, not an allowance
// to ignore anisotropic scale/shear in hierarchical affine composition.
const LOCAL_QUAT_ROUNDING: f64 = 1e-6;
const SERIALIZED_POLAR_EPS: f64 = 1e-5;
const MAX_ADAPTIVE_POLAR_CALLS: usize = 500_000;
fn local_affine(t: &Transform) -> Result<Affine64, String> {
    if t.scl.iter().any(|v| !v.is_finite() || *v == 0.) || t.pos.iter().any(|v| !v.is_finite()) {
        return Err("Adaptive local TRS has nonfinite or zero scale/translation".into());
    }
    let q = normalize(t.rot)?;
    let norm_error = t
        .rot
        .iter()
        .zip(q)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max);
    if norm_error > LOCAL_QUAT_ROUNDING {
        return Err("Adaptive local TRS requires unit rotation".into());
    }
    // Actual serialized Float32 quaternion is used in the same R(q)*S
    // formula as the renderer, preserving its bounded rounding.
    let a = RepresentableTrs {
        translation: t.pos,
        rotation: t.rot,
        scale: t.scl,
    }
    .affine();
    if !a.finite() {
        return Err("Adaptive local affine overflow".into());
    }
    Ok(a)
}
fn compose_world(parent: Affine64, local: &Transform) -> Result<Affine64, String> {
    let a = parent.compose(local_affine(local)?);
    if !a.finite() {
        return Err("Adaptive world affine overflow".into());
    }
    Ok(a)
}
fn root_affine(p: &Pose) -> Result<Affine64, String> {
    compose_world(local_affine(&p.root_offset)?, &p.pose_offset)
}
fn parent_affine(root: Affine64, world: &[Affine64], pindex: i32) -> Result<Affine64, String> {
    if pindex == -1 {
        Ok(root)
    } else {
        world
            .get(pindex as usize)
            .copied()
            .ok_or("Adaptive invalid/non-parent-first affine hierarchy".into())
    }
}
pub(super) fn affine_worlds(p: &Pose) -> Result<Vec<Affine64>, String> {
    let root = root_affine(p)?;
    let mut worlds = Vec::with_capacity(p.joints.len());
    for (i, j) in p.joints.iter().enumerate() {
        let parent = parent_affine(root, &worlds, j.pindex)?;
        worlds.push(
            compose_world(parent, &j.local)
                .map_err(|e| format!("Adaptive joint {i} ({}): {e}", j.name))?,
        );
    }
    Ok(worlds)
}
fn proper_quat(r: Affine64) -> Result<Q, String> {
    local_trs_for_world(Affine64::IDENTITY, r, [1.; 3])
        .map(|t| t.rotation)
        .map_err(|e| format!("Adaptive proper orientation quaternion: {e:?}"))
}
fn polar_quat(a: Affine64) -> Result<Q, String> {
    proper_quat(proper_polar_matrix(a).map_err(|e| format!("Adaptive world polar: {e:?}"))?)
}
fn rotation_affine(q: Q) -> Affine64 {
    RepresentableTrs {
        translation: [0.; 3],
        rotation: q,
        scale: [1.; 3],
    }
    .affine()
}
fn local_for_polar(parent: Affine64, desired: Affine64, scale: [f64; 3]) -> Result<Q, String> {
    proper_quat(
        local_rotation_matrix_for_world_polar(parent, desired, scale)
            .map_err(|e| format!("Adaptive fixed-scale local polar solve: {e:?}"))?,
    )
}
fn verify_output_orientation(world: Affine64, desired: Affine64) -> Result<(), String> {
    let actual = proper_polar_matrix(world)
        .map_err(|e| format!("Adaptive serialized world polar: {e:?}"))?;
    if actual.max_abs_difference(desired) > SERIALIZED_POLAR_EPS {
        return Err(
            "Adaptive serialized local rotation exceeds Float32 world-polar residual budget".into(),
        );
    }
    Ok(())
}
fn slerp(a: Q, b: Q, t: f64) -> Result<Q, String> {
    if !t.is_finite() || !(0. ..=1.).contains(&t) {
        return Err("Invalid adaptive arc weight".into());
    }
    let a = normalize(a)?;
    let mut b = normalize(b)?;
    let mut dot = a.into_iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    if dot < 0. {
        b = b.map(|v| -v);
        dot = -dot;
    }
    if t == 0. {
        return Ok(a);
    }
    if t == 1. {
        return Ok(b);
    }
    if dot > 0.9995 {
        return normalize(std::array::from_fn(|i| a[i] + t * (b[i] - a[i])));
    }
    let theta = dot.clamp(-1., 1.).acos();
    let den = theta.sin();
    if den <= 0. || !den.is_finite() {
        return Err("Ambiguous adaptive quaternion interpolation".into());
    }
    normalize(std::array::from_fn(|i| {
        ((1. - t) * theta).sin() / den * a[i] + (t * theta).sin() / den * b[i]
    }))
}
fn ordered_path(p: &Path, graph: &[m2m_retarget_map::adaptive_chain::Joint]) -> bool {
    p.joints.len() >= 2
        && p.joints.len() == p.arc.len()
        && p.joints.iter().all(|&i| i < graph.len())
        && p.joints
            .windows(2)
            .all(|e| graph[e[1]].parent == Some(e[0]))
        && p.arc.first() == Some(&0.)
        && p.arc.last() == Some(&1.)
        && p.arc.iter().all(|v| v.is_finite())
        && p.arc.windows(2).all(|e| e[1] >= e[0])
        && p.boundary != Boundary::TopologyConflict
}
/// Confirmed endpoints and all already accepted interior map pairs become
/// hard arc knots. Extra joints interpolate ONLY between ordered adjacent
/// knots; no extrapolation, crossing or replacement of a user's map.
fn build_drives(
    source: &Path,
    target: &Path,
    role: Role,
    pairs: &[(usize, usize)],
) -> Result<Vec<Drive>, String> {
    let mut knots = BTreeMap::from([
        (0usize, 0usize),
        (target.joints.len() - 1, source.joints.len() - 1),
    ]);
    for &(ti, si) in pairs {
        match (
            target.joints.iter().position(|&i| i == ti),
            source.joints.iter().position(|&i| i == si),
        ) {
            (None, None) => {}
            (Some(t), Some(s)) => {
                if knots.insert(t, s).is_some_and(|old| old != s) {
                    return Err("Confirmed mapping conflicts with selected chain endpoint".into());
                }
            }
            _ => return Err("Confirmed mapping crosses selected chain".into()),
        }
    }
    let knots = knots.into_iter().collect::<Vec<_>>();
    if knots.windows(2).any(|p| {
        p[0].1 >= p[1].1
            || target.arc[p[0].0] >= target.arc[p[1].0]
            || source.arc[p[0].1] >= source.arc[p[1].1]
    }) {
        return Err("Ambiguous crossed or coincident chain anchors".into());
    }
    // Coincident *source* coordinates cannot identify an orientation sample.
    if source.arc.windows(2).any(|e| e[1] <= e[0]) {
        return Err("Coincident source arc coordinates require separate review".into());
    }
    let mut out = Vec::with_capacity(target.joints.len());
    for (i, &j) in target.joints.iter().enumerate() {
        let (first, last, blend) = if let Some(&(_, s)) = knots.iter().find(|&&(t, _)| t == i) {
            (s, s, 0.)
        } else {
            let [(t0, s0), (t1, s1)] = knots
                .windows(2)
                .find(|p| p[0].0 < i && i < p[1].0)
                .ok_or("Missing arc interval")?
            else {
                return Err("Invalid arc interval".into());
            };
            let t = (target.arc[i] - target.arc[*t0]) / (target.arc[*t1] - target.arc[*t0]);
            let ss = source.arc[*s0] + t * (source.arc[*s1] - source.arc[*s0]);
            let k = source.arc[*s0..=*s1].partition_point(|&v| v < ss) + *s0;
            if k <= *s0 {
                (*s0, *s0, 0.)
            } else if k > *s1 {
                (*s1, *s1, 0.)
            } else {
                let b =
                    ((ss - source.arc[k - 1]) / (source.arc[k] - source.arc[k - 1])).clamp(0., 1.);
                (k - 1, k, b)
            }
        };
        out.push(Drive {
            role,
            target: j,
            first: source.joints[first],
            last: source.joints[last],
            blend,
        });
    }
    Ok(out)
}
/// Consume the actual unmodified legacy bake. Refuse any structural
/// disagreement between export and sampler copies before moving its vectors.
/// Exact f32 values of every nonselected row survive the override.
fn bits_equal(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}
fn take_legacy_rows(
    base: RetargetBake,
    owner: &NativeRetarget,
    times: &[f32],
    driven: &BTreeSet<usize>,
) -> Result<Vec<[Track; 2]>, String> {
    let source = base.sampler.clip();
    let rest = owner
        .trusted
        .bind_rest
        .as_ref()
        .ok_or("Missing override target rest")?;
    let n = owner.trusted.bones.len();
    if base.clip.rig != owner.trusted.rig
        || source.rig.bones != owner.trusted.bones
        || &source.rig.rest != rest
        || source.rig.fingerprint != owner.trusted.rig.fingerprint
        || source.duration != base.clip.duration_seconds
        || base.clip.tracks.len() != n * 2
        || source.tracks.len() != n * 2
        || !base.motion_reports.is_empty()
        || !base.adaptive_driven.is_empty()
        || !base.adaptive_legacy_locals.is_empty()
    {
        return Err("Raw legacy bake identity or track count changed".into());
    }
    let mapped = owner
        .mapping
        .report
        .pairs
        .iter()
        .map(|p| p.target as usize)
        .collect::<BTreeSet<_>>();
    for (i, b) in owner.trusted.bones.iter().enumerate() {
        let position = rest[i].position.map(|x| x as f32);
        let rotation = normalize(rest[i].quaternion)?.map(|x| x as f32);
        for (k, (property, mode, doc_prop, doc_mode, width)) in [
            (
                Property::Position,
                TrackMode::Linear,
                AnimationProperty::Position,
                Interpolation::Linear,
                3usize,
            ),
            (
                Property::Quaternion,
                TrackMode::Slerp,
                AnimationProperty::Quaternion,
                Interpolation::Slerp,
                4usize,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let src = &source.tracks[2 * i + k];
            let doc = &base.clip.tracks[2 * i + k];
            if src.bone_id != b.id
                || doc.bone_id != b.id
                || src.property != property
                || doc.property != doc_prop
                || src.mode != mode
                || doc.mode != doc_mode
                || !bits_equal(&src.times, times)
                || !bits_equal(&doc.times, times)
                || !bits_equal(&src.values, &doc.values)
                || src.values.len() != times.len() * width
            {
                return Err(
                    "Legacy sampler/export track mismatch; refusing adaptive override".into(),
                );
            }
            // Nonmapped attachments must be exact bind-local holds before
            // inheriting from changed parents. Selected translations also
            // must be rest to preserve bind lengths: root/translation
            // adaptation is a different explicitly qualified task.
            if (k == 0
                && (driven.contains(&i) || !mapped.contains(&i))
                && src.values.as_chunks::<3>().0.iter().any(|v| *v != position))
                || (k == 1
                    && !driven.contains(&i)
                    && !mapped.contains(&i)
                    && src.values.as_chunks::<4>().0.iter().any(|v| *v != rotation))
            {
                return Err(format!("Legacy target {} has non-rest local translation or unmapped rotation outside override contract",b.id));
            }
        }
    }
    let mut tracks = base.clip.tracks.into_iter();
    let mut rows = Vec::with_capacity(n);
    for _ in 0..n {
        let p = tracks.next().ok_or("Missing base position")?;
        let q = tracks.next().ok_or("Missing base rotation")?;
        rows.push([
            Track {
                bone_id: p.bone_id,
                property: Property::Position,
                mode: TrackMode::Linear,
                times: p.times,
                values: p.values,
            },
            Track {
                bone_id: q.bone_id,
                property: Property::Quaternion,
                mode: TrackMode::Slerp,
                times: q.times,
                values: q.values,
            },
        ]);
    }
    Ok(rows)
}
impl NativeRetarget {
    /// Set explicit reviewed chains as one atomic policy. None+empty is
    /// the ONLY way back to legacy; stale mapping refuses until re-reviewed
    /// or explicitly cleared. No partial application on invalid selections.
    pub fn set_adaptive_chains(
        &mut self,
        selections: Vec<AdaptiveChainSelection>,
        scope: AdaptiveScope,
        frame: Option<ConfirmedAnatomicalFrame>,
    ) -> Result<(), String> {
        if selections.is_empty() {
            if frame.is_some() {
                return Err("Empty adaptive selection must not include a frame".into());
            }
            self.adaptive_policy = None;
            return Ok(());
        }
        if self.source_family != SkeletonType::Human
            || self.mapping.kind == MappingType::Mesh2Motion
            || self.mapping.report.pairs.is_empty()
        {
            return Err(
                "Adaptive chains require an explicitly mapped non-direct Human reference".into(),
            );
        }
        let frame = frame
            .filter(|f| f.independently_confirmed)
            .ok_or("Independent anatomical frame confirmation required")?;
        let registration = Registration::from_evidence(frame.source, frame.target)
            .map_err(|e| format!("Adaptive anatomical frame: {e:?}"))?;
        if registration.parity() != frame.expected_parity {
            return Err("Confirmed anatomical parity conflicts with frame evidence".into());
        }
        let review = self.functional_chain_review()?;
        let mut roles = BTreeSet::new();
        let mut target_seen = BTreeSet::new();
        let mut source_seen = BTreeSet::new();
        let mut drives = Vec::new();
        if selections.len() > 6 {
            return Err("Too many adaptive chain roles".into());
        }
        let pairs = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| (p.target as usize, p.source as usize))
            .collect::<Vec<_>>();
        let source_names = self
            .source_bones
            .iter()
            .map(|b| b.display_name.as_str())
            .collect::<BTreeSet<_>>();
        let target_names = self
            .trusted
            .bones
            .iter()
            .map(|b| b.display_name.as_str())
            .collect::<BTreeSet<_>>();
        if source_names.len() != self.source_bones.len()
            || target_names.len() != self.trusted.bones.len()
        {
            return Err("Ambiguous display names cannot prove pose hierarchy".into());
        }
        for selection in &selections {
            if !roles.insert(selection.role) {
                return Err("Duplicate adaptive chain role".into());
            }
            let p = review
                .proposals
                .iter()
                .find(|p| {
                    p.role == selection.role
                        && p.source
                            .joints
                            .iter()
                            .map(|&i| &self.source_bones[i].id)
                            .eq(&selection.source_ids)
                        && p.target
                            .joints
                            .iter()
                            .map(|&i| &self.trusted.bones[i].id)
                            .eq(&selection.target_ids)
                })
                .ok_or("Adaptive path is not the exact current functional review")?;
            if !ordered_path(&p.source, &self.adaptive_source)
                || !ordered_path(&p.target, &self.adaptive_target)
            {
                return Err(
                    "Adaptive path topology conflict or invalid ancestry; no directed bake".into(),
                );
            }
            if p.source.joints.iter().any(|i| !source_seen.insert(*i))
                || p.target.joints.iter().any(|i| !target_seen.insert(*i))
            {
                return Err(
                    "Overlapping adaptive chain roles require separate junction qualification"
                        .into(),
                );
            }
            drives.extend(build_drives(&p.source, &p.target, p.role, &pairs)?);
        }
        drives.sort_by_key(|r| r.target);
        // Certify actual stored bind poses, including the root's external parent.
        let target_rest = self
            .trusted
            .bind_rest
            .as_ref()
            .ok_or("Missing target bind rest")?;
        let target_pose = pose(&self.trusted.bones, target_rest, self.target_parent)?;
        for (i, j) in target_pose.joints.iter().enumerate() {
            if j.pindex != self.adaptive_target[i].parent.map_or(-1, |v| v as i32) {
                return Err("Adaptive target pose hierarchy differs from reviewed graph".into());
            }
        }
        let target_worlds = affine_worlds(&target_pose)?;
        let root = root_affine(&target_pose)?;
        for drive in &drives {
            let j = &target_pose.joints[drive.target];
            let parent = parent_affine(root, &target_worlds, j.pindex)?;
            let r = proper_polar_matrix(target_worlds[drive.target])
                .map_err(|e| format!("Adaptive target {} bind polar: {e:?}", j.name))?;
            local_for_polar(parent, r, j.local.scl)
                .map_err(|e| format!("Adaptive target {} bind preflight: {e}", j.name))?;
        }
        self.adaptive_policy = Some(AdaptivePolicy {
            source_fingerprint: self.source_fingerprint.clone(),
            target_fingerprint: self.trusted.rig.fingerprint.clone(),
            mapping: self.mapping.clone(),
            selections,
            scope,
            frame,
            registration,
            drives,
        });
        Ok(())
    }
    pub fn adaptive_chains(&self) -> Result<Option<AdaptiveSelectionRef<'_>>, String> {
        match &self.adaptive_policy {
            None => Ok(None),
            Some(p) if p.current(self) => Ok(Some((&p.selections, p.scope, p.frame))),
            Some(_) => Err(
                "Adaptive mapping or rig changed; review chains again or explicitly clear policy"
                    .into(),
            ),
        }
    }
    pub fn adaptive_driven_joints(&self) -> Result<Vec<AdaptiveDrivenJoint>, String> {
        self.adaptive_chains()?;
        Ok(self
            .adaptive_policy
            .as_ref()
            .map(|p| self.describe_adaptive_drives(&p.drives))
            .unwrap_or_default())
    }
    /// The caller must display these accepted map rows as rest-held in
    /// SelectedChainsOnly scope, not as whole-body animation coverage.
    pub fn adaptive_mapped_rest_holds(&self) -> Result<Vec<String>, String> {
        self.adaptive_chains()?;
        let Some(p) = &self.adaptive_policy else {
            return Ok(vec![]);
        };
        if p.scope == AdaptiveScope::SelectedChainOverrideExistingMappedMotion {
            return Ok(self
                .adaptive_legacy_locals()?
                .into_iter()
                .filter(|r| {
                    r.mapped && !r.legacy_rotation_scheduled && !r.legacy_translation_scheduled
                })
                .map(|r| r.target_id)
                .collect());
        }
        let driven = p.drives.iter().map(|d| d.target).collect::<BTreeSet<_>>();
        Ok(self
            .mapping
            .report
            .pairs
            .iter()
            .filter(|r| !driven.contains(&(r.target as usize)))
            .map(|r| self.trusted.bones[r.target as usize].id.clone())
            .collect())
    }
    pub fn adaptive_legacy_locals(&self) -> Result<Vec<AdaptiveLegacyLocal>, String> {
        use m2m_retarget_map::adaptive_delta::RotationDriver;
        self.adaptive_chains()?;
        let Some(p) = &self.adaptive_policy else {
            return Ok(vec![]);
        };
        if p.scope != AdaptiveScope::SelectedChainOverrideExistingMappedMotion {
            return Ok(vec![]);
        }
        let driven = p.drives.iter().map(|d| d.target).collect::<BTreeSet<_>>();
        let coverage = self
            .motion_coverage()?
            .human
            .ok_or("Override requires qualified Human chain coverage")?;
        if coverage.len() != self.trusted.bones.len() {
            return Err("Override coverage palette mismatch".into());
        }
        let mut selected_ancestors = vec![None; coverage.len()];
        for i in 0..coverage.len() {
            selected_ancestors[i] = self.adaptive_target[i].parent.and_then(|p| {
                if driven.contains(&p) {
                    Some(p)
                } else {
                    selected_ancestors[p]
                }
            });
        }
        Ok(coverage
            .iter()
            .filter(|r| !driven.contains(&r.target))
            .map(|r| AdaptiveLegacyLocal {
                target_id: self.trusted.bones[r.target].id.clone(),
                mapped: r.mapped_source.is_some(),
                legacy_rotation_scheduled: r.rotation != RotationDriver::None,
                legacy_translation_scheduled: r.pelvis_translation.is_some(),
                selected_ancestor: selected_ancestors[r.target]
                    .map(|i| self.trusted.bones[i].id.clone()),
            })
            .collect())
    }
    fn describe_adaptive_drives(&self, ds: &[Drive]) -> Vec<AdaptiveDrivenJoint> {
        ds.iter()
            .map(|d| AdaptiveDrivenJoint {
                role: d.role,
                target_id: self.trusted.bones[d.target].id.clone(),
                source_first_id: self.source_bones[d.first].id.clone(),
                source_last_id: self.source_bones[d.last].id.clone(),
                arc_fraction: d.blend,
            })
            .collect()
    }
    pub(super) fn bake_adaptive(
        &self,
        source: SourceClip,
        clip: &Clip,
        mirror: bool,
    ) -> Result<RetargetBake, String> {
        self.adaptive_chains()?;
        let policy = self
            .adaptive_policy
            .as_ref()
            .ok_or("No confirmed adaptive policy")?;
        let source_rig = source.rig.clone();
        let duration = source.duration;
        let sampler = ValidatedSource::new(source, &source_rig)
            .map_err(|e| format!("Adaptive source validation: {e:?}"))?;
        let target_rest = self
            .trusted
            .bind_rest
            .as_ref()
            .ok_or("Missing target bind rest")?;
        let src_rest = pose(&source_rig.bones, &source_rig.rest, self.source_parent)?;
        let tar_rest = pose(&self.trusted.bones, target_rest, self.target_parent)?;
        // Compose actual affine FK, not the legacy componentwise TRS
        // product. The polar factor is read only for selected drive IDs.
        let source_rest_world = affine_worlds(&src_rest)?;
        let target_rest_world = affine_worlds(&tar_rest)?;
        let needed = policy
            .drives
            .iter()
            .flat_map(|d| [d.first, d.last])
            .collect::<BTreeSet<_>>();
        let source_rest_rot = needed
            .iter()
            .map(|&i| {
                polar_quat(source_rest_world[i])
                    .map(|q| (i, q))
                    .map_err(|e| format!("Adaptive source bind {}: {e}", src_rest.joints[i].name))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let target_rest_rot = policy
            .drives
            .iter()
            .map(|d| {
                polar_quat(target_rest_world[d.target])
                    .map(|q| (d.target, q))
                    .map_err(|e| {
                        format!(
                            "Adaptive target bind {}: {e}",
                            tar_rest.joints[d.target].name
                        )
                    })
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;

        if src_rest
            .joints
            .iter()
            .enumerate()
            .any(|(i, j)| j.pindex != self.adaptive_source[i].parent.map_or(-1, |v| v as i32))
        {
            return Err("Adaptive source pose hierarchy differs from reviewed graph".into());
        }
        let times = m2m_document::frame_times(duration, 30.)
            .map_err(|e| format!("Adaptive bake schedule: {e:?}"))?;
        let n = self.trusted.bones.len();
        // Up to 3 polar calls per selected target (solve, verification,
        // serialized world orientation), one per selected source per frame.
        if times
            .len()
            .checked_mul(needed.len() + 3 * policy.drives.len())
            .is_none_or(|v| v > MAX_ADAPTIVE_POLAR_CALLS)
        {
            return Err("Adaptive affine-polar sample budget exceeded".into());
        }

        if times
            .len()
            .checked_mul(n)
            .and_then(|v| v.checked_mul(7))
            .is_none_or(|v| v > m2m_remix::MAX_SAMPLE_VALUES)
        {
            return Err("Adaptive bake sample budget exceeded".into());
        }
        let source_indices = source_rig
            .bones
            .iter()
            .map(|b| (b.id.as_str(), usize::from(b.index)))
            .collect::<HashMap<_, _>>();
        let drive_by_target = policy
            .drives
            .iter()
            .map(|d| (d.target, d))
            .collect::<BTreeMap<_, _>>();
        let mut src = src_rest.clone();
        let mut working = tar_rest.clone();
        let override_mode =
            policy.scope == AdaptiveScope::SelectedChainOverrideExistingMappedMotion;
        let preserved = self.adaptive_legacy_locals()?;
        let mut rows = if override_mode {
            // Base build + adjusted source clone + final transfer share the
            // same process. Bound this explicitly below the single bake cap.
            if times
                .len()
                .checked_mul(n)
                .and_then(|v| v.checked_mul(7))
                .is_none_or(|v| v > m2m_remix::MAX_SAMPLE_VALUES / 2)
            {
                return Err(
                    "Adaptive override combined base/selected sample budget exceeded".into(),
                );
            }
            let base = self.bake_human_legacy_unlimited(sampler.clip().clone(), clip, mirror)?;
            let driven = policy
                .drives
                .iter()
                .map(|d| d.target)
                .collect::<BTreeSet<_>>();
            take_legacy_rows(base, self, &times, &driven)?
        } else {
            self.trusted
                .bones
                .iter()
                .map(|b| {
                    [
                        Track {
                            bone_id: b.id.clone(),
                            property: Property::Position,
                            mode: TrackMode::Linear,
                            times: times.clone(),
                            values: Vec::with_capacity(times.len() * 3),
                        },
                        Track {
                            bone_id: b.id.clone(),
                            property: Property::Quaternion,
                            mode: TrackMode::Slerp,
                            times: times.clone(),
                            values: Vec::with_capacity(times.len() * 4),
                        },
                    ]
                })
                .collect::<Vec<_>>()
        };
        for (frame_index, &time) in times.iter().enumerate() {
            src.reset_from(&src_rest);
            for v in sampler
                .at(f64::from(time).min(duration))
                .map_err(|e| format!("Adaptive source sample: {e:?}"))?
            {
                let i = *source_indices
                    .get(v.bone_id.as_str())
                    .ok_or("Unknown source sample joint")?;
                let local = &mut src.joints[i].local;
                let data = v.values.into_iter().map(f64::from).collect::<Vec<_>>();
                match v.property {
                    Property::Position => {
                        local.pos = data.try_into().map_err(|_| "Position width")?
                    }
                    Property::Quaternion => {
                        local.rot = normalize(data.try_into().map_err(|_| "Rotation width")?)?
                    }
                    Property::Scale => local.scl = data.try_into().map_err(|_| "Scale width")?,
                    Property::Unsupported => {
                        return Err("Unsupported adaptive source property".into())
                    }
                }
            }
            let worlds = affine_worlds(&src)?;
            let delta = needed
                .iter()
                .map(|&i| {
                    let q = polar_quat(worlds[i]).map_err(|e| {
                        format!("Adaptive source {} at {time}: {e}", src.joints[i].name)
                    })?;
                    normalize(quat_mul(q, quat_invert(source_rest_rot[&i]))).map(|q| (i, q))
                })
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            working.reset_from(&tar_rest);
            let root = root_affine(&working)?;
            let mut target_world = Vec::with_capacity(n);
            for (i, row) in rows.iter_mut().enumerate() {
                let p = working.joints[i].pindex;
                let parent = parent_affine(root, &target_world, p)?;
                if override_mode {
                    // Start from exact serialized legacy local at this same
                    // frame, not from stale worlds or independently sampled
                    // interpolated values. Selected q is subsequently replaced.
                    let pos = row[0].values.as_chunks::<3>().0[frame_index];
                    let rot = row[1].values.as_chunks::<4>().0[frame_index];
                    working.joints[i].local.pos = pos.map(f64::from);
                    working.joints[i].local.rot = rot.map(f64::from);
                }
                let desired = if let Some(d) = drive_by_target.get(&i) {
                    let q = slerp(delta[&d.first], delta[&d.last], d.blend)?;
                    let registered = policy
                        .registration
                        .delta(q)
                        .map_err(|e| format!("Adaptive registration target {i}: {e:?}"))?;
                    let desired =
                        rotation_affine(normalize(quat_mul(registered, target_rest_rot[&i]))?);
                    // Exact fixed-local-scale orientation solve. Parent A
                    // includes actual nonuniform scale and induced shear.
                    let j = &mut working.joints[i];
                    j.local.rot = local_for_polar(parent, desired, j.local.scl)
                        .map_err(|e| format!("Adaptive target {} at {time}: {e}", j.name))?;
                    Some(desired)
                } else {
                    None
                };
                let j = &mut working.joints[i];
                if override_mode {
                    // Preserve ALL raw positions and every unselected raw
                    // quaternion bit-for-bit. No normalization/re-encoding.
                    if desired.is_some() {
                        let q = normalize(j.local.rot)?.map(|x| x as f32);
                        row[1].values.as_chunks_mut::<4>().0[frame_index] = q;
                        j.local.rot = q.map(f64::from);
                    }
                } else {
                    let p = j.local.pos.map(|x| x as f32);
                    let q = normalize(j.local.rot)?.map(|x| x as f32);
                    row[0].values.extend(p);
                    row[1].values.extend(q);
                    j.local.pos = p.map(f64::from);
                    j.local.rot = q.map(f64::from);
                }
                // Subsequent children observe the same serialized target
                // locals, including nonselected legacy and selected updates.
                let world = compose_world(parent, &j.local)
                    .map_err(|e| format!("Adaptive target {} at {time}: {e}", j.name))?;
                if let Some(r) = desired {
                    verify_output_orientation(world, r)
                        .map_err(|e| format!("Adaptive target {} at {time}: {e}", j.name))?;
                }
                target_world.push(world);
            }
        }
        let tracks = rows.into_iter().flatten().collect::<Vec<_>>();
        let rig = RigBinding {
            identifier: self.trusted.rig.identifier.clone(),
            fingerprint: self.trusted.rig.fingerprint.clone(),
            bones: self.trusted.bones.clone(),
            rest: target_rest.clone(),
        };
        let sampler = ValidatedSource::new(
            SourceClip {
                rig: rig.clone(),
                duration,
                tracks: tracks.clone(),
            },
            &rig,
        )
        .map_err(|e| format!("Adaptive bake validation: {e:?}"))?;
        let prepared = PreparedClip {
            rig: self.trusted.rig.clone(),
            name: format!(
                "{}{}_Retarget",
                clip.id,
                if mirror { "_mirror" } else { "" }
            ),
            duration_seconds: duration,
            tracks: tracks
                .into_iter()
                .map(|t| PreparedTrack {
                    bone_id: t.bone_id,
                    property: if t.property == Property::Position {
                        AnimationProperty::Position
                    } else {
                        AnimationProperty::Quaternion
                    },
                    mode: if t.mode == TrackMode::Linear {
                        Interpolation::Linear
                    } else {
                        Interpolation::Slerp
                    },
                    times: t.times,
                    values: t.values,
                })
                .collect(),
        };
        Ok(RetargetBake {
            clip: prepared,
            sampler,
            motion_reports: Vec::new(),
            adaptive_driven: self.describe_adaptive_drives(&policy.drives),
            adaptive_legacy_locals: preserved,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use m2m_retarget_map::functional_chains::Boundary;
    fn path(joints: Vec<usize>, arc: Vec<f64>) -> Path {
        Path {
            joints,
            arc,
            length: 1.,
            direction: [1., 0., 0.],
            boundary: Boundary::Leaf,
            max_motion_radians: None,
        }
    }
    #[test]
    fn arc_knots_preserve_accepted_anchors_and_extra_segments() {
        let s = path(vec![10, 11, 12], vec![0., 0.4, 1.]);
        let t = path(vec![20, 21, 22, 23, 24], vec![0., 0.2, 0.5, 0.7, 1.]);
        let d = build_drives(&s, &t, Role::UpperA, &[(22, 11)]).unwrap();
        assert_eq!((d[2].first, d[2].last, d[2].blend), (11, 11, 0.));
        assert_eq!((d[1].first, d[1].last), (10, 11));
        assert!((d[1].blend - 0.4).abs() < 1e-12);
        assert_eq!((d[3].first, d[3].last), (11, 12));
        assert!((d[3].blend - 0.4).abs() < 1e-12);
        assert!(build_drives(&s, &t, Role::UpperA, &[(23, 10)]).is_err());
        assert!(build_drives(&s, &t, Role::UpperA, &[(20, 11)]).is_err());
        assert!(build_drives(&s, &t, Role::UpperA, &[(21, 99)]).is_err());
        let q = [0., 0., 0.5_f64.sin(), 0.5_f64.cos()];
        let mid = slerp([0., 0., 0., 1.], q.map(|x| -x), 0.5).unwrap();
        assert!((mid[2] - 0.25_f64.sin()).abs() < 1e-12);
    }
    #[test]
    fn affine_preserves_nonuniform_scale_and_refuses_improper_selected_orientation() {
        let mut t = Transform::new();
        t.scl = [1., 1.1, 0.9];
        t.pos = [0.1, 0.2, 0.3];
        let a = local_affine(&t).unwrap();
        assert_eq!(a.0[0], 1.);
        assert_eq!(a.0[4], 1.1);
        assert_eq!(a.0[8], 0.9);
        assert_eq!(&a.0[9..], &t.pos);
        assert!(polar_quat(a).is_ok());
        t.scl = [-1., 1., 1.];
        assert!(local_affine(&t).is_ok());
        assert!(polar_quat(local_affine(&t).unwrap()).is_err());
        t.scl = [1., 0., 1.];
        assert!(local_affine(&t).is_err());
        t.scl = [1.; 3];
        t.rot = [0.; 4];
        assert!(local_affine(&t).is_err());
    }
    #[test]
    fn exact_base_values_distinguish_signed_zero_and_count() {
        assert!(bits_equal(&[0., 1.], &[0., 1.]));
        assert!(!bits_equal(&[0.], &[-0.]));
        assert!(!bits_equal(&[0.], &[0., 0.]));
    }
}
