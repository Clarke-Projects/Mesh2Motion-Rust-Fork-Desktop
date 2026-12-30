use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

use m2m_document::managed_transport::{decode_base64, encode_base64};
use rmcp::{
    handler::server::wrapper::{Json, Parameters},
    model::CallToolResult,
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

mod args;
mod observation;
use observation::CachedObservation;
// Keep existing server::* argument type paths used by tools and tests.
pub use args::*;

use crate::{
    AnimationBone, AnimationChannel, AnimationClip, AnimationDocument, AnimationDraftStore,
    AnimationInfo, AnimationOrigin, AnimationRig, AnimationValidation, AppPhase, AppSnapshotSource,
    AuthoringErrorCode, AuthoringOperation, AuthoringRequest, ControlSnapshot, IpcError,
    LiveRigCatalog, RendererInfo, RigInfo, SceneInfo, SnapshotInfo, ToolEnvelope, ToolError,
    ValidationState, AUTHORING_BRIDGE_PROTOCOL, MAX_DOCUMENT_BYTES,
};

#[derive(Clone)]
pub struct Mesh2MotionMcp {
    source: Arc<dyn AppSnapshotSource>,
    authoring_session_id: String,
    drafts: AnimationDraftStore,
    live_catalog: Arc<Mutex<Option<CachedLiveCatalog>>>,
    observation_captures: Arc<Mutex<HashMap<String, CachedObservation>>>,
    expired_observation_ids: Arc<Mutex<std::collections::HashSet<String>>>,
    next_observation_sequence: Arc<std::sync::atomic::AtomicU64>,
    next_authoring_sequence: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Clone)]
struct CachedLiveCatalog {
    identifier: String,
    fingerprint: String,
    bones: Vec<AnimationBone>,
}

type LocalToolError = Box<Json<ToolEnvelope<serde_json::Value>>>;

impl Mesh2MotionMcp {
    async fn managed_glb_import(
        &self,
        args: RiggingImportArgs,
        rig_fingerprint: Option<String>,
    ) -> Json<ToolEnvelope<Value>> {
        self.managed_model_import(
            args,
            rig_fingerprint,
            crate::managed_import::ManagedImportFormat::Glb,
            false,
        )
        .await
    }
    async fn managed_model_import(
        &self,
        args: RiggingImportArgs,
        rig_fingerprint: Option<String>,
        format: crate::managed_import::ManagedImportFormat,
        rerig_geometry: bool,
    ) -> Json<ToolEnvelope<Value>> {
        use crate::managed_import::{
            load_checked, load_checked_for, ImportKind, ManagedImportFormat, MAX_IMPORT_CHUNK,
        };
        let animation = rig_fingerprint.is_some();
        let kind = if animation {
            ImportKind::Animation
        } else {
            ImportKind::Model
        };
        let (begin, chunk_op, finish, abort) = if animation {
            (
                AuthoringOperation::LibraryImportBegin,
                AuthoringOperation::LibraryImportChunk,
                AuthoringOperation::LibraryImportFinish,
                AuthoringOperation::LibraryImportAbort,
            )
        } else {
            (
                AuthoringOperation::RiggingImportBegin,
                AuthoringOperation::RiggingImportChunk,
                AuthoringOperation::RiggingImportFinish,
                AuthoringOperation::RiggingImportAbort,
            )
        };
        let fail =
            |message: &str| Json(ToolEnvelope::failure("IMPORT_FAILED", message, false, None));
        if !format.valid_file_name(&args.file_name)
            || !valid_state_token(&args.expected_sha256)
            || !valid_state_token(&args.expected_state_token)
            || rig_fingerprint
                .as_deref()
                .is_some_and(|fp| !valid_state_token(fp))
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact managed filename, SHA-256 and state token required",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "release the existing draft or committed history before importing",
                false,
                None,
            ));
        }
        let name = args.file_name.clone();
        let sha = args.expected_sha256.clone();
        let bytes = match tokio::task::spawn_blocking(move || match format {
            ManagedImportFormat::Glb => load_checked(&name, &sha, kind),
            ManagedImportFormat::Fbx => load_checked_for(&name, &sha, kind, format),
        })
        .await
        {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(message)) if message.contains("digest changed") => {
                return Json(ToolEnvelope::failure(
                    "STALE_REVISION",
                    &message,
                    false,
                    None,
                ))
            }
            Ok(Err(message)) => return fail(&message),
            Err(error) => return fail(&error.to_string()),
        };
        let mut payload = json!({
            "file_name":args.file_name, "sha256":args.expected_sha256, "byte_len":bytes.len(),
            "expected_state_token":args.expected_state_token, "expected_rig_fingerprint":rig_fingerprint
        });
        if !animation {
            payload
                .as_object_mut()
                .expect("object")
                .remove("expected_rig_fingerprint");
        }
        if format == ManagedImportFormat::Fbx {
            payload["source_format"] = json!("fbx");
        }
        if rerig_geometry {
            payload["rerig_geometry"] = json!(true);
        }
        let response = self.authoring_call(begin, payload).await;
        if !response.0.ok {
            return response;
        }
        let Some(data) = response.0.data else {
            return fail("missing import upload metadata");
        };
        let Some(artifact_id) = data["artifact_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 100)
            .map(str::to_owned)
        else {
            return fail("invalid import artifact identity");
        };
        let transfer: Result<(), String> = async {
            if data["byte_len"].as_u64() != Some(bytes.len() as u64)
                || data["next_offset"].as_u64() != Some(0)
                || data["max_chunk_bytes"].as_u64() != Some(MAX_IMPORT_CHUNK as u64)
            {
                return Err("invalid import chunk metadata".into());
            }
            let started = std::time::Instant::now();
            let mut offset = 0usize;
            for chunk in bytes.chunks(MAX_IMPORT_CHUNK) {
                if started.elapsed() > std::time::Duration::from_secs(60) {
                    return Err("import transfer expired".into());
                }
                let result=self.authoring_call(chunk_op, json!({
                    "artifact_id":artifact_id, "offset":offset, "bytes_base64":encode_base64(chunk)
                })).await;
                if !result.0.ok {
                    return Err("native model upload chunk refused".into());
                }
                let reply = result.0.data.ok_or("missing chunk receipt")?;
                offset += chunk.len();
                if reply["artifact_id"].as_str() != Some(artifact_id.as_str())
                    || reply["next_offset"].as_u64() != Some(offset as u64)
                    || reply["complete"].as_bool() != Some(offset == bytes.len())
                {
                    return Err("invalid upload chunk receipt".into());
                }
            }
            Ok(())
        }
        .await;
        if let Err(message) = transfer {
            let _ = self
                .authoring_call(abort, json!({"artifact_id":artifact_id}))
                .await;
            return fail(&message);
        }
        let response = self
            .authoring_call(finish, json!({"artifact_id":artifact_id}))
            .await;
        if !response.0.ok {
            let _ = self
                .authoring_call(abort, json!({"artifact_id":artifact_id}))
                .await;
            return response;
        }
        if response
            .0
            .data
            .as_ref()
            .and_then(|value| value["imported_sha256"].as_str())
            != Some(args.expected_sha256.as_str())
        {
            return fail("actual imported artifact SHA-256 receipt did not match");
        }
        if rerig_geometry
            && response
                .0
                .data
                .as_ref()
                .and_then(|v| v["rerig_geometry"].as_bool())
                != Some(true)
        {
            return fail("Native Create did not confirm the requested geometry-only re-rig");
        }
        if animation {
            let entries = response
                .0
                .data
                .as_ref()
                .and_then(|v| v["imported_entries"].as_array());
            if entries.is_none_or(|entries| {
                entries.is_empty()
                    || entries.len() > 8
                    || entries
                        .iter()
                        .any(|e| e["id"].as_str().is_none_or(str::is_empty))
            }) {
                return fail("invalid committed animation catalog receipt");
            }
        } else if let Ok(mut catalog) = self.live_catalog.lock() {
            *catalog = None;
        }
        response
    }

    pub fn new(source: Arc<dyn AppSnapshotSource>) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            source,
            authoring_session_id: format!(
                "mcp-{}-{nonce}-{}",
                std::process::id(),
                NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
            ),
            drafts: AnimationDraftStore::default(),
            live_catalog: Arc::new(Mutex::new(None)),
            observation_captures: Arc::new(Mutex::new(HashMap::new())),
            expired_observation_ids: Arc::new(Mutex::new(std::collections::HashSet::new())),
            next_observation_sequence: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            next_authoring_sequence: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    fn cached_live_catalog(&self) -> Result<CachedLiveCatalog, LocalToolError> {
        self.live_catalog
            .lock()
            .map_err(|_| {
                Box::new(Json(ToolEnvelope::failure(
                    "INTERNAL",
                    "live rig catalog is unavailable",
                    false,
                    None,
                )))
            })?
            .clone()
            .ok_or_else(|| {
                Box::new(Json(ToolEnvelope::failure(
                    "RIG_UNAVAILABLE",
                    "read the live skeleton catalog before authoring",
                    true,
                    None,
                )))
            })
    }

    fn document_for_validation(
        &self,
        candidate: Option<AnimationDocument>,
    ) -> Result<(CachedLiveCatalog, AnimationDocument), LocalToolError> {
        let catalog = self.cached_live_catalog()?;
        let document = match candidate {
            Some(document) => document,
            None => self.drafts.get(&self.authoring_session_id).map_err(|_| {
                Box::new(Json(ToolEnvelope::failure(
                    "INVALID_DOCUMENT",
                    "create or import a draft before this operation",
                    false,
                    None,
                )))
            })?,
        };
        if let Err(errors) = document.validate(&catalog.fingerprint, &catalog.bones) {
            return Err(Box::new(Json(ToolEnvelope::failure(
                "INVALID_DOCUMENT",
                &errors.join("; "),
                false,
                None,
            ))));
        }
        Ok((catalog, document))
    }

    /// Read the application-owned draft, then reconcile the validated mirror.
    /// No client-provided document is accepted on this read path.
    async fn synchronize_draft(&self) -> Json<ToolEnvelope<Value>> {
        let mut response = self
            .authoring_call(AuthoringOperation::DraftExport, json!({}))
            .await;
        if !response.0.ok {
            return response;
        }
        let catalog = match self.cached_live_catalog() {
            Ok(catalog) => catalog,
            Err(error) => return *error,
        };
        let Some(raw_document) = response.0.data.as_ref().and_then(|v| v.get("document")) else {
            return Json(ToolEnvelope::failure(
                "INVALID_DOCUMENT",
                "native draft export did not include a document",
                false,
                None,
            ));
        };
        let document = match serde_json::from_value::<AnimationDocument>(raw_document.clone()) {
            Ok(document) => document,
            Err(error) => {
                return Json(ToolEnvelope::failure(
                    "INVALID_DOCUMENT",
                    &format!("native document shape: {error}"),
                    false,
                    None,
                ))
            }
        };
        // A successful native create/import can precede this mirror (including
        // after a transient readback error). The app is the only initializer.
        let reconciled = if matches!(
            self.drafts.get(&self.authoring_session_id),
            Err(crate::DraftError::Missing)
        ) {
            self.drafts
                .create(
                    &self.authoring_session_id,
                    document,
                    &catalog.fingerprint,
                    &catalog.bones,
                )
                .and_then(|()| self.drafts.get(&self.authoring_session_id))
        } else {
            self.drafts.reconcile_authoritative(
                &self.authoring_session_id,
                document,
                &catalog.fingerprint,
                &catalog.bones,
            )
        };
        match reconciled {
            Ok(document) => {
                if let Some(data) = response.0.data.as_mut().and_then(Value::as_object_mut) {
                    data.insert("revision".into(), json!(document.revision));
                    data.insert("draft_id".into(), json!(self.authoring_session_id));
                }
                response
            }
            Err(error) => Json(ToolEnvelope::failure("STALE_REVISION",
                &format!("native draft could not be reconciled ({error:?}); cancel and recreate if the rig or draft was replaced"),
                false, None)),
        }
    }

    /// Preserve the real commit receipt even when the subsequent read fails;
    /// never imply that an already-committed library mutation was rolled back.
    async fn with_draft_readback(
        &self,
        mut response: Json<ToolEnvelope<Value>>,
    ) -> Json<ToolEnvelope<Value>> {
        if response.0.ok {
            let readback = self.synchronize_draft().await.0;
            if let Some(data) = response.0.data.as_mut().and_then(Value::as_object_mut) {
                let info = if readback.ok {
                    json!({"status":"verified","revision":readback.data.as_ref().and_then(|v| v.get("revision"))})
                } else {
                    json!({"status":"unavailable","error":readback.error,
                           "next":"Mutation accepted by application; use animation_get_draft before another edit."})
                };
                data.insert("readback".into(), info);
            }
        }
        response
    }

    async fn read_snapshot(&self, tool: &'static str) -> Result<ControlSnapshot, IpcError> {
        let result = self.source.snapshot().await;
        let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        match &result {
            Ok(snapshot) => eprintln!(
                "M2M_MCP_TOOL timestamp={timestamp} tool={tool} result=snapshot sequence={} age_ms={}",
                snapshot.meta.sequence, snapshot.meta.age_ms
            ),
            Err(error) => eprintln!(
                "M2M_MCP_TOOL timestamp={timestamp} tool={tool} result=error code={error:?}"
            ),
        }
        result
    }

    async fn authoring_call(
        &self,
        operation: AuthoringOperation,
        payload: serde_json::Value,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        // A conflict is not permission to cancel another client (or the GUI).
        // Recover abandoned sessions explicitly through the native owner controls.
        self.authoring_call_once(operation, payload).await
    }

    async fn authoring_call_once(
        &self,
        operation: AuthoringOperation,
        payload: serde_json::Value,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let sequence = self
            .next_authoring_sequence
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .saturating_add(1);
        let request = AuthoringRequest {
            protocol: AUTHORING_BRIDGE_PROTOCOL.to_owned(),
            request_id: format!("mcp-{}-{sequence}", self.authoring_session_id),
            session_id: self.authoring_session_id.clone(),
            sequence,
            deadline_ms: 30_000,
            operation,
            payload,
        };
        match self.source.authoring_request(request).await {
            Ok(response) if response.ok && response.result.is_some() => Json(ToolEnvelope {
                ok: true,
                data: response.result,
                error: None,
                meta: None,
            }),
            Ok(response) if !response.ok => {
                let (code, message) = response
                    .error
                    .map(|error| (authoring_error_code(error.code), error.message))
                    .unwrap_or(("INTERNAL", "native authoring request failed".to_owned()));
                Json(ToolEnvelope::failure(code, &message, false, None))
            }
            Ok(_) => Json(ToolEnvelope::ipc_error()),
            Err(error) => Json(error_envelope(error)),
        }
    }

    /// Release the single app-side authoring session when this stdio peer exits.
    /// A later MCP process receives a new session ID and otherwise cannot replace
    /// the frontend dispatcher's retained prior session.
    pub async fn cancel_authoring_session(&self) {
        let response = self
            .authoring_call(AuthoringOperation::SessionCancel, serde_json::json!({}))
            .await;
        if response.0.ok {
            let _ = self.drafts.remove(&self.authoring_session_id);
            if let Ok(mut captures) = self.observation_captures.lock() {
                captures.clear();
            }
        }
    }
}

