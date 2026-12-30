//! Collision-only geometry and explicit review gate. No contact solver,
//! implied solid interior, body elasticity, topology weld or GPU admission.
//! Exact source control-point identity (only same-point expanded copies),
//! independent branch membership and all heldout body triangles are retained.
use super::{
    component_rows, skin_bits, snapshot_sha, BranchComponentIntent, BranchSecondaryBridge,
};
use crate::import_scene::SourceScene;
use m2m_deform_physics::kinematic_contact as oracle;
use m2m_scene::{NodeId, PrimitiveId};
use mesh2motion_rust_fork_desktop_wgpu_renderer::Mat4;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SOURCE_ROWS: usize = 200_000;
const MAX_OVERLAPS: usize = 200_000;
const REVIEW_OFFSET_TOL_M: f64 = 5e-5;

/// IDs are scoped by the immutable inventory's instance, primitive and token.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CollisionPointId(pub u32);
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CollisionFaceId(pub u32);
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CollisionEdgeId(pub [CollisionPointId; 2]);
impl CollisionEdgeId {
    fn new(a: CollisionPointId, b: CollisionPointId) -> Self {
        let mut points = [a, b];
        points.sort();
        Self(points)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurfaceOwner {
    Body,
    Branch(usize),
}
#[derive(Clone, Debug)]
pub struct CollisionSurfacePoint {
    pub id: CollisionPointId,
    pub expanded_rows: Vec<u32>,
    pub owner: SurfaceOwner,
    pub t0_world_m: [f32; 3],
}
#[derive(Clone, Debug)]
pub struct CollisionSurfaceFace {
    pub id: CollisionFaceId,
    pub points: [CollisionPointId; 3],
    pub owner: SurfaceOwner,
}
#[derive(Clone, Debug)]
struct RodOwner {
    root_node: NodeId,
    particles: usize,
    t0_root_m: [f32; 3],
}
#[derive(Debug, PartialEq, Eq)]
pub enum CollisionReviewError {
    StaleScope,
    ResourceLimit,
    Unsupported(&'static str),
    InvalidPoint,
    InvalidFace,
    DuplicateTopology,
    MixedFace,
    InvalidPair,
    MissingRootReview,
    DuplicateRootReview,
    InvalidAttachment,
    InvalidOverlap,
    DuplicateOverlap,
    UnreviewedInitialOverlap,
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SurfaceOverlapPair {
    pub branch_face: CollisionFaceId,
    pub body_face: CollisionFaceId,
}
/// Supplied by a separately qualified actual-geometry overlap witness. This
/// inventory validates identities/scope, NOT the witness's geometric truth.
/// No implicit empty observation or automatic permission from contact output.
#[derive(Clone, Debug)]
pub struct InitialOverlapObservation {
    pub expected_token: [u8; 32],
    pub exact_pairs: Vec<SurfaceOverlapPair>,
}
#[derive(Clone, Debug)]
pub struct RootAttachmentReview {
    pub branch: usize,
    pub root_node: NodeId,
    /// A separately reviewed actual body triangle, NOT a bone donor ID.
    pub anchor_face: CollisionFaceId,
    /// Exact point on the source face in its admitted winding order.
    pub barycentric: [f64; 3],
    /// Explicit root minus anchor displacement in the frozen actual t0 pose.
    pub root_minus_anchor_m: [f64; 3],
    /// Only listed incident faces at the anchor support may be excluded for
    /// this exact root particle. No branch segment or entire collar exclusion.
    pub incident_root_faces: Vec<CollisionFaceId>,
}
#[derive(Clone, Debug)]
pub struct CollisionSurfaceReview {
    pub expected_token: [u8; 32],
    /// Explicit source-compatible point-contact radius, in metres. Not a
    /// biological thickness or inferred whole-tube radius.
    pub contact_radius_m: f64,
    pub attachments: Vec<RootAttachmentReview>,
    /// Exact reviewed initial surface overlaps, retained as audit evidence.
    /// Their presence does NOT exclude any solver pair or permit penetration.
    pub acknowledged_initial_overlaps: Vec<SurfaceOverlapPair>,
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RodBodyContactPair {
    VertexFace {
        branch: usize,
        vertex: usize,
        face: CollisionFaceId,
    },
    EdgeEdge {
        branch: usize,
        segment: usize,
        edge: CollisionEdgeId,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactDisposition {
    Participates,
    ReviewedRootAttachment,
}
pub struct CollisionSurfaceInventory {
    instance: NodeId,
    primitive: PrimitiveId,
    token: [u8; 32],
    driver_context_sha256: [u8; 32],
    points: BTreeMap<CollisionPointId, CollisionSurfacePoint>,
    faces: BTreeMap<CollisionFaceId, CollisionSurfaceFace>,
    body_edges: BTreeSet<CollisionEdgeId>,
    rods: Vec<RodOwner>,
}
pub struct ReviewedCollisionSurface<'a> {
    inventory: &'a CollisionSurfaceInventory,
    excluded_root_pairs: BTreeSet<RodBodyContactPair>,
    initial_overlaps: BTreeSet<SurfaceOverlapPair>,
    contact_radius_m: f64,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    std::array::from_fn(|i| f64::from(a[i]) - f64::from(b[i]))
}
fn finite_face(points: [[f32; 3]; 3]) -> bool {
    let a = sub(points[1], points[0]);
    let b = sub(points[2], points[0]);
    let cross = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    cross.into_iter().any(|x| x != 0.) && cross.iter().all(|x| x.is_finite())
}

impl CollisionSurfaceInventory {
    /// Extract existing source-point identity from accepted branch review and
    /// the identical native primary driver t=0 pose. No distinct source IDs
    /// are merged, even if they coincide. Open surface is valid for unsigned
    /// external contact ONLY; signed volume admission is deliberately absent.
    pub fn from_bridge(bridge: &BranchSecondaryBridge<'_>) -> Result<Self, CollisionReviewError> {
        use CollisionReviewError::*;
        let accepted = bridge.collision_candidate();
        let draft = &accepted.candidate;
        if !accepted.accepted() || snapshot_sha(draft).ok() != Some(accepted.scope().source_sha256)
        {
            return Err(StaleScope);
        }
        let first = accepted.branches().first().ok_or(InvalidFace)?;
        if accepted
            .branches()
            .iter()
            .any(|b| b.instance != first.instance || b.primitive != first.primitive)
        {
            return Err(Unsupported("Multiple source primitives"));
        }
        let SourceScene::Glb(source) = &draft.model.source else {
            return Err(Unsupported("Contained GLB source required"));
        };
        let primitive = source
            .scene()
            .primitives
            .get(first.primitive.index())
            .ok_or(StaleScope)?;
        let all_points = primitive
            .corner_to_position
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        let rows = component_rows(
            draft,
            &BranchComponentIntent {
                instance: first.instance,
                primitive: first.primitive,
                points: all_points.into_iter().collect(),
                equivalent_points: vec![],
            },
        )
        .map_err(|_| StaleScope)?;
        let driver = bridge.primary_driver();
        let matrices = driver.skin_matrices(0.);
        let mut membership = BTreeMap::new();
        for (i, b) in accepted.branches().iter().enumerate() {
            for (p, rs) in &b.source_point_rows {
                if membership.insert(*p, (i, rs)).is_some() {
                    return Err(DuplicateTopology);
                }
            }
        }
        let mut point_by_row = vec![None; driver.vertices.len()];
        let mut points = Vec::new();
        for (p, expanded) in rows.source_point_rows {
            let id = CollisionPointId(p);
            let (&row, _) = expanded.split_first().ok_or(InvalidPoint)?;
            let vertex = driver.vertices.get(row as usize).ok_or(InvalidPoint)?;
            let owner = if let Some((branch, evidence)) = membership.remove(&p) {
                if evidence != &expanded {
                    return Err(StaleScope);
                }
                SurfaceOwner::Branch(branch)
            } else {
                SurfaceOwner::Body
            };
            for &r in &expanded {
                let other = driver.vertices.get(r as usize).ok_or(InvalidPoint)?;
                if point_by_row[r as usize].replace(id).is_some()
                    || other.position != vertex.position
                    || skin_bits(other) != skin_bits(vertex)
                {
                    return Err(Unsupported(
                        "Same source point has inconsistent posed row provenance",
                    ));
                }
            }
            let mut posed = [0f32; 3];
            for (&slot, &weight) in vertex.joints.iter().zip(&vertex.weights) {
                if !weight.is_finite()
                    || weight < 0.
                    || (owner == SurfaceOwner::Body
                        && weight > 0.
                        && usize::from(slot) >= accepted.prior_joint_count())
                {
                    return Err(InvalidPoint);
                }
                let m = matrices.get(usize::from(slot)).ok_or(InvalidPoint)?;
                let at = Mat4::from_array(*m).transform_point(vertex.position);
                for j in 0..3 {
                    posed[j] += at[j] * weight;
                }
            }
            points.push(CollisionSurfacePoint {
                id,
                expanded_rows: expanded,
                owner,
                t0_world_m: posed,
            });
        }
        if !membership.is_empty() || point_by_row.iter().any(Option::is_none) {
            return Err(StaleScope);
        }
        let mut faces = Vec::new();
        for (i, face) in draft.mesh.triangles.iter().enumerate() {
            let [a, b, c] = *face;
            let point_id = |row: u32| {
                point_by_row
                    .get(row as usize)
                    .copied()
                    .flatten()
                    .ok_or(StaleScope)
            };
            let ids = [point_id(a)?, point_id(b)?, point_id(c)?];
            // Actual primitive face order and working row order have already
            // been proved by component_rows, including reflected winding.
            let owner = points
                .binary_search_by_key(&ids[0], |p| p.id)
                .ok()
                .map(|i| points[i].owner)
                .ok_or(StaleScope)?;
            faces.push(CollisionSurfaceFace {
                id: CollisionFaceId(u32::try_from(i).map_err(|_| ResourceLimit)?),
                points: ids,
                owner,
            });
        }
        let initial = bridge.initial_positions().map_err(|_| StaleScope)?;
        let rods = bridge
            .branches()
            .iter()
            .map(|c| {
                Ok(RodOwner {
                    root_node: *c.joint_nodes.first().ok_or(StaleScope)?,
                    particles: c.particle_rows.len(),
                    t0_root_m: *initial.get(c.particle_rows.start).ok_or(StaleScope)?,
                })
            })
            .collect::<Result<Vec<_>, CollisionReviewError>>()?;
        Self::new(
            first.instance,
            first.primitive,
            bridge.collision_context().as_bytes(),
            points,
            faces,
            rods,
        )
    }
    fn new(
        instance: NodeId,
        primitive: PrimitiveId,
        context: &[u8],
        points: Vec<CollisionSurfacePoint>,
        faces: Vec<CollisionSurfaceFace>,
        rods: Vec<RodOwner>,
    ) -> Result<Self, CollisionReviewError> {
        use CollisionReviewError::*;
        if points.is_empty()
            || faces.is_empty()
            || rods.is_empty()
            || points.len() > MAX_SOURCE_ROWS
            || faces.len() > MAX_SOURCE_ROWS
            || context.is_empty()
        {
            return Err(ResourceLimit);
        }
        if rods
            .iter()
            .any(|r| r.particles < 2 || !r.t0_root_m.iter().all(|x| x.is_finite()))
        {
            return Err(InvalidPoint);
        }
        let mut hash = Sha256::new();
        hash.update(b"m2m/collision-surface-v1/unsigned-only");
        hash.update((context.len() as u64).to_le_bytes());
        hash.update(context);
        hash.update(instance.index().to_le_bytes());
        hash.update(primitive.index().to_le_bytes());
        let mut by_point = BTreeMap::new();
        let mut expanded = BTreeSet::new();
        for p in points {
            if p.expanded_rows.is_empty()
                || !p.t0_world_m.iter().all(|x| x.is_finite())
                || matches!(p.owner, SurfaceOwner::Branch(i) if i>=rods.len())
                || p.expanded_rows.iter().any(|r| !expanded.insert(*r))
            {
                return Err(InvalidPoint);
            }
            if by_point.insert(p.id, p).is_some() {
                return Err(DuplicateTopology);
            }
        }
        if expanded.len() > MAX_SOURCE_ROWS {
            return Err(ResourceLimit);
        }
        let mut by_face = BTreeMap::new();
        let mut triples = BTreeSet::new();
        let mut body_edges = BTreeSet::new();
        let mut counts = vec![0usize; rods.len() + 1];
        for face in faces {
            let mut sorted = face.points;
            sorted.sort();
            if sorted[0] == sorted[1] || sorted[1] == sorted[2] || !triples.insert(sorted) {
                return Err(DuplicateTopology);
            }
            let mut coords = [[0.; 3]; 3];
            for (i, id) in face.points.iter().enumerate() {
                let p = by_point.get(id).ok_or(InvalidFace)?;
                if p.owner != face.owner {
                    return Err(MixedFace);
                }
                coords[i] = p.t0_world_m;
            }
            if !finite_face(coords) {
                return Err(InvalidFace);
            }
            match face.owner {
                SurfaceOwner::Body => {
                    counts[0] += 1;
                    for k in 0..3 {
                        body_edges.insert(CollisionEdgeId::new(
                            face.points[k],
                            face.points[(k + 1) % 3],
                        ));
                    }
                }
                SurfaceOwner::Branch(i) => {
                    *counts.get_mut(i + 1).ok_or(InvalidFace)? += 1;
                }
            }
            if by_face.insert(face.id, face).is_some() {
                return Err(DuplicateTopology);
            }
        }
        if counts.contains(&0) {
            return Err(InvalidFace);
        }
        for p in by_point.values() {
            hash.update(p.id.0.to_le_bytes());
            hash.update(
                (match p.owner {
                    SurfaceOwner::Body => 0,
                    SurfaceOwner::Branch(i) => i + 1,
                } as u64)
                    .to_le_bytes(),
            );
            hash.update((p.expanded_rows.len() as u64).to_le_bytes());
            for r in &p.expanded_rows {
                hash.update(r.to_le_bytes());
            }
            for x in p.t0_world_m {
                hash.update(x.to_bits().to_le_bytes());
            }
        }
        for face in by_face.values() {
            hash.update(face.id.0.to_le_bytes());
            for p in face.points {
                hash.update(p.0.to_le_bytes());
            }
            hash.update(
                (match face.owner {
                    SurfaceOwner::Body => 0,
                    SurfaceOwner::Branch(i) => i + 1,
                } as u64)
                    .to_le_bytes(),
            );
        }
        for r in &rods {
            hash.update(r.root_node.index().to_le_bytes());
            hash.update((r.particles as u64).to_le_bytes());
            for x in r.t0_root_m {
                hash.update(x.to_bits().to_le_bytes());
            }
        }
        Ok(Self {
            instance,
            primitive,
            token: hash.finalize().into(),
            driver_context_sha256: Sha256::digest(context).into(),
            points: by_point,
            faces: by_face,
            body_edges,
            rods,
        })
    }
    pub fn token(&self) -> [u8; 32] {
        self.token
    }
    pub fn source_identity(&self) -> (NodeId, PrimitiveId) {
        (self.instance, self.primitive)
    }
    pub fn points(&self) -> impl Iterator<Item = &CollisionSurfacePoint> {
        self.points.values()
    }
    pub fn faces(&self) -> impl Iterator<Item = &CollisionSurfaceFace> {
        self.faces.values()
    }
    pub fn body_edges(&self) -> impl Iterator<Item = &CollisionEdgeId> {
        self.body_edges.iter()
    }
    fn body_face(
        &self,
        id: CollisionFaceId,
    ) -> Result<&CollisionSurfaceFace, CollisionReviewError> {
        self.faces
            .get(&id)
            .filter(|f| f.owner == SurfaceOwner::Body)
            .ok_or(CollisionReviewError::InvalidPair)
    }
    fn overlaps(
        &self,
        pairs: &[SurfaceOverlapPair],
    ) -> Result<BTreeSet<SurfaceOverlapPair>, CollisionReviewError> {
        use CollisionReviewError::*;
        if pairs.len() > MAX_OVERLAPS {
            return Err(ResourceLimit);
        }
        let mut set = BTreeSet::new();
        for &p in pairs {
            if self.body_face(p.body_face).is_err()
                || !self
                    .faces
                    .get(&p.branch_face)
                    .is_some_and(|f| matches!(f.owner, SurfaceOwner::Branch(_)))
            {
                return Err(InvalidOverlap);
            }
            if !set.insert(p) {
                return Err(DuplicateOverlap);
            }
        }
        Ok(set)
    }
    pub fn admit_review(
        &self,
        review: &CollisionSurfaceReview,
        observed: &InitialOverlapObservation,
    ) -> Result<ReviewedCollisionSurface<'_>, CollisionReviewError> {
        use CollisionReviewError::*;
        if review.expected_token != self.token || observed.expected_token != self.token {
            return Err(StaleScope);
        }
        // Exact currently admitted tinyNeDO Config radius range. A review
        // cannot exclude arbitrary distant geometry by supplying an offset.
        if !review.contact_radius_m.is_finite() || !(1e-5..=10.).contains(&review.contact_radius_m)
        {
            return Err(InvalidAttachment);
        }
        let initial_overlaps = self.overlaps(&observed.exact_pairs)?;
        if initial_overlaps != self.overlaps(&review.acknowledged_initial_overlaps)? {
            return Err(UnreviewedInitialOverlap);
        }
        let mut roots = BTreeSet::new();
        let mut excluded_root_pairs = BTreeSet::new();
        for a in &review.attachments {
            let rod = self.rods.get(a.branch).ok_or(InvalidAttachment)?;
            if !roots.insert(a.branch) {
                return Err(DuplicateRootReview);
            }
            if rod.root_node != a.root_node
                || !a
                    .barycentric
                    .iter()
                    .all(|x| x.is_finite() && *x >= 0. && *x <= 1.)
                || (a.barycentric.iter().sum::<f64>() - 1.).abs() > 1e-12
                || !a.root_minus_anchor_m.iter().all(|x| x.is_finite())
            {
                return Err(InvalidAttachment);
            }
            let face = self
                .body_face(a.anchor_face)
                .map_err(|_| InvalidAttachment)?;
            let support = face
                .points
                .iter()
                .zip(a.barycentric)
                .filter_map(|(&p, w)| (w > 0.).then_some(p))
                .collect::<Vec<_>>();
            let anchor: [f64; 3] = std::array::from_fn(|j| {
                face.points
                    .iter()
                    .zip(a.barycentric)
                    .map(|(p, w)| f64::from(self.points[p].t0_world_m[j]) * w)
                    .sum()
            });
            if (0..3).any(|j| {
                (f64::from(rod.t0_root_m[j]) - anchor[j] - a.root_minus_anchor_m[j]).abs()
                    > REVIEW_OFFSET_TOL_M
            }) {
                return Err(InvalidAttachment);
            }
            let gap = (0..3)
                .map(|j| (f64::from(rod.t0_root_m[j]) - anchor[j]).powi(2))
                .sum::<f64>()
                .sqrt();
            if !gap.is_finite() || gap > review.contact_radius_m {
                return Err(InvalidAttachment);
            }
            let faces = a
                .incident_root_faces
                .iter()
                .copied()
                .collect::<BTreeSet<_>>();
            if faces.len() != a.incident_root_faces.len() || !faces.contains(&a.anchor_face) {
                return Err(InvalidAttachment);
            }
            for f in faces {
                let body = self.body_face(f).map_err(|_| InvalidAttachment)?;
                if !support.iter().all(|p| body.points.contains(p)) {
                    return Err(InvalidAttachment);
                }
                excluded_root_pairs.insert(RodBodyContactPair::VertexFace {
                    branch: a.branch,
                    vertex: 0,
                    face: f,
                });
            }
        }
        if roots.len() != self.rods.len() {
            return Err(MissingRootReview);
        }
        Ok(ReviewedCollisionSurface {
            inventory: self,
            excluded_root_pairs,
            initial_overlaps,
            contact_radius_m: review.contact_radius_m,
        })
    }
}
/// Exact current/previous solver candidate rows in admitted dense particle
/// order. The caller still owns actual readback and broadphase provenance.
pub struct RodBodyOracleFrame<'a> {
    pub current_time_s: f32,
    pub previous_time_s: f32,
    pub current_rod_rows_m: &'a [[f32; 3]],
    pub previous_rod_rows_m: &'a [[f32; 3]],
}
#[derive(Debug, PartialEq, Eq)]
pub enum CollisionOracleError {
    Review(CollisionReviewError),
    Contact(oracle::ContactError),
    StaleBridge,
    InvalidFrame,
    InvalidBodyPoint,
    Driver(String),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RodBodyOracleOutcome {
    VertexFace(oracle::ContactOutcome<1>),
    EdgeEdge(oracle::ContactOutcome<2>),
}
impl ReviewedCollisionSurface<'_> {
    fn oracle_disposition(
        &self,
        pair: RodBodyContactPair,
    ) -> Result<oracle::PairDisposition, CollisionOracleError> {
        match self
            .disposition(pair)
            .map_err(CollisionOracleError::Review)?
        {
            ContactDisposition::Participates => Ok(oracle::PairDisposition::Participates),
            ContactDisposition::ReviewedRootAttachment => {
                Ok(oracle::PairDisposition::ReviewedRootAttachment)
            }
        }
    }
    /// A single exact, explicitly reviewed pair. Sample only the actual
    /// authenticated body driver at the two source times. Body points cannot
    /// be supplied by the caller or mutated by this geometry oracle.
    /// No implicit broadphase, overlap approval, or native solver admission.
    pub fn evaluate_oracle_pair(
        &self,
        bridge: &BranchSecondaryBridge<'_>,
        frame: RodBodyOracleFrame<'_>,
        pair: RodBodyContactPair,
        law: oracle::ContactLaw,
    ) -> Result<RodBodyOracleOutcome, CollisionOracleError> {
        use CollisionOracleError::*;
        let disposition = self.oracle_disposition(pair)?;
        let candidate = bridge.collision_candidate();
        let digest: [u8; 32] = Sha256::digest(bridge.collision_context().as_bytes()).into();
        if digest != self.inventory.driver_context_sha256
            || !candidate.accepted()
            || snapshot_sha(&candidate.candidate).ok() != Some(candidate.scope().source_sha256)
        {
            return Err(StaleBridge);
        }
        let pins = bridge.pinned();
        let dt = f64::from(frame.current_time_s) - f64::from(frame.previous_time_s);
        let rounding = 2.
            * f64::from(f32::EPSILON)
            * f64::from(
                frame
                    .current_time_s
                    .abs()
                    .max(frame.previous_time_s.abs())
                    .max(law.substep_dt_s as f32),
            );
        if !law.substep_dt_s.is_finite()
            || law.radius_m.to_bits() != self.contact_radius_m.to_bits()
            || !dt.is_finite()
            || dt <= 0.
            || (law.substep_dt_s - dt).abs() > rounding
            || frame.previous_time_s < 0.
            || frame.current_time_s > bridge.duration()
            || frame.current_rod_rows_m.len() != pins.len()
            || frame.previous_rod_rows_m.len() != pins.len()
            || !frame
                .current_rod_rows_m
                .iter()
                .chain(frame.previous_rod_rows_m)
                .flatten()
                .all(|v| v.is_finite())
        {
            return Err(InvalidFrame);
        }
        for (time, rows) in [
            (frame.current_time_s, frame.current_rod_rows_m),
            (frame.previous_time_s, frame.previous_rod_rows_m),
        ] {
            let targets = bridge.pin_targets(time).map_err(Driver)?;
            // Same exact native hard-pin acceptance envelope as runtime;
            // never turn a moving pin into a free contact response.
            for (i, &pin) in pins.iter().enumerate() {
                if pin {
                    let error = (0..3)
                        .map(|k| (f64::from(rows[i][k]) - f64::from(targets[i][k])).powi(2))
                        .sum::<f64>()
                        .sqrt();
                    if !error.is_finite() || error > 1e-5 {
                        return Err(InvalidFrame);
                    }
                }
            }
        }
        let driver = bridge.primary_driver();
        let current = driver.skin_matrices(frame.current_time_s);
        let previous = driver.skin_matrices(frame.previous_time_s);
        let body_point =
            |id: CollisionPointId| -> Result<oracle::KinematicPoint, CollisionOracleError> {
                let point = self
                    .inventory
                    .points
                    .get(&id)
                    .filter(|p| p.owner == SurfaceOwner::Body)
                    .ok_or(InvalidBodyPoint)?;
                let row = *point.expanded_rows.first().ok_or(InvalidBodyPoint)?;
                let vertex = driver.vertices.get(row as usize).ok_or(InvalidBodyPoint)?;
                // Same source point skin bits were certified across every
                // expanded row by immutable inventory admission. Only old body
                // influences are legal; no branch-dependent collider geometry.
                let sample = |matrices: &[[f32; 16]]| -> Result<[f64; 3], CollisionOracleError> {
                    let mut world = [0f32; 3];
                    for (&slot, &weight) in vertex.joints.iter().zip(&vertex.weights) {
                        if !weight.is_finite()
                            || weight < 0.
                            || (weight > 0. && usize::from(slot) >= candidate.prior_joint_count())
                        {
                            return Err(InvalidBodyPoint);
                        }
                        let matrix = matrices.get(usize::from(slot)).ok_or(InvalidBodyPoint)?;
                        let at = Mat4::from_array(*matrix).transform_point(vertex.position);
                        for j in 0..3 {
                            world[j] += weight * at[j];
                        }
                    }
                    if !world.iter().all(|v| v.is_finite()) {
                        return Err(InvalidBodyPoint);
                    }
                    Ok(world.map(f64::from))
                };
                Ok(oracle::KinematicPoint {
                    current_m: sample(&current)?,
                    previous_m: sample(&previous)?,
                })
            };
        let rod_point =
            |branch: usize, vertex: usize| -> Result<oracle::RodPoint, CollisionOracleError> {
                let chain = bridge.branches().get(branch).ok_or(InvalidFrame)?;
                if vertex >= chain.particle_rows.len() {
                    return Err(InvalidFrame);
                }
                let row = chain.particle_rows.start + vertex;
                let pin = if pins[row] {
                    if vertex == 0 {
                        oracle::RodPin::PinnedRoot
                    } else {
                        oracle::RodPin::PinnedOther
                    }
                } else {
                    oracle::RodPin::Free
                };
                Ok(oracle::RodPoint {
                    pose: oracle::KinematicPoint {
                        current_m: frame.current_rod_rows_m[row].map(f64::from),
                        previous_m: frame.previous_rod_rows_m[row].map(f64::from),
                    },
                    pin,
                })
            };
        match pair {
            RodBodyContactPair::VertexFace {
                branch,
                vertex,
                face,
            } => {
                let [a, b, c] = self.inventory.body_face(face).map_err(Review)?.points;
                Ok(RodBodyOracleOutcome::VertexFace(
                    oracle::vertex_triangle(
                        rod_point(branch, vertex)?,
                        [body_point(a)?, body_point(b)?, body_point(c)?],
                        law,
                        disposition,
                    )
                    .map_err(Contact)?,
                ))
            }
            RodBodyContactPair::EdgeEdge {
                branch,
                segment,
                edge,
            } => {
                let [a, b] = edge.0;
                Ok(RodBodyOracleOutcome::EdgeEdge(
                    oracle::edge_edge(
                        [rod_point(branch, segment)?, rod_point(branch, segment + 1)?],
                        [body_point(a)?, body_point(b)?],
                        law,
                        disposition,
                    )
                    .map_err(Contact)?,
                ))
            }
        }
    }
    pub fn contact_radius_m(&self) -> f64 {
        self.contact_radius_m
    }
    pub fn initial_overlaps(&self) -> impl Iterator<Item = &SurfaceOverlapPair> {
        self.initial_overlaps.iter()
    }
    pub fn disposition(
        &self,
        pair: RodBodyContactPair,
    ) -> Result<ContactDisposition, CollisionReviewError> {
        use CollisionReviewError::*;
        match pair {
            RodBodyContactPair::VertexFace {
                branch,
                vertex,
                face,
            } => {
                let rod = self.inventory.rods.get(branch).ok_or(InvalidPair)?;
                if vertex >= rod.particles {
                    return Err(InvalidPair);
                }
                self.inventory.body_face(face)?;
            }
            RodBodyContactPair::EdgeEdge {
                branch,
                segment,
                edge,
            } => {
                let rod = self.inventory.rods.get(branch).ok_or(InvalidPair)?;
                if segment >= rod.particles - 1 || !self.inventory.body_edges.contains(&edge) {
                    return Err(InvalidPair);
                }
            }
        }
        Ok(if self.excluded_root_pairs.contains(&pair) {
            ContactDisposition::ReviewedRootAttachment
        } else {
            ContactDisposition::Participates
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (
        Vec<CollisionSurfacePoint>,
        Vec<CollisionSurfaceFace>,
        Vec<RodOwner>,
    ) {
        let coords = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [0., 0., 0.1],
            [0.2, 0., 0.1],
            [0., 0.2, 0.1],
        ];
        let points = coords
            .into_iter()
            .enumerate()
            .map(|(i, p)| CollisionSurfacePoint {
                id: CollisionPointId(i as u32),
                expanded_rows: vec![i as u32],
                owner: if i < 4 {
                    SurfaceOwner::Body
                } else {
                    SurfaceOwner::Branch(0)
                },
                t0_world_m: p,
            })
            .collect();
        let faces = [[0, 1, 2], [1, 3, 2], [4, 5, 6]]
            .into_iter()
            .enumerate()
            .map(|(i, ids)| CollisionSurfaceFace {
                id: CollisionFaceId(i as u32),
                points: ids.map(CollisionPointId),
                owner: if i < 2 {
                    SurfaceOwner::Body
                } else {
                    SurfaceOwner::Branch(0)
                },
            })
            .collect();
        (
            points,
            faces,
            vec![RodOwner {
                root_node: NodeId::new(100),
                particles: 3,
                t0_root_m: [0.2, 0.2, 0.1],
            }],
        )
    }
    fn build(
        p: Vec<CollisionSurfacePoint>,
        f: Vec<CollisionSurfaceFace>,
        r: Vec<RodOwner>,
    ) -> Result<CollisionSurfaceInventory, CollisionReviewError> {
        CollisionSurfaceInventory::new(NodeId::new(9), PrimitiveId::new(7), b"frozen pose", p, f, r)
    }
    fn review(
        i: &CollisionSurfaceInventory,
    ) -> (CollisionSurfaceReview, InitialOverlapObservation) {
        let pair = SurfaceOverlapPair {
            branch_face: CollisionFaceId(2),
            body_face: CollisionFaceId(1),
        };
        let a = RootAttachmentReview {
            branch: 0,
            root_node: NodeId::new(100),
            anchor_face: CollisionFaceId(0),
            barycentric: [0.6, 0.2, 0.2],
            root_minus_anchor_m: [0., 0., 0.1],
            incident_root_faces: vec![CollisionFaceId(0)],
        };
        (
            CollisionSurfaceReview {
                expected_token: i.token(),
                contact_radius_m: 0.101,
                attachments: vec![a],
                acknowledged_initial_overlaps: vec![pair],
            },
            InitialOverlapObservation {
                expected_token: i.token(),
                exact_pairs: vec![pair],
            },
        )
    }
    #[test]
    fn exact_open_unsigned_surface_root_and_pairs() {
        // Open shells are legitimate unsigned collision surfaces, never a
        // signed/solid interior. No inferred root or global contact skip.
        let (p, f, r) = fixture();
        let i = build(p, f, r).unwrap();
        let (rv, obs) = review(&i);
        let a = i.admit_review(&rv, &obs).unwrap();
        assert_eq!(
            a.disposition(RodBodyContactPair::VertexFace {
                branch: 0,
                vertex: 0,
                face: CollisionFaceId(0)
            }),
            Ok(ContactDisposition::ReviewedRootAttachment)
        );
        assert_eq!(
            a.disposition(RodBodyContactPair::VertexFace {
                branch: 0,
                vertex: 1,
                face: CollisionFaceId(0)
            }),
            Ok(ContactDisposition::Participates)
        );
        assert_eq!(
            a.disposition(RodBodyContactPair::VertexFace {
                branch: 0,
                vertex: 0,
                face: CollisionFaceId(1)
            }),
            Ok(ContactDisposition::Participates)
        );
        assert_eq!(
            a.disposition(RodBodyContactPair::EdgeEdge {
                branch: 0,
                segment: 0,
                edge: CollisionEdgeId([CollisionPointId(0), CollisionPointId(1)])
            }),
            Ok(ContactDisposition::Participates)
        );
        assert_eq!(
            a.disposition(RodBodyContactPair::VertexFace {
                branch: 0,
                vertex: 0,
                face: CollisionFaceId(2)
            }),
            Err(CollisionReviewError::InvalidPair)
        );
        assert_eq!(a.initial_overlaps().count(), 1);
        assert_eq!(
            a.oracle_disposition(RodBodyContactPair::VertexFace {
                branch: 0,
                vertex: 0,
                face: CollisionFaceId(0)
            }),
            Ok(oracle::PairDisposition::ReviewedRootAttachment)
        );
        assert_eq!(
            a.oracle_disposition(RodBodyContactPair::VertexFace {
                branch: 0,
                vertex: 1,
                face: CollisionFaceId(0)
            }),
            Ok(oracle::PairDisposition::Participates)
        );
        assert_eq!(
            a.oracle_disposition(RodBodyContactPair::EdgeEdge {
                branch: 0,
                segment: 0,
                edge: CollisionEdgeId([CollisionPointId(0), CollisionPointId(1)])
            }),
            Ok(oracle::PairDisposition::Participates)
        );
    }
    #[test]
    fn missing_stale_duplicate_or_wrong_review_refused() {
        let (p, f, r) = fixture();
        let i = build(p, f, r).unwrap();
        let (rv, obs) = review(&i);
        let mut bad = rv.clone();
        bad.contact_radius_m = 0.01;
        assert!(matches!(
            i.admit_review(&bad, &obs),
            Err(CollisionReviewError::InvalidAttachment)
        ));
        let (mut p, f, r) = fixture();
        p[0].t0_world_m[0] = 0.01;
        let changed = build(p, f, r).unwrap();
        assert!(matches!(
            changed.admit_review(&rv, &obs),
            Err(CollisionReviewError::StaleScope)
        ));
        let mut bad = rv.clone();
        bad.attachments.clear();
        assert!(matches!(
            i.admit_review(&bad, &obs),
            Err(CollisionReviewError::MissingRootReview)
        ));
        let mut bad = rv.clone();
        bad.expected_token[0] ^= 1;
        assert!(matches!(
            i.admit_review(&bad, &obs),
            Err(CollisionReviewError::StaleScope)
        ));
        let mut bad = rv.clone();
        bad.attachments.push(bad.attachments[0].clone());
        assert!(matches!(
            i.admit_review(&bad, &obs),
            Err(CollisionReviewError::DuplicateRootReview)
        ));
        let mut bad = rv.clone();
        bad.attachments[0]
            .incident_root_faces
            .push(CollisionFaceId(1));
        assert!(matches!(
            i.admit_review(&bad, &obs),
            Err(CollisionReviewError::InvalidAttachment)
        ));
        let mut bad = rv.clone();
        bad.acknowledged_initial_overlaps.clear();
        assert!(matches!(
            i.admit_review(&bad, &obs),
            Err(CollisionReviewError::UnreviewedInitialOverlap)
        ));
        let mut bad = obs.clone();
        bad.exact_pairs.push(bad.exact_pairs[0]);
        assert!(matches!(
            i.admit_review(&rv, &bad),
            Err(CollisionReviewError::DuplicateOverlap)
        ));
    }
    #[test]
    fn nonfinite_duplicate_mixed_or_missing_topology_refused() {
        let (mut p, f, r) = fixture();
        p[0].t0_world_m[0] = f32::NAN;
        assert!(matches!(
            build(p, f, r),
            Err(CollisionReviewError::InvalidPoint)
        ));
        let (p, mut f, r) = fixture();
        let mut copy = f[0].clone();
        copy.id = CollisionFaceId(20);
        f.push(copy);
        assert!(matches!(
            build(p, f, r),
            Err(CollisionReviewError::DuplicateTopology)
        ));
        let (p, mut f, r) = fixture();
        f[0].points[0] = CollisionPointId(4);
        assert!(matches!(
            build(p, f, r),
            Err(CollisionReviewError::MixedFace)
        ));
        let (p, mut f, r) = fixture();
        f[0].points[0] = CollisionPointId(90);
        assert!(matches!(
            build(p, f, r),
            Err(CollisionReviewError::InvalidFace)
        ));
    }
}
