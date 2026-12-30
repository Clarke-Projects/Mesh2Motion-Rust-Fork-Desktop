//! MCP tool input schemas and their dependent enum/value types.
//! Keep the serde/schemars contract here, independently of dispatch, state,
//! validation of domain operations, artifact transfer and authoring behavior.

use crate::{AnimationDocument, AnimationKeyframe, AnimationProperty};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimationObservePoseArgs {
    pub draft_id: String,
    pub expected_revision: u64,
    pub timestamp_seconds: f64,
    #[serde(default)]
    pub views: Vec<String>,
    #[serde(default)]
    pub focus_bone_id: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub projection: Option<String>,
    #[serde(default)]
    pub image_mime: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimationCaptureViewArgs {
    pub capture_id: String,
    pub view: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachDraftArgs {
    pub expected_revision: u64,
    pub expected_rig_fingerprint: String,
    pub document_digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftEditRevisionArgs {
    pub expected_revision: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LibraryCatalogArgs {
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub expected_catalog_revision: Option<String>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LibraryPlaybackAction {
    Select,
    Play,
    Pause,
    Seek,
    Clear,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LibraryPlaybackArgs {
    pub action: LibraryPlaybackAction,
    pub animation_id: String,
    pub expected_catalog_revision: String,
    #[serde(default)]
    pub time_seconds: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateDraftArgs {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    #[serde(default)]
    pub document: Option<AnimationDocument>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetBoneKeyframesArgs {
    pub expected_revision: u64,
    pub bone_id: String,
    pub property: AnimationProperty,
    pub keyframes: Vec<AnimationKeyframe>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ValidateDraftArgs {
    #[serde(default)]
    pub document: Option<AnimationDocument>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct PreviewDraftArgs {
    pub action: PreviewAction,
    #[serde(default)]
    pub document: Option<AnimationDocument>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PreviewAction {
    Start,
    Stop,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommitDraftArgs {
    #[serde(default)]
    pub document: Option<AnimationDocument>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UndoCommitArgs {
    pub target_revision: u64,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectRigArgs {
    pub rig: RigKey,
    pub expected_rig_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectVariationArgs {
    pub variation_id: String,
    pub expected_rig_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SavedClipArgs {
    pub stored_id: String,
    pub expected_digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenSavedClipArgs {
    pub stored_id: String,
    pub expected_digest: String,
    pub expected_rig_fingerprint: String,
    pub new_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlbExportSelectionArgs {
    pub animation_id: String,
    pub mirror_export_mode: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlbExportArgs {
    pub selections: Vec<GlbExportSelectionArgs>,
    pub expected_catalog_revision: String,
    pub expected_rig_fingerprint: String,
    pub contents: String,
    pub bone_naming: String,
    pub file_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FbxExportArgs {
    pub selections: Vec<GlbExportSelectionArgs>,
    pub expected_catalog_revision: String,
    pub expected_rig_fingerprint: String,
    pub bone_naming: String,
    pub preset: String,
    pub file_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingModelArgs {
    pub model_id: String,
    pub expected_state_token: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingTemplateArgs {
    pub template_id: RigKey,
    pub expected_state_token: String,
    pub scale: Option<f64>,
    pub hand_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingTransformArgs {
    pub action: String,
    pub position: Option<[f64; 3]>,
    pub expected_state_token: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingBoneArgs {
    pub bone_id: String,
    pub mode: String,
    pub values: Vec<f64>,
    pub expected_state_token: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingBindArgs {
    pub expected_state_token: String,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingImportCatalogArgs {
    pub kind: Option<crate::managed_import::ImportKind>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FbxImportCatalogArgs {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingImportArgs {
    pub file_name: String,
    pub expected_sha256: String,
    pub expected_state_token: String,
}

/// Native Create may explicitly request a private geometry-only re-rig.
/// Separate schema preserves the existing FBX and animation tool contracts.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingGlbImportArgs {
    pub file_name: String,
    pub expected_sha256: String,
    pub expected_state_token: String,
    #[serde(default)]
    pub rerig_geometry: bool,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimationLibraryImportArgs {
    pub file_name: String,
    pub expected_sha256: String,
    pub expected_state_token: String,
    pub expected_rig_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingWeightPreviewArgs {
    pub preview: String,
    pub expected_state_token: String,
}
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingMeshVerticesArgs {
    pub geometry_index: usize,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    pub expected_state_token: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingPaintVertex {
    pub vertex_index: usize,
    pub falloff: f64,
}
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingPaintArgs {
    pub geometry_index: usize,
    pub bone_id: String,
    pub vertices: Vec<RiggingPaintVertex>,
    pub strength: f64,
    pub mode: String,
    pub mirror: Option<bool>,
    pub expected_state_token: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingFinishArgs {
    pub expected_state_token: String,
    pub open_weight_painting: Option<bool>,
}
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RiggingWeightTestArgs {
    pub expected_state_token: String,
    pub mode: String,
    pub animation_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemixStateArgs {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemixSlotsArgs {
    pub expected_state_token: String,
    pub upper_id: String,
    pub lower_id: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetSourceArgs {
    pub expected_state_token: String,
    pub source_type: RigKey,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetMappingArgs {
    pub expected_state_token: String,
    pub target_bone: String,
    pub source_bone: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetConfirmedPair {
    pub target_bone: String,
    pub source_bone: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetAutoMapArgs {
    pub expected_state_token: String,
    /// Optional exact subset of the current reviewable geometry suggestions.
    /// Without it, preserve the existing explicit name-auto-map operation.
    pub confirmed_pairs: Option<Vec<RetargetConfirmedPair>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetMotionEvidenceArgs {
    pub expected_state_token: String,
    /// Exact selected original take indices. Empty means no authored evidence.
    pub take_indices: Vec<usize>,
    /// Stable target IDs from retarget_get_state.target_joints, not display names.
    pub target_ids: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetMotionLimitRow {
    pub bone_id: String,
    /// Optional explicit local rotation excursion cap; radians, 0 to pi.
    pub max_excursion_rad: Option<f64>,
    /// Optional explicit local angular-speed cap; radians per second.
    pub max_speed_rad_per_second: Option<f64>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetMotionLimitsArgs {
    pub expected_state_token: String,
    /// Exact reviewed replacement plan. An empty array explicitly clears it.
    pub selections: Vec<RetargetMotionLimitRow>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetListingArgs {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetPlaybackArgs {
    pub expected_state_token: String,
    pub action: String,
    pub animation_id: Option<String>,
    pub time_seconds: Option<f64>,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetargetArmArgs {
    pub expected_state_token: String,
    pub value: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemixPlaybackArgs {
    pub expected_state_token: String,
    pub composed_id: String,
    pub action: String,
    pub time_seconds: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewportSetArgs {
    pub expected_state_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_position: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_target: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wireframe: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skeleton_visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor_grid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_multiplier: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turntable_speed: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageArgs {
    pub page: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportDraftArgs {
    pub document: AnimationDocument,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationStatusArgs {
    /// Include the diagnostics-enabled flag. This never enables diagnostics.
    #[serde(default)]
    pub include_diagnostics: bool,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RendererStateArgs {}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RigsListArgs {
    /// Reserved for a future permission-gated debug mode; currently denied.
    #[serde(default)]
    pub include_asset_paths: bool,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationsListArgs {
    #[serde(default)]
    pub rig: Option<RigKey>,
    #[serde(default)]
    pub include_custom: bool,
    #[serde(default)]
    pub include_manifest: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RigKey {
    Human,
    Fox,
    Bird,
    Dragon,
    Kaiju,
    Spider,
    Snake,
    Fish,
    Horse,
    Error,
    None,
}

impl RigKey {
    pub(super) fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Fox => "fox",
            Self::Bird => "bird",
            Self::Dragon => "dragon",
            Self::Kaiju => "kaiju",
            Self::Spider => "spider",
            Self::Snake => "snake",
            Self::Fish => "fish",
            Self::Horse => "horse",
            Self::Error => "error",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SceneInspectArgs {
    #[serde(default = "default_true")]
    pub include_counts: bool,
    #[serde(default = "default_max_bones")]
    #[schemars(range(min = 1, max = 256))]
    pub max_bones: u16,
}

impl Default for SceneInspectArgs {
    fn default() -> Self {
        Self {
            include_counts: true,
            max_bones: default_max_bones(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_max_bones() -> u16 {
    64
}
