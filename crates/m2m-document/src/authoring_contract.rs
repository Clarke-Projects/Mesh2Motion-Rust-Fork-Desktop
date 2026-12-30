//! Shared authoring-bridge wire-domain contract. Actual JSON/JavaScript
//! object observation and response correlation remain with their host;
//! native and browser use identical semantic bounds and allowlist.
use serde::{Deserialize, Serialize};

pub const AUTHORING_BRIDGE_PROTOCOL: &str = "authoring-bridge/v1";
pub const MAX_AUTHORING_REQUEST_BYTES: usize = 256 * 1024;
pub const MIN_AUTHORING_DEADLINE_MS: u32 = 100;
pub const MAX_AUTHORING_DEADLINE_MS: u32 = 30_000;
pub const MAX_AUTHORING_ID_BYTES: usize = 64;
/// Bounded browser string observation; all protocol and operation tokens are shorter.
pub const MAX_AUTHORING_TOKEN_UNITS: usize = 64;
/// Largest integer represented exactly by a JavaScript JSON sequence.
pub const MAX_BROWSER_SEQUENCE: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AuthoringOperation {
    #[serde(rename = "rig.catalog.get")]
    RigCatalogGet,
    #[serde(rename = "draft.create")]
    DraftCreate,
    #[serde(rename = "draft.set_keyframes")]
    DraftSetKeyframes,
    #[serde(rename = "draft.validate")]
    DraftValidate,
    #[serde(rename = "draft.preview.start")]
    DraftPreviewStart,
    #[serde(rename = "draft.preview.stop")]
    DraftPreviewStop,
    #[serde(rename = "draft.commit")]
    DraftCommit,
    #[serde(rename = "draft.cancel")]
    DraftCancel,
    #[serde(rename = "draft.undo")]
    DraftUndo,
    #[serde(rename = "draft.export")]
    DraftExport,
    #[serde(rename = "draft.import")]
    DraftImport,
    #[serde(rename = "session.status")]
    SessionStatus,
    #[serde(rename = "session.cancel")]
    SessionCancel,
    #[serde(rename = "application.set_page")]
    ApplicationSetPage,
    #[serde(rename = "rigging.state")]
    RiggingState,
    #[serde(rename = "rigging.load_reference")]
    RiggingLoadReference,
    #[serde(rename = "rigging.select_template")]
    RiggingSelectTemplate,
    #[serde(rename = "rigging.geometry_review")]
    RiggingGeometryReview,
    #[serde(rename = "rigging.branch_review")]
    RiggingBranchReview,
    #[serde(rename = "rigging.bind")]
    RiggingBind,
    #[serde(rename = "rigging.transform_model")]
    RiggingTransformModel,
    #[serde(rename = "rigging.edit_bone")]
    RiggingEditBone,
    #[serde(rename = "rigging.undo")]
    RiggingUndo,
    #[serde(rename = "rigging.redo")]
    RiggingRedo,
    #[serde(rename = "rigging.import_begin")]
    RiggingImportBegin,
    #[serde(rename = "rigging.import_chunk")]
    RiggingImportChunk,
    #[serde(rename = "rigging.import_finish")]
    RiggingImportFinish,
    #[serde(rename = "rigging.import_abort")]
    RiggingImportAbort,
    #[serde(rename = "rigging.weight_preview")]
    RiggingWeightPreview,
    #[serde(rename = "rigging.mesh_vertices")]
    RiggingMeshVertices,
    #[serde(rename = "rigging.paint_vertices")]
    RiggingPaintVertices,
    #[serde(rename = "rigging.weight_undo")]
    RiggingWeightUndo,
    #[serde(rename = "rigging.weight_redo")]
    RiggingWeightRedo,
    #[serde(rename = "rigging.weight_test_mode")]
    RiggingWeightTestMode,
    #[serde(rename = "rigging.weight_finish")]
    RiggingWeightFinish,
    #[serde(rename = "remix.state")]
    RemixState,
    #[serde(rename = "remix.set_slots")]
    RemixSetSlots,
    #[serde(rename = "remix.playback")]
    RemixPlayback,
    #[serde(rename = "viewport.state")]
    ViewportState,
    #[serde(rename = "viewport.set")]
    ViewportSet,
    #[serde(rename = "retarget.state")]
    RetargetState,
    #[serde(rename = "retarget.select_source")]
    RetargetSelectSource,
    #[serde(rename = "retarget.auto_map")]
    RetargetAutoMap,
    #[serde(rename = "retarget.set_mapping")]
    RetargetSetMapping,
    #[serde(rename = "retarget.motion_evidence")]
    RetargetMotionEvidence,
    #[serde(rename = "retarget.set_motion_limits")]
    RetargetSetMotionLimits,
    #[serde(rename = "retarget.set_adaptive_chains")]
    RetargetSetAdaptiveChains,
    #[serde(rename = "retarget.continue")]
    RetargetContinue,
    #[serde(rename = "retarget.listing_state")]
    RetargetListingState,
    #[serde(rename = "retarget.playback")]
    RetargetPlayback,
    #[serde(rename = "retarget.arm_extension")]
    RetargetArmExtension,
    #[serde(rename = "retarget.back")]
    RetargetBack,
    #[serde(rename = "retarget.chain_coverage")]
    RetargetChainCoverage,
    #[serde(rename = "retarget.seam_review")]
    RetargetSeamReview,
    #[serde(rename = "library.catalog")]
    LibraryCatalog,
    #[serde(rename = "library.status")]
    LibraryStatus,
    #[serde(rename = "library.import_begin")]
    LibraryImportBegin,
    #[serde(rename = "library.import_chunk")]
    LibraryImportChunk,
    #[serde(rename = "library.import_finish")]
    LibraryImportFinish,
    #[serde(rename = "library.import_abort")]
    LibraryImportAbort,
    #[serde(rename = "library.playback")]
    LibraryPlayback,
    #[serde(rename = "draft.edit.history")]
    DraftEditHistory,
    #[serde(rename = "draft.edit.undo")]
    DraftEditUndo,
    #[serde(rename = "draft.edit.redo")]
    DraftEditRedo,
    #[serde(rename = "application.select_rig")]
    ApplicationSelectRig,
    #[serde(rename = "application.variation_catalog")]
    ApplicationVariationCatalog,
    #[serde(rename = "application.select_variation")]
    ApplicationSelectVariation,
    #[serde(rename = "saved.catalog")]
    SavedCatalog,
    #[serde(rename = "saved.get")]
    SavedGet,
    #[serde(rename = "saved.open")]
    SavedOpen,
    #[serde(rename = "saved.delete")]
    SavedDelete,
    #[serde(rename = "export.prepare")]
    ExportPrepare,
    #[serde(rename = "export.chunk")]
    ExportChunk,
    #[serde(rename = "export.release")]
    ExportRelease,
    #[serde(rename = "draft.attach.status")]
    DraftAttachStatus,
    #[serde(rename = "draft.attach")]
    DraftAttach,
    #[serde(other)]
    Unknown,
}