fn authoring_error_code(code: AuthoringErrorCode) -> &'static str {
    match code {
        AuthoringErrorCode::BadProtocol => "BAD_PROTOCOL",
        AuthoringErrorCode::UnknownOperation => "UNKNOWN_OPERATION",
        AuthoringErrorCode::BadRequest => "BAD_REQUEST",
        AuthoringErrorCode::StaleRevision => "STALE_REVISION",
        AuthoringErrorCode::PayloadTooLarge => "PAYLOAD_TOO_LARGE",
        AuthoringErrorCode::DeadlineExceeded => "DEADLINE_EXCEEDED",
        AuthoringErrorCode::DuplicateRequestId => "DUPLICATE_REQUEST_ID",
        AuthoringErrorCode::SessionConflict => "SESSION_CONFLICT",
        AuthoringErrorCode::RigUnavailable => "RIG_UNAVAILABLE",
        AuthoringErrorCode::RigMismatch => "RIG_MISMATCH",
        AuthoringErrorCode::InvalidDocument => "INVALID_DOCUMENT",
        AuthoringErrorCode::PreviewActive => "PREVIEW_ACTIVE",
        AuthoringErrorCode::ConfirmationRequired => "CONFIRMATION_REQUIRED",
        AuthoringErrorCode::ConfirmationDenied => "CONFIRMATION_DENIED",
        AuthoringErrorCode::ConfirmationExpired => "CONFIRMATION_EXPIRED",
        AuthoringErrorCode::CommitFailed => "COMMIT_FAILED",
        AuthoringErrorCode::UndoFailed => "UNDO_FAILED",
        AuthoringErrorCode::Internal => "INTERNAL",
        AuthoringErrorCode::AuthoringDisabled => "AUTHORING_DISABLED",
        AuthoringErrorCode::AppDisconnected => "APP_DISCONNECTED",
    }
}

#[cfg(test)]
mod live_catalog_tests {
    use super::*;

    fn catalog() -> LiveRigCatalogData {
        LiveRigCatalogData {
            rig: LiveRigIdentity {
                identifier: "human".to_owned(),
                fingerprint: "a".repeat(64),
            },
            bones: vec![LiveBoneData {
                id: "human:bone:000".to_owned(),
                display_name: "root".to_owned(),
                index: 0,
                parent_id: None,
                local_position: [0.0, 0.0, 0.0],
                local_quaternion: [0.0, 0.0, 0.0, 1.0],
                local_scale: [1.0, 1.0, 1.0],
            }],
        }
    }

    #[test]
    fn live_catalog_requires_a_real_shaped_fingerprint_and_normalized_bones() {
        assert!(catalog().is_well_formed());
        let mut invalid = catalog();
        invalid.bones[0].local_quaternion = [0.0, 0.0, 0.0, 2.0];
        assert!(!invalid.is_well_formed());
        let mut invalid = catalog();
        invalid.rig.fingerprint = "fixture".to_owned();
        assert!(!invalid.is_well_formed());
        let mut invalid = catalog();
        invalid.bones[0].parent_id = Some("missing".to_owned());
        assert!(!invalid.is_well_formed());
    }
}

impl LiveRigCatalogData {
    fn is_well_formed(&self) -> bool {
        use std::collections::HashSet;
        if self.rig.identifier.trim().is_empty()
            || self.rig.fingerprint.len() != 64
            || !self
                .rig
                .fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || self.bones.is_empty()
            || self.bones.len() > crate::MAX_BONES
        {
            return false;
        }
        let mut ids = HashSet::new();
        let mut indices = HashSet::new();
        if self.bones.iter().any(|bone| {
            bone.id.trim().is_empty()
                || !ids.insert(bone.id.as_str())
                || !indices.insert(bone.index)
                || bone.local_position.iter().any(|value| !value.is_finite())
                || bone.local_scale.iter().any(|value| !value.is_finite())
                || bone.local_quaternion.iter().any(|value| !value.is_finite())
                || (bone
                    .local_quaternion
                    .iter()
                    .map(|value| value * value)
                    .sum::<f64>()
                    .sqrt()
                    - 1.0)
                    .abs()
                    > 1e-4
        }) {
            return false;
        }
        self.bones.iter().all(|bone| {
            bone.parent_id
                .as_ref()
                .is_none_or(|parent_id| parent_id != &bone.id && ids.contains(parent_id.as_str()))
        })
    }
}

#[derive(Clone, Debug, serde::Deserialize, JsonSchema, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiveRigCatalogData {
    pub rig: LiveRigIdentity,
    pub bones: Vec<LiveBoneData>,
}

#[derive(Clone, Debug, serde::Deserialize, JsonSchema, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiveRigIdentity {
    pub identifier: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, serde::Deserialize, JsonSchema, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiveBoneData {
    pub id: String,
    pub display_name: String,
    pub index: u16,
    pub parent_id: Option<String>,
    pub local_position: [f64; 3],
    pub local_quaternion: [f64; 4],
    pub local_scale: [f64; 3],
}

#[derive(Deserialize)]
struct PreparedGlb {
    artifact_id: String,
    byte_len: usize,
    sha256: String,
    max_chunk_bytes: usize,
    format: String,
    fbx_preset: Option<String>,
    contents: String,
    bone_naming: String,
    animation_ids: Vec<String>,
}

#[derive(Deserialize)]
struct GlbChunk {
    artifact_id: String,
    offset: usize,
    next_offset: Option<usize>,
    total_bytes: usize,
    bytes_base64: String,
}

fn valid_state_token(token: &str) -> bool {
    m2m_document::managed_upload_policy::valid_lower_digest(token)
}

fn valid_saved_clip_binding(id: &str, digest: &str) -> bool {
    id.strip_prefix("authored-").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 120
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) && m2m_document::managed_upload_policy::valid_lower_digest(digest)
}

#[derive(Clone, Debug, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationStatusData {
    pub phase: AppPhase,
    pub page: crate::AppPage,
    pub version: String,
    pub build: String,
    pub uptime_ms: u64,
    pub diagnostics_enabled: bool,
    pub snapshot: SnapshotInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase_inputs: Option<crate::model::PhaseInputs>,
}

#[derive(Clone, Debug, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListData<T> {
    pub items: Vec<T>,
    pub count: usize,
}

#[derive(Clone, Debug, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SceneInspectData {
    pub scene: SceneInfo,
    pub truncated: bool,
}

#[rmcp::tool_handler(router = Self::tool_router(), name = "mesh2motion-rust-fork-desktop-mcp")]
impl rmcp::ServerHandler for Mesh2MotionMcp {
    fn supported_protocol_versions(
        &self,
    ) -> std::borrow::Cow<'static, [rmcp::model::ProtocolVersion]> {
        std::borrow::Cow::Borrowed(rmcp::model::ProtocolVersion::known_up_to(
            &rmcp::model::ProtocolVersion::V_2025_11_25,
        ))
    }
}

