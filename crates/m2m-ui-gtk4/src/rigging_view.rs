//! Native Use Your Model page, with actual user-selected file ingress,
//! reference-skeleton fitting, Rust bind solver and explicit geometry/skin
//! export. Background work produces immutable results before UI publication.
use crate::{
    catalog::Assets,
    import_scene::ImportedModel,
    rigging::{validate_template_scale, ModelTransform, RiggingDraft},
    rigging_edit::EditMode,
    rigging_weights::{BrushPath, BrushSurface, Dab, Mode as WeightMode},
    viewport::{
        EditorFrameSource, EditorFrameView, NativeRig, RenderReply, RenderRequest, ViewportWorker,
    },
};
use crate::{managed_incoming::ManagedIncoming, mcp::NativeDispatch as D, remix_core::PrivateClip};
use gtk::{gdk, glib, prelude::*};
#[path = "rigging_drag.rs"]
pub(crate) mod rigging_drag;
#[path = "rigging_seed_ui.rs"]
mod seed_ui;
#[path = "rigging_branch_review.rs"]
mod branch_review;
#[path = "rigging_candidate_ui.rs"]
mod candidate_ui;
use m2m_document::rigging_branch_wire::{Action as BranchAction, Intent as BranchIntent, Request as BranchRequest};
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PastedBranchIntent {
    expected_review_token: String,
    intent: Option<BranchIntent>,
    intents: Option<Vec<BranchIntent>>,
}
use m2m_rig_catalog::{HandSkeletonType, SkeletonType};
use mesh2motion_rust_fork_desktop_mcp::{
    AuthoringErrorCode as E, AuthoringOperation as Op, AuthoringRequest,
};
use serde_json::{json, Value};
use std::sync::mpsc::SyncSender;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{mpsc::sync_channel, Arc},
};
#[derive(Clone)]
struct WeightTestPlayback {
    clip: m2m_rig_catalog::RigAnimation,
    animation: Arc<mesh2motion_rust_fork_desktop_wgpu_renderer::Animation>,
    time: f32,
    playing: bool,
}
#[derive(Clone)]
struct PrebindWeights {
    draft: RiggingDraft,
    signature: String,
    visible: bool,
}
#[derive(Clone)]
struct GeometryReview {
    source_generation: String,
    suggestions: Arc<crate::rigging::GeometrySuggestions>,
    /// Original draft remains the current authority; this candidate has one
    /// private undo snapshot and is only rendered until explicit acceptance.
    preview: Option<(usize, RiggingDraft)>,
}
impl GeometryReview {
    fn proposal(
        &self,
        index: usize,
    ) -> Result<&[m2m_scene::auto_rig_centerline::JointProposal], String> {
        let report = self
            .suggestions
            .report
            .as_ref()
            .map_err(|e| format!("Geometry proposal refused: {e:?}"))?;
        let rows = report
            .chains
            .get(index)
            .ok_or("Choose exact reviewed chain")?
            .result
            .as_ref()
            .map_err(|e| format!("Chain refused: {e:?}"))?;
        if rows.iter().all(|r| r.displacement <= 1e-6) {
            return Err("This path is already centred; nothing to apply".into());
        }
        Ok(rows)
    }
    fn labels(&self, draft: &RiggingDraft) -> Vec<String> {
        self.suggestions
            .paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = |j: usize| {
                    draft
                        .preview
                        .joint_names
                        .get(j)
                        .map(String::as_str)
                        .unwrap_or("Unknown joint")
                };
                let from = path
                    .joints
                    .first()
                    .copied()
                    .map(name)
                    .unwrap_or("Empty path");
                let to = path
                    .joints
                    .last()
                    .copied()
                    .map(name)
                    .unwrap_or("Empty path");
                let status = match self.proposal(i) {
                    Ok(rows) => format!("{} candidate joints", rows.len()),
                    Err(e) => e,
                };
                format!("{from} → {to} · {status}")
            })
            .collect()
    }
    fn value(&self, draft: &RiggingDraft) -> Value {
        let labels = self.labels(draft);
        let rows=self.suggestions.paths.iter().enumerate().map(|(i,p)|{
            let proposal=self.proposal(i);
            let mut v=json!({"index":i,"label":labels[i],"joint_indices":p.joints,"eligible":proposal.is_ok()});
            match proposal {Ok(r)=>{v["candidate_count"]=json!(r.len());v["max_displacement_m"]=json!(r.iter().map(|j|j.displacement).fold(0.,f64::max));},Err(e)=>{v["reason"]=json!(e);}}
            v
        }).collect::<Vec<_>>();
        let preview_positions=self.preview.as_ref().and_then(|(i,_)|self.proposal(*i).ok()).map(|r|r.iter().map(|j|json!({"index":j.joint,"original":j.original,"proposed":j.proposed,"displacement_m":j.displacement,"half_widths_m":j.half_widths,"residual_fraction":j.max_center_residual_fraction})).collect::<Vec<_>>());
        json!({"source_generation":self.source_generation,"chain_count":rows.len(),"chains":rows,"preview_chain":self.preview.as_ref().map(|(i,_)|*i),"preview_positions":preview_positions,"global_refusal":self.suggestions.report.as_ref().err().map(|e|format!("{e:?}")),"applied":false})
    }
}
#[derive(Clone)]
struct Candidate {
    draft: RiggingDraft,
    name: String,
    sha: Option<String>,
    weight_test: Option<WeightTestPlayback>,
    last_weight_test: Option<String>,
    prebind: Option<PrebindWeights>,
    geometry_review: Option<GeometryReview>,
    branch_review: Option<branch_review::BranchHost>,
}
impl Candidate {
    fn has_prebind_preview(&self) -> bool {
        !self.draft.bound
            && self.draft.editor.is_some()
            && self.prebind.as_ref().is_some_and(|p| p.visible)
    }
    // The paint snapshot is retained across skeleton/geometry edits. Its old
    // geometry must never be shown or edited until a new weighting is staged.
    fn hide_prebind(&mut self) {
        if let Some(prebind) = &mut self.prebind {
            prebind.visible = false;
        }
    }
    fn has_retained_prebind(&self) -> bool {
        !self.draft.bound && self.prebind.as_ref()
            .and_then(|p| p.draft.weight_editor.as_ref())
            .is_some_and(|w| w.painted_count() > 0 || w.can_undo() || w.can_redo())
    }
    fn discard_prebind(&mut self) -> Result<(), String> {
        if self.draft.bound || self.has_prebind_preview() || !self.has_retained_prebind() {
            return Err("Switch to Textured before discarding retained pre-bind edits".into());
        }
        self.prebind = None;
        Ok(())
    }
    fn paint_draft(&self) -> Option<&RiggingDraft> {
        if self.draft.weight_editor.is_some() {
            Some(&self.draft)
        } else {
            self.prebind
                .as_ref()
                .filter(|p| p.visible)
                .map(|p| &p.draft)
        }
    }
    fn paint_draft_mut(&mut self) -> Option<&mut RiggingDraft> {
        if self.draft.weight_editor.is_some() {
            Some(&mut self.draft)
        } else {
            self.prebind
                .as_mut()
                .filter(|p| p.visible)
                .map(|p| &mut p.draft)
        }
    }
    fn refresh_prebind(&mut self) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        let rig = &self.draft.preview;
        let mut h = Sha256::new();
        for n in &rig.nodes {
            h.update(n.name.as_bytes());
            h.update([0]);
            for v in n.translation.into_iter().chain(n.rotation).chain(n.scale) {
                h.update(v.to_le_bytes());
            }
            for &child in &n.children {
                h.update(child.to_le_bytes());
            }
            h.update([0xff]);
        }
        for m in &rig.inverse_bind {
            for v in m.to_array() {
                h.update(v.to_le_bytes());
            }
        }
        for v in &rig.vertices {
            for x in v.position {
                h.update(x.to_le_bytes());
            }
        }
        for &i in &rig.indices {
            h.update(i.to_le_bytes());
        }
        let signature = h
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if self
            .prebind
            .as_ref()
            .is_some_and(|p| p.signature == signature)
        {
            return Ok(());
        }
        let mut next = self.draft.clone();
        next.bind_with_weights(true)?;
        if let Some(old) = &self.prebind {
            if let Some(old_editor) = &old.draft.weight_editor {
                if old_editor.painted_count() > 0 || old_editor.can_undo() || old_editor.can_redo()
                {
                    let new = old_editor.rebase_onto(
                        &old.draft.preview,
                        &mut next.preview,
                        &next.tracking_name,
                    )?;
                    next.weight_editor = Some(new);
                }
            }
        }
        self.prebind = Some(PrebindWeights {
            draft: next,
            signature,
            visible: self.has_prebind_preview(),
        });
        Ok(())
    }
}
fn prepared_candidate(candidate: &Candidate, mirror: bool) -> Result<NativeRig, String> {
    let draft = &candidate.draft;
    let rig = if let Some(branch) = candidate.branch_review.as_ref().and_then(branch_review::BranchHost::visible) {
        branch.clone()
    } else if let Some((_, preview)) = candidate
        .geometry_review
        .as_ref()
        .and_then(|r| r.preview.as_ref())
    {
        preview.preview.clone()
    } else if let Some(prebind) = candidate.prebind.as_ref().filter(|p| p.visible) {
        crate::rigging_weights::dominant_preview(&prebind.draft.preview)?
    } else if let Some(test) = &candidate.weight_test {
        let mut rig = draft.preview.clone();
        rig.animation = Some(test.animation.as_ref().clone());
        rig
    } else if let Some(editor) = &draft.weight_editor {
        crate::rigging_weights::heat_preview(&draft.preview, editor.selected, mirror)?
    } else {
        draft.preview.clone()
    };
    Ok(NativeRig::new(rig))
}
fn resolve_weight_test(
    assets: &Assets,
    candidate: &Candidate,
    id: Option<&str>,
) -> Result<m2m_rig_catalog::RigAnimation, String> {
    if candidate.draft.weight_editor.is_none() {
        return Err("Open the bound weight editor first".into());
    }
    let list = assets.weight_test_animations(candidate.draft.family);
    if let Some(id) = id.or(candidate.last_weight_test.as_deref()) {
        list.into_iter()
            .find(|c| c.file == id)
            .ok_or("Unknown exact weight test animation ID".into())
    } else {
        list.into_iter()
            .next()
            .ok_or("No test animations for this rig".into())
    }
}
struct BrushGesture {
    frame: crate::app_state::PageObservation,
    origin: [f64; 2],
    size: [f64; 2],
    revision: u64,
    points: Vec<[f64; 2]>,
    joint: usize,
    strength: f64,
    radius: f64,
    mode: WeightMode,
    mirror: bool,
    overflow: bool,
}
impl BrushGesture {
    fn sample(&mut self, dx: f64, dy: f64) {
        let p = [
            (self.origin[0] + dx) / self.size[0],
            (self.origin[1] + dy) / self.size[1],
        ];
        if self.points.last() == Some(&p) {
            return;
        }
        if self.points.len() >= 512 || p.iter().any(|v| !v.is_finite()) {
            self.overflow = true;
            return;
        }
        self.points.push(p);
    }
}
enum WorkKind {
    Import(crate::file_access::InputFiles, SkeletonType, bool),
    Managed(PrivateClip, String, String, SkeletonType, bool),
    Reference(String, SkeletonType),
    Refit(
        Candidate,
        SkeletonType,
        Option<f64>,
        Option<HandSkeletonType>,
        bool,
    ),
    AutoFitTemplate(Candidate),
    Branch(Candidate, u64, BranchRequest),
    BranchSupport(Candidate, candidate_ui::SupportSelection, String),
    BranchCandidatePreview(Candidate, candidate_ui::PreviewSelection, String),
    SuggestGeometry(Candidate),
    PreviewGeometry(Candidate, usize),
    AcceptGeometry(Candidate),
    CancelGeometry(Candidate),
    BeginEdit(Candidate),
    ReturnAlignment(Candidate),
    ReturnEdit(Candidate),
    EditBone(Candidate, usize, EditMode, Vec<f64>),
    EditHistory(Candidate, bool),
    Transform(Candidate, ModelTransform),
    Bind(Candidate, bool),
    Paint(Candidate, usize, Vec<Dab>, f64, WeightMode, bool),
    Brush(Candidate, Box<BrushGesture>),
    PaintHistory(Candidate, bool),
    ResetWeights(Candidate),
    FinishWeights(Candidate),
    WeightTest(Candidate,Option<m2m_rig_catalog::RigAnimation>),
    WeightPreview(Candidate,bool),
    DiscardPrebind(Candidate),
}
struct Work {
    job: u64,
    kind: WorkKind,
}
struct Reply {
    job: u64,
    result: Result<Candidate, String>,
    branch_error_code: Option<E>,
}
fn geometry_work(
    candidate: &Candidate,
    request: &m2m_document::rigging_geometry_wire::Request,
) -> Result<WorkKind, (E, String)> {
    use m2m_document::rigging_geometry_wire::Action;
    let conflict = |s: &str| (E::SessionConflict, s.to_owned());
    let review = candidate.geometry_review.as_ref();
    match request.action {
        Action::AutoFitTemplate => {
            if review.is_some() || candidate.draft.bound || candidate.draft.editor.is_some() {
                return Err(conflict("Reference auto-fit requires idle Load Skeleton"));
            }
            Ok(WorkKind::AutoFitTemplate(candidate.clone()))
        }
        Action::SuggestGeometry => {
            if review.is_some() || candidate.draft.bound || candidate.draft.editor.is_none()
                || candidate.has_prebind_preview()
            {
                return Err(conflict("Geometry suggestions require unbound Textured Edit Skeleton without an active review"));
            }
            Ok(WorkKind::SuggestGeometry(candidate.clone()))
        }
        Action::PreviewChain | Action::AcceptChain | Action::CancelReview => {
            let review = review.ok_or_else(|| conflict("No active geometry review"))?;
            if request.expected_source_generation.as_deref() != Some(review.source_generation.as_str()) {
                return Err((E::StaleRevision, "Read the current geometry source generation first".into()));
            }
            if request.action == Action::CancelReview {
                return Ok(WorkKind::CancelGeometry(candidate.clone()));
            }
            let selection = request.selection.as_ref().ok_or((E::BadRequest, "Exact ordered chain selection required".into()))?;
            let path = review.suggestions.paths.get(selection.chain_index)
                .ok_or((E::BadRequest, "Unknown exact chain index".into()))?;
            if path.joints != selection.joint_indices {
                return Err((E::StaleRevision, "Ordered chain membership differs from the current review".into()));
            }
            review.proposal(selection.chain_index).map_err(|e| (E::InvalidDocument, e))?;
            if request.action == Action::PreviewChain {
                Ok(WorkKind::PreviewGeometry(candidate.clone(), selection.chain_index))
            } else {
                if review.preview.as_ref().map(|(i, _)| *i) != Some(selection.chain_index) {
                    return Err(conflict("Preview this exact complete chain before accepting"));
                }
                Ok(WorkKind::AcceptGeometry(candidate.clone()))
            }
        }
    }
}

fn branch_work(candidate:&Candidate, revision:u64, request:BranchRequest)->Result<WorkKind,(E,String)> {
    request.validate().map_err(|e|(E::BadRequest,e.into()))?;
    if candidate.draft.bound || candidate.draft.editor.is_none() ||
        candidate.geometry_review.is_some() || candidate.prebind.is_some() || candidate.weight_test.is_some() {
        return Err((E::SessionConflict,"Reviewed topology requires idle unbound Edit Skeleton with no geometry or retained weight review".into()));
    }
    match (request.action,candidate.branch_review.as_ref()) {
        (BranchAction::Open,None)=>{},
        (BranchAction::Open,Some(_))=>return Err((E::SessionConflict,"Complete or cancel the existing branch review first".into())),
        (_,Some(r))=>{
            if request.expected_review_token.as_deref()!=Some(r.token()) ||
                (matches!(request.action,BranchAction::Accept|BranchAction::Undo|BranchAction::Redo)
                    && request.expected_proposal_token.as_deref()!=r.proposal_token()) {
                return Err((E::StaleRevision,"Read exact current reviewed branch and proposal tokens".into()));
            }
        },
        _=>return Err((E::SessionConflict,"Open branch review before supplying an explicit intent".into())),
    }
    Ok(WorkKind::Branch(candidate.clone(),revision,request))
}

/// Native action classification for the additive sealed-candidate MCP wire.
/// The outer dispatcher already enforces fresh state and idle interaction;
/// repeat all exact opened source identity checks before any worker queue.
fn candidate_wire_context(
    before: &Value,
    bones: bool,
    request: &m2m_document::rigging_candidate_wire::Request,
) -> Result<(), (E, String)> {
    use m2m_document::rigging_candidate_wire::Action;
    request.validate().map_err(|e|(E::BadRequest,e.into()))?;
    if before["state_token"].as_str()!=Some(request.expected_state_token.as_str()) {
        return Err((E::StaleRevision,"Read actual native rigging state first".into()));
    }
    let review=&before["branch_review"];
    if review.is_null() {
        return Err((E::SessionConflict,"Open branch review before selecting a support or sealed candidate".into()));
    }
    if review["review_token"].as_str()!=Some(request.expected_review_token.as_str())
        || review["geometry_generation"].as_str()!=Some(request.expected_source_generation.as_str())
        || review["source_revision"].as_u64()!=Some(request.expected_source_revision) {
        return Err((E::StaleRevision,"Read exact current opened review token, source generation and source revision".into()));
    }
    let phase=review["phase"].as_str();
    match request.action {
        Action::ReviewSupport if phase!=Some("open") => {
            Err((E::SessionConflict,"Resolve current branch preview before changing support".into()))
        }
        Action::PreviewCandidate if !matches!(phase,Some("open"|"preview")) || !bones => {
            Err((E::SessionConflict,"Enable Bones and open/preview the exact branch review first".into()))
        }
        _=>Ok(())
    }
}
fn candidate_wire_work(
    candidate:&Candidate,
    before:&Value,
    bones:bool,
    request:m2m_document::rigging_candidate_wire::Request,
)->Result<WorkKind,(E,String)> {
    use m2m_document::rigging_candidate_wire::Action;
    candidate_wire_context(before,bones,&request)?;
    let Some(review)=candidate.branch_review.as_ref()else{
        return Err((E::SessionConflict,"No opened native branch review".into()));
    };
    if review.token()!=request.expected_review_token {
        return Err((E::StaleRevision,"Current BranchHost review differs from the selection".into()));
    }
    if candidate.draft.bound || candidate.draft.editor.is_none()
        || candidate.geometry_review.is_some() || candidate.prebind.is_some()
        || candidate.weight_test.is_some() {
        return Err((E::SessionConflict,"Candidate selection requires idle unbound Edit Skeleton".into()));
    }
    let m2m_document::rigging_candidate_wire::Request {
        expected_state_token,expected_review_token,expected_source_generation,
        action,support_identifier,preview,..} = request;
    // The existing worker-owned BranchHost resolves admitted support/path,
    // checks sealed digest & donor and runs the same native transition as GTK.
    match action {
        Action::ReviewSupport=>Ok(WorkKind::BranchSupport(candidate.clone(),candidate_ui::SupportSelection{
            review_token:expected_review_token,source_generation:expected_source_generation,support_identifier,
        },expected_state_token)),
        Action::PreviewCandidate=>{
            let p=preview.ok_or((E::BadRequest,"Exact sealed preview selection required".into()))?;
            Ok(WorkKind::BranchCandidatePreview(candidate.clone(),candidate_ui::PreviewSelection{
                review_token:expected_review_token,source_generation:expected_source_generation,support_identifier,
                candidate_digest:p.candidate_digest,donor_slot:p.donor_slot,donor_bone_id:p.donor_bone_id,policy:p.policy,
            },expected_state_token))
        }
    }
}

