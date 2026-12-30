//! Strict typed pinned source manifest candidate for the private Human
//! Composer corpus. The actual host must obtain asset bytes independently
//! from the embedded bundle resolver, not from caller-provided paths or hashes.
use crate::{
    boundary::BoundSource,
    source_digest::{display_source_digest, SourceDigestError},
    valid_rig, RigBinding,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub const MANIFEST_SCHEMA: &str = "m2m-remix-source-manifest/v1";
pub const DIGEST_SCHEMA: &str = "m2m-remix-display-source/v1";
pub const HUMAN_SOURCE_COUNT: usize = 234;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceManifest {
    pub schema_version: String,
    pub digest_schema: String,
    pub three_revision: String,
    pub model_file: String,
    pub model_sha256: String,
    pub asset_manifest_sha256: String,
    pub animation_loader_sha256: String,
    pub animation_utility_sha256: String,
    pub rig_identity_sha256: String,
    pub rig: RigBinding,
    pub entries: Vec<ManifestEntry>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    pub entry_id: String,
    pub entry_name: String,
    pub raw_clip_name: String,
    pub raw_animation_index: usize,
    pub asset_sha256: String,
    pub display_sha256: String,
    pub duration_seconds: f64,
    pub display_tracks: usize,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManifestError {
    InvalidManifest,
    UnknownSource,
    SourceIdentityMismatch,
    Digest(SourceDigestError),
    DisplayDigestMismatch,
    AssetMismatch,
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}
fn valid_animation_id(value: &str) -> bool {
    value
        .strip_prefix("assets/human/animations/")
        .and_then(|v| v.strip_suffix(".glb"))
        .is_some_and(|stem| {
            !stem.is_empty()
                && stem.len() <= 256
                && stem
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
/// Strict validation of the compiled pinned Human corpus manifest.
impl SourceManifest {
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version != MANIFEST_SCHEMA
            || self.digest_schema != DIGEST_SCHEMA
            || self.three_revision != "187"
            || self.model_file != "assets/human/variations/base.glb"
            || self.rig.identifier != "human"
            || self.rig.bones.len() != 66
            || !valid_rig(&self.rig)
            || self.entries.len() != HUMAN_SOURCE_COUNT
            || ![
                &self.model_sha256,
                &self.asset_manifest_sha256,
                &self.animation_loader_sha256,
                &self.animation_utility_sha256,
                &self.rig_identity_sha256,
            ]
            .into_iter()
            .all(|v| valid_hash(v))
        {
            return Err(ManifestError::InvalidManifest);
        }
        let mut ids = HashSet::new();
        for row in &self.entries {
            if !valid_animation_id(&row.entry_id)
                || !ids.insert(row.entry_id.as_str())
                || !valid_name(&row.entry_name)
                || !valid_name(&row.raw_clip_name)
                || row.raw_animation_index != 0
                || !valid_hash(&row.asset_sha256)
                || !valid_hash(&row.display_sha256)
                || !row.duration_seconds.is_finite()
                || row.duration_seconds < 0.0
                || row.display_tracks == 0
                || row.display_tracks > m2m_document::MAX_CHANNELS
            {
                return Err(ManifestError::InvalidManifest);
            }
        }
        Ok(())
    }

    /// The caller cannot supply a trusted digest. Recompute from the actual
    /// provided ordered typed clip then compare to the independently pinned row.
    /// Returned entry ID is the only permitted key for immutable asset lookup.
    pub fn qualify_source(&self, source: &BoundSource) -> Result<&ManifestEntry, ManifestError> {
        self.validate()?;
        let row = self
            .entries
            .iter()
            .find(|r| r.entry_id == source.entry_id)
            .ok_or(ManifestError::UnknownSource)?;
        if row.entry_name != source.entry_name
            || row.duration_seconds != source.display_clip.duration
            || row.display_tracks != source.display_clip.tracks.len()
        {
            return Err(ManifestError::SourceIdentityMismatch);
        }
        let digest = display_source_digest(source, &self.rig).map_err(ManifestError::Digest)?;
        if digest != row.display_sha256 {
            return Err(ManifestError::DisplayDigestMismatch);
        }
        Ok(row)
    }

    /// Independently resolved embedded base model and asset manifest bytes.
    pub fn verify_bundle_identity(
        &self,
        model_bytes: &[u8],
        asset_manifest_bytes: &[u8],
    ) -> Result<(), ManifestError> {
        self.validate()?;
        if !model_bytes.starts_with(b"glTF")
            || sha256(model_bytes) != self.model_sha256
            || sha256(asset_manifest_bytes) != self.asset_manifest_sha256
        {
            return Err(ManifestError::AssetMismatch);
        }
        Ok(())
    }

    /// Supply bytes obtained only from the pinned entry ID's real embedded
    /// asset. A Tauri fallback index.html or alternate file therefore fails.
    pub fn verify_asset(
        &self,
        row: &ManifestEntry,
        asset_bytes: &[u8],
    ) -> Result<(), ManifestError> {
        self.validate()?;
        let pinned = self
            .entries
            .iter()
            .find(|r| r.entry_id == row.entry_id)
            .ok_or(ManifestError::UnknownSource)?;
        if pinned.asset_sha256 != row.asset_sha256
            || pinned.display_sha256 != row.display_sha256
            || !asset_bytes.starts_with(b"glTF")
            || sha256(asset_bytes) != pinned.asset_sha256
        {
            return Err(ManifestError::AssetMismatch);
        }
        Ok(())
    }
}