#[tool_router]
impl Mesh2MotionMcp {
    #[tool(
        name = "application_get_status",
        description = "Read the current Mesh2Motion application phase and version."
    )]
    pub async fn application_get_status(
        &self,
        Parameters(args): Parameters<ApplicationStatusArgs>,
    ) -> Json<ToolEnvelope<ApplicationStatusData>> {
        let _ = args.include_diagnostics;
        match self.read_snapshot("application_get_status").await {
            Ok(snapshot) => {
                let data = ApplicationStatusData {
                    phase: snapshot.application.phase,
                    page: snapshot.application.page,
                    version: snapshot.application.version,
                    build: snapshot.application.build,
                    uptime_ms: snapshot.application.uptime_ms,
                    diagnostics_enabled: snapshot.application.diagnostics_enabled,
                    snapshot: SnapshotInfo {
                        sequence: snapshot.meta.sequence,
                        captured_at: snapshot.meta.captured_at.clone(),
                        age_ms: snapshot.meta.age_ms,
                    },
                    phase_inputs: snapshot.application.phase_inputs.clone(),
                };
                Json(ToolEnvelope::success(data, &snapshot.meta))
            }
            Err(error) => Json(error_envelope(error)),
        }
    }

    #[tool(
        name = "renderer_get_state",
        description = "Read measured WebGL and render-loop state; unavailable fields are omitted."
    )]
    pub async fn renderer_get_state(
        &self,
        Parameters(_args): Parameters<RendererStateArgs>,
    ) -> Json<ToolEnvelope<RendererInfo>> {
        match self.read_snapshot("renderer_get_state").await {
            Ok(snapshot) => {
                if let Some(error) = freshness_error(&snapshot) {
                    return Json(error);
                }
                if matches!(
                    snapshot.application.phase,
                    AppPhase::Uninitialized | AppPhase::Closed
                ) {
                    return Json(ToolEnvelope::failure(
                        "NOT_READY",
                        "Renderer state is not available in this application phase.",
                        true,
                        Some(&snapshot.meta),
                    ));
                }
                Json(ToolEnvelope::success(
                    snapshot.renderer.clone(),
                    &snapshot.meta,
                ))
            }
            Err(error) => Json(error_envelope(error)),
        }
    }

    #[tool(
        name = "rigs_list",
        description = "List configured rig names and bundle-relative asset keys."
    )]
    pub async fn rigs_list(
        &self,
        Parameters(args): Parameters<RigsListArgs>,
    ) -> Json<ToolEnvelope<ListData<RigInfo>>> {
        if args.include_asset_paths {
            return Json(ToolEnvelope::failure(
                "PERMISSION_DENIED",
                "Absolute asset paths are not exposed by this server.",
                false,
                None,
            ));
        }
        match self.read_snapshot("rigs_list").await {
            Ok(snapshot) => {
                if let Some(error) = freshness_error(&snapshot) {
                    return Json(error);
                }
                if !matches!(
                    snapshot.application.phase,
                    AppPhase::Loading | AppPhase::Ready | AppPhase::Degraded
                ) {
                    return Json(not_ready(&snapshot));
                }
                let count = snapshot.rigs.len();
                Json(ToolEnvelope::success(
                    ListData {
                        items: snapshot.rigs,
                        count,
                    },
                    &snapshot.meta,
                ))
            }
            Err(error) => Json(error_envelope(error)),
        }
    }

    #[tool(
        name = "animations_list",
        description = "List loaded or configured animation metadata without clip data."
    )]
    pub async fn animations_list(
        &self,
        Parameters(args): Parameters<AnimationsListArgs>,
    ) -> Json<ToolEnvelope<ListData<AnimationInfo>>> {
        match self.read_snapshot("animations_list").await {
            Ok(snapshot) => {
                if let Some(error) = freshness_error(&snapshot) {
                    return Json(error);
                }
                if snapshot.application.phase == AppPhase::Fatal {
                    return Json(ToolEnvelope::failure(
                        "ENGINE_FATAL",
                        "Animation state is unavailable after a fatal engine error.",
                        false,
                        Some(&snapshot.meta),
                    ));
                }
                if !matches!(
                    snapshot.application.phase,
                    AppPhase::Ready | AppPhase::Degraded
                ) {
                    return Json(not_ready(&snapshot));
                }
                let items = snapshot
                    .animations
                    .into_iter()
                    .filter(|animation| {
                        (args.include_custom
                            || animation.source_type != crate::AnimationSource::CustomImport)
                            && (args.include_manifest
                                || animation.origin != AnimationOrigin::Manifest)
                            && args
                                .rig
                                .as_ref()
                                .is_none_or(|rig| animation.rig.as_deref() == Some(rig.as_str()))
                    })
                    .collect::<Vec<_>>();
                let count = items.len();
                Json(ToolEnvelope::success(
                    ListData { items, count },
                    &snapshot.meta,
                ))
            }
            Err(error) => Json(error_envelope(error)),
        }
    }

    #[tool(
        name = "scene_inspect",
        description = "Read safe scene counts, names, and camera position; never returns geometry or paths."
    )]
    pub async fn scene_inspect(
        &self,
        Parameters(args): Parameters<SceneInspectArgs>,
    ) -> Json<ToolEnvelope<SceneInspectData>> {
        if !(1..=256).contains(&args.max_bones) {
            return Json(ToolEnvelope::failure(
                "INVALID_PARAMS",
                "maxBones must be between 1 and 256.",
                false,
                None,
            ));
        }
        match self.read_snapshot("scene_inspect").await {
            Ok(snapshot) => {
                if let Some(error) = freshness_error(&snapshot) {
                    return Json(error);
                }
                if snapshot.application.phase == AppPhase::Fatal {
                    return Json(ToolEnvelope::failure(
                        "ENGINE_FATAL",
                        "Scene state is unavailable after a fatal engine error.",
                        false,
                        Some(&snapshot.meta),
                    ));
                }
                if !matches!(
                    snapshot.application.phase,
                    AppPhase::Ready | AppPhase::Degraded
                ) {
                    return Json(not_ready(&snapshot));
                }
                let mut scene = snapshot.scene.clone();
                let max_bones = usize::from(args.max_bones);
                let truncated = scene.skeleton.bone_names.len() > max_bones;
                scene.skeleton.bone_names.truncate(max_bones);
                if !args.include_counts {
                    scene.model.mesh_count = 0;
                    scene.model.vertex_count = 0;
                    scene.model.triangle_count = 0;
                    scene.skeleton.bone_count = 0;
                    scene.animations.loaded_count = 0;
                    scene.object_count = 0;
                }
                Json(ToolEnvelope::success(
                    SceneInspectData { scene, truncated },
                    &snapshot.meta,
                ))
            }
            Err(error) => Json(error_envelope(error)),
        }
    }

    #[tool(
        name = "skeleton_get_catalog",
        description = "Read the current live rig and bone catalog from the native Three.js skeleton."
    )]
    pub async fn skeleton_get_catalog(
        &self,
        Parameters(_args): Parameters<RendererStateArgs>,
    ) -> Json<ToolEnvelope<LiveRigCatalogData>> {
        let response = self
            .authoring_call(AuthoringOperation::RigCatalogGet, serde_json::json!({}))
            .await
            .0;
        if !response.ok {
            return Json(ToolEnvelope {
                ok: false,
                data: None,
                error: response.error,
                meta: None,
            });
        }
        match response
            .data
            .and_then(|value| serde_json::from_value::<LiveRigCatalogData>(value).ok())
        {
            Some(data) if data.is_well_formed() => {
                let cached = CachedLiveCatalog {
                    identifier: data.rig.identifier.clone(),
                    fingerprint: data.rig.fingerprint.clone(),
                    bones: data
                        .bones
                        .iter()
                        .map(|bone| AnimationBone {
                            id: bone.id.clone(),
                            display_name: bone.display_name.clone(),
                            index: bone.index,
                            parent_id: bone.parent_id.clone(),
                        })
                        .collect(),
                };
                if let Ok(mut catalog) = self.live_catalog.lock() {
                    *catalog = Some(cached);
                }
                Json(ToolEnvelope {
                    ok: true,
                    data: Some(data),
                    error: None,
                    meta: None,
                })
            }
            _ => Json(ToolEnvelope {
                ok: false,
                data: None,
                error: Some(ToolError {
                    code: "INVALID_LIVE_CATALOG".to_owned(),
                    message: "The native application returned an invalid live rig catalog."
                        .to_owned(),
                    retryable: false,
                }),
                meta: None,
            }),
        }
    }

    #[tool(
        name = "animation_create_draft",
        description = "Create an empty draft for the current live rig; requires native authoring opt-in."
    )]
    pub async fn animation_create_draft(
        &self,
        Parameters(args): Parameters<CreateDraftArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let catalog = match self.cached_live_catalog() {
            Ok(catalog) => catalog,
            Err(error) => return *error,
        };
        let document = args.document.clone().unwrap_or_else(|| AnimationDocument {
            schema_version: crate::ANIMATION_DOCUMENT_SCHEMA.to_owned(),
            rig: AnimationRig {
                identifier: catalog.identifier.clone(),
                fingerprint: catalog.fingerprint.clone(),
            },
            bones: catalog.bones.clone(),
            rest_transforms: None,
            clip: AnimationClip {
                name: args
                    .name
                    .clone()
                    .unwrap_or_else(|| "Untitled Authored Clip".to_owned()),
                duration_seconds: args.duration_seconds.unwrap_or(2.0),
            },
            channels: Vec::new(),
            revision: 1,
            validation: AnimationValidation {
                state: ValidationState::Draft,
                errors: Vec::new(),
            },
        });
        if let Err(errors) = document.validate(&catalog.fingerprint, &catalog.bones) {
            return Json(ToolEnvelope::failure(
                "INVALID_DOCUMENT",
                &errors.join("; "),
                false,
                None,
            ));
        }
        if serde_json::to_vec(&document).map_or(true, |bytes| bytes.len() > MAX_DOCUMENT_BYTES) {
            return Json(ToolEnvelope::failure(
                "PAYLOAD_TOO_LARGE",
                "AnimationDocument exceeds the 256 KiB document ceiling",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "an authoring draft already exists for this session",
                false,
                None,
            ));
        }
        let mut response = self
            .authoring_call(
                AuthoringOperation::DraftCreate,
                serde_json::to_value(args).unwrap_or_default(),
            )
            .await;
        if response.0.ok {
            if let Some(data) = response.0.data.as_mut().and_then(Value::as_object_mut) {
                data.insert("draft_id".into(), json!(self.authoring_session_id));
            }
        }
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_set_bone_keyframes",
        description = "Atomically replace one live-rig bone channel at an expected draft revision. Values are local quaternions composed as rest * delta, not absolute identity rotations. Use the actual rig catalog, animation_pose_guide and compatible animation_pose_presets instead of guessing axis signs. Observe front AND right (or the anatomical side required), inspect actual pixels and projected joints, adjust and recapture before preview/commit. Never assess a correction from arithmetic alone."
    )]
    pub async fn animation_set_bone_keyframes(
        &self,
        Parameters(args): Parameters<SetBoneKeyframesArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let catalog = match self.cached_live_catalog() {
            Ok(catalog) => catalog,
            Err(error) => return *error,
        };
        let current = match self.drafts.get(&self.authoring_session_id) {
            Ok(document) => document,
            Err(_) => {
                return Json(ToolEnvelope::failure(
                    "INVALID_DOCUMENT",
                    "create or import a draft before setting keyframes",
                    false,
                    None,
                ));
            }
        };
        if current.revision != args.expected_revision {
            return Json(ToolEnvelope::failure(
                "STALE_REVISION",
                "stale expected_revision; call animation_get_draft before retrying",
                false,
                None,
            ));
        }
        let mut candidate = current.clone();
        let replacement = AnimationChannel {
            bone_id: args.bone_id.clone(),
            property: args.property,
            keyframes: args.keyframes.clone(),
        };
        if let Some(channel) = candidate
            .channels
            .iter_mut()
            .find(|channel| channel.bone_id == args.bone_id && channel.property == args.property)
        {
            channel.keyframes = args.keyframes.clone();
        } else {
            candidate.channels.push(replacement.clone());
        }
        let Some(next_revision) = args.expected_revision.checked_add(1) else {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "draft revision overflow",
                false,
                None,
            ));
        };
        candidate.revision = next_revision;
        if let Err(errors) = candidate.validate(&catalog.fingerprint, &catalog.bones) {
            return Json(ToolEnvelope::failure(
                "INVALID_DOCUMENT",
                &errors.join("; "),
                false,
                None,
            ));
        }
        if serde_json::to_vec(&candidate).map_or(true, |bytes| bytes.len() > MAX_DOCUMENT_BYTES) {
            return Json(ToolEnvelope::failure(
                "PAYLOAD_TOO_LARGE",
                "AnimationDocument exceeds the 256 KiB document ceiling",
                false,
                None,
            ));
        }
        let response = self
            .authoring_call(
                AuthoringOperation::DraftSetKeyframes,
                serde_json::to_value(&args).unwrap_or_default(),
            )
            .await;
        if response.0.ok {
            let current = self.drafts.get(&self.authoring_session_id);
            if current.is_ok_and(|document| document.revision == args.expected_revision)
                && self
                    .drafts
                    .set_bone_keyframes(
                        &self.authoring_session_id,
                        args.expected_revision,
                        replacement,
                        LiveRigCatalog {
                            fingerprint: &catalog.fingerprint,
                            bones: &catalog.bones,
                        },
                    )
                    .is_err()
            {
                return Json(ToolEnvelope::failure(
                    "INTERNAL",
                    "frontend accepted keyframes but Rust draft revision could not commit",
                    false,
                    None,
                ));
            }
        }
        response
    }

    #[tool(
        name = "animation_validate_draft",
        description = "Validate the current draft against the live rig and AnimationDocument v1 rules."
    )]
    pub async fn animation_validate_draft(
        &self,
        Parameters(args): Parameters<ValidateDraftArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        if let Err(error) = self.document_for_validation(args.document.clone()) {
            return *error;
        }
        self.authoring_call(
            AuthoringOperation::DraftValidate,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "animation_preview_draft",
        description = "Start or stop the native viewport preview for the current draft."
    )]
    pub async fn animation_preview_draft(
        &self,
        Parameters(args): Parameters<PreviewDraftArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let operation = match args.action {
            PreviewAction::Start => AuthoringOperation::DraftPreviewStart,
            PreviewAction::Stop => AuthoringOperation::DraftPreviewStop,
        };
        let mut payload = serde_json::to_value(&args).unwrap_or_default();
        if matches!(args.action, PreviewAction::Start) {
            if let Err(error) = self.document_for_validation(args.document.clone()) {
                return *error;
            }
            let Ok(current) = self.drafts.get(&self.authoring_session_id) else {
                return Json(ToolEnvelope::failure(
                    "INVALID_DOCUMENT",
                    "read or create a live draft before previewing",
                    false,
                    None,
                ));
            };
            payload["expected_revision"] = json!(current.revision);
        }
        self.authoring_call(operation, payload).await
    }

    #[tool(
        name = "animation_commit_draft",
        description = "Commit a draft through the trusted native MCP path with authorization bound to the exact request and document digest."
    )]
    pub async fn animation_commit_draft(
        &self,
        Parameters(args): Parameters<CommitDraftArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let (_, document) = match self.document_for_validation(args.document.clone()) {
            Ok(value) => value,
            Err(error) => return *error,
        };
        let current = match self.drafts.get(&self.authoring_session_id) {
            Ok(document) => document,
            Err(_) => {
                return Json(ToolEnvelope::failure(
                    "INVALID_DOCUMENT",
                    "create or import a draft before committing",
                    false,
                    None,
                ));
            }
        };
        if document.revision != current.revision {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "commit document revision does not match the Rust draft revision",
                false,
                None,
            ));
        }
        if current.revision.checked_add(1).is_none() {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "draft revision overflow",
                false,
                None,
            ));
        }
        let mut payload = serde_json::to_value(args).unwrap_or_default();
        payload["expected_revision"] = json!(current.revision);
        let response = self
            .authoring_call(AuthoringOperation::DraftCommit, payload)
            .await;
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_cancel_draft",
        description = "Cancel and discard the current native animation draft."
    )]
    pub async fn animation_cancel_draft(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let response = self
            .authoring_call(AuthoringOperation::DraftCancel, serde_json::json!({}))
            .await;
        if response.0.ok {
            let _ = self.drafts.remove(&self.authoring_session_id);
        }
        response
    }

    #[tool(
        name = "animation_pose_guide",
        description = "Return machine-readable pose conventions for the live rig: anatomical axis meanings, rig forward/left axes, camera aliases (face=front, side=right), and the mandatory observe-inspect-adjust-commit workflow. Call this before authoring so you never guess axis signs."
    )]
    pub async fn animation_pose_guide(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let response = self
            .authoring_call(AuthoringOperation::RigCatalogGet, serde_json::json!({}))
            .await
            .0;
        if !response.ok {
            return Json(response);
        }
        let catalog: LiveRigCatalogData = match response
            .data
            .and_then(|value| serde_json::from_value(value).ok())
        {
            Some(value) => value,
            None => {
                return Json(ToolEnvelope::failure(
                    "INTERNAL",
                    "live rig catalog is unavailable",
                    false,
                    None,
                ))
            }
        };
        let is_human = catalog.rig.identifier == "human";
        let guide = serde_json::json!({
            "rig": catalog.rig,
            "orientation": {
                "forward_axis": "+Z",
                "left_axis": "+X",
                "note": "Bundled bind rigs face +Z; actual cameras follow root-relative anatomy. Front looks at the face, back at the back, right and left at the character's respective sides. Imported noncanonical rigs use their anatomical frame.",
                "view_aliases": { "face": "front", "side": "right" }
            },
            "conventions_scope": "Human skeletal template only; do not apply human limb sign conventions to other rigs",
            "conventions": if is_human { serde_json::json!([
                { "bone": "upperarm_l", "axis": "z", "positive": "raise left arm", "negative": "lower left arm toward side" },
                { "bone": "upperarm_r", "axis": "z", "positive": "lower right arm toward side", "negative": "raise right arm" },
                { "bone": "lowerarm_l", "axis": "z", "negative": "flex elbow forward/up", "positive": "fold forearm behind head when upper arm is raised" },
                { "bone": "hand_l", "axis": "y", "negative": "turn palm toward rig front/viewer", "positive": "turn palm away" }
            ]) } else { serde_json::json!([]) },
            "composition": "values are local deltas composed as rest_quaternion * axis_delta (XYZW, slerp); never absolute identity rotations",
            "workflow": [
                "application_set_page(new-animation)",
                "skeleton_get_catalog",
                "animation_pose_guide / animation_pose_presets",
                "animation_create_draft + animation_set_bone_keyframes",
                "animation_observe_pose on views front and right; inspect real pixels and projected joints",
                "adjust keyframes from the images, recapture, then preview and commit",
                "animations_list to verify; use a distinct clip name when correcting an existing clip"
            ]
        });
        Json(ToolEnvelope {
            ok: true,
            data: Some(guide),
            error: None,
            meta: None,
        })
    }

    #[tool(
        name = "animation_pose_presets",
        description = "Return validated, image-proved channel recipes (wave, hands_up) as ready-to-submit quaternion keyframes composed against the live rig's rest transforms. Fetch, inspect with animation_observe_pose, then adjust rather than inventing axis values."
    )]
    pub async fn animation_pose_presets(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let response = self
            .authoring_call(AuthoringOperation::RigCatalogGet, serde_json::json!({}))
            .await
            .0;
        if !response.ok {
            return Json(response);
        }
        let catalog: LiveRigCatalogData = match response
            .data
            .and_then(|value| serde_json::from_value(value).ok())
        {
            Some(value) => value,
            None => {
                return Json(ToolEnvelope::failure(
                    "INTERNAL",
                    "live rig catalog is unavailable",
                    false,
                    None,
                ))
            }
        };
        let times = [0.0_f64, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
        let wave: Vec<(&str, &str, Vec<f64>)> = vec![
            ("upperarm_l", "z", vec![5.0; 9]),
            (
                "lowerarm_l",
                "z",
                (0..9)
                    .map(|i| if i % 2 == 0 { 50.0 } else { 70.0 })
                    .collect(),
            ),
            ("upperarm_r", "z", vec![82.0; 9]),
            ("lowerarm_r", "z", vec![8.0; 9]),
            ("hand_l", "y", vec![-60.0; 9]),
        ];
        let hands_up: Vec<(&str, &str, Vec<f64>)> = vec![
            ("upperarm_l", "z", vec![95.0; 9]),
            ("lowerarm_l", "z", vec![60.0; 9]),
            ("upperarm_r", "z", vec![95.0; 9]),
            ("lowerarm_r", "z", vec![60.0; 9]),
            ("hand_l", "y", vec![-60.0; 9]),
        ];
        let build = |recipe: Vec<(&str, &str, Vec<f64>)>| -> serde_json::Value {
            let channels: Vec<serde_json::Value> =
                recipe
                    .into_iter()
                    .filter_map(|(name, axis, degrees)| {
                        let bone = catalog
                            .bones
                            .iter()
                            .find(|bone| bone.display_name == name)?;
                        let keyframes: Vec<serde_json::Value> = times
                        .iter()
                        .zip(degrees.iter())
                        .map(|(time, degree)| serde_json::json!({
                            "time_seconds": time,
                            "values": agent_pose_delta(bone.local_quaternion, axis, *degree),
                            "interpolation": "slerp"
                        }))
                        .collect();
                        Some(serde_json::json!({
                            "bone_id": bone.id,
                            "property": "quaternion",
                            "keyframes": keyframes
                        }))
                    })
                    .collect();
            serde_json::json!({ "duration_seconds": 2.0, "channels": channels })
        };
        let presets = serde_json::json!({
            "rig": catalog.rig,
            "presets": {
                "wave": build(wave),
                "hands_up": build(hands_up)
            },
            "note": "These were validated from real MCP images on the Human rig. Always recapture and inspect before committing."
        });
        Json(ToolEnvelope {
            ok: true,
            data: Some(presets),
            error: None,
            meta: None,
        })
    }

    #[tool(
        name = "animation_library_catalog",
        description = "List exact animation IDs and actual load state on the active rig's library playback surface, paginated (limit 1–100)."
    )]
    pub async fn animation_library_catalog(
        &self,
        Parameters(args): Parameters<LibraryCatalogArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let limit = args.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "limit must be 1–100",
                false,
                None,
            ));
        }
        self.authoring_call(AuthoringOperation::LibraryCatalog, json!({"offset":args.offset,"limit":limit,"expected_catalog_revision":args.expected_catalog_revision})).await
    }
    #[tool(
        name = "animation_library_status",
        description = "Read the real selected library entry and current mixer playback/time on the active rig."
    )]
    pub async fn animation_library_status(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::LibraryStatus, json!({}))
            .await
    }
    #[tool(
        name = "animation_library_playback",
        description = "Select by exact catalog ID, or play, pause, seek or clear the current animation. All actions use the real GUI mixer. Seek accepts a time in seconds. Pass expected_catalog_revision from the latest catalog or status; unfinished drafts are protected."
    )]
    pub async fn animation_library_playback(
        &self,
        Parameters(args): Parameters<LibraryPlaybackArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let valid_time = if args.action == LibraryPlaybackAction::Seek {
            args.time_seconds
                .is_some_and(|time| time.is_finite() && time >= 0.0)
        } else {
            args.time_seconds.is_none()
        };
        if !valid_time
            || args.animation_id.is_empty()
            || args.animation_id.len() > 512
            || args.expected_catalog_revision.is_empty()
            || args.expected_catalog_revision.len() > 100
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact animation id and valid seek time required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::LibraryPlayback,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "application_select_rig",
        description = "Select a bundled rig on Explore or New Animation, using its current exact live fingerprint. Waits for real model load; unfinished drafts are protected. Re-read skeleton_get_catalog before editing the new rig."
    )]
    pub async fn application_select_rig(
        &self,
        Parameters(args): Parameters<SelectRigArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if matches!(args.rig, RigKey::None | RigKey::Error)
            || args.expected_rig_fingerprint.len() != 64
            || !args
                .expected_rig_fingerprint
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "supported rig and exact fingerprint required",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "cancel or export the active draft before switching rigs",
                false,
                None,
            ));
        }
        let response = self.authoring_call(AuthoringOperation::ApplicationSelectRig, json!({"rig":args.rig.as_str(),"expected_rig_fingerprint":args.expected_rig_fingerprint})).await;
        if response.0.ok {
            if let Ok(mut catalog) = self.live_catalog.lock() {
                *catalog = None;
            }
        }
        response
    }

    #[tool(
        name = "animation_export_glb",
        description = "Export one to eight exact animation library clips to a verified GLB in the managed local Mesh2Motion exports directory. Requires current catalog revision and rig fingerprint, full or skeleton contents, default or Human-only Mixamo naming, and per-clip none/mirrored/both mode. Optional safe filename stem; never overwrites existing files. Returns actual path, SHA-256, byte length and animation count."
    )]
    pub async fn animation_export_glb(
        &self,
        Parameters(args): Parameters<GlbExportArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.export_inner(args, false, None).await
    }

    #[tool(
        name = "retarget_export_glb",
        description = "Retarget one to eight exact source clip IDs onto the current actual target and export verified local GLB via the shared GUI snapshot encoder. Use Retarget listing state token for expected_catalog_revision and actual target_fingerprint for expected_rig_fingerprint. Use default naming to preserve arbitrary target rig; Mixamo only for identical canonical Human target."
    )]
    pub async fn retarget_export_glb(
        &self,
        Parameters(args): Parameters<GlbExportArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.export_inner(args, true, None).await
    }

    #[tool(
        name = "retarget_export_fbx",
        description = "Export one to eight selected retargeted clips and full skinned model to verified local FBX. Requires exact Retarget listing token and target fingerprint, explicit unity/unreal preset for ordinary diffuse targets or source-skin for qualified layered, direct source-material or nonordinary source with original bone naming. Uses the actual native Rust exporter and refuses unsupported data without fallback. Safe filename stem, no overwrite."
    )]
    pub async fn retarget_export_fbx(
        &self,
        Parameters(args): Parameters<FbxExportArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !matches!(args.preset.as_str(), "unity" | "unreal" | "source-skin")
            || (args.preset == "source-skin" && args.bone_naming != "default")
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "Explicit supported FBX preset and compatible bone naming required",
                false,
                None,
            ));
        }
        let preset = args.preset;
        self.export_inner(
            GlbExportArgs {
                selections: args.selections,
                expected_catalog_revision: args.expected_catalog_revision,
                expected_rig_fingerprint: args.expected_rig_fingerprint,
                contents: "full".into(),
                bone_naming: args.bone_naming,
                file_name: args.file_name,
            },
            true,
            Some(preset),
        )
        .await
    }

    async fn export_inner(
        &self,
        args: GlbExportArgs,
        retarget: bool,
        fbx_preset: Option<String>,
    ) -> Json<ToolEnvelope<Value>> {
        use crate::managed_export::{
            valid_stem, write_verified, write_verified_fbx, MAX_EXPORT_BYTES, MAX_EXPORT_CHUNK,
        };
        let fail =
            |message: &str| Json(ToolEnvelope::failure("EXPORT_FAILED", message, false, None));
        let stem = args.file_name.as_deref().unwrap_or("mesh2motion-export");
        let ids: Vec<_> = args
            .selections
            .iter()
            .map(|selection| selection.animation_id.clone())
            .collect();
        if ids.is_empty()
            || ids.len() > 8
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
            || args.selections.iter().any(|selection| {
                selection.animation_id.is_empty()
                    || selection.animation_id.len() > 512
                    || !matches!(
                        selection.mirror_export_mode.as_str(),
                        "none" | "mirrored" | "both"
                    )
            })
            || args.expected_catalog_revision.is_empty()
            || args.expected_catalog_revision.len() > 100
            || !matches!(args.contents.as_str(), "full" | "skeleton")
            || !matches!(args.bone_naming.as_str(), "default" | "mixamo")
            || !valid_stem(stem)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid export selections, options or filename stem",
                false,
                None,
            ));
        }
        if retarget {
            if !valid_state_token(&args.expected_rig_fingerprint)
                || !valid_state_token(&args.expected_catalog_revision)
            {
                return Json(ToolEnvelope::failure(
                    "BAD_REQUEST",
                    "exact Retarget listing token and target fingerprint required",
                    false,
                    None,
                ));
            }
        } else {
            let catalog = match self.cached_live_catalog() {
                Ok(catalog) => catalog,
                Err(error) => return *error,
            };
            if catalog.fingerprint != args.expected_rig_fingerprint {
                return Json(ToolEnvelope::failure(
                    "RIG_MISMATCH",
                    "read the live skeleton catalog before exporting",
                    false,
                    None,
                ));
            }
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "release the current draft or committed history before exporting",
                false,
                None,
            ));
        }
        let expected_count = args
            .selections
            .iter()
            .map(|selection| {
                if selection.mirror_export_mode == "both" {
                    2
                } else {
                    1
                }
            })
            .sum();
        let mut payload = json!({
            "selections": args.selections, "expected_catalog_revision": args.expected_catalog_revision,
            "expected_rig_fingerprint": args.expected_rig_fingerprint, "contents": args.contents,
            "bone_naming": args.bone_naming, "retarget": retarget
        });
        if let Some(preset) = &fbx_preset {
            payload["fbx_preset"] = json!(preset);
        }
        let response = self
            .authoring_call(AuthoringOperation::ExportPrepare, payload)
            .await;
        if !response.0.ok {
            return response;
        }
        let Some(data) = response.0.data else {
            return fail("missing prepared export");
        };
        let artifact_id = data["artifact_id"]
            .as_str()
            .filter(|id| id.len() <= 100)
            .map(str::to_owned);
        let prepared = serde_json::from_value::<PreparedGlb>(data);
        let transfer: Result<(PreparedGlb, Vec<u8>), String> = async {
            let item = prepared.map_err(|error| error.to_string())?;
            if item.artifact_id.is_empty() || item.artifact_id.len() > 100
                || !(20..=MAX_EXPORT_BYTES).contains(&item.byte_len)
                || !(1..=MAX_EXPORT_CHUNK).contains(&item.max_chunk_bytes)
                || item.sha256.len() != 64 || !item.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || item.format != if fbx_preset.is_some() { "fbx" } else { "glb" } || item.fbx_preset != fbx_preset || item.contents != args.contents || item.bone_naming != args.bone_naming
                || item.animation_ids != ids
            { return Err("prepared artifact metadata does not match the request".into()); }
            let mut bytes = Vec::with_capacity(item.byte_len);
            let started = std::time::Instant::now();
            while bytes.len() < item.byte_len {
                if started.elapsed() > std::time::Duration::from_secs(60) { return Err("export transfer expired".into()); }
                let offset = bytes.len();
                let result = self.authoring_call(AuthoringOperation::ExportChunk, json!({
                    "artifact_id": item.artifact_id, "offset": offset, "max_bytes": item.max_chunk_bytes
                })).await;
                if !result.0.ok { return Err("native export chunk unavailable".into()); }
                let chunk: GlbChunk = serde_json::from_value(result.0.data.ok_or("missing chunk")?).map_err(|error| error.to_string())?;
                let count = item.max_chunk_bytes.min(item.byte_len - offset);
                let end = offset + count;
                if chunk.artifact_id != item.artifact_id || chunk.offset != offset || chunk.total_bytes != item.byte_len
                    || chunk.next_offset != (end < item.byte_len).then_some(end)
                    || chunk.bytes_base64.len() != count.div_ceil(3) * 4
                { return Err("invalid export chunk metadata".into()); }
                let decoded = decode_base64(&chunk.bytes_base64).filter(|bytes| bytes.len() == count).ok_or("invalid export chunk data")?;
                bytes.extend(decoded);
            }
            Ok((item, bytes))
        }.await;
        if let Some(id) = artifact_id {
            let release = self
                .authoring_call(AuthoringOperation::ExportRelease, json!({"artifact_id":id}))
                .await;
            if !release.0.ok
                || release
                    .0
                    .data
                    .as_ref()
                    .and_then(|value| value["released"].as_bool())
                    != Some(true)
            {
                return fail("export artifact release failed; no file was written");
            }
        }
        let (item, bytes) = match transfer {
            Ok(value) => value,
            Err(error) => return fail(&error),
        };
        let stem = stem.to_owned();
        let full = args.contents == "full";
        let native_fbx = fbx_preset.is_some();
        let result = tokio::task::spawn_blocking(move || {
            if native_fbx {
                write_verified_fbx(&stem, &bytes, &item.sha256, expected_count)
            } else {
                write_verified(&stem, &bytes, &item.sha256, expected_count, full)
            }
        })
        .await;
        match result {
            Ok(Ok(receipt)) => {
                let mut data = json!({"path": receipt.path, "sha256": receipt.sha256,
                    "byte_len": receipt.byte_len, "animation_count":receipt.animation_count,
                    "contents":args.contents, "bone_naming":args.bone_naming, "animation_ids":ids});
                if let Some(preset) = fbx_preset {
                    data["format"] = json!("fbx");
                    data["fbx_preset"] = json!(preset);
                }
                Json(ToolEnvelope {
                    ok: true,
                    data: Some(data),
                    error: None,
                    meta: None,
                })
            }
            Ok(Err(error)) => fail(&error),
            Err(error) => fail(&error.to_string()),
        }
    }

    #[tool(
        name = "animation_saved_clip_catalog",
        description = "List exact persistent authored clip IDs, revision, digest, rig, duration, provenance and current-rig compatibility. Includes saved clips across rigs, without modifying them."
    )]
    pub async fn animation_saved_clip_catalog(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::SavedCatalog, json!({}))
            .await
    }

    #[tool(
        name = "animation_saved_clip_get",
        description = "Read the exact persisted AnimationDocument for a stored_id and expected_digest from animation_saved_clip_catalog. Does not open or modify a draft."
    )]
    pub async fn animation_saved_clip_get(
        &self,
        Parameters(args): Parameters<SavedClipArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_saved_clip_binding(&args.stored_id, &args.expected_digest) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact saved clip ID and digest required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::SavedGet,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "animation_open_saved_clip",
        description = "Open the exact persisted clip as an editable draft on its matching live rig. Supply saved ID, digest and live fingerprint. Optional new_name creates a distinct copy; the original is unchanged until an explicit commit. Rejects unfinished drafts and mismatched rigs."
    )]
    pub async fn animation_open_saved_clip(
        &self,
        Parameters(args): Parameters<OpenSavedClipArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_saved_clip_binding(&args.stored_id, &args.expected_digest)
            || args.expected_rig_fingerprint.len() != 64
            || !args
                .expected_rig_fingerprint
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
            || args
                .new_name
                .as_ref()
                .is_some_and(|name| name.trim().is_empty() || name.len() > 256)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact stored ID, digest, rig fingerprint and valid optional name required",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "cancel the current draft or release committed history before opening a saved clip",
                false,
                None,
            ));
        }
        let catalog = match self.cached_live_catalog() {
            Ok(catalog) => catalog,
            Err(error) => return *error,
        };
        if catalog.fingerprint != args.expected_rig_fingerprint {
            return Json(ToolEnvelope::failure(
                "RIG_MISMATCH",
                "read the live skeleton catalog before opening a saved clip",
                false,
                None,
            ));
        }
        let mut response = self
            .authoring_call(
                AuthoringOperation::SavedOpen,
                serde_json::to_value(args).unwrap_or_default(),
            )
            .await;
        if response.0.ok {
            if let Some(data) = response.0.data.as_mut().and_then(Value::as_object_mut) {
                data.insert("draft_id".into(), json!(self.authoring_session_id));
            }
        }
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_delete_saved_clip",
        description = "Request deletion of one exact persistent authored clip identified by stored_id and expected_digest. Always requires a visible native owner approval, even with commit/undo auto-approval enabled. Bundled clips and unfinished drafts are protected. A denied/expired request leaves the clip untouched."
    )]
    pub async fn animation_delete_saved_clip(
        &self,
        Parameters(args): Parameters<SavedClipArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_saved_clip_binding(&args.stored_id, &args.expected_digest) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact saved clip ID and digest required",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "release the current draft or committed history before deletion",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::SavedDelete,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "application_variation_catalog",
        description = "Read the active Explore rig's exact bundled model variation IDs, actual selection, license/attribution and live rig fingerprint. Null selected_variation denotes the original reference model."
    )]
    pub async fn application_variation_catalog(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::ApplicationVariationCatalog, json!({}))
            .await
    }

    #[tool(
        name = "application_select_variation",
        description = "Select an exact bundled model variation from application_variation_catalog on Explore. Wait for the actual model swap, protect unfinished drafts and re-read the rig catalog after selection."
    )]
    pub async fn application_select_variation(
        &self,
        Parameters(args): Parameters<SelectVariationArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if args.variation_id.is_empty()
            || args.variation_id.len() > 128
            || !args
                .variation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || args.expected_rig_fingerprint.len() != 64
            || !args
                .expected_rig_fingerprint
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact bundled variation ID and rig fingerprint required",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "cancel or export the active draft before switching models",
                false,
                None,
            ));
        }
        let response = self.authoring_call(AuthoringOperation::ApplicationSelectVariation, json!({
            "variation_id": args.variation_id, "expected_rig_fingerprint": args.expected_rig_fingerprint
        })).await;
        if response.0.ok {
            if let Ok(mut catalog) = self.live_catalog.lock() {
                *catalog = None;
            }
        }
        response
    }

    #[tool(
        name = "remix_get_state",
        description = "Read the actual Remix page, upper/lower slot selections, bounded paged library, composed animation ID and state token, rig fingerprint and real resulting clip metadata. Use the composed ID and state token as animation_export_glb selection and catalog revision."
    )]
    pub async fn remix_get_state(
        &self,
        Parameters(args): Parameters<RemixStateArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let offset = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(24);
        if offset > 10000 || !(1..=100).contains(&limit) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid Remix catalog page",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RemixState,
            json!({"offset":offset,"limit":limit}),
        )
        .await
    }

    #[tool(
        name = "remix_set_slots",
        description = "Atomically assign exact upper and lower clip IDs from the actual Remix catalog, wait for the real shared GUI composition, and return the new composed clip. Requires current state token."
    )]
    pub async fn remix_set_slots(
        &self,
        Parameters(args): Parameters<RemixSlotsArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || args.upper_id.is_empty()
            || args.upper_id.len() > 512
            || args.lower_id.is_empty()
            || args.lower_id.len() > 512
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact Remix slot IDs and state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RemixSetSlots,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "retarget_get_state",
        description = "Read actual Retarget source and skinned target bone names, exact mappings, identity, phase, and current token. Use this token with managed rigging_import_glb to import the owner-staged target GLB."
    )]
    pub async fn retarget_get_state(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::RetargetState, json!({}))
            .await
    }

    #[tool(
        name = "retarget_select_source",
        description = "Select the actual bundled source skeleton from retarget_get_state before importing a target. Stage and verify the source, preserving existing work; requires current state token."
    )]
    pub async fn retarget_select_source(
        &self,
        Parameters(args): Parameters<RetargetSourceArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || matches!(args.source_type, RigKey::None | RigKey::Error)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact Retarget state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetSelectSource,
            json!({"source_type":args.source_type.as_str(),"expected_state_token":args.expected_state_token}),
        )
        .await
    }

    #[tool(
        name = "retarget_set_mapping",
        description = "Set one exact target bone to a source bone from the real Retarget mapping UI, or clear it with null source_bone. Requires current state token."
    )]
    pub async fn retarget_set_mapping(
        &self,
        Parameters(args): Parameters<RetargetMappingArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || args.target_bone.is_empty()
            || args.target_bone.len() > 256
            || args
                .source_bone
                .as_ref()
                .is_some_and(|name| name.is_empty() || name.len() > 256)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact bone names and state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetSetMapping,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "retarget_auto_map",
        description = "Run the real Retarget name auto-mapper and return geometry review suggestions. Without confirmed_pairs, explicitly replaces current mapping per GUI Auto Map. With confirmed_pairs, atomically accepts only that exact reviewed subset from retarget_get_state.chain_suggestions, preserving existing mappings. Requires current state token; repeat review to recover further chain anchors."
    )]
    pub async fn retarget_auto_map(
        &self,
        Parameters(args): Parameters<RetargetAutoMapArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || args.confirmed_pairs.as_ref().is_some_and(|pairs| {
                let targets: std::collections::BTreeSet<_> =
                    pairs.iter().map(|p| p.target_bone.as_str()).collect();
                let sources: std::collections::BTreeSet<_> =
                    pairs.iter().map(|p| p.source_bone.as_str()).collect();
                pairs.is_empty()
                    || pairs.len() > 128
                    || targets.len() != pairs.len()
                    || sources.len() != pairs.len()
                    || pairs.iter().any(|p| {
                        p.target_bone.is_empty()
                            || p.target_bone.len() > 256
                            || p.source_bone.is_empty()
                            || p.source_bone.len() > 256
                    })
            })
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact Retarget state token and distinct reviewed proposals required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetAutoMap,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "retarget_chain_coverage",
        description = "Read-only native bind-space geometry diagnostic for an explicitly selected source mesh instance and contiguous target stable bone ID path; read chain_coverage_input from retarget_get_state. Supply exact current token, support IDs and bounded options. Omit confirmed_faces for weight-only unverified evidence; only explicitly confirmed source face IDs with exact source edge connectivity can permit distal review proposals. No bone, mapping, skin or animation change is applied."
    )]
    pub async fn retarget_chain_coverage(
        &self,
        Parameters(args): Parameters<m2m_document::chain_coverage_wire::Request>,
    ) -> Json<ToolEnvelope<Value>> {
        if let Err(message)=args.validate() {
            return Json(ToolEnvelope::failure("BAD_REQUEST",message,false,None));
        }
        self.authoring_call(
            AuthoringOperation::RetargetChainCoverage,
            serde_json::to_value(args).unwrap_or_default(),
        ).await
    }

    #[tool(
        name = "retarget_motion_evidence",
        description = "Read actual authored target-local rotation excursion and speed evidence for exact stable target IDs and selected original take indices from the native Retarget mapping stage. Requires current state token. Missing channels, STEP discontinuities and their magnitudes are reported; evidence is not an anatomical limit and never changes the rig or policy."
    )]
    pub async fn retarget_motion_evidence(
        &self,
        Parameters(args): Parameters<RetargetMotionEvidenceArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let takes: std::collections::BTreeSet<_> = args.take_indices.iter().collect();
        let ids: std::collections::BTreeSet<_> = args.target_ids.iter().collect();
        if !valid_state_token(&args.expected_state_token)
            || args.target_ids.is_empty() || args.target_ids.len() > 128
            || args.take_indices.len() > 128
            || ids.len() != args.target_ids.len() || takes.len() != args.take_indices.len()
            || args.target_ids.iter().any(|id| id.is_empty() || id.len() > 512)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST", "Exact state token and distinct bounded take indices and target IDs required", false, None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetMotionEvidence,
            serde_json::to_value(args).unwrap_or_default(),
        ).await
    }

    #[tool(
        name = "retarget_set_motion_limits",
        description = "Replace the native Retarget mapping-stage motion limit plan with the exact explicitly reviewed stable target IDs. Optional local excursion cap is radians (0 to pi); optional speed cap is rad/s (nonnegative). At least one cap per selected joint; zero explicitly locks that measure. Empty selections clears all. Requires current state token. Original takes and unselected tracks stay unchanged; future preview and export share the limited bake."
    )]
    pub async fn retarget_set_motion_limits(
        &self,
        Parameters(args): Parameters<RetargetMotionLimitsArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let ids: std::collections::BTreeSet<_> = args.selections.iter().map(|r| r.bone_id.as_str()).collect();
        if !valid_state_token(&args.expected_state_token)
            || args.selections.len() > 4096 || ids.len() != args.selections.len()
            || args.selections.iter().any(|r| {
                r.bone_id.is_empty() || r.bone_id.len() > 512
                    || (r.max_excursion_rad.is_none() && r.max_speed_rad_per_second.is_none())
                    || r.max_excursion_rad.is_some_and(|x| !x.is_finite() || !(0. ..=std::f64::consts::PI).contains(&x))
                    || r.max_speed_rad_per_second.is_some_and(|x| !x.is_finite() || x < 0.)
            })
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST", "Exact state token and distinct target IDs with explicit finite caps required", false, None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetSetMotionLimits,
            serde_json::to_value(args).unwrap_or_default(),
        ).await
    }

    #[tool(
        name = "retarget_set_adaptive_chains",
        description = "Explicitly replace native mapping-stage adaptive functional-chain policy using exact current reviewed ordered stable source and target IDs, explicit scope and independently confirmed anatomical axes/parity. Selected-chains-only rests all nonselected locals; selected-chain override preserves qualified legacy nonselected locals without claiming whole-body correctness. Empty selections and no frame explicitly clears. Requires current state token. Never accepts geometry suggestions or assumes parity."
    )]
    pub async fn retarget_set_adaptive_chains(
        &self,
        Parameters(args): Parameters<m2m_document::adaptive_chain_wire::Request>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) || !args.valid() {
            return Json(ToolEnvelope::failure("BAD_REQUEST","Exact state token, distinct reviewed stable paths, scope and independently confirmed frame required (explicit empty clear allowed)",false,None));
        }
        self.authoring_call(AuthoringOperation::RetargetSetAdaptiveChains, serde_json::to_value(args).unwrap_or_default()).await
    }

    #[tool(
        name = "retarget_seam_review",
        description = "Read actual source mesh topology and split-seam skin weight evidence in native Retarget mapping stage. Requires exact current state token. Omit scope to discover accepted source scopes; supply exact scope to page mismatch groups; supply exact sorted group members to page source authority rows and weights. Optional evaluate requests an ephemeral private candidate on explicit reviewed groups and 1–8 exact source clip IDs. Actual native before/after gap and strain are compared on authored takes and requested bakes. The evaluate call submits a private job and returns promptly with job_id and original state_token. Poll or cancel via the job object with job_id and action poll or cancel using that exact state token and the same session; results remain bounded and ephemeral. Results are advisory only, no repair is applied, no file is handed out and the candidate is discarded."
    )]
    pub async fn retarget_seam_review(
        &self,
        Parameters(args): Parameters<m2m_document::seam_review_wire::Request>,
    ) -> Json<ToolEnvelope<Value>> {
        if let Err(message)=args.validate() {
            return Json(ToolEnvelope::failure("BAD_REQUEST",message,false,None));
        }
        self.authoring_call(
            AuthoringOperation::RetargetSeamReview,
            serde_json::to_value(args).unwrap_or_default(),
        ).await
    }

    #[tool(
        name = "retarget_continue",
        description = "Continue the real Retarget mapping stage into the animation listing, requiring both real skeletons and mappings or identical rigs. Requires current state token."
    )]
    pub async fn retarget_continue(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact Retarget state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetContinue,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "retarget_listing_state",
        description = "Read actual Retarget animation listing with paged exact source animation IDs, current playback, arm extension, target fingerprint and state token."
    )]
    pub async fn retarget_listing_state(
        &self,
        Parameters(args): Parameters<RetargetListingArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let offset = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(24);
        if offset > 10_000 || !(1..=100).contains(&limit) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid Retarget catalog page",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetListingState,
            json!({"offset":offset,"limit":limit}),
        )
        .await
    }

    #[tool(
        name = "retarget_playback",
        description = "Select, play, pause, seek or clear actual Retarget playback. In the native target mapping stage use select_original with the exact original take name in animation_id, then play, pause, seek or clear. In the listing use select with exact listed source animation ID. Seek takes time_seconds within real duration. Requires current Retarget state token."
    )]
    pub async fn retarget_playback(
        &self,
        Parameters(args): Parameters<RetargetPlaybackArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || !matches!(
                args.action.as_str(),
                "select" | "select_original" | "play" | "pause" | "seek" | "clear"
            )
            || args
                .animation_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 512)
            || (matches!(args.action.as_str(), "select" | "select_original")
                && args.animation_id.is_none())
            || (args.action == "seek"
                && !args.time_seconds.is_some_and(|t| t.is_finite() && t >= 0.0))
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid Retarget playback request",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetPlayback,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "retarget_set_arm_extension",
        description = "Set the actual Human retarget arm-extension UI from -120 to 20 percent, rebuild real displayed and exported clips. Requires current listing state token."
    )]
    pub async fn retarget_set_arm_extension(
        &self,
        Parameters(args): Parameters<RetargetArmArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || !args.value.is_finite()
            || !(-120.0..=20.0).contains(&args.value)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "arm extension outside real UI range",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetArmExtension,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "retarget_back_to_mapping",
        description = "Return the real Retarget listing to bone mapping without losing target or mappings. Requires current listing state token."
    )]
    pub async fn retarget_back_to_mapping(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact Retarget state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RetargetBack,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "remix_playback",
        description = "Play, pause or seek the actual composed Remix clip, using exact composed ID and state token from remix_get_state. Seek takes time_seconds within real duration."
    )]
    pub async fn remix_playback(
        &self,
        Parameters(args): Parameters<RemixPlaybackArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || args.composed_id.is_empty()
            || args.composed_id.len() > 128
            || !matches!(args.action.as_str(), "play" | "pause" | "seek")
            || (args.action == "seek"
                && !args.time_seconds.is_some_and(|t| t.is_finite() && t >= 0.0))
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid Remix playback",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RemixPlayback,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "viewport_get_state",
        description = "Read the actual visible application camera position, orbit target and zoom limits, wireframe, skeleton helper, grid, light and turntable settings. Works before a live rig exists; unavailable controls are null."
    )]
    pub async fn viewport_get_state(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::ViewportState, json!({}))
            .await
    }

    #[tool(
        name = "viewport_set",
        description = "Change the actual visible viewport using current state token. Optional camera position AND target, wireframe, skeleton helper, grid, light multiplier 0.1–2 and turntable speed 0–8. Stops neither an active pointer stroke nor a draft; refuse active manipulation or camera change during turntable unless explicitly set turntable speed 0. No model or animation edits."
    )]
    pub async fn viewport_set(
        &self,
        Parameters(args): Parameters<ViewportSetArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let valid_vec =
            |vector: &[f64; 3]| vector.iter().all(|v| v.is_finite() && v.abs() <= 1000.0);
        if !valid_state_token(&args.expected_state_token)
            || args.camera_position.is_some() != args.camera_target.is_some()
            || args.camera_position.as_ref().is_some_and(|v| !valid_vec(v))
            || args.camera_target.as_ref().is_some_and(|v| !valid_vec(v))
            || args
                .light_multiplier
                .is_some_and(|v| !v.is_finite() || !(0.1..=2.0).contains(&v))
            || args
                .turntable_speed
                .is_some_and(|v| !v.is_finite() || !(0.0..=8.0).contains(&v))
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid viewport options or token",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::ViewportSet,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_get_state",
        description = "Read actual Create/Use Your Model step, current state token, model metrics, editable bone IDs and transforms, bound rig and exact bundled model/template catalogs. Works before a live skinned rig exists."
    )]
    pub async fn rigging_get_state(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::RiggingState, json!({}))
            .await
    }

    #[tool(
        name = "rigging_preview_weights",
        description = "Switch the actual idle Create/Edit Skeleton preview between textured and weight-painted using the current state token. The weight-painted preview computes the real automatic skin weighting."
    )]
    pub async fn rigging_preview_weights(
        &self,
        Parameters(args): Parameters<RiggingWeightPreviewArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || !matches!(args.preview.as_str(), "textured" | "weight-painted")
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact state token and preview required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingWeightPreview,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_mesh_vertices",
        description = "Read a bounded page of actual model vertex positions and current skin influences by geometry index; use current rigging state token. Page limit 1–256. Before binding, enable the weight-painted preview to read skin weights."
    )]
    pub async fn rigging_mesh_vertices(
        &self,
        Parameters(args): Parameters<RiggingMeshVerticesArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let offset = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(128);
        if !valid_state_token(&args.expected_state_token)
            || args.geometry_index > 256
            || offset > 2_000_000
            || !(1..=256).contains(&limit)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid vertex page or state token",
                false,
                None,
            ));
        }
        self.authoring_call(AuthoringOperation::RiggingMeshVertices, json!({"geometry_index":args.geometry_index, "offset":offset, "limit":limit, "expected_state_token":args.expected_state_token})).await
    }

    #[tool(
        name = "rigging_paint_vertices",
        description = "Apply one undoable stroke to exact vertices of the real Create/Edit Skeleton weight preview, using a paintable bone ID, 1–256 distinct vertex indices with falloff (0,1], strength (0,1], add/subtract/smooth mode and optional mirroring. Read state and actual vertices first."
    )]
    pub async fn rigging_paint_vertices(
        &self,
        Parameters(args): Parameters<RiggingPaintArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let unique: std::collections::BTreeSet<_> =
            args.vertices.iter().map(|v| v.vertex_index).collect();
        if !valid_state_token(&args.expected_state_token)
            || args.geometry_index > 256
            || args.bone_id.is_empty()
            || args.bone_id.len() > 128
            || args.vertices.is_empty()
            || args.vertices.len() > 256
            || unique.len() != args.vertices.len()
            || !args.strength.is_finite()
            || args.strength <= 0.0
            || args.strength > 1.0
            || args.vertices.iter().any(|v| {
                v.vertex_index > 2_000_000
                    || !v.falloff.is_finite()
                    || v.falloff <= 0.0
                    || v.falloff > 1.0
            })
            || !matches!(args.mode.as_str(), "add" | "subtract" | "smooth")
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid bounded paint stroke",
                false,
                None,
            ));
        }
        self.authoring_call(AuthoringOperation::RiggingPaintVertices, json!({"geometry_index":args.geometry_index, "bone_id":args.bone_id, "vertices":args.vertices, "strength":args.strength, "mode":args.mode, "mirror":args.mirror.unwrap_or(false), "expected_state_token":args.expected_state_token})).await
    }

    #[tool(
        name = "rigging_weight_undo",
        description = "Undo one committed stroke in the actual shared Create/Edit Skeleton weight history using a fresh state token."
    )]
    pub async fn rigging_weight_undo(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingWeightUndo,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_weight_redo",
        description = "Redo one committed stroke in the actual shared Create/Edit Skeleton weight history using a fresh state token."
    )]
    pub async fn rigging_weight_redo(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingWeightRedo,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_import_catalog",
        description = "List owner-staged local GLB files in the managed Mesh2Motion imports directory, with exact filename, size, SHA-256 or validation error. Offset and limit (1–4) paginate bounded local reads. Specify kind=animation for animation-only GLBs; default is model. No arbitrary path or recursive search."
    )]
    pub async fn rigging_import_catalog(
        &self,
        Parameters(args): Parameters<RiggingImportCatalogArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let offset = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(4);
        if limit == 0 || limit > 4 || offset > 256 {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid import catalog page",
                false,
                None,
            ));
        }
        match tokio::task::spawn_blocking(move || {
            crate::managed_import::catalog(offset, limit, args.kind.unwrap_or_default())
        })
        .await
        {
            Ok(Ok(catalog)) => Json(ToolEnvelope {
                ok: true,
                data: Some(json!(catalog)),
                error: None,
                meta: None,
            }),
            Ok(Err(message)) => Json(ToolEnvelope::failure(
                "IMPORT_FAILED",
                &message,
                false,
                None,
            )),
            Err(error) => Json(ToolEnvelope::failure(
                "IMPORT_FAILED",
                &error.to_string(),
                false,
                None,
            )),
        }
    }

    #[tool(
        name = "rigging_import_fbx_catalog",
        description = "List owner-staged local raw FBX files in the managed Mesh2Motion imports directory, with exact filename, size, SHA-256 or transport-header error. Offset and limit (1–4) paginate bounded local reads. Full FBX capability and self-contained resource validation occur in the native model loader, not the catalog."
    )]
    pub async fn rigging_import_fbx_catalog(
        &self,
        Parameters(args): Parameters<FbxImportCatalogArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let offset = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(4);
        if limit == 0 || limit > 4 || offset > 256 {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid import catalog page",
                false,
                None,
            ));
        }
        match tokio::task::spawn_blocking(move || {
            crate::managed_import::catalog_for(
                offset,
                limit,
                crate::managed_import::ImportKind::Model,
                crate::managed_import::ManagedImportFormat::Fbx,
            )
        })
        .await
        {
            Ok(Ok(catalog)) => Json(ToolEnvelope {
                ok: true,
                data: Some(json!(catalog)),
                error: None,
                meta: None,
            }),
            Ok(Err(message)) => Json(ToolEnvelope::failure(
                "IMPORT_FAILED",
                &message,
                false,
                None,
            )),
            Err(error) => Json(ToolEnvelope::failure(
                "IMPORT_FAILED",
                &error.to_string(),
                false,
                None,
            )),
        }
    }

    #[tool(
        name = "rigging_import_fbx",
        description = "Import an exact owner-staged FBX model through the native Rust Create or Retarget loader. Requires filename and SHA-256 from rigging_import_fbx_catalog and fresh respective empty-step state token. Single raw FBX up to 16 MiB; embedded resources only, no arbitrary paths, external companion reads, replacement or legacy fallback. Unsupported features are refused by the native loader."
    )]
    pub async fn rigging_import_fbx(
        &self,
        Parameters(args): Parameters<RiggingImportArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.managed_model_import(
            args,
            None,
            crate::managed_import::ManagedImportFormat::Fbx,
            false,
        )
        .await
    }

    #[tool(
        name = "rigging_import_glb",
        description = "Import an exact self-contained GLB from the owner-staged managed imports folder through the actual Create custom-model loader or Retarget skinned target loader. Requires filename and SHA-256 from rigging_import_catalog plus fresh rigging_get_state or retarget_get_state token on the corresponding empty model/target step. No arbitrary path, external resources or replacement of existing model; native model GLB max 64 MiB. In Create only, rerig_geometry=true explicitly removes the old rig and animations from a private copy, preserving the original file. Otherwise preserve source rig in Retarget."
    )]
    pub async fn rigging_import_glb(
        &self,
        Parameters(args): Parameters<RiggingGlbImportArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.managed_model_import(
            RiggingImportArgs {
                file_name: args.file_name,
                expected_sha256: args.expected_sha256,
                expected_state_token: args.expected_state_token,
            },
            None,
            crate::managed_import::ManagedImportFormat::Glb,
            args.rerig_geometry,
        )
        .await
    }

    #[tool(
        name = "animation_library_import_glb",
        description = "Append exact owner-staged self-contained GLB animation clips through the real Explore custom animation loader. Requires fresh animation_library_status import_state_token and rig_fingerprint, and filename plus SHA-256 from rigging_import_catalog kind=animation. Exact matching rig only, no automatic retarget or replacement."
    )]
    pub async fn animation_library_import_glb(
        &self,
        Parameters(args): Parameters<AnimationLibraryImportArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.managed_glb_import(
            RiggingImportArgs {
                file_name: args.file_name,
                expected_sha256: args.expected_sha256,
                expected_state_token: args.expected_state_token,
            },
            Some(args.expected_rig_fingerprint),
        )
        .await
    }

    #[tool(
        name = "rigging_load_reference_model",
        description = "Load one exact bundled reference model ID from rigging_get_state through Create's real GUI import. Requires fresh state token and empty Load Model step; never replaces existing work or accepts arbitrary paths."
    )]
    pub async fn rigging_load_reference_model(
        &self,
        Parameters(args): Parameters<RiggingModelArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || args.model_id.is_empty()
            || args.model_id.len() > 64
            || !args
                .model_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact bundled model ID and state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingLoadReference,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_select_template",
        description = "Choose and load an exact canonical skeleton template on Create's Load Skeleton step. Requires fresh rigging state token. Optional scale 0.10–2.00 in 0.01 increments and Human-only hand_type (all-fingers, thumb-and-index, simplified-hand, single-bone). Actual visible editable skeleton is returned; does not bind or overwrite a different model."
    )]
    pub async fn rigging_select_template(
        &self,
        Parameters(args): Parameters<RiggingTemplateArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || matches!(args.template_id, RigKey::None | RigKey::Error)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact rigging state token and template required",
                false,
                None,
            ));
        }
        self.authoring_call(AuthoringOperation::RiggingSelectTemplate, json!({
            "template_id": args.template_id.as_str(), "expected_state_token": args.expected_state_token,
                    "scale": args.scale, "hand_type": args.hand_type
        })).await
    }

    #[tool(
        name = "rigging_geometry_review",
        description = "Control the native Create geometry review using the same actual GUI worker. auto_fit_template refits only the current reference template to aligned geometry on Load Skeleton; suggest_geometry discovers reviewable joint chains on Edit Skeleton. Read returned geometry_joint_review or rigging_get_state for all discovered chains and refusals. preview_chain and accept_chain require exact current state token, exact source_generation and full ordered chain index/joint_indices; accept requires that same chain privately previewed in the actual native viewport. cancel_review requires exact state and source generation only. Every operation is explicit; never binds weights, changes original source or applies an unreviewed chain."
    )]
    pub async fn rigging_geometry_review(
        &self,
        Parameters(args): Parameters<m2m_document::rigging_geometry_wire::Request>,
    ) -> Json<ToolEnvelope<Value>> {
        if let Err(message) = args.validate() {
            return Json(ToolEnvelope::failure("BAD_REQUEST", message, false, None));
        }
        self.authoring_call(
            AuthoringOperation::RiggingGeometryReview,
            serde_json::to_value(args).unwrap_or_default(),
        ).await
    }

    #[tool(
        name = "rigging_branch_review",
        description = "Review an explicitly supplied new branch in native Create Edit Skeleton. Open returns the exact source SHA, source point/instance/primitive identity, original donor options and review token. It does NOT discover anatomy. Preview requires exactly one intent or ordered intents array: reviewed component point IDs, explicit equivalent groups, donor ID/slot, ordered absolute world-space chain and projection policy. Disjoint intents preview and accept atomically; overlapping or ambiguous membership is refused. Accept requires the exact actual viewport-previewed proposal token; undo/redo uses that token. Cancel discards only open/preview/undone state; if admitted private source bytes changed, it locks further edits/export and reports discard_required. Explicit discard_source unloads that invalid model (fresh state and review token, no file reload). Fresh state token every action; accepted branch is a private distinct custom rig, original source/template untouched. GUI independent GLB export only after acceptance."
    )]
    pub async fn rigging_branch_review(
        &self,
        Parameters(args): Parameters<m2m_document::rigging_branch_wire::Request>,
    ) -> Json<ToolEnvelope<Value>> {
        if let Err(message)=args.validate() {
            return Json(ToolEnvelope::failure("BAD_REQUEST",message,false,None));
        }
        self.authoring_call(
            AuthoringOperation::RiggingBranchReview,
            serde_json::to_value(args).unwrap_or_default(),
        ).await
    }

    #[tool(
        name = "rigging_candidate_review",
        description = "Review one explicitly selected support surface or preview one sealed geometry candidate in the current native Create Branch Review. First use existing rigging_branch_review open and read the actual branch_review candidate inventory. review_support requires fresh state, exact opened review token, source generation and source revision, plus one listed usable support_identifier; it replaces the previous sealed candidate set without accepting anatomy. preview_candidate requires those same identities and a preview selection containing the exact sealed candidate_digest, chosen donor ID and slot, and all six explicit metric projection/fade policy values. A preview uses the same native viewport branch transaction as manual preview. No raw file path, geometry or joint coordinates are accepted by this tool. No implicit donor, support, path, Apply or Accept. Use existing rigging_branch_review Accept with the current exact proposal token after reviewing the actual preview; undo/redo/cancel remain that tool's authority. Native GTK only."
    )]
    pub async fn rigging_candidate_review(
        &self,
        Parameters(args): Parameters<m2m_document::rigging_candidate_wire::Request>,
    ) -> Json<ToolEnvelope<Value>> {
        if let Err(message) = args.validate() {
            return Json(ToolEnvelope::failure("BAD_REQUEST", message, false, None));
        }
        let payload = match serde_json::to_value(args) {
            Ok(value) => value,
            Err(_) => {
                return Json(ToolEnvelope::failure("BAD_REQUEST", "Invalid exact candidate review request", false, None));
            }
        };
        // Separately validated new actions share the native GTK BranchHost
        // operation. Legacy Tauri explicitly refuses this operation. The
        // native controller discriminates these exact action strings before
        // parsing the old manual Request; no legacy/path fallback.
        self.authoring_call(AuthoringOperation::RiggingBranchReview, payload).await
    }

    #[tool(
        name = "rigging_transform_model",
        description = "Fit the loaded model before choosing a skeleton: translate to an absolute position, rotate_x/y/z by the GUI's 90-degree increment, align_floor or reset. Requires fresh rigging state token and returns actual geometry bounds/position."
    )]
    pub async fn rigging_transform_model(
        &self,
        Parameters(args): Parameters<RiggingTransformArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || !matches!(
                args.action.as_str(),
                "translate" | "rotate_x" | "rotate_y" | "rotate_z" | "align_floor" | "reset"
            )
            || (args.action == "translate") != args.position.is_some()
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid model fitting action or state token",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingTransformModel,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_edit_bone",
        description = "Change one exact editable bone's local translation (3 values) or normalized rotation quaternion (4 values) in the Create fit step. Requires current state token. Respects current GUI mirror and independent-child movement, saves shared undo state, returns actual resulting pose."
    )]
    pub async fn rigging_edit_bone(
        &self,
        Parameters(args): Parameters<RiggingBoneArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || args.bone_id.is_empty()
            || args.bone_id.len() > 128
            || !matches!(
                (args.mode.as_str(), args.values.len()),
                ("translate", 3) | ("rotate", 4)
            )
            || args
                .values
                .iter()
                .any(|value| !value.is_finite() || value.abs() > 1000.0)
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid editable bone transform or state token",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingEditBone,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_undo",
        description = "Undo the latest actual skeleton-fitting edit in the shared Create GUI history. Requires current state token."
    )]
    pub async fn rigging_undo(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact rigging state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingUndo,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_redo",
        description = "Redo the latest undone actual skeleton-fitting edit in the shared Create GUI history. Requires current state token."
    )]
    pub async fn rigging_redo(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact rigging state token required",
                false,
                None,
            ));
        }
        self.authoring_call(
            AuthoringOperation::RiggingRedo,
            serde_json::to_value(args).unwrap_or_default(),
        )
        .await
    }

    #[tool(
        name = "rigging_weight_test_mode",
        description = "In the actual post-bind Weight Painting step, switch to Paint or Test and select an exact test animation ID from rigging_get_state. Wait for actual test playback and protect concurrent edits."
    )]
    pub async fn rigging_weight_test_mode(
        &self,
        Parameters(args): Parameters<RiggingWeightTestArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token)
            || !matches!(args.mode.as_str(), "paint" | "test")
            || args
                .animation_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 256 || args.mode == "paint")
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "invalid weight test mode or animation",
                false,
                None,
            ));
        }
        self.authoring_call(AuthoringOperation::RiggingWeightTestMode, json!({"expected_state_token":args.expected_state_token,"mode":args.mode,"animation_id":args.animation_id})).await
    }

    #[tool(
        name = "rigging_finish_weight_painting",
        description = "Finish the actual post-bind Weight Painting step and continue to the animation listing with validated weights. Requires current state token."
    )]
    pub async fn rigging_finish_weight_painting(
        &self,
        Parameters(args): Parameters<RiggingBindArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact state token required",
                false,
                None,
            ));
        }
        let response = self
            .authoring_call(
                AuthoringOperation::RiggingWeightFinish,
                serde_json::to_value(args).unwrap_or_default(),
            )
            .await;
        if response.0.ok {
            if let Ok(mut catalog) = self.live_catalog.lock() {
                *catalog = None;
            }
        }
        response
    }

    #[tool(
        name = "rigging_bind_model",
        description = "Run the actual Create Finish auto-skin action from the editable skeleton step, using the current model, bone transforms and weight overrides. Requires fresh rigging state token. Optionally opens the real post-bind Weight Painting step; otherwise returns the animation listing. Returns bound skeleton and validated vertex weights. Agent binding limited to 200000 model vertices."
    )]
    pub async fn rigging_bind_model(
        &self,
        Parameters(args): Parameters<RiggingFinishArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        if !valid_state_token(&args.expected_state_token) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact rigging state token required",
                false,
                None,
            ));
        }
        let response = self
            .authoring_call(
                AuthoringOperation::RiggingBind,
                json!({"expected_state_token":args.expected_state_token,"open_weight_painting":args.open_weight_painting.unwrap_or(false)}),
            )
            .await;
        if response.0.ok {
            if let Ok(mut catalog) = self.live_catalog.lock() {
                *catalog = None;
            }
        }
        response
    }

    #[tool(
        name = "application_set_page",
        description = "Switch the visible native app page so the user can observe and correct an MCP draft: Choose explore, new-animation, create, retarget or remix. Works before a live rig exists; unfinished page and draft work is protected. No filesystem path or script is accepted."
    )]
    pub async fn application_set_page(
        &self,
        Parameters(args): Parameters<PageArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        if !matches!(
            args.page.as_str(),
            "new-animation" | "explore" | "create" | "retarget" | "remix"
        ) {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "page must be explore, new-animation, create, retarget or remix",
                false,
                None,
            ));
        }
        let response = self
            .authoring_call(
                AuthoringOperation::ApplicationSetPage,
                serde_json::json!({"page": args.page}),
            )
            .await;
        if response.0.ok
            && response
                .0
                .data
                .as_ref()
                .and_then(|value| value["navigation_pending"].as_bool())
                == Some(true)
        {
            if let Ok(mut catalog) = self.live_catalog.lock() {
                *catalog = None;
            }
        }
        response
    }

    #[tool(
        name = "animation_undo_commit",
        description = "Undo an authored animation revision after digest-bound native user approval."
    )]
    pub async fn animation_undo_commit(
        &self,
        Parameters(args): Parameters<UndoCommitArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let (_, current) = match self.document_for_validation(None) {
            Ok(value) => value,
            Err(error) => return *error,
        };
        if current.revision == 0 || args.target_revision >= current.revision {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "target_revision must identify an earlier retained revision",
                false,
                None,
            ));
        }
        let mut payload = serde_json::to_value(args).unwrap_or_default();
        payload["expected_revision"] = json!(current.revision);
        let response = self
            .authoring_call(AuthoringOperation::DraftUndo, payload)
            .await;
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_draft_handoff_status",
        description = "Read one-shot owner-provided handoff permission for a GUI-owned draft. No document is exposed or modified; the owner must click Allow one MCP session in New Animation."
    )]
    pub async fn animation_draft_handoff_status(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::DraftAttachStatus, json!({}))
            .await
    }
    #[tool(
        name = "animation_attach_draft",
        description = "Attach to the existing owner-authorized GUI draft without replacing it. Read live catalog and handoff status, supply exact revision, fingerprint and digest. Ending the MCP session returns the actual edited draft to GUI ownership."
    )]
    pub async fn animation_attach_draft(
        &self,
        Parameters(args): Parameters<AttachDraftArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let catalog = match self.cached_live_catalog() {
            Ok(catalog) => catalog,
            Err(error) => return *error,
        };
        if args.expected_revision == 0
            || args.expected_rig_fingerprint != catalog.fingerprint
            || args.document_digest.len() != 64
            || !args.document_digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Json(ToolEnvelope::failure(
                "BAD_REQUEST",
                "exact owner-approved revision, live rig fingerprint and digest required",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "session already has a draft",
                false,
                None,
            ));
        }
        let mut response = self
            .authoring_call(
                AuthoringOperation::DraftAttach,
                serde_json::to_value(args).unwrap_or_default(),
            )
            .await;
        if response.0.ok {
            if let Some(data) = response.0.data.as_mut().and_then(Value::as_object_mut) {
                data.insert("draft_id".into(), json!(self.authoring_session_id));
            }
        }
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_edit_history",
        description = "Read the active application's bounded draft edit history, current revision, and shared undo/redo availability. Separate from committed-library undo."
    )]
    pub async fn animation_edit_history(&self) -> Json<ToolEnvelope<Value>> {
        self.authoring_call(AuthoringOperation::DraftEditHistory, json!({}))
            .await
    }
    #[tool(
        name = "animation_undo_edit",
        description = "Undo the last real draft edit, regardless of GUI or MCP origin. Requires the exact current revision. This is not a committed library undo."
    )]
    pub async fn animation_undo_edit(
        &self,
        Parameters(args): Parameters<DraftEditRevisionArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let response = self
            .authoring_call(
                AuthoringOperation::DraftEditUndo,
                json!({"expected_revision":args.expected_revision}),
            )
            .await;
        self.with_draft_readback(response).await
    }
    #[tool(
        name = "animation_redo_edit",
        description = "Redo a retained draft edit through the same shared application history; requires exact current revision."
    )]
    pub async fn animation_redo_edit(
        &self,
        Parameters(args): Parameters<DraftEditRevisionArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        let response = self
            .authoring_call(
                AuthoringOperation::DraftEditRedo,
                json!({"expected_revision":args.expected_revision}),
            )
            .await;
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_export_draft",
        description = "Read the actual native draft as AnimationDocument v1 and synchronize the revision after GUI edits."
    )]
    pub async fn animation_export_draft(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.synchronize_draft().await
    }

    #[tool(
        name = "animation_get_draft",
        description = "Read the authoritative native draft, owned draft ID and current revision. Call before editing and after STALE_REVISION."
    )]
    pub async fn animation_get_draft(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<Value>> {
        self.synchronize_draft().await
    }

    #[tool(
        name = "animation_import_draft",
        description = "Import and validate an AnimationDocument v1 draft for the current live rig."
    )]
    pub async fn animation_import_draft(
        &self,
        Parameters(args): Parameters<ImportDraftArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let catalog = match self.cached_live_catalog() {
            Ok(catalog) => catalog,
            Err(error) => return *error,
        };
        if let Err(errors) = args.document.validate(&catalog.fingerprint, &catalog.bones) {
            return Json(ToolEnvelope::failure(
                "INVALID_DOCUMENT",
                &errors.join("; "),
                false,
                None,
            ));
        }
        if serde_json::to_vec(&args.document).map_or(true, |bytes| bytes.len() > MAX_DOCUMENT_BYTES)
        {
            return Json(ToolEnvelope::failure(
                "PAYLOAD_TOO_LARGE",
                "AnimationDocument exceeds the 256 KiB document ceiling",
                false,
                None,
            ));
        }
        if self.drafts.get(&self.authoring_session_id).is_ok() {
            return Json(ToolEnvelope::failure(
                "SESSION_CONFLICT",
                "cancel the current draft before importing another document",
                false,
                None,
            ));
        }
        let mut response = self
            .authoring_call(
                AuthoringOperation::DraftImport,
                serde_json::to_value(args).unwrap_or_default(),
            )
            .await;
        if response.0.ok {
            if let Some(data) = response.0.data.as_mut().and_then(Value::as_object_mut) {
                data.insert("draft_id".into(), json!(self.authoring_session_id));
            }
        }
        self.with_draft_readback(response).await
    }

    #[tool(
        name = "animation_observe_pose",
        description = "Capture one synchronized pose from 1..6 hidden anatomical cameras and return live joint projection metadata. Requires the draft_id from animation_create_draft. Front shows the face, back shows the back, left/right refer to the character's sides, top/bottom follow its root-relative vertical axis. The bundled bind rigs face +Z; imported noncanonical rigs use their anatomical frame. Images are real PNG/JPEG via animation_capture_view. Compare front/right and multiple timestamps, adjust from actual pixels/projected joints, and recapture before commit."
    )]
    pub async fn animation_observe_pose(
        &self,
        Parameters(args): Parameters<AnimationObservePoseArgs>,
    ) -> CallToolResult {
        self.observe_pose(args).await
    }

    #[tool(
        name = "animation_capture_view",
        description = "Return an actual retained camera image as MCP image content with matching camera matrices, joint projections, rig fingerprint, revision and timestamp. The capture_id MUST come from a prior animation_observe_pose call in this draft, and view must be one of the views that call retained (front/back/left/right/top/bottom). animation_observe_pose returns only joint-projection metadata (no pixels); call this to see the actual image and judge limb/palm orientation before committing."
    )]
    pub async fn animation_capture_view(
        &self,
        Parameters(args): Parameters<AnimationCaptureViewArgs>,
    ) -> CallToolResult {
        self.capture_view(args).await
    }

    #[tool(
        name = "animation_session_status",
        description = "Read the current authoring session, live rig fingerprint, preview and permission state."
    )]
    pub async fn animation_session_status(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        self.authoring_call(AuthoringOperation::SessionStatus, serde_json::json!({}))
            .await
    }

    #[tool(
        name = "animation_cancel_session",
        description = "Cancel the authoring session and stop preview, confirmation and draft state."
    )]
    pub async fn animation_cancel_session(
        &self,
        Parameters(_args): Parameters<EmptyArgs>,
    ) -> Json<ToolEnvelope<serde_json::Value>> {
        let response = self
            .authoring_call(AuthoringOperation::SessionCancel, serde_json::json!({}))
            .await;
        self.clear_session_state_if_cancelled(response.0.ok);
        response
    }

    fn clear_session_state_if_cancelled(&self, cancelled: bool) {
        if !cancelled {
            return;
        }
        let _ = self.drafts.remove(&self.authoring_session_id);
        if let Ok(mut captures) = self.observation_captures.lock() {
            captures.clear();
        }
    }
}