struct State {
    current: Option<Candidate>,
    staged: Option<Candidate>,
    rollback: Option<Option<Candidate>>,
    prepared: Option<NativeRig>,
    path: Option<PathBuf>,
    generation: u64,
    revision: u64,
    job: u64,
    accepted_job: Option<u64>,
    error: Option<(u64, String)>,
    branch_error_code: Option<(u64, E)>,
    pending: bool,
    cancelled: bool,
    remote: bool,
    dialog_open: bool,
    seed_modal_open: bool,
    last_import_dir: Option<PathBuf>,
    pointer_edit: bool,
    drag_preview: Option<Vec<m2m_document::EvaluatedValue>>,
    family: SkeletonType,
    clock: std::time::Instant,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    camera_anchor: Option<[f32; 3]>,
    viewport_error: Option<(u64, String)>,
    orthographic: bool,
    bones: bool,
    wire: bool,
    weight_mirror: bool,
}
impl State {
    fn queue(
        &mut self,
        tx: &SyncSender<Work>,
        kind: WorkKind,
        remote: bool,
    ) -> Result<u64, String> {
        if self.current.as_ref().is_some_and(|c| c.branch_review.is_some())
            && !matches!(&kind,WorkKind::Branch(..)|WorkKind::BranchSupport(..)|WorkKind::BranchCandidatePreview(..)) {
            return Err("Undo/cancel the reviewed branch workspace before changing the stock template".into());
        }
        if self
            .current
            .as_ref()
            .is_some_and(|c| c.geometry_review.is_some())
            && !matches!(
                &kind,
                WorkKind::PreviewGeometry(..)
                    | WorkKind::AcceptGeometry(..)
                    | WorkKind::CancelGeometry(..)
                    | WorkKind::Import(..)
                    | WorkKind::Managed(..)
                    | WorkKind::Reference(..)
            )
        {
            return Err("Accept or cancel private geometry joint review first".into());
        }
        if self.pending || self.dialog_open || self.rollback.is_some() || self.pointer_edit {
            return Err("Rigging operation already active".into());
        }
        let job = self.job.wrapping_add(1);
        tx.try_send(Work { job, kind })
            .map_err(|_| "Native rigging worker unavailable".to_string())?;
        self.job = job;
        self.error = None;
        self.branch_error_code = None;
        self.pending = true;
        self.cancelled = false;
        self.remote = remote;
        self.accepted_job = None;
        Ok(job)
    }
    fn discard_model(&mut self) {
        self.current = None;
        self.error = None;
        self.branch_error_code = None;
        self.accepted_job = None;
        self.revision = self.revision.wrapping_add(1);
        self.restore_preview();
    }
    fn restore_preview(&mut self) {
        self.staged = None;
        self.generation = self.generation.wrapping_add(1);
        self.prepared = match self.current.as_ref().map(|d|prepared_candidate(d,self.weight_mirror)).transpose() {
            Ok(prepared)=>prepared,
            Err(e)=>{self.error=Some((self.job,e));None}
        };
        self.path = self
            .current
            .as_ref()
            .map(|d| d.draft.model.preview_path().to_path_buf());
        if let Some(d) = &self.current {
            self.family = d.draft.family;
        }
    }
    fn cancel(&mut self, job: u64) {
        if self.job != job {
            return;
        }
        if let Some(old) = self.rollback.take() {
            self.current = old;
            self.revision = self.revision.wrapping_add(1);
            self.restore_preview();
            self.pending = false;
        } else if self.staged.is_some() {
            self.restore_preview();
            self.pending = false;
        } else if self.pending {
            self.cancelled = true;
        }
        self.accepted_job = None;
    }
    fn failed(&mut self, job: u64, e: String) {
        if self.staged.is_some() {
            self.restore_preview();
        }
        self.pending = false;
        self.error = Some((job, e));
        self.branch_error_code = None;
    }
}
pub struct RiggingView {
    pub root: gtk::Box,
    pub authority: RiggingAuthority,
}
#[derive(Clone)]
pub struct RiggingAuthority {
    state: Rc<RefCell<State>>,
    tx: SyncSender<Work>,
    incoming: Rc<RefCell<ManagedIncoming>>,
    assets: Arc<Assets>,
    observations: crate::app_state::Observations,
    shared: crate::settings::SharedSettings,
}
#[derive(Clone, Copy, PartialEq)]
struct CreateViewportEdit {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    anchor: Option<[f32; 3]>,
    orthographic: bool,
    bones: bool,
    wire: bool,
    settings: crate::settings::SceneSettings,
}
impl CreateViewportEdit {
    fn read(s: &State, settings: crate::settings::SceneSettings) -> Self {
        Self {
            yaw: s.yaw, pitch: s.pitch, zoom: s.zoom, pan: s.pan,
            anchor: s.camera_anchor, orthographic: s.orthographic,
            bones: s.bones, wire: s.wire, settings,
        }
    }
    fn apply(self, s: &mut State, shared: &crate::settings::SharedSettings) {
        s.yaw = self.yaw;
        s.pitch = self.pitch;
        s.zoom = self.zoom;
        s.pan = self.pan;
        s.camera_anchor = self.anchor;
        s.bones = self.bones;
        s.wire = self.wire;
        *shared.borrow_mut() = self.settings;
        s.generation = s.generation.wrapping_add(1);
        s.viewport_error = None;
    }
    fn matches_frame(self, frame: EditorFrameView, generation: u64) -> bool {
        frame.generation == generation
            && (self.settings.turntable > 0. || self.yaw == frame.yaw)
            && self.pitch == frame.pitch
            && self.zoom == frame.zoom
            && self.pan == frame.pan
            && self.anchor == frame.camera_anchor
            && self.orthographic == frame.orthographic
            && self.bones == frame.bones
    }
}
impl RiggingAuthority {
    /// Native Create camera/overlays act on the same orbit variables and
    /// accepted frame as the GUI, without changing the model or edit history.
    pub fn viewport_set(
        &self, req: &AuthoringRequest, next: crate::settings::SceneSettings,
    ) -> D {
        const PAGE: &str = "Use Your Model";
        let fail = |code, message: &str| D::Immediate(req.error_response(req.error(code, message)));
        if self.busy() || self.state.borrow().seed_modal_open || self.observations.interacting(PAGE) {
            return fail(E::SessionConflict, "Finish the native Create input/seed workspace first");
        }
        let Some(o) = self.observations.get(PAGE) else {
            return fail(E::RigUnavailable, "No actual accepted Create camera frame");
        };
        let mut s = self.state.borrow_mut();
        if s.staged.is_some() || s.current.is_none() {
            return fail(E::SessionConflict, "Finish the current model operation first");
        }
        let prior = CreateViewportEdit::read(&s, *self.shared.borrow());
        if !o.render.editor_frame.is_some_and(|r| prior.matches_frame(r.requested, s.generation))
            || o.render.grid != prior.settings.grid
            || o.render.bones != prior.bones
        {
            return fail(E::StaleRevision, "Wait for the current Create camera frame and read its token");
        }
        let forced_wire = s.current.as_ref().is_some_and(Candidate::has_prebind_preview);
        if o.render.wire != (prior.wire || forced_wire) {
            return fail(E::StaleRevision, "Wait for the current Create wireframe and read its token");
        }
        let (bones, requested_wire) = match crate::mcp_controller::viewport_overlay_plan(
            &req.payload, prior.bones, prior.wire || forced_wire,
        ) {
            Ok(v) => v,
            Err(e) => return fail(e, "Invalid overlay controls"),
        };
        if forced_wire && !requested_wire {
            return fail(E::SessionConflict, "The active prebind geometry preview requires wireframe");
        }
        let camera = match crate::mcp_controller::viewport_camera_plan(
            &req.payload, prior.yaw, o.render.base_fit_distance, next,
        ) {
            Ok(v) => v,
            Err((e, message)) => return fail(e, message),
        };
        let mut desired = CreateViewportEdit {
            bones,
            wire: if req.payload.get("wireframe").is_some() { requested_wire } else { prior.wire },
            settings: next,
            ..prior
        };
        if let Some(camera) = camera {
            desired.yaw = camera.yaw;
            desired.pitch = camera.pitch;
            desired.zoom = camera.zoom;
            desired.pan = [0.; 2];
            desired.anchor = Some(camera.target);
        }
        desired.apply(&mut s, &self.shared);
        let generation = s.generation;
        let revision = s.revision;
        let dimensions = o.render.dimensions;
        drop(s);
        let a = self.clone();
        let r = req.clone();
        D::Deferred(Box::new(move |cancel| {
            let busy = a.busy() || a.observations.interacting(PAGE);
            let mut s = a.state.borrow_mut();
            let current = CreateViewportEdit::read(&s, *a.shared.borrow());
            let mut comparable = current;
            if next.turntable > 0. { comparable.yaw = desired.yaw; }
            let owned = s.generation == generation && s.revision == revision
                && comparable == desired && !busy && !s.seed_modal_open;
            if cancel {
                if owned { prior.apply(&mut s, &a.shared); }
                return None;
            }
            if !owned {
                return Some(r.error_response(r.error(E::SessionConflict,
                    "Visible Create controls changed before acceptance")));
            }
            if let Some((g, error)) = &s.viewport_error {
                if *g == generation {
                    let error = error.clone();
                    prior.apply(&mut s, &a.shared);
                    return Some(r.error_response(r.error(E::RigUnavailable, &error)));
                }
            }
            let accepted = a.observations.get(PAGE)?;
            let receipt = accepted.render.editor_frame?;
            if !desired.matches_frame(receipt.requested, generation) {
                return None;
            }
            if camera.is_some() && accepted.render.dimensions != dimensions {
                prior.apply(&mut s, &a.shared);
                return Some(r.error_response(r.error(E::SessionConflict,
                    "Create viewport resized before exact camera acceptance")));
            }
            if camera.is_some_and(|c| !crate::mcp_controller::viewport_camera_matches(c, &accepted.render))
                || accepted.render.bones != bones || accepted.render.wire != (desired.wire || forced_wire)
                || accepted.render.grid != next.grid
            {
                return None;
            }
            drop(s);
            Some(match crate::mcp_controller::viewport_state_for(PAGE, &a.observations, next) {
                Ok(value) => r.success_response(value),
                Err(e) => r.error_response(r.error(e, "Actual Create camera frame unavailable")),
            })
        }))
    }
    /// Only actual idle, unbound Edit Skeleton is eligible for direct
    /// manipulation. A staged/pending worker result cannot be picked.
    pub fn accepted_editor_frame(
        &self,
        dimensions: [u32; 2],
    ) -> Option<crate::app_state::PageObservation> {
        self.accepted_rig_frame(dimensions, false)
    }
    fn accepted_rig_frame(
        &self,
        dimensions: [u32; 2],
        paint: bool,
    ) -> Option<crate::app_state::PageObservation> {
        let s = self.state.borrow();
        if s.pending
            || s.pointer_edit
            || s.dialog_open
            || s.rollback.is_some()
            || s.staged.is_some()
            || self.incoming.borrow_mut().active()
            || self.observations.interacting("Use Your Model")
            || s.current.as_ref().is_none_or(|c| {
                if c.branch_review.is_some() { return true; }
                if paint {
                    c.paint_draft().is_none() || c.weight_test.is_some()
                } else {
                    c.draft.bound
                        || c.draft.editor.is_none()
                        || c.has_prebind_preview()
                        || c.geometry_review.is_some()
                }
            })
        {
            return None;
        }
        let accepted = self.observations.editor_frame(
            "Use Your Model",
            EditorFrameSource::StaticPrepared,
            EditorFrameView {
                generation: s.generation,
                time: 0.,
                dimensions,
                yaw: s.yaw,
                pitch: s.pitch,
                zoom: s.zoom,
                pan: s.pan,
                camera_anchor: s.camera_anchor,
                orthographic: s.orthographic,
                bones: s.bones,
            },
        )?;
        let expected_fingerprint = crate::display_export::trusted(
            &s.current.as_ref()?.draft.preview,
            s.current.as_ref()?.draft.family.key(),
        )
        .ok()?
        .rig
        .fingerprint;
        let actual = m2m_document::rig_identity_v1(&accepted.skeleton_type, &accepted.render.rest)
            .ok()?
            .fingerprint;
        (actual == expected_fingerprint).then_some(accepted)
    }

