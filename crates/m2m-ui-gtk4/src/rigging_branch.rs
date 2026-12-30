//! Private, reviewed topology + component-weight candidate. This is not
//! automatic branch discovery, nor a stock-template rig/animation identity.
//! The existing family solver runs once on the pre-extension topology.
use super::{finite32, vec3, RiggingDraft};
use crate::import_scene::{self, SourceScene};
use m2m_glb_animation_export::TrustedSkeleton;
use m2m_scene::{
    reviewed_branch::{
        preview_reviewed_branch, ReviewedBranchError, ReviewedBranchPoint, ReviewedBranchRequest,
        ReviewedBranchTarget,
    },
    Affine64, Limits, NodeId, PrimitiveId, SkinId, ValidatedScene,
};
use m2m_skin_core::{
    branch_weights::{
        propose_branch_weights, BaseAttachment, BranchWeightError, BranchWeightInput, ChainJoint,
        ProjectionPolicy,
    },
    SkinVertex,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, SkinnedRig, Vertex};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[path = "rigging_branch_collision.rs"]
pub mod collision;
#[path = "rigging_branch_donor.rs"]
mod donor;
pub use donor::DetachedDonorReport;

#[path = "rigging_branch_secondary.rs"]
mod secondary;
#[path = "rigging_candidate_review.rs"]
pub mod candidate_review;
pub use secondary::{BranchParticleChain, BranchSecondaryArtifacts, BranchSecondaryBridge, BranchSolverFrame};