fn agent_pose_delta(rest: [f64; 4], axis: &str, degrees: f64) -> Vec<f64> {
    let half = degrees.to_radians() / 2.0;
    let (sine, cosine) = (half.sin(), half.cos());
    let delta = match axis {
        "x" => [sine, 0.0, 0.0, cosine],
        "y" => [0.0, sine, 0.0, cosine],
        _ => [0.0, 0.0, sine, cosine],
    };
    let [lx, ly, lz, lw] = rest;
    let [rx, ry, rz, rw] = delta;
    let values = [
        lw * rx + lx * rw + ly * rz - lz * ry,
        lw * ry - lx * rz + ly * rw + lz * rx,
        lw * rz + lx * ry - ly * rx + lz * rw,
        lw * rw - lx * rx - ly * ry - lz * rz,
    ];
    let length = values.iter().map(|value| value * value).sum::<f64>().sqrt();
    if length <= f64::EPSILON {
        return values.to_vec();
    }
    values.iter().map(|value| value / length).collect()
}

#[cfg(test)]
mod binary_transport_tests {
    use super::*;

    #[test]
    fn base64_transport_round_trips_and_rejects_malformed_padding() {
        for bytes in [vec![1], vec![1, 2], vec![1, 2, 3], (0..=255).collect()] {
            assert_eq!(decode_base64(&encode_base64(&bytes)), Some(bytes));
        }
        assert_eq!(decode_base64("AQ=Z"), None);
        assert_eq!(decode_base64("AQ==AAAA"), None);
        assert_eq!(decode_base64("A==="), None);
    }
}

