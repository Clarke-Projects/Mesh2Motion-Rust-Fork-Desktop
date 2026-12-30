//! Native pose observation transport. The GTK owner supplies an immutable,
//! authorized document snapshot. A single worker renders independent hidden
//! cameras; only accepted, session-owned captures are retained for IPC chunks.
use crate::{author::AuthorDraft, pose_capture::PreparedPose};
use base64::{engine::general_purpose::STANDARD, Engine};
use m2m_document::observation_contract::absolute_image_limit;
use m2m_observation_geometry::{Projection, View};
use mesh2motion_rust_fork_desktop_mcp::{
    PoseImageChunkHandler, PoseImageChunkRequest, PoseImageChunkResponse, PoseObservationError,
    PoseObservationHandler, PoseObservationOperation, PoseObservationRequest,
    PoseObservationResponse, POSE_OBSERVATION_PROTOCOL,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    sync::{
        mpsc::{sync_channel, Receiver},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
const MAX_CAPTURE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CAPTURES: usize = 4;
const TTL_MS: u64 = 30_000;

fn error(code: &str, message: &str) -> PoseObservationError {
    PoseObservationError {
        code: code.into(),
        message: message.into(),
    }
}
fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn view_name(view: View) -> &'static str {
    match view {
        View::Front => "front",
        View::Back => "back",
        View::Left => "left",
        View::Right => "right",
        View::Top => "top",
        View::Bottom => "bottom",
    }
}
struct Capture {
    session: String,
    id: String,
    expires: u64,
    bytes: usize,
    views: BTreeMap<String, (String, Vec<u8>)>,
}
#[derive(Default)]
struct Store {
    entries: VecDeque<Capture>,
    // Retain a bounded set of expired IDs to distinguish expiry from unknown ID.
    expired: VecDeque<(String, String)>,
    closed: bool,
    active: Option<(String, String, bool)>,
}
impl Store {
    fn prune(&mut self, now: u64) {
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].expires <= now {
                let item = self.entries.remove(i).expect("known index");
                self.expired.push_back((item.session, item.id));
            } else {
                i += 1;
            }
        }
        while self.expired.len() > 128 {
            self.expired.pop_front();
        }
    }
    fn retain(&mut self, c: Capture) -> Result<(), PoseObservationError> {
        self.prune(now_ms());
        if self.closed || c.bytes > MAX_CAPTURE_BYTES {
            return Err(error(
                "RESOURCE_LIMIT_EXCEEDED",
                "Capture store unavailable or oversized",
            ));
        }
        while self.entries.len() >= MAX_CAPTURES
            || self
                .entries
                .iter()
                .map(|x| x.bytes)
                .sum::<usize>()
                .saturating_add(c.bytes)
                > MAX_CAPTURE_BYTES
        {
            self.entries.pop_front();
        }
        self.entries.push_back(c);
        Ok(())
    }
    fn image(&mut self, req: PoseImageChunkRequest) -> PoseImageChunkResponse {
        let mut result = PoseImageChunkResponse {
            request_id: req.request_id.clone(),
            session_id: req.session_id.clone(),
            capture_id: req.capture_id.clone(),
            image_ref: req.image_ref.clone(),
            view: req.view.clone(),
            offset: req.offset,
            mime: String::new(),
            total_bytes: 0,
            bytes_base64: String::new(),
            error: None,
        };
        if let Err(e) = req.validate() {
            result.error = Some(e);
            return result;
        }
        self.prune(now_ms());
        let Some(c) = self
            .entries
            .iter()
            .find(|c| c.session == req.session_id && c.id == req.capture_id)
        else {
            result.error = Some(
                if self
                    .expired
                    .iter()
                    .any(|(s, id)| s == &req.session_id && id == &req.capture_id)
                {
                    error("CAPTURE_EXPIRED", "Capture has expired")
                } else {
                    error("CAPTURE_NOT_FOUND", "Capture not retained by session")
                },
            );
            return result;
        };
        let Some((mime, bytes)) = c.views.get(&req.view) else {
            result.error = Some(error("CAPTURE_NOT_FOUND", "View not retained"));
            return result;
        };
        let Some(end) = req
            .offset
            .checked_add(req.max_bytes)
            .filter(|end| *end <= bytes.len())
        else {
            result.error = Some(error("BAD_REQUEST", "Chunk range exceeds image"));
            return result;
        };
        if req.offset >= end {
            result.error = Some(error("BAD_REQUEST", "Empty image chunk"));
            return result;
        }
        result.mime = mime.clone();
        result.total_bytes = bytes.len();
        result.bytes_base64 = STANDARD.encode(&bytes[req.offset..end]);
        result
    }
}
struct Pending {
    request: PoseObservationRequest,
    deadline: Instant,
    response: oneshot::Sender<PoseObservationResponse>,
}
struct Rendered {
    result: Value,
    capture: Capture,
}
fn render(
    request: &PoseObservationRequest,
    draft: &AuthorDraft,
) -> Result<Rendered, PoseObservationError> {
    let p = &request.payload;
    let bad = |msg| error("BAD_REQUEST", msg);
    let time = p["timestamp_seconds"]
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0. && *v <= draft.document().clip.duration_seconds)
        .ok_or_else(|| bad("Invalid pose timestamp"))?;
    let width = p["width"]
        .as_u64()
        .filter(|v| (64..=1024).contains(v))
        .ok_or_else(|| bad("Invalid capture width"))? as u32;
    let height = p["height"]
        .as_u64()
        .filter(|v| (64..=1024).contains(v))
        .ok_or_else(|| bad("Invalid capture height"))? as u32;
    let projection: Projection = serde_json::from_value(p["projection"].clone())
        .map_err(|_| bad("Invalid capture projection"))?;
    let views: Vec<View> =
        serde_json::from_value(p["views"].clone()).map_err(|_| bad("Invalid capture views"))?;
    if views.is_empty()
        || views.len() > 6
        || views
            .iter()
            .enumerate()
            .any(|(i, v)| views[..i].contains(v))
    {
        return Err(bad("One to six distinct views required"));
    }
    let mime = p["image"]["mime"]
        .as_str()
        .ok_or_else(|| bad("Invalid MIME"))?;
    let limit = absolute_image_limit(mime).ok_or_else(|| bad("Unsupported image MIME"))?;
    let max = p["max_image_bytes"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| bad("Invalid image ceiling"))?
        .min(limit as u64) as usize;
    let focus = match p.get("focus_bone_id") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            draft
                .document()
                .bones
                .iter()
                .position(|b| Some(b.id.as_str()) == v.as_str())
                .ok_or_else(|| error("UNSUPPORTED_BONE", "Unknown focus bone"))?,
        ),
    };
    let pose = PreparedPose::from_draft(draft, time).map_err(|e| error("RIG_MISMATCH", &e))?;
    let actual = pose
        .capture_views(&views, projection, width, height, focus, mime)
        .map_err(|e| error("RENDER_FAILED", &e))?;
    let id = Sha256::digest(format!(
        "{}:{}:{}:{}",
        request.session_id,
        request.request_id,
        request.sequence,
        now_ms()
    ))
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect::<String>();
    let expires = now_ms() + TTL_MS;
    let mut store = Capture {
        session: request.session_id.clone(),
        id: id.clone(),
        expires,
        bytes: 0,
        views: BTreeMap::new(),
    };
    let mut metadata = Vec::new();
    for v in actual {
        if v.image.is_empty() || v.image.len() > max {
            return Err(error(
                "RESOURCE_LIMIT_EXCEEDED",
                "Actual encoded image exceeds caller/MIME ceiling",
            ));
        }
        let name = view_name(v.view);
        store.bytes = store.bytes.saturating_add(v.image.len());
        metadata.push(json!({"view":name,"mime":v.mime,"image_bytes":v.image.len(),"image_ref":format!("{id}:{name}"),"camera":v.camera,"joints":v.joints}));
        store.views.insert(name.into(), (v.mime, v.image));
    }
    if store.bytes > MAX_CAPTURE_BYTES {
        return Err(error(
            "RESOURCE_LIMIT_EXCEEDED",
            "Capture image sum exceeds 8 MiB",
        ));
    }
    let result = json!({"protocol_version":POSE_OBSERVATION_PROTOCOL,"capture_id":id,"expires_at_ms":expires,
        "rig":{"identifier":draft.document().rig.identifier,"fingerprint":draft.document().rig.fingerprint},"draft_id":request.session_id,
        "revision":draft.document().revision,"timestamp_seconds":time,"pose_digest":pose.pose_digest,"width":width,"height":height,
        "projection":projection,"views":metadata});
    let response = PoseObservationResponse::success(request, result.clone());
    if serde_json::to_vec(&response).map_or(true, |v| {
        v.len() > mesh2motion_rust_fork_desktop_mcp::MAX_POSE_RESPONSE_FRAME_BYTES - 1024
    }) {
        return Err(error(
            "RESOURCE_LIMIT_EXCEEDED",
            "Actual camera and joint metadata exceeds protocol frame limit",
        ));
    }
    Ok(Rendered {
        result,
        capture: store,
    })
}
struct InFlight {
    pending: Pending,
    result: Receiver<Result<Rendered, PoseObservationError>>,
    worker: JoinHandle<()>,
}
pub struct ObservationBridge {
    requests: Receiver<Pending>,
    store: Arc<Mutex<Store>>,
    active: RefCell<Option<InFlight>>,
}
impl ObservationBridge {
    pub fn new() -> (Self, PoseObservationHandler, PoseImageChunkHandler) {
        let (tx, requests) = sync_channel::<Pending>(2);
        let store = Arc::new(Mutex::new(Store::default()));
        let records = store.clone();
        let handler: PoseObservationHandler = Arc::new(move |req| {
            let tx = tx.clone();
            let records = records.clone();
            Box::pin(async move {
                if let Err(e) = req.validate() {
                    return req.error_response(e);
                }
                if req.operation != PoseObservationOperation::Capture {
                    let Ok(mut store) = records.lock() else {
                        return req
                            .error_response(error("INTERNAL", "Observation store lock failed"));
                    };
                    store.prune(now_ms());
                    if store.closed {
                        return req
                            .error_response(error("INTERNAL", "Observation service disabled"));
                    }
                    let result = match req.operation {
                        PoseObservationOperation::Dispose => {
                            let Some(id) = req.payload["capture_id"].as_str() else {
                                return req
                                    .error_response(error("BAD_REQUEST", "Capture id required"));
                            };
                            store
                                .entries
                                .retain(|c| c.session != req.session_id || c.id != id);
                            json!({"disposed":true})
                        }
                        PoseObservationOperation::Cancel => {
                            let id = req.payload["request_id"]
                                .as_str()
                                .or(req.payload["capture_id"].as_str());
                            let cancelled = store.active.as_mut().is_some_and(
                                |(session, request, cancelled)| {
                                    if *session == req.session_id && id == Some(request.as_str()) {
                                        *cancelled = true;
                                        true
                                    } else {
                                        false
                                    }
                                },
                            );
                            json!({"cancelled":cancelled})
                        }
                        PoseObservationOperation::Status => {
                            json!({"busy":store.active.as_ref().is_some_and(|a|a.0==req.session_id),"retained_captures":store.entries.iter().filter(|c|c.session==req.session_id).count(),"retained_bytes":store.entries.iter().filter(|c|c.session==req.session_id).map(|c|c.bytes).sum::<usize>(),"rig_fingerprint":Value::Null})
                        }
                        _ => {
                            return req.error_response(error(
                                "UNKNOWN_OPERATION",
                                "Unsupported observation operation",
                            ))
                        }
                    };
                    return PoseObservationResponse::success(&req, result);
                }
                let duration = Duration::from_millis(req.deadline_ms as u64);
                let (response, rx) = oneshot::channel();
                if tx
                    .try_send(Pending {
                        request: req.clone(),
                        deadline: Instant::now() + duration,
                        response,
                    })
                    .is_err()
                {
                    return req.error_response(error(
                        "RESOURCE_LIMIT_EXCEEDED",
                        "Native observation worker busy",
                    ));
                }
                match tokio::time::timeout(duration, rx).await {
                    Ok(Ok(reply)) => reply,
                    Ok(Err(_)) => req.error_response(error(
                        "RIG_UNAVAILABLE",
                        "Native observation service closed",
                    )),
                    Err(_) => req.error_response(error(
                        "DEADLINE_EXCEEDED",
                        "Native observation deadline exceeded",
                    )),
                }
            })
        });
        let records = store.clone();
        let image_handler: PoseImageChunkHandler = Arc::new(move |req| {
            let records = records.clone();
            Box::pin(async move { records.lock().ok().map(|mut store| store.image(req)) })
        });
        (
            Self {
                requests,
                store,
                active: RefCell::new(None),
            },
            handler,
            image_handler,
        )
    }
    /// Run only on the owner GTK main context; draft callback is read-only and
    /// rechecked at completion. Rendering never runs on that context.
    pub fn drain(
        &self,
        snapshot: impl Fn(&PoseObservationRequest) -> Result<AuthorDraft, PoseObservationError>,
    ) {
        let current = self.active.borrow_mut().take();
        if let Some(active) = current {
            match active.result.try_recv() {
                Ok(rendered) => {
                    let _ = active.worker.join();
                    let req = &active.pending.request;
                    let reply = if active.pending.response.is_closed()
                        || Instant::now() >= active.pending.deadline
                    {
                        req.error_response(error("DEADLINE_EXCEEDED", "Observation expired"))
                    } else if let Err(e) = snapshot(req) {
                        req.error_response(e)
                    } else if let Ok(mut store) = self.store.lock() {
                        let cancelled = store.active.take().is_some_and(|a| a.2);
                        if cancelled || store.closed {
                            req.error_response(error("SESSION_CONFLICT", "Observation cancelled"))
                        } else {
                            match rendered {
                                Ok(rendered) => match store.retain(rendered.capture) {
                                    Ok(()) => {
                                        PoseObservationResponse::success(req, rendered.result)
                                    }
                                    Err(e) => req.error_response(e),
                                },
                                Err(e) => req.error_response(e),
                            }
                        }
                    } else {
                        req.error_response(error("INTERNAL", "Observation store lock failed"))
                    };
                    if let Ok(mut store) = self.store.lock() {
                        store.active = None;
                    }
                    let _ = active.pending.response.send(reply);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    *self.active.borrow_mut() = Some(active);
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = active.worker.join();
                    if let Ok(mut store) = self.store.lock() {
                        store.active = None;
                    }
                    let _ = active
                        .pending
                        .response
                        .send(active.pending.request.error_response(error(
                            "RENDER_FAILED",
                            "Native capture worker disconnected",
                        )));
                }
            }
        }
        let Ok(pending) = self.requests.try_recv() else {
            return;
        };
        if pending.response.is_closed() || Instant::now() >= pending.deadline {
            return;
        }
        let draft = match snapshot(&pending.request) {
            Ok(draft) => draft,
            Err(e) => {
                let _ = pending.response.send(pending.request.error_response(e));
                return;
            }
        };
        let Ok(mut store) = self.store.lock() else {
            let _ = pending.response.send(
                pending
                    .request
                    .error_response(error("INTERNAL", "Observation store lock failed")),
            );
            return;
        };
        store.active = Some((
            pending.request.session_id.clone(),
            pending.request.request_id.clone(),
            false,
        ));
        drop(store);
        let req = pending.request.clone();
        let (tx, result) = sync_channel(1);
        let worker = std::thread::spawn(move || {
            let _ = tx.send(render(&req, &draft));
        });
        *self.active.borrow_mut() = Some(InFlight {
            pending,
            result,
            worker,
        });
    }
}
impl Drop for ObservationBridge {
    fn drop(&mut self) {
        if let Ok(mut store) = self.store.lock() {
            store.closed = true;
            store.entries.clear();
            if let Some(active) = store.active.as_mut() {
                active.2 = true;
            }
        }
        // Drop the reply channel so an in-flight worker cannot publish into a
        // new host. The bounded worker owns only immutable private render data.
    }
}
