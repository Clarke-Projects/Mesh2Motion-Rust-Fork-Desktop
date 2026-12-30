//! Actual Rust renderer integration: one worker, bounded newest-request
//! transport, GTK textures created only on the GTK main context. No fake
//! preview image, WebKit fallback, or renderer invocation from layout.
use m2m_scene::Affine64;
use m2m_skin_core::bone_classifier::{classify_bone, BoneCategory, BoneClassificationInput};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    FloorGridSettings, Frame, Mat4, NativeRenderer, RendererConfig, SkinnedRig,
};
use std::sync::{
    mpsc::{sync_channel, Receiver, SyncSender, TrySendError},
    Arc, Mutex,
};
use std::{cell::Cell, path::PathBuf};

/// A prepared actual Rust scene. Equality is immutable snapshot identity,
/// not a per-frame comparison of full vertex buffers.
#[derive(Clone, Debug)]
pub struct NativeRig(
    std::sync::Arc<SkinnedRig>,
    Option<Arc<ExplicitRetarget>>,
    Option<Arc<mesh2motion_rust_fork_desktop_wgpu_renderer::AnimatedMorphRig>>,
);
#[derive(Debug)]
struct ExplicitRetarget {
    canonical: m2m_scene::ValidatedScene,
    rest_trs: Vec<m2m_scene::RepresentableTrs>,
    surfaces: Vec<mesh2motion_rust_fork_desktop_wgpu_renderer::NonordinarySurface>,
}
impl NativeRig {
    pub fn new(rig: SkinnedRig) -> Self {
        Self(Arc::new(rig), None, None)
    }
    /// Authenticated source animation preview. Prepared rig identity keeps
    /// immutable morph vertex data resident across seek and camera updates.
    pub fn for_animated_morph(bytes: &[u8]) -> Result<Self, String> {
        let morph = SkinnedRig::load_animated_morph_bytes(bytes).map_err(|e| e.to_string())?;
        Ok(Self(
            Arc::new(morph.rig().clone()),
            None,
            Some(Arc::new(morph)),
        ))
    }
    pub fn for_retarget(
        rig: SkinnedRig,
        model: &crate::import_scene::ImportedModel,
    ) -> Result<Self, String> {
        use m2m_fbx_transfer::editor_route::EditorFbxScene;
        let Some(auth) = model.nonordinary_fbx() else {
            return Ok(Self::new(rig));
        };
        let crate::import_scene::SourceScene::Fbx(EditorFbxScene::Skin(s)) = &model.source else {
            return Err("Missing nonordinary source transfer".into());
        };
        let canonical = auth.canonical_scene().clone();
        if s.node_trs.len() != canonical.scene().nodes.len()
            || rig.nodes.len() != canonical.scene().nodes.len()
        {
            return Err("Canonical pose nodes differ from the authenticated graph".into());
        }
        let rest_trs = s
            .node_trs
            .iter()
            .map(|n| m2m_scene::RepresentableTrs {
                translation: n.translation,
                rotation: n.rotation,
                scale: n.scale,
            })
            .collect();
        let surfaces = crate::native_materials::SurfacePlan::nonordinary_surfaces(model)?;
        Ok(Self(
            Arc::new(rig),
            Some(Arc::new(ExplicitRetarget {
                canonical,
                rest_trs,
                surfaces,
            })),
            None,
        ))
    }
}
impl ExplicitRetarget {
    fn worlds(
        &self,
        rig: &SkinnedRig,
        rows: Option<&[m2m_document::EvaluatedValue]>,
    ) -> Result<Vec<Affine64>, String> {
        use m2m_document::AnimationProperty;
        use m2m_scene::NodeId;
        let graph = &self.canonical.scene().nodes;
        if rows.is_none_or(|r| r.is_empty()) {
            return (0..graph.len())
                .map(|i| {
                    self.canonical
                        .world(NodeId::new(i as u32))
                        .ok_or_else(|| "Missing validated source world".into())
                })
                .collect();
        }
        let mut locals = graph.iter().map(|n| n.local).collect::<Vec<_>>();
        let mut trs = self.rest_trs.clone();
        let mut changed = vec![false; graph.len()];
        let mut seen = vec![[false; 3]; graph.len()];
        for row in rows.unwrap_or_default() {
            let index = usize::from(row.index);
            let node = *rig
                .joint_nodes
                .get(index)
                .ok_or("Nonordinary pose index out of range")?;
            let src = graph
                .get(node)
                .ok_or("Nonordinary canonical joint missing")?;
            if !row.bone_id.ends_with(&format!(":bone:{index:03}"))
                || rig.joint_names.get(index) != Some(&src.name)
            {
                return Err("Nonordinary pose joint identity mismatch".into());
            }
            let (property, n) = match row.property {
                AnimationProperty::Position => (0, 3),
                AnimationProperty::Quaternion => (1, 4),
                AnimationProperty::Scale => (2, 3),
            };
            if seen[node][property]
                || row.values.len() != n
                || row.values.iter().any(|v| !v.is_finite())
            {
                return Err("Invalid or duplicate nonordinary pose row".into());
            }
            seen[node][property] = true;
            changed[node] = true;
            match row.property {
                AnimationProperty::Position => trs[node].translation.copy_from_slice(&row.values),
                AnimationProperty::Quaternion => {
                    let norm = row.values.iter().map(|v| v * v).sum::<f64>();
                    if (norm - 1.).abs() > 1e-6 {
                        return Err("Nonordinary pose rotation is not unit".into());
                    }
                    trs[node].rotation.copy_from_slice(&row.values);
                }
                AnimationProperty::Scale => trs[node].scale.copy_from_slice(&row.values),
            }
        }
        for (i, &dirty) in changed.iter().enumerate() {
            if dirty {
                locals[i] = trs[i].affine();
            }
        }
        // Validated graph may not be stored in topological order. Walk parent
        // paths once using memoized worlds; no recursion or implicit identity.
        let mut global: Vec<Option<Affine64>> = vec![None; graph.len()];
        for i in 0..graph.len() {
            if global[i].is_some() {
                continue;
            }
            let mut path = Vec::new();
            let mut at = Some(i);
            while let Some(node) = at {
                if global[node].is_some() {
                    break;
                }
                path.push(node);
                if path.len() > graph.len() {
                    return Err("Cycle in canonical graph".into());
                }
                at = graph[node].parent.map(|p| p.index());
            }
            while let Some(node) = path.pop() {
                let w = match graph[node].parent {
                    Some(parent) => global[parent.index()]
                        .ok_or("Missing parent pose")?
                        .compose(locals[node]),
                    None => locals[node],
                };
                if !w.finite() {
                    return Err("Nonfinite nonordinary world pose".into());
                }
                global[node] = Some(w);
            }
        }
        global
            .into_iter()
            .map(|v| v.ok_or_else(|| "Incomplete nonordinary world pose".into()))
            .collect()
    }
}
impl PartialEq for NativeRig {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct RenderRequest {
    pub generation: u64,
    pub model: PathBuf,
    pub clip: Option<PathBuf>,
    pub display: Option<crate::display_adjustment::DisplayAdjustment>,
    pub time: f32,
    pub dimensions: [u32; 2],
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub camera_anchor: Option<[f32; 3]>,
    pub orthographic: bool,
    pub grid: bool,
    pub floor_rgb: u32,
    pub grid_rgb: u32,
    pub bones: bool,
    pub wire: bool,
    pub light: f32,
    pub bone_opacity: f32,
    /// Real document evaluator output, indexed against this exact scene.
    pub overrides: Option<Vec<m2m_document::EvaluatedValue>>,
    pub prepared: Option<NativeRig>,
    pub props: Vec<crate::props::PropRequest>,
}
/// Only editor workers request the extra accepted pose/camera witness.
/// Static prepared rig means Create's unanimated real edited geometry; it
/// must not infer animated local TRS from a skin palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorFrameSource {
    AuthorDocument,
    StaticPrepared,
}

/// Current owner request fields that affect on-screen geometry/picking.
/// Compare the full value, not just semantic generation (camera can move
/// within a generation). Physical dimensions must match the shown texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorFrameView {
    pub generation: u64,
    pub time: f32,
    pub dimensions: [u32; 2],
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub camera_anchor: Option<[f32; 3]>,
    pub orthographic: bool,
    pub bones: bool,
}
impl RenderRequest {
    fn editor_view(&self) -> EditorFrameView {
        EditorFrameView {
            generation: self.generation,
            time: self.time,
            dimensions: self.dimensions,
            yaw: self.yaw,
            pitch: self.pitch,
            zoom: self.zoom,
            pan: self.pan,
            camera_anchor: self.camera_anchor,
            orthographic: self.orthographic,
            bones: self.bones,
        }
    }
}

