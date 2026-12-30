//! Canonical digest of the *qualified processed display clip*, not raw asset
//! file bytes and not an owner authorization token. A pinned manifest must
//! independently bind the digest to an opaque library entry and exact asset.
use crate::{
    boundary::BoundSource, valid_rig, validate_clip, Property, RemixError, RigBinding, TrackMode,
};
use sha2::{Digest, Sha256};

const DOMAIN: &[u8] = b"m2m-remix-display-source/v1\0";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceDigestError {
    InvalidIdentity,
    InvalidRig,
    InvalidClip(RemixError),
    EncodingLimit,
}

fn put_length(hash: &mut Sha256, n: usize) -> Result<(), SourceDigestError> {
    let n = u32::try_from(n).map_err(|_| SourceDigestError::EncodingLimit)?;
    hash.update(n.to_le_bytes());
    Ok(())
}

fn put_text(hash: &mut Sha256, s: &str) -> Result<(), SourceDigestError> {
    put_length(hash, s.len())?;
    hash.update(s.as_bytes());
    Ok(())
}

fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

/// Version 1 hashes entry ID/name, trusted rig identifier/fingerprint, duration
/// f64 LE, ordered stable-ID track sequence, property/interpolation one-byte
/// tags, length-prefixed times and values as f32 LE. Text is length-prefixed
/// UTF-8. All lengths are u32 LE. Signed numeric zero canonicalizes to +0,
/// since JSON transport preserves its numerical value but not sign.
pub fn display_source_digest(
    source: &BoundSource,
    trusted_rig: &RigBinding,
) -> Result<String, SourceDigestError> {
    if !valid_text(&source.entry_id, 1024) || !valid_text(&source.entry_name, 512) {
        return Err(SourceDigestError::InvalidIdentity);
    }
    if !valid_rig(trusted_rig) {
        return Err(SourceDigestError::InvalidRig);
    }
    validate_clip(&source.display_clip, trusted_rig).map_err(SourceDigestError::InvalidClip)?;
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    put_text(&mut hash, &source.entry_id)?;
    put_text(&mut hash, &source.entry_name)?;
    put_text(&mut hash, &trusted_rig.identifier)?;
    put_text(&mut hash, &trusted_rig.fingerprint)?;
    let duration = source.display_clip.duration;
    hash.update(if duration == 0.0 { 0.0_f64 } else { duration }.to_le_bytes());
    put_length(&mut hash, source.display_clip.tracks.len())?;
    for track in &source.display_clip.tracks {
        put_text(&mut hash, &track.bone_id)?;
        hash.update([match track.property {
            Property::Position => 1,
            Property::Quaternion => 2,
            Property::Scale => 3,
            Property::Unsupported => {
                return Err(SourceDigestError::InvalidClip(
                    RemixError::UnsupportedProperty(track.bone_id.clone()),
                ))
            }
        }]);
        hash.update([match track.mode {
            TrackMode::Linear => 1,
            TrackMode::Step => 2,
            TrackMode::Slerp => 3,
            TrackMode::Mixed | TrackMode::Unsupported => {
                return Err(SourceDigestError::InvalidClip(
                    RemixError::UnsupportedInterpolation(track.bone_id.clone(), track.property),
                ))
            }
        }]);
        for array in [&track.times, &track.values] {
            put_length(&mut hash, array.len())?;
            for &value in array {
                hash.update(if value == 0.0 { 0.0_f32 } else { value }.to_le_bytes());
            }
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
