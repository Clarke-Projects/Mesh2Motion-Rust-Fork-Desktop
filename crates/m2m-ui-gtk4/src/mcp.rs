//! Native GTK host adapter for the existing Mesh2Motion MCP Unix IPC server.
//! No fake snapshot, authorization bypass, duplicate mutable application store
//! or webview callbacks. The real GTK owner publishes actual typed state and
//! handles validated actions on its own main context with explicit deadlines.
use mesh2motion_rust_fork_desktop_mcp::{
    AuthoringErrorCode, AuthoringHandler, AuthoringRequest, AuthoringResponse, ControlSnapshot,
    McpHost, SnapshotStore, StoreDiagnostics,
};
use std::{
    cell::RefCell,
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
const CAPACITY: usize = 32;
struct Pending {
    request: AuthoringRequest,
    deadline: Instant,
    response: oneshot::Sender<AuthoringResponse>,
}
fn handler(tx: SyncSender<Pending>) -> AuthoringHandler {
    Arc::new(move |req| {
        let tx = tx.clone();
        Box::pin(async move {
            if let Err(error) = req.validate() {
                return req.error_response(error);
            }
            let duration = Duration::from_millis(u64::from(req.deadline_ms));
            let deadline = Instant::now() + duration;
            let (sender, receiver) = oneshot::channel();
            if tx
                .try_send(Pending {
                    request: req.clone(),
                    deadline,
                    response: sender,
                })
                .is_err()
            {
                return req.error_response(req.error(
                    AuthoringErrorCode::Internal,
                    "Native application command queue is busy or closed",
                ));
            }
            match tokio::time::timeout(duration, receiver).await {
                Ok(Ok(reply)) => reply,
                Ok(Err(_)) => req.error_response(req.error(
                    AuthoringErrorCode::AppDisconnected,
                    "Native application closed before operation",
                )),
                Err(_) => req.error_response(req.error(
                    AuthoringErrorCode::DeadlineExceeded,
                    "Native application did not complete before deadline",
                )),
            }
        })
    })
}
/// A native host is created only after the actual owner has registered its
/// operation dispatcher and first real scene snapshot; otherwise it is not
/// advertised as enabled. The IPC module retains its existing schema/session
/// guard, local socket permissions and replay protection.
pub enum NativeDispatch {
    Immediate(AuthoringResponse),
    Deferred(Box<dyn FnMut(bool) -> Option<AuthoringResponse>>),
}
type DeferredCommand = Box<dyn FnMut(bool) -> Option<AuthoringResponse>>;
pub struct NativeEndpoint {
    host: Option<McpHost>,
    store: SnapshotStore,
    rx: Receiver<Pending>,
    active: RefCell<Option<(Pending, DeferredCommand)>>,
    observation: crate::observation_ipc::ObservationBridge,
}
impl NativeEndpoint {
    pub fn start(first: ControlSnapshot) -> Result<Self, String> {
        let store = SnapshotStore::default();
        store
            .publish_json(serde_json::to_value(first).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Native MCP initial snapshot: {e:?}"))?;
        let (tx, rx) = sync_channel(CAPACITY);
        let (observation, observer, image_handler) =
            crate::observation_ipc::ObservationBridge::new();
        let host = McpHost::start_with_handlers(
            store.clone(),
            Some(handler(tx)),
            Some(observer),
            Some(image_handler),
        )
        .map_err(|e| format!("Native MCP host: {e:?}"))?;
        Ok(Self {
            host: Some(host),
            store,
            rx,
            active: RefCell::new(None),
            observation,
        })
    }
    pub fn endpoint(&self) -> &std::path::Path {
        self.host.as_ref().expect("active endpoint").endpoint()
    }
    pub fn publish(&self, snapshot: ControlSnapshot) -> Result<(), String> {
        self.store
            .publish_json(serde_json::to_value(snapshot).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Native snapshot: {e:?}"))
    }
    /// Revoke and cancel on the GTK thread. Only the Send transport is
    /// transferred to the background shutdown worker, never GTK callbacks.
    pub fn shutdown(mut self) -> Option<McpHost> {
        if let Some((_, mut poll)) = self.active.get_mut().take() {
            poll(true);
        }
        self.store.invalidate_terminal();
        self.host.take()
    }
    pub fn drain_observation(
        &self,
        snapshot: impl Fn(
            &mesh2motion_rust_fork_desktop_mcp::PoseObservationRequest,
        ) -> Result<
            crate::author::AuthorDraft,
            mesh2motion_rust_fork_desktop_mcp::PoseObservationError,
        >,
    ) {
        self.observation.drain(snapshot);
    }
    pub fn diagnostics(&self) -> StoreDiagnostics {
        self.store.diagnostics()
    }
    /// Execute at most one owner command per GTK tick; no host thread mutates
    /// GTK state. Expired and disconnected requests never reach the dispatcher.
    /// The owner must use existing confirmation and stale document revision
    /// gates for mutations; asynchronous actions must retain their own expiry.
    pub fn drain_one(
        &self,
        mut dispatch: impl FnMut(&AuthoringRequest) -> AuthoringResponse,
    ) -> bool {
        self.drain_one_deferred(|request| NativeDispatch::Immediate(dispatch(request)))
    }
    pub fn drain_one_deferred(
        &self,
        dispatch: impl FnMut(&AuthoringRequest) -> NativeDispatch,
    ) -> bool {
        self.drain_with_disconnect(dispatch, |_| {})
    }

    /// The installed native bridge distinguishes a cancelled in-flight
    /// request from its deadline. Only the matching live session may be
    /// reclaimed, after its deferred mutation has rolled back.
    pub fn drain_with_disconnect(
        &self,
        mut dispatch: impl FnMut(&AuthoringRequest) -> NativeDispatch,
        mut disconnected: impl FnMut(&AuthoringRequest),
    ) -> bool {
        let active = self.active.borrow_mut().take();
        if let Some((pending, mut poll)) = active {
            let expired = Instant::now() >= pending.deadline;
            let lost = pending.response.is_closed();
            if lost || expired {
                poll(true);
                if lost && !expired {
                    disconnected(&pending.request);
                }
                let _ =
                    pending
                        .response
                        .send(pending.request.error_response(pending.request.error(
                            AuthoringErrorCode::DeadlineExceeded,
                            "Native action expired before accepted frame",
                        )));
            } else if let Some(reply) = poll(false) {
                let _ = pending.response.send(reply);
            } else {
                *self.active.borrow_mut() = Some((pending, poll));
            }
            return true;
        }
        let pending = match self.rx.try_recv() {
            Ok(p) => p,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => return false,
        };
        if pending.response.is_closed() {
            if Instant::now() < pending.deadline {
                disconnected(&pending.request);
            }
            return true;
        }
        if Instant::now() >= pending.deadline {
            let _ = pending
                .response
                .send(pending.request.error_response(pending.request.error(
                    AuthoringErrorCode::DeadlineExceeded,
                    "Native command expired before GTK dispatch",
                )));
            return true;
        }
        match dispatch(&pending.request) {
            NativeDispatch::Immediate(reply) => {
                let _ = pending.response.send(reply);
            }
            NativeDispatch::Deferred(poll) => {
                *self.active.borrow_mut() = Some((pending, poll));
            }
        }
        true
    }
}
impl Drop for NativeEndpoint {
    fn drop(&mut self) {
        if let Some((_, mut poll)) = self.active.get_mut().take() {
            poll(true);
        }
        self.store.invalidate_terminal();
    }
}
