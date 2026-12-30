//! Standalone frame-sampled split-body Remix candidate. No application owner,
//! exporter, interpolation-loss-free document commit or scene mutation.
use m2m_document::{AnimationBone, AnimationRestTransform, MAX_BONES, MAX_CHANNELS};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub mod boundary;
pub mod source_digest;
pub mod source_manifest;

pub use m2m_document::MAX_FRAME_INTERVALS;
pub const MAX_SAMPLE_VALUES: usize = 16_000_000;
pub const MAX_UPRIGHT_ROTATION_SAMPLES: usize = 16_000_000;
const UNIT_TOLERANCE: f64 = 1e-4;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RigBinding {
    pub identifier: String,
    pub fingerprint: String,
    pub bones: Vec<AnimationBone>,
    pub rest: Vec<AnimationRestTransform>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Property {
    Position,
    Quaternion,
    Scale,
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackMode {
    Linear,
    Step,
    Slerp,
    Mixed,
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub bone_id: String,
    pub property: Property,
    pub mode: TrackMode,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceClip {
    pub rig: RigBinding,
    pub duration: f64,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SampledRemix {
    pub duration: f64,
    pub frame_times: Vec<f32>,
    // Lower first, upper second; original source order within each partition.
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemixError {
    InvalidRig,
    RigMismatch,
    UnknownUpperRoot,
    UpperRootIsSkeletonRoot,
    UnknownBone(String),
    DuplicateTrack(String, Property),
    UnsupportedProperty(String),
    UnsupportedInterpolation(String, Property),
    InvalidTrack(String, Property),
    InvalidDuration,
    InvalidFrameRate,
    UnrepresentableDuration,
    FrameLimit,
    SampleLimit,
    NonFiniteSample(String, Property),
}

fn unit(values: &[f64]) -> bool {
    values.iter().all(|v| v.is_finite())
        && (values.iter().map(|v| v * v).sum::<f64>().sqrt() - 1.0).abs() <= UNIT_TOLERANCE
}

fn valid_rig(rig: &RigBinding) -> bool {
    if rig.identifier.is_empty()
        || rig.fingerprint.len() != 64
        || !rig.fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
        || rig.bones.is_empty()
        || rig.bones.len() > MAX_BONES
        || rig.bones.len() != rig.rest.len()
    {
        return false;
    }
    let parents: HashMap<_, _> = rig
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id.as_str(), (i, b.parent_id.as_deref())))
        .collect();
    if parents.len() != rig.bones.len() {
        return false;
    }
    for (i, (bone, rest)) in rig.bones.iter().zip(&rig.rest).enumerate() {
        if usize::from(bone.index) != i
            || bone.id != format!("{}:bone:{:03}", rig.identifier, i)
            || !unit(&rest.quaternion)
            || !rest
                .position
                .iter()
                .chain(&rest.scale)
                .all(|v| v.is_finite())
            || rest.scale.contains(&0.0)
        {
            return false;
        }
        let mut current = Some(bone.id.as_str());
        let mut visited = HashSet::new();
        while let Some(id) = current {
            if !visited.insert(id) {
                return false;
            }
            let Some((_, parent)) = parents.get(id) else {
                return false;
            };
            current = *parent;
        }
    }
    rig.bones.iter().filter(|b| b.parent_id.is_none()).count() == 1
}

/// Partition by trusted stable parent graph, never by display name or prefix.
pub fn upper_partition<'a>(
    rig: &'a RigBinding,
    upper_root: &str,
) -> Result<HashSet<&'a str>, RemixError> {
    if !valid_rig(rig) {
        return Err(RemixError::InvalidRig);
    }
    let root = rig
        .bones
        .iter()
        .find(|b| b.id == upper_root)
        .ok_or(RemixError::UnknownUpperRoot)?;
    if root.parent_id.is_none() {
        return Err(RemixError::UpperRootIsSkeletonRoot);
    }
    let parents: HashMap<_, _> = rig
        .bones
        .iter()
        .map(|b| (b.id.as_str(), b.parent_id.as_deref()))
        .collect();
    let mut upper = HashSet::new();
    for bone in &rig.bones {
        let mut id = Some(bone.id.as_str());
        while let Some(current) = id {
            if current == upper_root {
                upper.insert(bone.id.as_str());
                break;
            }
            id = parents[current];
        }
    }
    Ok(upper)
}

/// Exact Float32 display-key schedule used by the corrected ComposerClipBuilder.
pub fn frame_times(duration: f64, fps: f64) -> Result<Vec<f32>, RemixError> {
    m2m_document::frame_times(duration, fps).map_err(|error| match error {
        m2m_document::FrameScheduleError::InvalidDuration => RemixError::InvalidDuration,
        m2m_document::FrameScheduleError::InvalidFrameRate => RemixError::InvalidFrameRate,
        m2m_document::FrameScheduleError::UnrepresentableDuration => {
            RemixError::UnrepresentableDuration
        }
        m2m_document::FrameScheduleError::FrameLimit => RemixError::FrameLimit,
    })
}

fn stride(property: Property) -> usize {
    match property {
        Property::Position | Property::Scale => 3,
        Property::Quaternion => 4,
        Property::Unsupported => 0,
    }
}

fn validate_clip(clip: &SourceClip, rig: &RigBinding) -> Result<(), RemixError> {
    if &clip.rig != rig {
        return Err(RemixError::RigMismatch);
    }
    if !clip.duration.is_finite() || clip.duration < 0.0 {
        return Err(RemixError::InvalidDuration);
    }
    if clip.tracks.len() > MAX_CHANNELS {
        return Err(RemixError::SampleLimit);
    }
    let end = clip.duration as f32;
    if !end.is_finite() || (clip.duration > 0.0 && end == 0.0) {
        return Err(RemixError::UnrepresentableDuration);
    }
    let ids: HashSet<_> = rig.bones.iter().map(|b| b.id.as_str()).collect();
    let mut seen = HashSet::new();
    let mut total = 0usize;
    for t in &clip.tracks {
        if !ids.contains(t.bone_id.as_str()) {
            return Err(RemixError::UnknownBone(t.bone_id.clone()));
        }
        if !seen.insert((t.bone_id.as_str(), t.property)) {
            return Err(RemixError::DuplicateTrack(t.bone_id.clone(), t.property));
        }
        let width = stride(t.property);
        if width == 0 {
            return Err(RemixError::UnsupportedProperty(t.bone_id.clone()));
        }
        if !matches!(
            (t.property, t.mode),
            (
                Property::Position | Property::Scale,
                TrackMode::Linear | TrackMode::Step
            ) | (Property::Quaternion, TrackMode::Slerp | TrackMode::Step)
        ) {
            return Err(RemixError::UnsupportedInterpolation(
                t.bone_id.clone(),
                t.property,
            ));
        }
        total = total
            .checked_add(t.values.len())
            .ok_or(RemixError::SampleLimit)?;
        if total > MAX_SAMPLE_VALUES {
            return Err(RemixError::SampleLimit);
        }
        if t.times.is_empty()
            || t.times.len().checked_mul(width) != Some(t.values.len())
            || t.times
                .iter()
                .any(|time| !time.is_finite() || *time < 0.0 || *time > end)
            || t.times.windows(2).any(|w| w[0] >= w[1])
            || t.values.iter().any(|v| !v.is_finite())
            || (t.property == Property::Quaternion
                && t.values
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|q| !unit(&q.map(f64::from))))
        {
            return Err(RemixError::InvalidTrack(t.bone_id.clone(), t.property));
        }
    }
    Ok(())
}

