use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener as StdListener, UnixStream as StdStream},
    },
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::Semaphore,
    time::timeout,
};

use crate::{
    authoring_bridge::{AuthoringErrorCode, AuthoringOperation, AuthoringRequest},
    ipc::{
        AuthoringHandler, IpcErrorCode, IpcMethod, IpcRequest, IpcResponse, PoseImageChunkHandler,
        PoseObservationHandler, IPC_MAX_FRAME_BYTES, IPC_PROTOCOL_VERSION,
        MAX_POSE_RESPONSE_FRAME_BYTES,
    },
    store::{SnapshotStore, StoreStatus, MAX_SNAPSHOT_BYTES},
};

use m2m_document::replay_policy::{
    check_replay, should_evict_oldest, ReplayRefusal, MAX_RECENT_REQUEST_IDS,
    MAX_SESSION_WATERMARKS,
};

const MAX_REQUEST_BYTES: usize = IPC_MAX_FRAME_BYTES;

/// Exact replays stay invalid even after their ID leaves the bounded recent
/// window: accepted sequence high-water marks survive cancellation/release.
/// Capacity is based on distinct sessions, not operations in a live session.
#[derive(Default)]
struct ReplayLedger {
    seen_ids: HashSet<String>,
    id_order: VecDeque<String>,
    last_sequence: HashMap<String, u64>,
}

impl ReplayLedger {
    fn check(&self, id: &str, session: &str, sequence: u64) -> Result<(), AuthoringErrorCode> {
        let watermark = self.last_sequence.get(session).copied();
        match check_replay(
            self.seen_ids.contains(id),
            watermark.is_some(),
            watermark.unwrap_or(0),
            sequence,
            self.last_sequence.len(),
            MAX_SESSION_WATERMARKS,
        ) {
            None => Ok(()),
            Some(ReplayRefusal::Duplicate) => Err(AuthoringErrorCode::DuplicateRequestId),
            Some(ReplayRefusal::Stale | ReplayRefusal::Capacity) => {
                Err(AuthoringErrorCode::SessionConflict)
            }
        }
    }

    fn record(&mut self, id: &str, session: &str, sequence: u64) {
        if should_evict_oldest(self.id_order.len(), MAX_RECENT_REQUEST_IDS) {
            if let Some(oldest) = self.id_order.pop_front() {
                self.seen_ids.remove(&oldest);
            }
        }
        self.seen_ids.insert(id.to_owned());
        self.id_order.push_back(id.to_owned());
        self.last_sequence.insert(session.to_owned(), sequence);
    }
}

#[derive(Default)]
struct AuthoringGuardState {
    replay: ReplayLedger,
    active_session: Option<String>,
}

#[derive(Clone, Default)]
struct AuthoringGuard(Arc<Mutex<AuthoringGuardState>>);

impl AuthoringGuard {
    /// Return whether this reservation acquired a new draft owner. A failed
    /// request by an existing owner must never release that prior ownership.
    fn reserve(&self, request: &AuthoringRequest) -> Result<bool, AuthoringErrorCode> {
        let mut state = self.0.lock().map_err(|_| AuthoringErrorCode::Internal)?;
        state
            .replay
            .check(&request.request_id, &request.session_id, request.sequence)?;
        let independent_read = matches!(
            request.operation,
            AuthoringOperation::RigCatalogGet
                | AuthoringOperation::LibraryCatalog
                | AuthoringOperation::LibraryStatus
                | AuthoringOperation::ApplicationVariationCatalog
                | AuthoringOperation::SavedCatalog
                | AuthoringOperation::SavedGet
                | AuthoringOperation::ExportChunk
                | AuthoringOperation::ExportRelease
                | AuthoringOperation::DraftAttachStatus
                | AuthoringOperation::RiggingState
                | AuthoringOperation::RiggingImportAbort
                | AuthoringOperation::LibraryImportAbort
                | AuthoringOperation::RiggingMeshVertices
                | AuthoringOperation::RemixState
                | AuthoringOperation::ViewportState
                | AuthoringOperation::RetargetState
                | AuthoringOperation::RetargetListingState
                | AuthoringOperation::RetargetChainCoverage
                | AuthoringOperation::RetargetSeamReview
                | AuthoringOperation::RetargetMotionEvidence
        );
        if !independent_read
            && state
                .active_session
                .as_deref()
                .is_some_and(|active| active != request.session_id)
        {
            return Err(AuthoringErrorCode::SessionConflict);
        }
        let starts_session = matches!(
            request.operation,
            AuthoringOperation::DraftCreate
                | AuthoringOperation::DraftImport
                | AuthoringOperation::DraftAttach
                | AuthoringOperation::SavedOpen
        );
        let allowed_without_draft = independent_read
            || matches!(
                request.operation,
                AuthoringOperation::DraftValidate
                    | AuthoringOperation::SessionStatus
                    | AuthoringOperation::SessionCancel
                    | AuthoringOperation::ApplicationSetPage
                    | AuthoringOperation::RiggingLoadReference
                    | AuthoringOperation::RiggingSelectTemplate
                    | AuthoringOperation::RiggingGeometryReview
                    | AuthoringOperation::RiggingBranchReview
                    | AuthoringOperation::RiggingBind
                    | AuthoringOperation::RiggingTransformModel
                    | AuthoringOperation::RiggingEditBone
                    | AuthoringOperation::RiggingUndo
                    | AuthoringOperation::RiggingRedo
                    | AuthoringOperation::RiggingImportBegin
                    | AuthoringOperation::RiggingImportChunk
                    | AuthoringOperation::RiggingImportFinish
                    | AuthoringOperation::LibraryImportBegin
                    | AuthoringOperation::LibraryImportChunk
                    | AuthoringOperation::LibraryImportFinish
                    | AuthoringOperation::RiggingWeightPreview
                    | AuthoringOperation::RiggingPaintVertices
                    | AuthoringOperation::RiggingWeightUndo
                    | AuthoringOperation::RiggingWeightRedo
                    | AuthoringOperation::RiggingWeightTestMode
                    | AuthoringOperation::RiggingWeightFinish
                    | AuthoringOperation::RemixSetSlots
                    | AuthoringOperation::RemixPlayback
                    | AuthoringOperation::ViewportSet
                    | AuthoringOperation::RetargetSelectSource
                    | AuthoringOperation::RetargetAutoMap
                    | AuthoringOperation::RetargetSetMapping
                    | AuthoringOperation::RetargetSetMotionLimits
                    | AuthoringOperation::RetargetSetAdaptiveChains
                    | AuthoringOperation::RetargetContinue
                    | AuthoringOperation::RetargetPlayback
                    | AuthoringOperation::RetargetArmExtension
                    | AuthoringOperation::RetargetBack
                    | AuthoringOperation::ApplicationSelectRig
                    | AuthoringOperation::ApplicationSelectVariation
                    | AuthoringOperation::SavedDelete
                    | AuthoringOperation::ExportPrepare
                    | AuthoringOperation::LibraryPlayback
            );
        if state.active_session.is_none() && !starts_session && !allowed_without_draft {
            return Err(AuthoringErrorCode::SessionConflict);
        }
        state
            .replay
            .record(&request.request_id, &request.session_id, request.sequence);
        let claimed = starts_session && state.active_session.is_none();
        if claimed {
            state.active_session = Some(request.session_id.clone());
        }
        Ok(claimed)
    }