const MAX_ROWS: usize = 200_000;
const MAX_BRANCHES: usize = 16;
const MAX_ADDED_JOINTS: usize = 128;
const BIND_TOL: f32 = 2e-5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchScope {
    pub revision: u64,
    /// SHA of the accepted session-owned geometry snapshot, NOT a reread
    /// of the owner's source path (contained glTF may have different bytes).
    pub source_sha256: [u8; 32],
    pub geometry_generation: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct BranchParentEvidence {
    pub slot: usize,
    pub node: NodeId,
    pub name: String,
    pub world: Affine64,
}
#[derive(Clone, Debug)]
pub struct BranchComponentIntent {
    pub instance: NodeId,
    pub primitive: PrimitiveId,
    /// Source control-point IDs, not expanded renderer vertex or triangle IDs.
    /// Must be complete for the reviewed region. No implicit geometric weld.
    pub points: Vec<u32>,
    /// Explicit confirmed equivalent distinct source points (e.g. UV seam).
    /// Repeated expanded rows belonging to the very same point are tied
    /// automatically, from source topology, not coordinate proximity.
    pub equivalent_points: Vec<Vec<u32>>,
}
#[derive(Clone, Debug)]
pub struct BranchReviewIntent {
    pub scope: BranchScope,
    pub parent: BranchParentEvidence,
    pub chain: Vec<ReviewedBranchPoint>,
    pub component: BranchComponentIntent,
    pub policy: ProjectionPolicy,
    /// Explicit donor-body-to-chain transition length, not an inferred value.
    pub fade_distance: f64,
}
#[derive(Debug)]
pub enum BranchError {
    OverlappingSourcePoint {
        first: usize,
        second: usize,
        point: u32,
    },
    OverlappingExpandedRow {
        first: usize,
        second: usize,
        row: u32,
    },
    AmbiguousCoincidentComponent,
    CoincidentBranchJoint {
        first: usize,
        second: usize,
    },
    Unsupported(&'static str),
    StaleReview,
    ResourceLimit,
    InvalidComponent(&'static str),
    Source(String),
    Topology(ReviewedBranchError),
    Native(String),
    Bind(String),
    Weights(BranchWeightError),
    HeldoutChanged,
}

/// Exact provenance for one explicitly reviewed intent in the atomic batch.
/// Indices are in request order, source points are primitive-local IDs, and
/// selected rows refer to the unchanged expanded renderer vertex buffer.
#[derive(Clone, Debug)]
pub struct BranchReceipt {
    pub instance: NodeId,
    pub primitive: PrimitiveId,
    pub parent: BranchParentEvidence,
    pub source_point_rows: Vec<(u32, Vec<u32>)>,
    pub selected_rows: Vec<u32>,
    pub joint_slots: std::ops::Range<usize>,
}

struct ComponentRows {
    selected: Vec<u32>,
    equivalents: Vec<Vec<u32>>,
    source_point_rows: Vec<(u32, Vec<u32>)>,
}

/// Never expose the contained RiggingDraft to stock-family APIs. Until a
/// visible custom authority accepts this exact candidate, it is private.
/// Dropping it leaves the original unbound edit/history untouched.
#[derive(Clone)]
pub struct BranchExtendedDraft {
    scope: BranchScope,
    identifier: String,
    prior_joint_count: usize,
    selected_rows: Vec<u32>,
    branches: Vec<BranchReceipt>,
    candidate: RiggingDraft,
    accepted: bool,
}
fn snapshot_sha(draft: &RiggingDraft) -> Result<[u8; 32], BranchError> {
    if !matches!(&draft.model.source, SourceScene::Glb(_))
        || draft.model.preview_path() == draft.model.path.as_path()
    {
        return Err(BranchError::Unsupported(
            "Review requires an immutable contained GLB/glTF geometry snapshot",
        ));
    }
    let bytes = import_scene::read(draft.model.preview_path(), 64 * 1024 * 1024)
        .map_err(BranchError::Source)?;
    Ok(Sha256::digest(bytes).into())
}
fn ensure_unbound(draft: &RiggingDraft) -> Result<(), BranchError> {
    if draft.bound
        || draft.authored_seed.is_some()
        || draft.editor.is_none()
        || draft.weight_editor.is_some()
        || draft.preview.animation.is_some()
    {
        return Err(BranchError::Unsupported(
            "Branch review requires an idle unbound stock template editor",
        ));
    }
    Ok(())
}
fn node_id(index: usize) -> Result<NodeId, BranchError> {
    Ok(NodeId::new(
        u32::try_from(index).map_err(|_| BranchError::ResourceLimit)?,
    ))
}
fn scene(rig: &SkinnedRig, digest: [u8; 32]) -> Result<ValidatedScene, BranchError> {
    let source = crate::rigging_edit::scene(rig).map_err(BranchError::Native)?;
    let mut scene = source.scene().clone();
    scene.source.content_sha256 = Some(digest);
    scene
        .validate(&Limits::default())
        .map_err(|e| BranchError::Native(format!("Current template hierarchy: {e:?}")))
}
fn parent_evidence(
    rig: &SkinnedRig,
    scene: &ValidatedScene,
    slot: usize,
) -> Result<BranchParentEvidence, BranchError> {
    let node = node_id(*rig.joint_nodes.get(slot).ok_or(BranchError::StaleReview)?)?;
    Ok(BranchParentEvidence {
        slot,
        node,
        name: rig
            .joint_names
            .get(slot)
            .ok_or(BranchError::StaleReview)?
            .clone(),
        world: scene.world(node).ok_or(BranchError::StaleReview)?,
    })
}
fn vertex_bits(v: &Vertex) -> [u32; 28] {
    let mut result = [0; 28];
    for (out, x) in result.iter_mut().zip(
        v.position
            .into_iter()
            .chain(v.normal)
            .chain(v.tex_coord)
            .chain(v.pbr_uv.into_iter().flatten())
            .chain(v.tangent)
            .chain(v.color),
    ) {
        *out = x.to_bits();
    }
    result
}
fn skin_bits(v: &Vertex) -> ([u16; 4], [u32; 4]) {
    (v.joints, v.weights.map(f32::to_bits))
}
fn identity_palette(rig: &SkinnedRig) -> bool {
    let rows = rig.skin_matrices(0.);
    let id = Mat4::identity().to_array();
    rows.len() == rig.joint_nodes.len()
        && rows.iter().all(|m| {
            m.iter()
                .zip(id)
                .all(|(&a, b)| a.is_finite() && (a - b).abs() <= BIND_TOL)
        })
}
fn exact_world(a: Affine64, b: Affine64) -> bool {
    a.0.map(f64::to_bits) == b.0.map(f64::to_bits)
}

/// Provenance bridge for the first ordinary single-instance/primitive scope.
/// Mirror exactly import_scene::geometry_preview traversal, including winding
/// reflection and unreferenced corners. Refuse morph/multiple instances
/// rather than interpreting inference raw IDs as render-buffer indexes.
fn component_rows(
    draft: &RiggingDraft,
    intent: &BranchComponentIntent,
) -> Result<ComponentRows, BranchError> {
    let SourceScene::Glb(source) = &draft.model.source else {
        return Err(BranchError::Unsupported(
            "Only contained ordinary geometry is supported",
        ));
    };
    let sc = source.scene();
    if !sc.skins.is_empty() || !sc.bindings.is_empty() || !sc.clips.is_empty() {
        return Err(BranchError::Unsupported(
            "An explicit geometry-only import is required",
        ));
    }
    let mut instances = sc
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.instance.as_ref().map(|ins| (i, ins)));
    let (index, ins) = instances
        .next()
        .ok_or(BranchError::InvalidComponent("Missing mesh instance"))?;
    if instances.next().is_some() || node_id(index)? != intent.instance || ins.binding.is_some() {
        return Err(BranchError::Unsupported(
            "Exactly one reviewed ordinary mesh instance is required",
        ));
    }
    let mesh = sc
        .meshes
        .get(ins.mesh.index())
        .ok_or(BranchError::StaleReview)?;
    if mesh.primitives.as_slice() != [intent.primitive] || !mesh.morph_slots.is_empty() {
        return Err(BranchError::Unsupported(
            "Branch provenance currently requires one primitive and no morph targets",
        ));
    }
    let p = sc
        .primitives
        .get(intent.primitive.index())
        .ok_or(BranchError::StaleReview)?;
    let geometry = source
        .geometry_world(intent.instance)
        .ok_or(BranchError::StaleReview)?;
    let reflected = import_scene::reflected_affine(geometry).map_err(BranchError::Native)?;
    let align = Affine64::translation(draft.model_position).compose(draft.geometry_transform);
    let extent = draft.mesh.positions.len();
    if extent > MAX_ROWS
        || intent.points.len() > MAX_ROWS
        || intent.equivalent_points.len() > MAX_ROWS
    {
        return Err(BranchError::ResourceLimit);
    }
    let reviewed = intent.points.iter().copied().collect::<BTreeSet<_>>();
    if reviewed.is_empty()
        || reviewed.len() != intent.points.len()
        || reviewed.iter().any(|&v| v as usize >= p.positions.len())
    {
        return Err(BranchError::InvalidComponent(
            "Invalid or duplicate source point membership",
        ));
    }
    let mut by_point = BTreeMap::<u32, Vec<u32>>::new();
    let mut at = 0usize;
    for corner in p
        .triangles
        .iter()
        .flat_map(|t| {
            let mut tri = *t;
            if reflected {
                tri.swap(1, 2);
            }
            tri.map(|v| v as usize)
        })
        .chain(p.unreferenced_corners())
    {
        let point = *p
            .corner_to_position
            .get(corner)
            .ok_or(BranchError::StaleReview)?;
        // Preserve the actual two-stage arithmetic to match geometry_preview+
        // update_geometry; composing matrix products changes rounding.
        let expected = align.transform_point(geometry.transform_point(p.positions[point as usize]));
        let actual = *draft
            .mesh
            .positions
            .get(at)
            .ok_or(BranchError::StaleReview)?;
        if expected != actual
            || draft
                .preview
                .vertices
                .get(at)
                .is_none_or(|v| v.position != expected.map(|x| x as f32))
        {
            return Err(BranchError::InvalidComponent(
                "Source corner/working geometry identity changed",
            ));
        }
        by_point
            .entry(point)
            .or_default()
            .push(u32::try_from(at).map_err(|_| BranchError::ResourceLimit)?);
        at += 1;
    }
    if at != extent
        || draft.mesh.triangles.len() != p.triangles.len()
        || draft
            .mesh
            .triangles
            .iter()
            .flatten()
            .copied()
            .ne(0..(p.triangles.len() * 3) as u32)
        || draft
            .preview
            .indices
            .iter()
            .copied()
            .ne(draft.mesh.triangles.iter().flatten().copied())
        || draft.preview.vertices.len() != extent
        || !reviewed.iter().all(|p| by_point.contains_key(p))
    {
        return Err(BranchError::InvalidComponent(
            "Incomplete source point/expanded row provenance",
        ));
    }
    // Fail closed on exact coincident split membership, rather than silently
    // crack a UV seam or weld unrelated overlapping geometry.
    let mut coincidence = BTreeMap::<[u64; 3], (bool, bool)>::new();
    for (&pt, rows) in &by_point {
        let position =
            draft.mesh.positions[rows[0] as usize].map(|x| if x == 0. { 0 } else { x.to_bits() });
        let flags = coincidence.entry(position).or_default();
        if reviewed.contains(&pt) {
            flags.0 = true;
        } else {
            flags.1 = true;
        }
        if flags.0 && flags.1 {
            return Err(BranchError::AmbiguousCoincidentComponent);
        }
    }
    let mut grouped = BTreeSet::new();
    let mut equivalents = Vec::new();
    for group in &intent.equivalent_points {
        if group.len() < 2 || group.len() > 64 {
            return Err(BranchError::InvalidComponent(
                "Invalid reviewed equivalence group",
            ));
        }
        let mut rows = Vec::new();
        for pt in group {
            if !reviewed.contains(pt) || !grouped.insert(*pt) {
                return Err(BranchError::InvalidComponent(
                    "Split/duplicate reviewed equivalent source group",
                ));
            }
            rows.extend_from_slice(by_point.get(pt).ok_or(BranchError::StaleReview)?);
        }
        equivalents.push(rows);
    }
    let mut selected = Vec::new();
    let mut source_point_rows = Vec::with_capacity(reviewed.len());
    for pt in reviewed {
        let rows = by_point.get(&pt).ok_or(BranchError::StaleReview)?;
        selected.extend_from_slice(rows);
        source_point_rows.push((pt, rows.clone()));
        if rows.len() > 1 && !grouped.contains(&pt) {
            equivalents.push(rows.clone());
        }
    }
    selected.sort_unstable();
    Ok(ComponentRows {
        selected,
        equivalents,
        source_point_rows,
    })
}

/// Read-only candidate detector authority shared with the existing explicit
/// branch transaction. It may inspect geometry, never edit bones or weights.
#[derive(Debug)]
pub(crate) enum CandidateReviewRefusal {
    Scope,
    Alignment,
    StaleSource,
    Provenance(String),
    Spherical(m2m_scene::spherical_rotor_review::Error),
}

pub(crate) struct ScopedSphericalReview {
    pub report: m2m_scene::spherical_rotor_review::Report,
    /// Separate exact Create alignment after imported geometry world mapping.
    pub alignment: Affine64,
}

/// All currently supported Create alignments are proper signed permutations
/// plus translation. This preserves radius, radial residual, covariance,
/// orientation and the detector's 26-direction sampled-support set. Refuse
/// future shears/scales/arbitrary rotations until measured in working space.
fn proper_axis_alignment(a: Affine64) -> bool {
    if !a.finite() { return false; }
    for i in 0..3 {
        if (0..3).filter(|&j| a.0[3*i+j].abs()==1.).count()!=1
            || (0..3).any(|j| {let v=a.0[3*i+j]; v != -1. && v != 0. && v != 1.})
            || (0..3).filter(|&j| a.0[3*j+i].abs()==1.).count()!=1 {
            return false;
        }
    }
    let [a,d,g,b,e,h,c,f,i,_,_,_]=a.0;
    a*(e*i-f*h)-b*(d*i-f*g)+c*(d*h-e*g)==1.
}

/// Run on the worker-owned immutable draft. Reuse component_rows' existing
/// exact two-stage world-position and source-corner/working-row provenance
/// checks for every represented source point before reporting any candidate.
pub(crate) fn review_spherical_geometry(
    draft: &RiggingDraft,
    scope: &BranchScope,
    instance: NodeId,
    primitive: PrimitiveId,
) -> Result<ScopedSphericalReview, CandidateReviewRefusal> {
    use CandidateReviewRefusal as R;
    if draft.branch_scope(scope.revision).map_err(|_|R::StaleSource)? != *scope {
        return Err(R::StaleSource);
    }
    let SourceScene::Glb(source)=&draft.model.source else {return Err(R::Scope);};
    let p=source.scene().primitives.get(primitive.index()).ok_or(R::Scope)?;
    if p.positions.len()>MAX_ROWS || p.corner_to_position.len()>MAX_ROWS
        || p.triangles.len()>MAX_ROWS {
        return Err(R::Spherical(m2m_scene::spherical_rotor_review::Error::Budget));
    }
    let points=p.corner_to_position.iter().copied().collect::<BTreeSet<_>>()
        .into_iter().collect::<Vec<_>>();
    component_rows(draft,&BranchComponentIntent {instance,primitive,points,equivalent_points:vec![]})
        .map_err(|e|R::Provenance(format!("{e:?}")))?;
    let alignment=Affine64::translation(draft.model_position).compose(draft.geometry_transform);
    if !proper_axis_alignment(alignment) {return Err(R::Alignment);}
    let report=m2m_scene::spherical_rotor_review::review(source,instance,primitive,Default::default())
        .map_err(R::Spherical)?;
    if report.instance!=instance || report.primitive!=primitive
        || report.source_sha256.is_some_and(|sha|sha!=scope.source_sha256)
        || draft.branch_scope(scope.revision).map_err(|_|R::StaleSource)? != *scope {
        return Err(R::StaleSource);
    }
    Ok(ScopedSphericalReview {report,alignment})
}

impl RiggingDraft {
    pub fn branch_scope(&self, revision: u64) -> Result<BranchScope, BranchError> {
        ensure_unbound(self)?;
        Ok(BranchScope {
            revision,
            source_sha256: snapshot_sha(self)?,
            geometry_generation: self.geometry_review_generation(),
        })
    }
    pub fn branch_parent(
        &self,
        scope: &BranchScope,
        slot: usize,
    ) -> Result<BranchParentEvidence, BranchError> {
        if self.branch_scope(scope.revision)? != *scope {
            return Err(BranchError::StaleReview);
        }
        parent_evidence(
            &self.preview,
            &scene(&self.preview, scope.source_sha256)?,
            slot,
        )
    }
}

/// Candidate creation and acceptance are intentionally separate. The host
/// must verify this receipt against the current owner revision before *any*
/// publication. Native render/export authority integration is a later gate.
impl BranchExtendedDraft {
    pub fn propose(
        original: &RiggingDraft,
        current_revision: u64,
        intent: &BranchReviewIntent,
    ) -> Result<Self, BranchError> {
        Self::propose_many(original, current_revision, std::slice::from_ref(intent))
    }

    /// Build all branches against the same immutable unbound draft. Validate
    /// source membership and all parent evidence before any bind. A batch
    /// creates one candidate and one acceptance, never partially publishes.
    /// Independent branches may share an original donor parent; dependencies
    /// on newly appended joints and overlapping/ambiguous component rows
    /// are deliberately not admitted. Request order defines append order.
    pub fn propose_many(
        original: &RiggingDraft,
        current_revision: u64,
        intents: &[BranchReviewIntent],
    ) -> Result<Self, BranchError> {
        let scope = original.branch_scope(current_revision)?;
        if intents.is_empty() || intents.len() > MAX_BRANCHES {
            return Err(BranchError::ResourceLimit);
        }
        let prior_joint_count = original.preview.joint_nodes.len();
        let limit =
            m2m_document::MAX_BONES.min(mesh2motion_rust_fork_desktop_wgpu_renderer::MAX_BONES);
        let source = scene(&original.preview, scope.source_sha256)?;
        let mut added = 0usize;
        let mut point_owner = BTreeMap::new();
        let mut joint_owner = BTreeMap::new();
        for (index, intent) in intents.iter().enumerate() {
            if scope != intent.scope {
                return Err(BranchError::StaleReview);
            }
            if intent.chain.len() < 2
                || intent.component.points.len() > MAX_ROWS
                || intent.component.equivalent_points.len() > MAX_ROWS
            {
                return Err(BranchError::ResourceLimit);
            }
            added = added
                .checked_add(intent.chain.len())
                .ok_or(BranchError::ResourceLimit)?;
            if added > MAX_ADDED_JOINTS
                || prior_joint_count
                    .checked_add(added)
                    .is_none_or(|n| n > limit)
            {
                return Err(BranchError::ResourceLimit);
            }
            let parent = parent_evidence(&original.preview, &source, intent.parent.slot)?;
            if parent != intent.parent || !exact_world(parent.world, intent.parent.world) {
                return Err(BranchError::StaleReview);
            }
            for &point in &intent.component.points {
                let key = (
                    intent.component.instance.index(),
                    intent.component.primitive.index(),
                    point,
                );
                if let Some(first) = point_owner.insert(key, index) {
                    if first != index {
                        return Err(BranchError::OverlappingSourcePoint {
                            first,
                            second: index,
                            point,
                        });
                    }
                    return Err(BranchError::InvalidComponent(
                        "Duplicate reviewed source point",
                    ));
                }
                if point_owner.len() > MAX_ROWS {
                    return Err(BranchError::ResourceLimit);
                }
            }
            for joint in &intent.chain {
                // Shared donor is allowed; coincident new joint locations
                // on distinct independently weighted chains need review.
                let key = joint
                    .world_position
                    .map(|v| if v == 0. { 0 } else { v.to_bits() });
                if let Some(first) = joint_owner.insert(key, index) {
                    if first != index {
                        return Err(BranchError::CoincidentBranchJoint {
                            first,
                            second: index,
                        });
                    }
                }
            }
        }
        let mut all_rows = BTreeMap::new();
        let mut components = Vec::with_capacity(intents.len());
        for (index, intent) in intents.iter().enumerate() {
            let component = component_rows(original, &intent.component)?;
            for &row in &component.selected {
                if let Some(first) = all_rows.insert(row, index) {
                    return Err(BranchError::OverlappingExpandedRow {
                        first,
                        second: index,
                        row,
                    });
                }
            }
            components.push(component);
        }
        let selected_rows = all_rows.into_keys().collect::<Vec<_>>();
        let reviewed_joints = original
            .preview
            .joint_nodes
            .iter()
            .map(|&n| node_id(n))
            .collect::<Result<Vec<_>, _>>()?;
        let joint_set = reviewed_joints.iter().copied().collect::<BTreeSet<_>>();
        let mut roots = reviewed_joints.iter().copied().filter(|n| {
            source.scene().nodes[n.index()]
                .parent
                .is_none_or(|p| !joint_set.contains(&p))
        });
        let root = roots
            .next()
            .ok_or(BranchError::InvalidComponent("Missing template root"))?;
        if roots.next().is_some() {
            return Err(BranchError::Unsupported("Multiple joint root template"));
        }
        let mut staged = source.clone();
        let mut appended = Vec::with_capacity(added);
        let mut ranges = Vec::with_capacity(intents.len());
        for intent in intents {
            let first = appended.len();
            // The first branch designates the unbound seed. Subsequent
            // requests extend only that validated, still unbound palette.
            let target = if first == 0 {
                ReviewedBranchTarget::UnboundSeed {
                    name: "Reviewed custom branch".into(),
                    root,
                    reviewed_joints: reviewed_joints.clone(),
                }
            } else {
                ReviewedBranchTarget::ExistingSkin {
                    skin: SkinId::new(0),
                    expected_joints: staged.scene().skins[0].joints.clone(),
                }
            };
            let preview = preview_reviewed_branch(
                &staged,
                current_revision,
                &ReviewedBranchRequest {
                    expected_revision: scope.revision,
                    expected_source_sha256: Some(scope.source_sha256),
                    expected_node_count: staged.scene().nodes.len(),
                    expected_skin_count: staged.scene().skins.len(),
                    expected_binding_count: 0,
                    target,
                    parent: intent.parent.node,
                    expected_parent_slot: intent.parent.slot,
                    expected_parent_name: intent.parent.name.clone(),
                    expected_parent_world: intent.parent.world,
                    minimum_segment_length: intent.policy.min_segment_length,
                    chain: intent.chain.clone(),
                },
                &Limits::default(),
            )
            .map_err(BranchError::Topology)?;
            if preview.prior_joint_count != prior_joint_count + first
                || preview.appended.len() != intent.chain.len()
                || preview.preexisting_binding_count != 0
            {
                return Err(BranchError::StaleReview);
            }
            appended.extend(preview.appended);
            ranges.push(first..appended.len());
            staged = preview.scene;
        }

        // Critical ordering: run the qualified legacy solver on ORIGINAL
        // topology only, not the appended donor's changed child counts.
        let mut candidate = original.clone();
        candidate.bind().map_err(BranchError::Bind)?;
        let baseline = candidate.preview.clone();
        if !identity_palette(&baseline) {
            return Err(BranchError::Bind(
                "Initial template rest palette is not identity".into(),
            ));
        }
        let rig = &mut candidate.preview;
        for joint in &appended {
            if joint.node.index() != rig.nodes.len()
                || joint.joint_slot != rig.joint_nodes.len()
                || joint.inverse_bind.is_some()
            {
                return Err(BranchError::StaleReview);
            }
            let name = staged.scene().nodes[joint.node.index()].name.clone();
            let parent = rig
                .nodes
                .get_mut(joint.parent.index())
                .ok_or(BranchError::StaleReview)?;
            let mut node = parent.clone(); // Native node type is not re-exported; copy layout, not its transform.
            parent.children.push(joint.node.index());
            node.name = name.clone();
            node.translation = vec3(joint.local_translation).map_err(BranchError::Native)?;
            node.rotation = [0., 0., 0., 1.];
            node.scale = [1.; 3];
            node.children.clear();
            rig.nodes.push(node);
            rig.joint_nodes.push(joint.node.index());
            rig.joint_names.push(name);
        }
        // Validate the actual serialized Float32 skeleton, not merely the
        // ideal f64 scene. Keep existing inverse bind bytes, use tail only.
        let actual = scene(rig, scope.source_sha256)?;
        for i in 0..baseline.nodes.len() {
            if !exact_world(
                source.world(node_id(i)?).ok_or(BranchError::StaleReview)?,
                actual.world(node_id(i)?).ok_or(BranchError::StaleReview)?,
            ) {
                return Err(BranchError::HeldoutChanged);
            }
        }
        let matrices = crate::rigging_edit::bind_matrices(rig).map_err(BranchError::Bind)?;
        if matrices.len() != rig.joint_nodes.len()
            || baseline.inverse_bind.len() != prior_joint_count
        {
            return Err(BranchError::StaleReview);
        }
        rig.inverse_bind
            .extend_from_slice(&matrices[prior_joint_count..]);
        let mut chain = Vec::new();
        for joint in &appended {
            let world = actual
                .world(joint.node)
                .ok_or(BranchError::StaleReview)?
                .transform_point([0.; 3]);
            if world
                .iter()
                .zip(joint.world_position)
                .any(|(&a, b)| (a - b).abs() > 2e-5 * (1. + b.abs()))
            {
                return Err(BranchError::Native(
                    "Reviewed branch cannot be represented in native Float32 TRS".into(),
                ));
            }
            chain.push(ChainJoint {
                slot: u32::try_from(joint.joint_slot).map_err(|_| BranchError::ResourceLimit)?,
                position: world,
            });
        }
        if !identity_palette(rig) {
            return Err(BranchError::Bind(
                "Extended rest palette is not identity".into(),
            ));
        }

        let source_rows = baseline
            .vertices
            .iter()
            .map(|v| SkinVertex {
                joints: v.joints.map(u32::from),
                weights: v.weights.map(f64::from),
            })
            .collect::<Vec<_>>();
        let mut branches = Vec::with_capacity(intents.len());
        let mut realized_positions = BTreeMap::new();
        for (index, ((intent, component), range)) in intents
            .iter()
            .zip(components)
            .zip(ranges.iter())
            .enumerate()
        {
            for joint in &chain[range.clone()] {
                let key = joint
                    .position
                    .map(|v| if v == 0. { 0 } else { v.to_bits() });
                if let Some(first) = realized_positions.insert(key, index) {
                    if first != index {
                        return Err(BranchError::CoincidentBranchJoint {
                            first,
                            second: index,
                        });
                    }
                }
            }
            let rows = propose_branch_weights(&BranchWeightInput {
                positions: &candidate.mesh.positions,
                source: &source_rows,
                reviewed_rows: &component.selected,
                equivalent_groups: &component.equivalents,
                chain: &chain[range.clone()],
                joint_count: rig.joint_nodes.len(),
                base_attachment: Some(BaseAttachment {
                    slot: u32::try_from(intent.parent.slot)
                        .map_err(|_| BranchError::ResourceLimit)?,
                    fade_distance: intent.fade_distance,
                }),
                policy: intent.policy,
            })
            .map_err(BranchError::Weights)?;
            if rows
                .iter()
                .map(|(i, _)| *i)
                .ne(component.selected.iter().copied())
            {
                return Err(BranchError::HeldoutChanged);
            }
            for (i, row) in rows {
                let mut joints = [0; 4];
                let mut weights = [0.; 4];
                for lane in 0..4 {
                    joints[lane] =
                        u16::try_from(row.joints[lane]).map_err(|_| BranchError::ResourceLimit)?;
                    weights[lane] = finite32(row.weights[lane]).map_err(BranchError::Native)?;
                    if usize::from(joints[lane]) >= rig.joint_nodes.len() || weights[lane] < 0. {
                        return Err(BranchError::InvalidComponent(
                            "Invalid native branch weight slot",
                        ));
                    }
                }
                if (weights.iter().sum::<f32>() - 1.).abs() > 1e-5 {
                    return Err(BranchError::InvalidComponent(
                        "Branch Float32 row is not normalized",
                    ));
                }
                let v = rig
                    .vertices
                    .get_mut(i as usize)
                    .ok_or(BranchError::HeldoutChanged)?;
                v.joints = joints;
                v.weights = weights;
            }
            branches.push(BranchReceipt {
                instance: intent.component.instance,
                primitive: intent.component.primitive,
                parent: intent.parent.clone(),
                source_point_rows: component.source_point_rows,
                selected_rows: component.selected,
                joint_slots: (prior_joint_count + range.start)..(prior_joint_count + range.end),
            });
        }
        // Old transforms, palette, materials and geometry were cloned, not
        // regenerated. Verify all vertex attributes and every held-out row.
        let selected = selected_rows.iter().copied().collect::<BTreeSet<_>>();
        for (i, (a, b)) in rig.nodes.iter().zip(&baseline.nodes).enumerate() {
            let extra = intents
                .iter()
                .zip(&ranges)
                .filter(|(intent, _)| intent.parent.node.index() == i)
                .map(|(_, range)| appended[range.start].node.index())
                .collect::<Vec<_>>();
            if a.name != b.name
                || a.translation.map(f32::to_bits) != b.translation.map(f32::to_bits)
                || a.rotation.map(f32::to_bits) != b.rotation.map(f32::to_bits)
                || a.scale.map(f32::to_bits) != b.scale.map(f32::to_bits)
                || a.children.len() != b.children.len() + extra.len()
                || a.children[..b.children.len()] != b.children
                || a.children[b.children.len()..] != extra
            {
                return Err(BranchError::HeldoutChanged);
            }
        }
        if rig.indices != baseline.indices
            || rig.vertices.len() != baseline.vertices.len()
            || rig.joint_nodes[..prior_joint_count] != baseline.joint_nodes
            || rig.joint_names[..prior_joint_count] != baseline.joint_names
            || rig.inverse_bind[..prior_joint_count]
                .iter()
                .zip(&baseline.inverse_bind)
                .any(|(a, b)| a.to_array().map(f32::to_bits) != b.to_array().map(f32::to_bits))
            || rig
                .vertices
                .iter()
                .zip(&baseline.vertices)
                .enumerate()
                .any(|(i, (a, b))| {
                    vertex_bits(a) != vertex_bits(b)
                        || (!selected.contains(&(i as u32)) && skin_bits(a) != skin_bits(b))
                })
        {
            return Err(BranchError::HeldoutChanged);
        }
        if !identity_palette(rig) {
            return Err(BranchError::HeldoutChanged);
        }
        crate::rigging_weights::WeightEditor::validate(rig).map_err(BranchError::Bind)?;
        if snapshot_sha(original)? != scope.source_sha256 {
            return Err(BranchError::StaleReview);
        }

        // Distinct custom identity scoped to exact reviewed graph, not stock
        // family IDs. Source family remains private baseline provenance.
        let identity =
            crate::display_export::trusted(rig, "reviewed-branch").map_err(BranchError::Native)?;
        let identifier = format!(
            "reviewed-branch-{}-{}",
            scope.geometry_generation, identity.rig.fingerprint
        );
        let _ = crate::display_export::trusted(rig, &identifier).map_err(BranchError::Native)?;
        // Existing editor pose-history stores only locals/IBMs, not topology.
        // Never leak that history to the custom branch candidate.
        candidate.editor = None;
        Ok(Self {
            scope,
            identifier,
            prior_joint_count,
            selected_rows,
            branches,
            candidate,
            accepted: false,
        })
    }
    pub fn scope(&self) -> &BranchScope {
        &self.scope
    }
    pub fn identifier(&self) -> &str {
        &self.identifier
    }
    pub fn prior_joint_count(&self) -> usize {
        self.prior_joint_count
    }
    pub fn selected_rows(&self) -> &[u32] {
        &self.selected_rows
    }
    pub fn branches(&self) -> &[BranchReceipt] {
        &self.branches
    }
    pub fn preview(&self) -> &SkinnedRig {
        &self.candidate.preview
    }
    pub fn trusted(&self) -> Result<TrustedSkeleton, BranchError> {
        crate::display_export::trusted(self.preview(), &self.identifier)
            .map_err(BranchError::Native)
    }
    /// Explicit acceptance of this one private candidate. The owner draft
    /// remains untouched; a future GUI authority owns render publication and
    /// atomic replacement/undo, not stock editor history.
    pub fn accept(
        &mut self,
        current: &RiggingDraft,
        current_revision: u64,
    ) -> Result<(), BranchError> {
        if current.branch_scope(current_revision)? != self.scope {
            return Err(BranchError::StaleReview);
        }
        self.accepted = true;
        Ok(())
    }
    /// Undo this prototype's one acceptance, returning to the unchanged
    /// external template authority. Redo requires revalidating the scope.
    pub fn cancel_acceptance(&mut self) {
        self.accepted = false;
    }
    pub fn accepted(&self) -> bool {
        self.accepted
    }
    pub fn export_full_skin(&self) -> Result<Vec<u8>, BranchError> {
        if !self.accepted {
            return Err(BranchError::Unsupported(
                "Accept reviewed branch before export",
            ));
        }
        if snapshot_sha(&self.candidate)? != self.scope.source_sha256 {
            return Err(BranchError::StaleReview);
        }
        self.candidate
            .export_full_skin()
            .map_err(BranchError::Native)
    }
}

#[cfg(test)]
mod spherical_host_alignment_tests {
    use super::*;
    #[test]
    fn only_proper_axis_alignment_preserves_review_diagnostics() {
        let turn=Affine64([0.,0.,-1., 0.,1.,0., 1.,0.,0., 0.,0.,0.]);
        let align=Affine64::translation([2.,-3.,4.]).compose(turn).compose(turn).compose(turn);
        assert!(proper_axis_alignment(align));
        assert_eq!(align.transform_point([1.,2.,3.]),[-1.,-1.,5.]);
        assert!(!proper_axis_alignment(Affine64([-1.,0.,0., 0.,1.,0., 0.,0.,1., 0.,0.,0.])));
        assert!(!proper_axis_alignment(Affine64([2.,0.,0., 0.,1.,0., 0.,0.,1., 0.,0.,0.])));
        assert!(!proper_axis_alignment(Affine64([1.,0.,0., 1.,1.,0., 0.,0.,1., 0.,0.,0.])));
    }
}
