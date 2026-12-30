//! Shared pure AnimationDocument v1 domain, extracted without changing schema
//! or validation semantics. Application and transport state ownership lives
//! outside this crate.
#![forbid(unsafe_code)]

mod conventions;
pub use conventions::{
    identity_quaternion, lerp_vector, normalize_quaternion, slerp_quaternion, ConventionError,
};

mod frame_schedule;
pub use frame_schedule::{frame_times, FrameScheduleError, MAX_FRAME_INTERVALS};

mod rig_identity;
pub use rig_identity::{
    rig_bone_identities_v1, rig_identity_v1, rig_quantize_v1, stable_bone_id, stable_scene_bone_id,
    RigBoneIdentityInput, RigIdentity, RigIdentityError, RigRestBone, MAX_BONE_NAME_BYTES,
    MAX_RIG_IDENTIFIER_BYTES,
};

pub mod keyframe_editor;

mod create;
pub use create::{
    create_empty_document, with_animation_channel, with_channel, DocumentCandidateContext,
};

mod conversion;
pub use conversion::{
    assert_keyframe_time_precision, document_has_mixed_interpolation, document_to_clip_plan,
    uniform_channel_samples, ChannelTarget, ConversionClipPlan, ConversionError,
    ConversionTrackPlan, UniformChannelSamples,
};

mod export_cleanup;
pub use export_cleanup::{
    clean_track, filter_bound, select_export_keyframes, ExportKeyframeSelection,
};

mod export_hierarchy;
pub use export_hierarchy::{
    collect_export_objects, ExportHierarchyError, MeshExportSpec, ObservedNode,
};

mod fbx_texture_compat;
pub use fbx_texture_compat::{
    plan_fbx_texture_conversion, restore_values, ConversionPlan, ObservedTexture,
};

pub mod authoring_contract;
pub mod adaptive_chain_wire;
pub mod chain_coverage_wire;
pub mod seam_review_wire;
pub mod rigging_geometry_wire;
pub mod rigging_branch_wire;
pub mod rigging_candidate_wire;
mod glb_skin_cleanup;
pub mod managed_glb;
pub mod managed_transport;
pub mod managed_upload_policy;
pub mod observation_contract;
pub mod replay_policy;
pub use glb_skin_cleanup::{
    apply_glb_plan, plan_skin_skeleton_removal, plan_skin_skeleton_removal_prefix,
    remove_skin_skeleton_properties, GlbPlan, GlbSkinCleanupError,
};

mod download_settings;
pub use download_settings::{
    bone_naming_section_visible, fbx_export_axis_overrides, fbx_preset_section_hidden,
    toggle_popup, BoneNamingStructure, ChangeEvent, DownloadSettingsState, ExportContents,
    ExportFormat, FbxExportPreset, SettingsField,
};

mod animation_import_errors;
pub use animation_import_errors::{IncompatibleSkeletonError, LoadError, NoAnimationsError};

// Public module path: the `AnimationClip`/`KeyframeTrack` names stay under
// `animation_utility::` because the crate root already defines an `AnimationClip`
// (glb domain) — no root re-export collision.
pub mod animation_utility;
pub use animation_utility::{
    apply_animation_mirroring, apply_arm_extension_warp, apply_position_tracking_bone_scale,
    apply_skeleton_scale_to_position_keyframes, clean_track_data, create_mirrored_clip,
    deep_clone_animation_clips,
};

mod zip_resource_guard;
pub use zip_resource_guard::{
    has_ascii_control, is_inline_data, validate_inline_data, validate_zip_entry_path, Resolution,
    ResolveOutcome, ZipResourceError, ZipResourceGuard, ZipResourceIndex, INLINE_URL_MAX_LENGTH,
    MAX_INLINE_DECODED_BYTES,
};

mod clip_import;
pub use clip_import::{
    import_clip_as_document, ClipImportError, ExactSourceBoneBinding, ImportedClipDocument,
    SelectedSourceClip, SourceClipTrack, SourceTrackInterpolation, SourceTrackKind,
    TrackImportReport, MAX_IMPORT_SOURCE_KEYS, MAX_IMPORT_SOURCE_TRACKS,
};

mod evaluation;
pub use evaluation::{evaluate_document_at_time, EvaluatedValue, EvaluationError};