    fn finish(
        &self,
        request: &AuthoringRequest,
        response: &crate::AuthoringResponse,
        claimed: bool,
    ) {
        if let Ok(mut state) = self.0.lock() {
            let session_start_failed = claimed && !response.ok;
            let cancelled = request.operation == AuthoringOperation::SessionCancel && response.ok;
            if (cancelled || session_start_failed)
                && state.active_session.as_deref() == Some(request.session_id.as_str())
            {
                state.active_session = None;
            }
        }
    }

    fn disconnected(&self, request: &AuthoringRequest) {
        if let Ok(mut state) = self.0.lock() {
            if state.active_session.as_deref() == Some(request.session_id.as_str()) {
                state.active_session = None;
            }
        }
    }

    fn authorizes(&self, session_id: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|state| state.active_session.as_deref() == Some(session_id))
    }
}

#[derive(Clone, Default)]
struct ObservationGuard(Arc<Mutex<ReplayLedger>>);

impl ObservationGuard {
    fn reserve(
        &self,
        request: &crate::PoseObservationRequest,
        authorized: bool,
    ) -> Result<(), String> {
        // The AuthoringGuard is the sole owner authority; do not retain a
        // second stale owner after a native client disconnects.
        if !authorized {
            return Err("SESSION_CONFLICT".into());
        }
        let mut state = self.0.lock().map_err(|_| "INTERNAL".to_owned())?;
        state
            .check(&request.request_id, &request.session_id, request.sequence)
            .map_err(|code| {
                match code {
                    AuthoringErrorCode::DuplicateRequestId => "DUPLICATE_REQUEST_ID",
                    _ => "SESSION_CONFLICT",
                }
                .to_owned()
            })?;
        state.record(&request.request_id, &request.session_id, request.sequence);
        Ok(())
    }
}

#[derive(Debug)]
pub enum HostError {
    RuntimeDirectory,
    UnsafeRuntimeDirectory,
    AlreadyRunning,
    Bind(std::io::Error),
    Runtime(std::io::Error),
}

pub struct McpHost {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    endpoint: PathBuf,
    owner_uid: u32,
}

#[derive(Clone)]
struct HostServices {
    store: SnapshotStore,
    authoring_handler: Option<AuthoringHandler>,
    observation_handler: Option<PoseObservationHandler>,
    image_chunk_handler: Option<PoseImageChunkHandler>,
}

impl McpHost {
    pub fn start(store: SnapshotStore) -> Result<Self, HostError> {
        Self::start_with_authoring(store, None)
    }

    pub fn start_with_authoring(
        store: SnapshotStore,
        authoring_handler: Option<AuthoringHandler>,
    ) -> Result<Self, HostError> {
        Self::start_with_handlers(store, authoring_handler, None, None)
    }

    pub fn start_with_handlers(
        store: SnapshotStore,
        authoring_handler: Option<AuthoringHandler>,
        observation_handler: Option<PoseObservationHandler>,
        image_chunk_handler: Option<PoseImageChunkHandler>,
    ) -> Result<Self, HostError> {
        let root = runtime_directory().ok_or(HostError::RuntimeDirectory)?;
        Self::start_at_with_handlers(
            root,
            store,
            authoring_handler,
            observation_handler,
            image_chunk_handler,
        )
    }

    #[cfg(test)]
    fn start_at(root: PathBuf, store: SnapshotStore) -> Result<Self, HostError> {
        Self::start_at_with_authoring(root, store, None)
    }

    #[cfg(test)]
    fn start_at_with_authoring(
        root: PathBuf,
        store: SnapshotStore,
        authoring_handler: Option<AuthoringHandler>,
    ) -> Result<Self, HostError> {
        Self::start_at_with_handlers(root, store, authoring_handler, None, None)
    }

