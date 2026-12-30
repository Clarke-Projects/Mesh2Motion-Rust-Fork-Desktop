//! Explicit authored articulation on the existing private-clip boundary.
//! No changes to owner, original takes, accepted policy, exports or renderer.
//! This first path modifies existing SLERP quaternion keys only; unsupported
//! new-key or discontinuous STEP composition refuses instead of downgrading.
//! Sampled gap/held-out evidence is not continuous collision qualification.
use super::{
    clip_schedule, exact_rotation_key, full_motion_guard, norm, scope_identity, sub, unit,
    validate_rows, Geometry, PoseFrameScope, PoseProposalError, MAX_CLIP_VALIDATION_SAMPLES,
    MAX_DEFORMATIONS, MAX_REQUIRED_POINTS,
};
use crate::{
    chain_coverage_native::{direct_joint_support, region_joint_support},
    retarget::{NativeRetarget, RetargetBake},
    retarget_seam_metrics::palette_holder,
    retarget_seam_review::{seam_scopes, SeamScope},
};
use m2m_document::{AnimationProperty, EvaluatedValue, Interpolation};
use m2m_retarget_map::reviewed_articulation::{
    verify_surface_witnesses, AngleKey, CurveMode, GapWitness, HeldOutWitness, Plan, ReviewedHinge,
};
use m2m_scene::SeamMetricPlan;
use std::collections::{BTreeMap, BTreeSet};

const MAX_HINGES: usize = 16;
const MAX_FACE_WITNESSES: usize = 64;
const MAX_CURVE_KEYS: usize = 4096;
const MAX_REVIEWED_REGION_FACES: usize = 16_384;
const MAX_BAKED_EDITS: usize = 32_768;

