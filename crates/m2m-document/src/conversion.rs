//! Pure plan for the actual uniform-channel Three.AnimationClip adapter.
//! No mixer, scene, GLB writer, binding sanitization or rest-completion owner.
use crate::{
    create::candidate_validation, AnimationChannel, AnimationDocument, AnimationProperty,
    DocumentCandidateContext, Interpolation, ValidationState, MAX_KEYFRAMES,
};
use std::collections::HashMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelTarget {
    pub bone_id: String,
    pub property: AnimationProperty,
}
impl From<&AnimationChannel> for ChannelTarget {
    fn from(channel: &AnimationChannel) -> Self {
        Self {
            bone_id: channel.bone_id.clone(),
            property: channel.property,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConversionError {
    InvalidDocument(Vec<String>),
    EmptyClip,
    InvalidChannel(ChannelTarget),
    UnresolvedBinding(ChannelTarget),
    InvalidBindingName(ChannelTarget),
    AmbiguousBinding(ChannelTarget),
    UnsupportedMixedInterpolation(ChannelTarget),
    UnrepresentableKeyframeTimes {
        target: ChannelTarget,
        previous: usize,
        next: usize,
    },
    UnrepresentableTrackValue {
        target: ChannelTarget,
        keyframe: usize,
        component: usize,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct UniformChannelSamples {
    pub target: ChannelTarget,
    /// Three uses InterpolateLinear for quaternion spherical interpolation;
    /// preserve the source property-specific meaning here, not a component lerp.
    pub mode: Interpolation,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ConversionTrackPlan {
    /// Literal explicit caller binding, not a discovered or sanitized name.
    pub binding_name: String,
    pub samples: UniformChannelSamples,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ConversionClipPlan {
    pub name: String,
    /// Declared Three clip duration remains the original f64 value, even when
    /// a continuous track ends sooner. GLB qualification is a separate gate.
    pub duration_seconds: f64,
    pub tracks: Vec<ConversionTrackPlan>,
}

fn segment_modes(channel: &AnimationChannel) -> (bool, bool) {
    let mut segments = channel
        .keyframes
        .iter()
        .take(channel.keyframes.len().saturating_sub(1));
    let step = segments
        .clone()
        .any(|k| k.interpolation == Interpolation::Step);
    let continuous = segments.any(|k| k.interpolation != Interpolation::Step);
    (step, continuous)
}

/// Mixed outgoing segments are exact document-evaluator preview only, not a
/// flattening or exportable uniform track capability.
pub fn document_has_mixed_interpolation(document: &AnimationDocument) -> bool {
    document.channels.iter().any(|channel| {
        let (step, continuous) = segment_modes(channel);
        step && continuous
    })
}

/// Check represented Float32 source time order independent of the mode.
/// Invalid raw standalone data is refused; valid f64 source timestamps that
/// coincide after representation report their exact adjacent key indices.
pub fn assert_keyframe_time_precision(channel: &AnimationChannel) -> Result<(), ConversionError> {
    let target = ChannelTarget::from(channel);
    if channel.keyframes.is_empty()
        || channel.keyframes.len() > MAX_KEYFRAMES
        || channel.keyframes.iter().any(|key| {
            !key.time_seconds.is_finite()
                || key.time_seconds < 0.0
                || !(key.time_seconds as f32).is_finite()
        })
    {
        return Err(ConversionError::InvalidChannel(target));
    }
    for (i, pair) in channel.keyframes.windows(2).enumerate() {
        if pair[1].time_seconds as f32 <= pair[0].time_seconds as f32 {
            return Err(ConversionError::UnrepresentableKeyframeTimes {
                target,
                previous: i,
                next: i + 1,
            });
        }
    }
    Ok(())
}

fn source_channel_valid(channel: &AnimationChannel, duration: f64) -> bool {
    if !duration.is_finite()
        || duration <= 0.0
        || duration > 3600.0
        || channel.bone_id.is_empty()
        || channel.keyframes.is_empty()
        || channel.keyframes.len() > MAX_KEYFRAMES
    {
        return false;
    }
    let quaternion = channel.property == AnimationProperty::Quaternion;
    let width = if quaternion { 4 } else { 3 };
    let mut previous = f64::NEG_INFINITY;
    for key in &channel.keyframes {
        if !key.time_seconds.is_finite()
            || key.time_seconds < 0.0
            || key.time_seconds > duration
            || key.time_seconds <= previous
            || key.values.len() != width
            || key.values.iter().any(|value| !value.is_finite())
        {
            return false;
        }
        match key.interpolation {
            Interpolation::Step => {}
            Interpolation::Linear if !quaternion => {}
            Interpolation::Slerp if quaternion => {}
            _ => return false,
        }
        if quaternion {
            let norm = key
                .values
                .iter()
                .map(|value| value * value)
                .sum::<f64>()
                .sqrt();
            if !norm.is_finite() || (norm - 1.0).abs() > 1e-4 {
                return false;
            }
        }
        previous = key.time_seconds;
    }
    true
}

/// Prepare a bounded valid standalone channel with the actual uniform track
/// sample representation. Source values are cast once; finite f64 values that
/// overflow Float32 are refused, not handed to a renderer. No interpolation
/// samples/normalization are invented. The final key's mode is not outgoing.
pub fn uniform_channel_samples(
    channel: &AnimationChannel,
    duration: f64,
) -> Result<UniformChannelSamples, ConversionError> {
    let target = ChannelTarget::from(channel);
    if !source_channel_valid(channel, duration) {
        return Err(ConversionError::InvalidChannel(target));
    }
    let (step, continuous) = segment_modes(channel);
    if step && continuous {
        return Err(ConversionError::UnsupportedMixedInterpolation(target));
    }
    let mode = if step
        || (channel.keyframes.len() == 1
            && channel.keyframes[0].interpolation == Interpolation::Step)
    {
        Interpolation::Step
    } else if channel.property == AnimationProperty::Quaternion {
        Interpolation::Slerp
    } else {
        Interpolation::Linear
    };
    assert_keyframe_time_precision(channel)?;
    let mut times = Vec::with_capacity(channel.keyframes.len() + 1);
    let width = if channel.property == AnimationProperty::Quaternion {
        4
    } else {
        3
    };
    let mut values = Vec::with_capacity((channel.keyframes.len() + 1) * width);
    for (keyframe, key) in channel.keyframes.iter().enumerate() {
        times.push(key.time_seconds as f32);
        for (component, value) in key.values.iter().enumerate() {
            let represented = *value as f32;
            if !represented.is_finite() {
                return Err(ConversionError::UnrepresentableTrackValue {
                    target,
                    keyframe,
                    component,
                });
            }
            values.push(represented);
        }
    }
    let represented_duration = duration as f32;
    if mode == Interpolation::Step
        && times
            .last()
            .is_some_and(|last| represented_duration > *last)
    {
        times.push(represented_duration);
        values.extend_from_within(values.len() - width..);
    }
    Ok(UniformChannelSamples {
        target,
        mode,
        times,
        values,
    })
}

fn property_name(property: AnimationProperty) -> &'static str {
    match property {
        AnimationProperty::Position => "position",
        AnimationProperty::Quaternion => "quaternion",
        AnimationProperty::Scale => "scale",
    }
}

/// Pure authored-track plan. Require actual independent rig context and an
/// explicit supplied resolver; no default display-name guess or validation
/// bypass. No unauthored bind pose channels or GLB tail flattening.
pub fn document_to_clip_plan(
    document: &AnimationDocument,
    context: DocumentCandidateContext<'_>,
    mut resolve_bone_name: impl FnMut(&str) -> Option<String>,
    binding_prefix: &str,
) -> Result<ConversionClipPlan, ConversionError> {
    let validation = candidate_validation(document, context);
    if validation.state != ValidationState::Valid {
        return Err(ConversionError::InvalidDocument(validation.errors));
    }
    if document.channels.is_empty() {
        return Err(ConversionError::EmptyClip);
    }
    let mut tracks = Vec::with_capacity(document.channels.len());
    let mut by_bone = HashMap::<String, String>::new();
    let mut by_name = HashMap::<String, String>::new();
    for channel in &document.channels {
        let target = ChannelTarget::from(channel);
        let name = resolve_bone_name(&channel.bone_id)
            .ok_or_else(|| ConversionError::UnresolvedBinding(target.clone()))?;
        if name.is_empty() {
            return Err(ConversionError::InvalidBindingName(target));
        }
        if by_bone
            .get(&channel.bone_id)
            .is_some_and(|previous| previous != &name)
            || by_name
                .get(&name)
                .is_some_and(|previous| previous != &channel.bone_id)
        {
            return Err(ConversionError::AmbiguousBinding(target));
        }
        by_bone.insert(channel.bone_id.clone(), name.clone());
        by_name.insert(name.clone(), channel.bone_id.clone());
        let samples = uniform_channel_samples(channel, document.clip.duration_seconds)?;
        tracks.push(ConversionTrackPlan {
            binding_name: format!("{binding_prefix}{name}.{}", property_name(channel.property)),
            samples,
        });
    }
    Ok(ConversionClipPlan {
        name: document.clip.name.clone(),
        duration_seconds: document.clip.duration_seconds,
        tracks,
    })
}