    fn start_at_with_handlers(
        root: PathBuf,
        store: SnapshotStore,
        authoring_handler: Option<AuthoringHandler>,
        observation_handler: Option<PoseObservationHandler>,
        image_chunk_handler: Option<PoseImageChunkHandler>,
    ) -> Result<Self, HostError> {
        let root_meta = fs::symlink_metadata(&root).map_err(|_| HostError::RuntimeDirectory)?;
        if !root_meta.is_dir()
            || root_meta.file_type().is_symlink()
            || root_meta.permissions().mode() & 0o077 != 0
        {
            return Err(HostError::UnsafeRuntimeDirectory);
        }
        let directory = root.join("mesh2motion-rust-fork-desktop");
        match fs::create_dir(&directory) {
            Ok(()) => fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
                .map_err(HostError::Runtime)?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(HostError::Runtime(e)),
        }
        let dir_meta = fs::symlink_metadata(&directory).map_err(HostError::Runtime)?;
        if !dir_meta.is_dir()
            || dir_meta.file_type().is_symlink()
            || dir_meta.uid() != root_meta.uid()
            || dir_meta.permissions().mode() & 0o077 != 0
        {
            return Err(HostError::UnsafeRuntimeDirectory);
        }
        let endpoint = directory.join("mcp.sock");
        if let Ok(meta) = fs::symlink_metadata(&endpoint) {
            if !meta.file_type().is_socket() || meta.uid() != dir_meta.uid() {
                return Err(HostError::UnsafeRuntimeDirectory);
            }
            match StdStream::connect(&endpoint) {
                Ok(_) => return Err(HostError::AlreadyRunning),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) => {}
                Err(_) => return Err(HostError::UnsafeRuntimeDirectory),
            }
            fs::remove_file(&endpoint).map_err(HostError::Runtime)?;
        }
        let listener = StdListener::bind(&endpoint).map_err(HostError::Bind)?;
        fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o600))
            .map_err(HostError::Runtime)?;
        listener.set_nonblocking(true).map_err(HostError::Runtime)?;
        let expected_uid = dir_meta.uid();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_endpoint = endpoint.clone();
        let services = HostServices {
            store,
            authoring_handler,
            observation_handler,
            image_chunk_handler,
        };
        let thread = thread::Builder::new()
            .name("m2m-mcp-ipc".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = fs::remove_file(&thread_endpoint);
                        return;
                    }
                };
                runtime.block_on(async move {
                    if let Ok(listener) = UnixListener::from_std(listener) {
                        serve(listener, services, thread_stop, expected_uid).await;
                    }
                });
                let _ = fs::remove_file(&thread_endpoint);
                if let Some(parent) = thread_endpoint.parent() {
                    let _ = fs::remove_dir(parent);
                }
            })
            .map_err(HostError::Runtime)?;
        Ok(Self {
            stop,
            thread: Some(thread),
            endpoint,
            owner_uid: expected_uid,
        })
    }

    pub fn endpoint(&self) -> &std::path::Path {
        &self.endpoint
    }

    /// True only while the expected user-owned socket path is present with
    /// private permissions. This is a filesystem check, not a client-auth claim.
    pub fn socket_available(&self) -> bool {
        let Ok(metadata) = fs::symlink_metadata(&self.endpoint) else {
            return false;
        };
        metadata.file_type().is_socket()
            && metadata.uid() == self.owner_uid
            && metadata.permissions().mode() & 0o777 == 0o600
    }
}

#[cfg(target_os = "linux")]
fn runtime_directory() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn runtime_directory() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .or_else(|| std::env::var_os("TMPDIR"))
        .map(PathBuf::from)
}

impl Drop for McpHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn serve(
    listener: UnixListener,
    services: HostServices,
    stop: Arc<AtomicBool>,
    expected_uid: u32,
) {
    let permits = Arc::new(Semaphore::new(16));
    let authoring_slot = Arc::new(Semaphore::new(1));
    let authoring_guard = AuthoringGuard::default();
    let observation_guard = ObservationGuard::default();
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let accepted = timeout(Duration::from_millis(100), listener.accept()).await;
        let Ok(Ok((stream, _))) = accepted else {
            continue;
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            continue;
        };
        let services = services.clone();
        let authoring_slot = authoring_slot.clone();
        let authoring_guard = authoring_guard.clone();
        let observation_guard = observation_guard.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = serve_client(
                stream,
                services,
                authoring_slot,
                authoring_guard,
                observation_guard,
                expected_uid,
            )
            .await;
        });
    }
}