// The source/output Float32 boundary is deliberate. Three computes interpolants
// in JS double precision and stores each sampled value in its Float32 array.
fn sample(track: &Track, time: f64, output: &mut Vec<f32>) {
    let n = track.times.len();
    let w = stride(track.property);
    let at = |i: usize| &track.values[i * w..(i + 1) * w];
    // A time strictly before the first key clamps to its stored value.
    // Exactly on the first key (multi-key track), Three evaluates the first
    // interval at t=0; near-angle SLERP normalizes quantized input there.
    // Real Dodge_back_RM proved <= would subtly disagree with live preview.
    if time < f64::from(track.times[0]) {
        output.extend_from_slice(at(0));
        return;
    }
    if time >= f64::from(track.times[n - 1]) {
        output.extend_from_slice(at(n - 1));
        return;
    }
    let upper = track.times.partition_point(|t| f64::from(*t) <= time);
    let a = at(upper - 1);
    let b = at(upper);
    if track.mode == TrackMode::Step {
        output.extend_from_slice(a);
        return;
    }
    let t = (time - f64::from(track.times[upper - 1]))
        / (f64::from(track.times[upper]) - f64::from(track.times[upper - 1]));
    if track.mode == TrackMode::Linear {
        output.extend(
            a.iter()
                .zip(b)
                .map(|(x, y)| (f64::from(*x) * (1.0 - t) + f64::from(*y) * t) as f32),
        );
    } else {
        let a: [f64; 4] = std::array::from_fn(|i| f64::from(a[i]));
        let mut b: [f64; 4] = std::array::from_fn(|i| f64::from(b[i]));
        if a == b {
            output.extend(a.map(|v| v as f32));
            return;
        }
        let mut dot = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        if dot < 0.0 {
            b = b.map(|v| -v);
            dot = -dot;
        }
        let mut result: [f64; 4];
        if dot < 0.9995 {
            let theta = dot.acos();
            let sin = theta.sin();
            let x = ((1.0 - t) * theta).sin() / sin;
            let y = (t * theta).sin() / sin;
            result = std::array::from_fn(|i| a[i] * x + b[i] * y);
        } else {
            result = std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t);
            let scale = 1.0 / result.iter().map(|v| v * v).sum::<f64>().sqrt();
            result = result.map(|v| v * scale);
        }
        output.extend(result.map(|v| v as f32));
    }
}