/// Actual request receipt, tied to the same worker reply/texture. Raw
/// projection convention is preserved (no extra depth remapping).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorFrameReceipt {
    pub serial: u64,
    pub source: EditorFrameSource,
    pub requested: EditorFrameView,
    pub view_matrix: [f32; 16],
    pub projection_matrix: [f32; 16],
    pub near: f32,
    pub far: f32,
}
impl EditorFrameReceipt {
    pub fn matches(
        self,
        serial: u64,
        source: EditorFrameSource,
        expected: EditorFrameView,
    ) -> bool {
        self.serial == serial && self.source == source && self.requested == expected
    }
}
/// Exact accepted editor pose data, in the same joint order as the document.
/// A missing parent matrix means non-invertible local transform; interaction
/// must refuse that bone rather than inventing a world-to-local mapping.
#[derive(Clone, Debug)]
pub struct EditorBoneFrame {
    pub world: Affine64,
    pub parent_world: Option<Affine64>,
    pub local: m2m_document::AnimationRestTransform,
}
/// Actual accepted GPU frame geometry and camera, never inferred from widgets.
#[derive(Clone, Debug)]
pub struct RenderObservation {
    pub meshes: u32,
    pub vertices: usize,
    pub triangles: usize,
    pub bone_names: Vec<String>,
    /// Retarget-specific coverage of the exact accepted colored skeleton.
    /// None means anatomy colors or hidden skeleton, not zero mappings.
    pub mapped_joint_slots: Option<Vec<usize>>,
    pub rest: std::sync::Arc<Vec<m2m_document::RigRestBone>>,
    pub editor_bones: Option<std::sync::Arc<Vec<EditorBoneFrame>>>,
    pub editor_frame: Option<EditorFrameReceipt>,
    /// The very same placed geometry used for GPU rendering and pointer hits.
    /// No picking from a later requested layout or an independent approximation.
    pub author_overlay: Option<Arc<crate::author_gizmo_viewport::AuthorOverlayBatch>>,
    pub root_name: Option<String>,
    pub camera: [f32; 3],
    pub camera_target: [f32; 3],
    pub base_fit_distance: f32,
    pub grid: bool,
    pub bones: bool,
    pub wire: bool,
    pub view_projection: [f32; 16],
    pub dimensions: [u32; 2],
    pub backend: mesh2motion_rust_fork_desktop_wgpu_renderer::BackendKind,
    pub time: f32,
    pub render_ms: f64,
    pub track_count: Option<u32>,
    pub duration: Option<f32>,
    pub geometry_uploads: u64,
    pub clip_loads: u64,
}
pub enum RenderReply {
    Frame(u64, Frame, Box<RenderObservation>),
    Error(u64, String),
}
/// A capacity-one overwrite slot instead of a drop-newest reply queue.
/// A paused seek may send exactly one final request; if that reply is dropped
/// behind an older frame the owner will never receive it. Retain the newest
/// completion, independent of GTK polling cadence.
struct LatestReply<T>(Mutex<Option<T>>);
impl<T> LatestReply<T> {
    fn new() -> Self {
        Self(Mutex::new(None))
    }
    fn publish(&self, value: T) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
    }
    fn take(&self) -> Option<T> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}
