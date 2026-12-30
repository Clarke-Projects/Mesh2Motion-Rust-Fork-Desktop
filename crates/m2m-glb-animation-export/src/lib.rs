//! Isolated deterministic skeleton-node animation GLB candidate. The existing
//! TS exporter remains the live owner. This writer never manufactures a mesh,
//! skin, posed transform, rig identity or animation sample.
#![forbid(unsafe_code)]

use m2m_document::{
    AnimationBone, AnimationDocument, AnimationProperty, AnimationRestTransform, AnimationRig,
    Interpolation, MAX_BONES, MAX_CHANNELS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const MAX_EXPORT_BYTES: usize = 32 * 1024 * 1024;
const MAX_CLIPS: usize = 20;
const MAX_NAME: usize = 512;
const QUATERNION_TOLERANCE: f64 = 1e-4;

/// Must come from the trusted owner at the same export snapshot, independently
/// of supplied clip/document. Nodes are in exact catalog order. `snapshot_local`
/// is the actual posed local TRS (as TS snapshot_export_scene exports it), NOT a
/// guessed bind rest. For document conversion, separately verified bind rest is
/// required. The initial candidate does not qualify intervening non-bone nodes.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrustedSkeleton {
    pub rig: AnimationRig,
    pub bones: Vec<AnimationBone>,
    pub snapshot_local: Vec<AnimationRestTransform>,
    pub bind_rest: Option<Vec<AnimationRestTransform>>,
}