    pub fn busy(&self) -> bool {
        let s = self.state.borrow();
        s.pending
            || s.dialog_open
            || s.rollback.is_some()
            || s.pointer_edit
            || self.incoming.borrow_mut().active()
    }
    pub fn cancel_session(&self, session: &str) {
        self.incoming.borrow_mut().cancel_session(session);
    }
    fn value(&self) -> Value {
        let s = self.state.borrow();
        let d = s.current.as_ref();
        let family = d.map(|c| c.draft.family).unwrap_or(s.family);
        let fingerprint = d
            .and_then(|c| crate::display_export::trusted(&c.draft.preview, family.key()).ok())
            .map(|r| r.rig.fingerprint);
        let branch = d.and_then(|c|c.branch_review.as_ref());
        let bound = d.is_some_and(|c| c.draft.bound);
        let editor = d.filter(|_|branch.is_none()).and_then(|c| c.draft.editor.as_ref());
        let weight = d.and_then(|c| c.paint_draft()).and_then(|d|d.weight_editor.as_ref());
        let prebind=d.is_some_and(Candidate::has_prebind_preview);
        let bones=d.map(|c|c.draft.preview.joint_nodes.iter().zip(&c.draft.preview.joint_names).enumerate().map(|(i,(&node,name))|{
            let n=&c.draft.preview.nodes[node];
            json!({"id":m2m_document::stable_bone_id(family.key(),i).ok(),"index":i,"name":name,
                "selectable":!bound&&editor.is_some_and(|e|e.selectable(name)),"paintable":weight.is_some_and(|w|w.options.contains(&i)),"position":n.translation,"quaternion":n.rotation,"scale":n.scale})
        }).collect::<Vec<_>>()).unwrap_or_default();
        let token = crate::display_adjustment::sha(
            &serde_json::to_vec(&json!([
                s.revision,
                family.key(),
                d.map(|c| (&c.name, &c.sha)),
                fingerprint,
                bound,
                d.map(|c| c.draft.hand_type),
                weight.map(|w| (w.selected, w.painted_count(), w.can_undo(), w.can_redo())),
                editor.map(|e| (e.mirror, e.independent, e.can_undo(), e.can_redo())),
                d.and_then(|c| c.geometry_review.as_ref().map(|r| (&r.source_generation, r.preview.as_ref().map(|(i,_)|*i)))),
                branch.map(|r|(r.token(),r.phase(),r.proposal_token()))
            ]))
            .expect("bounded native rigging identity"),
        );
        let model=d.map(|c|json!({"source_name":c.name,"vertex_count":c.draft.mesh.positions.len(),"triangle_count":c.draft.mesh.triangles.len(),"mesh_count":1,"position":c.draft.model_position,"bounds":{"min":c.draft.model_bounds()[0],"max":c.draft.model_bounds()[1]}})).unwrap_or_else(||json!({"source_name":null,"vertex_count":0,"triangle_count":0,"mesh_count":0,"position":null,"bounds":null}));
        json!({"page":"create","process_step":if branch.is_some(){"reviewed-branch"}else if weight.is_some()&&bound{"weight-painting"}else if bound{"bound-skin"}else if editor.is_some(){"edit-skeleton"}else if d.is_some(){"load-skeleton"}else{"load-model"},"state_token":token,
            "import_pending":s.pending,"custom_upload_pending":self.incoming.borrow_mut().active(),"template_pending":s.pending,
            "model":model,"reference_auto_fit_available":d.is_some_and(|c|!c.draft.bound&&c.draft.editor.is_none()),"geometry_joint_review_available":branch.is_none()&&d.is_some_and(|c|!c.draft.bound&&c.draft.editor.is_some()&&!c.has_prebind_preview()),"branch_review_available":branch.is_none()&&d.is_some_and(|c|!c.draft.bound&&c.draft.editor.is_some()&&c.prebind.is_none()&&c.geometry_review.is_none()),"branch_review":branch.map(branch_review::BranchHost::value),"geometry_joint_review":d.and_then(|c|c.geometry_review.as_ref().map(|r|r.value(&c.draft))),"selected_template":family.key(),"skeleton_scale":d.map(|c|c.draft.fitted_scale),"hand_type":if family==SkeletonType::Human{Some(d.map(|c|c.draft.hand_type).unwrap_or(HandSkeletonType::AllFingers))}else{None},
            "interaction":editor.filter(|_|!bound).map(|e|json!({"mirror":e.mirror,"independent":e.independent,"painting":false,"dragging":s.pointer_edit,"can_undo":e.can_undo(),"can_redo":e.can_redo()})),"weight_history":weight.map(|w|json!({"preview":if prebind{"weight-painted"}else{"bound"},"painted_vertices":w.painted_count(),"can_undo":w.can_undo(),"can_redo":w.can_redo(),"active_stroke":s.pointer_edit,"selected_bone_id":m2m_document::stable_bone_id(family.key(),w.selected).ok()})),"weight_test":weight.filter(|_|bound).map(|_|{
                let test=d.and_then(|c|c.weight_test.as_ref());
                let options=self.assets.weight_test_animations(family);
                json!({"mode":if test.is_some(){"test"}else{"paint"},"test_available":!options.is_empty(),
                    "test_animations":options.iter().map(|a|json!({"id":a.file,"name":a.name})).collect::<Vec<_>>(),
                    "selected_test_animation":d.and_then(|c|c.last_weight_test.as_deref()).or_else(||options.first().map(|a|a.file.as_str())),
                    "playing_test_animation":test.map(|v|v.clip.file.as_str()),"playing":test.is_some_and(|v|v.playing),
                    "time":test.map(|v|v.time),"duration":test.map(|v|v.animation.duration),
                    "pointer_brush_available":test.is_none(),"heat_overlay_available":true})
            }),"touched_vertices":weight.map(|w|w.last_touched),
            "mesh_catalog":d.map(|c|vec![json!({"geometry_index":0,"vertex_count":c.draft.mesh.positions.len()})]).unwrap_or_default(),
            "editable_bones":if bound||branch.is_some(){vec![]}else{bones.clone()},"bound_bones":if bound{bones}else{vec![]},
            "bound_bone_count":if bound{d.map_or(0,|c|c.draft.preview.joint_names.len())}else{0},
            "bound_rig_fingerprint":if bound{fingerprint}else{None},
            "reference_models":self.assets.catalog.reference_models.iter().map(|m|json!({"id":m.id,"name":m.display_name})).collect::<Vec<_>>(),
            "skeleton_templates":self.assets.catalog.entries.iter().map(|f|json!({"id":f.skeleton_type.key(),"name":f.rig_display_name})).collect::<Vec<_>>(),
            "native_pending":s.pending,"native_bound_export_ready":bound&&weight.is_none()})
    }
    fn deferred(&self, req: &AuthoringRequest, job: u64, sha: Option<String>, rerig_geometry: Option<bool>) -> D {
        let a = self.clone();
        let request = req.clone();
        D::Deferred(Box::new(move |cancel| {
            if cancel {
                a.state.borrow_mut().cancel(job);
                a.observations.clear("Use Your Model");
                return None;
            }
            {
                let mut s = a.state.borrow_mut();
                if s.job != job {
                    return Some(request.error_response(
                        request.error(E::SessionConflict, "Native rigging job superseded"),
                    ));
                }
                if let Some((j, e)) = &s.error {
                    if *j == job {
                        let code = s.branch_error_code
                            .filter(|(error_job, _)| *error_job == job)
                            .map_or(E::InvalidDocument, |(_, code)| code);
                        return Some(request.error_response(request.error(code, e)));
                    }
                }
                if s.pending || s.accepted_job != Some(job) {
                    return None;
                }
                s.rollback = None;
                s.remote = false;
            }
            let mut value = a.value();
            if let Some(sha) = &sha {
                value["imported_sha256"] = json!(sha);
                if let Some(mode) = rerig_geometry {
                    value["rerig_geometry"] = json!(mode);
                }
            }
            Some(request.success_response(value))
        }))
    }
    fn launch(&self, req: &AuthoringRequest, kind: WorkKind, sha: Option<String>) -> D {
        let rerig_geometry = match &kind {
            WorkKind::Managed(_, _, _, _, mode) => Some(*mode),
            _ => None,
        };
        let outcome = self.state.borrow_mut().queue(&self.tx, kind, true);
        match outcome {
            Ok(job) => self.deferred(req, job, sha, rerig_geometry),
            Err(e) => D::Immediate(req.error_response(req.error(E::SessionConflict, &e))),
        }
    }
    pub fn dispatch(&self, req: &AuthoringRequest) -> D {
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        if self.state.borrow().seed_modal_open {
            return fail(E::SessionConflict, "The private authored-seed workspace is active; stock-template MCP operations are unavailable until it closes.");
        }
        let p = &req.payload;
        let before = self.value();
        let token = before["state_token"].as_str().expect("native state token");
        match req.operation {
            Op::RiggingState => return D::Immediate(req.success_response(before)),
            Op::RiggingImportAbort => {
                return D::Immediate(
                    req.success_response(json!({"released":self.incoming.borrow_mut().abort(req)})),
                )
            }
            Op::RiggingImportChunk => {
                return D::Immediate(match self.incoming.borrow_mut().chunk(req) {
                    Ok(v) => req.success_response(v),
                    Err((code, msg)) => req.error_response(req.error(code, &msg)),
                })
            }
            Op::RiggingImportBegin => {
                if self.busy() || self.state.borrow().current.is_some() {
                    return fail(
                        E::SessionConflict,
                        "An existing model or upload cannot be replaced",
                    );
                }
                return D::Immediate(match self.incoming.borrow_mut().begin(req, token) {
                    Ok(v) => req.success_response(v),
                    Err((code, msg)) => req.error_response(req.error(code, &msg)),
                });
            }
            Op::RiggingImportFinish => {
                {
                    let s = self.state.borrow();
                    if s.pending || s.dialog_open || s.current.is_some() {
                        return fail(E::SessionConflict, "An existing model cannot be replaced");
                    }
                }
                let upload = match self.incoming.borrow_mut().take(
                    req,
                    token,
                    m2m_document::managed_glb::ImportKind::Model,
                ) {
                    Ok(u) => u,
                    Err((code, msg)) => return fail(code, &msg),
                };
                let private = match PrivateClip::new_for_import(&upload.bytes, upload.format) {
                    Ok(v) => v,
                    Err(e) => return fail(E::InvalidDocument, &e),
                };
                let family = self.state.borrow().family;
                let sha = upload.metadata.sha256;
                return self.launch(
                    req,
                    WorkKind::Managed(private, upload.metadata.file_name, sha.clone(), family, upload.rerig_geometry),
                    Some(sha),
                );
            }
            _ => {}
        }
        if req.operation != Op::RiggingBranchReview && self.state.borrow().current.as_ref().is_some_and(|c|c.branch_review.is_some()) {
            return fail(E::SessionConflict,"Complete, undo and cancel the reviewed branch before stock-template operations");
        }
        if p["expected_state_token"].as_str() != Some(token) {
            return fail(E::StaleRevision, "Read actual native rigging state first");
        }
        if self.busy() || self.observations.interacting("Use Your Model") {
            return fail(E::SessionConflict, "Native rigging is busy");
        }
        if req.operation != Op::RiggingGeometryReview
            && self.state.borrow().current.as_ref().is_some_and(|c| c.geometry_review.is_some())
        {
            return fail(
                E::SessionConflict,
                "Finish or cancel private joint placement review first",
            );
        }
        match req.operation{
            Op::RiggingLoadReference=>{
                let family={let s=self.state.borrow();if s.current.is_some(){return fail(E::SessionConflict,"Existing model cannot be replaced");}s.family};
                let Some(id)=p["model_id"].as_str().filter(|id|self.assets.catalog.reference_models.iter().any(|r|r.id==*id)) else{return fail(E::BadRequest,"Unknown exact bundled reference model ID");};
                self.launch(req,WorkKind::Reference(id.into(),family),None)
            },
            Op::RiggingTransformModel=>{
                let action=match p["action"].as_str(){
                    Some("rotate_x") if p["position"].is_null()=>ModelTransform::RotateX,
                    Some("rotate_y") if p["position"].is_null()=>ModelTransform::RotateY,
                    Some("rotate_z") if p["position"].is_null()=>ModelTransform::RotateZ,
                    Some("align_floor") if p["position"].is_null()=>ModelTransform::AlignFloor,
                    Some("reset") if p["position"].is_null()=>ModelTransform::Reset,
                    Some("translate")=>match serde_json::from_value::<[f64;3]>(p["position"].clone()){
                        Ok(v) if v.iter().all(|n|n.is_finite()&&n.abs()<=1000.)=>ModelTransform::Translate(v),
                        _=>return fail(E::BadRequest,"Model translation must be finite within ±1000"),
                    },
                    _=>return fail(E::BadRequest,"Invalid model transform action"),
                };
                let candidate={let state=self.state.borrow();let Some(c)=&state.current else{return fail(E::SessionConflict,"Load a model before transforming");};if c.draft.bound||c.draft.editor.is_some(){return fail(E::SessionConflict,"Model transform requires idle Load Skeleton step");}c.clone()};
                self.launch(req,WorkKind::Transform(candidate,action),None)
            },
            Op::RiggingBranchReview => {
                // Additive 83rd wire uses the existing operation and the
                // same staged worker. Preserve every old manual request.
                if p["action"].as_str().is_some_and(m2m_document::rigging_candidate_wire::Action::recognizes) {
                    let request=match serde_json::from_value::<m2m_document::rigging_candidate_wire::Request>(p.clone()) {
                        Ok(r)=>r,
                        Err(_)=>return fail(E::BadRequest,"Invalid exact sealed candidate review request"),
                    };
                    let result={
                        let s=self.state.borrow();
                        let Some(c)=s.current.as_ref()else{return fail(E::SessionConflict,"Open branch review first");};
                        candidate_wire_work(c,&before,s.bones,request)
                    };
                    return match result {Ok(work)=>self.launch(req,work,None),Err((code,message))=>fail(code,&message)};
                }
                let request = match serde_json::from_value::<BranchRequest>(p.clone()) {
                    Ok(r)=>r,Err(_)=>return fail(E::BadRequest,"Invalid exact branch review request"),
                };
                if request.action==BranchAction::DiscardSource {
                    if let Err(e)=request.validate(){return fail(E::BadRequest,e);}
                    {
                        let mut s=self.state.borrow_mut();
                        let Some(c)=s.current.as_ref() else{return fail(E::SessionConflict,"No source to discard");};
                        let Some(r)=c.branch_review.as_ref() else{return fail(E::SessionConflict,"No reviewed source recovery state");};
                        if request.expected_review_token.as_deref()!=Some(r.token()){
                            return fail(E::StaleRevision,"Read exact current branch review token");
                        }
                        if !r.can_discard_source(&c.draft) {
                            return fail(E::SessionConflict,"Discard source is reserved for stale reviewed source recovery");
                        }
                        s.discard_model();
                    }
                    self.observations.clear("Use Your Model");
                    let mut data=self.value();
                    data["source_discarded"]=json!(true);
                    data["viewport_clear_pending"]=json!(true);
                    return D::Immediate(req.success_response(data));
                }
                let result = {
                    let s=self.state.borrow();
                    let Some(c)=s.current.as_ref() else {return fail(E::SessionConflict,"Load a model and enter Edit Skeleton first");};
                    if matches!(request.action,BranchAction::Preview|BranchAction::Accept|BranchAction::Redo)&&!s.bones {
                        return fail(E::SessionConflict,"Enable Bones to review the candidate in the actual viewport");
                    }
                    branch_work(c,s.revision,request)
                };
                match result {Ok(work)=>self.launch(req,work,None),Err((code,message))=>fail(code,&message)}
            }
            Op::RiggingGeometryReview => {
                let request = match serde_json::from_value::<m2m_document::rigging_geometry_wire::Request>(p.clone()) {
                    Ok(r) => r,
                    Err(_) => return fail(E::BadRequest, "Invalid exact geometry review request"),
                };
                if let Err(e) = request.validate() { return fail(E::BadRequest, e); }
                let candidate = {
                    let s = self.state.borrow();
                    let Some(c) = s.current.as_ref() else { return fail(E::SessionConflict, "Load a model before geometry review"); };
                    c.clone()
                };
                match geometry_work(&candidate, &request) {
                    Ok(kind) => self.launch(req, kind, None),
                    Err((code, message)) => fail(code, &message),
                }
            },
            Op::RiggingSelectTemplate=>{
                let Some(family)=p["template_id"].as_str().and_then(SkeletonType::from_key).filter(|f|self.assets.catalog.by_skeleton_type(*f).is_some())else{return fail(E::BadRequest,"Unknown exact template ID");};
                let hand=if p["hand_type"].is_null(){None}else{
                    if family!=SkeletonType::Human{return fail(E::BadRequest,"Hand presets apply only to Human");}
                    match serde_json::from_value::<HandSkeletonType>(p["hand_type"].clone()){Ok(v)=>Some(v),Err(_)=>return fail(E::BadRequest,"Unknown hand preset")}
                };
                let scale=if p["scale"].is_null(){None}else{match p["scale"].as_f64().and_then(|v|validate_template_scale(v).ok()){Some(v)=>Some(v),None=>return fail(E::BadRequest,"Skeleton scale must be 0.10–2.00 in 0.01 increments")}};
                let candidate={let state=self.state.borrow();let Some(c)=&state.current else{return fail(E::SessionConflict,"Load a model before selecting the template");};if c.draft.bound||c.draft.editor.is_some(){return fail(E::SessionConflict,"Select template requires idle Load Skeleton step");}c.clone()};
                if candidate.draft.family==family&&scale.is_none()&&hand.is_none_or(|v|v==candidate.draft.hand_type){return self.launch(req,WorkKind::BeginEdit(candidate),None);}
                self.launch(req,WorkKind::Refit(candidate,family,scale,hand,true),None)
            },
            Op::RiggingEditBone=>{
                if self.state.borrow().current.as_ref().is_some_and(Candidate::has_prebind_preview){return fail(E::SessionConflict,"Switch to Textured before editing the skeleton");}
                let mode=match p["mode"].as_str(){Some("translate")=>EditMode::Translate,Some("rotate")=>EditMode::Rotate,_=>return fail(E::BadRequest,"Exact local translation or rotation required")};
                let Ok(values)=serde_json::from_value::<Vec<f64>>(p["values"].clone()) else{return fail(E::BadRequest,"Expected finite local transform values")};
                let (candidate,joint)={let s=self.state.borrow();
                    let Some(c)=&s.current else{return fail(E::SessionConflict,"Enter Edit Skeleton first");};
                    let Some(editor)=c.draft.editor.as_ref().filter(|_|!c.draft.bound) else{return fail(E::SessionConflict,"Enter Edit Skeleton first");};
                    let Some(j)=c.draft.preview.joint_names.iter().enumerate().find_map(|(j,_)|{
                        (m2m_document::stable_bone_id(c.draft.family.key(),j).ok().as_deref()==p["bone_id"].as_str()).then_some(j)
                    }) else{return fail(E::BadRequest,"Exact editable bone ID required");};
                    if !editor.selectable(&c.draft.preview.joint_names[j]){return fail(E::BadRequest,"Bone is unavailable in mirror mode");}
                    (c.clone(),j)
                };
                self.launch(req,WorkKind::EditBone(candidate,joint,mode,values),None)
            },
            Op::RiggingUndo|Op::RiggingRedo=>{
                if self.state.borrow().current.as_ref().is_some_and(Candidate::has_prebind_preview){return fail(E::SessionConflict,"Switch to Textured before skeleton history");}
                let redo=req.operation==Op::RiggingRedo;
                let candidate={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"Enter Edit Skeleton first");};
                    let Some(editor)=c.draft.editor.as_ref().filter(|_|!c.draft.bound) else{return fail(E::SessionConflict,"Enter Edit Skeleton first");};
                    if !(if redo{editor.can_redo()}else{editor.can_undo()}){return fail(E::BadRequest,"No matching skeleton history entry");}
                    c.clone()};
                self.launch(req,WorkKind::EditHistory(candidate,redo),None)
            },
            Op::RiggingBind=>{
                let open=p["open_weight_painting"]==true;
                let candidate={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"Load and fit a model before binding");};if c.draft.bound||c.draft.editor.is_none()||c.draft.mesh.positions.len()>200_000{return fail(E::SessionConflict,"Binding requires unbound model within agent vertex limit");}c.clone()};
                self.launch(req,WorkKind::Bind(candidate,open),None)
            },
            Op::RiggingPaintVertices=>{
                if self.state.borrow().current.as_ref().is_some_and(|c|c.weight_test.is_some()){return fail(E::SessionConflict,"Return to Paint before changing weights");}
                let mode=match p["mode"].as_str(){Some("add")=>WeightMode::Add,Some("subtract")=>WeightMode::Subtract,Some("smooth")=>WeightMode::Smooth,_=>return fail(E::BadRequest,"Exact weight mode required")};
                if p["geometry_index"]!=0{return fail(E::BadRequest,"Native weight editor has one actual expanded geometry");}
                let Some(strength)=p["strength"].as_f64()else{return fail(E::BadRequest,"Finite stroke strength required");};
                let Some(mirror)=p["mirror"].as_bool()else{return fail(E::BadRequest,"Mirror flag required");};
                let Some(rows)=p["vertices"].as_array()else{return fail(E::BadRequest,"Exact vertex dabs required");};
                if rows.is_empty()||rows.len()>256{return fail(E::BadRequest,"Expected 1–256 dabs");}
                let mut dabs=Vec::new();
                for row in rows{
                    let Some(vertex)=row["vertex_index"].as_u64().and_then(|i|usize::try_from(i).ok())else{return fail(E::BadRequest,"Exact vertex index required");};
                    let Some(falloff)=row["falloff"].as_f64()else{return fail(E::BadRequest,"Finite falloff required");};
                    dabs.push(Dab{vertex,falloff});
                }
                let (candidate,joint)={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"No active weight editor");};
                    let Some(w)=c.paint_draft().and_then(|d|d.weight_editor.as_ref()) else{return fail(E::SessionConflict,"Open actual weight editor first");};
                    let Some(j)=w.options.iter().copied().find(|&j|m2m_document::stable_bone_id(c.draft.family.key(),j).ok().as_deref()==p["bone_id"].as_str())else{return fail(E::BadRequest,"Exact paintable bone ID required");};
                    (c.clone(),j)};
                self.launch(req,WorkKind::Paint(candidate,joint,dabs,strength,mode,mirror),None)
            },
            Op::RiggingWeightUndo|Op::RiggingWeightRedo=>{
                if self.state.borrow().current.as_ref().is_some_and(|c|c.weight_test.is_some()){return fail(E::SessionConflict,"Return to Paint before changing weights");}
                let redo=req.operation==Op::RiggingWeightRedo;
                let candidate={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"No active weight editor");};
                    let Some(w)=c.paint_draft().and_then(|d|d.weight_editor.as_ref()) else{return fail(E::SessionConflict,"No active weight editor");};
                    if !(if redo{w.can_redo()}else{w.can_undo()}){return fail(E::BadRequest,"No matching stroke history");}c.clone()};
                self.launch(req,WorkKind::PaintHistory(candidate,redo),None)
            },
            Op::RiggingWeightFinish=>{
                let candidate={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"No active weight editor");};
                    if c.draft.weight_editor.is_none(){return fail(E::SessionConflict,"No active weight editor");}c.clone()};
                self.launch(req,WorkKind::FinishWeights(candidate),None)
            },
            Op::RiggingWeightTestMode=>{
                let candidate={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"No active weight editor");};if c.draft.weight_editor.is_none(){return fail(E::SessionConflict,"No active weight editor");}c.clone()};
                let clip=match p["mode"].as_str(){
                    Some("paint") if p["animation_id"].is_null()=>None,
                    Some("test")=>{
                        let id=if p["animation_id"].is_null(){None}else{let Some(id)=p["animation_id"].as_str() else{return fail(E::BadRequest,"Exact weight test animation ID required")};Some(id)};
                        match resolve_weight_test(&self.assets,&candidate,id){Ok(c)=>Some(c),Err(e)=>return fail(E::BadRequest,&e)}
                    },
                    _=>return fail(E::BadRequest,"Paint takes no animation ID; Test takes an optional listed ID"),
                };
                self.launch(req,WorkKind::WeightTest(candidate,clip),None)
            },
            Op::RiggingWeightPreview=>{
                let show=match p["preview"].as_str(){Some("weight-painted")=>true,Some("textured")=>false,_=>return fail(E::BadRequest,"Use textured or weight-painted")};
                let candidate={let s=self.state.borrow();let Some(c)=&s.current else{return fail(E::SessionConflict,"Enter Edit Skeleton first");};if c.draft.bound||c.draft.editor.is_none(){return fail(E::SessionConflict,"Pre-bind preview requires Edit Skeleton");}c.clone()};
                self.launch(req,WorkKind::WeightPreview(candidate,show),None)
            },
            Op::RiggingMeshVertices=>{
                let Some(offset)=p["offset"].as_u64().and_then(|v|usize::try_from(v).ok())else{return fail(E::BadRequest,"Invalid vertex offset");};
                let Some(limit)=p["limit"].as_u64().filter(|v|(1..=256).contains(v))else{return fail(E::BadRequest,"Expected vertex limit 1–256");};
                if p["geometry_index"]!=0{return fail(E::BadRequest,"Native workbench has one expanded geometry");}
                let s=self.state.borrow();
                let Some(c)=&s.current else{return fail(E::RigUnavailable,"No actual native model");};
                let d=c.paint_draft().unwrap_or(&c.draft);
                let total=d.preview.vertices.len();
                let rows=d.preview.vertices.iter().enumerate().skip(offset).take(limit as usize).map(|(i,v)|{
                    let influences=if d.bound{v.joints.iter().zip(v.weights).filter(|(_,w)|*w>0.).filter_map(|(&j,w)|d.preview.joint_names.get(j as usize).map(|name|json!({"bone_id":m2m_document::stable_bone_id(d.family.key(),j as usize).ok(),"name":name,"weight":w}))).collect::<Vec<_>>()}else{vec![]};
                    json!({"vertex_index":i,"position":v.position,"influences":influences,"painted":d.weight_editor.as_ref().is_some_and(|w|w.painted(i))})
                }).collect::<Vec<_>>();
                let next=offset.saturating_add(limit as usize);
                D::Immediate(req.success_response(json!({"state_token":token,"geometry_index":0,"total":total,"offset":offset,"next_offset":(next<total).then_some(next),"vertices":rows})))
            },
            _=>fail(E::UnknownOperation,"Native model transform, bone editing and weight-paint operations require the respective real GTK controls"),
        }
    }
}
fn label(s: &str, c: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(s));
    l.add_css_class(c);
    l.set_xalign(0.);
    l
}
/// Only the accepted/current rig family is displayed. The bundled reference
/// model chooser is separate ingress state and is not a skeleton selector.
fn current_template_label(catalog: &m2m_rig_catalog::Catalog, family: Option<SkeletonType>) -> String {
    family
        .and_then(|family| catalog.by_skeleton_type(family))
        .map_or_else(
            || "Active reference skeleton: none".into(),
            |entry| format!("Active reference skeleton: {}", entry.rig_display_name),
        )
}
/// Preserve the actual reference template as provenance, but never label a
/// displayed appended custom palette as if it were the stock catalog rig.
fn current_reviewed_rig_label(
    catalog: &m2m_rig_catalog::Catalog,
    family: Option<SkeletonType>,
    custom_phase: Option<&str>,
) -> String {
    let reference = current_template_label(catalog, family);
    match custom_phase {
        Some(phase @ ("preview" | "accepted")) => {
            let donor = family
                .and_then(|f| catalog.by_skeleton_type(f))
                .map_or("unknown", |entry| entry.rig_display_name.as_str());
            format!("Active custom skeleton: reviewed branch ({phase}) · Reference: {donor}")
        }
        Some("discard_required") => format!("{reference} · source locked; discard required"),
        Some("undone") => format!("{reference} · reviewed branch undone"),
        _ => reference,
    }
}
fn local_bone_values(text: &str, mode: EditMode) -> Result<Vec<f64>, &'static str> {
    let count = match mode {
        EditMode::Translate => 3,
        EditMode::Rotate => 4,
    };
    let values = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "Expected finite numeric local components")?;
    if values.len() != count || values.iter().any(|v| !v.is_finite() || v.abs() > 1000.) {
        return Err(match mode {
            EditMode::Translate => "Enter three finite XYZ components within ±1000",
            EditMode::Rotate => "Enter four finite XYZW quaternion components within ±1000",
        });
    }
    Ok(values)
}

fn selected_preview_matches(preview: Option<usize>, selected: u32) -> bool {
    preview.is_some_and(|index| u32::try_from(index).ok() == Some(selected))
        && selected != gtk::INVALID_LIST_POSITION
}