/// Exact target palette identity plus mapping coverage, never inferred from
/// display names. This is a Retarget-only overlay and travels with the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MappingBoneStatus {
    joint_nodes: Vec<usize>,
    joint_names: Vec<String>,
    mapped: Vec<bool>,
}
impl MappingBoneStatus {
    pub(crate) fn new(
        rig: &SkinnedRig,
        mapped: impl IntoIterator<Item = usize>,
        implicit_identity: bool,
    ) -> Result<Self, String> {
        let count = rig.joint_nodes.len();
        if count == 0 || count != rig.joint_names.len() {
            return Err("Invalid Retarget mapping palette identity".into());
        }
        let mut flags = vec![implicit_identity; count];
        for id in mapped {
            let flag = flags
                .get_mut(id)
                .ok_or("Mapped target outside actual palette")?;
            if std::mem::replace(flag, true) {
                return Err("Duplicate mapped target palette slot".into());
            }
        }
        Ok(Self {
            joint_nodes: rig.joint_nodes.clone(),
            joint_names: rig.joint_names.clone(),
            mapped: flags,
        })
    }
    fn validate(&self, rig: &SkinnedRig) -> Result<(), String> {
        if self.joint_nodes != rig.joint_nodes
            || self.joint_names != rig.joint_names
            || self.mapped.len() != rig.joint_nodes.len()
        {
            return Err("Retarget mapping colors belong to a different target palette".into());
        }
        Ok(())
    }
    fn slots(&self) -> Vec<usize> {
        self.mapped
            .iter()
            .enumerate()
            .filter_map(|(i, &v)| v.then_some(i))
            .collect()
    }
}
struct QueuedViewportRequest {
    serial: u64,
    request: RenderRequest,
    overlay: Option<crate::author_gizmo_viewport::AuthorOverlayRequest>,
    mapping: Option<MappingBoneStatus>,
    cloth: Option<crate::retarget_pose_refinement::secondary_cloth::PrivateClothViewportFrame>,
}
/// Replaceable single pending request plus a capacity-one wake channel.
/// A wake token carries no geometry: even if one is already queued while
/// the GPU worker renders, its payload is replaced by the latest request.
/// Holding the slot lock across publishing the wake prevents a lost wake
/// if the worker starts receiving concurrently. The receiver can consume
/// an extra wake with no payload, but never repeats a request.
struct LatestRequestSender<T> {
    wake: SyncSender<()>,
    slot: Arc<Mutex<Option<T>>>,
}
struct LatestRequestReceiver<T> {
    wake: Receiver<()>,
    slot: Arc<Mutex<Option<T>>>,
}
fn latest_request_channel<T>() -> (LatestRequestSender<T>, LatestRequestReceiver<T>) {
    let (wake_tx, wake_rx) = sync_channel(1);
    let slot = Arc::new(Mutex::new(None));
    (
        LatestRequestSender { wake: wake_tx, slot: slot.clone() },
        LatestRequestReceiver { wake: wake_rx, slot },
    )
}
impl<T> LatestRequestSender<T> {
    fn submit(&self, value: T) -> bool {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        match self.wake.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => {
                *slot = Some(value);
                true
            }
            Err(TrySendError::Disconnected(())) => false,
        }
    }
}
impl<T> LatestRequestReceiver<T> {
    fn recv(&self) -> Option<T> {
        while self.wake.recv().is_ok() {
            if let Some(value) = self.slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                return Some(value);
            }
        }
        None
    }
}
enum ViewportRequestSender {
    Bounded(SyncSender<QueuedViewportRequest>),
    Latest(LatestRequestSender<QueuedViewportRequest>),
}
impl ViewportRequestSender {
    fn submit(&self, request: QueuedViewportRequest) -> bool {
        match self {
            Self::Bounded(tx) => tx.try_send(request).is_ok(),
            Self::Latest(tx) => tx.submit(request),
        }
    }
}
pub struct ViewportWorker {
    tx: ViewportRequestSender,
    latest_requested_serial: Cell<u64>,
    rx: Arc<LatestReply<RenderReply>>,
    thread: std::thread::JoinHandle<()>,
}
impl ViewportWorker {
    pub fn spawn() -> Self {
        Self::spawn_with_editor(None, false)
    }
    /// Explore's animation/camera display has no transactional editor
    /// receipt dependency. Replace obsolete pending snapshots instead of
    /// forcing the next GPU render to consume the oldest queued camera.
    pub fn spawn_latest() -> Self {
        Self::spawn_with_editor(None, true)
    }
    pub fn spawn_editor(source: EditorFrameSource) -> Self {
        Self::spawn_with_editor(Some(source), false)
    }
    fn spawn_with_editor(source: Option<EditorFrameSource>, replace_pending: bool) -> Self {
        let (tx, next): (ViewportRequestSender, Box<dyn Fn() -> Option<QueuedViewportRequest> + Send>) =
            if replace_pending {
                let (sender, receiver) = latest_request_channel();
                (
                    ViewportRequestSender::Latest(sender),
                    Box::new(move || receiver.recv()),
                )
            } else {
                // Preserve the established editor FIFO/receipt publication
                // behavior exactly; only Explore opts into replacement.
                let (sender, receiver) = sync_channel::<QueuedViewportRequest>(1);
                (
                    ViewportRequestSender::Bounded(sender),
                    Box::new(move || {
                        let mut queued = receiver.recv().ok()?;
                        while let Ok(newest) = receiver.try_recv() {
                            queued = newest;
                        }
                        Some(queued)
                    }),
                )
            };
        let rx = Arc::new(LatestReply::new());
        let replies = rx.clone();
        let thread = std::thread::Builder::new()
            .name("m2m-gtk-native-viewport".into())
            .spawn(move || {
                let mut worker = RendererWorker::default();
                while let Some(queued) = next() {
                    let QueuedViewportRequest {
                        serial,
                        request,
                        overlay,
                        mapping,
                        cloth,
                    } = queued;
                    worker.cloth_request=cloth;
                    let generation = request.generation;
                    let reply = match worker.render(request, serial, source, overlay, mapping) {
                        Ok((frame, observation)) => {
                            RenderReply::Frame(generation, frame, Box::new(observation))
                        }
                        Err(message) => RenderReply::Error(generation, message),
                    };
                    replies.publish(reply);
                }
            })
            .expect("viewport worker spawn");
        Self {
            tx,
            rx,
            thread,
            latest_requested_serial: Cell::new(0),
        }
    }
    /// Explicit shutdown for native test/lifecycle callers: close requests
    /// and wait for actual GPU resource destruction, including failures.
    pub fn shutdown(self) -> Result<(), String> {
        let Self { tx, thread, .. } = self;
        drop(tx);
        thread
            .join()
            .map_err(|_| "Native viewport worker panicked on shutdown".to_owned())
    }
    pub fn request(&self, request: RenderRequest) -> bool {
        self.request_author(request, None)
    }
    /// Only authoring uses an exact geometry overlay. Keep it in the same
    /// immutable request/receipt as the pose and camera, never a side channel.
    pub fn request_author(
        &self,
        request: RenderRequest,
        overlay: Option<crate::author_gizmo_viewport::AuthorOverlayRequest>,
    ) -> bool {
        self.request_with_overlays(request, overlay, None,None)
    }
    pub(crate) fn request_mapping(
        &self,
        request: RenderRequest,
        mapping: Option<MappingBoneStatus>,
    ) -> bool {
        self.request_with_overlays(request, None, mapping,None)
    }
    /// Only actual reviewed private cloth frames can request the extra lane.
    pub fn request_private_cloth(&self,request:RenderRequest,cloth:crate::retarget_pose_refinement::secondary_cloth::PrivateClothViewportFrame)->bool{
        self.request_with_overlays(request,None,None,Some(cloth))
    }
    fn request_with_overlays(
        &self,
        request: RenderRequest,
        overlay: Option<crate::author_gizmo_viewport::AuthorOverlayRequest>,
        mapping: Option<MappingBoneStatus>,
        cloth:Option<crate::retarget_pose_refinement::secondary_cloth::PrivateClothViewportFrame>,
    ) -> bool {
        let Some(serial) = self.latest_requested_serial.get().checked_add(1) else {
            return false;
        };
        if !self.tx.submit(QueuedViewportRequest {
            serial,
            request,
            overlay,
            mapping,
            cloth,
        }) {
            return false;
        }
        self.latest_requested_serial.set(serial);
        true
    }
    /// Only call after request() succeeds; a refused enqueue does not
    /// advance the serial and must leave the page's editor access pending.
    pub fn latest_requested_serial(&self) -> u64 {
        self.latest_requested_serial.get()
    }
    pub fn latest(&self) -> Option<RenderReply> {
        self.rx.take()
    }
}
#[derive(Default)]
struct RendererWorker {
    model: Option<PathBuf>,
    clip: Option<PathBuf>,
    display: Option<crate::display_adjustment::DisplayAdjustment>,
    prepared: Option<NativeRig>,
    props: Vec<crate::props::PropRequest>,
    dimensions: [u32; 2],
    rig: Option<SkinnedRig>,
    renderer: Option<NativeRenderer>,
    bounds: Option<([f32; 3], f32)>,
    rest: Option<std::sync::Arc<Vec<m2m_document::RigRestBone>>>,
    model_sha: Option<String>,
    geometry_dirty: bool,
    cloth_request:Option<crate::retarget_pose_refinement::secondary_cloth::PrivateClothViewportFrame>,
    cloth_draw_active:bool,
    geometry_uploads: u64,
    clip_loads: u64,
}
/// Shared application boundary for the canonical document's evaluated local
/// rows. Validate all rows before touching any native rig; both the live
/// authoring viewport and the independent hidden cameras use this operation.
pub(crate) fn apply_document_pose(
    rig: &mut SkinnedRig,
    overrides: &[m2m_document::EvaluatedValue],
) -> Result<(), String> {
    // Validate every row before touching the actual local transforms;
    // preserve the unmodified model rest across all render requests.
    let mut updates = Vec::with_capacity(overrides.len());
    for row in overrides {
        let index = usize::from(row.index);
        let node = *rig
            .joint_nodes
            .get(index)
            .ok_or("Draft bone index outside live rig")?;
        let name = rig
            .joint_names
            .get(index)
            .ok_or("Draft bone name unavailable")?;
        if !row.bone_id.ends_with(&format!(":bone:{index:03}"))
            || rig.nodes.get(node).is_none_or(|n| &n.name != name)
        {
            return Err("Draft bone identity mismatch".into());
        }
        let expected = if row.property == m2m_document::AnimationProperty::Quaternion {
            4
        } else {
            3
        };
        if row.values.len() != expected
            || row
                .values
                .iter()
                .any(|v| !v.is_finite() || !(*v as f32).is_finite())
        {
            return Err("Draft local pose is not representable".into());
        }
        updates.push((
            node,
            row.property,
            row.values.iter().map(|v| *v as f32).collect::<Vec<_>>(),
        ));
    }
    for (node, property, v) in updates {
        let local = &mut rig.nodes[node];
        match property {
            m2m_document::AnimationProperty::Position => local.translation = [v[0], v[1], v[2]],
            m2m_document::AnimationProperty::Quaternion => {
                local.rotation = [v[0], v[1], v[2], v[3]]
            }
            m2m_document::AnimationProperty::Scale => local.scale = [v[0], v[1], v[2]],
        }
    }
    Ok(())
}
fn affine(a: [f32; 16]) -> Affine64 {
    Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(a[i])))
}
pub(crate) fn editor_bone_frames(
    rig: &SkinnedRig,
    pose: &[[f32; 16]],
) -> Result<Vec<EditorBoneFrame>, String> {
    if pose.len() != rig.joint_nodes.len() || pose.len() != rig.inverse_bind.len() {
        return Err("Editor pose joint count differs from accepted skin palette".into());
    }
    rig.joint_nodes
        .iter()
        .zip(pose)
        .zip(&rig.inverse_bind)
        .map(|((&node, p), bind)| {
            let local = rig.nodes.get(node).ok_or("Unknown editor bone node")?;
            let world = affine(*p).compose(
                affine(bind.to_array())
                    .inverse()
                    .ok_or("Singular editor bind")?,
            );
            if !world.finite() {
                return Err("Nonfinite editor bone world".into());
            }
            let local_matrix =
                affine(Mat4::from_trs(local.translation, local.rotation, local.scale).to_array());
            let parent_world = local_matrix
                .inverse()
                .map(|inv| world.compose(inv))
                .filter(|m| m.finite());
            Ok(EditorBoneFrame {
                world,
                parent_world,
                local: m2m_document::AnimationRestTransform {
                    position: local.translation.map(f64::from),
                    quaternion: local.rotation.map(f64::from),
                    scale: local.scale.map(f64::from),
                },
            })
        })
        .collect()
}
fn to_linear(v: u32) -> f32 {
    let s = v as f32 / 255.;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}