/// Full library/baked clip sampling without the intentionally smaller editable
/// AnimationDocument/MCP draft limit. Validate actual trusted rig and all
/// tracks once, then reuse the existing qualified Float32 interpolant.
#[derive(Debug, Clone)]
pub struct ValidatedSource {
    clip: SourceClip,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SampledSourceValue {
    pub bone_id: String,
    pub property: Property,
    pub values: Vec<f32>,
}
impl ValidatedSource {
    pub fn new(clip: SourceClip, trusted: &RigBinding) -> Result<Self, RemixError> {
        if !valid_rig(trusted) {
            return Err(RemixError::InvalidRig);
        }
        validate_clip(&clip, trusted)?;
        Ok(Self { clip })
    }
    pub fn clip(&self) -> &SourceClip {
        &self.clip
    }
    pub fn at(&self, time: f64) -> Result<Vec<SampledSourceValue>, RemixError> {
        if !time.is_finite() || time < 0. || time > self.clip.duration {
            return Err(RemixError::InvalidDuration);
        }
        let mut rows = Vec::with_capacity(self.clip.tracks.len());
        for t in &self.clip.tracks {
            let mut values = Vec::with_capacity(stride(t.property));
            sample(t, time, &mut values);
            if values.iter().any(|v| !v.is_finite()) {
                return Err(RemixError::NonFiniteSample(t.bone_id.clone(), t.property));
            }
            rows.push(SampledSourceValue {
                bone_id: t.bone_id.clone(),
                property: t.property,
                values,
            });
        }
        Ok(rows)
    }
}

/// Actual ordered ancestors above the upper root, excluding the skeleton's
/// top bone. Root motion remains exclusively owned by the lower source.
pub fn upright_parent_chain<'a>(
    rig: &'a RigBinding,
    upper_root: &str,
) -> Result<Vec<&'a str>, RemixError> {
    upper_partition(rig, upper_root)?;
    let bones: HashMap<_, _> = rig.bones.iter().map(|b| (b.id.as_str(), b)).collect();
    let mut ancestors = Vec::new();
    let mut parent = bones[upper_root].parent_id.as_deref();
    while let Some(id) = parent {
        let bone = bones[id];
        if bone.parent_id.is_some() {
            ancestors.push(id);
        }
        parent = bone.parent_id.as_deref();
    }
    ancestors.reverse();
    Ok(ancestors)
}

type Quaternion = [f64; 4];

