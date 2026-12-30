//! Native host bridge for explicit target-local motion limits. Original and
//! retargeted clips use the same validated stable target IDs. Evidence does
//! not itself select limits, add joints, or alter the source asset.
use super::{NativeRetarget, RetargetBake};
use m2m_document::{AnimationProperty, Interpolation};
use m2m_remix::{Property, Track, TrackMode, ValidatedSource};
use m2m_retarget_map::{
    motion_envelope::{
        adapt, authored_evidence_mixed, observe, observe_track, AuthoredEvidence, MotionLimits,
        MotionObservation, RotationInterpolation, RotationKey, RotationTrack,
    },
    GraphMapping,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_QUERY_JOINTS: usize = 128;
const MAX_QUERY_KEYS: usize = 1_000_000;
const SERIALIZED_ANGLE_EPS_RAD: f64 = 1e-6;
const SERIALIZED_SPEED_EPS_RAD_S: f64 = 1e-4;

#[derive(Clone, Debug, PartialEq)]
pub struct MotionLimitSelection {
    pub bone_id: String,
    /// Explicit human-reviewed limits in radians and radians/second.
    /// No implicit use of observed authored maxima, including zero.
    pub limits: MotionLimits,
}

#[derive(Clone, Debug)]
pub struct MotionTakeEvidence {
    pub index: usize,
    pub name: String,
    pub interpolation: Option<RotationInterpolation>,
    pub observation: Option<MotionObservation>,
}

#[derive(Clone, Debug)]
pub struct MotionJointEvidence {
    pub bone_id: String,
    pub display_name: String,
    pub authored: AuthoredEvidence,
    pub takes: Vec<MotionTakeEvidence>,
}

#[derive(Clone, Debug)]
pub struct MotionApplied {
    pub bone_id: String,
    pub before: MotionObservation,
    /// Recomputed from the actual serialized Float32 key arrays.
    pub after: MotionObservation,
    pub excursion_limited_keys: usize,
    pub speed_limited_keys: usize,
    pub cut_avoided_intervals: usize,
}

#[derive(Clone)]
pub(super) struct MotionPolicy {
    target_fingerprint: String,
    source_fingerprint: String,
    mapping: GraphMapping,
    selections: Vec<MotionLimitSelection>,
}

impl MotionPolicy {
    fn is_current(&self, owner: &NativeRetarget) -> bool {
        self.target_fingerprint == owner.trusted.rig.fingerprint
            && self.source_fingerprint == owner.source_fingerprint
            && self.mapping == owner.mapping
    }
}

fn keys(times: &[f32], values: &[f32]) -> Result<Vec<RotationKey>, String> {
    if times.is_empty() || times.len().checked_mul(4) != Some(values.len()) {
        return Err("Invalid target rotation track width".into());
    }
    if times.len() > MAX_QUERY_KEYS {
        return Err("Target rotation track exceeds observation budget".into());
    }
    Ok(times
        .iter()
        .zip(values.as_chunks::<4>().0.iter())
        .map(|(&time, q)| RotationKey {
            time_seconds: f64::from(time),
            local_xyzw: std::array::from_fn(|i| f64::from(q[i])),
        })
        .collect())
}

fn track_mode(track: &Track) -> Result<RotationInterpolation, String> {
    match track.mode {
        TrackMode::Slerp => Ok(RotationInterpolation::Slerp),
        TrackMode::Step => Ok(RotationInterpolation::Step),
        _ => Err("Unsupported original rotation interpolation".into()),
    }
}

fn check_limits(limits: MotionLimits) -> Result<(), String> {
    if (limits.max_excursion_rad.is_none() && limits.max_speed_rad_per_second.is_none())
        || limits
            .max_excursion_rad
            .is_some_and(|x| !x.is_finite() || !(0. ..=std::f64::consts::PI).contains(&x))
        || limits
            .max_speed_rad_per_second
            .is_some_and(|x| !x.is_finite() || x < 0.)
    {
        return Err("Explicit finite angle and/or speed limit required".into());
    }
    Ok(())
}

impl NativeRetarget {
    /// Actual, read-only authored evidence for selected stable target IDs and
    /// take indices. An unavailable selected take is an explicit refusal,
    /// not mistaken for a missing joint channel. Empty take selection reports
    /// no evidence; callers can still select manual limits independently.
    pub fn motion_evidence(
        &self,
        take_indices: &[usize],
        target_ids: &[String],
    ) -> Result<Vec<MotionJointEvidence>, String> {
        if target_ids.len() > MAX_QUERY_JOINTS
            || take_indices.len() > self.original_skeletal_takes.len()
            || target_ids.iter().collect::<BTreeSet<_>>().len() != target_ids.len()
            || take_indices.iter().collect::<BTreeSet<_>>().len() != take_indices.len()
        {
            return Err("Duplicate or over-budget motion evidence selection".into());
        }
        let rest = self
            .trusted
            .bind_rest
            .as_ref()
            .ok_or("Missing target bind rest")?;
        let take_rows = take_indices
            .iter()
            .map(|&index| {
                let take = self
                    .original_skeletal_takes
                    .get(index)
                    .ok_or("Unknown original take index")?;
                let sampler = take
                    .sampler
                    .as_ref()
                    .map_err(|e| format!("Original take {}: {e}", take.name))?;
                let source = sampler.clip();
                if source.rig.identifier != self.trusted.rig.identifier
                    || source.rig.fingerprint != self.trusted.rig.fingerprint
                    || source.rig.bones != self.trusted.bones
                    || &source.rig.rest != rest
                {
                    return Err("Original take target identity changed".into());
                }
                let tracks = source
                    .tracks
                    .iter()
                    .filter(|t| t.property == Property::Quaternion)
                    .map(|t| (t.bone_id.as_str(), t))
                    .collect::<BTreeMap<_, _>>();
                Ok((index, take.name.as_str(), tracks))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut query_keys = 0usize;
        target_ids
            .iter()
            .map(|id| {
                let bone = self
                    .trusted
                    .bones
                    .iter()
                    .find(|b| &b.id == id)
                    .ok_or("Unknown stable target bone ID")?;
                let q = rest
                    .get(usize::from(bone.index))
                    .ok_or("Missing target joint rest")?
                    .quaternion;
                let mut owned = Vec::with_capacity(take_rows.len());
                for (_, _, tracks) in &take_rows {
                    let row = if let Some(track) = tracks.get(id.as_str()) {
                        query_keys = query_keys
                            .checked_add(track.times.len())
                            .filter(|&n| n <= MAX_QUERY_KEYS)
                            .ok_or(
                                "Motion evidence key budget exceeded; select fewer joints/takes",
                            )?;
                        Some((track_mode(track)?, keys(&track.times, &track.values)?))
                    } else {
                        None
                    };
                    owned.push(row);
                }
                let borrowed = owned
                    .iter()
                    .map(|row| {
                        row.as_ref().map(|(mode, keys)| RotationTrack {
                            keys,
                            interpolation: *mode,
                        })
                    })
                    .collect::<Vec<_>>();
                let authored = authored_evidence_mixed(q, &borrowed)
                    .map_err(|e| format!("Motion evidence {id}: {e:?}"))?;
                let takes = take_rows
                    .iter()
                    .zip(borrowed)
                    .map(|((index, name, _), row)| {
                        let observation = row
                            .map(|track| observe_track(q, track))
                            .transpose()
                            .map_err(|e| format!("Motion evidence {id}/{name}: {e:?}"))?;
                        Ok(MotionTakeEvidence {
                            index: *index,
                            name: (*name).to_owned(),
                            interpolation: row.map(|t| t.interpolation),
                            observation,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(MotionJointEvidence {
                    bone_id: id.clone(),
                    display_name: bone.display_name.clone(),
                    authored,
                    takes,
                })
            })
            .collect()
    }

    /// The empty selection restores exact default bake behavior. Successful
    /// replacement is atomic; invalid/stale/duplicate IDs do not change the
    /// previous plan. The caller must enforce dialog/MCP revision guards.
    pub fn set_motion_limits(
        &mut self,
        selections: Vec<MotionLimitSelection>,
    ) -> Result<(), String> {
        if selections.is_empty() {
            self.motion_policy = None;
            return Ok(());
        }
        if !self.can_continue() || selections.len() > self.trusted.bones.len() {
            return Err("Valid mapped target required for motion limits".into());
        }
        let ids = self
            .trusted
            .bones
            .iter()
            .map(|bone| bone.id.as_str())
            .collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        for row in &selections {
            if !ids.contains(row.bone_id.as_str()) || !seen.insert(row.bone_id.as_str()) {
                return Err("Unknown or duplicate stable motion limit target".into());
            }
            check_limits(row.limits)?;
        }
        self.motion_policy = Some(MotionPolicy {
            target_fingerprint: self.trusted.rig.fingerprint.clone(),
            source_fingerprint: self.source_fingerprint.clone(),
            mapping: self.mapping.clone(),
            selections,
        });
        Ok(())
    }

    pub fn motion_limits(&self) -> Result<&[MotionLimitSelection], String> {
        match &self.motion_policy {
            None => Ok(&[]),
            Some(policy) if policy.is_current(self) => Ok(&policy.selections),
            Some(_) => Err("Motion limit target or mapping changed; review selection again".into()),
        }
    }

    /// A common post-bake step for all library previews/exports, after the
    /// existing retarget/direct path and mirroring. Original takes are never
    /// touched. Empty selection returns the exact existing bake with no
    /// re-encoding or track normalization.
    pub(super) fn adapt_bake(&self, mut bake: RetargetBake) -> Result<RetargetBake, String> {
        let selections = self.motion_limits()?;
        if selections.is_empty() {
            return Ok(bake);
        }
        let rest = self
            .trusted
            .bind_rest
            .as_ref()
            .ok_or("Missing target bind rest")?;
        let prev = bake.sampler.clip();
        if bake.clip.rig != self.trusted.rig
            || prev.rig.identifier != self.trusted.rig.identifier
            || prev.rig.fingerprint != self.trusted.rig.fingerprint
            || prev.rig.bones != self.trusted.bones
            || &prev.rig.rest != rest
            || bake.clip.duration_seconds != prev.duration
            || bake.clip.tracks.len() != prev.tracks.len()
        {
            return Err("Motion limit bake identity changed".into());
        }
        let mut source = prev.clone();
        let indices = source
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.property == Property::Quaternion)
            .map(|(i, track)| (track.bone_id.clone(), i))
            .collect::<BTreeMap<_, _>>();
        let mut reports = Vec::with_capacity(selections.len());
        for selection in selections {
            let id = &selection.bone_id;
            let index = *indices
                .get(id)
                .ok_or_else(|| format!("No baked rotation track for {id}"))?;
            let bone = self
                .trusted
                .bones
                .iter()
                .find(|b| &b.id == id)
                .ok_or("Unknown motion target")?;
            let q = rest
                .get(usize::from(bone.index))
                .ok_or("Missing target bind rotation")?
                .quaternion;
            let t = &mut source.tracks[index];
            let out = &mut bake.clip.tracks[index];
            // Existing bake keeps PreparedTrack and SourceClip in exact order.
            // Verify that invariant rather than risking a mismatched write.
            if t.mode != TrackMode::Slerp
                || out.mode != Interpolation::Slerp
                || out.property != AnimationProperty::Quaternion
                || &out.bone_id != id
                || t.times != out.times
                || t.values != out.values
            {
                return Err(format!(
                    "Motion limits require matching SLERP rotation track: {id}"
                ));
            }
            let input = keys(&t.times, &t.values)?;
            let changed = adapt(q, &input, selection.limits)
                .map_err(|e| format!("Motion limit {id}: {e:?}"))?;
            let values = changed
                .keys
                .iter()
                .flat_map(|key| key.local_xyzw.map(|x| x as f32))
                .collect::<Vec<_>>();
            let after = observe(q, &keys(&t.times, &values)?)
                .map_err(|e| format!("Serialized motion limit {id}: {e:?}"))?;
            // Numeric tolerance only for Float32 key roundtrip. Deliberately
            // refuse if a very short interval amplifies quantization error
            // beyond this bound rather than auto-relaxing the user's policy.
            if selection
                .limits
                .max_excursion_rad
                .is_some_and(|cap| after.max_excursion_rad > cap + SERIALIZED_ANGLE_EPS_RAD)
                || selection
                    .limits
                    .max_speed_rad_per_second
                    .zip(after.max_speed_rad_per_second)
                    .is_some_and(|(cap, s)| s > cap + SERIALIZED_SPEED_EPS_RAD_S.max(cap * 1e-5))
            {
                return Err(format!(
                    "Serialized Float32 motion exceeds selected limit: {id}"
                ));
            }
            t.values = values.clone();
            out.values = values;
            reports.push(MotionApplied {
                bone_id: id.clone(),
                before: changed.before,
                after,
                excursion_limited_keys: changed.excursion_limited_keys,
                speed_limited_keys: changed.speed_limited_keys,
                cut_avoided_intervals: changed.cut_avoided_intervals,
            });
        }
        // Both preview and GLB/FBX export consume the same post-limit arrays.
        // Validating the private candidate is atomic at the owner boundary.
        let rig = source.rig.clone();
        bake.sampler = ValidatedSource::new(source, &rig)
            .map_err(|e| format!("Adapted source validation: {e:?}"))?;
        bake.motion_reports = reports;
        Ok(bake)
    }
}
