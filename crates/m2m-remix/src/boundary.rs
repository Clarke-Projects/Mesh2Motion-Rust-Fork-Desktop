//! Candidate typed pure calculation boundary. Neither Tauri nor an MCP
//! command, and never an owner/approval oracle. The future local application
//! adapter must supply the live trusted binding and exact transaction token
//! independently; echo fields are correlation, not authority to replace UI.
use crate::{compose, compose_upright, RemixError, RigBinding, SampledRemix, SourceClip};
use serde::{Deserialize, Serialize};

pub const REQUEST_SCHEMA: &str = "m2m-remix-request/v1";
pub const RESULT_SCHEMA: &str = "m2m-remix-result/v1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositionMode {
    Split,
    Upright,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BoundSource {
    // Opaque actual library entry identity, not a file path to open.
    pub entry_id: String,
    pub entry_name: String,
    pub display_clip: SourceClip,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeRequest {
    pub schema_version: String,
    pub request_id: u64,
    pub owner_token: String,
    pub upper_root: String,
    pub upper: BoundSource,
    pub lower: BoundSource,
    pub fps: f64,
    // Existing live Composer uses Split. Upright is only explicitly requested
    // by a future qualified owner; no implicit change of current behavior.
    pub mode: CompositionMode,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ComposeReceipt {
    pub schema_version: &'static str,
    pub request_id: u64,
    pub owner_token: String,
    pub rig_fingerprint: String,
    pub upper_id: String,
    pub lower_id: String,
    pub mode: CompositionMode,
    pub clip_name: String,
    pub sampled: SampledRemix,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BoundaryError {
    UnsupportedSchema,
    InvalidRequestId,
    InvalidOwnerToken,
    StaleOwner,
    InvalidEntryId,
    InvalidEntryName,
    InvalidUpperRoot,
    Calculation(RemixError),
}

fn valid_token(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

/// Pure calculation on already-qualified locally loaded display clips.
/// current_owner_token is supplied by the actual future application owner
/// (not copied from the caller), and the caller must recheck the same
/// transaction token/slot generation/expiry before applying a result.
pub fn calculate(
    request: &ComposeRequest,
    trusted_rig: &RigBinding,
    current_owner_token: &str,
) -> Result<ComposeReceipt, BoundaryError> {
    if request.schema_version != REQUEST_SCHEMA {
        return Err(BoundaryError::UnsupportedSchema);
    }
    if request.request_id == 0 {
        return Err(BoundaryError::InvalidRequestId);
    }
    if !valid_token(&request.owner_token) || !valid_token(current_owner_token) {
        return Err(BoundaryError::InvalidOwnerToken);
    }
    if request.owner_token != current_owner_token {
        return Err(BoundaryError::StaleOwner);
    }
    if !valid_text(&request.upper_root, 512) {
        return Err(BoundaryError::InvalidUpperRoot);
    }
    for source in [&request.upper, &request.lower] {
        if !valid_text(&source.entry_id, 1024) {
            return Err(BoundaryError::InvalidEntryId);
        }
        if !valid_text(&source.entry_name, 512) {
            return Err(BoundaryError::InvalidEntryName);
        }
    }
    let sampled = match request.mode {
        CompositionMode::Split => compose(
            &request.upper.display_clip,
            &request.lower.display_clip,
            trusted_rig,
            &request.upper_root,
            request.fps,
        ),
        CompositionMode::Upright => compose_upright(
            &request.upper.display_clip,
            &request.lower.display_clip,
            trusted_rig,
            &request.upper_root,
            request.fps,
        ),
    }
    .map_err(BoundaryError::Calculation)?;
    Ok(ComposeReceipt {
        schema_version: RESULT_SCHEMA,
        request_id: request.request_id,
        owner_token: request.owner_token.clone(),
        rig_fingerprint: trusted_rig.fingerprint.clone(),
        upper_id: request.upper.entry_id.clone(),
        lower_id: request.lower.entry_id.clone(),
        mode: request.mode,
        clip_name: format!(
            "{}_{}_Remix",
            request.upper.entry_name, request.lower.entry_name
        ),
        sampled,
    })
}