async fn serve_client(
    mut stream: UnixStream,
    services: HostServices,
    authoring_slot: Arc<Semaphore>,
    authoring_guard: AuthoringGuard,
    observation_guard: ObservationGuard,
    expected_uid: u32,
) -> std::io::Result<()> {
    let HostServices {
        store,
        authoring_handler,
        observation_handler,
        image_chunk_handler,
    } = services;
    let peer_uid = stream.peer_cred()?.uid();
    let mut prefix = [0_u8; 4];
    timeout(Duration::from_millis(500), stream.read_exact(&mut prefix))
        .await
        .map_err(timeout_error)??;
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > MAX_REQUEST_BYTES {
        return Ok(());
    }
    let mut bytes = vec![0; length];
    timeout(Duration::from_millis(500), stream.read_exact(&mut bytes))
        .await
        .map_err(timeout_error)??;
    let request = match serde_json::from_slice::<IpcRequest>(&bytes) {
        Ok(request) => request,
        Err(_) => return Ok(()),
    };
    let response = if !peer_uid_allowed(expected_uid, peer_uid) {
        IpcResponse::error(request.request_id, IpcErrorCode::PermissionDenied)
    } else if request.protocol_version != IPC_PROTOCOL_VERSION {
        IpcResponse::error(request.request_id, IpcErrorCode::IncompatibleVersion)
    } else {
        match request.method {
            IpcMethod::SnapshotGet => match store.status() {
                StoreStatus::IncompatibleVersion => {
                    IpcResponse::error(request.request_id, IpcErrorCode::IncompatibleVersion)
                }
                StoreStatus::Unavailable => {
                    IpcResponse::error(request.request_id, IpcErrorCode::AppUnavailable)
                }
                StoreStatus::Ready => match store.snapshot() {
                    Ok(snapshot) => IpcResponse::snapshot(request.request_id, snapshot),
                    Err(_) => IpcResponse::error(request.request_id, IpcErrorCode::AppUnavailable),
                },
            },
            IpcMethod::AuthoringRequest {
                request: bridge_request,
            } => {
                if let Err(error) = bridge_request.validate() {
                    IpcResponse::authoring(request.request_id, bridge_request.error_response(error))
                } else if let Some(handler) = authoring_handler {
                    match authoring_slot.clone().try_acquire_owned() {
                        Ok(_slot) => match authoring_guard.reserve(&bridge_request) {
                            Ok(claimed) => {
                            let deadline = Duration::from_millis(bridge_request.deadline_ms as u64);
                            let in_flight = handler(bridge_request.clone());
                            let response = tokio::select! {
                                result = timeout(deadline, in_flight) => {
                                    match result {
                                        Ok(response) if response.validate_for(&bridge_request) => {
                                            IpcResponse::authoring(request.request_id, response)
                                        }
                                        Ok(_) => IpcResponse::authoring(
                                            request.request_id,
                                            bridge_request.error_response(bridge_request.error(
                                                AuthoringErrorCode::Internal,
                                                "frontend response correlation failed",
                                            )),
                                        ),
                                        Err(_) => IpcResponse::authoring(
                                            request.request_id,
                                            bridge_request.error_response(bridge_request.error(
                                                AuthoringErrorCode::DeadlineExceeded,
                                                "native authoring request exceeded its deadline",
                                            )),
                                        ),
                                    }
                                }
                                _ = wait_for_client_close(&mut stream) => {
                                    authoring_guard.disconnected(&bridge_request);
                                    return Ok(());
                                },
                            };
                            if let Some(authoring_response) = response.authoring_response.as_ref() {
                                authoring_guard.finish(&bridge_request, authoring_response, claimed);
                            }
                            response
                            }
                            Err(code) => IpcResponse::authoring(request.request_id,
                                bridge_request.error_response(bridge_request.error(code, "authoring request is replayed, stale, or conflicts with the active session"))),
                        },
                        Err(_) => IpcResponse::authoring(
                            request.request_id,
                            bridge_request.error_response(bridge_request.error(
                                AuthoringErrorCode::SessionConflict,
                                "another authoring request is in flight",
                            )),
                        ),
                    }
                } else {
                    IpcResponse::authoring(
                        request.request_id,
                        bridge_request.error_response(bridge_request.error(
                            AuthoringErrorCode::AuthoringDisabled,
                            "native authoring bridge is disabled",
                        )),
                    )
                }
            }
            IpcMethod::PoseObservationRequest {
                request: pose_request,
            } => {
                if let Err(error) = pose_request.validate() {
                    IpcResponse::pose_observation(
                        request.request_id,
                        pose_request.error_response(error),
                    )
                } else if let Some(handler) = observation_handler {
                    match authoring_slot.clone().try_acquire_owned() {
                        Ok(_slot) => match observation_guard.reserve(
                            &pose_request,
                            authoring_guard.authorizes(&pose_request.session_id),
                        ) {
                            Err(code) => IpcResponse::pose_observation(
                                request.request_id,
                                pose_request.error_response(pose_request.error(
                                    &code,
                                    "observation request is replayed or unauthorized",
                                )),
                            ),
                            Ok(()) => {
                                let deadline =
                                    Duration::from_millis(pose_request.deadline_ms as u64);
                                let in_flight = handler(pose_request.clone());
                                tokio::select! {
                                    result = timeout(deadline, in_flight) => match result {
                                        Ok(response) if pose_request.validate_response(&response) => {
                                            IpcResponse::pose_observation(request.request_id, response)
                                        }
                                        Ok(_) => IpcResponse::pose_observation(request.request_id, pose_request.error_response(pose_request.error("INTERNAL", "frontend observation response correlation failed"))),
                                        Err(_) => IpcResponse::pose_observation(request.request_id, pose_request.error_response(pose_request.error("DEADLINE_EXCEEDED", "observation exceeded its request deadline"))),
                                    },
                                    _ = wait_for_client_close(&mut stream) => {
                                        return Ok(());
                                    },
                                }
                            }
                        },
                        Err(_) => IpcResponse::pose_observation(
                            request.request_id,
                            pose_request.error_response(pose_request.error(
                                "RESOURCE_LIMIT_EXCEEDED",
                                "another native bridge request is in flight",
                            )),
                        ),
                    }
                } else {
                    IpcResponse::pose_observation(
                        request.request_id,
                        pose_request.error_response(pose_request.error(
                            "RIG_UNAVAILABLE",
                            "native observation bridge is unavailable",
                        )),
                    )
                }
            }
            IpcMethod::PoseImageChunkRequest {
                request: chunk_request,
            } => {
                if chunk_request.validate().is_err()
                    || !authoring_guard.authorizes(&chunk_request.session_id)
                {
                    IpcResponse::error(request.request_id, IpcErrorCode::PermissionDenied)
                } else if let Some(handler) = image_chunk_handler {
                    let deadline = Duration::from_secs(30);
                    let in_flight = handler(chunk_request);
                    match timeout(deadline, in_flight).await {
                        Ok(Some(response)) => {
                            IpcResponse::pose_image_chunk(request.request_id, response)
                        }
                        _ => IpcResponse::error(request.request_id, IpcErrorCode::AppUnavailable),
                    }
                } else {
                    IpcResponse::error(request.request_id, IpcErrorCode::AppUnavailable)
                }
            }
        }
    };
    let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (outcome, sequence, age_ms) = match (&response.snapshot, &response.error) {
        (Some(snapshot), None) => (
            "snapshot_served",
            Some(snapshot.meta.sequence),
            Some(snapshot.meta.age_ms),
        ),
        (None, Some(error)) => (
            match error {
                IpcErrorCode::AppUnavailable => "app_unavailable",
                IpcErrorCode::NotReady => "app_not_ready",
                IpcErrorCode::AppDisconnected => "app_disconnected",
                IpcErrorCode::IncompatibleVersion => "incompatible_version",
                IpcErrorCode::PermissionDenied => "permission_denied",
                IpcErrorCode::AuthoringDisabled => "authoring_disabled",
            },
            None,
            None,
        ),
        (None, None) if response.authoring_response.is_some() => (
            if response.authoring_response.as_ref().is_some_and(|r| r.ok) {
                "authoring_served"
            } else {
                "authoring_refused"
            },
            None,
            None,
        ),
        (None, None) if response.pose_observation_response.is_some() => (
            if response
                .pose_observation_response
                .as_ref()
                .is_some_and(|r| r.ok)
            {
                "observation_served"
            } else {
                "observation_refused"
            },
            None,
            None,
        ),
        (None, None) if response.pose_image_chunk_response.is_some() => {
            ("image_chunk_response", None, None)
        }
        _ => ("invalid_response", None, None),
    };
    eprintln!(
        "M2M_IPC timestamp={timestamp} request_id={} peer={} outcome={outcome} sequence={} age_ms={}",
        response.request_id,
        if peer_uid_allowed(expected_uid, peer_uid) { "verified_same_uid" } else { "denied" },
        sequence.map_or_else(|| "none".to_owned(), |value| value.to_string()),
        age_ms.map_or_else(|| "none".to_owned(), |value| value.to_string())
    );
    let mut payload = serde_json::to_vec(&response)?;
    if let Some(pose) = response.pose_observation_response {
        if payload.len() > MAX_POSE_RESPONSE_FRAME_BYTES {
            // Return a correlated typed refusal, not a disconnected socket.
            let refusal = crate::PoseObservationResponse {
                ok: false,
                result: None,
                error: Some(crate::PoseObservationError {
                    code: "RESOURCE_LIMIT_EXCEEDED".into(),
                    message: "Pose metadata exceeds the 1 MiB response frame ceiling".into(),
                }),
                ..pose
            };
            payload =
                serde_json::to_vec(&IpcResponse::pose_observation(response.request_id, refusal))?;
        }
        if payload.len() > MAX_POSE_RESPONSE_FRAME_BYTES {
            return Ok(());
        }
    } else if payload.len() > MAX_SNAPSHOT_BYTES {
        return Ok(());
    }
    timeout(Duration::from_millis(500), async {
        stream
            .write_all(&(payload.len() as u32).to_be_bytes())
            .await?;
        stream.write_all(&payload).await?;
        stream.flush().await
    })
    .await
    .map_err(timeout_error)??;
    Ok(())
}