/// Check a native or browser-observed UTF-8 byte extent, not UTF-16 units.
pub fn valid_authoring_id_bytes(bytes: usize) -> bool {
    (1..=MAX_AUTHORING_ID_BYTES).contains(&bytes)
}

/// The browser can represent only JSON-safe u64 sequence values exactly.
pub fn valid_browser_sequence(sequence: f64) -> bool {
    sequence.is_finite()
        && sequence.fract() == 0.0
        && (1.0..=MAX_BROWSER_SEQUENCE as f64).contains(&sequence)
}

/// u32 native deadlines are exactly representable in f64; browser values
/// preserve the integer requirement and are never truncated to u32 first.
pub fn valid_authoring_deadline(deadline: f64) -> bool {
    deadline.is_finite()
        && deadline.fract() == 0.0
        && (f64::from(MIN_AUTHORING_DEADLINE_MS)..=f64::from(MAX_AUTHORING_DEADLINE_MS))
            .contains(&deadline)
}

pub fn valid_authoring_frame(bytes: usize) -> bool {
    bytes <= MAX_AUTHORING_REQUEST_BYTES
}

/// Deserialize a string observation directly using the same enum/serde
/// names as the native typed envelope, rather than a second allowlist.
pub fn known_authoring_operation(operation: &str) -> bool {
    use serde::de::value::{Error, StrDeserializer};
    matches!(AuthoringOperation::deserialize(StrDeserializer::<Error>::new(operation)), Ok(value) if value != AuthoringOperation::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_boundaries() {
        assert!(!valid_authoring_id_bytes(0));
        assert!(valid_authoring_id_bytes(64));
        assert!(!valid_authoring_id_bytes(65));
        for invalid in [
            0.0,
            -0.0,
            -1.0,
            0.5,
            9_007_199_254_740_992.0,
            f64::NAN,
            f64::INFINITY,
        ] {
            assert!(!valid_browser_sequence(invalid));
        }
        assert!(valid_browser_sequence(1.0));
        assert!(valid_browser_sequence(9_007_199_254_740_991.0));
        for invalid in [99.0, 100.5, 30_001.0, f64::NAN, f64::INFINITY] {
            assert!(!valid_authoring_deadline(invalid));
        }
        assert!(valid_authoring_deadline(100.0));
        assert!(valid_authoring_deadline(30_000.0));
        assert!(valid_authoring_frame(MAX_AUTHORING_REQUEST_BYTES));
        assert!(!valid_authoring_frame(MAX_AUTHORING_REQUEST_BYTES + 1));
        for valid in [
            "viewport.state",
            "rig.catalog.get",
            "rigging.branch_review",
            "draft.attach",
            "library.import_begin",
        ] {
            assert!(known_authoring_operation(valid), "{valid}");
        }
        for invalid in [
            "",
            "Unknown",
            "unknown",
            "viewport.state ",
            "Viewport.state",
            "draft.attach\0",
        ] {
            assert!(!known_authoring_operation(invalid), "{invalid}");
        }
    }
}