fn styles(
    rig: &SkinnedRig,
    pose: &[[f32; 16]],
    alpha: f32,
    mapping: Option<&MappingBoneStatus>,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    let mut origin = Vec::with_capacity(rig.joint_nodes.len());
    for (i, p) in pose.iter().enumerate() {
        let bind = affine(rig.inverse_bind[i].to_array())
            .inverse()
            .ok_or("Singular bone bind")?;
        let center = affine(*p)
            .compose(bind)
            .transform_point([0.; 3])
            .map(|v| v as f32);
        origin.push(center);
    }
    styles_from_origins(rig, &origin, alpha, mapping)
}
fn styles_from_origins(
    rig: &SkinnedRig,
    origin: &[[f32; 3]],
    alpha: f32,
    mapping: Option<&MappingBoneStatus>,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    if origin.len() != rig.joint_nodes.len() || origin.iter().flatten().any(|v| !v.is_finite()) {
        return Err("Invalid bone origin inventory".into());
    }
    if let Some(mapping) = mapping {
        mapping.validate(rig)?;
    }
    let mut seg = vec![];
    let mut style = vec![];
    for (parent, &node) in rig.joint_nodes.iter().enumerate() {
        let parent_node = rig.nodes.get(node).ok_or("Unknown bone node")?;
        let has_parent = rig
            .joint_nodes
            .iter()
            .any(|&p| rig.nodes[p].children.contains(&node));
        let color = match classify_bone(BoneClassificationInput {
            name: &rig.joint_names[parent],
            has_bone_parent: has_parent,
        }) {
            BoneCategory::Torso => 0x0e9747,
            BoneCategory::Limb => 0x3a86ff,
            BoneCategory::Extremity => 0x8338ec,
            BoneCategory::Root => 0xffffff,
            BoneCategory::Other => 0xff0000,
        };
        for &child in &parent_node.children {
            if let Some(slot) = rig.joint_nodes.iter().position(|&n| n == child) {
                seg.extend_from_slice(&origin[parent]);
                seg.extend_from_slice(&origin[slot]);
                // Anatomy uses the installed parent bone body convention.
                // Mapping review instead colors the incoming edge by its
                // target endpoint: even a leaf's assignment is represented.
                let color =
                    mapping.map_or(color, |m| if m.mapped[slot] { 0x0e9747 } else { 0xff0000 });
                style.extend_from_slice(&[
                    to_linear((color >> 16) & 255),
                    to_linear((color >> 8) & 255),
                    to_linear(color & 255),
                    alpha,
                    0.1,
                ]);
            }
        }
    }
    if seg.is_empty() {
        return Err("No source bone edges".into());
    }
    Ok((seg, style))
}
fn fit(rig: &SkinnedRig) -> Result<([f32; 3], f32), String> {
    let pose = rig.skin_matrices(0.);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &rig.vertices {
        let mut p = [0.; 3];
        let mut sum = 0.;
        for lane in 0..4 {
            let w = v.weights[lane];
            if w <= 0. {
                continue;
            }
            let m = pose
                .get(usize::from(v.joints[lane]))
                .ok_or("Invalid joint lane")?;
            let a = Mat4::from_array(*m).transform_point(v.position);
            for k in 0..3 {
                p[k] += a[k] * w;
            }
            sum += w;
        }
        if sum <= f32::EPSILON {
            p = v.position;
        }
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    let center = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
    let radius = (0..3)
        .map(|k| ((max[k] - min[k]) * 0.5).powi(2))
        .sum::<f32>()
        .sqrt()
        .max(0.05);
    if !center.iter().all(|v| v.is_finite()) || !radius.is_finite() {
        return Err("Invalid model bounds".into());
    }
    Ok((center, radius))
}
fn read_bounded(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("Display source exceeds bound".into());
    }
    Ok(bytes)
}
fn load_clip(
    req: &RenderRequest,
    model_sha: Option<&str>,
) -> Result<Option<mesh2motion_rust_fork_desktop_wgpu_renderer::Animation>, String> {
    let Some(path) = &req.clip else {
        return Ok(None);
    };
    let bytes = read_bounded(path)?;
    if let Some(adjustment) = &req.display {
        Ok(Some(crate::display_adjustment::animation_display(
            &bytes,
            model_sha.ok_or("Missing exact model hash")?,
            adjustment,
        )?))
    } else {
        SkinnedRig::animation_from_bytes(&bytes).map_err(|e| e.to_string())
    }
}
impl RendererWorker {
    fn render(
        &mut self,
        req: RenderRequest,
        serial: u64,
        source: Option<EditorFrameSource>,
        overlay: Option<crate::author_gizmo_viewport::AuthorOverlayRequest>,
        mapping: Option<MappingBoneStatus>,
    ) -> Result<(Frame, RenderObservation), String> {
        let started = std::time::Instant::now();
        let cloth=self.cloth_request.as_ref();
        if let Some(c)=cloth {
            if req.prepared.as_ref()!=Some(&c.prepared)||req.time.to_bits()!=c.time.to_bits()||req.overrides.as_ref().is_none_or(|rows|rows.len()!=c.rows.len()||rows.iter().zip(&c.rows).any(|(a,b)|a.bone_id!=b.bone_id||a.index!=b.index||a.property!=b.property||a.values.len()!=b.values.len()||a.values.iter().zip(&b.values).any(|(a,b)|a.to_bits()!=b.to_bits())))||req.clip.is_some()||req.display.is_some()||!req.props.is_empty()||source.is_some(){return Err("PRIVATE_CLOTH: stale scene/pose/time or unsupported simultaneous editor route".into());}
        }
        if self.cloth_draw_active!=cloth.is_some(){self.geometry_dirty=true;}
        let morph = req.prepared.as_ref().and_then(|r| r.2.as_ref());
        if let Some(m) = morph {
            if req.clip.is_some()
                || req.display.is_some()
                || req.overrides.is_some()
                || !req.props.is_empty()
                || source.is_some()
            {
                return Err("Animated shape source preview needs its exact source timeline, not a second animation owner".into());
            }
            if !req.time.is_finite() || req.time < 0. || f64::from(req.time) > m.duration() + 1e-6 {
                return Err("Animated morph source time outside clip".into());
            }
        }
        let model_changed = self.model.as_ref() != Some(&req.model)
            || self.prepared != req.prepared
            || self.props != req.props
            || self.rig.is_none();
        let clip_changed = self.clip != req.clip || self.display != req.display;
        if model_changed {
            let (mut rig, model_sha) = match &req.prepared {
                Some(rig) => (rig.0.as_ref().clone(), None),
                None => {
                    let bytes = read_bounded(&req.model)?;
                    let sha = crate::display_adjustment::sha(&bytes);
                    (
                        SkinnedRig::load_bytes(&bytes, None).map_err(|e| e.to_string())?,
                        Some(sha),
                    )
                }
            };
            // Camera fits the actual bind/rest geometry once, not the first
            // animation frame. A new clip never changes the user's framing.
            let prior_animation = rig.animation.take();
            let explicit = req.prepared.as_ref().and_then(|r| r.1.as_ref()).is_some();
            if explicit && (!req.props.is_empty() || req.clip.is_some() || req.display.is_some()) {
                return Err("Nonordinary FBX uses only its explicit document pose route".into());
            }
            let bounds = if explicit { None } else { Some(fit(&rig)?) };
            crate::props::append(&mut rig, &req.props)?;
            rig.animation = if req.clip.is_some() {
                load_clip(&req, model_sha.as_deref())?
            } else {
                prior_animation
            };
            self.bounds = bounds;
            self.model_sha = model_sha;
            if req.clip.is_some() {
                self.clip_loads = self.clip_loads.saturating_add(1);
            }
            let mut rows = Vec::with_capacity(rig.joint_nodes.len());
            for (&node, name) in rig.joint_nodes.iter().zip(&rig.joint_names) {
                let local = rig.nodes.get(node).ok_or("Missing actual rig bone node")?;
                let parent = rig
                    .joint_nodes
                    .iter()
                    .position(|&n| rig.nodes[n].children.contains(&node));
                rows.push(m2m_document::RigRestBone {
                    name: name.clone(),
                    parent,
                    rest: m2m_document::AnimationRestTransform {
                        position: local.translation.map(f64::from),
                        quaternion: local.rotation.map(f64::from),
                        scale: local.scale.map(f64::from),
                    },
                });
            }
            self.rest = Some(std::sync::Arc::new(rows));

            self.rig = Some(rig);
            self.geometry_dirty = true;
            self.model = Some(req.model.clone());
            self.clip = req.clip.clone();
            self.display = req.display.clone();
            self.prepared = req.prepared.clone();
            self.props = req.props.clone();
        } else if clip_changed {
            // Validate/decode the new source before publishing any playback
            // state; keep the same GPU model and material allocation.
            let animation = load_clip(&req, self.model_sha.as_deref())?;
            self.rig.as_mut().ok_or("Missing active model")?.animation = animation;
            self.clip = req.clip.clone();
            self.display = req.display.clone();
            if req.clip.is_some() {
                self.clip_loads = self.clip_loads.saturating_add(1);
            }
        }
        let explicit = req.prepared.as_ref().and_then(|r| r.1.as_ref());
        if explicit.is_some()
            && (!req.props.is_empty()
                || req.clip.is_some()
                || req.display.is_some()
                || source.is_some())
        {
            return Err("Nonordinary FBX uses only its explicit document pose route".into());
        }
        let rig = self.rig.as_mut().ok_or("No actual rig loaded")?;
        let resize = self.dimensions != req.dimensions || self.renderer.is_none();
        if resize {
            let config = RendererConfig {
                width: req.dimensions[0],
                height: req.dimensions[1],
                max_frames: 1,
            };
            self.renderer = Some(NativeRenderer::new(config).map_err(|e| e.to_string())?);
            self.dimensions = req.dimensions;
            self.geometry_dirty = true;
        }
        let renderer = self.renderer.as_mut().expect("native renderer");
        if self.geometry_dirty {
            if let Some(explicit) = explicit {
                let generation = serial
                    .checked_mul(2)
                    .ok_or("Nonordinary render generation exhausted")?;
                renderer
                    .load_nonordinary_scene(
                        explicit.canonical.clone(),
                        explicit.surfaces.clone(),
                        generation,
                        explicit.worlds(rig, None)?,
                    )
                    .map_err(|e| e.to_string())?;
                let [min, max] = renderer
                    .nonordinary_bounds()
                    .ok_or("Missing canonical mode-aware rest bounds")?;
                let center = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
                let radius = (0..3)
                    .map(|k| ((max[k] - min[k]) * 0.5).powi(2))
                    .sum::<f32>()
                    .sqrt()
                    .max(0.05);
                if !radius.is_finite() || center.iter().any(|v| !v.is_finite()) {
                    return Err("Invalid canonical rest bounds".into());
                }
                self.bounds = Some((center, radius));
            } else if let Some(m) = morph {
                renderer
                    .load_animated_morph_rig(m.as_ref().clone())
                    .map_err(|e| e.to_string())?;
            } else if cloth.is_some(){
                renderer.load_cloth_preview_rig(rig.clone()).map_err(|e| e.to_string())?;
            } else {
                renderer.load_rig(rig.clone()).map_err(|e| e.to_string())?;
            }
            self.cloth_draw_active=cloth.is_some();
            self.geometry_dirty = false;
            self.geometry_uploads = self.geometry_uploads.saturating_add(1);
        }
        renderer
            .set_floor_grid(FloorGridSettings {
                floor_rgb: req.floor_rgb,
                grid_rgb: req.grid_rgb,
                visible: req.grid,
            })
            .map_err(|e| e.to_string())?;
        renderer
            .set_light_strength(req.light)
            .map_err(|e| e.to_string())?;
        renderer.set_wireframe(req.wire);
        let editor_source = match source {
            Some(EditorFrameSource::AuthorDocument)
                if req.overrides.is_some()
                    && req.clip.is_none()
                    && req.prepared.is_none()
                    && rig.animation.is_none() =>
            {
                source
            }
            Some(EditorFrameSource::StaticPrepared)
                if req.prepared.is_some()
                    && req.overrides.is_none()
                    && req.clip.is_none()
                    && rig.animation.is_none() =>
            {
                source
            }
            _ => None,
        };
        let explicit_generation = if let Some(explicit) = explicit {
            let world = explicit.worlds(rig, req.overrides.as_deref())?;
            let generation = serial
                .checked_mul(2)
                .and_then(|n| n.checked_add(1))
                .ok_or("Nonordinary render generation exhausted")?;
            let expected = renderer
                .nonordinary_generation()
                .ok_or("Explicit renderer not loaded")?;
            let origins = rig
                .joint_nodes
                .iter()
                .map(|&i| {
                    world
                        .get(i)
                        .ok_or("Explicit joint world missing")
                        .map(|v| v.transform_point([0.; 3]).map(|v| v as f32))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if req.bones {
                let (segments, colors) =
                    styles_from_origins(rig, &origins, req.bone_opacity, mapping.as_ref())?;
                renderer
                    .set_skeleton_styled(&segments, &colors)
                    .map_err(|e| e.to_string())?;
            }
            renderer.set_skeleton_visible(req.bones);
            renderer
                .set_nonordinary_pose(expected, generation, world)
                .map_err(|e| e.to_string())?;
            Some(generation)
        } else {
            None
        };
        let editor_bones = if explicit_generation.is_some() {
            None
        } else {
            let (pose, editor_bones) = if let Some(m) = morph {
                let time = f64::from(req.time).min(m.duration());
                renderer.set_morph_time(time).map_err(|e| e.to_string())?;
                (m.pose_at(time).map_err(|e| e.to_string())?, None)
            } else if let Some(overrides) = &req.overrides {
                let original = rig.nodes.clone();
                apply_document_pose(rig, overrides)?;
                let result = rig.skin_matrices(0.);
                let observed = editor_bone_frames(rig, &result);
                rig.nodes = original;
                (result, Some(std::sync::Arc::new(observed?)))
            } else {
                let pose = rig.skin_matrices(req.time);
                let frames = if editor_source == Some(EditorFrameSource::StaticPrepared) {
                    Some(Arc::new(editor_bone_frames(rig, &pose)?))
                } else {
                    None
                };
                (pose, frames)
            };
            if req.bones {
                let (segments, colors) = styles(rig, &pose, req.bone_opacity, mapping.as_ref())?;
                renderer
                    .set_skeleton_styled(&segments, &colors)
                    .map_err(|e| e.to_string())?;
            }
            renderer.set_skeleton_visible(req.bones);
            if let Some(c)=cloth{renderer.set_cloth_preview_frame(pose,&c.input).map_err(|e|e.to_string())?;}else if morph.is_none() {
                renderer.set_pose(pose).map_err(|e| e.to_string())?;
            }
            editor_bones
        };
        let (mut center, radius) = self.bounds.ok_or("Missing rig framing")?;
        if let Some(anchor) = req.camera_anchor {
            center = anchor;
        }
        let (sy, cy) = req.yaw.sin_cos();
        let (sp, cp) = req.pitch.sin_cos();
        let right = [cy, 0., -sy];
        let up = [-sy * sp, cp, -cy * sp];
        for k in 0..3 {
            center[k] += radius * (req.pan[0] * right[k] + req.pan[1] * up[k]);
        }
        let aspect = req.dimensions[0] as f32 / req.dimensions[1] as f32;
        // Preserve the original Workshop's narrow (15 degree) lens
        // from Generators.create_camera(), while fitting actual rig bounds.
        // A 45-degree lens changed the apparent perspective substantially.
        let fov = 15_f32.to_radians();
        let half_angle = if aspect < 1. {
            ((fov * 0.5).tan() * aspect).atan()
        } else {
            fov * 0.5
        };
        let base_fit_distance = radius / half_angle.sin() * 1.15;
        let distance = base_fit_distance * req.zoom;
        let cp = req.pitch.cos();
        let eye = [
            center[0] + distance * req.yaw.sin() * cp,
            center[1] + distance * req.pitch.sin(),
            center[2] + distance * req.yaw.cos() * cp,
        ];
        // The orbit's explicit up is valid even at the exact top/bottom
        // pole. No epsilon nudge or alternate hidden target is needed.
        let view = Mat4::look_at(eye, center, up).ok_or("Invalid viewport camera")?;
        let near = (radius * 0.001).max(0.001);
        // Include the original 180-unit floor, rather than clipping
        // it to the model's small bounding sphere at grazing angles.
        let far = (distance + radius * 8.).max(10000.);
        let projection = if req.orthographic {
            let v = radius * req.zoom * 1.35;
            Mat4::orthographic(-v * aspect, v * aspect, -v, v, near, far)
        } else {
            Mat4::perspective(fov, aspect, near, far)
        }
        .ok_or("Invalid projection")?;
        let view_projection = projection.multiply(view).to_array();
        renderer.set_view_proj(view_projection);
        renderer
            .set_camera_position(eye)
            .map_err(|e| e.to_string())?;
        if let Some(generation) = explicit_generation {
            if renderer.nonordinary_generation() != Some(generation) {
                return Err("Stale explicit viewport capture".into());
            }
        }
        let editor_frame = editor_source
            .filter(|_| editor_bones.is_some())
            .map(|source| EditorFrameReceipt {
                serial,
                source,
                requested: req.editor_view(),
                view_matrix: view.to_array(),
                projection_matrix: projection.to_array(),
                near,
                far,
            });
        let author_overlay = match overlay {
            Some(overlay) => {
                let receipt = editor_frame
                    .filter(|f| f.source == EditorFrameSource::AuthorDocument)
                    .ok_or("Author gizmo requires an actual evaluated author frame")?;
                let batch = crate::author_gizmo_viewport::build(
                    &overlay,
                    editor_bones
                        .as_deref()
                        .ok_or("Missing author gizmo bone frames")?,
                    receipt,
                    eye,
                    center,
                )?;
                let (vertices, spans) = batch.gpu_vertices()?;
                renderer
                    .set_gizmo_overlay(&vertices, &spans)
                    .map_err(|e| e.to_string())?;
                Some(Arc::new(batch))
            }
            None => {
                // In particular, changing tab/model or deselecting a bone
                // must never leak the previous author overlay to another route.
                renderer
                    .set_gizmo_overlay(&[], &[])
                    .map_err(|e| e.to_string())?;
                None
            }
        };
        let frame = renderer
            .capture_frame_premultiplied()
            .map_err(|e| e.to_string())?;
        let root_name = rig
            .joint_nodes
            .iter()
            .position(|node| {
                !rig.joint_nodes
                    .iter()
                    .any(|parent| rig.nodes[*parent].children.contains(node))
            })
            .and_then(|i| rig.joint_names.get(i).cloned());
        let track_count = rig.animation.as_ref().map(|a| {
            a.tracks
                .values()
                .map(|t| {
                    u32::from(t.rotations.is_some())
                        + u32::from(t.translations.is_some())
                        + u32::from(t.scales.is_some())
                })
                .sum()
        });
        let duration = rig.animation.as_ref().map(|a| a.duration);
        let observation = RenderObservation {
            meshes: u32::try_from(rig.mesh_count).map_err(|_| "Mesh count exceeds snapshot")?,
            vertices: rig.vertices.len(),
            triangles: rig.indices.len() / 3,
            bone_names: rig.joint_names.clone(),
            mapped_joint_slots: if req.bones {
                mapping.as_ref().map(MappingBoneStatus::slots)
            } else {
                None
            },
            rest: self.rest.clone().ok_or("No observed rest catalog")?,
            editor_frame,
            author_overlay,
            editor_bones,
            root_name,
            camera: eye,
            camera_target: center,
            base_fit_distance,
            grid: req.grid,
            bones: req.bones,
            wire: req.wire,
            view_projection,
            dimensions: [frame.info.width, frame.info.height],
            backend: renderer
                .backend()
                .ok_or("No initialized renderer backend")?,
            time: req.time,
            render_ms: started.elapsed().as_secs_f64() * 1000.,
            track_count,
            duration,
            geometry_uploads: self.geometry_uploads,
            clip_loads: self.clip_loads,
        };
        Ok((frame, observation))
    }
}

#[cfg(test)]
mod transport_tests {
    use super::{EditorFrameReceipt, EditorFrameSource, EditorFrameView, LatestReply};
    /// Exercise the exact Retarget import owner and real GTK renderer worker,
    /// not a synthetic rig or a standalone renderer-only test.
    #[test]
    #[ignore = "requires guarded Vulkan device"]
    fn actual_retarget_nonordinary_four_mode_viewport() {
        use super::{RenderRequest, RendererWorker};
        use crate::{catalog::Assets, retarget::NativeRetarget};
        use m2m_document::{AnimationProperty, EvaluatedValue};
        use m2m_fbx_transfer::editor_route::RetargetSkinMode;
        use m2m_rig_catalog::{PreviewTheme, SkeletonType};
        use std::path::Path;
        assert_eq!(std::env::var("M2M_QA_NONORDINARY_GPU").as_deref(), Ok("1"));
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let clips = assets
            .clips(SkeletonType::Human, PreviewTheme::Dark)
            .unwrap();
        let representative = clips.iter().find(|c| c.id == "Bow").unwrap();
        let fixture = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
        let mut worker = RendererWorker::default();
        for (i, (file, mode)) in [
            (
                "generic-skin-total-one.fbx",
                Some(RetargetSkinMode::TotalOne),
            ),
            (
                "generic-skin-additive-order.fbx",
                Some(RetargetSkinMode::AdditiveOrdered),
            ),
            (
                "generic-skin-dual-quaternion.fbx",
                Some(RetargetSkinMode::DualQuaternion),
            ),
            (
                "generic-skin-blend-dual-linear.fbx",
                Some(RetargetSkinMode::Blend),
            ),
            ("generic-textured-skin.fbx", None),
        ]
        .into_iter()
        .enumerate()
        {
            let path = fixture.join(file);
            let owner = NativeRetarget::open(&assets, &path, representative)
                .unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(owner.model.nonordinary_fbx().map(|a| a.mode()), mode);
            assert_eq!(owner.prepared.1.is_some(), mode.is_some());
            let mut req = RenderRequest {
                generation: (i * 10 + 1) as u64,
                model: path,
                clip: None,
                display: None,
                time: 0.,
                dimensions: [512, 512],
                yaw: 0.4,
                pitch: 0.6,
                zoom: 1.,
                pan: [0.; 2],
                camera_anchor: None,
                orthographic: true,
                grid: false,
                floor_rgb: 0x141926,
                grid_rgb: 0x40516a,
                bones: false,
                wire: false,
                light: 1.,
                bone_opacity: 0.5,
                overrides: None,
                prepared: Some(owner.prepared.clone()),
                props: Vec::new(),
            };
            let (rest, observed) = worker
                .render(req.clone(), req.generation, None, None, None)
                .unwrap_or_else(|e| panic!("{file} rest: {e}"));
            assert_eq!(observed.bone_names, owner.target.joint_names);
            assert_eq!(observed.geometry_uploads, i as u64 + 1);
            let coverage = rest
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] > 0)
                .count();
            assert!(coverage > 100, "{file}: empty rendered source");
            let bone = &owner.trusted.bones[1];
            let j = usize::from(bone.index);
            let mut position = owner.trusted.snapshot_local[j].position;
            position[0] += 0.08;
            req.generation += 1;
            req.overrides = Some(vec![EvaluatedValue {
                bone_id: bone.id.clone(),
                index: bone.index,
                property: AnimationProperty::Position,
                values: position.to_vec(),
            }]);
            let (posed, observed) = worker
                .render(req.clone(), req.generation, None, None, None)
                .unwrap_or_else(|e| panic!("{file} pose: {e}"));
            assert_eq!(observed.geometry_uploads, i as u64 + 1);
            let changed = rest
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(posed.rgba.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            assert!(changed > 10, "{file}: pose did not change actual pixels");
            let accepted = worker.renderer.as_ref().unwrap().nonordinary_generation();
            assert_eq!(accepted, mode.map(|_| req.generation * 2 + 1));
            if mode.is_some() {
                let mut invalid = req.clone();
                invalid.generation += 1;
                invalid.overrides.as_mut().unwrap()[0].bone_id = "wrong bone".into();
                assert!(worker
                    .render(invalid.clone(), invalid.generation, None, None, None)
                    .is_err());
                assert_eq!(
                    worker.renderer.as_ref().unwrap().nonordinary_generation(),
                    accepted
                );
            }
            req.generation += 2;
            req.overrides = None;
            let (again, observed) = worker
                .render(req.clone(), req.generation, None, None, None)
                .unwrap();
            assert_eq!(observed.geometry_uploads, i as u64 + 1);
            assert!(
                rest.rgba == again.rgba,
                "{file}: rest did not restore exact pixels"
            );
            eprintln!("{file}: mode={mode:?}, coverage={coverage}, pose pixel changes={changed}, one upload, exact rest restore");
        }
    }

    #[test]
    fn editor_receipt_rejects_stale_serial_camera_time_and_dimensions() {
        let expected = EditorFrameView {
            generation: 9,
            time: 0.25,
            dimensions: [1000, 800],
            yaw: 0.5,
            pitch: 0.15,
            zoom: 1.,
            pan: [0.; 2],
            camera_anchor: None,
            orthographic: false,
            bones: true,
        };
        let r = EditorFrameReceipt {
            serial: 23,
            source: EditorFrameSource::AuthorDocument,
            requested: expected,
            view_matrix: [0.; 16],
            projection_matrix: [0.; 16],
            near: 0.1,
            far: 100.,
        };
        assert!(r.matches(23, EditorFrameSource::AuthorDocument, expected));
        assert!(!r.matches(24, EditorFrameSource::AuthorDocument, expected));
        assert!(!r.matches(23, EditorFrameSource::StaticPrepared, expected));
        for other in [
            EditorFrameView {
                generation: 10,
                ..expected
            },
            EditorFrameView {
                time: 0.5,
                ..expected
            },
            EditorFrameView {
                dimensions: [1200, 800],
                ..expected
            },
            EditorFrameView {
                yaw: 0.6,
                ..expected
            },
            EditorFrameView {
                pan: [0.1, 0.2],
                ..expected
            },
            EditorFrameView {
                orthographic: true,
                ..expected
            },
        ] {
            assert!(!r.matches(23, EditorFrameSource::AuthorDocument, other));
        }
    }
    #[test]
    fn actual_static_create_and_author_pose_editor_frames() {
        use super::{apply_document_pose, editor_bone_frames, SkinnedRig};
        use crate::{
            author::AuthorDraft, catalog::Assets, import_scene::ImportedModel,
            rigging::RiggingDraft, rigging_edit::EditMode,
        };
        use m2m_document::AnimationProperty;
        use m2m_rig_catalog::SkeletonType;
        use std::path::Path;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        )
        .unwrap();
        let mut create = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
        create.begin_edit().unwrap();
        let joint = create
            .preview
            .joint_names
            .iter()
            .position(|v| v == "upperarm_l")
            .unwrap();
        let node = create.preview.joint_nodes[joint];
        let before =
            editor_bone_frames(&create.preview, &create.preview.skin_matrices(0.)).unwrap();
        let mut local = create.preview.nodes[node].translation.map(f64::from);
        local[0] += 0.01;
        create
            .edit_bone(joint, EditMode::Translate, &local)
            .unwrap();
        let actual =
            editor_bone_frames(&create.preview, &create.preview.skin_matrices(0.)).unwrap();
        assert_eq!(actual.len(), create.preview.joint_names.len());
        assert_eq!(
            actual[joint].local.position,
            local.map(|v| f64::from(v as f32))
        );
        assert_ne!(before[joint].world.0, actual[joint].world.0);
        let parent = actual[joint].parent_world.unwrap();
        let translation = parent.transform_point(actual[joint].local.position);
        for (i, v) in translation.iter().enumerate() {
            assert!((*v - actual[joint].world.0[9 + i]).abs() < 1e-5);
        }

        let mut author =
            AuthorDraft::create(&assets, SkeletonType::Human, "editor frame", 2.5).unwrap();
        let mut rig = SkinnedRig::load(&author.model, None).unwrap();
        let joint = rig
            .joint_names
            .iter()
            .position(|v| v == "upperarm_l")
            .unwrap();
        let bone = author.document().bones[joint].id.clone();
        let rest = rig.nodes[rig.joint_nodes[joint]].translation;
        let mut position = rest.map(f64::from);
        position[0] += 0.01;
        author
            .upsert(
                &bone,
                AnimationProperty::Position,
                0.5,
                position.to_vec(),
                None,
            )
            .unwrap();
        let before = editor_bone_frames(&rig, &rig.skin_matrices(0.)).unwrap();
        apply_document_pose(&mut rig, &author.sample(0.5).unwrap()).unwrap();
        let actual = editor_bone_frames(&rig, &rig.skin_matrices(0.)).unwrap();
        assert_eq!(actual.len(), author.document().bones.len());
        assert_eq!(
            actual[joint].local.position,
            position.map(|v| f64::from(v as f32))
        );
        assert_ne!(before[joint].world.0, actual[joint].world.0);
    }