fn freshness_error<T>(snapshot: &ControlSnapshot) -> Option<ToolEnvelope<T>> {
    (snapshot.meta.age_ms > 5_000).then(|| {
        ToolEnvelope::failure(
            "STALE_STATE",
            "The latest application snapshot is older than five seconds.",
            true,
            Some(&snapshot.meta),
        )
    })
}

fn not_ready<T>(snapshot: &ControlSnapshot) -> ToolEnvelope<T> {
    ToolEnvelope::failure(
        "NOT_READY",
        "This tool is not available in the current application phase.",
        true,
        Some(&snapshot.meta),
    )
}

fn error_envelope<T>(error: IpcError) -> ToolEnvelope<T> {
    match error {
        IpcError::Unavailable | IpcError::AppUnavailable => ToolEnvelope::app_unavailable(),
        IpcError::NotReady => ToolEnvelope::failure(
            "NOT_READY",
            "The application has not published a ready control snapshot.",
            true,
            None,
        ),
        IpcError::Disconnected => ToolEnvelope::failure(
            "APP_DISCONNECTED",
            "Mesh2Motion disconnected during the local control request.",
            true,
            None,
        ),
        IpcError::IncompatibleVersion => ToolEnvelope::failure(
            "INCOMPATIBLE_VERSION",
            "The application and MCP sidecar use incompatible control protocol versions.",
            false,
            None,
        ),
        IpcError::PermissionDenied => ToolEnvelope::failure(
            "PERMISSION_DENIED",
            "The local control peer did not pass same-user verification.",
            false,
            None,
        ),
        IpcError::AuthoringDisabled => ToolEnvelope::failure(
            "AUTHORING_DISABLED",
            "Animation authoring is disabled in the native application.",
            false,
            None,
        ),
        IpcError::DeadlineExceeded => ToolEnvelope::failure(
            "DEADLINE_EXCEEDED",
            "The native application did not answer before the request deadline.",
            true,
            None,
        ),
        IpcError::InvalidResponse => ToolEnvelope::ipc_error(),
    }
}