async fn wait_for_client_close(stream: &mut UnixStream) {
    let mut trailing_byte = [0_u8; 1];
    loop {
        match stream.read(&mut trailing_byte).await {
            Ok(_) => return,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

fn timeout_error(_: tokio::time::error::Elapsed) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "MCP IPC request timed out")
}

fn peer_uid_allowed(expected_uid: u32, peer_uid: u32) -> bool {
    expected_uid == peer_uid
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::Path;
    static NEXT_RUNTIME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    // UNIX pathname sockets have a small fixed SUN_LEN (104 on macOS, 108 on
    // Linux). Test-only TMPDIR may be a deep external Cargo QA directory.
    // Never delete an unowned pre-existing runtime directory on PID reuse.
    fn private_runtime_in(base: &Path) -> PathBuf {
        for _ in 0..100 {
            let suffix = NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed);
            let name = format!("m2m-test-{}-{suffix}", std::process::id());
            let path = base.join(&name);
            let path = if path
                .join("mesh2motion-rust-fork-desktop/mcp.sock")
                .as_os_str()
                .as_encoded_bytes()
                .len()
                >= 104
            {
                Path::new("/tmp").join(name)
            } else {
                path
            };
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return path,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("private runtime creation failed: {error}"),
            }
        }
        panic!("no unused private test runtime directory")
    }
    fn private_runtime() -> PathBuf {
        private_runtime_in(&std::env::temp_dir())
    }

    #[test]
    fn socket_tests_support_long_temp_directory_without_touching_it() {
        let outer = private_runtime_in(Path::new("/tmp"));
        let deep = outer.join("a".repeat(120));
        fs::create_dir(&deep).unwrap();
        fs::write(deep.join("sentinel"), b"untouched").unwrap();
        let path = private_runtime_in(&deep);
        assert!(!path.starts_with(&deep));
        let host = McpHost::start_at(path.clone(), SnapshotStore::default()).unwrap();
        assert!(host.socket_available());
        drop(host);
        assert_eq!(fs::read(deep.join("sentinel")).unwrap(), b"untouched");
        fs::remove_dir_all(path).unwrap();
        fs::remove_dir_all(outer).unwrap();
    }

    #[test]
    fn rejects_runtime_directory_with_broad_permissions() {
        let path = private_runtime();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            McpHost::start_at(path.clone(), SnapshotStore::default()),
            Err(HostError::UnsafeRuntimeDirectory)
        ));
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn peer_verification_denies_different_uid_and_missing_runtime_identity() {
        assert!(peer_uid_allowed(1000, 1000));
        assert!(!peer_uid_allowed(1000, 1001));
    }

    #[test]
    fn socket_is_private_and_removed_on_shutdown() {
        let path = private_runtime();
        let host = McpHost::start_at(path.clone(), SnapshotStore::default()).unwrap();
        let socket = host.endpoint().to_path_buf();
        assert!(host.socket_available());
        assert_eq!(
            fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(host);
        assert!(!socket.exists());
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn client_distinguishes_a_connected_host_with_no_snapshot() {
        use crate::ipc::AppSnapshotSource;

        let path = private_runtime();
        let host = McpHost::start_at(path.clone(), SnapshotStore::default()).unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        assert_eq!(
            client.snapshot().await.unwrap_err(),
            crate::IpcError::AppUnavailable
        );
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn refuses_to_replace_an_active_socket() {
        let path = private_runtime();
        let host = McpHost::start_at(path.clone(), SnapshotStore::default()).unwrap();
        assert!(matches!(
            McpHost::start_at(path.clone(), SnapshotStore::default()),
            Err(HostError::AlreadyRunning)
        ));
        assert!(host.endpoint().exists());
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn ipc_host_serves_live_snapshots_to_concurrent_sidecar_requests() {
        use crate::AppSnapshotSource;

        let path = private_runtime();
        let store = SnapshotStore::default();
        let mut snapshot = crate::test_fixtures::mock_snapshot();
        snapshot.meta.sequence = 42;
        store
            .publish_json(serde_json::to_value(snapshot).unwrap())
            .unwrap();
        let host = McpHost::start_at(path.clone(), store).unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        let requests: Vec<_> = (0..8)
            .map(|_| {
                let client = client.clone();
                tokio::spawn(async move { client.snapshot().await.unwrap().meta.sequence })
            })
            .collect();
        for request in requests {
            assert_eq!(request.await.unwrap(), 42);
        }
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn sidecar_reconnects_after_application_host_restart() {
        use crate::AppSnapshotSource;

        let path = private_runtime();
        let first_store = SnapshotStore::default();
        let mut first_snapshot = crate::test_fixtures::mock_snapshot();
        first_snapshot.meta.sequence = 9;
        first_store
            .publish_json(serde_json::to_value(first_snapshot).unwrap())
            .unwrap();
        let first_host = McpHost::start_at(path.clone(), first_store).unwrap();
        let client = crate::IpcClient::with_endpoint(first_host.endpoint().to_string_lossy());
        assert_eq!(client.snapshot().await.unwrap().meta.sequence, 9);
        drop(first_host);

        let second_store = SnapshotStore::default();
        let mut second_snapshot = crate::test_fixtures::mock_snapshot();
        second_snapshot.meta.sequence = 1;
        second_store
            .publish_json(serde_json::to_value(second_snapshot).unwrap())
            .unwrap();
        let second_host = McpHost::start_at(path.clone(), second_store).unwrap();
        assert_eq!(client.snapshot().await.unwrap().meta.sequence, 1);
        drop(second_host);
        let _ = fs::remove_dir_all(path);
    }

    fn sample_authoring_request() -> AuthoringRequest {
        AuthoringRequest {
            protocol: crate::AUTHORING_BRIDGE_PROTOCOL.into(),
            request_id: "caller-id".into(),
            session_id: "session-1".into(),
            sequence: 1,
            deadline_ms: 500,
            operation: AuthoringOperation::DraftCreate,
            payload: serde_json::json!({"document": {}}),
        }
    }

    #[tokio::test]
    async fn observation_and_image_chunks_share_authorized_session_and_private_ipc() {
        use crate::{
            AppSnapshotSource, PoseImageChunkResponse, PoseObservationRequest,
            PoseObservationResponse,
        };

        let path = private_runtime();
        let authoring_handler: AuthoringHandler = Arc::new(|request| {
            Box::pin(async move { request.success_response(serde_json::json!({"revision":1})) })
        });
        let observation_handler: PoseObservationHandler = Arc::new(|request| {
            Box::pin(async move {
                PoseObservationResponse::success(
                    &request,
                    serde_json::json!({"capture_id":"opaque","revision":1}),
                )
            })
        });
        let image_handler: PoseImageChunkHandler = Arc::new(|request| {
            Box::pin(async move {
                Some(PoseImageChunkResponse {
                    request_id: request.request_id,
                    session_id: request.session_id,
                    capture_id: request.capture_id,
                    image_ref: request.image_ref,
                    view: request.view,
                    offset: request.offset,
                    mime: "image/png".into(),
                    total_bytes: 4,
                    bytes_base64: "AQIDBA==".into(),
                    error: None,
                })
            })
        });
        let host = McpHost::start_at_with_handlers(
            path.clone(),
            SnapshotStore::default(),
            Some(authoring_handler),
            Some(observation_handler),
            Some(image_handler),
        )
        .unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        client
            .authoring_request(sample_authoring_request())
            .await
            .unwrap();

        let pose_request = PoseObservationRequest {
            protocol: crate::POSE_OBSERVATION_PROTOCOL.into(),
            request_id: "caller-pose".into(),
            session_id: "session-1".into(),
            sequence: 1,
            deadline_ms: 1_000,
            operation: crate::PoseObservationOperation::Capture,
            payload: serde_json::json!({"draft_id":"session-1"}),
        };
        let pose_response = client
            .pose_observation_request(pose_request.clone())
            .await
            .unwrap();
        assert!(pose_request.validate_response(&pose_response));
        assert_eq!(pose_response.result.unwrap()["capture_id"], "opaque");

        let image_request = crate::PoseImageChunkRequest {
            request_id: "image-1".into(),
            session_id: "session-1".into(),
            capture_id: "opaque".into(),
            image_ref: "opaque:front".into(),
            view: "front".into(),
            offset: 0,
            max_bytes: 4,
        };
        let image_response = client
            .pose_image_chunk(image_request.clone())
            .await
            .unwrap();
        assert!(image_request.validate_response(&image_response));
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn large_pose_metadata_is_retained_and_oversize_response_is_typed() {
        use crate::{AppSnapshotSource, PoseObservationRequest, PoseObservationResponse};
        let path = private_runtime();
        let authoring_handler: AuthoringHandler = Arc::new(|request| {
            Box::pin(async move { request.success_response(serde_json::json!({"revision":1})) })
        });
        let observation_handler: PoseObservationHandler = Arc::new(|request| {
            Box::pin(async move {
                let size = if request.sequence == 1 {
                    IPC_MAX_FRAME_BYTES + 100
                } else {
                    MAX_POSE_RESPONSE_FRAME_BYTES
                };
                PoseObservationResponse::success(
                    &request,
                    serde_json::json!({"metadata":"x".repeat(size)}),
                )
            })
        });
        let host = McpHost::start_at_with_handlers(
            path.clone(),
            SnapshotStore::default(),
            Some(authoring_handler),
            Some(observation_handler),
            None,
        )
        .unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        client
            .authoring_request(sample_authoring_request())
            .await
            .unwrap();
        for seq in [1, 2] {
            let req = PoseObservationRequest {
                protocol: crate::POSE_OBSERVATION_PROTOCOL.into(),
                request_id: format!("large-{seq}"),
                session_id: "session-1".into(),
                sequence: seq,
                deadline_ms: 2_000,
                operation: crate::PoseObservationOperation::Capture,
                payload: serde_json::json!({"draft_id":"session-1"}),
            };
            let response = client.pose_observation_request(req.clone()).await.unwrap();
            assert!(req.validate_response(&response));
            if seq == 1 {
                assert_eq!(
                    response.result.unwrap()["metadata"].as_str().unwrap().len(),
                    IPC_MAX_FRAME_BYTES + 100
                );
            } else {
                assert_eq!(response.error.unwrap().code, "RESOURCE_LIMIT_EXCEEDED");
            }
        }
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn observation_disconnect_drops_the_pending_frontend_capture_future() {
        use crate::{AppSnapshotSource, PoseObservationRequest, PoseObservationResponse};
        use std::sync::atomic::AtomicBool;

        struct DropMarker(Arc<AtomicBool>);
        impl Drop for DropMarker {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let path = private_runtime();
        let dropped = Arc::new(AtomicBool::new(false));
        let authoring_handler: AuthoringHandler = Arc::new(|request| {
            Box::pin(async move { request.success_response(serde_json::json!({"revision":1})) })
        });
        let drop_flag = dropped.clone();
        let observation_handler: PoseObservationHandler = Arc::new(move |_request| {
            let marker = DropMarker(drop_flag.clone());
            Box::pin(async move {
                let _marker = marker;
                std::future::pending::<PoseObservationResponse>().await
            })
        });
        let host = McpHost::start_at_with_handlers(
            path.clone(),
            SnapshotStore::default(),
            Some(authoring_handler),
            Some(observation_handler),
            None,
        )
        .unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        client
            .authoring_request(sample_authoring_request())
            .await
            .unwrap();
        let request = PoseObservationRequest {
            protocol: crate::POSE_OBSERVATION_PROTOCOL.into(),
            request_id: "disconnect-pose".into(),
            session_id: "session-1".into(),
            sequence: 1,
            deadline_ms: 10_000,
            operation: crate::PoseObservationOperation::Capture,
            payload: serde_json::json!({}),
        };
        let call = tokio::spawn({
            let client = client.clone();
            async move { client.pose_observation_request(request).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        call.abort();
        for _ in 0..20 {
            if dropped.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            dropped.load(Ordering::Acquire),
            "client disconnect must cancel the active capture future"
        );
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn replay_guard_enforces_unique_ids_sequence_session_and_bounded_capacity() {
        let guard = AuthoringGuard::default();
        let first = sample_authoring_request();
        assert_eq!(guard.reserve(&first), Ok(true));
        assert_eq!(
            guard.reserve(&first),
            Err(AuthoringErrorCode::DuplicateRequestId)
        );
        let mut stale = first.clone();
        stale.request_id = "new-id".into();
        assert_eq!(
            guard.reserve(&stale),
            Err(AuthoringErrorCode::SessionConflict)
        );
        let mut other_session = first.clone();
        other_session.request_id = "other-id".into();
        other_session.session_id = "session-2".into();
        other_session.sequence = 2;
        assert_eq!(
            guard.reserve(&other_session),
            Err(AuthoringErrorCode::SessionConflict)
        );
        let mut next = first.clone();
        next.request_id = "next-id".into();
        next.sequence = 2;
        assert_eq!(guard.reserve(&next), Ok(false));

        for sequence in 3..(MAX_RECENT_REQUEST_IDS as u64 + 100) {
            next.request_id = format!("sustained-{sequence}");
            next.sequence = sequence;
            assert_eq!(guard.reserve(&next), Ok(false));
        }
        assert_eq!(
            guard.0.lock().unwrap().replay.seen_ids.len(),
            MAX_RECENT_REQUEST_IDS
        );
        assert_eq!(
            guard.reserve(&first),
            Err(AuthoringErrorCode::SessionConflict)
        );
        guard.disconnected(&next);
        assert_eq!(
            guard.reserve(&first),
            Err(AuthoringErrorCode::SessionConflict)
        );
        next.sequence += 1;
        next.request_id = "fresh-after-release".into();
        assert_eq!(guard.reserve(&next), Ok(true));
    }

    #[test]
    fn replay_ledger_bounds_distinct_sessions_without_exhausting_current_session() {
        let mut ledger = ReplayLedger::default();
        for session in 0..MAX_SESSION_WATERMARKS {
            let session_id = format!("session-{session}");
            let id = format!("request-{session}");
            assert!(ledger.check(&id, &session_id, 1).is_ok());
            ledger.record(&id, &session_id, 1);
        }
        assert_eq!(
            ledger.check("overflow", "new-session", 1),
            Err(AuthoringErrorCode::SessionConflict)
        );
        assert!(ledger.check("continue", "session-0", 2).is_ok());
        ledger.record("continue", "session-0", 2);
        assert_eq!(
            ledger.check("request-0", "session-0", 1),
            Err(AuthoringErrorCode::SessionConflict)
        );
    }

    #[test]
    fn observation_guard_rejects_unauthorized_duplicate_stale_and_cross_session_requests() {
        let guard = ObservationGuard::default();
        let request = crate::PoseObservationRequest {
            protocol: crate::POSE_OBSERVATION_PROTOCOL.into(),
            request_id: "pose-1".into(),
            session_id: "session-1".into(),
            sequence: 1,
            deadline_ms: 1_000,
            operation: crate::PoseObservationOperation::Capture,
            payload: serde_json::json!({}),
        };
        assert_eq!(
            guard.reserve(&request, false),
            Err("SESSION_CONFLICT".into())
        );
        assert_eq!(guard.reserve(&request, true), Ok(()));
        assert_eq!(
            guard.reserve(&request, true),
            Err("DUPLICATE_REQUEST_ID".into())
        );
        let mut stale = request.clone();
        stale.request_id = "pose-stale".into();
        assert_eq!(guard.reserve(&stale, true), Err("SESSION_CONFLICT".into()));
        let mut foreign = request;
        foreign.request_id = "pose-foreign".into();
        foreign.session_id = "session-2".into();
        foreign.sequence = 1;
        assert_eq!(
            guard.reserve(&foreign, false),
            Err("SESSION_CONFLICT".into())
        );
        assert_eq!(guard.reserve(&foreign, true), Ok(()));
        assert_eq!(guard.reserve(&stale, true), Err("SESSION_CONFLICT".into()));
    }

    #[test]
    fn replay_guard_releases_failed_or_disconnected_session() {
        let guard = AuthoringGuard::default();
        let request = sample_authoring_request();
        assert_eq!(guard.reserve(&request), Ok(true));
        guard.disconnected(&request);
        let mut restarted = request.clone();
        restarted.request_id = "fresh-session".into();
        restarted.sequence = 1;
        restarted.session_id = "session-2".into();
        assert_eq!(guard.reserve(&restarted), Ok(true));
        let failure = restarted.error_response(
            restarted.error(AuthoringErrorCode::InvalidDocument, "test create failure"),
        );
        guard.finish(&restarted, &failure, true);
        let mut retry = restarted;
        retry.request_id = "retry-session".into();
        retry.sequence = 1;
        assert_eq!(
            guard.reserve(&retry),
            Err(AuthoringErrorCode::SessionConflict)
        );
        retry.sequence = 2;
        assert_eq!(guard.reserve(&retry), Ok(true));
    }

    #[test]
    fn library_reads_do_not_claim_or_release_an_existing_draft_owner() {
        let guard = AuthoringGuard::default();
        let owner = sample_authoring_request();
        let mut reader = owner.clone();
        reader.session_id = "reader-session".into();
        reader.request_id = "reader-catalog".into();
        reader.operation = AuthoringOperation::LibraryCatalog;
        assert_eq!(guard.reserve(&reader), Ok(false));
        assert_eq!(guard.reserve(&owner), Ok(true));
        reader.request_id = "reader-status".into();
        reader.sequence += 1;
        reader.operation = AuthoringOperation::LibraryStatus;
        assert_eq!(guard.reserve(&reader), Ok(false));
        reader.request_id = "reader-play".into();
        reader.sequence += 1;
        reader.operation = AuthoringOperation::LibraryPlayback;
        assert_eq!(
            guard.reserve(&reader),
            Err(AuthoringErrorCode::SessionConflict)
        );
        let mut repeated = owner.clone();
        repeated.request_id = "owner-repeated".into();
        repeated.sequence += 1;
        assert_eq!(guard.reserve(&repeated), Ok(false));
        guard.finish(
            &repeated,
            &repeated.error_response(
                repeated.error(AuthoringErrorCode::InvalidDocument, "bad second create"),
            ),
            false,
        );
        assert!(guard.authorizes(&owner.session_id));
    }

    #[test]
    fn handoff_status_is_read_only_and_attach_claims_only_after_reservation() {
        let guard = AuthoringGuard::default();
        let mut status = sample_authoring_request();
        status.operation = AuthoringOperation::DraftAttachStatus;
        assert_eq!(guard.reserve(&status), Ok(false));
        assert!(!guard.authorizes(&status.session_id));
        let mut attach = status.clone();
        attach.request_id = "attach".into();
        attach.sequence += 1;
        attach.operation = AuthoringOperation::DraftAttach;
        let claimed = guard.reserve(&attach).unwrap();
        assert!(claimed);
        let refusal = attach.error_response(
            attach.error(AuthoringErrorCode::ConfirmationRequired, "not authorized"),
        );
        guard.finish(&attach, &refusal, claimed);
        assert!(!guard.authorizes(&attach.session_id));
    }

    #[test]
    fn session_cancel_cleans_up_a_status_only_session() {
        let guard = AuthoringGuard::default();
        let mut status = sample_authoring_request();
        status.request_id = "status-only".into();
        status.operation = AuthoringOperation::SessionStatus;
        status.payload = serde_json::json!({});
        assert_eq!(guard.reserve(&status), Ok(false));

        let mut cancel = status.clone();
        cancel.request_id = "cancel-status-only".into();
        cancel.sequence = 2;
        cancel.operation = AuthoringOperation::SessionCancel;
        assert_eq!(guard.reserve(&cancel), Ok(false));
        guard.finish(
            &cancel,
            &cancel.success_response(serde_json::json!({"cancelled": true})),
            false,
        );

        let state = guard.0.lock().unwrap();
        assert!(state.active_session.is_none());
        assert_eq!(state.replay.last_sequence.get(&status.session_id), Some(&2));
    }

    #[tokio::test]
    async fn sidecar_authoring_request_is_correlated_and_host_defaults_to_disabled() {
        use crate::AppSnapshotSource;

        let path = private_runtime();
        let host = McpHost::start_at(path.clone(), SnapshotStore::default()).unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        let response = client
            .authoring_request(sample_authoring_request())
            .await
            .unwrap();
        assert_eq!(
            response.error.unwrap().code,
            AuthoringErrorCode::AuthoringDisabled
        );
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn sidecar_authoring_round_trip_checks_response_identity() {
        use crate::AppSnapshotSource;

        let path = private_runtime();
        let handler: AuthoringHandler = Arc::new(|request| {
            Box::pin(async move { request.success_response(serde_json::json!({"revision": 1})) })
        });
        let host =
            McpHost::start_at_with_authoring(path.clone(), SnapshotStore::default(), Some(handler))
                .unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        let response = client
            .authoring_request(sample_authoring_request())
            .await
            .unwrap();
        assert!(response.ok);
        assert_eq!(response.sequence, 1);
        assert_eq!(response.result.unwrap()["revision"], 1);
        drop(host);
        let _ = fs::remove_dir_all(path);
    }

    #[tokio::test]
    async fn authoring_deadline_expires_before_slow_frontend_response() {
        use crate::AppSnapshotSource;

        let path = private_runtime();
        let handler: AuthoringHandler = Arc::new(|request| {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                request.success_response(serde_json::json!({"revision": 1}))
            })
        });
        let host =
            McpHost::start_at_with_authoring(path.clone(), SnapshotStore::default(), Some(handler))
                .unwrap();
        let client = crate::IpcClient::with_endpoint(host.endpoint().to_string_lossy());
        let mut request = sample_authoring_request();
        request.deadline_ms = 100;
        let response = client.authoring_request(request).await.unwrap();
        assert_eq!(
            response.error.unwrap().code,
            AuthoringErrorCode::DeadlineExceeded
        );
        drop(host);
        let _ = fs::remove_dir_all(path);
    }
}