fn quat_mul(a: Quaternion, b: Quaternion) -> Quaternion {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        ax * bw + aw * bx + ay * bz - az * by,
        ay * bw + aw * by + az * bx - ax * bz,
        az * bw + aw * bz + ax * by - ay * bx,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn source_time(time: f32, frame: usize, frames: usize, source: f64, combined: f64) -> f64 {
    if frame + 1 == frames {
        source
    } else {
        f64::from(time)
            * if combined > 0.0 {
                source / combined
            } else {
                0.0
            }
    }
}

struct RotationInput<'a> {
    track: Option<&'a Track>,
    // Three's fallback rotations are stored in the same Float32 samples as
    // animated quaternions. Use the explicitly supplied actual rig rest value.
    rest: Quaternion,
}
impl RotationInput<'_> {
    fn at(&self, time: f64, scratch: &mut Vec<f32>) -> Quaternion {
        if let Some(track) = self.track {
            scratch.clear();
            sample(track, time, scratch);
            std::array::from_fn(|i| f64::from(scratch[i]))
        } else {
            self.rest
        }
    }
}

fn upright_track(
    upper: &SourceClip,
    lower: &SourceClip,
    rig: &RigBinding,
    upper_root: &str,
    times: &[f32],
    duration: f64,
) -> Result<Track, RemixError> {
    let chain = upright_parent_chain(rig, upper_root)?;
    fn source_rotation(clip: &SourceClip) -> HashMap<&str, &Track> {
        clip.tracks
            .iter()
            .filter(|t| t.property == Property::Quaternion)
            .map(|t| (t.bone_id.as_str(), t))
            .collect()
    }
    fn rotation<'a>(
        tracks: &HashMap<&str, &'a Track>,
        rest: Quaternion,
        id: &str,
    ) -> RotationInput<'a> {
        RotationInput {
            track: tracks.get(id).copied(),
            rest: rest.map(|v| f64::from(v as f32)),
        }
    }
    let upper_rot = source_rotation(upper);
    let lower_rot = source_rotation(lower);
    let bones: HashMap<_, _> = rig
        .bones
        .iter()
        .map(|b| (b.id.as_str(), usize::from(b.index)))
        .collect();
    let rest = |id: &str| rig.rest[bones[id]].quaternion;
    let upper_chain: Vec<_> = chain
        .iter()
        .map(|id| rotation(&upper_rot, rest(id), id))
        .collect();
    let lower_chain: Vec<_> = chain
        .iter()
        .map(|id| rotation(&lower_rot, rest(id), id))
        .collect();
    let root = rotation(&upper_rot, rest(upper_root), upper_root);
    let mut scratch = Vec::with_capacity(4);
    let mut values = Vec::with_capacity(times.len() * 4);
    let mut previous: Option<Quaternion> = None;
    for (frame, &time) in times.iter().enumerate() {
        let upper_time = source_time(time, frame, times.len(), upper.duration, duration);
        let lower_time = source_time(time, frame, times.len(), lower.duration, duration);
        let mut a = [0., 0., 0., 1.];
        let mut b = [0., 0., 0., 1.];
        for (u, l) in upper_chain.iter().zip(&lower_chain) {
            a = quat_mul(a, u.at(upper_time, &mut scratch));
            b = quat_mul(b, l.at(lower_time, &mut scratch));
        }
        // Three Quaternion.invert is conjugation for the validated unit input
        // chain. Keep multiplication order and normalize final q, not frames
        // independently. Sign comparison uses prior f64 result as in source.
        let inverse_b = [-b[0], -b[1], -b[2], b[3]];
        let mut result = quat_mul(quat_mul(inverse_b, a), root.at(upper_time, &mut scratch));
        let length = result.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !length.is_finite() || length <= f64::EPSILON {
            return Err(RemixError::NonFiniteSample(
                upper_root.into(),
                Property::Quaternion,
            ));
        }
        result = result.map(|v| v / length);
        if previous.is_some_and(|p| result.iter().zip(p).map(|(x, y)| x * y).sum::<f64>() < 0.0) {
            result = result.map(|v| -v);
        }
        previous = Some(result);
        values.extend(result.map(|v| v as f32));
    }
    Ok(Track {
        bone_id: upper_root.into(),
        property: Property::Quaternion,
        mode: TrackMode::Slerp,
        times: times.to_vec(),
        values,
    })
}