/// Already prepared actual display track arrays (e.g. actual library or native
/// Remix). `LINEAR` in glTF means spherical linear interpolation for rotation.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PreparedTrack {
    pub bone_id: String,
    pub property: AnimationProperty,
    pub mode: Interpolation,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PreparedClip {
    pub rig: AnimationRig,
    pub name: String,
    pub duration_seconds: f64,
    pub tracks: Vec<PreparedTrack>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExportError {
    InvalidRig,
    InvalidHierarchy,
    AmbiguousName,
    InvalidSnapshot,
    MissingBindRest,
    BindRestMismatch,
    RigMismatch,
    InvalidDocument,
    MixedInterpolation,
    InvalidClip,
    InvalidTrack,
    UnknownBone,
    DuplicateTrack,
    TimePrecision,
    DurationUnrepresentable,
    SizeLimit,
    Serialization,
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ExportError {}

fn quaternion_valid(values: impl IntoIterator<Item = f64>) -> bool {
    let norm = values.into_iter().map(|x| x * x).sum::<f64>().sqrt();
    norm.is_finite() && (norm - 1.).abs() <= QUATERNION_TOLERANCE
}
fn valid_trs(t: &AnimationRestTransform) -> bool {
    t.position
        .iter()
        .chain(&t.quaternion)
        .chain(&t.scale)
        .all(|x| x.is_finite() && (*x as f32).is_finite())
        && t.scale.iter().all(|x| *x != 0. && (*x as f32) != 0.)
        && quaternion_valid(t.quaternion)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_NAME && !id.chars().any(char::is_control)
}
fn valid_name(name: &str) -> bool {
    // Initial default-naming qualification only. Avoid GLTFLoader/Three
    // PropertyBinding sanitization aliases and ambiguous external name binding.
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn rig_index(rig: &TrustedSkeleton) -> Result<HashMap<&str, usize>, ExportError> {
    if !valid_id(&rig.rig.identifier)
        || rig.rig.fingerprint.len() != 64
        || !rig.rig.fingerprint.bytes().all(|x| x.is_ascii_hexdigit())
        || rig.bones.is_empty()
        || rig.bones.len() > MAX_BONES
    {
        return Err(ExportError::InvalidRig);
    }
    if rig.snapshot_local.len() != rig.bones.len() || !rig.snapshot_local.iter().all(valid_trs) {
        return Err(ExportError::InvalidSnapshot);
    }
    if rig
        .bind_rest
        .as_ref()
        .is_some_and(|rest| rest.len() != rig.bones.len() || !rest.iter().all(valid_trs))
    {
        return Err(ExportError::InvalidRig);
    }
    let mut ids = HashMap::new();
    let mut names = HashSet::new();
    let mut indices = HashSet::new();
    for (i, bone) in rig.bones.iter().enumerate() {
        if !valid_id(&bone.id)
            || ids.insert(bone.id.as_str(), i).is_some()
            || !indices.insert(bone.index)
        {
            return Err(ExportError::InvalidRig);
        }
        if !valid_name(&bone.display_name) || !names.insert(&bone.display_name) {
            return Err(ExportError::AmbiguousName);
        }
    }
    for (i, bone) in rig.bones.iter().enumerate() {
        let mut current = bone.parent_id.as_deref();
        let mut seen = HashSet::from([i]);
        while let Some(parent) = current {
            let index = *ids.get(parent).ok_or(ExportError::InvalidHierarchy)?;
            if !seen.insert(index) {
                return Err(ExportError::InvalidHierarchy);
            }
            current = rig.bones[index].parent_id.as_deref();
        }
    }
    Ok(ids)
}
fn path(property: AnimationProperty) -> &'static str {
    match property {
        AnimationProperty::Position => "translation",
        AnimationProperty::Quaternion => "rotation",
        AnimationProperty::Scale => "scale",
    }
}
fn components(property: AnimationProperty) -> usize {
    if property == AnimationProperty::Quaternion {
        4
    } else {
        3
    }
}
fn valid_mode(property: AnimationProperty, mode: Interpolation) -> bool {
    mode == Interpolation::Step
        || if property == AnimationProperty::Quaternion {
            mode == Interpolation::Slerp
        } else {
            mode == Interpolation::Linear
        }
}
fn animation_name(name: &str) -> Result<String, ExportError> {
    if name.trim().is_empty() || name.len() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(ExportError::InvalidClip);
    }
    // Existing StepExportToFile replaces each whitespace run with '_'.
    let mut result = String::new();
    let mut in_whitespace = false;
    for c in name.chars() {
        if matches!(c, '\u{0009}'..='\u{000D}' | '\u{0020}' | '\u{00A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
        {
            if !in_whitespace {
                result.push('_')
            }
            in_whitespace = true;
        } else {
            result.push(c);
            in_whitespace = false;
        }
    }
    Ok(result)
}

/// Exact shared-domain validation plus explicit bind-rest evidence. Converts
/// document values once to the same Float32 boundary as Three. A final key's
/// mode is not outgoing; STEP held-tail behavior matches conversion.ts. If no
/// represented track reaches the declared duration we refuse rather than lose
/// continuous-only tail duration (core glTF carries it only through times).
pub fn prepare_document(
    rig: &TrustedSkeleton,
    doc: &AnimationDocument,
) -> Result<PreparedClip, ExportError> {
    rig_index(rig)?;
    if doc.rig != rig.rig || doc.bones != rig.bones {
        return Err(ExportError::RigMismatch);
    }
    let rest = rig.bind_rest.as_ref().ok_or(ExportError::MissingBindRest)?;
    let source_rest = doc
        .rest_transforms
        .as_ref()
        .ok_or(ExportError::MissingBindRest)?;
    if source_rest != rest {
        return Err(ExportError::BindRestMismatch);
    }
    if doc.validate(&rig.rig.fingerprint, &rig.bones).is_err() || doc.channels.is_empty() {
        return Err(ExportError::InvalidDocument);
    }
    let mut tracks = Vec::with_capacity(doc.channels.len());
    for channel in &doc.channels {
        let frames = &channel.keyframes;
        let segments = &frames[..frames.len() - 1];
        let step = segments
            .iter()
            .any(|k| k.interpolation == Interpolation::Step);
        let continuous = segments
            .iter()
            .any(|k| k.interpolation != Interpolation::Step);
        if step && continuous {
            return Err(ExportError::MixedInterpolation);
        }
        let mode = if step || (frames.len() == 1 && frames[0].interpolation == Interpolation::Step)
        {
            Interpolation::Step
        } else if channel.property == AnimationProperty::Quaternion {
            Interpolation::Slerp
        } else {
            Interpolation::Linear
        };
        let mut times: Vec<f32> = frames.iter().map(|k| k.time_seconds as f32).collect();
        let mut values: Vec<f32> = frames
            .iter()
            .flat_map(|k| k.values.iter().map(|v| *v as f32))
            .collect();
        if times.windows(2).any(|p| p[1] <= p[0]) {
            return Err(ExportError::TimePrecision);
        }
        let duration = doc.clip.duration_seconds as f32;
        if mode == Interpolation::Step
            && duration > *times.last().ok_or(ExportError::InvalidTrack)?
        {
            times.push(duration);
            let last = &frames[frames.len() - 1];
            values.extend(last.values.iter().map(|v| *v as f32));
        }
        tracks.push(PreparedTrack {
            bone_id: channel.bone_id.clone(),
            property: channel.property,
            mode,
            times,
            values,
        });
    }
    let clip = PreparedClip {
        rig: doc.rig.clone(),
        name: doc.clip.name.clone(),
        duration_seconds: doc.clip.duration_seconds,
        tracks,
    };
    validate_clip(&clip, rig, &rig_index(rig)?)?;
    Ok(clip)
}

fn validate_clip(
    clip: &PreparedClip,
    rig: &TrustedSkeleton,
    ids: &HashMap<&str, usize>,
) -> Result<usize, ExportError> {
    if clip.rig != rig.rig {
        return Err(ExportError::RigMismatch);
    }
    animation_name(&clip.name)?;
    if !clip.duration_seconds.is_finite()
        || !(0. ..=3600.).contains(&clip.duration_seconds)
        || clip.tracks.is_empty()
        || clip.tracks.len() > MAX_CHANNELS
    {
        return Err(ExportError::InvalidClip);
    }
    let duration = clip.duration_seconds as f32;
    if clip.duration_seconds > 0. && duration == 0. {
        return Err(ExportError::DurationUnrepresentable);
    }
    let mut end = 0f32;
    let mut keys = HashSet::new();
    let mut bytes = 0usize;
    for track in &clip.tracks {
        if !ids.contains_key(track.bone_id.as_str()) {
            return Err(ExportError::UnknownBone);
        }
        if !keys.insert((&track.bone_id, path(track.property))) {
            return Err(ExportError::DuplicateTrack);
        }
        let width = components(track.property);
        if !valid_mode(track.property, track.mode)
            || track.times.is_empty()
            || track.times.len().checked_mul(width) != Some(track.values.len())
            || track
                .times
                .iter()
                .any(|x| !x.is_finite() || *x < 0. || *x > duration)
            || track.values.iter().any(|x| !x.is_finite())
        {
            return Err(ExportError::InvalidTrack);
        }
        if track.times.windows(2).any(|p| p[1] <= p[0]) {
            return Err(ExportError::TimePrecision);
        }
        if track.property == AnimationProperty::Quaternion
            && track
                .values
                .as_chunks::<4>()
                .0
                .iter()
                .any(|q| !quaternion_valid(q.iter().map(|v| f64::from(*v))))
        {
            return Err(ExportError::InvalidTrack);
        }
        end = end.max(*track.times.last().ok_or(ExportError::InvalidTrack)?);
        bytes = bytes
            .checked_add(
                track
                    .times
                    .len()
                    .checked_add(track.values.len())
                    .and_then(|n| n.checked_mul(4))
                    .ok_or(ExportError::SizeLimit)?,
            )
            .ok_or(ExportError::SizeLimit)?;
        if bytes > MAX_EXPORT_BYTES {
            return Err(ExportError::SizeLimit);
        }
    }
    if end != duration {
        return Err(ExportError::DurationUnrepresentable);
    }
    Ok(bytes)
}

fn push_accessor(
    data: &[f32],
    width: usize,
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
) -> usize {
    let view = views.len();
    let offset = bin.len();
    for v in data {
        bin.extend(v.to_le_bytes())
    }
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":bin.len()-offset}));
    let mut lo = vec![f32::INFINITY; width];
    let mut hi = vec![f32::NEG_INFINITY; width];
    for values in data.chunks_exact(width) {
        for (i, v) in values.iter().enumerate() {
            lo[i] = lo[i].min(*v);
            hi[i] = hi[i].max(*v)
        }
    }
    let index = accessors.len();
    accessors.push(json!({"bufferView":view,"componentType":5126,"count":data.len()/width,"type":match width{1=>"SCALAR",3=>"VEC3",4=>"VEC4",_=>unreachable!("checked component width")},"min":lo,"max":hi}));
    index
}

/// Deterministically writes GLB v2, one scene of explicit skeleton nodes with
/// exact prepared tracks. No skin (no mesh), no extras or invented ancestors,
/// no names remapping, no unsupported property or mixed interpolation fallback.
/// Returns bytes only; all file/owner/approval concerns stay with the caller.
pub fn write_animation_glb(
    rig: &TrustedSkeleton,
    clips: &[PreparedClip],
) -> Result<Vec<u8>, ExportError> {
    let ids = rig_index(rig)?;
    if clips.is_empty() || clips.len() > MAX_CLIPS {
        return Err(ExportError::InvalidClip);
    }
    let mut total = 0usize;
    let mut names = HashSet::new();
    for clip in clips {
        if !names.insert(animation_name(&clip.name)?) {
            return Err(ExportError::AmbiguousName);
        }
        total = total
            .checked_add(validate_clip(clip, rig, &ids)?)
            .ok_or(ExportError::SizeLimit)?;
        if total > MAX_EXPORT_BYTES {
            return Err(ExportError::SizeLimit);
        }
    }
    let mut children = vec![Vec::<usize>::new(); rig.bones.len()];
    let mut roots = Vec::new();
    for (i, b) in rig.bones.iter().enumerate() {
        if let Some(parent) = b.parent_id.as_deref() {
            children[ids[parent]].push(i)
        } else {
            roots.push(i)
        }
    }
    let nodes:Vec<Value>=rig.bones.iter().zip(&rig.snapshot_local).enumerate().map(|(i,(bone,t))|{
        let mut node=json!({"name":bone.display_name,"translation":t.position,"rotation":t.quaternion,"scale":t.scale});
        if !children[i].is_empty(){node["children"]=json!(children[i]);}node
    }).collect();
    let mut bin = Vec::with_capacity(total);
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut animations = Vec::new();
    for clip in clips {
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        for track in &clip.tracks {
            let input = push_accessor(&track.times, 1, &mut bin, &mut views, &mut accessors);
            let output = push_accessor(
                &track.values,
                components(track.property),
                &mut bin,
                &mut views,
                &mut accessors,
            );
            let sampler = samplers.len();
            samplers.push(json!({"input":input,"output":output,"interpolation":if track.mode==Interpolation::Step{"STEP"}else{"LINEAR"}}));
            channels.push(json!({"sampler":sampler,"target":{"node":ids[track.bone_id.as_str()],"path":path(track.property)}}));
        }
        animations.push(
            json!({"name":animation_name(&clip.name)?,"samplers":samplers,"channels":channels}),
        );
    }
    let doc = json!({"asset":{"version":"2.0","generator":"Mesh2Motion Rust animation GLB candidate"},"scene":0,"scenes":[{"nodes":roots}],"nodes":nodes,"animations":animations,"buffers":[{"byteLength":bin.len()}],"bufferViews":views,"accessors":accessors});
    let mut json_bytes = serde_json::to_vec(&doc).map_err(|_| ExportError::Serialization)?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ')
    }
    let length = 28usize
        .checked_add(json_bytes.len())
        .and_then(|n| n.checked_add(bin.len()))
        .ok_or(ExportError::SizeLimit)?;
    if length > MAX_EXPORT_BYTES {
        return Err(ExportError::SizeLimit);
    }
    let mut out = Vec::with_capacity(length);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((length as u32).to_le_bytes());
    out.extend((json_bytes.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(json_bytes);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    Ok(out)
}
