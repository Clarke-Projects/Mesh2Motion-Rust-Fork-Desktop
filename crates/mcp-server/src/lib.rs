#![forbid(unsafe_code)]

mod animation_document;
mod authoring_bridge;
mod ipc;
#[cfg(feature = "desktop-lifecycle")]
pub mod lifecycle;
mod model;
mod pose_observation;
#[cfg(feature = "mcp-server")]
mod server;

#[cfg(all(feature = "ipc-host", unix))]
mod host;
#[cfg(all(feature = "ipc-host", not(unix)))]
mod host_stub;
#[cfg(feature = "ipc-host")]
mod store;

pub use animation_document::*;
pub use authoring_bridge::{
    AuthoringError, AuthoringErrorCode, AuthoringOperation, AuthoringRequest, AuthoringResponse,
    AUTHORING_BRIDGE_PROTOCOL, MAX_AUTHORING_DEADLINE_MS, MAX_AUTHORING_ID_BYTES,
    MAX_AUTHORING_REQUEST_BYTES, MIN_AUTHORING_DEADLINE_MS,
};
#[cfg(all(feature = "ipc-host", unix))]
pub use host::{HostError, McpHost};
#[cfg(all(feature = "ipc-host", not(unix)))]
pub use host_stub::{HostError, McpHost};
pub use ipc::{
    AppSnapshotSource, AuthoringFuture, AuthoringHandler, IpcClient, IpcError, IpcRequest,
    IpcResponse, PoseImageChunkFuture, PoseImageChunkHandler, PoseObservationFuture,
    PoseObservationHandler, SnapshotFuture, IPC_MAX_FRAME_BYTES, IPC_PROTOCOL_VERSION,
    MAX_POSE_RESPONSE_FRAME_BYTES,
};
pub use model::*;
pub use pose_observation::{
    PoseImageChunkRequest, PoseImageChunkResponse, PoseObservationError, PoseObservationOperation,
    PoseObservationRequest, PoseObservationResponse, MAX_IMAGE_CHUNK_BYTES, MAX_POSE_DEADLINE_MS,
    MAX_POSE_ID_BYTES, MAX_POSE_REQUEST_BYTES, MIN_POSE_DEADLINE_MS,
    OBSERVATION_IMAGE_REQUEST_EVENT, OBSERVATION_IMAGE_RESPOND_COMMAND, POSE_OBSERVATION_PROTOCOL,
};
#[cfg(feature = "mcp-server")]
pub use server::Mesh2MotionMcp;
#[cfg(feature = "ipc-host")]
pub use store::{SnapshotStore, StoreDiagnostics, StoreError, StoreStatus};

#[cfg(test)]
mod test_fixtures;
#[cfg(all(test, feature = "mcp-server"))]
mod tests;

/// Shared native host and sidecar wire ceilings for managed export artifacts.
pub const MAX_EXPORT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_EXPORT_CHUNK: usize = 96 * 1024;
#[cfg(feature = "mcp-server")]
mod managed_export;
#[cfg(feature = "mcp-server")]
mod managed_import;

/// Exact sidecar tool inventory. Tested against the actual MCP router.
pub const MCP_TOOL_NAMES: &[&str] = &[
    "application_get_status",
    "renderer_get_state",
    "rigs_list",
    "animations_list",
    "scene_inspect",
    "skeleton_get_catalog",
    "animation_create_draft",
    "animation_set_bone_keyframes",
    "animation_validate_draft",
    "animation_preview_draft",
    "animation_commit_draft",
    "animation_cancel_draft",
    "animation_pose_guide",
    "animation_pose_presets",
    "animation_library_catalog",
    "animation_library_status",
    "animation_library_playback",
    "application_select_rig",
    "application_variation_catalog",
    "application_select_variation",
    "animation_saved_clip_catalog",
    "animation_saved_clip_get",
    "animation_open_saved_clip",
    "animation_delete_saved_clip",
    "animation_export_glb",
    "application_set_page",
    "rigging_get_state",
    "rigging_import_catalog",
    "rigging_import_glb",
    "rigging_import_fbx_catalog",
    "rigging_import_fbx",
    "animation_library_import_glb",
    "rigging_preview_weights",
    "rigging_mesh_vertices",
    "rigging_paint_vertices",
    "rigging_weight_undo",
    "rigging_weight_redo",
    "rigging_weight_test_mode",
    "rigging_finish_weight_painting",
    "remix_get_state",
    "remix_set_slots",
    "remix_playback",
    "viewport_get_state",
    "viewport_set",
    "retarget_get_state",
    "retarget_select_source",
    "retarget_auto_map",
    "retarget_set_mapping",
    "retarget_motion_evidence",
    "retarget_set_motion_limits",
    "retarget_set_adaptive_chains",
    "retarget_continue",
    "retarget_listing_state",
    "retarget_playback",
    "retarget_set_arm_extension",
    "retarget_back_to_mapping",
    "retarget_export_glb",
    "retarget_export_fbx",
    "retarget_chain_coverage",
    "retarget_seam_review",
    "rigging_load_reference_model",
    "rigging_select_template",
    "rigging_geometry_review",
    "rigging_branch_review",
    "rigging_candidate_review",
    "rigging_bind_model",
    "rigging_transform_model",
    "rigging_edit_bone",
    "rigging_undo",
    "rigging_redo",
    "animation_undo_commit",
    "animation_draft_handoff_status",
    "animation_attach_draft",
    "animation_edit_history",
    "animation_undo_edit",
    "animation_redo_edit",
    "animation_export_draft",
    "animation_get_draft",
    "animation_import_draft",
    "animation_observe_pose",
    "animation_capture_view",
    "animation_session_status",
    "animation_cancel_session",
];
