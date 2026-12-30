//! Pure local-channel evaluation, matching the actual frontend observation
//! contract. This is not a scene/viewport mutation, export or storage owner.
use crate::{
    lerp_vector, slerp_quaternion, AnimationBone, AnimationChannel, AnimationDocument,
    AnimationProperty, Interpolation,
};

#[derive(Clone, Debug, PartialEq)]
pub struct EvaluatedValue {
    pub bone_id: String,
    pub index: u16,
    pub property: AnimationProperty,
    pub values: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvaluationError {
    InvalidDocument(Vec<String>),
    TimestampOutsideClip,
    NonFiniteSample {
        bone_id: String,
        property: AnimationProperty,
    },
}

fn values_at_time(channel: &AnimationChannel, timestamp: f64) -> Option<Vec<f64>> {
    let first = channel.keyframes.first()?;
    let last = channel.keyframes.last()?;
    if timestamp <= first.time_seconds {
        return Some(first.values.clone());
    }
    if timestamp >= last.time_seconds {
        return Some(last.values.clone());
    }
    // Strict validation has already proved ordered keys and positive spans.
    let upper = channel
        .keyframes
        .partition_point(|key| key.time_seconds <= timestamp);
    let a = &channel.keyframes[upper - 1];
    let b = &channel.keyframes[upper];
    let t = (timestamp - a.time_seconds) / (b.time_seconds - a.time_seconds);
    let values = match a.interpolation {
        // The left key controls its OUTGOING segment. Hold until the next key.
        Interpolation::Step => a.values.clone(),
        Interpolation::Linear => lerp_vector(&a.values, &b.values, t).ok()?,
        Interpolation::Slerp => slerp_quaternion(&a.values, &b.values, t).ok()?.to_vec(),
    };
    // Even finite input values can overflow while interpolating a large span.
    // Never hand the renderer/owner a non-finite value or an invented fallback.
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(values)
}

/// Evaluate only authored channels at one exact in-clip time, in document
/// order. The caller must pass the actual trusted rig catalog and fingerprint.
/// Unauthored bones remain a scene-owner responsibility; no rest data is made
/// up. Reject malformed documents and times rather than clipping the request.
/// Uniform/ mixed outgoing interpolation is an exact document operation; this
/// does not assert that a file-format exporter can represent mixed modes.
pub fn evaluate_document_at_time(
    document: &AnimationDocument,
    live_fingerprint: &str,
    live_catalog: &[AnimationBone],
    timestamp: f64,
) -> Result<Vec<EvaluatedValue>, EvaluationError> {
    document
        .validate(live_fingerprint, live_catalog)
        .map_err(EvaluationError::InvalidDocument)?;
    if !timestamp.is_finite() || timestamp < 0.0 || timestamp > document.clip.duration_seconds {
        return Err(EvaluationError::TimestampOutsideClip);
    }
    let indices: std::collections::HashMap<_, _> = live_catalog
        .iter()
        .map(|bone| (bone.id.as_str(), bone.index))
        .collect();
    let mut result = Vec::with_capacity(document.channels.len());
    for channel in &document.channels {
        let values =
            values_at_time(channel, timestamp).ok_or_else(|| EvaluationError::NonFiniteSample {
                bone_id: channel.bone_id.clone(),
                property: channel.property,
            })?;
        let index = indices
            .get(channel.bone_id.as_str())
            .copied()
            .ok_or_else(|| {
                EvaluationError::InvalidDocument(vec![
                    "channel bone missing from trusted catalog".into()
                ])
            })?;
        result.push(EvaluatedValue {
            bone_id: channel.bone_id.clone(),
            index,
            property: channel.property,
            values,
        });
    }
    Ok(result)
}