#[cfg(test)]
#[test]
fn shared_inventory_matches_router_exactly() {
    let mut actual = Mesh2MotionMcp::tool_router()
        .list_all()
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect::<Vec<_>>();
    let mut expected = crate::MCP_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
}

#[cfg(test)]
#[test]
fn advertised_mcp_implementation_matches_native_product_version() {
    let sidecar = Mesh2MotionMcp::new(Arc::new(crate::IpcClient::default()));
    let info = rmcp::ServerHandler::get_info(&sidecar);
    assert_eq!(info.server_info.name, "mesh2motion-rust-fork-desktop-mcp");
    assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
    assert!(info.capabilities.tools.is_some());
}

#[cfg(test)]
#[test]
fn exact_tool_schema_matches_reviewed_native_wire_contract() {
    // Actual sorted 79-tool tools/list captured from the built native sidecar.
    // Baseline 75: exactly three reviewed existing changes (native GLB re-rig,
    // geometry review subset and original playback) plus four explicitly
    // added chain/motion/seam tools; every other prior definition unchanged.
    // Preserve the complete descriptions/input/output schemas/defaults.
    // Changes require independent actual wire review, not snapshot regeneration.
    let mut tools = Mesh2MotionMcp::tool_router().list_all();
    // The two intentional new FBX tools must not alter any of the original 72 wire schemas.
    let mut fbx = tools
        .iter()
        .filter(|t| {
            matches!(
                t.name.as_ref(),
                "rigging_import_fbx" | "rigging_import_fbx_catalog"
            )
        })
        .collect::<Vec<_>>();
    fbx.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(fbx.len(), 2);
    let fbx_wire = serde_json::to_value(&fbx).unwrap();
    for (index, required) in [
        (
            0,
            vec!["file_name", "expected_sha256", "expected_state_token"],
        ),
        (1, vec![]),
    ] {
        let schema = &fbx_wire[index]["inputSchema"];
        let actual = schema["required"].as_array().cloned().unwrap_or_default();
        assert_eq!(actual.len(), required.len());
        for name in required {
            assert!(actual.contains(&json!(name)));
        }
        assert_eq!(schema["additionalProperties"], false);
    }
    let export = tools
        .iter()
        .find(|t| t.name.as_ref() == "retarget_export_fbx")
        .unwrap();
    let wire = serde_json::to_value(export).unwrap();
    let schema = &wire["inputSchema"];
    let required = schema["required"].as_array().unwrap();
    assert_eq!(required.len(), 5);
    for name in [
        "selections",
        "expected_catalog_revision",
        "expected_rig_fingerprint",
        "bone_naming",
        "preset",
    ] {
        assert!(required.contains(&json!(name)));
    }
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(tools.len(), 83);
    // Exactly one new candidate review tool. Independently captured native
    // tools/list from the qualified 9ab25c08 sidecar contained these exact
    // 82 previous complete descriptors (not regenerated from new source).
    let candidate_index=tools.iter().position(|t|t.name.as_ref()=="rigging_candidate_review").unwrap();
    let candidate=serde_json::to_value(tools.remove(candidate_index)).unwrap();
    let schema=&candidate["inputSchema"];
    assert_eq!(schema["additionalProperties"],false);
    assert_eq!(schema["properties"].as_object().unwrap().len(),7);
    let required=schema["required"].as_array().unwrap();
    assert_eq!(required.len(),6);
    for key in ["expected_state_token","action","expected_review_token","expected_source_generation","expected_source_revision","support_identifier"] {assert!(required.contains(&json!(key)));}
    assert!(schema["properties"].get("preview").is_some());
    assert_eq!(schema["$defs"]["Action"]["enum"],json!(["review_support","preview_candidate"]));
    let preview=&schema["$defs"]["PreviewSelection"];
    assert_eq!(preview["additionalProperties"],false);
    assert_eq!(preview["properties"].as_object().unwrap().len(),4);
    let required=preview["required"].as_array().unwrap();
    assert_eq!(required.len(),4);
    for key in ["candidate_digest","donor_slot","donor_bone_id","policy"] {assert!(required.contains(&json!(key)));}
    let metric=&schema["$defs"]["Policy"];
    assert_eq!(metric["additionalProperties"],false);
    assert_eq!(metric["required"].as_array().unwrap().len(),6);
    assert_eq!(tools.len(),82);
    let mut previous=tools.clone();
    previous.sort_by(|a,b|a.name.cmp(&b.name));
    let mut previous=serde_json::to_value(previous).unwrap();
    previous.sort_all_objects();
    assert_eq!(crate::managed_export::digest(&serde_json::to_vec(&previous).unwrap()),"c058e5f7aff55079ba9b01051893fb0363612e5275a56420b538df75a4c37eb9");
    // Additive topology review only: preserve every pre-existing schema hash.
    let index=tools.iter().position(|t|t.name.as_ref()=="rigging_branch_review").unwrap();
    let branch=serde_json::to_value(tools.remove(index)).unwrap();
    let schema=&branch["inputSchema"];
    let required=schema["required"].as_array().unwrap();
    assert_eq!(required.len(),2);
    assert!(required.contains(&json!("expected_state_token")));
    assert!(required.contains(&json!("action")));
    assert_eq!(schema["additionalProperties"],false);
    assert_eq!(schema["properties"].as_object().unwrap().len(),6);
    assert!(schema["properties"].get("expected_review_token").is_some());
    assert!(schema["properties"].get("expected_proposal_token").is_some());
    assert!(schema["properties"].get("intent").is_some());
    assert!(schema["properties"].get("intents").is_some());
    assert_eq!(tools.len(),81);
    // Compare all 80 existing complete schemas against the frozen wire
    // fingerprint, not a regenerated baseline. The only addition is the
    // independently reviewed geometry tool.
    let index = tools.iter().position(|t| t.name.as_ref() == "rigging_geometry_review").unwrap();
    let geometry = serde_json::to_value(tools.remove(index)).unwrap();
    let schema = &geometry["inputSchema"];
    let required = schema["required"].as_array().unwrap();
    assert_eq!(required.len(), 2);
    assert!(required.contains(&json!("expected_state_token")));
    assert!(required.contains(&json!("action")));
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"].as_object().unwrap().len(), 4);
    assert!(schema["properties"].get("expected_source_generation").is_some());
    assert!(schema["properties"].get("selection").is_some());
    assert_eq!(tools.len(), 80);
    // Exact 80-tool contract captured from the native sidecar.
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let mut value = serde_json::to_value(tools).unwrap();
    value.sort_all_objects();
    let digest = crate::managed_export::digest(&serde_json::to_vec(&value).unwrap());
    assert_eq!(
        digest,
        "f5bfd16e0a6f2672d437688687ac7529510be935f4d29bd7a64f4eb5200bbeaa"
    );
}