    #[test]
    #[ignore = "requires actual Vulkan GPU; explicitly gated by Blood"]
    fn actual_prepared_editor_worker_receipt_tracks_same_generation_camera() {
        use super::{NativeRig, RenderReply, RenderRequest, ViewportWorker};
        use crate::{
            app_state::{Observations, PageObservation},
            catalog::Assets,
            import_scene::ImportedModel,
            rigging::RiggingDraft,
        };
        use m2m_rig_catalog::SkeletonType;
        use std::{
            path::Path,
            time::{Duration, Instant},
        };
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        )
        .unwrap();
        let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
        draft.begin_edit().unwrap();
        let worker = ViewportWorker::spawn_editor(EditorFrameSource::StaticPrepared);
        let mut request = RenderRequest {
            generation: 1,
            model: draft.model.preview_path().to_path_buf(),
            clip: None,
            display: None,
            time: 0.,
            dimensions: [256, 256],
            yaw: 0.35,
            pitch: 0.15,
            zoom: 1.,
            pan: [0.; 2],
            camera_anchor: None,
            orthographic: false,
            grid: false,
            floor_rgb: 0x191d29,
            grid_rgb: 0x353c4b,
            bones: true,
            wire: false,
            light: 10.,
            bone_opacity: 0.4,
            overrides: None,
            prepared: Some(NativeRig::new(draft.preview.clone())),
            props: vec![],
        };
        let mut previous = None;
        let observations = Observations::default();
        for orthographic in [false, true] {
            request.orthographic = orthographic;
            let deadline = Instant::now() + Duration::from_secs(8);
            while !worker.request(request.clone()) {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
            let serial = worker.latest_requested_serial();
            observations.editor_pending("Use Your Model", Some(serial));
            assert!(observations
                .editor_frame(
                    "Use Your Model",
                    EditorFrameSource::StaticPrepared,
                    request.editor_view()
                )
                .is_none());
            loop {
                assert!(Instant::now() < deadline);
                match worker.latest() {
                    Some(RenderReply::Frame(g, frame, obs)) if g == request.generation => {
                        let stamp = obs.editor_frame.unwrap();
                        assert!(stamp.matches(
                            serial,
                            EditorFrameSource::StaticPrepared,
                            request.editor_view()
                        ));
                        assert_eq!(frame.info.width, request.dimensions[0]);
                        assert_eq!(obs.dimensions, request.dimensions);
                        assert_eq!(
                            obs.editor_bones.as_ref().unwrap().len(),
                            draft.preview.joint_count()
                        );
                        if let Some(old) = previous {
                            assert!(!stamp.matches(
                                old,
                                EditorFrameSource::StaticPrepared,
                                request.editor_view()
                            ));
                        }
                        observations.accept(
                            "Use Your Model",
                            PageObservation {
                                render: *obs,
                                process_step: "edit-skeleton".into(),
                                skeleton_type: "human".into(),
                                catalog_rig: None,
                                active_animation: None,
                                active_track_count: None,
                                active_duration: None,
                            },
                        );
                        assert!(observations
                            .editor_frame(
                                "Use Your Model",
                                EditorFrameSource::StaticPrepared,
                                request.editor_view()
                            )
                            .is_some());
                        observations.editor_pending("Use Your Model", None);
                        assert!(observations
                            .editor_frame(
                                "Use Your Model",
                                EditorFrameSource::StaticPrepared,
                                request.editor_view()
                            )
                            .is_none());
                        previous = Some(serial);
                        break;
                    }
                    Some(RenderReply::Error(_, e)) => panic!("{e}"),
                    _ => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        }
        worker.shutdown().unwrap();
    }

    #[test]
    fn final_paused_seek_reply_overwrites_stale_frame_without_extra_requests() {
        let slot = LatestReply::new();
        slot.publish((101, 0.2f32));
        slot.publish((102, 1.25f32));
        assert_eq!(slot.take(), Some((102, 1.25)));
        assert_eq!(slot.take(), None);
    }
}

#[cfg(test)]
mod dynamic_morph_worker_tests {
    use super::*;
    #[test]
    #[ignore = "actual native GTK viewport worker and Vulkan animated source"]
    fn actual_native_worker_keeps_dynamic_morph_geometry_resident() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../m2m-fbx-transfer/tests/fixtures/skinned-combined-morph.glb");
        let bytes = std::fs::read(&path).unwrap();
        let prepared = NativeRig::for_animated_morph(&bytes).unwrap();
        let mut worker = RendererWorker::default();
        let mut req = RenderRequest {
            generation: 1,
            model: path,
            clip: None,
            display: None,
            time: 0.,
            dimensions: [512, 512],
            yaw: 0.35,
            pitch: 0.20,
            zoom: 1.,
            pan: [0.; 2],
            camera_anchor: None,
            orthographic: false,
            grid: true,
            floor_rgb: 0x191d29,
            grid_rgb: 0x353c4b,
            bones: true,
            wire: false,
            light: 10.,
            bone_opacity: 0.4,
            overrides: None,
            prepared: Some(prepared),
            props: vec![],
        };
        let (initial, _) = worker.render(req.clone(), 1, None, None, None).unwrap();
        req.time = 0.5;
        let (mid, _) = worker.render(req.clone(), 2, None, None, None).unwrap();
        assert_ne!(initial.rgba, mid.rgba);
        let (repeat, _) = worker.render(req.clone(), 3, None, None, None).unwrap();
        assert_eq!(mid.rgba, repeat.rgba);
        assert_eq!(worker.geometry_uploads, 1);
        req.yaw += 0.1;
        let (camera, _) = worker.render(req, 4, None, None, None).unwrap();
        assert_ne!(mid.rgba, camera.rgba);
        assert_eq!(worker.geometry_uploads, 1);
    }
}

#[cfg(test)]
mod mapping_overlay_tests {
    use super::*;