/// Produce the actual sampled grid, not a lossless authoring/export document.
/// Source uniform STEP events between grid points are intentionally represented
/// only at sampled times. Mixed/unknown modes and non-bone properties refuse.
pub fn compose(
    upper: &SourceClip,
    lower: &SourceClip,
    rig: &RigBinding,
    upper_root: &str,
    fps: f64,
) -> Result<SampledRemix, RemixError> {
    compose_impl(upper, lower, rig, upper_root, fps, false)
}

/// Same sampled-grid contract as compose, additionally upright-compensating
/// the actual upper root. Existing quaternion track position in output is
/// retained, or a new one is appended exactly as the live Composer does.
pub fn compose_upright(
    upper: &SourceClip,
    lower: &SourceClip,
    rig: &RigBinding,
    upper_root: &str,
    fps: f64,
) -> Result<SampledRemix, RemixError> {
    compose_impl(upper, lower, rig, upper_root, fps, true)
}

fn compose_impl(
    upper: &SourceClip,
    lower: &SourceClip,
    rig: &RigBinding,
    upper_root: &str,
    fps: f64,
    upright: bool,
) -> Result<SampledRemix, RemixError> {
    let partition = upper_partition(rig, upper_root)?;
    validate_clip(upper, rig)?;
    validate_clip(lower, rig)?;
    let duration = upper.duration.max(lower.duration);
    let times = frame_times(duration, fps)?;
    let selected = lower
        .tracks
        .iter()
        .filter(|t| !partition.contains(t.bone_id.as_str()))
        .map(|t| (t, lower.duration))
        .chain(
            upper
                .tracks
                .iter()
                .filter(|t| partition.contains(t.bone_id.as_str()))
                .map(|t| (t, upper.duration)),
        );
    // Include each duplicated time array in the output allocation budget.
    let mut total = times.len();
    for (track, _) in selected.clone() {
        total = total
            .checked_add(
                times
                    .len()
                    .checked_mul(1 + stride(track.property))
                    .ok_or(RemixError::SampleLimit)?,
            )
            .ok_or(RemixError::SampleLimit)?;
        if total > MAX_SAMPLE_VALUES {
            return Err(RemixError::SampleLimit);
        }
    }
    if upright {
        // Bound evaluation work as well as output memory. Each ancestor needs
        // two source samples per frame, plus one actual upper-root sample.
        let chain_len = upright_parent_chain(rig, upper_root)?.len();
        let rotation_samples = times
            .len()
            .checked_mul(2 * chain_len + 1)
            .ok_or(RemixError::SampleLimit)?;
        if rotation_samples > MAX_UPRIGHT_ROTATION_SAMPLES {
            return Err(RemixError::SampleLimit);
        }
        // Reserve even if replacing: temporary upright output must not exceed
        // the allocation budget while the selected track is still held.
        total = total
            .checked_add(times.len().checked_mul(5).ok_or(RemixError::SampleLimit)?)
            .ok_or(RemixError::SampleLimit)?;
        if total > MAX_SAMPLE_VALUES {
            return Err(RemixError::SampleLimit);
        }
    }
    let mut tracks = Vec::new();
    for (track, source_duration) in selected {
        let mut output = Vec::with_capacity(times.len() * stride(track.property));
        for (frame, &time) in times.iter().enumerate() {
            sample(
                track,
                source_time(time, frame, times.len(), source_duration, duration),
                &mut output,
            );
        }
        if output.iter().any(|v| !v.is_finite()) {
            return Err(RemixError::NonFiniteSample(
                track.bone_id.clone(),
                track.property,
            ));
        }
        tracks.push(Track {
            bone_id: track.bone_id.clone(),
            property: track.property,
            mode: track.mode,
            times: times.clone(),
            values: output,
        });
    }
    if upright {
        let root_track = upright_track(upper, lower, rig, upper_root, &times, duration)?;
        if let Some(index) = tracks
            .iter()
            .position(|t| t.bone_id == upper_root && t.property == Property::Quaternion)
        {
            tracks[index] = root_track;
        } else {
            tracks.push(root_track);
        }
    }
    Ok(SampledRemix {
        duration,
        frame_times: times,
        tracks,
    })
}