#[cfg(test)]
#[test]
fn native_motion_policy_wire_contract() {
    let tools=Mesh2MotionMcp::tool_router().list_all();
    // Native motion policy is a deliberate new contract, not a change to
    // unrelated tools. Assert exact required fields, optional policies and
    // strict object schemas before comparing old compatibility fingerprint.
    let motion = tools.iter()
        .filter(|t|matches!(t.name.as_ref(),"retarget_motion_evidence"|"retarget_set_motion_limits"))
        .map(|t|(t.name.as_ref(),serde_json::to_value(t).unwrap()))
        .collect::<std::collections::BTreeMap<_,_>>();
    assert_eq!(motion.len(),2);
    for (name,required) in [
        ("retarget_motion_evidence",vec!["expected_state_token","take_indices","target_ids"]),
        ("retarget_set_motion_limits",vec!["expected_state_token","selections"])
    ] {
        let schema=&motion[name]["inputSchema"];
        assert_eq!(schema["additionalProperties"],false);
        assert_eq!(schema["required"],json!(required));
        assert_eq!(schema["properties"].as_object().unwrap().len(),required.len());
    }
    let schema=&motion["retarget_set_motion_limits"]["inputSchema"];
    let row=&schema["$defs"]["RetargetMotionLimitRow"];
    assert_eq!(row["additionalProperties"],false);
    assert_eq!(row["required"],json!(["bone_id"]));
    assert_eq!(row["properties"].as_object().unwrap().len(),3);
    for name in ["max_excursion_rad","max_speed_rad_per_second"] {
        assert_eq!(row["properties"][name]["type"],json!(["number","null"]));
    }
}

#[cfg(test)]
#[test]
fn native_adaptive_policy_wire_contract(){
    let tools=Mesh2MotionMcp::tool_router().list_all();
    let t=tools.iter().find(|t|t.name.as_ref()=="retarget_set_adaptive_chains").unwrap();
    let v=serde_json::to_value(t).unwrap();let schema=&v["inputSchema"];
    assert_eq!(schema["additionalProperties"],false);
    assert_eq!(schema["required"],json!(["expected_state_token","scope","selections"]));
    assert_eq!(schema["properties"].as_object().unwrap().len(),4);
    for k in ["Selection","Frame","Axes"]{assert_eq!(schema["$defs"][k]["additionalProperties"],false);}
    assert_eq!(schema["$defs"]["Scope"]["enum"],json!(["selected_chains_only","selected_chain_override_existing_mapped_motion"]));
}