// Model-import diagnostic kernel (pure layer of load-model/ModelAnalysisReport.ts):
// structural data contracts + warning/label/grouping/number-format logic. The
// Three-bound scene analysis and DOM rendering stay in TypeScript. Parity against
// the frozen oracle in tests/model_analysis_oracle.rs.
pub mod model_analysis_report;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const ANIMATION_DOCUMENT_SCHEMA: &str = "animation-document/v1";
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
pub const MAX_BONES: usize = 256;
pub const MAX_CHANNELS: usize = 512;
pub const MAX_KEYFRAMES: usize = 4096;

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationDocument {
    pub schema_version: String,
    pub rig: AnimationRig,
    pub bones: Vec<AnimationBone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_transforms: Option<Vec<AnimationRestTransform>>,
    pub clip: AnimationClip,
    pub channels: Vec<AnimationChannel>,
    pub revision: u64,
    pub validation: AnimationValidation,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationRig {
    pub identifier: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationBone {
    pub id: String,
    pub display_name: String,
    pub index: u16,
    pub parent_id: Option<String>,
}

/// Additive v1 bind-pose metadata emitted by the real frontend. Preserve it
/// exactly, rather than dropping the field or pretending a synthetic rest pose.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationRestTransform {
    pub position: [f64; 3],
    pub quaternion: [f64; 4],
    pub scale: [f64; 3],
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationClip {
    pub name: String,
    pub duration_seconds: f64,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationChannel {
    pub bone_id: String,
    pub property: AnimationProperty,
    pub keyframes: Vec<AnimationKeyframe>,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AnimationProperty {
    Position,
    Quaternion,
    Scale,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    Linear,
    Step,
    Slerp,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationKeyframe {
    pub time_seconds: f64,
    pub values: Vec<f64>,
    pub interpolation: Interpolation,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub struct AnimationValidation {
    pub state: ValidationState,
    pub errors: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ValidationState {
    Draft,
    Valid,
    Invalid,
}

/// The catalog is bounded and unique before this helper runs. Preserve the
/// existing specific self-parent/unknown-parent errors; detect longer cycles
/// even when a caller hands us an equally malformed catalog.
fn contains_parent_cycle(bones: &[AnimationBone]) -> bool {
    use std::collections::{HashMap, HashSet};
    let parents: HashMap<_, _> = bones
        .iter()
        .map(|bone| (bone.id.as_str(), bone.parent_id.as_deref()))
        .collect();
    let mut completed = HashSet::new();
    for bone in bones {
        let mut path = HashSet::new();
        let mut current = Some(bone.id.as_str());
        while let Some(id) = current {
            if completed.contains(id) || !parents.contains_key(id) {
                break;
            }
            if !path.insert(id) {
                return true;
            }
            let parent = parents.get(id).copied().flatten();
            // Self-parent has its own existing error.
            if parent == Some(id) {
                break;
            }
            current = parent;
        }
        completed.extend(path);
    }
    false
}

impl AnimationDocument {
    /// Deterministic validation against the actual catalog supplied by the caller.
    pub fn validate(
        &self,
        fingerprint: &str,
        catalog: &[AnimationBone],
    ) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.schema_version != ANIMATION_DOCUMENT_SCHEMA {
            errors.push("unsupported schema_version".into());
        }
        if self.rig.identifier.is_empty() {
            errors.push("invalid rig identifier".into());
        }
        if self.rig.fingerprint != fingerprint {
            errors.push("rig fingerprint mismatch".into());
        }
        if self.rig.fingerprint.len() != 64
            || !self.rig.fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
        {
            errors.push("fingerprint must be 64 hexadecimal characters".into());
        }
        if self.bones.len() > MAX_BONES {
            errors.push("too many bones".into());
        }
        if self.bones.is_empty() {
            errors.push("bone catalog must not be empty".into());
        }
        if self.bones != catalog {
            errors.push("bone catalog differs from live rig".into());
        }
        let mut bone_ids = std::collections::HashSet::new();
        let mut bone_indices = std::collections::HashSet::new();
        for bone in &self.bones {
            if bone.id.is_empty() || !bone_ids.insert(bone.id.as_str()) {
                errors.push("bone IDs must be non-empty and unique".into());
            }
            if !bone_indices.insert(bone.index) {
                errors.push("bone indices must be unique".into());
            }
            if bone.parent_id.as_deref() == Some(bone.id.as_str()) {
                errors.push(format!("bone {} cannot parent itself", bone.id));
            }
            if bone
                .parent_id
                .as_deref()
                .is_some_and(|parent| !self.bones.iter().any(|candidate| candidate.id == parent))
            {
                errors.push(format!("unknown parent_id for bone {}", bone.id));
            }
        }
        if self.bones.len() <= MAX_BONES
            && bone_ids.len() == self.bones.len()
            && contains_parent_cycle(&self.bones)
        {
            errors.push("bone catalog contains parent cycle".into());
        }
        if let Some(rest) = &self.rest_transforms {
            if rest.len() != self.bones.len()
                || rest.iter().any(|transform| {
                    !transform
                        .position
                        .iter()
                        .chain(transform.quaternion.iter())
                        .chain(transform.scale.iter())
                        .all(|value| value.is_finite())
                        || (transform
                            .quaternion
                            .iter()
                            .map(|value| value * value)
                            .sum::<f64>()
                            .sqrt()
                            - 1.0)
                            .abs()
                            > 1e-4
                })
            {
                errors.push(
                    "invalid rest_transforms: one finite normalized transform per bone is required"
                        .into(),
                );
            }
        }
        if self.clip.name.trim().is_empty() {
            errors.push("invalid clip name".into());
        }
        if !self.clip.duration_seconds.is_finite()
            || self.clip.duration_seconds <= 0.0
            || self.clip.duration_seconds > 3600.0
        {
            errors.push("duration must satisfy 0 < d <= 3600 seconds".into());
        }
        if self.revision == 0 || self.revision > 9_007_199_254_740_991 {
            errors.push("revision must be positive".into());
        }
        if self.channels.len() > MAX_CHANNELS {
            errors.push("too many channels".into());
        }
        let mut keyframe_count = 0usize;
        let mut channel_keys = std::collections::HashSet::new();
        let bone_ids: std::collections::HashSet<&str> =
            self.bones.iter().map(|b| b.id.as_str()).collect();
        for channel in &self.channels {
            if !bone_ids.contains(channel.bone_id.as_str()) {
                errors.push(format!("unknown bone_id {}", channel.bone_id));
            }
            if !channel_keys.insert((channel.bone_id.as_str(), channel.property as u8)) {
                errors.push("duplicate channel".into());
            }
            if channel.keyframes.is_empty() {
                errors.push("channel must contain keyframes".into());
            }
            let mut previous = f64::NEG_INFINITY;
            for frame in &channel.keyframes {
                keyframe_count = keyframe_count.saturating_add(1);
                if !frame.time_seconds.is_finite() {
                    errors.push("keyframe time must be finite".into());
                } else {
                    if frame.time_seconds < 0.0 {
                        errors.push("keyframe time must be non-negative".into());
                    }
                    if frame.time_seconds <= previous {
                        errors.push("keyframe times must be strictly increasing".into());
                    }
                    if frame.time_seconds > self.clip.duration_seconds {
                        errors.push("keyframe time exceeds clip duration".into());
                    }
                    previous = frame.time_seconds;
                }
                let expected = if channel.property == AnimationProperty::Quaternion {
                    4
                } else {
                    3
                };
                if frame.values.len() != expected
                    || frame.values.iter().any(|value| !value.is_finite())
                {
                    errors.push("invalid or non-finite keyframe values".into());
                }
                if channel.property == AnimationProperty::Quaternion && frame.values.len() == 4 {
                    let norm = frame.values.iter().map(|v| v * v).sum::<f64>().sqrt();
                    if !norm.is_finite() || (norm - 1.0).abs() > 1e-4 {
                        errors.push("quaternion must be normalized XYZW".into());
                    }
                    if frame.interpolation != Interpolation::Slerp
                        && frame.interpolation != Interpolation::Step
                    {
                        errors.push("quaternion interpolation must be slerp or step".into());
                    }
                } else if frame.interpolation == Interpolation::Slerp {
                    errors.push("slerp is only valid for quaternion channels".into());
                }
            }
        }
        if keyframe_count > MAX_KEYFRAMES {
            errors.push("too many keyframes".into());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Identity and catalog are read directly from the live application skeleton.
pub struct LiveRigCatalog<'a> {
    pub fingerprint: &'a str,
    pub bones: &'a [AnimationBone],
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid() -> (AnimationDocument, Vec<AnimationBone>) {
        let bones = vec![AnimationBone {
            id: "human:bone:000".into(),
            display_name: "root".into(),
            index: 0,
            parent_id: None,
        }];
        let doc = AnimationDocument {
            schema_version: ANIMATION_DOCUMENT_SCHEMA.into(),
            rig: AnimationRig {
                identifier: "human".into(),
                fingerprint: "a".repeat(64),
            },
            bones: bones.clone(),
            rest_transforms: None,
            clip: AnimationClip {
                name: "walk".into(),
                duration_seconds: 1.0,
            },
            channels: vec![AnimationChannel {
                bone_id: bones[0].id.clone(),
                property: AnimationProperty::Quaternion,
                keyframes: vec![AnimationKeyframe {
                    time_seconds: 0.0,
                    values: vec![0.0, 0.0, 0.0, 1.0],
                    interpolation: Interpolation::Slerp,
                }],
            }],
            revision: 1,
            validation: AnimationValidation {
                state: ValidationState::Valid,
                errors: vec![],
            },
        };
        (doc, bones)
    }
    #[test]
    fn v1_roundtrips_real_frontend_rest_transforms() {
        let (mut doc, bones) = valid();
        doc.rest_transforms = Some(vec![AnimationRestTransform {
            position: [0.0, 1.0, 0.0],
            quaternion: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }]);
        let encoded = serde_json::to_value(&doc).unwrap();
        assert_eq!(
            serde_json::from_value::<AnimationDocument>(encoded).unwrap(),
            doc
        );
        assert!(doc.validate(&"a".repeat(64), &bones).is_ok());
        doc.rest_transforms.as_mut().unwrap().clear();
        assert!(doc.validate(&"a".repeat(64), &bones).is_err());
    }
    #[test]
    fn accepts_contract_document() {
        let (doc, bones) = valid();
        assert!(doc.validate(&"a".repeat(64), &bones).is_ok());
    }
    #[test]
    fn rejects_schema_fingerprint_reference_duration_and_nonfinite() {
        let (mut doc, bones) = valid();
        doc.schema_version = "wrong".into();
        doc.rig.fingerprint = "b".repeat(64);
        doc.channels[0].bone_id = "unknown".into();
        doc.clip.duration_seconds = f64::INFINITY;
        assert_eq!(doc.validate(&"a".repeat(64), &bones).unwrap_err().len(), 4);
    }
    #[test]
    fn rejects_bad_order_shape_quaternion_and_limits() {
        let (mut doc, bones) = valid();
        doc.channels[0].keyframes[0].values = vec![0.0, 0.0, 0.0, 2.0];
        doc.channels[0].keyframes.push(AnimationKeyframe {
            time_seconds: 0.0,
            values: vec![0.0, 0.0, 0.0, 1.0],
            interpolation: Interpolation::Slerp,
        });
        assert!(doc.validate(&"a".repeat(64), &bones).unwrap_err().len() >= 2);
    }

    #[test]
    fn rejects_negative_first_keyframe_time() {
        let (mut doc, bones) = valid();
        doc.channels[0].keyframes[0].time_seconds = -0.1;
        assert!(doc
            .validate(&"a".repeat(64), &bones)
            .unwrap_err()
            .iter()
            .any(|error| error.contains("non-negative")));
    }

    #[test]
    fn rejects_malformed_catalog_and_empty_channels() {
        let (mut doc, mut bones) = valid();
        bones[0].parent_id = Some(bones[0].id.clone());
        doc.bones = bones.clone();
        doc.channels[0].keyframes.clear();
        let errors = doc.validate(&"a".repeat(64), &bones).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("cannot parent itself")));
        assert!(errors
            .iter()
            .any(|error| error.contains("channel must contain keyframes")));
    }
}

pub mod snapshot_sanitize;

pub mod document_history_plan;

pub mod control_phase;

pub mod snapshot_sequence;

pub mod control_session_projection;

pub mod viewport_measurement;

pub mod publisher_schedule;

pub mod render_failure;

pub mod engine_counts;

pub mod catalog_layout;

// Pure bone-name validation kernel (pure layer of
// animations-listing/CustomAnimationValidation.ts): track-name bone extraction,
// bone-set mismatch detection and mismatch-report formatting. The DOM error
// dialog and the Three clip/mesh types stay in TypeScript. Parity against the
// frozen oracle in tests/animation_validation_oracle.rs.
pub mod animation_validation;