fn button(s: &str, c: &str) -> gtk::Button {
    let b = gtk::Button::with_label(s);
    b.add_css_class(c);
    b
}
/// Parse the standard desktop file-manager URI list without opening URLs.
pub(crate) fn parse_model_drop(bytes: &[u8]) -> Result<Vec<PathBuf>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Dropped file list is not UTF-8")?;
    let mut paths = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        if !(line.starts_with("file:///") || line.starts_with("file://localhost/")) {
            return Err("Only local model files may be dropped".into());
        }
        let path = gtk::gio::File::for_uri(line)
            .path()
            .filter(|p| p.is_absolute())
            .ok_or("Invalid dropped local file URI")?;
        if paths.contains(&path) || paths.len() >= 64 {
            return Err("Dropped file list is duplicate or exceeds 64 files".into());
        }
        paths.push(path);
    }
    if paths.is_empty() {
        return Err("Drop a local model and any companion files".into());
    }
    Ok(paths)
}
pub fn build(
    assets: Arc<Assets>,
    status: gtk::Label,
    shared: crate::settings::SharedSettings,
    observations: crate::app_state::Observations,
) -> Result<RiggingView, String> {
    let incoming = Rc::new(RefCell::new(ManagedIncoming::default()));
    let state = Rc::new(RefCell::new(State {
        current: None,
        staged: None,
        rollback: None,
        prepared: None,
        path: None,
        generation: 1,
        revision: 0,
        job: 0,
        accepted_job: None,
        error: None,
        branch_error_code: None,
        pending: false,
        cancelled: false,
        remote: false,
        dialog_open: false,
        seed_modal_open: false,
        last_import_dir: None,
        pointer_edit: false,
        drag_preview: None,
        family: SkeletonType::Human,
        clock: std::time::Instant::now(),
        yaw: 0.35,
        pitch: 0.15,
        zoom: 1.,
        pan: [0.; 2],
        camera_anchor: None,
        viewport_error: None,
        orthographic: false,
        bones: true,
        wire: false,
        weight_mirror: true,
    }));
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.set_vexpand(true);
    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_hexpand(true);
    split.set_vexpand(true);
    root.append(&split);
    let viewport = gtk::Overlay::new();
    viewport.set_vexpand(true);
    viewport.set_hexpand(true);
    viewport.add_css_class("viewport");
    viewport.add_css_class("workshop-viewport");
    viewport.set_overflow(gtk::Overflow::Hidden);
    let pic = gtk::Picture::new();
    pic.set_can_shrink(true);
    pic.set_vexpand(true);
    pic.set_hexpand(true);
    viewport.set_child(Some(&pic));
    let hint = label("Choose your 3D model to begin", "placeholder");
    hint.set_halign(gtk::Align::Center);
    hint.set_valign(gtk::Align::Center);
    viewport.add_overlay(&hint);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tools.set_halign(gtk::Align::Start);
    tools.set_valign(gtk::Align::Start);
    tools.add_css_class("viewport-tools");
    tools.set_margin_top(8);
    tools.set_margin_start(8);
    let mut tool_buttons = Vec::new();
    for (name, id) in [
        ("Perspective", 0),
        ("Grid", 1),
        ("Bones", 2),
        ("Wire", 3),
        ("Frame", 4),
    ] {
        let b = button(name, "tool-btn");
        let a = state.clone();
        let scene = shared.clone();
        b.connect_clicked(move |b| {
            let mut s = a.borrow_mut();
            if s.pointer_edit || (s.pending && s.current.as_ref().is_some_and(|c|c.branch_review.is_some())) {
                return;
            }
            match id {
                0 => {
                    s.orthographic = !s.orthographic;
                    b.set_label(if s.orthographic {
                        "Orthographic"
                    } else {
                        "Perspective"
                    });
                }
                1 => {
                    let grid = scene.borrow().grid;
                    scene.borrow_mut().grid = !grid;
                }
                2 => s.bones = !s.bones,
                3 => s.wire = !s.wire,
                _ => {
                    s.zoom = 1.;
                    s.pan = [0.; 2];
                    s.camera_anchor = None;
                }
            }
        });
        tool_buttons.push((id, b.clone()));
        tools.append(&b);
    }
    viewport.add_overlay(&tools);
    let a = state.clone();
    let scene = shared.clone();
    tools.add_tick_callback(move |_, _| {
        let s = a.borrow();
        for (id, b) in &tool_buttons {
            let active = match id {
                0 => s.orthographic,
                1 => scene.borrow().grid,
                2 => s.bones,
                3 => s.wire,
                _ => false,
            };
            if active != b.has_css_class("tool-btn-on") {
                if active {
                    b.add_css_class("tool-btn-on");
                } else {
                    b.remove_css_class("tool-btn-on");
                }
            }
        }
        glib::ControlFlow::Continue
    });
    let a = state.clone();
    let read = Rc::new(move || {
        let s = a.borrow();
        (s.yaw, s.pitch)
    });
    let a = state.clone();
    let apply = Rc::new(move |yaw, pitch| {
        let mut s = a.borrow_mut();
        if !s.pointer_edit {
            s.yaw = yaw;
            s.pitch = pitch;
        }
    });
    crate::workshop::attach_orientation_and_hints(&viewport, read, apply);
    let pan = gtk::GestureDrag::new();
    pan.set_button(2);
    let origin = Rc::new(Cell::new([0.; 2]));
    let o = origin.clone();
    let a = state.clone();
    let observe = observations.clone();
    pan.connect_drag_begin(move |_, _, _| {
        let s = a.borrow();
        if s.pointer_edit {
            return;
        }
        o.set(s.pan);
        observe.pointer("Use Your Model", "pan", true);
    });
    let a = state.clone();
    pan.connect_drag_update(move |_, x, y| {
        let mut s = a.borrow_mut();
        if s.pointer_edit {
            return;
        }
        let p = origin.get();
        s.pan = [p[0] - x as f32 * 0.005, p[1] + y as f32 * 0.005];
    });
    let observe = observations.clone();
    pan.connect_drag_end(move |_, _, _| observe.pointer("Use Your Model", "pan", false));
    let observe = observations.clone();
    pan.connect_cancel(move |_, _| observe.pointer("Use Your Model", "pan", false));
    pic.add_controller(pan);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let a = state.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let mut s = a.borrow_mut();
        if !s.pointer_edit {
            s.zoom = (s.zoom * (dy * 0.08).exp() as f32).clamp(0.15, 8.);
        }
        glib::Propagation::Stop
    });
    pic.add_controller(scroll);
    split.set_start_child(Some(&viewport));
    let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);
    rail.add_css_class("rail");
    rail.set_margin_start(6);
    rail.set_margin_end(6);
    rail.append(&label("Use Your Model", "panel-header"));
    let desc = label(
        "Import your model, then select, fit and bind a reference skeleton. This workflow does not discover new bones from geometry.",
        "hint",
    );
    desc.set_wrap(true);
    let load_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    rail.append(&load_section);
    load_section.append(&desc);
    let choose = button("Drop 3D model here or browse…", "btn-primary");
    load_section.append(&choose);
    let source_hint = label("GLB, FBX, glTF + selected companion files", "hint");
    source_hint.set_wrap(true);
    load_section.append(&source_hint);
    let rerig = gtk::CheckButton::with_label(
        "Remove existing rig (re-rig private GLB/glTF copy)",
    );
    rerig.set_tooltip_text(Some("Removes the old skin and animations in a private GLB/glTF import copy before fitting a reference skeleton. Does not detect new bones. Your original is unchanged. To preserve the rig, use Your Rigged Model."));
    load_section.append(&rerig);
    let authored_seed = button("Open rigged GLB/glTF as editable seed…", "btn-secondary");
    authored_seed.set_widget_name("rigging-open-authored-seed");
    authored_seed.set_tooltip_text(Some("Choose a separate, already rigged ordinary GLB/glTF file in a private editor; explicitly rebind its original weight rows. Does not use or rig the current unrigged model. Original files and takes remain unchanged."));
    load_section.append(&authored_seed);
    {
        let a = state.clone();
        let inbox = incoming.clone();
        let settings = shared.clone();
        let obs = observations.clone();
        let status = status.clone();
        authored_seed.connect_clicked(move |b| {
            {
                let mut s = a.borrow_mut();
                if s.pending || s.dialog_open || s.rollback.is_some() || s.pointer_edit || inbox.borrow_mut().active() || s.current.as_ref().is_some_and(|c|c.branch_review.is_some()) {
                    return;
                }
                s.dialog_open = true;
                s.seed_modal_open = true;
            }
            obs.clear("Use Your Model");
            obs.editor_pending("Use Your Model", None);
            let owner = a.clone();
            let obs = obs.clone();
            let parent = b.root().and_downcast::<gtk::Window>();
            seed_ui::present(parent.as_ref(), settings.clone(), status.clone(), move || {
                let mut s = owner.borrow_mut();
                s.dialog_open = false;
                s.seed_modal_open = false;
                // Ensure the same stock draft receives a fresh accepted frame
                // after the private modal; no stock draft/family was changed.
                s.generation = s.generation.wrapping_add(1);
                obs.clear("Use Your Model");
            });
        });
    }
    let reference_names = assets
        .catalog
        .reference_models
        .iter()
        .map(|m| format!("Example model: {}", m.display_name))
        .collect::<Vec<_>>();
    let reference_dropdown = gtk::DropDown::from_strings(
        &reference_names.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    reference_dropdown.set_widget_name("rigging-reference-model-picker");
    reference_dropdown.set_tooltip_text(Some("Choose a bundled example geometry to import. This does not select or change the current skeleton template."));
    load_section.append(&reference_dropdown);
    let load_reference = button("Import bundled example model", "btn-secondary");
    load_reference.set_tooltip_text(Some("Import the selected example model as a new draft using the current reference template. Successful import replaces the current draft."));
    load_section.append(&load_reference);
    let clear_model = button("Start over · unload model", "btn-secondary");
    clear_model.set_visible(false);
    load_section.append(&clear_model);

    let filename = label("No model selected", "status-text");
    filename.set_wrap(true);
    rail.append(&filename);
    let template_status = label(&current_template_label(&assets.catalog, None), "status-text");
    template_status.set_widget_name("rigging-active-template");
    template_status.set_wrap(true);
    rail.append(&template_status);
    let metrics = label("", "status-text");
    metrics.set_wrap(true);
    rail.append(&metrics);
    let alignment_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    alignment_section.set_visible(false);
    rail.append(&alignment_section);
    alignment_section.append(&label("Rotate Model to face front", "panel-header"));
    let rotation_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let transformations = [
        (button("X", "tool-btn"), ModelTransform::RotateX),
        (button("Y", "tool-btn"), ModelTransform::RotateY),
        (button("Z", "tool-btn"), ModelTransform::RotateZ),
        (
            button("Reset position", "btn-secondary"),
            ModelTransform::Reset,
        ),
        (
            button("Auto-align to floor", "btn-secondary"),
            ModelTransform::AlignFloor,
        ),
    ];
    for (b, _) in &transformations[..3] {
        rotation_row.append(b);
    }
    alignment_section.append(&rotation_row);
    alignment_section.append(&label("Position model", "panel-header"));
    for (b, _) in &transformations[3..] {
        alignment_section.append(b);
    }
    for (b, _) in &transformations {
        b.set_sensitive(false);
    }

    alignment_section.append(&label("Reference skeleton", "panel-header"));
    let families = assets
        .catalog
        .entries
        .iter()
        .map(|r| r.skeleton_type)
        .collect::<Vec<_>>();
    let names = assets
        .catalog
        .entries
        .iter()
        .map(|r| r.rig_display_name.as_str())
        .collect::<Vec<_>>();
    let actual = gtk::DropDown::from_strings(&names);
    actual.set_widget_name("rigging-template-picker");
    actual.set_tooltip_text(Some("Select the reference skeleton for the current model, before entering Edit Skeleton."));
    actual.set_selected(
        families
            .iter()
            .position(|f| *f == SkeletonType::Human)
            .unwrap() as u32,
    );
    alignment_section.append(&actual);
    let hand_section = gtk::Box::new(gtk::Orientation::Vertical, 5);
    hand_section.append(&label("Hand skeleton", "hint"));
    let hand_select = gtk::DropDown::from_strings(&[
        "All fingers",
        "Thumb and index",
        "Simplified hand",
        "Single bone",
    ]);
    hand_section.append(&hand_select);
    alignment_section.append(&hand_section);
    alignment_section.append(&label("Scale skeleton", "hint"));
    let scale_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let scale_slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.10, 2.0, 0.01);
    scale_slider.set_value(1.);
    scale_slider.set_digits(2);
    scale_slider.set_draw_value(false);
    scale_slider.set_hexpand(true);
    scale_slider.set_sensitive(false);
    let scale_value = label("100%", "status-text");
    let scale_reset = button("Reset", "tool-btn");
    scale_reset.set_sensitive(false);
    scale_row.append(&scale_slider);
    scale_row.append(&scale_value);
    scale_row.append(&scale_reset);
    alignment_section.append(&scale_row);
    let auto_fit = button(
        "Fit reference template to mesh bounds",
        "btn-secondary",
    );
    auto_fit.set_tooltip_text(Some("Recompute the selected template scale and offset from the currently aligned mesh bounds; clears manual scale. No joint discovery, topology change or weight binding."));
    alignment_section.append(&auto_fit);

    let position_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let position_spins = ["X", "Y", "Z"].map(|axis| {
        let spin = gtk::SpinButton::with_range(-1000., 1000., 0.01);
        spin.set_digits(3);
        spin.set_hexpand(true);
        spin.set_tooltip_text(Some(axis));
        position_row.append(&label(axis, "hint"));
        position_row.append(&spin);
        spin
    });
    let apply_position = button("Apply model position", "btn-secondary");
    alignment_section.append(&position_row);
    alignment_section.append(&apply_position);
    let enter_edit = button("Edit Skeleton ›", "btn-primary");
    alignment_section.append(&enter_edit);
    let edit_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    edit_section.set_visible(false);
    let preview_actions = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let textured_preview = button("Textured", "tool-btn");
    let weighted_preview = button("Compute / preview automatic weights", "tool-btn");
    preview_actions.append(&textured_preview);
    preview_actions.append(&weighted_preview);
    preview_actions.set_visible(false);
    rail.append(&preview_actions);
    let discard_prebind = button("Discard retained pre-bind weights", "tool-btn");
    discard_prebind.set_visible(false);
    rail.append(&discard_prebind);
    rail.append(&edit_section);
    edit_section.append(&label("Position Joints", "panel-header"));
    let suggest_geometry = button("Review existing joint positions from geometry…", "btn-secondary");
    suggest_geometry.set_tooltip_text(Some("Review proposed interior positions along existing reference chains, using the aligned mesh. Chain endpoints stay fixed. Requires valid closed, unambiguous surface topology; cannot discover or add branches, bones or weights."));
    edit_section.append(&suggest_geometry);
    let open_branch=button("Review supplied new branch…","btn-secondary");
    open_branch.set_tooltip_text(Some("Open read-only spherical findings and review detached geometry support/path candidates, or supply explicit rod components. New bones require a distinct native preview and acceptance."));
    edit_section.append(&open_branch);
    let branch_section=gtk::Box::new(gtk::Orientation::Vertical,8);
    branch_section.set_visible(false);
    rail.append(&branch_section);
    branch_section.append(&label("Reviewed custom branch","panel-header"));
    let branch_summary=label("","hint");
    branch_summary.set_wrap(true); branch_summary.set_selectable(true);
    branch_section.append(&branch_summary);
    branch_section.append(&label("Geometry candidates · spherical pivots (read-only)","panel-header"));
    let spherical_hint=label("Geometry only: no eye/eyelid identity, joint, weight or rod chain is created.", "hint");
    spherical_hint.set_wrap(true);
    branch_section.append(&spherical_hint);
    let spherical_list=gtk::TextView::new();
    spherical_list.set_editable(false);
    spherical_list.set_cursor_visible(false);
    spherical_list.set_wrap_mode(gtk::WrapMode::WordChar);
    let spherical_scroll=gtk::ScrolledWindow::new();
    spherical_scroll.set_min_content_height(100);
    spherical_scroll.set_max_content_height(220);
    spherical_scroll.set_child(Some(&spherical_list));
    branch_section.append(&spherical_scroll);
    let candidate_form=candidate_ui::CandidateForm::new();
    branch_section.append(&candidate_form.root);
    let branch_context=gtk::TextView::new();
    branch_context.set_editable(false);
    branch_context.set_cursor_visible(false);
    branch_context.set_monospace(true);
    let branch_context_scroll=gtk::ScrolledWindow::new();
    branch_context_scroll.set_min_content_height(100);
    branch_context_scroll.set_child(Some(&branch_context));
    branch_section.append(&branch_context_scroll);
    let branch_summary_revision=Rc::new(Cell::new(None::<u64>));

    let branch_intent=gtk::TextView::new();
    branch_intent.set_wrap_mode(gtk::WrapMode::WordChar);
    branch_intent.set_monospace(true);
    let branch_scroll=gtk::ScrolledWindow::new();
    branch_scroll.set_min_content_height(120);
    branch_scroll.set_child(Some(&branch_intent));
    branch_section.append(&label("Paste JSON {expected_review_token, intent} or {expected_review_token, intents} for this exact review. Each intent specifies source points, donor slot/ID, world chain and policy. A batch previews and accepts together.","hint"));
    branch_section.append(&branch_scroll);
    let branch_preview_button=button("Preview supplied chain and weights","btn-secondary");
    let branch_accept=button("Accept exact viewport candidate","btn-primary");
    let branch_undo=button("Undo accepted branch","btn-secondary");
    let branch_redo=button("Redo reviewed branch","btn-secondary");
    let branch_cancel=button("Discard review / return to template","btn-secondary");
    for widget in [&branch_preview_button,&branch_accept,&branch_undo,&branch_redo,&branch_cancel] {branch_section.append(widget);}

    let geometry_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    geometry_section.set_visible(false);
    rail.append(&geometry_section);
    geometry_section.append(&label("Review existing joint placement", "panel-header"));
    let geometry_summary = label("", "hint");
    geometry_summary.set_wrap(true);
    geometry_summary.set_selectable(true);
    geometry_section.append(&geometry_summary);
    let geometry_model = gtk::StringList::new(&[]);
    let geometry_select = gtk::DropDown::new(Some(geometry_model.clone()), None::<gtk::Expression>);
    geometry_select.set_selected(gtk::INVALID_LIST_POSITION);
    geometry_section.append(&geometry_select);
    let geometry_preview_button = button("Preview selected complete chain", "btn-secondary");
    geometry_section.append(&geometry_preview_button);
    let geometry_accept = button("Accept previewed chain (one undo)", "btn-primary");
    geometry_section.append(&geometry_accept);
    let geometry_cancel = button("Cancel private preview", "btn-secondary");
    geometry_section.append(&geometry_cancel);
    edit_section.append(&label("Bone list · exact local transform", "hint"));
    let bone_model = gtk::StringList::new(&[]);
    let bone_select = gtk::DropDown::new(Some(bone_model.clone()), None::<gtk::Expression>);
    bone_select.set_widget_name("rigging-edit-bone");
    edit_section.append(&bone_select);
    let edit_mode =
        gtk::DropDown::from_strings(&["Translate (local XYZ)", "Rotate (local quaternion XYZW)"]);
    edit_section.append(&edit_mode);
    edit_mode.set_widget_name("rigging-edit-mode");
    let edit_values = gtk::Entry::new();
    edit_values.set_widget_name("rigging-edit-values");
    edit_values.set_placeholder_text(Some("Finite local components"));
    edit_values.set_tooltip_text(Some("Absolute local XYZ translation or XYZW quaternion for the selected joint; comma or space separated. Press Enter or Apply local transform."));
    edit_section.append(&edit_values);
    let mirror = gtk::CheckButton::with_label("Mirror skeleton");
    mirror.set_active(true);
    edit_section.append(&mirror);
    let move_children = gtk::CheckButton::with_label("Move Bone Children");
    move_children.set_active(true);
    move_children.set_tooltip_text(Some(
        "Disable to pin child joints and re-aim the edited bone on drop.",
    ));
    edit_section.append(&move_children);
    let apply_bone = button("Apply local transform", "btn-secondary");
    apply_bone.set_widget_name("rigging-apply-local-transform");
    apply_bone.set_sensitive(false);
    edit_section.append(&apply_bone);
    {
        let apply = apply_bone.clone();
        edit_values.connect_activate(move |_| {
            if apply.is_sensitive() {
                apply.emit_clicked();
            }
        });
    }
    let history_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let undo_bone = button("Undo", "tool-btn");
    let redo_bone = button("Redo", "tool-btn");
    history_row.append(&undo_bone);
    history_row.append(&redo_bone);
    edit_section.append(&history_row);
    let open_weights = gtk::CheckButton::with_label("Open optional weight inspection / editing");
    edit_section.append(&open_weights);
    let bind = button("Bind with automatic Rust weights", "btn-primary");
    bind.set_sensitive(false);
    edit_section.append(&bind);
    let back_alignment = button("‹ Back to model alignment", "btn-secondary");
    edit_section.append(&back_alignment);
    let weight_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    weight_section.set_visible(false);
    rail.append(&weight_section);
    weight_section.append(&label("Weight Painting · native brush", "panel-header"));
    let weight_modes=gtk::Box::new(gtk::Orientation::Horizontal,5);
    let paint_mode_button=button("Paint","tool-btn");
    let test_mode_button=button("Test","tool-btn");
    weight_modes.append(&paint_mode_button);weight_modes.append(&test_mode_button);
    weight_section.append(&weight_modes);
    let paint_tools=gtk::Box::new(gtk::Orientation::Vertical,8);
    weight_section.append(&paint_tools);
    let unavailable=label("Paint the actual bound mesh by dragging in the viewport (applied on release). Heat colors show the selected bone weight; Wire toggles topology. Switch to Test to inspect actual deformation.","hint");
    unavailable.set_wrap(true);
    paint_tools.append(&unavailable);
    paint_tools.append(&label("Select Bone", "hint"));
    let weight_model = gtk::StringList::new(&[]);
    let weight_bone = gtk::DropDown::new(Some(weight_model.clone()), None::<gtk::Expression>);
    paint_tools.append(&weight_bone);
    paint_tools.append(&label("Exact vertex index", "hint"));
    let weight_vertex = gtk::SpinButton::with_range(0., 0., 1.);
    paint_tools.append(&weight_vertex);
    let influence = label("", "status-text");
    influence.set_wrap(true);
    paint_tools.append(&influence);
    let weight_mode = gtk::DropDown::from_strings(&["Add", "Remove", "Smooth"]);
    paint_tools.append(&weight_mode);
    paint_tools.append(&label("Strength", "hint"));
    let weight_strength = gtk::SpinButton::with_range(0.05, 1., 0.05);
    weight_strength.set_value(0.5);
    paint_tools.append(&weight_strength);
    paint_tools.append(&label("Brush radius (px)", "hint"));
    let weight_radius = gtk::SpinButton::with_range(4., 128., 1.);
    weight_radius.set_value(24.);
    paint_tools.append(&weight_radius);
    let weight_mirror = gtk::CheckButton::with_label("Mirror L/R");
    weight_mirror.set_active(true);
    paint_tools.append(&weight_mirror);
    let apply_weight = button("Apply exact vertex stroke", "btn-secondary");
    paint_tools.append(&apply_weight);
    let paint_undo = button("Undo stroke", "tool-btn");
    let paint_redo = button("Redo stroke", "tool-btn");
    let reset_paint = button("Reset weights to auto", "btn-secondary");
    let finish_paint = button("Continue to bound export ›", "btn-primary");
    for w in [&paint_undo, &paint_redo, &reset_paint] {
        paint_tools.append(w);
    }

    let test_tools=gtk::Box::new(gtk::Orientation::Vertical,8);
    test_tools.set_visible(false);
    test_tools.append(&label("Test deformation with the current painted weights","hint"));
    let test_model=gtk::StringList::new(&[]);
    let test_animation=gtk::DropDown::new(Some(test_model.clone()),None::<gtk::Expression>);
    test_tools.append(&test_animation);
    let test_player=gtk::Box::new(gtk::Orientation::Horizontal,5);
    let test_play=button("Pause","tool-btn");
    let test_seek=gtk::Scale::with_range(gtk::Orientation::Horizontal,0.,1.,1.);
    test_seek.set_hexpand(true);test_seek.set_draw_value(false);
    let test_frame=label("0 / 0","status-text");
    test_player.append(&test_play);test_player.append(&test_seek);test_player.append(&test_frame);
    test_tools.append(&test_player);
    let test_options=Rc::new(RefCell::new(Vec::<m2m_rig_catalog::RigAnimation>::new()));
    let test_guard=Rc::new(Cell::new(false));
    weight_section.append(&test_tools);
    weight_section.append(&finish_paint);

    let progress = label("Waiting for a model", "status-text");
    progress.set_wrap(true);
    rail.append(&progress);
    let explanation=label("Source material surfaces, UVs and textures remain attached to the fitted working rig. Export preserves the actual weighted model.","hint");
    explanation.set_wrap(true);
    rail.append(&explanation);
    let save = button("Export textured rigged model", "btn-primary");
    save.set_sensitive(false);
    rail.append(&save);
    let back_edit = button("‹ Back to Edit Skeleton (rebind weights)", "btn-secondary");
    back_edit.set_visible(false);
    rail.append(&back_edit);
    let sw = gtk::ScrolledWindow::new();
    sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sw.set_min_content_width(430);
    sw.set_child(Some(&rail));
    split.set_end_child(Some(&sw));
    split.set_resize_end_child(false);
    let pane = split.clone();
    let first = Rc::new(Cell::new(true));
    root.add_tick_callback(move |w, _| {
        if first.get() && w.width() > 800 {
            pane.set_position(w.width() * 55 / 100);
            first.set(false);
        }
        glib::ControlFlow::Continue
    });
    let (tx, rx) = sync_channel::<Work>(1);
    let (out, received) = sync_channel::<Reply>(1);
    let worker_assets = assets.clone();
    std::thread::Builder::new()
        .name("m2m-native-rigging".into())
        .spawn(move || {
            while let Ok(Work { job, kind }) = rx.recv() {
                let mut branch_error_code = None;
                let result = (|| -> Result<Candidate, String> {
                    match kind {
                        WorkKind::Import(files, family, rerig) => {
                            let model = ImportedModel::open_input_files(&files, false)?;
                            let model = if rerig {
                                model.into_geometry_for_rerig()?
                            } else {
                                model
                            };
                            let name = model
                                .path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string();
                            Ok(Candidate {
                                draft: RiggingDraft::prepare(&worker_assets, model, family)?,
                                name,
                                sha: None,
                                weight_test: None,
                                last_weight_test: None,
                                prebind: None,
                                geometry_review: None,
                                branch_review: None,
                            })
                        }
                        WorkKind::Managed(private, name, sha, family, rerig_geometry) => {
                            let mut model = ImportedModel::open(private.path())?;
                            model.retain_managed_source(private)?;
                            let model = if rerig_geometry {
                                model.into_geometry_for_rerig()?
                            } else {
                                model
                            };
                            Ok(Candidate {
                                draft: RiggingDraft::prepare(&worker_assets, model, family)?,
                                name,
                                sha: Some(sha),
                                weight_test: None,
                                last_weight_test: None,
                                prebind: None,
                                geometry_review: None,
                                branch_review: None,
                            })
                        }
                        WorkKind::Reference(id, family) => {
                            let row = worker_assets
                                .catalog
                                .reference_models
                                .iter()
                                .find(|r| r.id == id)
                                .ok_or("Unknown reference ID")?;
                            Ok(Candidate {
                                draft: RiggingDraft::prepare_reference(
                                    &worker_assets,
                                    &id,
                                    family,
                                )?,
                                name: row.display_name.clone(),
                                sha: None,
                                weight_test: None,
                                last_weight_test: None,
                                prebind: None,
                                geometry_review: None,
                                branch_review: None,
                            })
                        }
                        WorkKind::Refit(mut c, family, scale, hand, enter) => {
                            c.draft =
                                c.draft
                                    .refit_with_options(&worker_assets, family, scale, hand)?;
                            if enter {
                                c.draft.begin_edit()?;
                            }
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::AutoFitTemplate(mut c) => {
                            c.draft = c.draft.auto_fit_to_working_bounds(&worker_assets)?;
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::Branch(mut c, revision, request) => {
                            let mut preserve_error = |(code, message)| {
                                branch_error_code = Some(code);
                                message
                            };
                            if request.action == BranchAction::Open {
                                c.branch_review = Some(
                                    branch_review::BranchHost::open(&c.draft, revision)
                                        .map_err(&mut preserve_error)?,
                                );
                            } else {
                                let review = c.branch_review.as_mut().ok_or_else(|| {
                                    preserve_error((E::SessionConflict, "No opened branch review".to_owned()))
                                })?;
                                let keep = if let Some(intents) = request.intents.as_deref() {
                                    review.transition_batch(
                                        &c.draft, request.action,
                                        request.expected_review_token.as_deref(),
                                        request.expected_proposal_token.as_deref(),
                                        intents,
                                    )
                                } else {
                                    review.transition(
                                        &c.draft, request.action,
                                        request.expected_review_token.as_deref(),
                                        request.expected_proposal_token.as_deref(),
                                        request.intent.as_ref(),
                                    )
                                }.map_err(&mut preserve_error)?;
                                if !keep { c.branch_review = None; }
                            }
                            Ok(c)
                        }
                        // Exact UI selection is captured before queueing.
                        // Heavy support/path review and seal/preview validation
                        // execute on this existing immutable worker clone.
                        WorkKind::BranchSupport(mut c, selection, state_token) => {
                            let review=c.branch_review.as_mut().ok_or("No opened branch review")?;
                            review.review_selected_support(&c.draft,&selection,&state_token)
                                .map_err(|(code,message)|{branch_error_code=Some(code);message})?;
                            Ok(c)
                        }
                        WorkKind::BranchCandidatePreview(mut c,selection,state_token) => {
                            let review=c.branch_review.as_mut().ok_or("No opened branch review")?;
                            review.preview_selected_candidate(&c.draft,&selection,&state_token)
                                .map_err(|(code,message)|{branch_error_code=Some(code);message})?;
                            Ok(c)
                        }
                        WorkKind::SuggestGeometry(mut c) => {
                            let suggestions = c.draft.suggest_joint_positions()?;
                            c.geometry_review = Some(GeometryReview {
                                source_generation: c.draft.geometry_review_generation(),
                                suggestions: Arc::new(suggestions),
                                preview: None,
                            });
                            Ok(c)
                        }
                        WorkKind::PreviewGeometry(mut c, index) => {
                            let review = c
                                .geometry_review
                                .as_mut()
                                .ok_or("Open geometry joint suggestions first")?;
                            if c.draft.geometry_review_generation() != review.source_generation {
                                return Err("Geometry review source generation changed".into());
                            }
                            let mut draft = c.draft.clone();
                            draft.apply_reviewed_joint_positions(review.proposal(index)?)?;
                            review.preview = Some((index, draft));
                            Ok(c)
                        }
                        WorkKind::AcceptGeometry(mut c) => {
                            let review = c.geometry_review.take()
                                .ok_or("No active geometry review")?;
                            if c.draft.geometry_review_generation() != review.source_generation {
                                return Err("Geometry review source generation changed".into());
                            }
                            let (_, draft) = review.preview
                                .ok_or(
                                "Choose and preview a complete candidate chain before accepting",
                            )?;
                            c.draft = draft;
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::CancelGeometry(mut c) => {
                            c.geometry_review
                                .take()
                                .ok_or("No active geometry review")?;
                            Ok(c)
                        }
                        WorkKind::BeginEdit(mut c) => {
                            c.draft.begin_edit()?;
                            Ok(c)
                        }
                        WorkKind::ReturnAlignment(mut c) => {
                            c.draft.return_to_alignment(&worker_assets)?;
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::ReturnEdit(mut c) => {
                            c.draft.return_to_edit()?;
                            Ok(c)
                        }
                        WorkKind::EditBone(mut c, j, mode, values) => {
                            c.draft.edit_bone(j, mode, &values)?;
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::EditHistory(mut c, redo) => {
                            c.draft.edit_history(redo)?;
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::Transform(mut c, action) => {
                            c.draft.transform_model(action)?;
                            c.hide_prebind();
                            Ok(c)
                        }
                        WorkKind::Bind(mut c, open) => {
                            if c.prebind.is_some(){
                                c.refresh_prebind()?;
                                c.draft=c.prebind.take().ok_or("Missing accepted pre-bind weights")?.draft;
                                if !open{c.draft.finish_weights()?;}
                            } else {c.draft.bind_with_weights(open)?;}
                            Ok(c)
                        }
                        WorkKind::WeightPreview(mut c,show)=>{
                            if c.draft.bound||c.draft.editor.is_none(){return Err("Pre-bind preview requires idle Edit Skeleton".into());}
                            if show {c.refresh_prebind()?;if let Some(p)=&mut c.prebind{p.visible=true;}}
                            else { c.hide_prebind(); }
                            Ok(c)
                        }
                        WorkKind::DiscardPrebind(mut c) => {
                            c.discard_prebind()?;
                            Ok(c)
                        }
                        WorkKind::Paint(mut c, j, dabs, strength, mode, mirror) => {
                            let paint=c.paint_draft_mut().ok_or("No active weight editor")?;
                            paint
                                .weight_editor
                                .as_mut()
                                .ok_or("No active weight editor")?
                                .paint(&mut paint.preview, j, &dabs, strength, mode, mirror)?;
                            Ok(c)
                        }
                        WorkKind::Brush(mut c, gesture) => {
                            let paint=c.paint_draft_mut().ok_or("No active weight editor")?;
                            let surface = BrushSurface::from_bound(&paint.preview)?;
                            let context = crate::rigging_weights::PaintContext::new(
                                &paint.preview, gesture.joint, gesture.mode, gesture.mirror,
                            )?;
                            let editor = paint
                                .weight_editor
                                .as_mut()
                                .ok_or("No active weight editor")?;
                            editor.begin_stroke()?;
                            let mut path = BrushPath::default();
                            // The candidate is never published if a dab fails,
                            // the frame changes, or the operation is cancelled.
                            for &point in &gesture.points {
                                if point.iter().any(|v| !(0. ..=1.).contains(v)) {
                                    path.reset_gap();
                                    continue;
                                }
                                if let Some(dab) = surface.plan_pointer(
                                    &mut path,
                                    &gesture.frame,
                                    &paint.preview,
                                    point,
                                    gesture.size[1],
                                    gesture.radius,
                                )? {
                                    if !dab.dabs.is_empty() {
                                        editor.paint_prepared(
                                            &mut paint.preview,
                                            &dab.dabs,
                                            gesture.strength,
                                            &context,
                                        )?;
                                        path.accept(dab);
                                    }
                                }
                            }
                            editor.finish_stroke(&mut paint.preview)?;
                            Ok(c)
                        }
                        WorkKind::PaintHistory(mut c, redo) => {
                            let paint=c.paint_draft_mut().ok_or("No active weight editor")?;
                            paint
                                .weight_editor
                                .as_mut()
                                .ok_or("No active weight editor")?
                                .undo(&mut paint.preview, redo)?;
                            Ok(c)
                        }
                        WorkKind::ResetWeights(mut c) => {
                            let paint=c.paint_draft_mut().ok_or("No active weight editor")?;
                            paint
                                .weight_editor
                                .as_mut()
                                .ok_or("No active weight editor")?
                                .reset(&mut paint.preview)?;
                            Ok(c)
                        }
                        WorkKind::FinishWeights(mut c) => {
                            c.draft.finish_weights()?;
                            c.weight_test=None;c.last_weight_test=None;
                            Ok(c)
                        }
                        WorkKind::WeightTest(mut c,clip)=>{
                            if c.draft.weight_editor.is_none(){return Err("No active weight editor".into());}
                            c.weight_test=if let Some(clip)=clip {
                                let path=worker_assets.path(&clip.file)?;
                                let bytes=crate::import_scene::read(&path,64*1024*1024)?;
                                let animation=crate::display_adjustment::weight_test_animation(&bytes,&c.draft.tracking_name,c.draft.fitted_scale)?;
                                if !animation.duration.is_finite() || animation.duration<=0. {return Err("Invalid weight test duration".into());}
                                c.last_weight_test=Some(clip.file.clone());
                                Some(WeightTestPlayback{clip,animation:Arc::new(animation),time:0.,playing:true})
                            } else {None};
                            Ok(c)
                        }
                    }.map(|mut c|{
                        if c.draft.weight_editor.is_none(){c.weight_test=None;c.last_weight_test=None;}
                        c
                    })
                })();
                if out.send(Reply { job, result, branch_error_code }).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let authority = RiggingAuthority {
        state: state.clone(),
        tx: tx.clone(),
        incoming: incoming.clone(),
        assets: assets.clone(),
        observations: observations.clone(),
        shared: shared.clone(),
    };
    let a = state.clone();
    let sender = tx.clone();
    let inbox = incoming.clone();
    let st = status.clone();
    let rerig_choice = rerig.clone();
    choose.connect_clicked(move |b| {
        if a.borrow().pending
            || a.borrow().dialog_open
            || a.borrow().rollback.is_some()
            || inbox.borrow_mut().active()
        {
            return;
        }
        a.borrow_mut().dialog_open = true;
        let geometry_only = rerig_choice.is_active();
        let (job, revision, family) = {
            let state = a.borrow();
            (state.job, state.revision, state.family)
        };
        // In-process GTK browser, not a portal on a different/private D-Bus.
        let dlg = gtk::FileChooserDialog::new(
            Some("Choose one model and any required companion resources"),
            b.root().and_downcast::<gtk::Window>().as_ref(),
            gtk::FileChooserAction::Open,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Import", gtk::ResponseType::Accept),
            ],
        );
        dlg.set_modal(true);
        dlg.set_select_multiple(true);
        dlg.set_default_size(850, 580);
        let home = std::env::var_os("M2M_UI_FILE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(gtk::glib::home_dir);
        if home != gtk::glib::home_dir() {
            let _ = dlg.add_shortcut_folder(&gtk::gio::File::for_path(&home));
        }
        let initial = a
            .borrow()
            .last_import_dir
            .clone()
            .filter(|p| p.is_dir())
            .unwrap_or(home);
        let _ = dlg.set_current_folder(Some(&gtk::gio::File::for_path(initial)));
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Models and common companion resources"));
        for suffix in [
            "*.glb", "*.fbx", "*.gltf", "*.GLB", "*.FBX", "*.GLTF", "*.bin", "*.png", "*.jpg",
            "*.jpeg",
        ] {
            filter.add_pattern(suffix);
        }
        dlg.add_filter(&filter);
        let all = gtk::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        dlg.add_filter(&all);
        let a = a.clone();
        let sender = sender.clone();
        let st = st.clone();
        let guard = a.clone();
        let button = b.downgrade();
        let status = st.clone();
        crate::file_access::Browser::in_process(dlg).run(&status, move || {
            let state = guard.borrow();
            button.upgrade().is_some_and(|b| b.is_mapped())
                && state.dialog_open && !state.pending && state.rollback.is_none()
                && state.job == job && state.revision == revision && state.family == family
        }, move |selection| {
            let mut s = a.borrow_mut();
            s.dialog_open = false;
            if let Some(selection) = selection {
                match selection.inputs() {
                    Ok(files) if !files.paths().is_empty() => {
                        s.last_import_dir = files.paths()[0].parent().map(PathBuf::from);
                        let family = s.family;
                        if let Err(e) = s.queue(
                            &sender, WorkKind::Import(files, family, geometry_only), false,
                        ) {
                            st.set_text(&e);
                        }
                    }
                    Ok(_) => st.set_text("Choose local model and companion files"),
                    Err(e) => st.set_text(&e),
                }
            }
        });
    });
    // Dolphin and other native file managers publish the standard URI list.
    // Use the identical local path/companion validation and staged worker as
    // the chooser; reject non-local URLs and oversized payloads.
    let drop_target = gtk::DropTargetAsync::new(
        Some(gdk::ContentFormats::new(&["text/uri-list"])),
        gdk::DragAction::COPY,
    );
    let a = state.clone();
    let sender = tx.clone();
    let inbox = incoming.clone();
    let st = status.clone();
    let rerig_drop = rerig.clone();
    drop_target.connect_drop(move |_, drop, _, _| {
        if a.borrow().pending
            || a.borrow().dialog_open
            || a.borrow().rollback.is_some()
            || inbox.borrow_mut().active()
        {
            return false;
        }
        a.borrow_mut().dialog_open = true;
        let geometry_only = rerig_drop.is_active();
        let (expected_job, expected_revision) = { let s = a.borrow(); (s.job, s.revision) };
        let a = a.clone();
        let sender = sender.clone();
        let st = st.clone();
        let drop = drop.clone();
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                let (stream, _) = drop
                    .read_future(&["text/uri-list"], glib::Priority::DEFAULT)
                    .await
                    .map_err(|e| e.to_string())?;
                let mut bytes = vec![];
                loop {
                    let part = stream
                        .read_bytes_future(4096, glib::Priority::DEFAULT)
                        .await
                        .map_err(|e| e.to_string())?;
                    if part.is_empty() {
                        break;
                    }
                    if bytes.len() + part.len() > 65536 {
                        return Err("Dropped file list exceeds 64 KiB".into());
                    }
                    bytes.extend_from_slice(part.as_ref());
                }
                parse_model_drop(&bytes).and_then(crate::file_access::checked_model_drop)
            }
            .await;
            let mut s = a.borrow_mut();
            s.dialog_open = false;
            let accepted = result.and_then(|files| {
                if crate::file_access::flatpak()
                    && (s.job != expected_job || s.revision != expected_revision)
                {
                    return Err("Model context changed during drop; retry the operation".into());
                }
                s.last_import_dir = files.paths()[0].parent().map(PathBuf::from);
                let family = s.family;
                s.queue(
                    &sender,
                    WorkKind::Import(files, family, geometry_only),
                    false,
                )
                .map(|_| ())
            });
            if let Err(e) = accepted {
                st.set_text(&e);
                drop.finish(gdk::DragAction::empty());
            } else {
                drop.finish(gdk::DragAction::COPY);
            }
        });
        true
    });
    root.add_controller(drop_target);
    let a = state.clone();
    let inbox = incoming.clone();
    let observe = observations.clone();
    let st = status.clone();
    clear_model.connect_clicked(move |_| {
        if inbox.borrow_mut().active() {
            return;
        }
        let mut s = a.borrow_mut();
        if s.pending || s.dialog_open || s.rollback.is_some() {
            return;
        }
        if let Some(c)=s.current.as_ref() {
            if let Some(review)=c.branch_review.as_ref() {
                if !review.can_discard_source(&c.draft) {
                    st.set_text("Undo/cancel reviewed branch first");
                    return;
                }
            }
        }
        s.discard_model();
        observe.clear("Use Your Model");
        st.set_text("Choose another model");
    });
    for (b, alignment) in [(&back_alignment, true), (&back_edit, false)] {
        let a = state.clone();
        let inbox = incoming.clone();
        let sender = tx.clone();
        let st = status.clone();
        b.connect_clicked(move |_| {
            if inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            let Some(c) = s.current.as_ref().cloned() else {
                return;
            };
            let work = if alignment {
                WorkKind::ReturnAlignment(c)
            } else {
                WorkKind::ReturnEdit(c)
            };
            if let Err(e) = s.queue(&sender, work, false) {
                st.set_text(&e);
            }
        });
    }
    let a = state.clone();
    let sender = tx.clone();
    let inbox = incoming.clone();
    let st = status.clone();
    let spins = position_spins.clone();
    apply_position.connect_clicked(move |_| {
        if inbox.borrow_mut().active() {
            return;
        }
        let mut s = a.borrow_mut();
        let Some(c) = s
            .current
            .as_ref()
            .filter(|c| !c.draft.bound && c.draft.editor.is_none())
            .cloned()
        else {
            return;
        };
        let values = std::array::from_fn(|i| spins[i].value());
        if let Err(e) = s.queue(
            &sender,
            WorkKind::Transform(c, ModelTransform::Translate(values)),
            false,
        ) {
            st.set_text(&e);
        }
    });
    let position_revision = Rc::new(Cell::new(None::<u64>));
    for (b, action) in &transformations {
        let a = state.clone();
        let sender = tx.clone();
        let inbox = incoming.clone();
        let st = status.clone();
        let action = *action;
        b.connect_clicked(move |_| {
            if inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            if s.pending || s.dialog_open || s.rollback.is_some() {
                return;
            }
            if let Some(c) = s
                .current
                .as_ref()
                .filter(|c| !c.draft.bound && c.draft.editor.is_none())
            {
                let candidate = c.clone();
                if let Err(e) = s.queue(&sender, WorkKind::Transform(candidate, action), false) {
                    st.set_text(&e);
                }
            }
        });
    }
    let a = state.clone();
    let sender = tx.clone();
    let st = status.clone();
    let inbox = incoming.clone();
    enter_edit.connect_clicked(move |_| {
        if inbox.borrow_mut().active() {
            return;
        }
        let mut s = a.borrow_mut();
        let Some(c) = s
            .current
            .as_ref()
            .filter(|c| !c.draft.bound && c.draft.editor.is_none())
            .cloned()
        else {
            return;
        };
        if let Err(e) = s.queue(&sender, WorkKind::BeginEdit(c), false) {
            st.set_text(&e);
        }
    });
    let mode_guard = Rc::new(Cell::new(false));
    for (widget, is_mirror) in [(&mirror, true), (&move_children, false)] {
        let a = state.clone();
        let guard = mode_guard.clone();
        let inbox = incoming.clone();
        widget.connect_toggled(move |w| {
            if guard.get() || inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            if s.pending || s.rollback.is_some() || s.dialog_open {
                return;
            }
            let Some(editor) = s
                .current
                .as_mut()
                .filter(|c| !c.draft.bound && c.geometry_review.is_none())
                .and_then(|c| c.draft.editor.as_mut())
            else {
                return;
            };
            let value = if is_mirror {
                w.is_active()
            } else {
                !w.is_active()
            };
            let field = if is_mirror {
                &mut editor.mirror
            } else {
                &mut editor.independent
            };
            if *field != value {
                *field = value;
                s.revision = s.revision.wrapping_add(1);
            }
        });
    }
    let bone_rows = Rc::new(RefCell::new(Vec::<usize>::new()));
    let hover_label = label("", "status-text");
    hover_label.set_halign(gtk::Align::Center);
    hover_label.set_valign(gtk::Align::Start);
    hover_label.set_margin_top(48);
    hover_label.set_visible(false);
    hover_label.set_can_target(false);
    viewport.add_overlay(&hover_label);
    #[derive(Clone)]
    struct BoneDrag {
        frame: crate::app_state::PageObservation,
        joint: usize,
        origin: [f64; 2],
        size: [f64; 2],
        revision: u64,
        last: m2m_skeleton_edit::math::Vec3,
        local: Option<[f64; 3]>,
    }
    let active_drag = Rc::new(RefCell::new(None::<BoneDrag>));
    let active_brush = Rc::new(RefCell::new(None::<BrushGesture>));
    let camera_start = Rc::new(Cell::new((0., 0.)));
    let dragging_camera = Rc::new(Cell::new(false));
    let dimensions = |p: &gtk::Picture| {
        let scale = p.scale_factor().max(1);
        [
            (p.width() * scale).max(16) as u32,
            (p.height() * scale).max(16) as u32,
        ]
    };
    let update_drag = {
        let a = state.clone();
        let active = active_drag.clone();
        let picture = pic.clone();
        let st = status.clone();
        Rc::new(move |dx: f64, dy: f64| {
            let mut active = active.borrow_mut();
            let Some(d) = active.as_mut() else {
                return;
            };
            let mut s = a.borrow_mut();
            let Some(receipt) = d.frame.render.editor_frame else {
                return;
            };
            if s.revision != d.revision
                || s.generation != receipt.requested.generation
                || dimensions(&picture) != receipt.requested.dimensions
                || s.yaw != receipt.requested.yaw
                || s.pitch != receipt.requested.pitch
                || s.zoom != receipt.requested.zoom
                || s.pan != receipt.requested.pan
                || s.camera_anchor != receipt.requested.camera_anchor
                || s.orthographic != receipt.requested.orthographic
            {
                d.local = None;
                s.drag_preview = None;
                return;
            }
            let Some(c) = s.current.as_ref() else {
                return;
            };
            let Some(editor) = c.draft.editor.as_ref() else {
                return;
            };
            let Some(b) = d
                .frame
                .render
                .editor_bones
                .as_ref()
                .and_then(|b| b.get(d.joint))
            else {
                return;
            };
            let x = (d.origin[0] + dx) / d.size[0];
            let y = (d.origin[1] + dy) / d.size[1];
            if let Some((world, local)) = rigging_drag::target(
                &d.frame,
                &c.draft.mesh,
                &c.draft.preview,
                c.draft.model_bounds(),
                b,
                d.last,
                [x, y],
            ) {
                match editor.drag_preview(&c.draft.preview, c.draft.family.key(), d.joint, local) {
                    Ok(rows) => {
                        d.last = world;
                        d.local = Some(local);
                        s.drag_preview = Some(rows);
                    }
                    Err(e) => st.set_text(&e),
                }
            }
        })
    };
    let orbit = gtk::GestureDrag::new();
    orbit.set_button(1);
    let a = state.clone();
    let auth = authority.clone();
    let picture = pic.clone();
    let active = active_drag.clone();
    let start = camera_start.clone();
    let camera = dragging_camera.clone();
    let obs = observations.clone();
    let update = update_drag.clone();
    let hover = hover_label.clone();
    let select = bone_select.clone();
    let rows = bone_rows.clone();
    let brush = active_brush.clone();
    let radius = weight_radius.clone();
    let paint_strength = weight_strength.clone();
    let paint_mode = weight_mode.clone();
    let paint_mirror = weight_mirror.clone();
    orbit.connect_drag_begin(move |_, x, y| {
        camera.set(false);
        let size = [f64::from(picture.width()), f64::from(picture.height())];
        let paint_stage = a
            .borrow()
            .current
            .as_ref()
            .is_some_and(|c| c.paint_draft().is_some() && c.weight_test.is_none());
        if paint_stage {
            if size[0] > 0. && size[1] > 0. {
                if let Some(f) = auth.accepted_rig_frame(dimensions(&picture), true) {
                    let mut s = a.borrow_mut();
                    let j = s
                        .current
                        .as_ref()
                        .and_then(|c| c.paint_draft()).and_then(|d|d.weight_editor.as_ref())
                        .map(|w| w.selected);
                    if let Some(joint) = j {
                        let mode = match paint_mode.selected() {
                            0 => WeightMode::Add,
                            1 => WeightMode::Subtract,
                            _ => WeightMode::Smooth,
                        };
                        let mut gesture = BrushGesture {
                            frame: f,
                            origin: [x, y],
                            size,
                            revision: s.revision,
                            points: vec![],
                            joint,
                            strength: paint_strength.value(),
                            radius: radius.value(),
                            mode,
                            mirror: paint_mirror.is_active(),
                            overflow: false,
                        };
                        gesture.sample(0., 0.);
                        *brush.borrow_mut() = Some(gesture);
                        s.pointer_edit = true;
                        picture.set_cursor_from_name(Some("crosshair"));
                        obs.pointer("Use Your Model", "weight", true);
                    }
                }
            }
            return;
        }
        if size[0] > 0. && size[1] > 0. {
            if let Some(f) = auth.accepted_editor_frame(dimensions(&picture)) {
                if let Some(j) = rigging_drag::pick(&f, x / size[0], y / size[1]) {
                    let mut s = a.borrow_mut();
                    if let Some(c) = s.current.as_ref() {
                        if let Some(editor) = c.draft.editor.as_ref() {
                            let name = &c.draft.preview.joint_names[j];
                            if name != "root" && editor.selectable(name) {
                                if let Some(b) =
                                    f.render.editor_bones.as_ref().and_then(|v| v.get(j))
                                {
                                    if b.parent_world.is_some() {
                                        let last = m2m_skeleton_edit::math::Vec3(
                                            b.world.transform_point([0.; 3]),
                                        );
                                        if let Some(pos) =
                                            rows.borrow().iter().position(|v| *v == j)
                                        {
                                            select.set_selected(pos as u32);
                                        }
                                        hover.set_text(name);
                                        hover.set_visible(true);
                                        picture.set_cursor_from_name(Some("grabbing"));
                                        *active.borrow_mut() = Some(BoneDrag {
                                            frame: f,
                                            joint: j,
                                            origin: [x, y],
                                            size,
                                            revision: s.revision,
                                            last,
                                            local: None,
                                        });
                                        s.pointer_edit = true;
                                        obs.pointer("Use Your Model", "bone", true);
                                        drop(s);
                                        update(0., 0.);
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let s = a.borrow();
        if s.pointer_edit {
            return;
        }
        start.set((s.yaw, s.pitch));
        camera.set(true);
        obs.pointer("Use Your Model", "orbit", true);
    });
    let a = state.clone();
    let active = active_drag.clone();
    let start = camera_start.clone();
    let camera = dragging_camera.clone();
    let update = update_drag.clone();
    let brush = active_brush.clone();
    orbit.connect_drag_update(move |_, dx, dy| {
        if let Some(gesture) = brush.borrow_mut().as_mut() {
            gesture.sample(dx, dy);
            return;
        }
        if active.borrow().is_some() {
            update(dx, dy);
        } else if camera.get() {
            let mut s = a.borrow_mut();
            let (yaw, pitch) = start.get();
            s.yaw = yaw - dx as f32 * 0.006;
            s.pitch = (pitch + dy as f32 * 0.006).clamp(-1.565, 1.565);
        }
    });
    let a = state.clone();
    let active = active_drag.clone();
    let camera = dragging_camera.clone();
    let update = update_drag.clone();
    let obs = observations.clone();
    let sender = tx.clone();
    let pic_end = pic.clone();
    let hover = hover_label.clone();
    let st = status.clone();
    let brush = active_brush.clone();
    orbit.connect_drag_end(move |_, dx, dy| {
        if let Some(mut gesture) = brush.borrow_mut().take() {
            gesture.sample(dx, dy);
            let mut s = a.borrow_mut();
            s.pointer_edit = false;
            obs.pointer("Use Your Model", "weight", false);
            pic_end.set_cursor_from_name(None);
            let valid = gesture.frame.render.editor_frame.is_some_and(|r| {
                s.revision == gesture.revision
                    && s.generation == r.requested.generation
                    && dimensions(&pic_end) == r.requested.dimensions
                    && s.yaw == r.requested.yaw
                    && s.pitch == r.requested.pitch
                    && s.zoom == r.requested.zoom
                    && s.pan == r.requested.pan
                    && s.camera_anchor == r.requested.camera_anchor
                    && s.orthographic == r.requested.orthographic
            });
            if gesture.overflow {
                st.set_text("Stroke exceeded bounded sample count; try a shorter stroke");
            } else if valid {
                if let Some(c) = s.current.as_ref().cloned() {
                    if let Err(e) = s.queue(&sender, WorkKind::Brush(c, Box::new(gesture)), false) {
                        st.set_text(&e)
                    }
                }
            }
            camera.set(false);
            return;
        }
        if active.borrow().is_some() {
            update(dx, dy);
            let drag = active.borrow_mut().take().expect("active Create drag");
            let mut s = a.borrow_mut();
            s.pointer_edit = false;
            s.drag_preview = None;
            if s.revision == drag.revision {
                if let (Some(local), Some(c)) = (drag.local, s.current.as_ref().cloned()) {
                    if let Err(e) = s.queue(
                        &sender,
                        WorkKind::EditBone(c, drag.joint, EditMode::Translate, local.to_vec()),
                        false,
                    ) {
                        st.set_text(&e);
                    }
                }
            }
            obs.pointer("Use Your Model", "bone", false);
            hover.set_visible(false);
            pic_end.set_cursor_from_name(None);
        }
        camera.set(false);
        obs.pointer("Use Your Model", "orbit", false);
    });
    let a = state.clone();
    let active = active_drag.clone();
    let camera = dragging_camera.clone();
    let obs = observations.clone();
    let p = pic.clone();
    let hover = hover_label.clone();
    let brush = active_brush.clone();
    orbit.connect_cancel(move |_, _| {
        brush.borrow_mut().take();
        obs.pointer("Use Your Model", "weight", false);
        active.borrow_mut().take();
        let mut s = a.borrow_mut();
        s.pointer_edit = false;
        s.drag_preview = None;
        camera.set(false);
        obs.pointer("Use Your Model", "bone", false);
        obs.pointer("Use Your Model", "orbit", false);
        hover.set_visible(false);
        p.set_cursor_from_name(None);
    });
    pic.add_controller(orbit);
    let motion = gtk::EventControllerMotion::new();
    let a = state.clone();
    let auth = authority.clone();
    let p = pic.clone();
    let hover = hover_label.clone();
    motion.connect_motion(move |_, x, y| {
        if a.borrow().pointer_edit {
            return;
        }
        let candidate = auth
            .accepted_editor_frame(dimensions(&p))
            .and_then(|f| {
                rigging_drag::pick(&f, x / f64::from(p.width()), y / f64::from(p.height()))
            })
            .and_then(|j| {
                let s = a.borrow();
                let c = s.current.as_ref()?;
                let e = c.draft.editor.as_ref()?;
                let name = c.draft.preview.joint_names.get(j)?;
                (name != "root" && e.selectable(name)).then(|| name.clone())
            });
        if let Some(name) = candidate {
            hover.set_text(&name);
            hover.set_visible(true);
            p.set_cursor_from_name(Some("grab"));
        } else {
            hover.set_visible(false);
            p.set_cursor_from_name(None);
        }
    });
    let p = pic.clone();
    let hover = hover_label.clone();
    let a = state.clone();
    motion.connect_leave(move |_| {
        if !a.borrow().pointer_edit {
            hover.set_visible(false);
            p.set_cursor_from_name(None);
        }
    });
    pic.add_controller(motion);
    let edit_display_key = Rc::new(Cell::new(None::<(u64, u32, u32)>));
    let bone_list_family = Cell::new(None::<SkeletonType>);
    let a = state.clone();
    let sender = tx.clone();
    let st = status.clone();
    let inbox = incoming.clone();
    let rows = bone_rows.clone();
    let select = bone_select.clone();
    let mode = edit_mode.clone();
    let values = edit_values.clone();
    let displayed = edit_display_key.clone();
    apply_bone.connect_clicked(move |_| {
        if inbox.borrow_mut().active() {
            return;
        }
        let mut s = a.borrow_mut();
        // GTK selection/focus input and MCP commits can arrive between ticks.
        // Never apply text that was populated for a different revision,
        // dropdown row or transform mode, even if its components are legal.
        if displayed.get() != Some((s.revision, select.selected(), mode.selected())) {
            st.set_text("Joint selection or rig changed; review the refreshed local values before applying");
            return;
        }
        let Some(j) = rows.borrow().get(select.selected() as usize).copied() else {
            return;
        };
        let m = match mode.selected() {
            0 => EditMode::Translate,
            1 => EditMode::Rotate,
            _ => return,
        };
        let v = match local_bone_values(&values.text(), m) {
            Ok(values) => values,
            Err(e) => {
                st.set_text(e);
                return;
            }
        };
        let Some(c) = s
            .current
            .as_ref()
            .filter(|c| !c.draft.bound && c.draft.editor.is_some())
            .cloned()
        else {
            return;
        };
        if let Err(e) = s.queue(&sender, WorkKind::EditBone(c, j, m, v), false) {
            st.set_text(&e);
        }
    });
    for (widget, redo) in [(&undo_bone, false), (&redo_bone, true)] {
        let a = state.clone();
        let sender = tx.clone();
        let st = status.clone();
        let inbox = incoming.clone();
        widget.connect_clicked(move |_| {
            if inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            let Some(c) = s
                .current
                .as_ref()
                .filter(|c| !c.draft.bound && c.draft.editor.is_some())
                .cloned()
            else {
                return;
            };
            if let Err(e) = s.queue(&sender, WorkKind::EditHistory(c, redo), false) {
                st.set_text(&e);
            }
        });
    }
    let scale_guard = Rc::new(Cell::new(false));
    let pending_scale = Rc::new(Cell::new(None::<(f64, std::time::Instant, u64)>));
    let g = scale_guard.clone();
    let pending = pending_scale.clone();
    let val = scale_value.clone();
    let scale_state = state.clone();
    scale_slider.connect_value_changed(move |w| {
        if g.get() {
            return;
        }
        let v = (w.value() * 100.).round() / 100.;
        val.set_text(&format!("{:.0}%", v * 100.));
        pending.set(Some((
            v,
            std::time::Instant::now(),
            scale_state.borrow().revision,
        )));
    });
    let pending = pending_scale.clone();
    let slider = scale_slider.clone();
    let val = scale_value.clone();
    let scale_state = state.clone();
    scale_reset.connect_clicked(move |_| {
        slider.set_value(1.);
        val.set_text("100%");
        pending.set(Some((
            1.,
            std::time::Instant::now(),
            scale_state.borrow().revision,
        )));
    });
    {
        let a = state.clone();
        let sender = tx.clone();
        let inbox = incoming.clone();
        let st = status.clone();
        let pending = pending_scale.clone();
        auto_fit.connect_clicked(move |_| {
            if inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            let Some(c) = s
                .current
                .as_ref()
                .filter(|c| !c.draft.bound && c.draft.editor.is_none())
                .cloned()
            else {
                return;
            };
            pending.set(None);
            if let Err(e) = s.queue(&sender, WorkKind::AutoFitTemplate(c), false) {
                st.set_text(&e);
            }
        });
    }
    // These controls are only a typed selection UI. Both requests go
    // through the existing staged worker and actual native frame gate.
    {
        let a=state.clone();let controller=authority.clone();let sender=tx.clone();
        let inbox=incoming.clone();let st=status.clone();let form=candidate_form.clone();
        candidate_form.choose_support.connect_clicked(move |_|{
            if inbox.borrow_mut().active()||controller.observations.interacting("Use Your Model"){return;}
            let selection=match form.support_selection(){Ok(s)=>s,Err(e)=>{st.set_text(e);return;}};
            let now=controller.value();
            let Some(token)=now["state_token"].as_str() else {return;};
            let mut s=a.borrow_mut();
            if s.pending||s.dialog_open||s.rollback.is_some()||s.pointer_edit{return;}
            let Some(c)=s.current.as_ref()else{return;};
            // Existing unaccepted/accepted preview must be resolved rather
            // than silently discarded by changing proximity support.
            let Some(review)=c.branch_review.as_ref().filter(|r|r.phase()=="open")else{
                st.set_text("Resolve the current geometry preview before changing support");return;
            };
            if selection.review_token!=review.token()||now["branch_review"]["geometry_generation"].as_str()!=Some(selection.source_generation.as_str()){
                st.set_text("Stale support selection; reopen the exact current review");return;
            }
            let work=WorkKind::BranchSupport(c.clone(),selection,token.to_owned());
            if let Err(e)=s.queue(&sender,work,false){st.set_text(&e);}
        });
    }
    {
        let a=state.clone();let controller=authority.clone();let sender=tx.clone();
        let inbox=incoming.clone();let st=status.clone();let form=candidate_form.clone();
        candidate_form.preview.connect_clicked(move |_|{
            if inbox.borrow_mut().active()||controller.observations.interacting("Use Your Model"){return;}
            let selection=match form.preview_selection(){Ok(s)=>s,Err(e)=>{st.set_text(e);return;}};
            let now=controller.value();
            let Some(token)=now["state_token"].as_str() else {return;};
            let mut s=a.borrow_mut();
            if s.pending||s.dialog_open||s.rollback.is_some()||s.pointer_edit{return;}
            if !s.bones {st.set_text("Enable Bones to review this actual candidate");return;}
            let Some(c)=s.current.as_ref()else{return;};
            let Some(review)=c.branch_review.as_ref().filter(|r|matches!(r.phase(),"open"|"preview"))else{
                st.set_text("Open or preview the exact current review first");return;
            };
            if selection.review_token!=review.token()||now["branch_review"]["geometry_generation"].as_str()!=Some(selection.source_generation.as_str()){
                st.set_text("Stale candidate selection; choose the current verified path");return;
            }
            let work=WorkKind::BranchCandidatePreview(c.clone(),selection,token.to_owned());
            if let Err(e)=s.queue(&sender,work,false){st.set_text(&e);}
        });
    }
    for (widget,action) in [
        (&open_branch,BranchAction::Open),(&branch_preview_button,BranchAction::Preview),
        (&branch_accept,BranchAction::Accept),(&branch_undo,BranchAction::Undo),
        (&branch_redo,BranchAction::Redo),(&branch_cancel,BranchAction::Cancel),
    ] {
        let a=state.clone();let controller=authority.clone();let sender=tx.clone();
        let inbox=incoming.clone();let st=status.clone();let input=branch_intent.clone();
        widget.connect_clicked(move |_|{
            if inbox.borrow_mut().active()||controller.observations.interacting("Use Your Model"){return;}
            let token=controller.value()["state_token"].as_str().unwrap_or("").to_owned();
            let mut s=a.borrow_mut();
            if s.pending||s.dialog_open||s.rollback.is_some()||s.pointer_edit{return;}
            let Some(c)=s.current.as_ref() else{return;};
            if matches!(action,BranchAction::Preview|BranchAction::Accept|BranchAction::Redo)&&!s.bones {
                st.set_text("Enable Bones to review this actual candidate"); return;
            }
            let (intent,intents)=if action==BranchAction::Preview {
                let buf=input.buffer();let text=buf.text(&buf.start_iter(),&buf.end_iter(),false);
                if text.len()>2*1024*1024 {st.set_text("Reviewed intent exceeds input budget");return;}
                match serde_json::from_str::<PastedBranchIntent>(text.as_str()) {
                    Ok(i) if c.branch_review.as_ref().is_some_and(|r|r.token()==i.expected_review_token) => (i.intent,i.intents),
                    Ok(_) => {st.set_text("Stale reviewed intent: copy this exact review token and regenerate the explicit proposal");return;},
                    Err(e)=>{st.set_text(&format!("Supply an explicit reviewed intent and its review token; no automatic discovery: {e}"));return;}
                }
            }else{(None,None)};
            let review=c.branch_review.as_ref();
            let request=BranchRequest {expected_state_token:token,action,
                expected_review_token:review.map(|r|r.token().to_owned()),
                expected_proposal_token:if matches!(action,BranchAction::Accept|BranchAction::Undo|BranchAction::Redo){review.and_then(|r|r.proposal_token().map(str::to_owned))}else{None},
                intent,intents};
            match branch_work(c,s.revision,request) {
                Ok(work)=>{if let Err(e)=s.queue(&sender,work,false){st.set_text(&e);}},
                Err((_,e))=>st.set_text(&e),
            }
        });
    }
    for (widget, action) in [
        (&suggest_geometry, 0),
        (&geometry_preview_button, 1),
        (&geometry_accept, 2),
        (&geometry_cancel, 3),
    ] {
        let a = state.clone();
        let sender = tx.clone();
        let inbox = incoming.clone();
        let st = status.clone();
        let select = geometry_select.clone();
        widget.connect_clicked(move |_| {
            if inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            let Some(c) = s
                .current
                .as_ref()
                .filter(|c| !c.draft.bound && c.draft.editor.is_some() && !c.has_prebind_preview())
                .cloned()
            else {
                return;
            };
            let work = match action {
                0 if c.geometry_review.is_none() => WorkKind::SuggestGeometry(c),
                1 if c.geometry_review.is_some() => {
                    let chosen = select.selected() as usize;
                    if let Some(review) = &c.geometry_review {
                        if let Err(e) = review.proposal(chosen) {
                            st.set_text(&e);
                            return;
                        }
                    }
                    WorkKind::PreviewGeometry(c, chosen)
                }
                2 if c.geometry_review.is_some() => {
                    let preview = c.geometry_review.as_ref().and_then(|r| r.preview.as_ref().map(|(i, _)| *i));
                    if !selected_preview_matches(preview, select.selected()) {
                        st.set_text("Preview this exact selected chain before accepting");
                        return;
                    }
                    WorkKind::AcceptGeometry(c)
                }
                3 if c.geometry_review.is_some() => WorkKind::CancelGeometry(c),
                _ => return,
            };
            if let Err(e) = s.queue(&sender, work, false) {
                st.set_text(&e);
            }
        });
    }
    let geometry_report_key = Rc::new(Cell::new(0usize));
    let geometry_preview_key = Cell::new(None::<usize>);
    let hand_guard = Rc::new(Cell::new(false));
    let g = hand_guard.clone();
    let a = state.clone();
    let sender = tx.clone();
    let st = status.clone();
    let inbox = incoming.clone();
    hand_select.connect_selected_notify(move |w| {
        if g.get() || inbox.borrow_mut().active() {
            return;
        }
        let Some(&hand) = HandSkeletonType::ALL.get(w.selected() as usize) else {
            return;
        };
        let mut s = a.borrow_mut();
        let Some(c) = s
            .current
            .as_ref()
            .filter(|c| {
                c.draft.family == SkeletonType::Human
                    && !c.draft.bound
                    && c.draft.editor.is_none()
                    && c.draft.hand_type != hand
            })
            .cloned()
        else {
            return;
        };
        if let Err(e) = s.queue(
            &sender,
            WorkKind::Refit(c, SkeletonType::Human, None, Some(hand), false),
            false,
        ) {
            st.set_text(&e);
        }
    });
    let selector_guard = Rc::new(Cell::new(false));
    let a = state.clone();
    let sender = tx.clone();
    let rows = families.clone();
    let guard = selector_guard.clone();
    let inbox = incoming.clone();
    let st = status.clone();
    actual.connect_selected_notify(move |w| {
        if guard.get() {
            return;
        }
        let Some(family) = rows.get(w.selected() as usize).copied() else {
            return;
        };
        let mut s = a.borrow_mut();
        if s.pending || s.dialog_open || s.rollback.is_some() || inbox.borrow_mut().active() {
            return;
        }
        if let Some(c) = &s.current {
            if c.draft.family == family {
                return;
            }
            if c.draft.bound || c.draft.editor.is_some() {
                st.set_text("Template refit requires idle alignment");
                return;
            }
            let candidate = c.clone();
            if let Err(e) = s.queue(
                &sender,
                WorkKind::Refit(candidate, family, None, None, false),
                false,
            ) {
                st.set_text(&e);
            }
        } else if s.family != family {
            s.family = family;
            s.revision = s.revision.wrapping_add(1);
        }
    });
    let a = state.clone();
    let sender = tx.clone();
    let inbox = incoming.clone();
    let st = status.clone();
    let refs = assets.catalog.reference_models.clone();
    let dropdown = reference_dropdown.clone();
    load_reference.connect_clicked(move |_| {
        if inbox.borrow_mut().active() {
            return;
        }
        let mut s = a.borrow_mut();
        if s.pending || s.dialog_open {
            return;
        }
        if let Some(row) = refs.get(dropdown.selected() as usize) {
            let family = s.family;
            if let Err(e) = s.queue(&sender, WorkKind::Reference(row.id.clone(), family), false) {
                st.set_text(&e);
            }
        }
    });
    let a = state.clone();
    let sender = tx.clone();
    let inbox = incoming.clone();
    let st = status.clone();
    let open_bound_weights=open_weights.clone();
    bind.connect_clicked(move |_| {
        if inbox.borrow_mut().active() {
            return;
        }
        let mut s = a.borrow_mut();
        if s.pending || s.dialog_open {
            return;
        }
        if let Some(c) = &s.current {
            if c.draft.bound || c.draft.editor.is_none() {
                return;
            }
            let candidate = c.clone();
            if let Err(e) = s.queue(
                &sender,
                WorkKind::Bind(candidate, open_bound_weights.is_active()),
                false,
            ) {
                st.set_text(&e);
            }
        }
    });
    for (widget,show) in [(&textured_preview,false),(&weighted_preview,true)]{
        let a=state.clone();let sender=tx.clone();let message=status.clone();
        widget.connect_clicked(move |_|{
            let mut s=a.borrow_mut();
            let Some(c)=s.current.as_ref().filter(|c|!c.draft.bound&&c.draft.editor.is_some()).cloned() else{return;};
            if c.has_prebind_preview()==show{return;}
            if let Err(e)=s.queue(&sender,WorkKind::WeightPreview(c,show),false){message.set_text(&e);}
        });
    }
    {
        let a = state.clone();
        let sender = tx.clone();
        let message = status.clone();
        let inbox = incoming.clone();
        discard_prebind.connect_clicked(move |_| {
            if inbox.borrow_mut().active() {
                return;
            }
            let mut s = a.borrow_mut();
            let Some(c) = s.current.as_ref()
                .filter(|c| c.has_retained_prebind() && !c.has_prebind_preview()).cloned()
            else { return; };
            if let Err(e) = s.queue(&sender, WorkKind::DiscardPrebind(c), false) {
                message.set_text(&e);
            }
        });
    }
    for (widget,test) in [(&paint_mode_button,false),(&test_mode_button,true)]{
        let a=state.clone();let sender=tx.clone();let catalog=assets.clone();let message=status.clone();
        widget.connect_clicked(move |_|{
            let mut s=a.borrow_mut();
            let Some(c)=s.current.as_ref().filter(|c|c.draft.weight_editor.is_some()).cloned() else{return;};
            if c.weight_test.is_some()==test{return;}
            let clip=if test {
                match resolve_weight_test(&catalog,&c,None){Ok(clip)=>Some(clip),Err(e)=>{message.set_text(&e);return;}}
            } else {None};
            if let Err(e)=s.queue(&sender,WorkKind::WeightTest(c,clip),false){message.set_text(&e);}
        });
    }
    let a=state.clone();let sender=tx.clone();let options=test_options.clone();
    let guard=test_guard.clone();let message=status.clone();
    test_animation.connect_selected_notify(move |widget|{
        if guard.get(){return;}
        let Some(clip)=options.borrow().get(widget.selected() as usize).cloned() else{return;};
        let mut s=a.borrow_mut();
        let Some(c)=s.current.as_ref().filter(|c|c.weight_test.as_ref().is_some_and(|t|t.clip.file!=clip.file)).cloned() else{return;};
        if let Err(e)=s.queue(&sender,WorkKind::WeightTest(c,Some(clip)),false){message.set_text(&e);}
    });
    let a=state.clone();
    test_play.connect_clicked(move |_|{
        let mut s=a.borrow_mut();
        if s.pending||s.pointer_edit||s.dialog_open||s.rollback.is_some(){return;}
        if let Some(t)=s.current.as_mut().and_then(|c|c.weight_test.as_mut()){t.playing = !t.playing;}
    });
    let a=state.clone();let guard=test_guard.clone();
    test_seek.connect_value_changed(move |slider|{
        if guard.get(){return;}
        let mut s=a.borrow_mut();
        if s.pending||s.pointer_edit||s.dialog_open||s.rollback.is_some(){return;}
        if let Some(t)=s.current.as_mut().and_then(|c|c.weight_test.as_mut()){
            t.time=(slider.value() as f32/30.).clamp(0.,t.animation.duration);
        }
    });
    let a_weight = state.clone();
    let guard_weight = Rc::new(Cell::new(false));
    let selections = Rc::new(RefCell::new(Vec::<usize>::new()));
    let g = guard_weight.clone();
    let rows = selections.clone();
    let heat_selection_message=status.clone();
    weight_bone.connect_selected_notify(move |w| {
        if g.get() {
            return;
        }
        let Some(j) = rows.borrow().get(w.selected() as usize).copied() else {
            return;
        };
        let mut s = a_weight.borrow_mut();
        if s.pending || s.dialog_open || s.rollback.is_some() || s.pointer_edit {
            return;
        }
        let mirror=s.weight_mirror;
        if let Some(c)=s.current.as_mut().filter(|c|c.weight_test.is_none()) {
            if let Some(editor)=c.paint_draft_mut().and_then(|d|d.weight_editor.as_mut()) {
                let old=editor.selected;
                if old!=j && editor.select(j).is_ok() {
                    match prepared_candidate(c,mirror) {
                        Ok(prepared)=>{
                            s.prepared=Some(prepared);
                            s.generation=s.generation.wrapping_add(1);
                            s.revision=s.revision.wrapping_add(1);
                        }
                        Err(e)=>{
                            if let Some(editor)=c.paint_draft_mut().and_then(|d|d.weight_editor.as_mut()){let _=editor.select(old);}
                            heat_selection_message.set_text(&e);
                            s.error=Some((s.job,e));
                        }
                    }
                }
            }
        }
    });
    let mirror_state=state.clone();
    let mirror_message=status.clone();
    weight_mirror.connect_toggled(move |button| {
        let mut s=mirror_state.borrow_mut();
        if s.pending || s.dialog_open || s.rollback.is_some() || s.pointer_edit {
            return;
        }
        let next=button.is_active();
        if next==s.weight_mirror{return;}
        let Some(c)=&s.current else{return;};
        if c.paint_draft().is_none() || c.weight_test.is_some(){return;}
        match prepared_candidate(c,next){
            Ok(prepared)=>{
                s.weight_mirror=next;
                s.prepared=Some(prepared);
                s.generation=s.generation.wrapping_add(1);
                s.revision=s.revision.wrapping_add(1);
            }
            Err(e)=>{
                mirror_message.set_text(&e);
                let old=s.weight_mirror;
                drop(s);
                button.set_active(old);
            }
        }
    });
    let a_weight = state.clone();
    let sender = tx.clone();
    let message = status.clone();
    let vert = weight_vertex.clone();
    let mode = weight_mode.clone();
    let strength = weight_strength.clone();
    let mirror_weight = weight_mirror.clone();
    apply_weight.connect_clicked(move |_| {
        let mut s = a_weight.borrow_mut();
        let Some(c) = s
            .current
            .as_ref()
            .filter(|c| c.paint_draft().is_some())
            .cloned()
        else {
            return;
        };
        let j = c.paint_draft().and_then(|d|d.weight_editor.as_ref())
            .expect("active weight editor")
            .selected;
        let mode = match mode.selected() {
            0 => WeightMode::Add,
            1 => WeightMode::Subtract,
            _ => WeightMode::Smooth,
        };
        let dab = Dab {
            vertex: vert.value_as_int() as usize,
            falloff: 1.,
        };
        if let Err(e) = s.queue(
            &sender,
            WorkKind::Paint(
                c,
                j,
                vec![dab],
                strength.value(),
                mode,
                mirror_weight.is_active(),
            ),
            false,
        ) {
            message.set_text(&e);
        }
    });
    for (widget, kind) in [
        (&paint_undo, 0),
        (&paint_redo, 1),
        (&reset_paint, 2),
        (&finish_paint, 3),
    ] {
        let a = state.clone();
        let sender = tx.clone();
        let message = status.clone();
        let open_after_bind=open_weights.clone();
        widget.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            let Some(c) = s
                .current
                .as_ref()
                .filter(|c| c.paint_draft().is_some())
                .cloned()
            else {
                return;
            };
            let work = match kind {
                0 => WorkKind::PaintHistory(c, false),
                1 => WorkKind::PaintHistory(c, true),
                2 => WorkKind::ResetWeights(c),
                _ if c.has_prebind_preview()=>WorkKind::Bind(c,open_after_bind.is_active()),
                _ => WorkKind::FinishWeights(c),
            };
            if let Err(e) = s.queue(&sender, work, false) {
                message.set_text(&e);
            }
        });
    }
    let a = state.clone();
    let st = status.clone();
    save.connect_clicked(move |b| {
        let (bytes,branch_export,job,revision) = {
            let mut s = a.borrow_mut();
            if s.pending || s.dialog_open || s.rollback.is_some() || s.pointer_edit {
                return;
            }
            let Some(d) = s.current.as_ref() else {
                return;
            };
            let branch_export=d.branch_review.is_some();
            let result=if let Some(review)=&d.branch_review {review.export().map_err(|(_,e)|e)}else{d.draft.export_full_skin()};
            match result {
                Ok(bytes) => {
                    s.dialog_open = true;
                    (bytes,branch_export,s.job,s.revision)
                }
                Err(e) => {
                    st.set_text(&e);
                    return;
                }
            }
        };
        let parent = b.root().and_downcast::<gtk::Window>();
        let dlg = gtk::FileChooserDialog::new(
            Some("Save textured rigged model"),
            parent.as_ref(),
            gtk::FileChooserAction::Save,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ],
        );
        dlg.set_modal(true);
        dlg.set_default_size(850, 580);
        dlg.set_current_name(if branch_export {"reviewed-branch.glb"}else{"rigged-model.glb"});
        let home = std::env::var_os("M2M_UI_FILE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(gtk::glib::home_dir);
        if home != gtk::glib::home_dir() {
            let _ = dlg.add_shortcut_folder(&gtk::gio::File::for_path(&home));
        }
        let initial = a
            .borrow()
            .last_import_dir
            .clone()
            .filter(|p| p.is_dir())
            .unwrap_or(home);
        let _ = dlg.set_current_folder(Some(&gtk::gio::File::for_path(initial)));
        if !branch_export {crate::full_glb_export::configure_formats(&dlg, true);}
        let a = a.clone();
        let st = st.clone();
        let guard = a.clone();
        let button = b.downgrade();
        let status = st.clone();
        crate::file_access::Browser::in_process(dlg).run(&status, move || {
            let state = guard.borrow();
            button.upgrade().is_some_and(|b| b.is_mapped())
                && state.dialog_open && !state.pending && state.rollback.is_none()
                && state.job == job && state.revision == revision
        }, move |selection| {
            a.borrow_mut().dialog_open = false;
            if let Some(selection) = selection {
                if branch_export {
                    match selection.output().and_then(|target|
                        crate::full_glb_export::write_new_seed_glb_output(&target,&bytes)) {
                        Ok(()) => st.set_text("Saved independent reviewed branch GLB"),
                        Err(e) => st.set_text(&e),
                    }
                } else {
                    crate::full_glb_export::save_async_selection(&selection, bytes, true, st.clone());
                }
            }
        });
    });
    let worker = ViewportWorker::spawn_editor(EditorFrameSource::StaticPrepared);
    let a = state.clone();
    let p = pic.clone();
    let st = status.clone();
    let last = Rc::new(RefCell::new(None::<RenderRequest>));
    let root_weak = root.downgrade();
    let scale_sender = tx.clone();
    let weight_catalog=assets.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let Some(r) = root_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !r.is_mapped() {
            observations.editor_pending("Use Your Model", None);
            if active_drag.borrow_mut().take().is_some() {
                let mut s = a.borrow_mut();
                s.pointer_edit = false;
                s.drag_preview = None;
                observations.pointer("Use Your Model", "bone", false);
            }
            return glib::ControlFlow::Continue;
        }
        let mut s = a.borrow_mut();
        if s.seed_modal_open {
            observations.editor_pending("Use Your Model", None);
            return glib::ControlFlow::Continue;
        }
        let scene_settings = *shared.borrow();
        let now = std::time::Instant::now();
        let dt = now.duration_since(s.clock).as_secs_f32().min(0.1);
        s.clock = now;
        if !s.pending && !s.pointer_edit && s.staged.is_none() {
            if let Some(test)=s.current.as_mut().and_then(|c|c.weight_test.as_mut()) {
                if test.playing {test.time=(test.time+dt).rem_euclid(test.animation.duration);}
            }
        }
        if !s.pointer_edit {
            s.yaw += dt * scene_settings.angular_speed();
        }
        while let Ok(Reply { job, result, branch_error_code }) = received.try_recv() {
            if job != s.job {
                continue;
            }
            if s.cancelled {
                s.pending = false;
                s.cancelled = false;
                s.remote = false;
                continue;
            }
            match result {
                Ok(c) => match prepared_candidate(&c,s.weight_mirror) {
                    Ok(prepared)=>{
                        s.generation = s.generation.wrapping_add(1);
                        s.path = Some(c.draft.model.preview_path().to_path_buf());
                        s.prepared = Some(prepared);
                        s.staged = Some(c);
                    }
                    Err(e)=>{s.failed(job,e.clone());st.set_text(&e);}
                }
                Err(e) => {
                    s.failed(job, e.clone());
                    s.branch_error_code = branch_error_code.map(|code| (job, code));
                    st.set_text(&e);
                }
            }
        }
        let uploading = incoming.borrow_mut().active();
        let busy =
            s.pending || s.dialog_open || s.rollback.is_some() || s.pointer_edit || uploading;
        let branch=s.current.as_ref().and_then(|c|c.branch_review.as_ref());
        let branch_active=branch.is_some();
        branch_section.set_visible(branch_active);
        authored_seed.set_sensitive(!busy&&!branch_active);
        if let Some(review)=branch {
            let phase=review.phase();
            if branch_summary_revision.get()!=Some(s.revision) {
                let text=review.value();
                branch_summary.set_text(&format!("{} · {} source points · {} reviewed branches · {} appended joints · {} selected expanded rows. Geometry findings are read-only; supply explicit rod intent(s) separately.",
                    phase,text["source_point_count"],text["reviewed_branch_count"],text["appended_joint_count"],text["selected_expanded_row_count"]));
                spherical_list.buffer().set_text(&branch_review::spherical_review_labels(&text["geometry_candidate_review"]).join("\n"));
                candidate_form.set_model(review.candidate_form_model());
                branch_context.buffer().set_text(&serde_json::to_string_pretty(&text).unwrap_or_default());
                branch_summary_revision.set(Some(s.revision));
            }
            candidate_form.set_enabled(!busy&&phase=="open",!busy&&s.bones&&matches!(phase,"open"|"preview"));
            branch_intent.set_sensitive(!busy&&matches!(phase,"open"|"preview"));
            branch_preview_button.set_sensitive(!busy&&s.bones&&matches!(phase,"open"|"preview"));
            branch_accept.set_sensitive(!busy&&s.bones&&phase=="preview");
            branch_undo.set_sensitive(!busy&&phase=="accepted");
            branch_redo.set_sensitive(!busy&&s.bones&&phase=="undone");
            branch_cancel.set_sensitive(!busy&&matches!(phase,"open"|"preview"|"undone"));
        } else if branch_summary_revision.replace(None).is_some() {
            branch_context.buffer().set_text("");
            spherical_list.buffer().set_text("");
            candidate_form.set_model(None);
            candidate_form.set_enabled(false,false);
            branch_intent.buffer().set_text("");
        }
        choose.set_sensitive(!busy&&!branch_active);
        rerig.set_sensitive(!busy&&!branch_active);
        reference_dropdown.set_sensitive(!busy&&!branch_active);
        load_reference.set_sensitive(!busy&&!branch_active);
        let bound = s.current.as_ref().is_some_and(|c| c.draft.bound);
        let editing = !branch_active && s
            .current
            .as_ref()
            .is_some_and(|c| c.draft.editor.is_some() && !c.draft.bound);
        let aligning = !branch_active && s.current.is_some() && !bound && !editing;
        // The source controls remain reachable in every stage. Cancelling a
        // chooser or a rejected replacement preserves the accepted model.
        load_section.set_visible(true);
        desc.set_visible(s.current.is_none());
        choose.set_label(if s.current.is_some() {
            "Change model / drop files…"
        } else {
            "Drop 3D model here or browse…"
        });
        clear_model.set_visible(s.current.is_some());
        let discard_required=branch.is_some_and(branch_review::BranchHost::discard_required);
        clear_model.set_label(if discard_required {"Discard invalid source · unload model"}else{"Start over · unload model"});
        clear_model.set_sensitive(!busy&&(!branch_active||discard_required));
        back_edit.set_visible(bound);
        back_edit.set_sensitive(bound && !busy);
        back_alignment.set_sensitive(editing && !busy);
        alignment_section.set_visible(aligning);
        let prebind_active = s
            .current
            .as_ref()
            .is_some_and(Candidate::has_prebind_preview);
        let review = s
            .current
            .as_ref()
            .and_then(|c| c.geometry_review.as_ref().map(|r| (&c.draft, r)));
        let reviewing = review.is_some();
        geometry_section.set_visible(editing && reviewing);
        if let Some((draft, r)) = review {
            let key = Arc::as_ptr(&r.suggestions) as usize;
            if geometry_report_key.get() != key {
                let labels = r.labels(draft);
                let names = labels.iter().map(String::as_str).collect::<Vec<_>>();
                geometry_model.splice(0, geometry_model.n_items(), &names);
                geometry_select.set_selected(gtk::INVALID_LIST_POSITION);
                geometry_report_key.set(key);
                geometry_preview_key.set(None);
            }
            let preview = r.preview.as_ref().map(|(i, _)| *i);
            // Follow an actual newly published preview (including MCP), not
            // every timer tick: users remain free to choose another chain.
            if geometry_preview_key.get() != preview {
                if let Some(i) = preview.and_then(|i| u32::try_from(i).ok()) {
                    geometry_select.set_selected(i);
                }
                geometry_preview_key.set(preview);
            }
            let chosen = geometry_select.selected() as usize;
            let eligible = r.proposal(chosen).is_ok();
            let may_accept = selected_preview_matches(preview, geometry_select.selected());
            geometry_preview_button.set_sensitive(!busy && eligible);
            geometry_accept.set_sensitive(!busy && may_accept);
            geometry_cancel.set_sensitive(!busy);
            geometry_select.set_sensitive(!busy);
            let mut lines=vec![format!("{} existing reference paths. Choose a complete path; locked endpoints stay fixed. No new bones, weights or changes applied.",r.suggestions.paths.len())];
            if let Err(e) = &r.suggestions.report {
                lines.push(format!(
                    "Joint-position review refused: {e:?}. Open or ambiguous mesh topology is not supported. You can continue with manual reference-joint positioning; no new branches were generated."
                ));
            }
            if let Some((i, _)) = &r.preview {
                lines.push(format!(
                    "Private viewport preview: {}. Accept or cancel.",
                    r.labels(draft)[*i]
                ));
                if let Ok(rows) = r.proposal(*i) {
                    for j in rows {
                        lines.push(format!(
                            "{}: [{:.3}, {:.3}, {:.3}] → [{:.3}, {:.3}, {:.3}] m",
                            draft.preview.joint_names[j.joint],
                            j.original[0],
                            j.original[1],
                            j.original[2],
                            j.proposed[0],
                            j.proposed[1],
                            j.proposed[2]
                        ));
                    }
                }
            } else if chosen < r.suggestions.paths.len() {
                lines.push(r.labels(draft)[chosen].clone());
            }
            if preview.is_some() && !may_accept {
                lines.push("Preview the newly selected chain before accepting it.".into());
            }
            let summary = lines.join("\n");
            if geometry_summary.text().as_str() != summary.as_str() {
                geometry_summary.set_text(&summary);
            }
        } else {
            geometry_report_key.set(0);
            geometry_preview_key.set(None);
        }
        preview_actions.set_visible(editing && !reviewing);
        let retained = s
            .current
            .as_ref()
            .is_some_and(Candidate::has_retained_prebind);
        discard_prebind.set_visible(retained && !prebind_active && !reviewing);
        discard_prebind.set_sensitive(retained && !prebind_active && !busy);
        textured_preview.set_sensitive(editing && !busy);
        weighted_preview.set_sensitive(editing && !busy);
        for (button, active) in [
            (&textured_preview, !prebind_active),
            (&weighted_preview, prebind_active),
        ] {
            if active {
                button.add_css_class("tool-btn-on");
            } else {
                button.remove_css_class("tool-btn-on");
            }
        }
        edit_section.set_visible(editing && !prebind_active && !reviewing);
        let weighting = s
            .current
            .as_ref()
            .is_some_and(|c| c.paint_draft().is_some());
        weight_section.set_visible(weighting);
        weight_modes.set_visible(weighting && !prebind_active);
        unavailable.set_text(if prebind_active{"Paint primary bone weights before binding; Textured hides this preview without discarding manual edits."}else{"Paint the actual bound mesh by dragging in the viewport (applied on release). Heat colors show the selected bone weight; Wire toggles topology. Switch to Test to inspect actual deformation."});
        finish_paint.set_label(if prebind_active {
            "Bind reviewed automatic / painted weights"
        } else {
            "Continue to bound export ›"
        });
        let testing = s.current.as_ref().is_some_and(|c| c.weight_test.is_some());
        paint_tools.set_visible(weighting && !testing);
        test_tools.set_visible(weighting && testing);
        paint_mode_button.set_sensitive(weighting && !busy);
        test_mode_button.set_sensitive(weighting && !busy);
        for (button, active) in [(&paint_mode_button, !testing), (&test_mode_button, testing)] {
            if active {
                button.add_css_class("tool-btn-on");
            } else {
                button.remove_css_class("tool-btn-on");
            }
        }
        if let Some(c) = s.current.as_ref().filter(|_| weighting) {
            let next = weight_catalog.weight_test_animations(c.draft.family);
            test_guard.set(true);
            if *test_options.borrow() != next {
                let labels = next.iter().map(|a| a.name.as_str()).collect::<Vec<_>>();
                test_model.splice(0, test_model.n_items(), &labels);
                *test_options.borrow_mut() = next;
            }
            let selected = c.last_weight_test.as_deref();
            let index = test_options
                .borrow()
                .iter()
                .position(|a| Some(a.file.as_str()) == selected)
                .unwrap_or(0);
            test_animation.set_selected(index as u32);
            if let Some(t) = &c.weight_test {
                let end = (f64::from(t.animation.duration) * 30.).ceil();
                test_seek.set_range(0., end.max(1.));
                test_seek.set_value(f64::from(t.time) * 30.);
                test_frame.set_text(&format!(
                    "{} / {}",
                    (t.time * 30.).floor() as u32,
                    end as u32
                ));
                test_play.set_label(if t.playing { "Pause" } else { "Play" });
            }
            test_guard.set(false);
        }
        test_animation.set_sensitive(testing && !busy);
        test_seek.set_sensitive(testing && !busy);
        test_play.set_sensitive(testing && !busy);
        save.set_label(if branch_active {"Export reviewed branch GLB"} else {"Export textured rigged model"});
        save.set_visible((bound && !weighting)||branch.is_some_and(branch_review::BranchHost::accepted));
        save.set_sensitive(!busy);
        if let Some(c) = s.current.as_ref().filter(|_| weighting && !busy) {
            let d = c.paint_draft().expect("active paint draft");
            let w = d.weight_editor.as_ref().expect("active weight editor");
            if *selections.borrow() != w.options {
                let names = w
                    .options
                    .iter()
                    .map(|&i| d.preview.joint_names[i].as_str())
                    .collect::<Vec<_>>();
                guard_weight.set(true);
                weight_model.splice(0, weight_model.n_items(), &names);
                *selections.borrow_mut() = w.options.clone();
                guard_weight.set(false);
            }
            guard_weight.set(true);
            weight_bone
                .set_selected(w.options.iter().position(|&i| i == w.selected).unwrap_or(0) as u32);
            guard_weight.set(false);
            weight_vertex.set_range(0., d.preview.vertices.len().saturating_sub(1) as f64);
            let index = weight_vertex.value_as_int().max(0) as usize;
            if let Some(v) = d.preview.vertices.get(index) {
                let rows = v
                    .joints
                    .iter()
                    .zip(v.weights)
                    .filter(|(_, w)| *w > 0.)
                    .map(|(&j, w)| format!("{}: {:.4}", d.preview.joint_names[j as usize], w))
                    .collect::<Vec<_>>()
                    .join("\n");
                let weight = v
                    .joints
                    .iter()
                    .zip(v.weights)
                    .filter(|(&j, _)| usize::from(j) == w.selected)
                    .map(|(_, x)| x)
                    .sum::<f32>();
                let text = format!(
                    "Vertex {index}: selected weight {weight:.4}\n{rows}\n{} painted vertices",
                    w.painted_count()
                );
                if influence.text().as_str() != text {
                    influence.set_text(&text);
                }
            }
            paint_undo.set_sensitive(w.can_undo());
            paint_redo.set_sensitive(w.can_redo());
            apply_weight.set_sensitive(true);
            reset_paint.set_sensitive(w.painted_count() > 0);
            finish_paint.set_sensitive(true);
        } else {
            for widget in [
                &paint_undo,
                &paint_redo,
                &apply_weight,
                &reset_paint,
                &finish_paint,
            ] {
                widget.set_sensitive(false);
            }
        }
        weight_bone.set_sensitive(weighting && !busy);
        weight_vertex.set_sensitive(weighting && !busy);
        weight_mode.set_sensitive(weighting && !busy);
        weight_strength.set_sensitive(weighting && !busy);
        weight_radius.set_sensitive(weighting && !busy);
        weight_mirror.set_sensitive(weighting && !busy);

        let can_edit = !busy && aligning;
        apply_position.set_sensitive(can_edit);
        for spin in &position_spins {
            spin.set_sensitive(can_edit);
        }
        if can_edit && position_revision.get() != Some(s.revision) {
            if let Some(c) = s.current.as_ref() {
                for (i, spin) in position_spins.iter().enumerate() {
                    spin.set_value(c.draft.model_position[i]);
                }
                position_revision.set(Some(s.revision));
            }
        }
        enter_edit.set_sensitive(can_edit);
        if !aligning {
            pending_scale.set(None);
        }
        if let Some(c) = s.current.as_ref().filter(|_| editing && !busy) {
            let editor = c.draft.editor.as_ref().expect("editing stage");
            mode_guard.set(true);
            mirror.set_active(editor.mirror);
            move_children.set_active(!editor.independent);
            mode_guard.set(false);
            let indices: Vec<_> = c
                .draft
                .preview
                .joint_names
                .iter()
                .enumerate()
                .filter(|(_, name)| editor.selectable(name))
                .map(|(i, _)| i)
                .collect();
            // Exact row numbers alone do not identify a skeleton. Refresh
            // the names even if a different family happens to have equal
            // selectable row indices, and never preserve a cross-family ID.
            let same_family = bone_list_family.get() == Some(c.draft.family);
            let names_match = bone_model.n_items() as usize == indices.len()
                && indices.iter().enumerate().all(|(i, &j)| {
                    bone_model.string(i as u32).as_deref()
                        == Some(c.draft.preview.joint_names[j].as_str())
                });
            if !same_family || !names_match || *bone_rows.borrow() != indices {
                let selected = bone_select.selected();
                let old_name = bone_model.string(selected);
                let old = bone_rows
                    .borrow()
                    .get(selected as usize)
                    .copied()
                    .filter(|&j| same_family && c.draft.preview.joint_names.get(j).map(String::as_str)
                        == old_name.as_deref());
                let names: Vec<_> = indices
                    .iter()
                    .map(|&i| c.draft.preview.joint_names[i].as_str())
                    .collect();
                bone_model.splice(0, bone_model.n_items(), &names);
                bone_select.set_selected(
                    old.and_then(|i| indices.iter().position(|v| *v == i))
                        .map_or_else(
                            || if indices.is_empty() { gtk::INVALID_LIST_POSITION } else { 0 },
                            |i| i as u32,
                        ),
                );
                *bone_rows.borrow_mut() = indices;
                bone_list_family.set(Some(c.draft.family));
                edit_display_key.set(None);
            }
            let key = (s.revision, bone_select.selected(), edit_mode.selected());
            if edit_display_key.get() != Some(key) {
                if let Some(&j) = bone_rows.borrow().get(bone_select.selected() as usize) {
                    let node = &c.draft.preview.nodes[c.draft.preview.joint_nodes[j]];
                    let values = if edit_mode.selected() == 0 {
                        node.translation.to_vec()
                    } else {
                        node.rotation.to_vec()
                    };
                    edit_values.set_text(
                        &values
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                    edit_display_key.set(Some(key));
                } else {
                    edit_values.set_text("");
                    edit_display_key.set(None);
                }
            }
            undo_bone.set_sensitive(editor.can_undo());
            redo_bone.set_sensitive(editor.can_redo());
            apply_bone.set_sensitive(bone_rows.borrow().get(bone_select.selected() as usize).is_some());
        } else {
            undo_bone.set_sensitive(false);
            redo_bone.set_sensitive(false);
            apply_bone.set_sensitive(false);
        }
        for widget in [
            mirror.upcast_ref::<gtk::Widget>(),
            move_children.upcast_ref(),
            bone_select.upcast_ref(),
            edit_mode.upcast_ref(),
            edit_values.upcast_ref(),
        ] {
            widget.set_sensitive(editing && !busy);
        }
        for (b, _) in &transformations {
            b.set_sensitive(can_edit);
        }
        auto_fit.set_sensitive(can_edit);
        scale_slider.set_sensitive(can_edit);
        scale_reset.set_sensitive(can_edit);
        // Debounce drag changes; the worker's existing candidate publication
        // remains the only state authority. Never publish an unaccepted edit.
        if can_edit {
            if let Some((v, since, revision)) = pending_scale.get() {
                if revision != s.revision {
                    pending_scale.set(None);
                } else if since.elapsed() >= std::time::Duration::from_millis(120) {
                    pending_scale.set(None);
                    if let Some(c) = s.current.as_ref() {
                        let candidate = c.clone();
                        let family = c.draft.family;
                        if let Err(e) = s.queue(
                            &scale_sender,
                            WorkKind::Refit(candidate, family, Some(v), None, false),
                            false,
                        ) {
                            st.set_text(&e);
                        }
                    }
                }
            } else if let Some(c) = s.current.as_ref() {
                let v = c.draft.fitted_scale;
                scale_guard.set(true);
                scale_slider.set_value(v.clamp(0.1, 2.));
                scale_value.set_text(&format!(
                    "{:.0}%{}",
                    v * 100.,
                    if c.draft.template_scale_override.is_none() {
                        " (auto-fit)"
                    } else {
                        ""
                    }
                ));
                scale_guard.set(false);
            }
        }
        actual.set_sensitive(can_edit);
        let human = s
            .current
            .as_ref()
            .is_some_and(|c| c.draft.family == SkeletonType::Human);
        hand_section.set_visible(aligning && human);
        hand_select.set_sensitive(can_edit && human);
        if can_edit && human {
            let hand = s.current.as_ref().expect("alignment").draft.hand_type;
            hand_guard.set(true);
            hand_select.set_selected(
                HandSkeletonType::ALL
                    .iter()
                    .position(|&v| v == hand)
                    .expect("known hand preset") as u32,
            );
            hand_guard.set(false);
        }
        bind.set_label(if retained {
            "Bind with reviewed weights"
        } else {
            "Bind with automatic Rust weights"
        });
        bind.set_sensitive(!busy && editing && !reviewing);
        suggest_geometry.set_sensitive(!busy && editing && !reviewing && !prebind_active);
        save.set_sensitive(!busy && bound && !weighting);
        let chosen = s
            .current
            .as_ref()
            .map(|c| c.draft.family)
            .unwrap_or(s.family);
        if !s.pending {
            if let Some(i) = families.iter().position(|f| *f == chosen) {
                selector_guard.set(true);
                actual.set_selected(i as u32);
                selector_guard.set(false);
            }
        }
        if s.pending {
            progress.set_text("Working…");
        } else if let Some((_, e)) = &s.error {
            progress.set_text(e);
        } else if let Some(c) = &s.current {
            let m = &c.draft.model.stats;
            filename.set_text(&c.name);
            metrics.set_text(&format!(
                "{} nodes · {} expanded vertices · {} triangles\nBounds: {:.3} × {:.3} × {:.3}",
                m.nodes,
                c.draft.mesh.positions.len(),
                c.draft.mesh.triangles.len(),
                c.draft.model_bounds()[1][0] - c.draft.model_bounds()[0][0],
                c.draft.model_bounds()[1][1] - c.draft.model_bounds()[0][1],
                c.draft.model_bounds()[1][2] - c.draft.model_bounds()[0][2]
            ));
            progress.set_text(if let Some(review)=c.branch_review.as_ref() {
                if review.accepted() {"Reviewed custom branch accepted · independent GLB export"} else {"Reviewed custom branch · original template preserved"}
            } else if c.paint_draft().is_some() {
                "Actual bound weights · drag brush or exact vertex"
            } else if c.draft.bound {
                "Actual source model bound"
            } else {
                if editing {
                    "Position joints; bind when ready"
                } else {
                    "Align model and select Edit Skeleton"
                }
            });
            hint.set_visible(false);
        } else {
            filename.set_text("No model selected");
            metrics.set_text("");
            progress.set_text("Waiting for a model");
            hint.set_visible(true);
            p.set_paintable(None::<&gdk::Paintable>);
        }
        if let (Some(model), Some(prepared)) = (&s.path, &s.prepared) {
            let scale = p.scale_factor().max(1);
            let dims = [
                (p.width() * scale).max(16) as u32,
                (p.height() * scale).max(16) as u32,
            ];
            let req = RenderRequest {
                generation: s.generation,
                model: model.clone(),
                clip: None,
                display: None,
                time: s.staged.as_ref().or(s.current.as_ref()).and_then(|c|c.weight_test.as_ref()).map_or(0.,|t|t.time),
                dimensions: dims,
                yaw: s.yaw,
                pitch: s.pitch,
                zoom: s.zoom,
                pan: s.pan,
                camera_anchor: s.camera_anchor,
                orthographic: s.orthographic,
                grid: scene_settings.grid,
                floor_rgb: scene_settings.floor()[0],
                grid_rgb: scene_settings.floor()[1],
                bones: s.bones,
                wire: s.wire || s.staged.as_ref().or(s.current.as_ref()).is_some_and(Candidate::has_prebind_preview),
                light: scene_settings.light(),
                bone_opacity: scene_settings.opacity,
                overrides: s.drag_preview.clone(),
                prepared: Some(prepared.clone()),
                props: vec![],
            };
            let already_requested = last.borrow().as_ref() == Some(&req);
            let valid_size = p.width() > 32 && p.height() > 32;
            if !valid_size {
                observations.editor_pending("Use Your Model", None);
            } else if already_requested {
                observations
                    .editor_pending("Use Your Model", Some(worker.latest_requested_serial()));
            }
            if valid_size && !already_requested && {
                observations.editor_pending("Use Your Model", None);
                worker.request(req.clone())
            } {
                if last
                    .borrow()
                    .as_ref()
                    .is_none_or(|old| old.generation != req.generation)
                {
                    observations.clear("Use Your Model");
                }
                observations
                    .editor_pending("Use Your Model", Some(worker.latest_requested_serial()));
                *last.borrow_mut() = Some(req);
            }
        }
        if let Some(reply) = worker.latest() {
            match reply {
                RenderReply::Frame(g, frame, observation) if g == s.generation => {
                    if let Some(c) = s.staged.take() {
                        let family = c.draft.family;
                        let old = s.current.replace(c);
                        if s.remote {
                            s.rollback = Some(old);
                        }
                        s.family = family;
                        s.pending = false;
                        s.accepted_job = Some(s.job);
                        s.revision = s.revision.wrapping_add(1);
                        s.error = None;
                        st.set_text("Ready · native rigging");
                    }
                    s.viewport_error = None;
                    let projection = crate::app_state::PageObservation {
                        skeleton_type: s.current.as_ref().map(|d| d.branch_review.as_ref()
                            .and_then(branch_review::BranchHost::identifier).unwrap_or(d.draft.family.key())).unwrap_or("none").into(),
                        catalog_rig: None,
                        active_animation: s.current.as_ref().and_then(|c|c.weight_test.as_ref()).map(|v|v.clip.file.clone()),
                        active_track_count: s.current.as_ref().and_then(|c|c.weight_test.as_ref()).map(|v|v.animation.tracks.len() as u32),
                        active_duration: s.current.as_ref().and_then(|c|c.weight_test.as_ref()).map(|v|v.animation.duration),
                        process_step: if s.current.as_ref().is_some_and(|d|d.branch_review.is_some()) {
                            "Reviewed custom branch".into()
                        } else if s
                            .current
                            .as_ref()
                            .is_some_and(|d| d.paint_draft().is_some())
                        {
                            "Weight Painting · native brush".into()
                        } else if s.current.as_ref().is_some_and(|d| d.draft.bound) {
                            "Bound skin".into()
                        } else {
                            "Reference rig fitting".into()
                        },
                        render: *observation,
                    };
                    observations.accept("Use Your Model", projection);
                    let texture = gdk::MemoryTexture::new(
                        frame.info.width as i32,
                        frame.info.height as i32,
                        gdk::MemoryFormat::R8g8b8a8Premultiplied,
                        &glib::Bytes::from_owned(frame.rgba),
                        frame.info.width as usize * 4,
                    );
                    p.set_paintable(Some(&texture));
                }
                RenderReply::Error(g, e) if g == s.generation => {
                    s.viewport_error = Some((g, e.clone()));
                    if s.staged.is_some() {
                        let job = s.job;
                        s.failed(job, e.clone());
                    }
                    st.set_text(&e);
                }
                _ => {}
            }
        }
        let family = s.current.as_ref().map(|candidate| candidate.draft.family);
        let phase = s.current.as_ref().and_then(|c| c.branch_review.as_ref())
            .map(branch_review::BranchHost::phase);
        let template_text = current_reviewed_rig_label(&weight_catalog.catalog, family, phase);
        if template_status.text().as_str() != template_text.as_str() {
            template_status.set_text(&template_text);
        }
        glib::ControlFlow::Continue
    });
    Ok(RiggingView { root, authority })
}

#[cfg(test)]
mod drop_tests {
    use super::*;
    #[test]
    fn exact_local_value_input_and_geometry_preview_identity() {
        assert_eq!(local_bone_values("1, -2.5 0", EditMode::Translate).unwrap(), [1., -2.5, 0.]);
        assert_eq!(local_bone_values("0 0 0 1", EditMode::Rotate).unwrap(), [0., 0., 0., 1.]);
        assert!(local_bone_values("1, 2", EditMode::Translate).is_err());
        assert!(local_bone_values("0 0 0 1", EditMode::Translate).is_err());
        assert!(local_bone_values("NaN, 0, 0", EditMode::Translate).is_err());
        assert!(local_bone_values("0, inf, 0", EditMode::Translate).is_err());
        assert!(local_bone_values("1001, 0, 0", EditMode::Translate).is_err());
        assert!(selected_preview_matches(Some(0), 0));
        assert!(!selected_preview_matches(Some(0), 1));
        assert!(!selected_preview_matches(Some(0), gtk::INVALID_LIST_POSITION));
        assert!(!selected_preview_matches(None, 0));
    }
    #[test]
    fn current_template_label_is_independent_of_bundled_example_model_picker() {
        let catalog = m2m_rig_catalog::bundled_native_catalog().unwrap();
        assert!(catalog.reference_models.iter().any(|m| m.display_name == "Human"));
        assert_eq!(
            current_template_label(&catalog, Some(SkeletonType::Fish)),
            "Active reference skeleton: Fish"
        );
        assert_eq!(
            current_template_label(&catalog, Some(SkeletonType::Human)),
            "Active reference skeleton: Human"
        );
        assert_eq!(
            current_template_label(&catalog, None),
            "Active reference skeleton: none"
        );
        for entry in &catalog.entries {
            assert_eq!(
                current_template_label(&catalog, Some(entry.skeleton_type)),
                format!("Active reference skeleton: {}", entry.rig_display_name)
            );
        }
    }
    #[test]
    fn custom_reviewed_palette_keeps_reference_as_provenance_only() {
        let catalog = m2m_rig_catalog::bundled_native_catalog().unwrap();
        let family = Some(SkeletonType::Fish);
        assert_eq!(current_reviewed_rig_label(&catalog, family, Some("preview")),
            "Active custom skeleton: reviewed branch (preview) · Reference: Fish");
        assert_eq!(current_reviewed_rig_label(&catalog, family, Some("accepted")),
            "Active custom skeleton: reviewed branch (accepted) · Reference: Fish");
        assert_eq!(current_reviewed_rig_label(&catalog, family, Some("undone")),
            "Active reference skeleton: Fish · reviewed branch undone");
        assert_eq!(current_reviewed_rig_label(&catalog, family, Some("discard_required")),
            "Active reference skeleton: Fish · source locked; discard required");
        assert_eq!(current_reviewed_rig_label(&catalog, family, Some("open")),
            "Active reference skeleton: Fish");
    }
    #[test]
    fn stale_prebind_preview_is_hidden_and_retained_until_explicit_discard() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = crate::import_scene::ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        )
        .unwrap();
        let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
        draft.begin_edit().unwrap();
        let mut c = Candidate {
            draft,
            name: "test".into(),
            sha: None,
            weight_test: None,
            last_weight_test: None,
            prebind: None,
            geometry_review: None,
            branch_review: None,
        };
        c.refresh_prebind().unwrap();
        c.prebind.as_mut().unwrap().visible = true;
        let paint = c.paint_draft_mut().unwrap();
        let editor = paint.weight_editor.as_mut().unwrap();
        let joint = editor
            .options
            .iter()
            .copied()
            .find(|&j| {
                paint.preview.vertices[0]
                    .joints
                    .iter()
                    .zip(paint.preview.vertices[0].weights)
                    .all(|(&id, w)| usize::from(id) != j || w < 1.)
            })
            .unwrap();
        editor
            .paint(
                &mut paint.preview,
                joint,
                &[Dab {
                    vertex: 0,
                    falloff: 1.,
                }],
                0.5,
                WeightMode::Add,
                false,
            )
            .unwrap();
        assert!(c.has_retained_prebind());
        assert!(c.discard_prebind().is_err());
        let sig = c.prebind.as_ref().unwrap().signature.clone();
        c.draft.return_to_alignment(&assets).unwrap();
        c.hide_prebind();
        assert!(!c.has_prebind_preview());
        assert!(c.paint_draft().is_none());
        assert!(c.has_retained_prebind());
        assert_eq!(c.prebind.as_ref().unwrap().signature, sig);
        c.discard_prebind().unwrap();
        assert!(c.prebind.is_none());
        c.draft.begin_edit().unwrap();
        c.refresh_prebind().unwrap();
        assert!(!c.has_retained_prebind());
    }
    #[test]
    fn deliberate_template_autofit_uses_current_aligned_geometry_and_clears_scale() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = crate::import_scene::ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        )
        .unwrap();
        let mut d = RiggingDraft::prepare(&assets, source, SkeletonType::Human)
            .unwrap()
            .refit_with_scale(&assets, SkeletonType::Human, Some(0.5))
            .unwrap();
        d.transform_model(ModelTransform::RotateY).unwrap();
        d.transform_model(ModelTransform::Translate([2., 1., -3.]))
            .unwrap();
        let bounds = d.model_bounds();
        let fitted = d.auto_fit_to_working_bounds(&assets).unwrap();
        assert_eq!(fitted.model_bounds(), bounds);
        assert!(fitted.template_scale_override.is_none());
        assert_eq!(fitted.model_position, d.model_position);
        assert!(!fitted.bound);
        assert!(fitted.editor.is_none());
        let joints = crate::rigging_edit::geometry_template_joints(&fitted.preview).unwrap();
        let min_y = joints
            .iter()
            .map(|j| j.position[1])
            .fold(f64::INFINITY, f64::min);
        assert!((min_y - bounds[0][1]).abs() < 1e-4);
    }
    #[test]
    fn geometry_mcp_uses_exact_reviewed_chain_and_explicit_preview_before_accept() {
        use m2m_document::rigging_geometry_wire::{Action, Request, Selection};
        use m2m_scene::auto_rig_centerline::{ChainPath, ChainReview, Error, JointProposal, Refusal, Report};
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = crate::import_scene::ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        ).unwrap();
        let draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
        let mut c = Candidate { draft, name: "test".into(), sha: None, weight_test: None,
            last_weight_test: None, prebind: None, geometry_review: None, branch_review: None };
        let mut r = Request { expected_state_token: "1".repeat(64), action: Action::AutoFitTemplate,
            expected_source_generation: None, selection: None };
        assert!(matches!(geometry_work(&c,&r), Ok(WorkKind::AutoFitTemplate(_))));
        r.action = Action::SuggestGeometry;
        assert!(matches!(geometry_work(&c,&r), Err((E::SessionConflict,_))));
        c.draft.begin_edit().unwrap();
        assert!(matches!(geometry_work(&c,&r), Ok(WorkKind::SuggestGeometry(_))));
        // Synthetic review only tests the exact router authority contract.
        // Real proposals and native deformation remain independently gated.
        let path = ChainPath { joints: vec![1, 2, 3] };
        let generation = c.draft.geometry_review_generation();
        let suggestions = crate::rigging::GeometrySuggestions { paths: vec![path.clone()],
            report: Ok(Report { chains: vec![ChainReview { path, result: Ok(vec![JointProposal {
                joint: 2, original: [0.;3], proposed: [0.01,0.,0.], half_widths: [0.1;3],
                max_center_residual_fraction: 0.1, displacement: 0.01,
            }]) }], topology_tolerance_m: 1e-6, triangle_tests: 10 }) };
        c.geometry_review = Some(GeometryReview { source_generation: generation.clone(),
            suggestions: Arc::new(suggestions), preview: None });
        r.action = Action::PreviewChain;
        r.expected_source_generation = Some("3".repeat(64));
        r.selection = Some(Selection { chain_index: 0, joint_indices: vec![1,2,3] });
        assert!(matches!(geometry_work(&c,&r), Err((E::StaleRevision,_))));
        r.expected_source_generation = Some(generation);
        r.selection.as_mut().unwrap().joint_indices = vec![3,2,1];
        assert!(matches!(geometry_work(&c,&r), Err((E::StaleRevision,_))));
        r.selection.as_mut().unwrap().joint_indices = vec![1,2,3];
        assert!(matches!(geometry_work(&c,&r), Ok(WorkKind::PreviewGeometry(_,0))));
        r.action = Action::AcceptChain;
        assert!(matches!(geometry_work(&c,&r), Err((E::SessionConflict,_))));
        c.geometry_review.as_mut().unwrap().preview = Some((0,c.draft.clone()));
        assert!(matches!(geometry_work(&c,&r), Ok(WorkKind::AcceptGeometry(_))));
        let review = c.geometry_review.as_mut().unwrap();
        let suggestion = Arc::make_mut(&mut review.suggestions);
        suggestion.report.as_mut().unwrap().chains[0].result = Err(Refusal::SeedOutside);
        assert!(matches!(geometry_work(&c,&r), Err((E::InvalidDocument,_))));
        c.geometry_review.as_mut().unwrap().suggestions = Arc::new(crate::rigging::GeometrySuggestions {
            paths: vec![ChainPath {joints:vec![1,2,3]}], report: Err(Error::OpenOrAmbiguousTopology) });
        assert!(matches!(geometry_work(&c,&r), Err((E::InvalidDocument,_))));
        r.action = Action::CancelReview;
        r.selection = None;
        assert!(matches!(geometry_work(&c,&r), Ok(WorkKind::CancelGeometry(_))));
        assert!(!c.draft.bound);
    }

    #[test]
    fn desktop_uri_list_preserves_local_paths_and_rejects_nonlocal_or_duplicate() {
        assert_eq!(
            parse_model_drop(
                b"# files\r\nfile:///tmp/Model%20A.gltf\r\nfile:///tmp/Model%20A.bin\r\n"
            )
            .unwrap(),
            vec![
                PathBuf::from("/tmp/Model A.gltf"),
                PathBuf::from("/tmp/Model A.bin")
            ]
        );
        for bad in [
            "https://example.com/model.glb",
            "file://remotehost/tmp/model.glb",
            "file:///tmp/a.glb\nfile:///tmp/a.glb",
            "# comment",
        ] {
            assert!(parse_model_drop(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod candidate_wire_native_dispatch_tests {
    use super::*;
    use m2m_document::rigging_candidate_wire::{Action, PreviewSelection, Request};
    use m2m_document::rigging_branch_wire::Policy;
    fn request(action:Action)->Request {
        Request {expected_state_token:"1".repeat(64),expected_review_token:"2".repeat(64),
            expected_source_generation:"3".repeat(64),expected_source_revision:17,
            action,support_identifier:0,
            preview:(action==Action::PreviewCandidate).then(||PreviewSelection{
                candidate_digest:"4".repeat(64),donor_slot:15,donor_bone_id:"fish:bone:015".into(),
                policy:Policy{min_segment_length:0.01,max_projection_distance:0.1,distance_tie_tolerance:0.,arclength_tolerance:0.,equivalence_tolerance:0.,fade_distance:0.05},
            })}
    }
    fn state(phase:&str)->Value {
        json!({"state_token":"1".repeat(64),"branch_review":{"review_token":"2".repeat(64),
            "geometry_generation":"3".repeat(64),"source_revision":17,"phase":phase}})
    }
    #[test]
    fn exact_scope_revision_phase_and_bones_are_required_before_native_worker() {
        let support=request(Action::ReviewSupport);
        assert!(candidate_wire_context(&state("open"),false,&support).is_ok());
        assert_eq!(candidate_wire_context(&state("preview"),true,&support).unwrap_err().0,E::SessionConflict);
        let mut stale=support.clone();stale.expected_source_revision=18;
        assert_eq!(candidate_wire_context(&state("open"),true,&stale).unwrap_err().0,E::StaleRevision);
        let mut stale=support.clone();stale.expected_source_generation="5".repeat(64);
        assert_eq!(candidate_wire_context(&state("open"),true,&stale).unwrap_err().0,E::StaleRevision);
        let mut stale=support.clone();stale.expected_review_token="5".repeat(64);
        assert_eq!(candidate_wire_context(&state("open"),true,&stale).unwrap_err().0,E::StaleRevision);
        let mut stale=support.clone();stale.expected_state_token="5".repeat(64);
        assert_eq!(candidate_wire_context(&state("open"),true,&stale).unwrap_err().0,E::StaleRevision);
        let preview=request(Action::PreviewCandidate);
        assert!(candidate_wire_context(&state("open"),true,&preview).is_ok());
        assert!(candidate_wire_context(&state("preview"),true,&preview).is_ok());
        assert_eq!(candidate_wire_context(&state("open"),false,&preview).unwrap_err().0,E::SessionConflict);
        assert_eq!(candidate_wire_context(&state("accepted"),true,&preview).unwrap_err().0,E::SessionConflict);
        assert_eq!(candidate_wire_context(&json!({"state_token":"1".repeat(64),"branch_review":null}),true,&preview).unwrap_err().0,E::SessionConflict);
    }
}