#[derive(Clone, Debug)]
pub struct HingeSelection {
    pub bone_id: String,
    pub parent_id: String,
    pub confirmed_affected_ids: Vec<String>,
    /// Stable source triangle ordinals in reviewed scope; all articulated
    /// surface (including exterior), not a guessed color/material patch.
    pub region_faces: Vec<usize>,
    pub local_axis: [f64; 3],
    pub range: [f64; 2],
    pub max_outside_support_fraction: f64,
    pub keys: Vec<AngleKey>,
}
#[derive(Clone, Copy, Debug)]
pub struct GapBandKey {
    pub time: f64,
    pub allowed_metres: [f64; 2],
}
#[derive(Clone, Debug)]
pub struct GapCheck {
    /// Actual source position row IDs, not renderer corners.
    pub points: [usize; 2],
    /// Required measured maximum change versus unchanged base gait over the
    /// sampled clip, to reject a broad band that admits no actual opening.
    pub min_gap_change_metres: f64,
    pub keys: Vec<GapBandKey>,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub expected_base: PoseFrameScope,
    pub hinges: Vec<HingeSelection>,
    /// Explicit opening/closure bands covering the entire sampled gait clip.
    pub gaps: Vec<GapCheck>,
    /// Independently reviewed held-out head/neck/body/foot geometry, not
    /// merely unaffected local channels.
    pub held_out_positions: Vec<usize>,
    pub max_held_out_displacement_m: f64,
    pub locked_bone_ids: Vec<String>,
    /// Explicit permitted sampled angular deviation between the serialized
    /// candidate and base*authored hinge. No resampling hidden in this route.
    pub max_rotation_sample_error_rad: f64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSelection,
    UnsupportedSource,
    StaleBase,
    Budget,
    Support(String),
    Kernel(m2m_retarget_map::reviewed_articulation::Error),
    KeyShape,
    CandidateValidation(String),
    MotionLimits,
    Surface {
        time_bits: u64,
        reason: PoseProposalError,
    },
    Witness {
        time_bits: u64,
    },
    CurveMismatch {
        time_bits: u64,
    },
    NoMotion,
}
#[derive(Clone, Debug)]
pub struct Report {
    pub affected_bone_ids: Vec<String>,
    pub outside_support_fractions: Vec<f64>,
    pub edited_keys: usize,
    pub validated_samples: usize,
    pub max_rotation_sample_error_rad: f64,
    pub max_native_point_error_m: f64,
    pub max_held_out_displacement_m: f64,
    pub gap_extrema_metres: Vec<[f64; 2]>,
    pub max_gap_change_metres: Vec<f64>,
}
/// Deliberately cannot be exported/adopted. The only application interface is
/// preview sampling of this separately qualified immutable candidate.
pub struct PrivateArticulation {
    candidate: RetargetBake,
    pub base: PoseFrameScope,
    pub report: Report,
}
impl PrivateArticulation {
    pub fn sample(&self, time: f64) -> Result<Vec<EvaluatedValue>, String> {
        self.candidate.sample(time)
    }
}
pub fn review_base(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    source: &SeamScope,
) -> Result<PoseFrameScope, Error> {
    let rows = bake.sample(0.).map_err(Error::CandidateValidation)?;
    // Source bytes, base clip/sampler arrays+sample, accepted mapping and
    // motion/adaptive policies are authenticated by existing scope authority.
    let scope = scope_identity(owner, bake, source, 0., &rows).map_err(|_| Error::StaleBase)?;
    let scopes = seam_scopes(&owner.model).map_err(|_| Error::UnsupportedSource)?;
    if scopes.len() != 1 || &scopes[0] != source {
        return Err(Error::UnsupportedSource);
    }
    Ok(scope)
}
fn band_at(keys: &[GapBandKey], time: f64) -> [f64; 2] {
    let i = keys.partition_point(|k| k.time <= time);
    let a = keys[i - 1];
    if let Some(b) = keys.get(i) {
        let u = (time - a.time) / (b.time - a.time);
        std::array::from_fn(|j| {
            a.allowed_metres[j] + u * (b.allowed_metres[j] - a.allowed_metres[j])
        })
    } else {
        a.allowed_metres
    }
}
fn valid_band(keys: &[GapBandKey], duration: f64) -> bool {
    keys.len() >= 2
        && keys.len() <= MAX_CURVE_KEYS
        && keys.first().map(|k| k.time) == Some(0.)
        && keys.last().map(|k| k.time) == Some(duration)
        && keys.windows(2).all(|p| p[0].time < p[1].time)
        && keys.iter().all(|k| {
            k.time.is_finite()
                && k.allowed_metres.iter().all(|v| v.is_finite() && *v >= 0.)
                && k.allowed_metres[0] <= k.allowed_metres[1]
        })
}
fn sample_q(owner: &NativeRetarget, rows: &[EvaluatedValue]) -> Result<Vec<[f64; 4]>, Error> {
    validate_rows(owner, rows).map_err(|_| Error::KeyShape)?;
    let rest = owner.trusted.bind_rest.as_ref().ok_or(Error::KeyShape)?;
    let mut q = rest.iter().map(|r| r.quaternion).collect::<Vec<_>>();
    for r in rows
        .iter()
        .filter(|r| r.property == AnimationProperty::Quaternion)
    {
        q[usize::from(r.index)] = r
            .values
            .as_slice()
            .try_into()
            .map_err(|_| Error::KeyShape)?;
    }
    Ok(q)
}
fn q_distance(a: [f64; 4], b: [f64; 4]) -> Result<f64, Error> {
    let a = unit(a).map_err(|_| Error::KeyShape)?;
    let b = unit(b).map_err(|_| Error::KeyShape)?;
    // Sign-invariant chord gives well-conditioned near-zero angle.
    let sign = if a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>() < 0. {
        -1.
    } else {
        1.
    };
    let d = a
        .iter()
        .zip(b)
        .map(|(x, y)| (x - sign * y).powi(2))
        .sum::<f64>()
        .sqrt();
    Ok(4. * (d * 0.5).clamp(0., 1.).asin())
}
fn exact_unselected(
    old: &[EvaluatedValue],
    new: &[EvaluatedValue],
    selected: &BTreeSet<usize>,
) -> bool {
    old.len() == new.len()
        && old.iter().zip(new).all(|(a, b)| {
            a.index == b.index
                && a.bone_id == b.bone_id
                && a.property == b.property
                && a.values.len() == b.values.len()
                && ((a.property == AnimationProperty::Quaternion
                    && selected.contains(&usize::from(a.index)))
                    || a.values
                        .iter()
                        .zip(&b.values)
                        .all(|(a, b)| a.to_bits() == b.to_bits()))
        })
}
pub fn propose(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    request: &Request,
) -> Result<PrivateArticulation, Error> {
    let source = &request.expected_base.source;
    if review_base(owner, bake, source)? != request.expected_base {
        return Err(Error::StaleBase);
    }
    let duration = bake.clip.duration_seconds;
    if duration <= 0.
        || request.hinges.is_empty()
        || request.hinges.len() > MAX_HINGES
        || request.gaps.is_empty()
        || request.gaps.len() > MAX_FACE_WITNESSES
        || request.held_out_positions.is_empty()
        || request.held_out_positions.len() > MAX_REQUIRED_POINTS
        || request.locked_bone_ids.is_empty()
        || !request.max_held_out_displacement_m.is_finite()
        || request.max_held_out_displacement_m < 0.
        || !request.max_rotation_sample_error_rad.is_finite()
        || !(0. ..=0.01).contains(&request.max_rotation_sample_error_rad)
    {
        return Err(Error::InvalidSelection);
    }
    let fail_frame = |time: f64, reason| Error::Surface {
        time_bits: time.to_bits(),
        reason,
    };
    let geom = Geometry::open(owner, source).map_err(|e| fail_frame(0., e))?;
    let ids = owner
        .trusted
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let index = |id: &str| ids.get(id).copied().ok_or(Error::InvalidSelection);
    if ids.len() != owner.trusted.bones.len() {
        return Err(Error::InvalidSelection);
    }
    let parents = owner
        .trusted
        .bones
        .iter()
        .map(|b| b.parent_id.as_deref().map(index).transpose())
        .collect::<Result<Vec<_>, _>>()?;
    let support =
        direct_joint_support(&owner.model, &owner.target.joint_nodes).map_err(Error::Support)?;
    let mut hinges = Vec::new();
    let mut selected = BTreeSet::new();
    let mut affected = BTreeSet::new();
    let mut region_points = BTreeSet::new();
    let mut region_faces = BTreeSet::new();
    let mut curve_keys = 0usize;
    for h in &request.hinges {
        let joint = index(&h.bone_id)?;
        let parent = index(&h.parent_id)?;
        let mut subtree = h
            .confirmed_affected_ids
            .iter()
            .map(|id| index(id))
            .collect::<Result<Vec<_>, _>>()?;
        subtree.sort_unstable();
        if !selected.insert(joint)
            || subtree.iter().any(|&i| !affected.insert(i))
            || h.region_faces.is_empty()
            || h.region_faces.len() > MAX_REVIEWED_REGION_FACES
            || h.region_faces.iter().any(|f| !region_faces.insert(*f))
        {
            return Err(Error::InvalidSelection);
        }
        curve_keys = curve_keys.checked_add(h.keys.len()).ok_or(Error::Budget)?;
        if curve_keys > MAX_CURVE_KEYS || region_faces.len() > MAX_REVIEWED_REGION_FACES {
            return Err(Error::Budget);
        }
        for &face in &h.region_faces {
            region_points
                .extend(super::exact_face_points(&geom, face).map_err(|e| fail_frame(0., e))?);
        }
        let inside = region_joint_support(
            &owner.model,
            &owner.target.joint_nodes,
            source.node,
            source.primitive,
            &h.region_faces,
        )
        .map_err(Error::Support)?;
        hinges.push(ReviewedHinge {
            joint,
            parent,
            confirmed_affected: subtree,
            local_axis: h.local_axis,
            range: h.range,
            region_support: inside,
            max_outside_support_fraction: h.max_outside_support_fraction,
            mode: CurveMode::Linear,
            keys: h.keys.clone(),
        });
    }
    let plan = Plan::new(&parents, &support, duration, hinges).map_err(Error::Kernel)?;
    let locked = request
        .locked_bone_ids
        .iter()
        .map(|id| index(id))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if locked.len() != request.locked_bone_ids.len() || !locked.is_disjoint(&affected) {
        return Err(Error::InvalidSelection);
    }
    let held = request
        .held_out_positions
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if held.len() != request.held_out_positions.len()
        || !held.is_disjoint(&region_points)
        || held.iter().any(|&i| i >= geom.raw_points.len())
    {
        return Err(Error::InvalidSelection);
    }
    let mut required = held;
    let mut gap_ids = BTreeSet::new();
    for g in &request.gaps {
        let mut pair = g.points;
        pair.sort_unstable();
        if pair[0] == pair[1]
            || pair[1] >= geom.raw_points.len()
            || !gap_ids.insert(pair)
            || !pair.iter().any(|i| region_points.contains(i))
            || !g.min_gap_change_metres.is_finite()
            || g.min_gap_change_metres <= 0.
            || !valid_band(&g.keys, duration)
        {
            return Err(Error::InvalidSelection);
        }
        required.extend(pair);
        curve_keys = curve_keys.checked_add(g.keys.len()).ok_or(Error::Budget)?;
        if curve_keys > MAX_CURVE_KEYS {
            return Err(Error::Budget);
        }
    }
    if required.len() > MAX_REQUIRED_POINTS {
        return Err(Error::Budget);
    }
    // All existing key times and midpoints; explicitly authored angular and
    // gap keys are added even if candidate keys cannot represent the curve.
    let mut times = clip_schedule(&bake.clip).map_err(|_| Error::Budget)?;
    times.extend(
        request
            .hinges
            .iter()
            .flat_map(|h| h.keys.iter().map(|k| k.time)),
    );
    times.extend(
        request
            .gaps
            .iter()
            .flat_map(|g| g.keys.iter().map(|k| k.time)),
    );
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| *a == *b);
    if times.len() > MAX_CLIP_VALIDATION_SAMPLES
        || times
            .len()
            .checked_mul(required.len())
            .and_then(|n| n.checked_mul(4))
            .is_none_or(|n| n > MAX_DEFORMATIONS)
    {
        return Err(Error::Budget);
    }
    let sample_plan = SeamMetricPlan {
        paired_edges: vec![],
        local_paired_edges: vec![],
        local_edges: vec![],
        required_points: required.into_iter().collect(),
        short_local_edges: 0,
        short_edges: vec![],
        short_rest_lengths: vec![],
        rest_lengths: vec![],
    };
    let candidate_key_count = bake
        .clip
        .tracks
        .iter()
        .filter(|t| {
            t.property == AnimationProperty::Quaternion
                && ids
                    .get(t.bone_id.as_str())
                    .is_some_and(|i| selected.contains(i))
        })
        .try_fold(0usize, |n, t| n.checked_add(t.times.len()))
        .ok_or(Error::Budget)?;
    if candidate_key_count > MAX_BAKED_EDITS
        || candidate_key_count
            .checked_mul(bake.clip.tracks.len())
            .is_none_or(|n| n > MAX_DEFORMATIONS)
    {
        return Err(Error::Budget);
    }
    let mut replacements = Vec::new();
    for h in plan.hinges() {
        let bone = &owner.trusted.bones[h.joint];
        let (track, t) = bake
            .clip
            .tracks
            .iter()
            .enumerate()
            .find(|(_, t)| t.bone_id == bone.id && t.property == AnimationProperty::Quaternion)
            .ok_or(Error::KeyShape)?;
        if t.mode != Interpolation::Slerp || t.times.len().checked_mul(4) != Some(t.values.len()) {
            return Err(Error::KeyShape);
        }
        // This path changes existing keys only. Require every authored
        // angular key to coincide with actual key time (clip endpoint may
        // be represented by its terminal rounded Float32 key).
        for k in &h.keys {
            if k.time == duration {
                if t.times
                    .last()
                    .is_none_or(|v| v.to_bits() != (duration as f32).to_bits())
                {
                    return Err(Error::KeyShape);
                }
            } else {
                exact_rotation_key(bake, &bone.id, k.time).map_err(|_| Error::KeyShape)?;
            }
        }
        for (key, &f) in t.times.iter().enumerate() {
            let time = f64::from(f).min(duration);
            let mut q = sample_q(
                owner,
                &bake.sample(time).map_err(Error::CandidateValidation)?,
            )?;
            let old: [f32; 4] = t.values[key * 4..key * 4 + 4]
                .try_into()
                .map_err(|_| Error::KeyShape)?;
            q[h.joint] = old.map(f64::from);
            let edit = plan
                .sample(time, &q)
                .map_err(Error::Kernel)?
                .into_iter()
                .find(|e| e.joint == h.joint)
                .ok_or(Error::KeyShape)?;
            let new = edit.value_xyzw.map(|x| x as f32);
            if old.map(f32::to_bits) != new.map(f32::to_bits) {
                if replacements.len() >= MAX_BAKED_EDITS {
                    return Err(Error::Budget);
                }
                replacements.push((track, key, new));
            }
        }
    }
    if replacements.is_empty() {
        return Err(Error::NoMotion);
    }
    let candidate = bake
        .private_rotation_candidate(&replacements)
        .map_err(Error::CandidateValidation)?;
    full_motion_guard(owner, &candidate).map_err(|_| Error::MotionLimits)?;
    let mut holder = palette_holder(&owner.target);
    let mut report = Report {
        affected_bone_ids: affected
            .iter()
            .map(|&i| owner.trusted.bones[i].id.clone())
            .collect(),
        outside_support_fractions: plan.outside_support_fractions().collect(),
        edited_keys: replacements.len(),
        validated_samples: 0,
        max_rotation_sample_error_rad: 0.,
        max_native_point_error_m: 0.,
        max_held_out_displacement_m: 0.,
        gap_extrema_metres: vec![[f64::INFINITY, 0.]; request.gaps.len()],
        max_gap_change_metres: vec![0.; request.gaps.len()],
    };
    let mut canonical_gap_change = vec![0.0_f64; request.gaps.len()];
    let mut native_gap_change = vec![0.0_f64; request.gaps.len()];
    for time in times {
        let old = bake.sample(time).map_err(Error::CandidateValidation)?;
        let new = candidate.sample(time).map_err(Error::CandidateValidation)?;
        if !exact_unselected(&old, &new, &selected) {
            return Err(Error::CandidateValidation(
                "Unselected gait channels changed".into(),
            ));
        }
        let base = sample_q(owner, &old)?;
        let got = sample_q(owner, &new)?;
        for e in plan.sample(time, &base).map_err(Error::Kernel)? {
            let d = q_distance(e.value_xyzw, got[e.joint])?;
            if d > request.max_rotation_sample_error_rad {
                return Err(Error::CurveMismatch {
                    time_bits: time.to_bits(),
                });
            }
            report.max_rotation_sample_error_rad = report.max_rotation_sample_error_rad.max(d);
        }
        let before = geom
            .evaluate(&mut holder, &sample_plan, &old)
            .map_err(|e| fail_frame(time, e))?;
        let after = geom
            .evaluate(&mut holder, &sample_plan, &new)
            .map_err(|e| fail_frame(time, e))?;
        for &slot in &locked {
            let node = geom.joint_nodes[slot];
            if before.world[node]
                .0
                .iter()
                .zip(after.world[node].0)
                .any(|(a, b)| a.to_bits() != b.to_bits())
            {
                return Err(fail_frame(time, PoseProposalError::LockedGeometry));
            }
        }
        for (path, (a, b)) in [
            (&before.canonical, &after.canonical),
            (&before.native, &after.native),
        ]
        .into_iter()
        .enumerate()
        {
            let gaps = request
                .gaps
                .iter()
                .map(|g| GapWitness {
                    a: b[&g.points[0]],
                    b: b[&g.points[1]],
                    allowed: band_at(&g.keys, time),
                })
                .collect::<Vec<_>>();
            let held = request
                .held_out_positions
                .iter()
                .map(|i| HeldOutWitness {
                    before: a[i],
                    after: b[i],
                    max_displacement: request.max_held_out_displacement_m,
                })
                .collect::<Vec<_>>();
            verify_surface_witnesses(&gaps, &held).map_err(|_| Error::Witness {
                time_bits: time.to_bits(),
            })?;
            for (i, g) in gaps.iter().enumerate() {
                let d = norm(sub(g.a, g.b));
                let [left, right] = request.gaps[i].points;
                let old_d = norm(sub(a[&left], a[&right]));
                let change = (d - old_d).abs();
                let maximum = if path == 0 {
                    &mut canonical_gap_change[i]
                } else {
                    &mut native_gap_change[i]
                };
                *maximum = maximum.max(change);
                report.gap_extrema_metres[i][0] = report.gap_extrema_metres[i][0].min(d);
                report.gap_extrema_metres[i][1] = report.gap_extrema_metres[i][1].max(d);
            }
            for h in held {
                report.max_held_out_displacement_m = report
                    .max_held_out_displacement_m
                    .max(norm(sub(h.before, h.after)));
            }
        }
        report.validated_samples += 1;
        report.max_native_point_error_m = report
            .max_native_point_error_m
            .max(before.max_error)
            .max(after.max_error);
    }
    for (i, g) in request.gaps.iter().enumerate() {
        let measured = canonical_gap_change[i].min(native_gap_change[i]);
        if measured < g.min_gap_change_metres {
            return Err(Error::NoMotion);
        }
        report.max_gap_change_metres[i] = measured;
    }
    Ok(PrivateArticulation {
        candidate,
        base: request.expected_base.clone(),
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_gap_bounds_and_quaternion_distance() {
        let keys = [
            GapBandKey {
                time: 0.,
                allowed_metres: [0., 0.01],
            },
            GapBandKey {
                time: 1.,
                allowed_metres: [0.02, 0.05],
            },
        ];
        assert!(valid_band(&keys, 1.));
        assert_eq!(band_at(&keys, 0.), keys[0].allowed_metres);
        assert_eq!(band_at(&keys, 1.), keys[1].allowed_metres);
        assert!((band_at(&keys, 0.5)[1] - 0.03).abs() < 1e-14);
        assert_eq!(q_distance([0., 0., 0., 1.], [0., 0., 0., -1.]).unwrap(), 0.);
        let a = 0.004_f64;
        assert!(
            (q_distance([0., 0., 0., 1.], [a.sin(), 0., 0., a.cos()]).unwrap() - 2. * a).abs()
                < 1e-14
        );
    }
}
