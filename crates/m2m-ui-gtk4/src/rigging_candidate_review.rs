//! Bridge a verified geometry candidate to the existing explicit Create
//! branch preview. No discovery, nearest donor, weight policy inference,
//! application, acceptance or export. Caller retains BranchHost ownership
//! and checks its phase/current tokens before publishing a Preview.
use super::{
    component_rows, exact_world, BranchComponentIntent, BranchError, BranchParentEvidence,
    BranchReviewIntent, BranchScope, RiggingDraft,
};
use crate::{import_scene, import_scene::SourceScene};
use m2m_document::{
    managed_upload_policy::valid_lower_digest,
    rigging_branch_wire::{validate_batch, Action, Intent, Point, Policy, Request},
};
use m2m_scene::{reviewed_branch::ReviewedBranchPoint, Affine64, NodeId, PrimitiveId};
use m2m_skin_core::branch_weights::ProjectionPolicy;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// The frame must be explicit. Source primitive-local points use actual
/// source instance geometry transform followed by current Create alignment,
/// each exactly once. Already aligned paths are used bit-for-bit unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathFrame {
    SourcePrimitiveLocal,
    WorkingWorld,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCornerRow {
    pub source_corner: u32,
    pub source_point: u32,
    pub expanded_row: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentProvenance {
    pub source_point_rows: Vec<(u32, Vec<u32>)>,
    pub source_corner_rows: Vec<SourceCornerRow>,
    pub selected_expanded_rows: Vec<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CandidateFrame {
    pub source_geometry_to_world: Affine64,
    pub working_alignment: Affine64,
}
impl CandidateFrame {
    fn same(self, other: Self) -> bool {
        exact_world(
            self.source_geometry_to_world,
            other.source_geometry_to_world,
        ) && exact_world(self.working_alignment, other.working_alignment)
    }
}
/// Supplied by trusted candidate provider, never constructed from raw JSON
/// entered by owner. Geometry verification remains the provider's job;
/// this bridge verifies source/expanded identity, order, exact frame and
/// current review scope, not anatomy, placement quality or projection success.
#[derive(Clone, Debug)]
pub struct GeometryCandidateInput {
    pub scope: BranchScope,
    pub review_token: String,
    pub frame: CandidateFrame,
    pub component: BranchComponentIntent,
    pub provenance: ComponentProvenance,
    pub path_frame: PathFrame,
    /// Point.world_position is in path_frame at this boundary, and strictly
    /// transformed to world coordinates before the wire request is built.
    pub ordered_path: Vec<Point>,
}
/// Exact sealed evidence held in the review UI, not an accepted skeleton.
#[derive(Clone, Debug)]
pub struct GeometryCandidate {
    input: GeometryCandidateInput,
    world_path: Vec<Point>,
    digest: String,
}
impl GeometryCandidate {
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn scope(&self) -> &BranchScope {
        &self.input.scope
    }
    pub fn provenance(&self) -> &ComponentProvenance {
        &self.input.provenance
    }
    pub fn world_path(&self) -> &[Point] {
        &self.world_path
    }
}
#[derive(Clone, Debug)]
pub struct ReviewedDonor {
    /// Explicit slot + exact stable ID from BranchHost donor list.
    pub slot: usize,
    pub bone_id: String,
}
#[derive(Debug)]
pub enum CandidateError {
    StaleReview,
    StaleCandidate,
    StaleDonor,
    InvalidProvenance,
    InvalidPath,
    Overlap,
    InvalidWire(&'static str),
    Branch(BranchError),
}
impl From<BranchError> for CandidateError {
    fn from(e: BranchError) -> Self {
        if matches!(e, BranchError::StaleReview) {
            Self::StaleReview
        } else {
            Self::Branch(e)
        }
    }
}
/// A successful preparation is still only a review preview request. Host may
/// use wire with existing transition, or its domain equivalent. No Apply.
#[derive(Debug)]
pub struct PreparedPreview {
    pub wire: Intent,
    pub native: BranchReviewIntent,
    pub request: Request,
    pub candidate_digest: String,
}

pub fn current_candidate_frame(
    draft: &RiggingDraft,
    instance: NodeId,
) -> Result<CandidateFrame, CandidateError> {
    let SourceScene::Glb(source) = &draft.model.source else {
        return Err(CandidateError::InvalidProvenance);
    };
    let source_geometry_to_world = source
        .geometry_world(instance)
        .ok_or(CandidateError::InvalidProvenance)?;
    let working_alignment =
        Affine64::translation(draft.model_position).compose(draft.geometry_transform);
    if source_geometry_to_world.inverse().is_none() || working_alignment.inverse().is_none() {
        return Err(CandidateError::InvalidProvenance);
    }
    Ok(CandidateFrame {
        source_geometry_to_world,
        working_alignment,
    })
}
/// Authoritative native point/corner/expanded row receipt. Reuse component_rows
/// for all source scene restrictions, exact preview positions, orientation and
/// coincident membership. Additional corner receipt follows identical traversal.
pub fn component_provenance(
    draft: &RiggingDraft,
    component: &BranchComponentIntent,
) -> Result<ComponentProvenance, CandidateError> {
    let rows = component_rows(draft, component)?;
    let SourceScene::Glb(source) = &draft.model.source else {
        return Err(CandidateError::InvalidProvenance);
    };
    let p = source
        .scene()
        .primitives
        .get(component.primitive.index())
        .ok_or(CandidateError::InvalidProvenance)?;
    let frame = current_candidate_frame(draft, component.instance)?;
    let reflected = import_scene::reflected_affine(frame.source_geometry_to_world)
        .map_err(|e| CandidateError::Branch(BranchError::Native(e)))?;
    let selected: BTreeSet<_> = component.points.iter().copied().collect();
    let mut corner_rows = Vec::with_capacity(rows.selected.len());
    for (i, c) in p
        .triangles
        .iter()
        .flat_map(|t| {
            let mut tri = *t;
            if reflected {
                tri.swap(1, 2);
            }
            tri.map(|x| x as usize)
        })
        .chain(p.unreferenced_corners())
        .enumerate()
    {
        let point = *p
            .corner_to_position
            .get(c)
            .ok_or(CandidateError::InvalidProvenance)?;
        if selected.contains(&point) {
            corner_rows.push(SourceCornerRow {
                source_corner: u32::try_from(c).map_err(|_| CandidateError::InvalidProvenance)?,
                source_point: point,
                expanded_row: u32::try_from(i).map_err(|_| CandidateError::InvalidProvenance)?,
            });
        }
    }
    if corner_rows
        .iter()
        .map(|r| r.expanded_row)
        .ne(rows.selected.iter().copied())
    {
        return Err(CandidateError::InvalidProvenance);
    }
    // Every exact source-position seam group in selection must be represented
    // inside one explicitly supplied equivalence group. Do not invent groups
    // from distance, nor silently leave a known coincident seam split.
    let mut grouped = BTreeMap::<u32, usize>::new();
    for (i, group) in component.equivalent_points.iter().enumerate() {
        for &point in group {
            if grouped.insert(point, i).is_some() {
                return Err(CandidateError::InvalidProvenance);
            }
        }
    }
    let mut exact = BTreeMap::<[u64; 3], Vec<u32>>::new();
    for (point, expanded) in &rows.source_point_rows {
        let v = draft
            .mesh
            .positions
            .get(*expanded.first().ok_or(CandidateError::InvalidProvenance)? as usize)
            .ok_or(CandidateError::InvalidProvenance)?;
        exact
            .entry(v.map(|x| if x == 0. { 0 } else { x.to_bits() }))
            .or_default()
            .push(*point);
    }
    for same in exact.values().filter(|g| g.len() > 1) {
        let Some(first) = grouped.get(&same[0]) else {
            return Err(CandidateError::InvalidProvenance);
        };
        if same.iter().any(|pt| grouped.get(pt) != Some(first)) {
            return Err(CandidateError::InvalidProvenance);
        }
    }
    Ok(ComponentProvenance {
        source_point_rows: rows.source_point_rows,
        source_corner_rows: corner_rows,
        selected_expanded_rows: rows.selected,
    })
}
fn valid_scope(
    draft: &RiggingDraft,
    revision: u64,
    host_token: &str,
    scope: &BranchScope,
    candidate_token: &str,
) -> Result<(), CandidateError> {
    if !valid_lower_digest(host_token)
        || !valid_lower_digest(candidate_token)
        || host_token != candidate_token
        || scope.revision != revision
        || draft.branch_scope(revision)? != *scope
    {
        return Err(CandidateError::StaleReview);
    }
    Ok(())
}
fn length(h: &mut Sha256, n: usize) {
    h.update((n as u64).to_le_bytes());
}
fn bytes(h: &mut Sha256, b: &[u8]) {
    length(h, b.len());
    h.update(b);
}
fn nums(h: &mut Sha256, v: &[u32]) {
    length(h, v.len());
    for x in v {
        h.update(x.to_le_bytes());
    }
}
fn floats(h: &mut Sha256, v: &[f64]) {
    length(h, v.len());
    for x in v {
        h.update(x.to_bits().to_le_bytes());
    }
}
fn path_hash(h: &mut Sha256, path: &[Point]) {
    length(h, path.len());
    for p in path {
        bytes(h, p.name.as_bytes());
        floats(h, &p.world_position);
    }
}
fn candidate_hash(input: &GeometryCandidateInput, world: &[Point]) -> String {
    let mut h = Sha256::new();
    h.update(b"m2m-create-verified-branch-candidate-v1");
    h.update(input.scope.revision.to_le_bytes());
    h.update(input.scope.source_sha256);
    bytes(&mut h, input.scope.geometry_generation.as_bytes());
    bytes(&mut h, input.review_token.as_bytes());
    floats(&mut h, &input.frame.source_geometry_to_world.0);
    floats(&mut h, &input.frame.working_alignment.0);
    h.update((input.component.instance.index() as u64).to_le_bytes());
    h.update((input.component.primitive.index() as u64).to_le_bytes());
    nums(&mut h, &input.component.points);
    length(&mut h, input.component.equivalent_points.len());
    for g in &input.component.equivalent_points {
        nums(&mut h, g);
    }
    length(&mut h, input.provenance.source_point_rows.len());
    for (p, rows) in &input.provenance.source_point_rows {
        h.update(p.to_le_bytes());
        nums(&mut h, rows);
    }
    length(&mut h, input.provenance.source_corner_rows.len());
    for r in &input.provenance.source_corner_rows {
        h.update(r.source_corner.to_le_bytes());
        h.update(r.source_point.to_le_bytes());
        h.update(r.expanded_row.to_le_bytes());
    }
    nums(&mut h, &input.provenance.selected_expanded_rows);
    h.update([match input.path_frame {
        PathFrame::SourcePrimitiveLocal => 0,
        PathFrame::WorkingWorld => 1,
    }]);
    path_hash(&mut h, &input.ordered_path);
    path_hash(&mut h, world);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn world_path(input: &GeometryCandidateInput) -> Result<Vec<Point>, CandidateError> {
    if !(2..=32).contains(&input.ordered_path.len()) {
        return Err(CandidateError::InvalidPath);
    }
    let mut names = BTreeSet::new();
    input
        .ordered_path
        .iter()
        .map(|p| {
            if p.name.is_empty()
                || p.name.len() > 128
                || p.name.trim() != p.name
                || p.name.chars().any(char::is_control)
                || !names.insert(p.name.as_str())
                || p.world_position.iter().any(|v| !v.is_finite())
            {
                return Err(CandidateError::InvalidPath);
            }
            let world_position = match input.path_frame {
                PathFrame::SourcePrimitiveLocal => input.frame.working_alignment.transform_point(
                    input
                        .frame
                        .source_geometry_to_world
                        .transform_point(p.world_position),
                ),
                PathFrame::WorkingWorld => p.world_position,
            };
            if world_position
                .iter()
                .any(|v| !v.is_finite() || v.abs() > 1000.)
            {
                return Err(CandidateError::InvalidPath);
            }
            Ok(Point {
                name: p.name.clone(),
                world_position,
            })
        })
        .collect()
}
/// Seal candidate returned by source-qualified geometry provider. The
/// provider's complete point/corner/row proof is verified against the live
/// immutable source; incomplete or changed receipts refuse.
pub fn seal(
    draft: &RiggingDraft,
    revision: u64,
    current_review_token: &str,
    input: GeometryCandidateInput,
) -> Result<GeometryCandidate, CandidateError> {
    valid_scope(
        draft,
        revision,
        current_review_token,
        &input.scope,
        &input.review_token,
    )?;
    if !current_candidate_frame(draft, input.component.instance)?.same(input.frame) {
        return Err(CandidateError::StaleReview);
    }
    if input.component.points.is_empty()
        || input.component.points.len() > 8192
        || input.component.equivalent_points.len() > 8192
    {
        return Err(CandidateError::InvalidProvenance);
    }
    if component_provenance(draft, &input.component)? != input.provenance {
        return Err(CandidateError::InvalidProvenance);
    }
    let world_path = world_path(&input)?;
    let digest = candidate_hash(&input, &world_path);
    Ok(GeometryCandidate {
        input,
        world_path,
        digest,
    })
}
/// Domain conversion shared with explicit wire requirements. Explicit owner
/// selection includes the exact donor ID and slot; policy is not defaulted.
pub(crate) fn convert_wire_intent(
    draft: &RiggingDraft,
    scope: &BranchScope,
    wire: &Intent,
) -> Result<BranchReviewIntent, CandidateError> {
    wire.validate().map_err(CandidateError::InvalidWire)?;
    let expected = m2m_document::stable_bone_id(draft.family.key(), wire.parent_slot)
        .map_err(|_| CandidateError::StaleDonor)?;
    if expected != wire.parent_bone_id {
        return Err(CandidateError::StaleDonor);
    }
    let parent: BranchParentEvidence = draft.branch_parent(scope, wire.parent_slot)?;
    let p = &wire.policy;
    Ok(BranchReviewIntent {
        scope: scope.clone(),
        parent,
        component: BranchComponentIntent {
            instance: NodeId::new(wire.instance),
            primitive: PrimitiveId::new(wire.primitive),
            points: wire.points.clone(),
            equivalent_points: wire.equivalent_points.clone(),
        },
        chain: wire
            .chain
            .iter()
            .map(|p| ReviewedBranchPoint {
                name: p.name.clone(),
                world_position: p.world_position,
            })
            .collect(),
        policy: ProjectionPolicy {
            min_segment_length: p.min_segment_length,
            max_projection_distance: p.max_projection_distance,
            distance_tie_tolerance: p.distance_tie_tolerance,
            arclength_tolerance: p.arclength_tolerance,
            equivalence_tolerance: p.equivalence_tolerance,
        },
        fade_distance: p.fade_distance,
    })
}
/// Recheck source scope and candidate digest immediately before producing
/// Preview. Request contains no proposal token and Action::Preview only.
/// Host passes its actual current state/review tokens, not arbitrary fields
/// from the candidate provider or UI, and applies existing state machine.
#[derive(Clone, Copy, Debug)]
pub struct ReviewContext<'a> {
    pub revision: u64,
    pub review_token: &'a str,
    pub state_token: &'a str,
}
pub struct ReviewedSelection<'a> {
    pub candidate: &'a GeometryCandidate,
    pub expected_candidate_digest: &'a str,
    pub donor: ReviewedDonor,
    pub policy: Policy,
}
pub fn prepare_preview(
    draft: &RiggingDraft,
    current: ReviewContext<'_>,
    selected: ReviewedSelection<'_>,
) -> Result<PreparedPreview, CandidateError> {
    let ReviewContext {
        revision,
        review_token: current_review_token,
        state_token: current_state_token,
    } = current;
    let ReviewedSelection {
        candidate,
        expected_candidate_digest,
        donor,
        policy,
    } = selected;
    valid_scope(
        draft,
        revision,
        current_review_token,
        &candidate.input.scope,
        &candidate.input.review_token,
    )?;
    if !valid_lower_digest(expected_candidate_digest)
        || expected_candidate_digest != candidate.digest
        || candidate_hash(&candidate.input, &candidate.world_path) != candidate.digest
    {
        return Err(CandidateError::StaleCandidate);
    }
    let i = &candidate.input;
    if !current_candidate_frame(draft, i.component.instance)?.same(i.frame) {
        return Err(CandidateError::StaleReview);
    }
    if component_provenance(draft, &i.component)? != i.provenance {
        return Err(CandidateError::InvalidProvenance);
    }
    let wire = Intent {
        parent_bone_id: donor.bone_id,
        parent_slot: donor.slot,
        instance: u32::try_from(i.component.instance.index())
            .map_err(|_| CandidateError::InvalidProvenance)?,
        primitive: u32::try_from(i.component.primitive.index())
            .map_err(|_| CandidateError::InvalidProvenance)?,
        points: i.component.points.clone(),
        equivalent_points: i.component.equivalent_points.clone(),
        chain: candidate.world_path.clone(),
        policy,
    };
    let native = convert_wire_intent(draft, &i.scope, &wire)?;
    let request = Request {
        expected_state_token: current_state_token.into(),
        action: Action::Preview,
        expected_review_token: Some(current_review_token.into()),
        expected_proposal_token: None,
        intent: Some(wire.clone()),
        intents: None,
    };
    request.validate().map_err(CandidateError::InvalidWire)?;
    Ok(PreparedPreview {
        wire,
        native,
        request,
        candidate_digest: candidate.digest.clone(),
    })
}

#[derive(Debug)]
pub struct PreparedBatchPreview {
    pub wires: Vec<Intent>,
    pub native: Vec<BranchReviewIntent>,
    pub request: Request,
    pub candidate_digests: Vec<String>,
}
/// Exact atomic batch proposal; no solver or host transition is called here.
/// Disjoint component membership is checked before invoking the existing
/// stricter native proposal. The single form retains its existing token shape.
pub fn prepare_batch_preview(
    draft: &RiggingDraft,
    current: ReviewContext<'_>,
    choices: Vec<ReviewedSelection<'_>>,
) -> Result<PreparedBatchPreview, CandidateError> {
    if choices.is_empty() || choices.len() > m2m_document::rigging_branch_wire::MAX_REVIEW_BRANCHES
    {
        return Err(CandidateError::InvalidWire(
            "Supply one to sixteen reviewed candidates",
        ));
    }
    let mut digests = BTreeSet::new();
    let mut points = BTreeSet::new();
    let mut rows = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut wires = Vec::with_capacity(choices.len());
    let mut native = Vec::with_capacity(choices.len());
    let mut candidate_digests = Vec::with_capacity(choices.len());
    for choice in choices {
        let c = choice.candidate;
        if !digests.insert(c.digest())
            || c.input.component.points.iter().any(|&p| {
                !points.insert((c.input.component.instance, c.input.component.primitive, p))
            })
            || c.provenance()
                .selected_expanded_rows
                .iter()
                .any(|&r| !rows.insert(r))
            || c.world_path()
                .iter()
                .any(|p| !names.insert(p.name.as_str()))
        {
            return Err(CandidateError::Overlap);
        }
        let p = prepare_preview(draft, current, choice)?;
        wires.push(p.wire);
        native.push(p.native);
        candidate_digests.push(p.candidate_digest);
    }
    validate_batch(&wires).map_err(CandidateError::InvalidWire)?;
    let (intent, intents) = if wires.len() == 1 {
        (Some(wires[0].clone()), None)
    } else {
        (None, Some(wires.clone()))
    };
    let request = Request {
        expected_state_token: current.state_token.into(),
        action: Action::Preview,
        expected_review_token: Some(current.review_token.into()),
        expected_proposal_token: None,
        intent,
        intents,
    };
    request.validate().map_err(CandidateError::InvalidWire)?;
    Ok(PreparedBatchPreview {
        wires,
        native,
        request,
        candidate_digests,
    })
}