    #[test]
    fn mapping_overlay_uses_actual_target_slots_not_bone_name_or_parent_category() {
        let bytes = include_bytes!("../../../native-assets/assets/human/model.glb");
        let rig = SkinnedRig::load_bytes(bytes, None).unwrap();
        let n = rig.joint_nodes.len();
        let mut origins = vec![[0.; 3]; n];
        for (i, p) in origins.iter_mut().enumerate() {
            *p = [i as f32, 0., 0.];
        }
        let child = rig
            .joint_nodes
            .iter()
            .enumerate()
            .find_map(|(i, &node)| {
                rig.joint_nodes
                    .iter()
                    .any(|&parent| rig.nodes[parent].children.contains(&node))
                    .then_some(i)
            })
            .expect("fixture has actual joint edge");
        let mapped = MappingBoneStatus::new(&rig, [child], false).unwrap();
        let (_, colors) = styles_from_origins(&rig, &origins, 0.5, Some(&mapped)).unwrap();
        let (_, red) = styles_from_origins(
            &rig,
            &origins,
            0.5,
            Some(&MappingBoneStatus::new(&rig, [], false).unwrap()),
        )
        .unwrap();
        assert_eq!(colors.len(), red.len());
        let diff = colors
            .as_chunks::<5>()
            .0
            .iter()
            .zip(red.as_chunks::<5>().0.iter())
            .filter(|(a, b)| a != b)
            .collect::<Vec<_>>();
        assert_eq!(diff.len(), 1);
        assert_eq!(
            diff[0].0,
            &[to_linear(0x0e), to_linear(0x97), to_linear(0x47), 0.5, 0.1]
        );
        assert_eq!(diff[0].1, &[1., 0., 0., 0.5, 0.1]);
        assert_eq!(mapped.slots(), vec![child]);
        assert!(MappingBoneStatus::new(&rig, [child, child], false).is_err());
        assert!(MappingBoneStatus::new(&rig, [n], false).is_err());
        let mut stale = mapped.clone();
        stale.joint_names[child].push_str(" stale");
        assert!(styles_from_origins(&rig, &origins, 0.5, Some(&stale)).is_err());
        let implicit = MappingBoneStatus::new(&rig, [], true).unwrap();
        assert_eq!(implicit.slots(), (0..n).collect::<Vec<_>>());
    }

