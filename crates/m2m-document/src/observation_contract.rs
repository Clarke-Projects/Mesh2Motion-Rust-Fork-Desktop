//! Shared pose-observation wire and resource limits, distinct operation enum
//! and error order from authoring, identical common UTF-8/sequence bounds.
use crate::authoring_contract::{
    MAX_AUTHORING_DEADLINE_MS, MAX_AUTHORING_ID_BYTES, MAX_AUTHORING_REQUEST_BYTES,
    MAX_BROWSER_SEQUENCE, MIN_AUTHORING_DEADLINE_MS,
};
use serde::{Deserialize, Serialize};

pub const POSE_OBSERVATION_PROTOCOL: &str = "mcp-pose-observation/v1";
pub const MAX_POSE_REQUEST_BYTES: usize = MAX_AUTHORING_REQUEST_BYTES;
pub const MAX_POSE_ID_BYTES: usize = MAX_AUTHORING_ID_BYTES;
pub const MIN_POSE_DEADLINE_MS: u32 = MIN_AUTHORING_DEADLINE_MS;
pub const MAX_POSE_DEADLINE_MS: u32 = MAX_AUTHORING_DEADLINE_MS;

pub fn valid_pose_sequence(sequence: u64) -> bool {
    (1..=MAX_BROWSER_SEQUENCE).contains(&sequence)
}
pub const MAX_PNG_BYTES: usize = 1024 * 1024;
pub const MAX_JPEG_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum PoseObservationOperation {
    #[serde(rename = "pose.capture")]
    Capture,
    #[serde(rename = "pose.cancel")]
    Cancel,
    #[serde(rename = "pose.dispose")]
    Dispose,
    #[serde(rename = "pose.status")]
    Status,
    #[serde(other)]
    Unknown,
}

pub fn known_pose_operation(operation: &str) -> bool {
    use serde::de::value::{Error, StrDeserializer};
    matches!(PoseObservationOperation::deserialize(StrDeserializer::<Error>::new(operation)), Ok(value) if value != PoseObservationOperation::Unknown)
}

/// The per-mime absolute ceiling applies even when a caller asks for more.
pub fn absolute_image_limit(mime: &str) -> Option<usize> {
    match mime {
        "image/png" => Some(MAX_PNG_BYTES),
        "image/jpeg" => Some(MAX_JPEG_BYTES),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageLimitError {
    UnsupportedMime,
    InvalidCallerCeiling,
}

/// Browser observes the actual caller number; JSON-invalid nonfinite values
/// must never erase the absolute MIME ceiling. Finite fractional byte
/// ceilings preserve previous integer encoded-byte comparison semantics.
pub fn image_ceiling(mime: &str, caller: Option<f64>) -> Result<usize, ImageLimitError> {
    let absolute = absolute_image_limit(mime).ok_or(ImageLimitError::UnsupportedMime)?;
    let Some(caller) = caller else {
        return Ok(absolute);
    };
    if !caller.is_finite() || caller < 1.0 {
        return Err(ImageLimitError::InvalidCallerCeiling);
    }
    Ok(caller.min(absolute as f64).floor() as usize)
}

/// Rust owns the actual encoded extent comparison as well as the cap. The
/// browser observes a byte length rather than passing encoded image bytes.
pub fn image_bytes_fit(
    mime: &str,
    caller: Option<f64>,
    encoded_bytes: f64,
) -> Result<bool, ImageLimitError> {
    let ceiling = image_ceiling(mime, caller)?;
    Ok(encoded_bytes.is_finite()
        && encoded_bytes.fract() == 0.0
        && encoded_bytes >= 0.0
        && encoded_bytes <= ceiling as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_ceiling_is_absolute_and_rejects_nonfinite_caller() {
        for (mime, absolute) in [("image/png", MAX_PNG_BYTES), ("image/jpeg", MAX_JPEG_BYTES)] {
            assert_eq!(image_ceiling(mime, None), Ok(absolute));
            assert_eq!(image_ceiling(mime, Some(99.9)), Ok(99));
            assert_eq!(image_bytes_fit(mime, Some(99.9), 99.0), Ok(true));
            assert_eq!(image_bytes_fit(mime, Some(99.9), 100.0), Ok(false));
            assert_eq!(
                image_bytes_fit(mime, None, absolute as f64 + 1.0),
                Ok(false)
            );
            assert_eq!(image_ceiling(mime, Some(f64::MAX)), Ok(absolute));
            for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.0, 0.5] {
                assert_eq!(
                    image_ceiling(mime, Some(invalid)),
                    Err(ImageLimitError::InvalidCallerCeiling)
                );
            }
        }
        assert_eq!(
            image_ceiling("image/webp", None),
            Err(ImageLimitError::UnsupportedMime)
        );
        for operation in ["pose.capture", "pose.cancel", "pose.dispose", "pose.status"] {
            assert!(known_pose_operation(operation));
        }
        assert!(!known_pose_operation("pose.unknown"));
        assert!(!valid_pose_sequence(0));
        assert!(valid_pose_sequence(MAX_BROWSER_SEQUENCE));
        assert!(!valid_pose_sequence(MAX_BROWSER_SEQUENCE + 1));
    }
}