    #[test]
    #[ignore = "actual private Vulkan rendering; source file supplied explicitly"]
    fn actual_retarget_mapping_colors_follow_manual_pair_in_native_worker() {
        use crate::{catalog::Assets, retarget::NativeRetarget};
        use m2m_rig_catalog::{PreviewTheme, SkeletonType};
        let path = PathBuf::from(
            std::env::var_os("M2M_MAPPING_COLOR_MODEL").expect("explicit source model"),
        );
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let clips = assets
            .clips(SkeletonType::Human, PreviewTheme::Dark)
            .unwrap();
        let clip = clips.iter().find(|c| c.id == "Bow").unwrap();
        let mut owner = NativeRetarget::open(&assets, &path, clip).unwrap();
        owner.clear_pairs();
        let mut req = RenderRequest {
            generation: 1,
            model: path,
            clip: None,
            display: None,
            time: 0.,
            dimensions: [512, 512],
            yaw: 0.2,
            pitch: 0.1,
            zoom: 1.,
            pan: [0.; 2],
            camera_anchor: None,
            orthographic: true,
            grid: false,
            floor_rgb: 0x141926,
            grid_rgb: 0x40516a,
            bones: true,
            wire: false,
            light: 1.,
            bone_opacity: 0.8,
            overrides: None,
            prepared: Some(owner.prepared.clone()),
            props: vec![],
        };
        let mut worker = RendererWorker::default();
        let (before, before_obs) = worker
            .render(
                req.clone(),
                1,
                None,
                None,
                Some(MappingBoneStatus::new(&owner.target, [], false).unwrap()),
            )
            .unwrap();
        assert_eq!(before_obs.mapped_joint_slots, Some(vec![]));
        let child = owner
            .target
            .joint_nodes
            .iter()
            .enumerate()
            .find_map(|(i, &node)| {
                owner
                    .target
                    .joint_nodes
                    .iter()
                    .position(|&p| owner.target.nodes[p].children.contains(&node))
                    .filter(|&p| {
                        owner.target.nodes[owner.target.joint_nodes[p]].translation
                            != owner.target.nodes[node].translation
                    })
                    .map(|_| i)
            })
            .expect("nonroot target");
        owner.set_pair(child as u32, 0).unwrap();
        req.generation = 2;
        let status = MappingBoneStatus::new(
            &owner.target,
            owner.mapping.report.pairs.iter().map(|p| p.target as usize),
            false,
        )
        .unwrap();
        let (after, after_obs) = worker
            .render(req.clone(), 2, None, None, Some(status))
            .unwrap();
        assert_eq!(after_obs.mapped_joint_slots, Some(vec![child]));
        assert_eq!(before_obs.geometry_uploads, after_obs.geometry_uploads);
        assert_ne!(
            before.rgba, after.rgba,
            "actual assigned joint color must change visible pixels"
        );
        owner.remove_pair(child as u32);
        let (cleared, cleared_obs) = worker
            .render(
                req,
                3,
                None,
                None,
                Some(MappingBoneStatus::new(&owner.target, [], false).unwrap()),
            )
            .unwrap();
        assert_eq!(cleared_obs.mapped_joint_slots, Some(vec![]));
        assert_eq!(before.rgba, cleared.rgba);
    }
}


#[cfg(test)]
mod latest_request_transport_tests {
    use super::*;

    #[test]
    fn explore_busy_worker_consumes_newest_pending_camera_only() {
        let (tx, rx) = latest_request_channel();
        assert!(tx.submit(1_u32));
        assert_eq!(rx.recv(), Some(1));
        // Simulate one in-flight render; no receiver runs during this burst.
        for n in 2..=100 {
            assert!(tx.submit(n));
        }
        // Unlike a full FIFO, no stale intermediate camera remains pending.
        assert_eq!(rx.recv(), Some(100));
        assert!(tx.submit(101));
        assert_eq!(rx.recv(), Some(101));
        drop(tx);
        assert_eq!(rx.recv(), None);
    }

    #[test]
    fn explore_latest_transport_disconnect_and_redundant_wake_do_not_repeat() {
        let (tx, rx) = latest_request_channel::<u32>();
        // An extra wake is possible when a producer races token receipt.
        assert!(tx.wake.try_send(()).is_ok());
        assert!(tx.submit(9));
        assert_eq!(rx.recv(), Some(9));
        assert!(tx.wake.try_send(()).is_ok());
        drop(tx);
        assert_eq!(rx.recv(), None);
        let (tx, rx) = latest_request_channel::<u32>();
        drop(rx);
        assert!(!tx.submit(10));
    }
}
