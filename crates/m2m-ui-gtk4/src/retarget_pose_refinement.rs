//! Private one-frame native surface refinement review and proposal. Canonical
//! normalized-linear source skin is authoritative; actual native Float32
//! palette points are independently checked at every observed/trial frame.
//! No application mutation, weight edits, rig/clip commits, export, automatic
//! policy or inference of contact/anatomical limits. Returned candidate rows
//! are for a subsequent explicitly reviewed preview only.
pub mod secondary_cloth;
use crate::{
    import_scene::SourceScene,
    retarget::{NativeRetarget, RetargetBake},
    retarget_seam_metrics::{palette, palette_holder, points, schedule},
    retarget_seam_review::{seam_scopes, SeamScope},
};
use m2m_document::{AnimationProperty, EvaluatedValue, Interpolation};
use m2m_retarget_map::{
    adaptive_strain::AffineRotationBasis,
    motion_envelope::{observe, MotionLimits, RotationKey},
    pose_refinement::{
        refine, AxisSelection, EdgeObservation, EvaluatorRefusal, JointAffectedOffsets,
        JointIncrement, JointScalarGradient, MetricPolicy, MetricRole, Range, RefinementError,
        RefinementPolicy, RefinementReport, ScalarObservation, SelectedJoint, TrialEdge,
        TrialMeasurements, TrialScalar,
    },
    retarget_quat::quat_mul,
};
use m2m_scene::{
    compare_seam_frame, plan_surface_metrics, Affine64, BindEvidence, BindingId, NodeId, Primitive,
    PrimitiveId, PrimitiveInfluences, RepresentableTrs, SeamFrameComparison, SeamMetricPlan,
    ValidatedScene,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SOURCE_POINTS: usize = 200_000;
const MAX_NODES: usize = 4096;
const MAX_SELECTED_EDGES: usize = 512;
const MAX_SELECTED_JOINTS: usize = 64;
const MAX_TAKES: usize = 32;
const MAX_TOTAL_FRAMES: usize = 4096;
const MAX_DEFORMATIONS: usize = 2_000_000;
const MAX_REQUIRED_POINTS: usize = 32_000;
const TOPOLOGY_TOL: f64 = 1e-6;
// Native palette uses Float32 while canonical LBS uses f64 and actual source
// weights. Require covered node transforms and point positions to agree to
// 10 micrometres absolute + 2 ppm relative at this independent boundary.
const NATIVE_ABS_TOL: f64 = 1e-5;
const NATIVE_REL_TOL: f64 = 2e-6;
// Same Float32 serialization tolerances as native explicit motion limits.
const ANGLE_EPS_RAD: f64 = 1e-6;
const SPEED_EPS_RAD_S: f64 = 1e-4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoseProposalError {
    UnsupportedSource,
    StaleScope,
    OverBudget,
    InvalidSelection,
    InvalidPose,
    Geometry,
    SurfaceWorsened,
    NativeParity,
    MotionLimits,
    LockedGeometry,
    Contact(m2m_retarget_map::part_surface_contact::ContactError),
    Refinement(RefinementError),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoseFrameScope {
    pub source: SeamScope,
    pub target_fingerprint: String,
    pub mapping_sha256: String,
    /// Hash of the exact public prepared clip arrays and actual sampled rows,
    /// including current owner motion policy and requested time bits.
    pub frame_sha256: String,
    pub time_bits: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewedEdgeRange {
    /// Original source position IDs, ordered low→high, never render corners.
    pub edge: [usize; 2],
    pub reference_world_length: f64,
    pub authored_log_range: Range,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceFrameReview {
    pub scope: PoseFrameScope,
    pub authored_take_indices: Vec<usize>,
    pub edges: Vec<ReviewedEdgeRange>,
    pub authored_sample_count: usize,
    pub max_native_point_error_m: f64,
}
#[derive(Clone, Debug)]
pub struct JointChoice {
    pub bone_id: String,
    pub axes: [Option<AxisSelection>; 3],
    pub max_increment_rad: f64,
}
#[derive(Clone, Copy, Debug)]
pub struct EdgeChoice {
    pub edge: [usize; 2],
    pub role: MetricRole,
    pub weight: f64,
    /// Optional independently reviewed hard log-ratio interval. The soft
    /// target is the selected original takes' observed range from review.
    pub hard_range: Option<Range>,
}
/// Explicit same-rest, unique opposite-winding boundary endpoint pair.
/// Never arbitrary nearest vertices or automatic weld. Units are metres;
/// the weight is inverse-square metres relative to dimensionless log strain.
#[derive(Clone, Copy, Debug)]
pub struct PairedGapChoice {
    pub endpoints: [usize; 2],
    pub target_max_gap_m: f64,
    pub weight: f64,
}

#[derive(Clone, Debug)]
pub struct PrivateFrameCandidate {
    pub rows: Vec<EvaluatedValue>,
    pub canonical_comparison: SeamFrameComparison,
    pub native_comparison: SeamFrameComparison,
    pub max_native_point_error_m: f64,
}
#[derive(Clone, Debug)]
pub struct SurfacePoseProposal {
    pub scope: PoseFrameScope,
    pub report: RefinementReport,
    /// Only accepted if the actual quantized candidate independently passes
    /// both canonical and native-palette seam/edge/explicit motion guards.
    pub candidate: Option<PrivateFrameCandidate>,
    pub final_refusal: Option<PoseProposalError>,
    pub evaluated_frames: usize,
    /// Host geometry, parity or explicit-motion guard refusals, if any.
    pub trial_refusals: Vec<PoseProposalError>,
}

/// Source-only explicit contact patch review. IDs are actual source triangle
/// ordinals and raw position rows, not draw indices or guessed bone labels.
#[derive(Clone, Debug, PartialEq)]
pub struct BodyContactRequest {
    pub part_faces: Vec<usize>,
    pub body_faces: Vec<usize>,
    pub part_probes: Vec<usize>,
    /// Caller explicitly reviews the oriented body patch in source rest.
    /// This does not claim that the selected open patch encloses a volume.
    pub reversed_outward: bool,
    pub max_distance_m: f64,
    pub locked_bone_ids: Vec<String>,
    /// Source positions of independently reviewed approved gait/contact region.
    pub locked_positions: Vec<usize>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ContactFrameReview {
    pub scope: PoseFrameScope,
    pub request: BodyContactRequest,
    /// Open-patch rest clearance can be out of domain (e.g. flipper
    /// extended in bind pose). Preserve that typed fact, never interpret
    /// it as zero distance or safe contact. Current/trial remain strict.
    pub rest: Vec<
        Result<
            m2m_retarget_map::part_surface_contact::ContactWitness,
            m2m_retarget_map::part_surface_contact::ContactError,
        >,
    >,
    pub canonical: Vec<m2m_retarget_map::part_surface_contact::ContactWitness>,
    pub native: Vec<m2m_retarget_map::part_surface_contact::ContactWitness>,
}
#[derive(Clone, Copy, Debug)]
pub struct ContactProbeChoice {
    pub point: usize,
    /// Explicit acceptable local signed clearance, in metres. A nonnegative
    /// minimum repels penetration, a finite upper bound preserves contact.
    pub clearance: Range,
    pub weight: f64,
    pub role: MetricRole,
}
const MAX_CONTACT_PROBES: usize = 128;
const MAX_CONTACT_FACES: usize = 4096;
const MAX_CONTACT_DISTANCE_EVALUATIONS: usize = 2_000_000;
const CONTACT_EPS_M: f64 = 1e-5;

fn exact_face_points(g: &Geometry<'_>, face: usize) -> Result<[usize; 3], PoseProposalError> {
    let tri = g
        .primitive
        .triangles
        .get(face)
        .ok_or(PoseProposalError::InvalidSelection)?;
    let mut points = [0; 3];
    for (out, &corner) in points.iter_mut().zip(tri) {
        *out = *g
            .primitive
            .corner_to_position
            .get(corner as usize)
            .ok_or(PoseProposalError::Geometry)? as usize;
        if *out >= g.raw_points.len() {
            return Err(PoseProposalError::Geometry);
        }
    }
    if points[0] == points[1] || points[1] == points[2] || points[2] == points[0] {
        return Err(PoseProposalError::InvalidSelection);
    }
    Ok(points)
}
struct ContactPlan {
    body: Vec<(usize, [usize; 3])>,
    locked_slots: Vec<usize>,
}
fn contact_plan(
    g: &Geometry<'_>,
    r: &BodyContactRequest,
) -> Result<ContactPlan, PoseProposalError> {
    if r.part_faces.is_empty()
        || r.body_faces.is_empty()
        || r.part_probes.is_empty()
        || r.part_faces.len() > MAX_CONTACT_FACES
        || r.body_faces.len() > MAX_CONTACT_FACES
        || r.part_probes.len() > MAX_CONTACT_PROBES
        || r.locked_bone_ids.is_empty()
        || r.locked_positions.is_empty()
        || r.locked_positions.len() > MAX_REQUIRED_POINTS
        || !r.max_distance_m.is_finite()
        || r.max_distance_m <= 0.
        || r.part_faces.iter().copied().collect::<BTreeSet<_>>().len() != r.part_faces.len()
        || r.body_faces.iter().copied().collect::<BTreeSet<_>>().len() != r.body_faces.len()
        || r.part_probes.iter().copied().collect::<BTreeSet<_>>().len() != r.part_probes.len()
        || r.locked_positions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != r.locked_positions.len()
        || r.locked_bone_ids.iter().collect::<BTreeSet<_>>().len() != r.locked_bone_ids.len()
        || r.part_faces.iter().any(|f| r.body_faces.contains(f))
        || r.locked_positions.iter().any(|&v| v >= g.raw_points.len())
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    let part = r
        .part_faces
        .iter()
        .map(|&f| exact_face_points(g, f))
        .collect::<Result<Vec<_>, _>>()?;
    let part_points = part.iter().flatten().copied().collect::<BTreeSet<_>>();
    let body = r
        .body_faces
        .iter()
        .map(|&f| Ok((f, exact_face_points(g, f)?)))
        .collect::<Result<Vec<_>, PoseProposalError>>()?;
    let body_points = body
        .iter()
        .flat_map(|(_, p)| p.iter().copied())
        .collect::<BTreeSet<_>>();
    // Reject shared source rows and coincident seam twins for selected probes:
    // this is a part/body contact request, not an ordinary adjacent skin edge.
    if r.part_probes.iter().any(|v| {
        !part_points.contains(v)
            || body_points.contains(v)
            || body_points
                .iter()
                .any(|&b| norm(sub(g.raw_points[*v], g.raw_points[b])) <= TOPOLOGY_TOL)
    }) || !part_points.is_disjoint(&body_points)
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    let locked_slots = r
        .locked_bone_ids
        .iter()
        .map(|id| {
            g.owner
                .trusted
                .bones
                .iter()
                .position(|b| &b.id == id)
                .ok_or(PoseProposalError::InvalidSelection)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ContactPlan { body, locked_slots })
}
fn contact_measure_pool(
    plan: &ContactPlan,
    r: &BodyContactRequest,
    points: &BTreeMap<usize, [f64; 3]>,
) -> Result<
    Vec<
        Result<
            m2m_retarget_map::part_surface_contact::ContactWitness,
            m2m_retarget_map::part_surface_contact::ContactError,
        >,
    >,
    PoseProposalError,
> {
    use m2m_retarget_map::part_surface_contact::{signed_contact, Triangle};
    let pts = |i| points.get(&i).copied().ok_or(PoseProposalError::Geometry);
    let tris = plan
        .body
        .iter()
        .map(|&(id, [a, b, c])| {
            Ok(Triangle {
                id,
                point_ids: [a, b, c],
                points: [pts(a)?, pts(b)?, pts(c)?],
            })
        })
        .collect::<Result<Vec<_>, PoseProposalError>>()?;
    r.part_probes
        .iter()
        .map(|&p| {
            Ok(signed_contact(
                pts(p)?,
                &tris,
                r.reversed_outward,
                r.max_distance_m,
            ))
        })
        .collect()
}
fn contact_measure(
    plan: &ContactPlan,
    r: &BodyContactRequest,
    points: &BTreeMap<usize, [f64; 3]>,
) -> Result<Vec<m2m_retarget_map::part_surface_contact::ContactWitness>, PoseProposalError> {
    contact_measure_pool(plan, r, points)?
        .into_iter()
        .map(|v| v.map_err(PoseProposalError::Contact))
        .collect()
}
fn full_geometry_plan(g: &Geometry<'_>) -> Result<SeamMetricPlan, PoseProposalError> {
    if g.primitive.positions.len() > MAX_REQUIRED_POINTS {
        return Err(PoseProposalError::OverBudget);
    }
    let all = (0..g.primitive.positions.len())
        .map(|i| u32::try_from(i).map_err(|_| PoseProposalError::OverBudget))
        .collect::<Result<Vec<_>, _>>()?;
    let mut plan = plan_surface_metrics(g.primitive, &g.world_rest, &all, TOPOLOGY_TOL)
        .map_err(|_| PoseProposalError::Geometry)?;
    // Include all actual source rows, even unused positions, so an explicit
    // held-out point cannot silently vanish from the qualification.
    plan.required_points = (0..g.primitive.positions.len()).collect();
    Ok(plan)
}
/// Read-only, per-probe diagnostic inventory against one exact source/pose
/// snapshot. Unlike proposal review, out-of-domain or ambiguous individual
/// witnesses remain typed results, so an operator can explicitly choose
/// a smaller actual contact region without repeatedly reopening geometry.
/// No probe is accepted or mapped automatically.
#[derive(Clone, Debug)]
pub struct ContactProbeDiagnostic {
    pub point: usize,
    pub rest: Result<
        m2m_retarget_map::part_surface_contact::ContactWitness,
        m2m_retarget_map::part_surface_contact::ContactError,
    >,
    pub canonical: Result<
        m2m_retarget_map::part_surface_contact::ContactWitness,
        m2m_retarget_map::part_surface_contact::ContactError,
    >,
    pub native: Result<
        m2m_retarget_map::part_surface_contact::ContactWitness,
        m2m_retarget_map::part_surface_contact::ContactError,
    >,
}
#[derive(Clone, Debug)]
pub struct ContactPoolReview {
    pub scope: PoseFrameScope,
    pub request: BodyContactRequest,
    pub probes: Vec<ContactProbeDiagnostic>,
}
pub fn review_contact_probe_pool(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    source: &SeamScope,
    time: f64,
    request: &BodyContactRequest,
) -> Result<ContactPoolReview, PoseProposalError> {
    let rows = bake
        .sample(time)
        .map_err(|_| PoseProposalError::InvalidPose)?;
    let scope = scope_identity(owner, bake, source, time, &rows)?;
    let g = Geometry::open(owner, source)?;
    let contact = contact_plan(&g, request)?;
    if request
        .part_probes
        .len()
        .checked_mul(request.body_faces.len())
        .and_then(|n| n.checked_mul(3))
        .is_none_or(|n| n > MAX_CONTACT_DISTANCE_EVALUATIONS)
    {
        return Err(PoseProposalError::OverBudget);
    }
    let full = full_geometry_plan(&g)?;
    let mut holder = palette_holder(&owner.target);
    let rest = g.evaluate(&mut holder, &full, &[])?;
    let frame = g.evaluate(&mut holder, &full, &rows)?;
    let rest = contact_measure_pool(&contact, request, &rest.canonical)?;
    let canonical = contact_measure_pool(&contact, request, &frame.canonical)?;
    let native = contact_measure_pool(&contact, request, &frame.native)?;
    let probes = request
        .part_probes
        .iter()
        .copied()
        .zip(rest)
        .zip(canonical)
        .zip(native)
        .map(
            |(((point, rest), canonical), native)| ContactProbeDiagnostic {
                point,
                rest,
                canonical,
                native,
            },
        )
        .collect();
    Ok(ContactPoolReview {
        scope,
        request: request.clone(),
        probes,
    })
}

pub fn review_contact_frame(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    source: &SeamScope,
    time: f64,
    request: &BodyContactRequest,
) -> Result<ContactFrameReview, PoseProposalError> {
    let rows = bake
        .sample(time)
        .map_err(|_| PoseProposalError::InvalidPose)?;
    let scope = scope_identity(owner, bake, source, time, &rows)?;
    let g = Geometry::open(owner, source)?;
    let contact = contact_plan(&g, request)?;
    if request
        .part_probes
        .len()
        .checked_mul(request.body_faces.len())
        .and_then(|n| n.checked_mul(3))
        .is_none_or(|n| n > MAX_CONTACT_DISTANCE_EVALUATIONS)
    {
        return Err(PoseProposalError::OverBudget);
    }
    let full = full_geometry_plan(&g)?;
    let mut holder = palette_holder(&owner.target);
    let rest = g.evaluate(&mut holder, &full, &[])?;
    let frame = g.evaluate(&mut holder, &full, &rows)?;
    let rest_witnesses = contact_measure_pool(&contact, request, &rest.canonical)?;
    use m2m_retarget_map::part_surface_contact::ContactError;
    // Refuse malformed rest geometry or policy. Only unavailable signed
    // local clearance is retained as diagnostic, because an explicit source
    // orientation review does not promise that bind pose is in contact.
    if let Some(reason) = rest_witnesses.iter().find_map(|r| match r {
        Err(e)
            if !matches!(
                e,
                ContactError::OutsideReviewedPatch | ContactError::AmbiguousClosestSurface
            ) =>
        {
            Some(*e)
        }
        _ => None,
    }) {
        return Err(PoseProposalError::Contact(reason));
    }
    Ok(ContactFrameReview {
        scope,
        request: request.clone(),
        rest: rest_witnesses,
        canonical: contact_measure(&contact, request, &frame.canonical)?,
        native: contact_measure(&contact, request, &frame.native)?,
    })
}
fn locked_geometry_guard(
    g: &Geometry<'_>,
    plan: &ContactPlan,
    r: &BodyContactRequest,
    before: &Frame,
    after: &Frame,
) -> Result<(), PoseProposalError> {
    locked_geometry_guard_slots(g, &plan.locked_slots, &r.locked_positions, before, after)
}
fn locked_geometry_guard_slots(
    g: &Geometry<'_>,
    slots: &[usize],
    positions: &[usize],
    before: &Frame,
    after: &Frame,
) -> Result<(), PoseProposalError> {
    for &slot in slots {
        let node = *g.joint_nodes.get(slot).ok_or(PoseProposalError::Geometry)?;
        // Actual world transform, not just unchanged local-key receipt.
        if before.world[node]
            .0
            .iter()
            .zip(after.world[node].0)
            .any(|(a, b)| a.to_bits() != b.to_bits())
        {
            return Err(PoseProposalError::LockedGeometry);
        }
    }
    for &p in positions {
        for (a, b) in [
            (&before.canonical, &after.canonical),
            (&before.native, &after.native),
        ] {
            let a = a.get(&p).ok_or(PoseProposalError::Geometry)?;
            let b = b.get(&p).ok_or(PoseProposalError::Geometry)?;
            if a.iter().zip(b).any(|(a, b)| a.to_bits() != b.to_bits()) {
                return Err(PoseProposalError::LockedGeometry);
            }
        }
    }
    Ok(())
}
fn contact_values_guard(
    before: &[m2m_retarget_map::part_surface_contact::ContactWitness],
    after: &[m2m_retarget_map::part_surface_contact::ContactWitness],
    choices: &[ContactProbeChoice],
) -> Result<(f64, f64), PoseProposalError> {
    if before.len() != choices.len() || after.len() != choices.len() {
        return Err(PoseProposalError::InvalidSelection);
    }
    let mut objective = (0., 0.);
    for ((a, b), c) in before.iter().zip(after).zip(choices) {
        let distance = |x: f64| (x - x.clamp(c.clearance.min, c.clearance.max)).abs();
        let x = distance(a.clearance_m);
        let y = distance(b.clearance_m);
        let tolerance = match c.role {
            MetricRole::Fit => CONTACT_EPS_M,
            MetricRole::HeldOut {
                max_residual_increase,
            } => max_residual_increase.min(CONTACT_EPS_M),
        };
        // No worse individual penetration or reviewed range violation, even
        // if another probe improves. Held-out rows contribute no fit objective.
        if y > x + tolerance || (-b.clearance_m).max(0.) > (-a.clearance_m).max(0.) + CONTACT_EPS_M
        {
            return Err(PoseProposalError::SurfaceWorsened);
        }
        if matches!(c.role, MetricRole::Fit) {
            objective.0 += c.weight * x * x;
            objective.1 += c.weight * y * y;
        }
    }
    if !objective.0.is_finite() || !objective.1.is_finite() {
        return Err(PoseProposalError::Geometry);
    }
    Ok(objective)
}

/// Explicit quasi-rigid accessory shell selection; its separate compliant
/// strap face region is not made rigid or reassigned to an arm.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellRequest {
    pub shell_faces: Vec<usize>,
    pub compliant_faces: Vec<usize>,
    /// Source-position pairs distributed across the shell, not necessarily
    /// adjacent mesh edges. Caller chooses fit and independent heldout pairs.
    pub pairs: Vec<[usize; 2]>,
    pub locked_bone_ids: Vec<String>,
    pub locked_positions: Vec<usize>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ShellPairReview {
    pub pair: [usize; 2],
    pub rest_length_m: f64,
    pub canonical_log_strain: f64,
    pub native_log_strain: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ShellFrameReview {
    pub scope: PoseFrameScope,
    pub request: ShellRequest,
    pub pairs: Vec<ShellPairReview>,
}
#[derive(Clone, Copy, Debug)]
pub struct ShellPairChoice {
    pub pair: [usize; 2],
    /// Explicit nonnegative fraction, e.g. .02 means ±2% of trusted-rest
    /// distance. Evidence alone never infers a rigid material.
    pub relative_tolerance: f64,
    pub role: MetricRole,
    pub weight: f64,
}
fn shell_slots(g: &Geometry<'_>, r: &ShellRequest) -> Result<Vec<usize>, PoseProposalError> {
    if r.shell_faces.is_empty()
        || r.compliant_faces.is_empty()
        || r.shell_faces.len() > MAX_CONTACT_FACES
        || r.compliant_faces.len() > MAX_CONTACT_FACES
        || r.pairs.is_empty()
        || r.pairs.len() > MAX_SELECTED_EDGES
        || r.locked_bone_ids.is_empty()
        || r.locked_positions.is_empty()
        || r.locked_positions.len() > MAX_REQUIRED_POINTS
        || r.shell_faces.iter().copied().collect::<BTreeSet<_>>().len() != r.shell_faces.len()
        || r.compliant_faces
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != r.compliant_faces.len()
        || r.pairs.iter().collect::<BTreeSet<_>>().len() != r.pairs.len()
        || r.locked_bone_ids.iter().collect::<BTreeSet<_>>().len() != r.locked_bone_ids.len()
        || r.locked_positions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != r.locked_positions.len()
        || r.shell_faces.iter().any(|f| r.compliant_faces.contains(f))
        || r.locked_positions.iter().any(|&v| v >= g.raw_points.len())
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    let positions = |faces: &[usize]| -> Result<BTreeSet<usize>, PoseProposalError> {
        Ok(faces
            .iter()
            .map(|&f| exact_face_points(g, f))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    };
    let shell = positions(&r.shell_faces)?;
    let strap = positions(&r.compliant_faces)?;
    // Shared attachment boundary points are permitted on the mesh, but
    // pair constraints must connect shell-interior points, not make strap
    // boundary or compliant strap length rigid by accident.
    if r.pairs
        .iter()
        .any(|p| p[0] >= p[1] || p.iter().any(|x| !shell.contains(x) || strap.contains(x)))
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    r.locked_bone_ids
        .iter()
        .map(|id| {
            g.owner
                .trusted
                .bones
                .iter()
                .position(|b| &b.id == id)
                .ok_or(PoseProposalError::InvalidSelection)
        })
        .collect()
}
pub fn review_shell_frame(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    source: &SeamScope,
    time: f64,
    request: &ShellRequest,
) -> Result<ShellFrameReview, PoseProposalError> {
    let rows = bake
        .sample(time)
        .map_err(|_| PoseProposalError::InvalidPose)?;
    let scope = scope_identity(owner, bake, source, time, &rows)?;
    let g = Geometry::open(owner, source)?;
    shell_slots(&g, request)?;
    let plan = full_geometry_plan(&g)?;
    let mut holder = palette_holder(&owner.target);
    let frame = g.evaluate(&mut holder, &plan, &rows)?;
    let pairs = request
        .pairs
        .iter()
        .map(|&pair| {
            let rest_length_m = norm(sub(g.world_rest[pair[0]], g.world_rest[pair[1]]));
            Ok(ShellPairReview {
                pair,
                rest_length_m,
                canonical_log_strain: edge_log(&frame.canonical, pair, rest_length_m)?,
                native_log_strain: edge_log(&frame.native, pair, rest_length_m)?,
            })
        })
        .collect::<Result<Vec<_>, PoseProposalError>>()?;
    Ok(ShellFrameReview {
        scope,
        request: request.clone(),
        pairs,
    })
}
fn shell_range(choice: &ShellPairChoice) -> Range {
    Range {
        min: (-choice.relative_tolerance).ln_1p(),
        max: choice.relative_tolerance.ln_1p(),
    }
}
fn shell_guard(
    review: &ShellFrameReview,
    choices: &[ShellPairChoice],
    after: &BTreeMap<usize, [f64; 3]>,
    native: bool,
) -> Result<(f64, f64), PoseProposalError> {
    let mut objective = (0., 0.);
    for (p, c) in review.pairs.iter().zip(choices) {
        let range = shell_range(c);
        let residual = |v: f64| (v - v.clamp(range.min, range.max)).abs();
        let a = residual(if native {
            p.native_log_strain
        } else {
            p.canonical_log_strain
        });
        let b = residual(edge_log(after, p.pair, p.rest_length_m)?);
        let tolerance = match c.role {
            MetricRole::Fit => 1e-8,
            MetricRole::HeldOut {
                max_residual_increase,
            } => max_residual_increase.min(1e-8),
        };
        if b > a + tolerance {
            return Err(PoseProposalError::SurfaceWorsened);
        }
        if matches!(c.role, MetricRole::Fit) {
            objective.0 += c.weight * a * a;
            objective.1 += c.weight * b * b;
        }
    }
    if !objective.0.is_finite() || !objective.1.is_finite() {
        return Err(PoseProposalError::Geometry);
    }
    Ok(objective)
}

fn norm(v: [f64; 3]) -> f64 {
    v.iter().fold(0., |r, q| r.hypot(*q))
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn unit(q: [f64; 4]) -> Result<[f64; 4], PoseProposalError> {
    let len = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    if !len.is_finite() || len <= 0. || (len - 1.).abs() > 1e-4 {
        return Err(PoseProposalError::InvalidPose);
    }
    Ok(q.map(|x| x / len))
}
fn affine32(value: [f32; 16]) -> Affine64 {
    Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(value[i])))
}
fn near_affine(a: Affine64, b: Affine64) -> bool {
    a.finite()
        && b.finite()
        && a.0
            .iter()
            .zip(b.0)
            .all(|(&x, y)| (x - y).abs() <= NATIVE_ABS_TOL + NATIVE_REL_TOL * x.abs().max(y.abs()))
}

fn scope_identity(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    source: &SeamScope,
    time: f64,
    rows: &[EvaluatedValue],
) -> Result<PoseFrameScope, PoseProposalError> {
    if bake.clip.rig != owner.trusted.rig
        || !time.is_finite()
        || time < 0.
        || time > bake.clip.duration_seconds
    {
        return Err(PoseProposalError::StaleScope);
    }
    let mut mapped_targets = BTreeSet::new();
    if owner.mapping.report.pairs.iter().any(|p| {
        p.target as usize >= owner.trusted.bones.len()
            || p.source as usize >= owner.source_bones.len()
            || !mapped_targets.insert(p.target)
    }) {
        return Err(PoseProposalError::StaleScope);
    }
    let mapping_sha256 = crate::display_adjustment::sha(
        &owner
            .mapping_profile()
            .map_err(|_| PoseProposalError::StaleScope)?,
    );
    let mut sha = Sha256::new();
    {
        let mut write_string = |s: &str| {
            sha.update((s.len() as u64).to_le_bytes());
            sha.update(s.as_bytes());
        };
        write_string("mesh2motion-private-pose-frame-v1");
        write_string(&source.source_sha256);
        write_string(&owner.trusted.rig.fingerprint);
        write_string(&mapping_sha256);
        write_string(&bake.clip.rig.identifier);
        write_string(&bake.clip.name);
    }
    sha.update(time.to_bits().to_le_bytes());
    sha.update(bake.clip.duration_seconds.to_bits().to_le_bytes());
    let mut values = 0usize;
    let mut seen = BTreeSet::new();
    if bake.clip.tracks.len() > owner.trusted.bones.len().saturating_mul(3) {
        return Err(PoseProposalError::OverBudget);
    }
    sha.update((bake.clip.tracks.len() as u64).to_le_bytes());
    for t in &bake.clip.tracks {
        let tag = match t.property {
            AnimationProperty::Position => 0,
            AnimationProperty::Quaternion => 1,
            AnimationProperty::Scale => 2,
        };
        let stride = if tag == 1 { 4 } else { 3 };
        if !owner.trusted.bones.iter().any(|b| b.id == t.bone_id)
            || !seen.insert((&t.bone_id, tag))
            || t.times.is_empty()
            || t.times.len().checked_mul(stride) != Some(t.values.len())
            || t.times.iter().any(|v| !v.is_finite() || *v < 0.)
            || t.times.windows(2).any(|p| p[0] >= p[1])
            || t.values.iter().any(|v| !v.is_finite())
        {
            return Err(PoseProposalError::StaleScope);
        }
        values = values
            .checked_add(t.values.len())
            .filter(|&v| v <= m2m_remix::MAX_SAMPLE_VALUES)
            .ok_or(PoseProposalError::OverBudget)?;
        sha.update((t.bone_id.len() as u64).to_le_bytes());
        sha.update(t.bone_id.as_bytes());
        sha.update([
            match t.property {
                AnimationProperty::Position => 0,
                AnimationProperty::Quaternion => 1,
                AnimationProperty::Scale => 2,
            },
            match t.mode {
                Interpolation::Linear => 0,
                Interpolation::Slerp => 1,
                Interpolation::Step => 2,
            },
        ]);
        sha.update((t.times.len() as u64).to_le_bytes());
        for v in &t.times {
            sha.update(v.to_bits().to_le_bytes());
        }
        sha.update((t.values.len() as u64).to_le_bytes());
        for v in &t.values {
            sha.update(v.to_bits().to_le_bytes());
        }
    }
    sha.update((rows.len() as u64).to_le_bytes());
    for r in rows {
        sha.update((r.bone_id.len() as u64).to_le_bytes());
        sha.update(r.bone_id.as_bytes());
        sha.update(r.index.to_le_bytes());
        sha.update([match r.property {
            AnimationProperty::Position => 0,
            AnimationProperty::Quaternion => 1,
            AnimationProperty::Scale => 2,
        }]);
        sha.update((r.values.len() as u64).to_le_bytes());
        for v in &r.values {
            sha.update(v.to_bits().to_le_bytes());
        }
    }
    let motion = owner
        .motion_limits()
        .map_err(|_| PoseProposalError::StaleScope)?;
    let policy_ids = motion
        .iter()
        .map(|m| m.bone_id.as_str())
        .collect::<BTreeSet<_>>();
    let baked_ids = bake
        .motion_reports()
        .iter()
        .map(|m| m.bone_id.as_str())
        .collect::<BTreeSet<_>>();
    if policy_ids != baked_ids {
        return Err(PoseProposalError::StaleScope);
    }
    sha.update((motion.len() as u64).to_le_bytes());
    for r in motion {
        sha.update((r.bone_id.len() as u64).to_le_bytes());
        sha.update(r.bone_id.as_bytes());
        for cap in [
            r.limits.max_excursion_rad,
            r.limits.max_speed_rad_per_second,
        ] {
            sha.update([u8::from(cap.is_some())]);
            if let Some(v) = cap {
                sha.update(v.to_bits().to_le_bytes());
            }
        }
    }
    // Bind explicitly selected adaptive chains and registration too; an
    // unchanged mapping alone must not authenticate an obsolete frame review.
    let adaptive = owner
        .adaptive_chains()
        .map_err(|_| PoseProposalError::StaleScope)?;
    sha.update([u8::from(adaptive.is_some())]);
    if let Some((selections, scope, frame)) = adaptive {
        sha.update(format!("{scope:?}").as_bytes());
        sha.update((selections.len() as u64).to_le_bytes());
        for selection in selections {
            sha.update(format!("{:?}", selection.role).as_bytes());
            for ids in [&selection.source_ids, &selection.target_ids] {
                sha.update((ids.len() as u64).to_le_bytes());
                for id in ids {
                    sha.update((id.len() as u64).to_le_bytes());
                    sha.update(id.as_bytes());
                }
            }
        }
        for axis in [
            frame.source.side,
            frame.source.up,
            frame.source.forward,
            frame.target.side,
            frame.target.up,
            frame.target.forward,
        ] {
            for v in axis {
                sha.update(v.to_bits().to_le_bytes());
            }
        }
        sha.update(format!("{:?}", frame.expected_parity).as_bytes());
        sha.update([u8::from(frame.independently_confirmed)]);
    }
    if owner
        .adaptive_driven_joints()
        .map_err(|_| PoseProposalError::StaleScope)?
        != bake.adaptive_driven_joints()
    {
        return Err(PoseProposalError::StaleScope);
    }
    sha.update((bake.adaptive_driven_joints().len() as u64).to_le_bytes());
    for d in bake.adaptive_driven_joints() {
        sha.update(format!("{:?}", d.role).as_bytes());
        for id in [&d.target_id, &d.source_first_id, &d.source_last_id] {
            sha.update((id.len() as u64).to_le_bytes());
            sha.update(id.as_bytes());
        }
        sha.update(d.arc_fraction.to_bits().to_le_bytes());
    }
    let frame_sha256 = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(PoseFrameScope {
        source: source.clone(),
        target_fingerprint: owner.trusted.rig.fingerprint.clone(),
        mapping_sha256,
        frame_sha256,
        time_bits: time.to_bits(),
    })
}

struct Geometry<'a> {
    owner: &'a NativeRetarget,
    scene: &'a ValidatedScene,
    primitive: &'a Primitive,
    weights: &'a PrimitiveInfluences,
    binding: BindingId,
    primitive_id: PrimitiveId,
    inverse_bind: Vec<Affine64>,
    joint_nodes: Vec<usize>,
    raw_points: Vec<[f64; 3]>,
    world_rest: Vec<[f64; 3]>,
}
impl<'a> Geometry<'a> {
    fn open(owner: &'a NativeRetarget, source: &SeamScope) -> Result<Self, PoseProposalError> {
        let SourceScene::Glb(scene) = &owner.model.source else {
            return Err(PoseProposalError::UnsupportedSource);
        };
        if owner.source_animation.is_some() || owner.target.animation.is_some() {
            return Err(PoseProposalError::UnsupportedSource);
        }
        let s = scene.scene();
        if s.nodes.len() > MAX_NODES {
            return Err(PoseProposalError::OverBudget);
        }
        if s.nodes.len() != owner.target.nodes.len() {
            return Err(PoseProposalError::NativeParity);
        }
        if !seam_scopes(&owner.model)
            .map_err(|_| PoseProposalError::StaleScope)?
            .contains(source)
        {
            return Err(PoseProposalError::StaleScope);
        }
        let b = s
            .bindings
            .get(source.binding)
            .ok_or(PoseProposalError::StaleScope)?;
        if !b.deformation.is_linear_normalized() {
            return Err(PoseProposalError::UnsupportedSource);
        }
        let skin = s
            .skins
            .get(b.skin.index())
            .ok_or(PoseProposalError::Geometry)?;
        let primitive = s
            .primitives
            .get(source.primitive)
            .ok_or(PoseProposalError::StaleScope)?;
        if primitive.positions.len() > MAX_SOURCE_POINTS || !primitive.morph_targets.is_empty() {
            // The first host route intentionally refuses even static morph
            // slots until the renderer's default morph route is authenticated.
            return Err(if primitive.positions.len() > MAX_SOURCE_POINTS {
                PoseProposalError::OverBudget
            } else {
                PoseProposalError::UnsupportedSource
            });
        }
        let weights = b
            .influences
            .iter()
            .find(|r| r.primitive.index() == source.primitive)
            .ok_or(PoseProposalError::Geometry)?;
        if weights.rows.len() != primitive.positions.len() {
            return Err(PoseProposalError::Geometry);
        }
        let joint_nodes = skin.joints.iter().map(|id| id.index()).collect::<Vec<_>>();
        if joint_nodes != owner.target.joint_nodes
            || joint_nodes.len() != owner.target.inverse_bind.len()
            || joint_nodes.len() != owner.trusted.bones.len()
        {
            return Err(PoseProposalError::StaleScope);
        }
        for (i, &node) in joint_nodes.iter().enumerate() {
            let b = &owner.trusted.bones[i];
            if usize::from(b.index) != i
                || owner
                    .target
                    .joint_names
                    .get(i)
                    .is_none_or(|n| n != &b.display_name)
                || s.nodes.get(node).is_none_or(|n| n.name != b.display_name)
            {
                return Err(PoseProposalError::StaleScope);
            }
        }
        for row in &weights.rows {
            if row.len() > 4
                || row.is_empty()
                || row.iter().any(|r| {
                    r.joint_slot as usize >= joint_nodes.len()
                        || !r.weight.is_finite()
                        || r.weight < 0.
                })
                || (row.iter().map(|r| r.weight).sum::<f64>() - 1.).abs() > 1e-5
            {
                return Err(PoseProposalError::UnsupportedSource);
            }
        }
        let inverse_bind = match &b.evidence {
            BindEvidence::ExplicitWorld { joints, .. } => joints
                .iter()
                .map(|j| j.geometry_to_bone)
                .collect::<Vec<_>>(),
            BindEvidence::SkinInverseBindPalette => skin
                .inverse_bind_palette
                .clone()
                .ok_or(PoseProposalError::UnsupportedSource)?,
        };
        if inverse_bind.len() != joint_nodes.len()
            || inverse_bind
                .iter()
                .zip(&owner.target.inverse_bind)
                .any(|(&a, b)| a.inverse().is_none() || !near_affine(a, affine32(b.to_array())))
        {
            return Err(PoseProposalError::NativeParity);
        }
        // Verify exact source parent graph and rest-local representability
        // against the native skeleton holder including non-joint ancestors.
        let mut native_parents = vec![None; s.nodes.len()];
        for (i, n) in owner.target.nodes.iter().enumerate() {
            for &child in &n.children {
                let p = native_parents
                    .get_mut(child)
                    .ok_or(PoseProposalError::Geometry)?;
                if p.replace(i).is_some() {
                    return Err(PoseProposalError::Geometry);
                }
            }
        }
        for (i, n) in s.nodes.iter().enumerate() {
            if n.parent.map(|p| p.index()) != native_parents[i] {
                return Err(PoseProposalError::NativeParity);
            }
            let native = &owner.target.nodes[i];
            let local = RepresentableTrs {
                translation: native.translation.map(f64::from),
                rotation: unit(native.rotation.map(f64::from))?,
                scale: native.scale.map(f64::from),
            }
            .affine();
            if !near_affine(n.local, local) {
                return Err(PoseProposalError::NativeParity);
            }
        }
        let rest = owner
            .trusted
            .bind_rest
            .as_ref()
            .ok_or(PoseProposalError::InvalidPose)?;
        if rest.len() != joint_nodes.len() {
            return Err(PoseProposalError::InvalidPose);
        }
        for (&node, r) in joint_nodes.iter().zip(rest) {
            let native = &owner.target.nodes[node];
            let a = RepresentableTrs {
                translation: native.translation.map(f64::from),
                rotation: unit(native.rotation.map(f64::from))?,
                scale: native.scale.map(f64::from),
            }
            .affine();
            let b = RepresentableTrs {
                translation: r.position,
                rotation: unit(r.quaternion)?,
                scale: r.scale,
            }
            .affine();
            if !near_affine(a, b) {
                return Err(PoseProposalError::NativeParity);
            }
        }
        let binding = BindingId::new(
            u32::try_from(source.binding).map_err(|_| PoseProposalError::OverBudget)?,
        );
        let primitive_id = PrimitiveId::new(
            u32::try_from(source.primitive).map_err(|_| PoseProposalError::OverBudget)?,
        );
        let source_node =
            NodeId::new(u32::try_from(source.node).map_err(|_| PoseProposalError::OverBudget)?);
        let raw_points = (0..primitive.positions.len())
            .map(|i| {
                scene
                    .morph_point(source_node, primitive_id, i)
                    .map_err(|_| PoseProposalError::Geometry)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (_, rest_world) = node_worlds(scene, &owner.target)?;
        let world_rest = (0..primitive.positions.len())
            .map(|i| {
                scene
                    .deform_point(binding, primitive_id, i, &rest_world)
                    .map_err(|_| PoseProposalError::Geometry)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            owner,
            scene,
            primitive,
            weights,
            binding,
            primitive_id,
            inverse_bind,
            joint_nodes,
            raw_points,
            world_rest,
        })
    }
    fn plan(&self, edges: &[[usize; 2]]) -> Result<SeamMetricPlan, PoseProposalError> {
        if edges.is_empty()
            || edges.len() > MAX_SELECTED_EDGES
            || edges.iter().collect::<BTreeSet<_>>().len() != edges.len()
            || edges
                .iter()
                .any(|e| e[0] >= e[1] || e[1] >= self.primitive.positions.len())
        {
            return Err(PoseProposalError::InvalidSelection);
        }
        let selected = edges
            .iter()
            .flatten()
            .map(|&i| u32::try_from(i).map_err(|_| PoseProposalError::OverBudget))
            .collect::<Result<BTreeSet<_>, _>>()?
            .into_iter()
            .collect::<Vec<_>>();
        let plan = plan_surface_metrics(self.primitive, &self.world_rest, &selected, TOPOLOGY_TOL)
            .map_err(|e| match e {
                m2m_scene::SeamMetricError::ResourceLimit => PoseProposalError::OverBudget,
                _ => PoseProposalError::Geometry,
            })?;
        if plan.required_points.len() > MAX_REQUIRED_POINTS {
            return Err(PoseProposalError::OverBudget);
        }
        if edges.iter().any(|edge| !plan.local_edges.contains(edge)) {
            // Nonedges and source edges below the explicit seam metric length
            // cutoff are not silently admitted as log-strain observations.
            return Err(PoseProposalError::InvalidSelection);
        }
        Ok(plan)
    }
    fn evaluate(
        &self,
        holder: &mut mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig,
        plan: &SeamMetricPlan,
        rows: &[EvaluatedValue],
    ) -> Result<Frame, PoseProposalError> {
        validate_rows(self.owner, rows)?;
        let native_palette = palette(holder, &self.owner.target, rows)
            .map_err(|_| PoseProposalError::InvalidPose)?;
        let (locals, world) = node_worlds(self.scene, holder)?;
        let canonical = plan
            .required_points
            .iter()
            .map(|&i| {
                self.scene
                    .deform_point(self.binding, self.primitive_id, i, &world)
                    .map(|p| (i, p))
                    .map_err(|_| PoseProposalError::Geometry)
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let native = points(plan, &self.raw_points, self.weights, &native_palette)
            .map_err(|_| PoseProposalError::NativeParity)?;
        let mut max_error = 0_f64;
        for (&id, &a) in &canonical {
            let b = *native.get(&id).ok_or(PoseProposalError::NativeParity)?;
            let err = norm(sub(a, b));
            let magnitude = norm(a).max(norm(b));
            if !err.is_finite() || err > NATIVE_ABS_TOL + NATIVE_REL_TOL * magnitude {
                return Err(PoseProposalError::NativeParity);
            }
            max_error = max_error.max(err);
        }
        Ok(Frame {
            locals,
            world,
            canonical,
            native,
            max_error,
        })
    }
}

fn node_worlds(
    scene: &ValidatedScene,
    rig: &mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig,
) -> Result<(Vec<RepresentableTrs>, Vec<Affine64>), PoseProposalError> {
    let nodes = &rig.nodes;
    let s = &scene.scene().nodes;
    if nodes.len() != s.len() {
        return Err(PoseProposalError::InvalidPose);
    }
    let locals = nodes
        .iter()
        .map(|n| {
            let t = RepresentableTrs {
                translation: n.translation.map(f64::from),
                rotation: unit(n.rotation.map(f64::from))?,
                scale: n.scale.map(f64::from),
            };
            if !t.translation.iter().chain(&t.scale).all(|x| x.is_finite()) || t.scale.contains(&0.)
            {
                return Err(PoseProposalError::InvalidPose);
            }
            Ok(t)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = vec![None; s.len()];
    let mut stack = s
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent.is_none())
        .map(|(i, _)| (i, Affine64::IDENTITY))
        .collect::<Vec<_>>();
    while let Some((i, parent)) = stack.pop() {
        if out[i].is_some() {
            return Err(PoseProposalError::Geometry);
        }
        let world = parent.compose(locals[i].affine());
        if !world.finite() || world.inverse().is_none() {
            return Err(PoseProposalError::InvalidPose);
        }
        out[i] = Some(world);
        for &child in &nodes[i].children {
            if child >= s.len() || s[child].parent.map(|p| p.index()) != Some(i) {
                return Err(PoseProposalError::NativeParity);
            }
            stack.push((child, world));
        }
    }
    Ok((
        locals,
        out.into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(PoseProposalError::Geometry)?,
    ))
}
struct Frame {
    locals: Vec<RepresentableTrs>,
    world: Vec<Affine64>,
    canonical: BTreeMap<usize, [f64; 3]>,
    native: BTreeMap<usize, [f64; 3]>,
    max_error: f64,
}

fn validate_rows(owner: &NativeRetarget, rows: &[EvaluatedValue]) -> Result<(), PoseProposalError> {
    let mut used = BTreeSet::new();
    for r in rows {
        let b = owner
            .trusted
            .bones
            .get(usize::from(r.index))
            .ok_or(PoseProposalError::InvalidPose)?;
        let property = match r.property {
            AnimationProperty::Position => 0,
            AnimationProperty::Quaternion => 1,
            AnimationProperty::Scale => 2,
        };
        if b.id != r.bone_id
            || !used.insert((r.index, property))
            || r.values.len() != if property == 1 { 4 } else { 3 }
            || r.values
                .iter()
                .any(|v| !v.is_finite() || !(*v as f32).is_finite())
        {
            return Err(PoseProposalError::InvalidPose);
        }
    }
    Ok(())
}
fn edge_value(
    points: &BTreeMap<usize, [f64; 3]>,
    edge: [usize; 2],
) -> Result<[f64; 3], PoseProposalError> {
    Ok(sub(
        *points.get(&edge[0]).ok_or(PoseProposalError::Geometry)?,
        *points.get(&edge[1]).ok_or(PoseProposalError::Geometry)?,
    ))
}
fn edge_log(
    points: &BTreeMap<usize, [f64; 3]>,
    edge: [usize; 2],
    reference: f64,
) -> Result<f64, PoseProposalError> {
    let length = norm(edge_value(points, edge)?);
    if !length.is_finite() || length <= 1e-9 || !reference.is_finite() || reference <= 1e-9 {
        return Err(PoseProposalError::Geometry);
    }
    Ok(length.ln() - reference.ln())
}

/// Actual original takes' local-region strain range, sampled at authored
/// key times, endpoints and 30 Hz. No inferred biological hard limits; the
/// next operation explicitly chooses Fit/held-out metrics and joint axes.
pub fn review_surface_frame(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    source: &SeamScope,
    time: f64,
    edges: &[[usize; 2]],
    take_indices: &[usize],
) -> Result<SurfaceFrameReview, PoseProposalError> {
    if take_indices.is_empty()
        || take_indices.len() > MAX_TAKES
        || take_indices.iter().collect::<BTreeSet<_>>().len() != take_indices.len()
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    let rows = bake
        .sample(time)
        .map_err(|_| PoseProposalError::InvalidPose)?;
    let scope = scope_identity(owner, bake, source, time, &rows)?;
    let g = Geometry::open(owner, source)?;
    let mut plan = g.plan(edges)?;
    // Source range evidence needs only the requested edge endpoints, not all
    // held-out seam points. Full guard plan is used for actual proposal.
    plan.required_points = edges
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut holder = palette_holder(&owner.target);
    let rest = g.evaluate(&mut holder, &plan, &[])?;
    let initial = g.evaluate(&mut holder, &plan, &rows)?;
    let mut max_native_error = rest.max_error.max(initial.max_error);
    let mut ranges = edges
        .iter()
        .map(|&edge| ReviewedEdgeRange {
            edge,
            reference_world_length: norm(sub(g.world_rest[edge[0]], g.world_rest[edge[1]])),
            authored_log_range: Range {
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
            },
        })
        .collect::<Vec<_>>();
    let mut total_samples = 0usize;
    let clips = &g.scene.scene().clips;
    if clips.len() != owner.original_skeletal_takes.len() {
        return Err(PoseProposalError::UnsupportedSource);
    }
    for &index in take_indices {
        let take = owner
            .original_skeletal_takes
            .get(index)
            .ok_or(PoseProposalError::InvalidSelection)?;
        let clip = clips
            .get(index)
            .ok_or(PoseProposalError::InvalidSelection)?;
        if take.refusal().is_some() || take.name != clip.name || take.duration != clip.duration {
            return Err(PoseProposalError::UnsupportedSource);
        }
        let mut keys = Vec::new();
        for channel in &clip.channels {
            use m2m_scene::ChannelValue::*;
            let key_count = match &channel.values {
                Translation(t) => t.keys.len(),
                Rotation(t) => t.keys.len(),
                Scale(t) => t.keys.len(),
                MorphWeights(_) => return Err(PoseProposalError::UnsupportedSource),
            };
            if keys
                .len()
                .checked_add(key_count)
                .is_none_or(|n| n > MAX_TOTAL_FRAMES * 8)
            {
                return Err(PoseProposalError::OverBudget);
            }
            match &channel.values {
                Translation(t) => keys.extend(t.keys.iter().map(|k| k.time)),
                Rotation(t) => keys.extend(t.keys.iter().map(|k| k.time)),
                Scale(t) => keys.extend(t.keys.iter().map(|k| k.time)),
                MorphWeights(_) => return Err(PoseProposalError::UnsupportedSource),
            }
        }
        let times =
            schedule(take.duration, keys.into_iter()).map_err(|_| PoseProposalError::OverBudget)?;
        total_samples = total_samples
            .checked_add(times.len())
            .ok_or(PoseProposalError::OverBudget)?;
        if total_samples > MAX_TOTAL_FRAMES
            || total_samples
                .checked_mul(plan.required_points.len())
                .and_then(|n| n.checked_mul(2))
                .is_none_or(|n| n > MAX_DEFORMATIONS)
        {
            return Err(PoseProposalError::OverBudget);
        }
        for t in times {
            let rows = take
                .sample(t)
                .map_err(|_| PoseProposalError::UnsupportedSource)?;
            let frame = g.evaluate(&mut holder, &plan, &rows)?;
            max_native_error = max_native_error.max(frame.max_error);
            for range in &mut ranges {
                let v = edge_log(&frame.canonical, range.edge, range.reference_world_length)?;
                range.authored_log_range.min = range.authored_log_range.min.min(v);
                range.authored_log_range.max = range.authored_log_range.max.max(v);
            }
        }
    }
    Ok(SurfaceFrameReview {
        scope,
        authored_take_indices: take_indices.to_vec(),
        edges: ranges,
        authored_sample_count: total_samples,
        max_native_point_error_m: max_native_error,
    })
}

struct Selected {
    slot: usize,
    node: usize,
    row: usize,
    choice: JointChoice,
    rest: [f64; 4],
    limits: Option<MotionLimits>,
    neighbors: Vec<RotationKey>,
}
fn row_q(r: &EvaluatedValue) -> Result<[f64; 4], PoseProposalError> {
    if r.property != AnimationProperty::Quaternion || r.values.len() != 4 {
        return Err(PoseProposalError::InvalidPose);
    }
    unit(
        r.values
            .as_slice()
            .try_into()
            .map_err(|_| PoseProposalError::InvalidPose)?,
    )
}
fn selected_joints(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    time: f64,
    rows: &[EvaluatedValue],
    choices: &[JointChoice],
) -> Result<Vec<Selected>, PoseProposalError> {
    if choices.is_empty()
        || choices.len() > MAX_SELECTED_JOINTS
        || choices
            .iter()
            .map(|j| j.bone_id.as_str())
            .collect::<BTreeSet<_>>()
            .len()
            != choices.len()
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    let rest = owner
        .trusted
        .bind_rest
        .as_ref()
        .ok_or(PoseProposalError::InvalidPose)?;
    let limits = owner
        .motion_limits()
        .map_err(|_| PoseProposalError::StaleScope)?;
    let adaptive = bake.adaptive_driven_joints();
    choices
        .iter()
        .map(|choice| {
            let bone = owner
                .trusted
                .bones
                .iter()
                .find(|b| b.id == choice.bone_id)
                .ok_or(PoseProposalError::InvalidSelection)?;
            if !adaptive.is_empty() && !adaptive.iter().any(|d| d.target_id == choice.bone_id) {
                return Err(PoseProposalError::InvalidSelection);
            }
            let slot = usize::from(bone.index);
            let node = *owner
                .target
                .joint_nodes
                .get(slot)
                .ok_or(PoseProposalError::InvalidSelection)?;
            let row = rows
                .iter()
                .position(|r| {
                    r.bone_id == choice.bone_id
                        && r.index == bone.index
                        && r.property == AnimationProperty::Quaternion
                })
                .ok_or(PoseProposalError::InvalidSelection)?;
            row_q(&rows[row])?;
            let mut tracks = bake.clip.tracks.iter().filter(|t| {
                t.bone_id == choice.bone_id && t.property == AnimationProperty::Quaternion
            });
            let track = tracks.next().ok_or(PoseProposalError::InvalidSelection)?;
            if tracks.next().is_some()
                || track.mode != Interpolation::Slerp
                || track.times.is_empty()
                || track.times.len().checked_mul(4) != Some(track.values.len())
                || track.times.windows(2).any(|p| p[0] >= p[1])
                || track.times.iter().any(|v| !v.is_finite() || *v < 0.)
            {
                return Err(PoseProposalError::InvalidSelection);
            }
            let limit = limits
                .iter()
                .find(|r| r.bone_id == choice.bone_id)
                .map(|r| r.limits);
            let mut neighbors = Vec::new();
            if limit.is_some() {
                let prev = track
                    .times
                    .iter()
                    .copied()
                    .map(f64::from)
                    .rfind(|&t| t < time);
                let next = track
                    .times
                    .iter()
                    .copied()
                    .map(f64::from)
                    .find(|&t| t > time);
                for t in prev.into_iter().chain(next) {
                    let t = t.min(bake.clip.duration_seconds);
                    if t == time {
                        continue;
                    }
                    let sample = bake.sample(t).map_err(|_| PoseProposalError::InvalidPose)?;
                    let q = sample
                        .iter()
                        .find(|r| {
                            r.bone_id == choice.bone_id
                                && r.property == AnimationProperty::Quaternion
                        })
                        .ok_or(PoseProposalError::InvalidPose)?;
                    neighbors.push(RotationKey {
                        time_seconds: t,
                        local_xyzw: row_q(q)?,
                    });
                }
                if limit.is_some_and(|l| l.max_speed_rad_per_second.is_some())
                    && neighbors.is_empty()
                {
                    return Err(PoseProposalError::MotionLimits);
                }
            }
            Ok(Selected {
                slot,
                node,
                row,
                choice: choice.clone(),
                rest: unit(
                    rest.get(slot)
                        .ok_or(PoseProposalError::InvalidPose)?
                        .quaternion,
                )?,
                limits: limit,
                neighbors,
            })
        })
        .collect()
}
fn motion_guard(
    rows: &[EvaluatedValue],
    time: f64,
    selected: &[Selected],
) -> Result<(), PoseProposalError> {
    for j in selected {
        let Some(limits) = j.limits else {
            continue;
        };
        let mut keys = j.neighbors.clone();
        keys.push(RotationKey {
            time_seconds: time,
            local_xyzw: row_q(&rows[j.row])?,
        });
        keys.sort_by(|a, b| a.time_seconds.total_cmp(&b.time_seconds));
        let m = observe(j.rest, &keys).map_err(|_| PoseProposalError::MotionLimits)?;
        if limits
            .max_excursion_rad
            .is_some_and(|cap| m.max_excursion_rad > cap + ANGLE_EPS_RAD)
            || limits.max_speed_rad_per_second.is_some_and(|cap| {
                m.max_speed_rad_per_second
                    .is_none_or(|v| v > cap + SPEED_EPS_RAD_S.max(cap * 1e-5))
            })
        {
            return Err(PoseProposalError::MotionLimits);
        }
    }
    Ok(())
}
fn proposal_rows(
    rows: &[EvaluatedValue],
    selected: &[Selected],
    increments: &[JointIncrement],
) -> Result<Vec<EvaluatedValue>, PoseProposalError> {
    if selected.len() != increments.len() {
        return Err(PoseProposalError::InvalidPose);
    }
    let mut result = rows.to_vec();
    for (j, inc) in selected.iter().zip(increments) {
        if inc.joint_id as usize != j.slot
            || inc
                .local_xyz_rad
                .iter()
                .enumerate()
                .any(|(i, &v)| !v.is_finite() || j.choice.axes[i].is_none() && v != 0.)
        {
            return Err(PoseProposalError::InvalidPose);
        }
        let angle = norm(inc.local_xyz_rad);
        if !angle.is_finite() || angle >= std::f64::consts::PI {
            return Err(PoseProposalError::InvalidPose);
        }
        if angle == 0. {
            continue;
        } // Baseline witness and exact unchanged values.
        let sin = (angle / 2.).sin() / angle;
        let delta = [
            inc.local_xyz_rad[0] * sin,
            inc.local_xyz_rad[1] * sin,
            inc.local_xyz_rad[2] * sin,
            (angle / 2.).cos(),
        ];
        let q = unit(quat_mul(row_q(&rows[j.row])?, delta))?;
        // Quantize once to actual native input. The nonlinear callback
        // re-reads those exact values via the native palette holder.
        result[j.row].values = q.map(|v| f64::from(v as f32)).to_vec();
    }
    Ok(result)
}
fn ancestry(g: &Geometry<'_>, selected: &[Selected]) -> Result<Vec<Vec<bool>>, PoseProposalError> {
    let lookup = selected
        .iter()
        .enumerate()
        .map(|(i, j)| (j.node, i))
        .collect::<BTreeMap<_, _>>();
    let mut out = vec![vec![false; selected.len()]; g.joint_nodes.len()];
    let nodes = &g.scene.scene().nodes;
    for (slot, &node) in g.joint_nodes.iter().enumerate() {
        let mut next = Some(node);
        let mut depth = 0;
        while let Some(i) = next {
            if let Some(&j) = lookup.get(&i) {
                out[slot][j] = true;
            }
            let n = nodes.get(i).ok_or(PoseProposalError::Geometry)?;
            next = n.parent.map(|p| p.index());
            depth += 1;
            if depth > nodes.len() {
                return Err(PoseProposalError::Geometry);
            }
        }
    }
    Ok(out)
}
fn affected_offsets(
    g: &Geometry<'_>,
    frame: &Frame,
    selected: &[Selected],
    membership: &[Vec<bool>],
    point: usize,
) -> Result<Vec<[f64; 3]>, PoseProposalError> {
    let mut result = vec![[0.; 3]; selected.len()];
    let rest = *g.raw_points.get(point).ok_or(PoseProposalError::Geometry)?;
    let row = g
        .weights
        .rows
        .get(point)
        .ok_or(PoseProposalError::Geometry)?;
    for v in row {
        let slot = v.joint_slot as usize;
        let n = *g.joint_nodes.get(slot).ok_or(PoseProposalError::Geometry)?;
        let bind = *g
            .inverse_bind
            .get(slot)
            .ok_or(PoseProposalError::Geometry)?;
        let p = frame.world[n].compose(bind).transform_point(rest);
        for (i, j) in selected.iter().enumerate() {
            if membership[slot][i] {
                let m = frame.world[j.node];
                let pivot = [m.0[9], m.0[10], m.0[11]];
                let offset = sub(p, pivot);
                for (out, offset) in result[i].iter_mut().zip(offset) {
                    *out += v.weight * offset;
                }
            }
        }
    }
    if result.iter().flatten().any(|v| !v.is_finite()) {
        return Err(PoseProposalError::Geometry);
    }
    Ok(result)
}
fn worse(comparison: &SeamFrameComparison) -> bool {
    comparison.worsened_gap_pairs != 0
        || comparison.worsened_stretch_edges != 0
        || comparison.worsened_compression_edges != 0
        || comparison.worsened_short_edges != 0
}
fn checked_comparison(
    plan: &SeamMetricPlan,
    before: &Frame,
    after: &Frame,
) -> Result<(SeamFrameComparison, SeamFrameComparison), PoseProposalError> {
    let canonical = compare_seam_frame(plan, &before.canonical, &after.canonical)
        .map_err(|_| PoseProposalError::Geometry)?;
    let native = compare_seam_frame(plan, &before.native, &after.native)
        .map_err(|_| PoseProposalError::NativeParity)?;
    if worse(&canonical) || worse(&native) {
        return Err(PoseProposalError::SurfaceWorsened);
    }
    Ok((canonical, native))
}
fn edge_id(edge: [usize; 2]) -> u64 {
    ((edge[0] as u64) << 32) | edge[1] as u64
}

/// Explicit proposal for one sampled frame of the exact reviewed bake. Each
/// reviewed edge must receive one explicit Fit or held-out policy. Only
/// selected existing target-local rotation channels are proposed. All other
/// local rows and the model/weights/original takes stay byte-for-byte intact.
/// Existing motion caps, adjacent-key rate witnesses, canonical and native
/// seam/strain metrics gate each actual nonlinear trial and the final rows.
pub fn propose_surface_frame(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    reviewed: &SurfaceFrameReview,
    joints: &[JointChoice],
    edges: &[EdgeChoice],
    policy: RefinementPolicy,
) -> Result<SurfacePoseProposal, PoseProposalError> {
    propose_surface_frame_with_gaps(owner, bake, reviewed, joints, edges, &[], policy)
}

/// Explicit optional seam closure coupled to the same selected DOF/strain
/// solve. No inferred welding and no source, weight or clip mutations.
/// With nonempty gap selection, every source edge and paired gap participates
/// in the independently measured nonlinear guard (budgeted or refused).
pub fn propose_surface_frame_with_gaps(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    reviewed: &SurfaceFrameReview,
    joints: &[JointChoice],
    edges: &[EdgeChoice],
    gaps: &[PairedGapChoice],
    policy: RefinementPolicy,
) -> Result<SurfacePoseProposal, PoseProposalError> {
    propose_surface_frame_with_contact(owner, bake, reviewed, joints, edges, gaps, None, policy)
}

/// Explicit contact proposal on top of existing strain/seam solver.
/// Closed-volume/full-triangle collision proof is not implied by sampled
/// oriented patch constraints. Original animation and owner never mutate.
#[allow(clippy::too_many_arguments)]
pub fn propose_surface_frame_with_contact(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    reviewed: &SurfaceFrameReview,
    joints: &[JointChoice],
    edges: &[EdgeChoice],
    gaps: &[PairedGapChoice],
    contact: Option<(&ContactFrameReview, &[ContactProbeChoice])>,
    policy: RefinementPolicy,
) -> Result<SurfacePoseProposal, PoseProposalError> {
    propose_surface_frame_with_accessories(
        owner, bake, reviewed, joints, edges, gaps, contact, None, policy,
    )
}

/// Explicit optional quasi-rigid shell shape target, separate from compliant
/// straps and signed contact. Neither mass/weight assignment nor attachment
/// hierarchy is inferred or changed. Every held-out surface and protected
/// gait point is evaluated on actual private deformed candidate.
#[allow(clippy::too_many_arguments)]
pub fn propose_surface_frame_with_accessories(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    reviewed: &SurfaceFrameReview,
    joints: &[JointChoice],
    edges: &[EdgeChoice],
    gaps: &[PairedGapChoice],
    contact: Option<(&ContactFrameReview, &[ContactProbeChoice])>,
    shell: Option<(&ShellFrameReview, &[ShellPairChoice])>,
    policy: RefinementPolicy,
) -> Result<SurfacePoseProposal, PoseProposalError> {
    let time = f64::from_bits(reviewed.scope.time_bits);
    if reviewed.edges.is_empty()
        || reviewed.edges.len() > MAX_SELECTED_EDGES
        || reviewed.authored_take_indices.is_empty()
        || reviewed.authored_take_indices.len() > MAX_TAKES
    {
        return Err(PoseProposalError::OverBudget);
    }
    if edges.len() != reviewed.edges.len()
        || edges.iter().map(|e| e.edge).collect::<BTreeSet<_>>().len() != edges.len()
        || edges
            .iter()
            .any(|e| !reviewed.edges.iter().any(|r| r.edge == e.edge))
    {
        return Err(PoseProposalError::InvalidSelection);
    }
    let baseline_rows = bake
        .sample(time)
        .map_err(|_| PoseProposalError::StaleScope)?;
    if scope_identity(owner, bake, &reviewed.scope.source, time, &baseline_rows)? != reviewed.scope
    {
        return Err(PoseProposalError::StaleScope);
    }
    let selected_edges = reviewed.edges.iter().map(|r| r.edge).collect::<Vec<_>>();
    let rechecked = review_surface_frame(
        owner,
        bake,
        &reviewed.scope.source,
        time,
        &selected_edges,
        &reviewed.authored_take_indices,
    )?;
    if &rechecked != reviewed {
        return Err(PoseProposalError::StaleScope);
    }
    let g = Geometry::open(owner, &reviewed.scope.source)?;
    let local_plan = g.plan(&selected_edges)?;
    let plan = if gaps.is_empty() {
        local_plan
    } else {
        if gaps.len() > MAX_SELECTED_EDGES
            || gaps
                .iter()
                .map(|g| g.endpoints)
                .collect::<BTreeSet<_>>()
                .len()
                != gaps.len()
            || gaps.iter().any(|g| {
                g.endpoints[0] >= g.endpoints[1]
                    || !g.target_max_gap_m.is_finite()
                    || g.target_max_gap_m < 0.
                    || !g.weight.is_finite()
                    || g.weight <= 0.
                    || !local_plan.local_paired_edges.iter().any(|p| {
                        p.first
                            .iter()
                            .zip(p.second)
                            .any(|(&a, b)| [a.min(b), a.max(b)] == g.endpoints)
                    })
            })
        {
            return Err(PoseProposalError::InvalidSelection);
        }
        let all = (0..g.primitive.positions.len())
            .map(|i| u32::try_from(i).map_err(|_| PoseProposalError::OverBudget))
            .collect::<Result<Vec<_>, _>>()?;
        if all.len() > MAX_REQUIRED_POINTS {
            return Err(PoseProposalError::OverBudget);
        }
        plan_surface_metrics(g.primitive, &g.world_rest, &all, TOPOLOGY_TOL)
            .map_err(|_| PoseProposalError::Geometry)?
    };
    let contact_context = if let Some((review, choices)) = contact {
        if review.scope!=reviewed.scope || choices.len()!=review.request.part_probes.len()
            || !choices.iter().any(|c|matches!(c.role,MetricRole::Fit))
            || !choices.iter().any(|c|matches!(c.role,MetricRole::HeldOut{..}))
            || choices.iter().zip(&review.request.part_probes).any(|(c,p)|c.point!=*p || !c.clearance.min.is_finite() || !c.clearance.max.is_finite()
                || c.clearance.min<0. || c.clearance.max<c.clearance.min || !c.weight.is_finite() || c.weight<0.
                || matches!(c.role,MetricRole::Fit) && c.weight<=0.
                || matches!(c.role,MetricRole::HeldOut{max_residual_increase} if !max_residual_increase.is_finite() || max_residual_increase<0.))
        {return Err(PoseProposalError::InvalidSelection);}
        let plan = contact_plan(&g, &review.request)?;
        if review
            .request
            .part_probes
            .len()
            .checked_mul(review.request.body_faces.len())
            .and_then(|n| n.checked_mul(policy.max_trials.saturating_add(5)))
            .and_then(|n| n.checked_mul(2))
            .is_none_or(|n| n > MAX_CONTACT_DISTANCE_EVALUATIONS)
        {
            return Err(PoseProposalError::OverBudget);
        }
        let rechecked =
            review_contact_frame(owner, bake, &review.scope.source, time, &review.request)?;
        if &rechecked != review {
            return Err(PoseProposalError::StaleScope);
        }
        Some((review, choices, plan))
    } else {
        None
    };
    let shell_context = if let Some((review, choices)) = shell {
        if review.scope!=reviewed.scope || choices.len()!=review.request.pairs.len()
            || !choices.iter().any(|c|matches!(c.role,MetricRole::Fit))
            || !choices.iter().any(|c|matches!(c.role,MetricRole::HeldOut{..}))
            || choices.iter().zip(&review.request.pairs).any(|(c,p)|c.pair!=*p || !c.relative_tolerance.is_finite() || !(0. ..1.).contains(&c.relative_tolerance)
                || !c.weight.is_finite() || c.weight<0. || matches!(c.role,MetricRole::Fit) && c.weight<=0.
                || matches!(c.role,MetricRole::HeldOut{max_residual_increase} if !max_residual_increase.is_finite() || max_residual_increase<0.))
        {return Err(PoseProposalError::InvalidSelection);}
        let slots = shell_slots(&g, &review.request)?;
        let rechecked =
            review_shell_frame(owner, bake, &review.scope.source, time, &review.request)?;
        if &rechecked != review {
            return Err(PoseProposalError::StaleScope);
        }
        Some((review, choices, slots))
    } else {
        None
    };
    let plan = if contact_context.is_some() || shell_context.is_some() {
        full_geometry_plan(&g)?
    } else {
        plan
    };
    if plan
        .required_points
        .len()
        .checked_mul(policy.max_trials.saturating_add(3))
        .and_then(|v| v.checked_mul(2))
        .is_none_or(|v| v > MAX_DEFORMATIONS)
    {
        return Err(PoseProposalError::OverBudget);
    }
    let mut holder = palette_holder(&owner.target);
    let baseline = g.evaluate(&mut holder, &plan, &baseline_rows)?;
    let selected = selected_joints(owner, bake, time, &baseline_rows, joints)?;
    motion_guard(&baseline_rows, time, &selected)?;
    let selected_solver = selected
        .iter()
        .map(|j| {
            let local = baseline.locals[j.node];
            let rotation = RepresentableTrs {
                translation: [0.; 3],
                rotation: local.rotation,
                scale: [1.; 3],
            }
            .affine();
            let parent = g.scene.scene().nodes[j.node]
                .parent
                .map_or(Affine64::IDENTITY, |p| baseline.world[p.index()]);
            let basis = parent.compose(rotation);
            SelectedJoint {
                joint_id: j.slot as u32,
                local_rotation_basis: std::array::from_fn(|r| {
                    std::array::from_fn(|c| basis.0[c * 3 + r])
                }),
                axes: j.choice.axes,
                max_increment_rad: j.choice.max_increment_rad,
            }
        })
        .collect::<Vec<_>>();
    let memberships = ancestry(&g, &selected)?;
    if let Some((_, _, contact)) = &contact_context {
        // Refuse selected ancestors of locked bones before any proposal;
        // even unchanged descendant local rows are not sufficient.
        if contact
            .locked_slots
            .iter()
            .any(|&slot| memberships[slot].iter().any(|&m| m))
        {
            return Err(PoseProposalError::LockedGeometry);
        }
    }
    if let Some((_, _, slots)) = &shell_context {
        if slots
            .iter()
            .any(|&slot| memberships[slot].iter().any(|&m| m))
        {
            return Err(PoseProposalError::LockedGeometry);
        }
    }
    let mut observations = reviewed
        .edges
        .iter()
        .map(|row| {
            let choice = edges
                .iter()
                .find(|e| e.edge == row.edge)
                .ok_or(PoseProposalError::InvalidSelection)?;
            let mut affected = Vec::new();
            if matches!(choice.role, MetricRole::Fit) {
                let a = affected_offsets(&g, &baseline, &selected, &memberships, row.edge[0])?;
                let b = affected_offsets(&g, &baseline, &selected, &memberships, row.edge[1])?;
                affected = selected
                    .iter()
                    .zip(a)
                    .zip(b)
                    .map(|((j, a), b)| JointAffectedOffsets {
                        joint_id: j.slot as u32,
                        endpoint_a: a,
                        endpoint_b: b,
                    })
                    .collect();
            }
            Ok(EdgeObservation {
                edge_id: edge_id(row.edge),
                reference_length: row.reference_world_length,
                world_edge: edge_value(&baseline.canonical, row.edge)?,
                affected_offsets: affected,
                policy: MetricPolicy {
                    target_range: row.authored_log_range,
                    hard_range: choice.hard_range,
                    weight: choice.weight,
                    role: choice.role,
                },
            })
        })
        .collect::<Result<Vec<_>, PoseProposalError>>()?;
    if let Some((review, choices, _)) = &shell_context {
        for (pair, choice) in review.pairs.iter().zip(*choices) {
            let mut offsets = Vec::new();
            if matches!(choice.role, MetricRole::Fit) {
                let a = affected_offsets(&g, &baseline, &selected, &memberships, pair.pair[0])?;
                let b = affected_offsets(&g, &baseline, &selected, &memberships, pair.pair[1])?;
                offsets = selected
                    .iter()
                    .zip(a)
                    .zip(b)
                    .map(|((j, a), b)| JointAffectedOffsets {
                        joint_id: j.slot as u32,
                        endpoint_a: a,
                        endpoint_b: b,
                    })
                    .collect();
            }
            observations.push(EdgeObservation {
                edge_id: (1_u64 << 63) | edge_id(pair.pair),
                reference_length: pair.rest_length_m,
                world_edge: edge_value(&baseline.canonical, pair.pair)?,
                affected_offsets: offsets,
                policy: MetricPolicy {
                    target_range: shell_range(choice),
                    hard_range: None,
                    weight: choice.weight,
                    role: choice.role,
                },
            });
        }
    }
    let mut gap_observations = gaps
        .iter()
        .map(|gap| {
            let v = edge_value(&baseline.canonical, gap.endpoints)?;
            let length = norm(v);
            let offsets_a =
                affected_offsets(&g, &baseline, &selected, &memberships, gap.endpoints[0])?;
            let offsets_b =
                affected_offsets(&g, &baseline, &selected, &memberships, gap.endpoints[1])?;
            let gradients = selected_solver
                .iter()
                .zip(offsets_a)
                .zip(offsets_b)
                .map(|((joint, a), b)| {
                    // d|x| = |x| d log|x|. At already coincident endpoints,
                    // use zero derivative (inside target), never divide by zero.
                    let local_xyz = if length <= 1e-9 {
                        [0.; 3]
                    } else {
                        AffineRotationBasis::new(joint.local_rotation_basis)
                            .and_then(|basis| basis.log_edge_derivative(v, a, b))
                            .map_err(|_| PoseProposalError::Geometry)?
                            .map(|x| x * length)
                    };
                    Ok(JointScalarGradient {
                        joint_id: joint.joint_id,
                        local_xyz,
                    })
                })
                .collect::<Result<Vec<_>, PoseProposalError>>()?;
            Ok(ScalarObservation {
                constraint_id: edge_id(gap.endpoints),
                value: length,
                gradients,
                policy: MetricPolicy {
                    target_range: Range {
                        min: 0.,
                        max: gap.target_max_gap_m,
                    },
                    hard_range: None,
                    weight: gap.weight,
                    role: MetricRole::Fit,
                },
            })
        })
        .collect::<Result<Vec<_>, PoseProposalError>>()?;
    if let Some((review, choices, contact)) = &contact_context {
        let baseline_contact = contact_measure(contact, &review.request, &baseline.canonical)?;
        for (choice, witness) in choices.iter().zip(&baseline_contact) {
            let mut gradients = Vec::new();
            if matches!(choice.role, MetricRole::Fit) {
                let triangle = contact
                    .body
                    .iter()
                    .find(|(id, _)| *id == witness.triangle_id)
                    .ok_or(PoseProposalError::Geometry)?
                    .1;
                let offsets =
                    affected_offsets(&g, &baseline, &selected, &memberships, choice.point)?;
                let a = affected_offsets(&g, &baseline, &selected, &memberships, triangle[0])?;
                let b = affected_offsets(&g, &baseline, &selected, &memberships, triangle[1])?;
                let c = affected_offsets(&g, &baseline, &selected, &memberships, triangle[2])?;
                for (i, joint) in selected_solver.iter().enumerate() {
                    let closest = std::array::from_fn(|k| {
                        a[i][k] * witness.barycentric[0]
                            + b[i][k] * witness.barycentric[1]
                            + c[i][k] * witness.barycentric[2]
                    });
                    // At a verified closest feature tangent variation of
                    // barycentrics contributes no normal distance derivative.
                    let local_xyz = AffineRotationBasis::new(joint.local_rotation_basis)
                        .and_then(|basis| {
                            basis.projected_offset_derivative(witness.outward, offsets[i], closest)
                        })
                        .map_err(|_| PoseProposalError::Geometry)?;
                    gradients.push(JointScalarGradient {
                        joint_id: joint.joint_id,
                        local_xyz,
                    });
                }
            }
            gap_observations.push(ScalarObservation {
                // Raw position ids are bounded below 200k; reserve high-bit
                // namespace distinct from exact paired endpoint gap IDs.
                constraint_id: (1_u64 << 63) | choice.point as u64,
                value: witness.clearance_m,
                gradients,
                policy: MetricPolicy {
                    target_range: choice.clearance,
                    hard_range: None,
                    weight: choice.weight,
                    role: choice.role,
                },
            });
        }
    }
    let mut evaluated_frames = 0;
    let mut trial_refusals = Vec::new();
    let report = refine(
        &selected_solver,
        &observations,
        &gap_observations,
        policy,
        |inc| {
            evaluated_frames += 1;
            let eval = (|| {
                let rows = proposal_rows(&baseline_rows, &selected, inc)?;
                motion_guard(&rows, time, &selected)?;
                let frame = g.evaluate(&mut holder, &plan, &rows)?;
                checked_comparison(&plan, &baseline, &frame)?;
                let mut measured = reviewed
                    .edges
                    .iter()
                    .map(|r| {
                        Ok(TrialEdge {
                            edge_id: edge_id(r.edge),
                            world_edge: edge_value(&frame.canonical, r.edge)?,
                        })
                    })
                    .collect::<Result<Vec<_>, PoseProposalError>>()?;
                if let Some((review, choices, slots)) = &shell_context {
                    locked_geometry_guard_slots(
                        &g,
                        slots,
                        &review.request.locked_positions,
                        &baseline,
                        &frame,
                    )?;
                    shell_guard(review, choices, &frame.canonical, false)?;
                    shell_guard(review, choices, &frame.native, true)?;
                    measured.extend(
                        review
                            .pairs
                            .iter()
                            .map(|r| {
                                Ok(TrialEdge {
                                    edge_id: (1_u64 << 63) | edge_id(r.pair),
                                    world_edge: edge_value(&frame.canonical, r.pair)?,
                                })
                            })
                            .collect::<Result<Vec<_>, PoseProposalError>>()?,
                    );
                }
                let mut constraints = gaps
                    .iter()
                    .map(|gap| {
                        Ok(TrialScalar {
                            constraint_id: edge_id(gap.endpoints),
                            value: norm(edge_value(&frame.canonical, gap.endpoints)?),
                        })
                    })
                    .collect::<Result<Vec<_>, PoseProposalError>>()?;
                if let Some((review, choices, contact)) = &contact_context {
                    locked_geometry_guard(&g, contact, &review.request, &baseline, &frame)?;
                    let canonical = contact_measure(contact, &review.request, &frame.canonical)?;
                    let native = contact_measure(contact, &review.request, &frame.native)?;
                    contact_values_guard(&review.canonical, &canonical, choices)?;
                    contact_values_guard(&review.native, &native, choices)?;
                    constraints.extend(choices.iter().zip(canonical).map(|(choice, w)| {
                        TrialScalar {
                            constraint_id: (1_u64 << 63) | choice.point as u64,
                            value: w.clearance_m,
                        }
                    }));
                }
                Ok(TrialMeasurements {
                    edges: measured,
                    constraints,
                })
            })();
            eval.map_err(|e| {
                let why = match e {
                    PoseProposalError::SurfaceWorsened | PoseProposalError::MotionLimits => {
                        EvaluatorRefusal::CollisionOrHardLimit
                    }
                    PoseProposalError::InvalidPose => EvaluatorRefusal::InvalidPose,
                    _ => EvaluatorRefusal::Unverifiable,
                };
                trial_refusals.push(e);
                why
            })
        },
    )
    .map_err(PoseProposalError::Refinement)?;
    let mut final_refusal = None;
    let candidate = if let Some(accepted) = &report.accepted {
        let final_result = (|| {
            let rows = proposal_rows(&baseline_rows, &selected, &accepted.increments)?;
            motion_guard(&rows, time, &selected)?;
            let frame = g.evaluate(&mut holder, &plan, &rows)?;
            let (canonical_comparison, native_comparison) =
                checked_comparison(&plan, &baseline, &frame)?;
            if !gaps.is_empty() {
                for (before, after) in [
                    (&baseline.canonical, &frame.canonical),
                    (&baseline.native, &frame.native),
                ] {
                    let objective = |points: &BTreeMap<usize, [f64; 3]>| {
                        gaps.iter().try_fold(0_f64, |sum, gap| {
                            let residual = (norm(edge_value(points, gap.endpoints)?)
                                - gap.target_max_gap_m)
                                .max(0.);
                            Ok::<_, PoseProposalError>(sum + gap.weight * residual * residual)
                        })
                    };
                    let before = objective(before)?;
                    let after = objective(after)?;
                    if !before.is_finite()
                        || !after.is_finite()
                        || before - after < policy.min_objective_improvement.max(1e-12)
                    {
                        return Err(PoseProposalError::SurfaceWorsened);
                    }
                }
            }
            if let Some((review, choices, contact)) = &contact_context {
                locked_geometry_guard(&g, contact, &review.request, &baseline, &frame)?;
                for (before, points) in [
                    (&review.canonical, &frame.canonical),
                    (&review.native, &frame.native),
                ] {
                    let after = contact_measure(contact, &review.request, points)?;
                    let (a, b) = contact_values_guard(before, &after, choices)?;
                    if a - b < policy.min_objective_improvement.max(1e-12) {
                        return Err(PoseProposalError::SurfaceWorsened);
                    }
                }
            }
            if let Some((review, choices, slots)) = &shell_context {
                locked_geometry_guard_slots(
                    &g,
                    slots,
                    &review.request.locked_positions,
                    &baseline,
                    &frame,
                )?;
                for (points, native) in [(&frame.canonical, false), (&frame.native, true)] {
                    let (a, b) = shell_guard(review, choices, points, native)?;
                    if a - b < policy.min_objective_improvement.max(1e-12) {
                        return Err(PoseProposalError::SurfaceWorsened);
                    }
                }
            }
            Ok(PrivateFrameCandidate {
                rows,
                canonical_comparison,
                native_comparison,
                max_native_point_error_m: frame.max_error,
            })
        })();
        evaluated_frames += 1;
        match final_result {
            Ok(rows) => Some(rows),
            Err(e) => {
                final_refusal = Some(e);
                None
            }
        }
    } else {
        None
    };
    Ok(SurfacePoseProposal {
        scope: reviewed.scope.clone(),
        report,
        candidate,
        final_refusal,
        evaluated_frames,
        trial_refusals,
    })
}

/// A bounded qualification at every existing key time plus one midpoint of
/// every consecutive distinct key interval (including clip endpoints). This
/// is evidence at sampled times, not a continuous-time collision proof.
const MAX_CLIP_REFINEMENT_FRAMES: usize = 8;
const MAX_CLIP_VALIDATION_SAMPLES: usize = 4096;
const EDGE_RESIDUAL_EPS: f64 = 1e-8;

#[derive(Clone, Debug)]
pub struct ClipFrameSelection {
    pub review: SurfaceFrameReview,
    pub joints: Vec<JointChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipRefinementError {
    InvalidSelection,
    OverBudget,
    FrameRefusal {
        time_bits: u64,
        reason: PoseProposalError,
    },
    FrameNotAccepted {
        time_bits: u64,
    },
    CandidateValidation,
    MotionLimits,
    SurfaceWorsened {
        time_bits: u64,
    },
    NoMeasurableImprovement,
}

#[derive(Clone, Debug)]
pub struct ClipSurfaceReport {
    pub edited_keys: usize,
    pub accepted_frames: usize,
    pub validated_samples: usize,
    pub canonical_surface_before: f64,
    pub canonical_surface_after: f64,
    pub native_surface_before: f64,
    pub native_surface_after: f64,
    pub max_native_point_error_m: f64,
}

/// The bake is deliberately private. Consumers can inspect the candidate
/// through this preview sampling interface but cannot pass it to exporters.
pub struct PrivateClipRefinement {
    bake: RetargetBake,
    pub report: ClipSurfaceReport,
}
impl PrivateClipRefinement {
    pub fn sample(&self, time: f64) -> Result<Vec<EvaluatedValue>, String> {
        self.bake.sample(time)
    }
}

fn clip_schedule(
    clip: &m2m_glb_animation_export::PreparedClip,
) -> Result<Vec<f64>, ClipRefinementError> {
    let duration = clip.duration_seconds;
    if !duration.is_finite() || duration < 0. {
        return Err(ClipRefinementError::CandidateValidation);
    }
    let mut keys = BTreeSet::from([
        0_u64,
        if duration == 0. {
            0
        } else {
            duration.to_bits()
        },
    ]);
    for t in &clip.tracks {
        for &time in &t.times {
            let time = f64::from(time);
            if !time.is_finite() || time < 0. {
                return Err(ClipRefinementError::CandidateValidation);
            }
            // Clock-domain endpoint may differ from stored f32 key by
            // rounding. Validate the actual sampleable endpoint, never
            // invent an editable key at that clamped time.
            let clamped = time.min(duration);
            keys.insert(if clamped == 0. { 0 } else { clamped.to_bits() });
            if keys.len() > MAX_CLIP_VALIDATION_SAMPLES {
                return Err(ClipRefinementError::OverBudget);
            }
        }
    }
    let exact = keys.into_iter().map(f64::from_bits).collect::<Vec<_>>();
    let mut times = Vec::new();
    for pair in exact.windows(2) {
        times.push(pair[0]);
        let mid = pair[0] + (pair[1] - pair[0]) / 2.;
        if mid > pair[0] && mid < pair[1] {
            times.push(mid);
        }
    }
    times.push(duration);
    if times.len() > MAX_CLIP_VALIDATION_SAMPLES {
        return Err(ClipRefinementError::OverBudget);
    }
    Ok(times)
}

fn exact_rotation_key(
    bake: &RetargetBake,
    bone: &str,
    time: f64,
) -> Result<(usize, usize), ClipRefinementError> {
    let (track, t) = bake
        .clip
        .tracks
        .iter()
        .enumerate()
        .find(|(_, t)| t.bone_id == bone && t.property == AnimationProperty::Quaternion)
        .ok_or(ClipRefinementError::InvalidSelection)?;
    if t.mode != Interpolation::Slerp
        || !time.is_finite()
        || time < 0.
        || time > bake.clip.duration_seconds
    {
        return Err(ClipRefinementError::InvalidSelection);
    }
    let key = t
        .times
        .iter()
        .position(|&x| f64::from(x).to_bits() == time.to_bits())
        .ok_or(ClipRefinementError::InvalidSelection)?;
    Ok((track, key))
}

fn full_motion_guard(
    owner: &NativeRetarget,
    candidate: &RetargetBake,
) -> Result<(), ClipRefinementError> {
    let policies = owner
        .motion_limits()
        .map_err(|_| ClipRefinementError::MotionLimits)?;
    let rest = owner
        .trusted
        .bind_rest
        .as_ref()
        .ok_or(ClipRefinementError::MotionLimits)?;
    for selection in policies {
        let bone = owner
            .trusted
            .bones
            .iter()
            .find(|b| b.id == selection.bone_id)
            .ok_or(ClipRefinementError::MotionLimits)?;
        let track = candidate
            .clip
            .tracks
            .iter()
            .find(|t| t.bone_id == bone.id && t.property == AnimationProperty::Quaternion)
            .ok_or(ClipRefinementError::MotionLimits)?;
        if track.mode != Interpolation::Slerp
            || track.times.len().checked_mul(4) != Some(track.values.len())
        {
            return Err(ClipRefinementError::MotionLimits);
        }
        let keys = track
            .times
            .iter()
            .zip(track.values.as_chunks::<4>().0)
            .map(|(&time, q)| RotationKey {
                time_seconds: f64::from(time),
                local_xyzw: std::array::from_fn(|i| f64::from(q[i])),
            })
            .collect::<Vec<_>>();
        let q = rest
            .get(usize::from(bone.index))
            .ok_or(ClipRefinementError::MotionLimits)?
            .quaternion;
        let m = observe(q, &keys).map_err(|_| ClipRefinementError::MotionLimits)?;
        let limits = selection.limits;
        if limits
            .max_excursion_rad
            .is_some_and(|cap| m.max_excursion_rad > cap + ANGLE_EPS_RAD)
            || limits.max_speed_rad_per_second.is_some_and(|cap| {
                m.max_speed_rad_per_second
                    .is_none_or(|v| v > cap + SPEED_EPS_RAD_S.max(cap * 1e-5))
            })
        {
            return Err(ClipRefinementError::MotionLimits);
        }
    }
    Ok(())
}

fn surface_objectives(
    before: &BTreeMap<usize, [f64; 3]>,
    after: &BTreeMap<usize, [f64; 3]>,
    reviewed: &[ReviewedEdgeRange],
    choices: &[EdgeChoice],
) -> Result<(f64, f64), PoseProposalError> {
    let mut objective = (0., 0.);
    for r in reviewed {
        let choice = choices
            .iter()
            .find(|e| e.edge == r.edge)
            .ok_or(PoseProposalError::InvalidSelection)?;
        let a = edge_log(before, r.edge, r.reference_world_length)?;
        let b = edge_log(after, r.edge, r.reference_world_length)?;
        if let Some(h) = choice.hard_range {
            if a < h.min || a > h.max || b < h.min || b > h.max {
                return Err(PoseProposalError::SurfaceWorsened);
            }
        }
        let residual =
            |v: f64| (v - v.clamp(r.authored_log_range.min, r.authored_log_range.max)).abs();
        let (a, b) = (residual(a), residual(b));
        let allowed = match choice.role {
            MetricRole::Fit => EDGE_RESIDUAL_EPS,
            MetricRole::HeldOut {
                max_residual_increase,
            } => max_residual_increase.min(EDGE_RESIDUAL_EPS),
        };
        // Full patch is deliberately stricter than single-frame aggregate:
        // no local fit or held-out residual may regress beyond numeric noise.
        if b > a + allowed {
            return Err(PoseProposalError::SurfaceWorsened);
        }
        if matches!(choice.role, MetricRole::Fit) {
            objective.0 += choice.weight * a * a;
            objective.1 += choice.weight * b * b;
        }
    }
    if !objective.0.is_finite()
        || !objective.1.is_finite()
        || objective.1 > objective.0 + EDGE_RESIDUAL_EPS * EDGE_RESIDUAL_EPS
    {
        return Err(PoseProposalError::SurfaceWorsened);
    }
    Ok(objective)
}

/// All-or-nothing private key patch. Every explicit frame is independently
/// re-reviewed against the unchanged baseline and must accept its nonlinear
/// proposal. Combined changes are then rechecked in actual sampled poses,
/// not just proposal rows: overlapping intervals and jointly edited adjacent
/// keys can otherwise violate limits or surface quality. No automatic edits.
pub fn propose_surface_clip(
    owner: &NativeRetarget,
    bake: &RetargetBake,
    frames: &[ClipFrameSelection],
    edges: &[EdgeChoice],
    policy: RefinementPolicy,
) -> Result<PrivateClipRefinement, ClipRefinementError> {
    if frames.is_empty() || frames.len() > MAX_CLIP_REFINEMENT_FRAMES {
        return Err(ClipRefinementError::InvalidSelection);
    }
    let review = &frames[0].review;
    if review.edges.is_empty()
        || edges.len() != review.edges.len()
        || !edges
            .iter()
            .any(|e| matches!(e.role, MetricRole::HeldOut { .. }))
        || !edges.iter().any(|e| matches!(e.role, MetricRole::Fit))
        || !policy.min_objective_improvement.is_finite()
        || policy.min_objective_improvement <= 0.
    {
        return Err(ClipRefinementError::InvalidSelection);
    }
    let mut frame_times = BTreeSet::new();
    let mut selected_tracks = BTreeSet::new();
    let mut replacements = Vec::new();
    let times = clip_schedule(&bake.clip)?;
    let checked_edges = review.edges.iter().map(|r| r.edge).collect::<Vec<_>>();
    let typed = |time_bits, reason| ClipRefinementError::FrameRefusal { time_bits, reason };
    let geom = Geometry::open(owner, &review.scope.source)
        .map_err(|e| typed(review.scope.time_bits, e))?;
    let plan = geom
        .plan(&checked_edges)
        .map_err(|e| typed(review.scope.time_bits, e))?;
    let observed_work = frames
        .iter()
        .try_fold(0usize, |total, f| {
            let n = f
                .review
                .authored_sample_count
                .checked_mul(checked_edges.len().checked_mul(2)?)?
                .checked_mul(2)?;
            total.checked_add(n)
        })
        .ok_or(ClipRefinementError::OverBudget)?;
    let frame_work = times
        .len()
        .checked_add(
            frames
                .len()
                .checked_mul(policy.max_trials.saturating_add(5))
                .ok_or(ClipRefinementError::OverBudget)?,
        )
        .and_then(|n| n.checked_mul(plan.required_points.len()))
        .and_then(|n| n.checked_mul(4))
        .and_then(|n| n.checked_add(observed_work))
        .ok_or(ClipRefinementError::OverBudget)?;
    if frame_work > MAX_DEFORMATIONS {
        return Err(ClipRefinementError::OverBudget);
    }
    for f in frames {
        let r = &f.review;
        let bits = r.scope.time_bits;
        let time = f64::from_bits(bits);
        if r.scope.source != review.scope.source
            || r.scope.target_fingerprint != review.scope.target_fingerprint
            || r.scope.mapping_sha256 != review.scope.mapping_sha256
            || r.edges != review.edges
            || r.authored_take_indices != review.authored_take_indices
            || !frame_times.insert(bits)
            || f.joints.is_empty()
        {
            return Err(ClipRefinementError::InvalidSelection);
        }
        let keys = f
            .joints
            .iter()
            .map(|j| exact_rotation_key(bake, &j.bone_id, time))
            .collect::<Result<Vec<_>, _>>()?;
        let proposal = propose_surface_frame(owner, bake, r, &f.joints, edges, policy)
            .map_err(|e| typed(bits, e))?;
        let accepted = proposal.candidate.ok_or_else(|| {
            proposal.final_refusal.map_or(
                ClipRefinementError::FrameNotAccepted { time_bits: bits },
                |reason| typed(bits, reason),
            )
        })?;
        let baseline = bake
            .sample(time)
            .map_err(|_| ClipRefinementError::CandidateValidation)?;
        let prior = replacements.len();
        for (j, (track, key)) in f.joints.iter().zip(keys) {
            selected_tracks.insert(j.bone_id.clone());
            let get = |rows: &[EvaluatedValue]| {
                rows.iter().position(|v| {
                    v.bone_id == j.bone_id && v.property == AnimationProperty::Quaternion
                })
            };
            let index = get(&baseline).ok_or(ClipRefinementError::CandidateValidation)?;
            if get(&accepted.rows) != Some(index) {
                return Err(ClipRefinementError::CandidateValidation);
            }
            let a = &baseline[index].values;
            let b = &accepted.rows[index].values;
            if a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits()) {
                continue;
            }
            if b.len() != 4
                || b.iter()
                    .any(|&v| f64::from(v as f32).to_bits() != v.to_bits())
            {
                return Err(ClipRefinementError::CandidateValidation);
            }
            replacements.push((track, key, std::array::from_fn(|i| b[i] as f32)));
        }
        if replacements.len() == prior {
            return Err(ClipRefinementError::FrameNotAccepted { time_bits: bits });
        }
    }
    let candidate = bake
        .private_rotation_candidate(&replacements)
        .map_err(|_| ClipRefinementError::CandidateValidation)?;
    full_motion_guard(owner, &candidate)?;
    let mut holder = palette_holder(&owner.target);
    let mut report = ClipSurfaceReport {
        edited_keys: replacements.len(),
        accepted_frames: frames.len(),
        validated_samples: 0,
        canonical_surface_before: 0.,
        canonical_surface_after: 0.,
        native_surface_before: 0.,
        native_surface_after: 0.,
        max_native_point_error_m: 0.,
    };
    for &time in &times {
        let bits = time.to_bits();
        let old = bake
            .sample(time)
            .map_err(|_| ClipRefinementError::CandidateValidation)?;
        let new = candidate
            .sample(time)
            .map_err(|_| ClipRefinementError::CandidateValidation)?;
        if old.len() != new.len()
            || old.iter().zip(&new).any(|(a, b)| {
                a.index != b.index
                    || a.bone_id != b.bone_id
                    || a.property != b.property
                    || a.values.len() != b.values.len()
                    || ((!selected_tracks.contains(&a.bone_id)
                        || a.property != AnimationProperty::Quaternion)
                        && a.values
                            .iter()
                            .zip(&b.values)
                            .any(|(a, b)| a.to_bits() != b.to_bits()))
            })
        {
            return Err(ClipRefinementError::CandidateValidation);
        }
        let before = geom
            .evaluate(&mut holder, &plan, &old)
            .map_err(|e| typed(bits, e))?;
        let after = geom
            .evaluate(&mut holder, &plan, &new)
            .map_err(|e| typed(bits, e))?;
        checked_comparison(&plan, &before, &after).map_err(|e| typed(bits, e))?;
        let (a, b) = surface_objectives(&before.canonical, &after.canonical, &review.edges, edges)
            .map_err(|_| ClipRefinementError::SurfaceWorsened { time_bits: bits })?;
        let (c, d) = surface_objectives(&before.native, &after.native, &review.edges, edges)
            .map_err(|_| ClipRefinementError::SurfaceWorsened { time_bits: bits })?;
        report.canonical_surface_before += a;
        report.canonical_surface_after += b;
        report.native_surface_before += c;
        report.native_surface_after += d;
        report.max_native_point_error_m = report
            .max_native_point_error_m
            .max(before.max_error)
            .max(after.max_error);
        report.validated_samples += 1;
    }
    let epsilon = policy
        .min_objective_improvement
        .max(EDGE_RESIDUAL_EPS * EDGE_RESIDUAL_EPS);
    for (a, b) in [
        (
            report.canonical_surface_before,
            report.canonical_surface_after,
        ),
        (report.native_surface_before, report.native_surface_after),
    ] {
        if !a.is_finite() || !b.is_finite() || a - b < epsilon {
            return Err(ClipRefinementError::NoMeasurableImprovement);
        }
    }
    Ok(PrivateClipRefinement {
        bake: candidate,
        report,
    })
}

#[path = "retarget_reviewed_articulation.rs"]
pub mod articulation;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quasi_rigid_shell_uses_rest_distances_and_independent_heldout_guard() {
        let review = ShellFrameReview {
            scope: PoseFrameScope {
                source: SeamScope {
                    source_sha256: "fixture".into(),
                    node: 0,
                    binding: 0,
                    mesh: 0,
                    primitive: 0,
                    mesh_primitive: 0,
                },
                target_fingerprint: "fixture".into(),
                mapping_sha256: "fixture".into(),
                frame_sha256: "fixture".into(),
                time_bits: 0,
            },
            request: ShellRequest {
                shell_faces: vec![0],
                compliant_faces: vec![1],
                pairs: vec![[0, 1], [0, 2]],
                locked_bone_ids: vec!["foot".into()],
                locked_positions: vec![3],
            },
            pairs: vec![
                ShellPairReview {
                    pair: [0, 1],
                    rest_length_m: 1.,
                    canonical_log_strain: 1.2_f64.ln(),
                    native_log_strain: 1.2_f64.ln(),
                },
                ShellPairReview {
                    pair: [0, 2],
                    rest_length_m: 1.,
                    canonical_log_strain: 0.,
                    native_log_strain: 0.,
                },
            ],
        };
        let choices = [
            ShellPairChoice {
                pair: [0, 1],
                relative_tolerance: 0.02,
                role: MetricRole::Fit,
                weight: 1.,
            },
            ShellPairChoice {
                pair: [0, 2],
                relative_tolerance: 0.02,
                role: MetricRole::HeldOut {
                    max_residual_increase: 0.,
                },
                weight: 0.,
            },
        ];
        let poses = |x, y| BTreeMap::from([(0, [0., 0., 0.]), (1, [x, 0., 0.]), (2, [0., y, 0.])]);
        let (a, b) = shell_guard(&review, &choices, &poses(1.05, 1.), false).unwrap();
        assert!(b < a);
        assert_eq!(
            shell_guard(&review, &choices, &poses(1., 1.15), false),
            Err(PoseProposalError::SurfaceWorsened)
        );
    }

    #[test]
    fn clip_schedule_uses_all_keys_and_intervals_not_only_selected_track() {
        use m2m_glb_animation_export::{PreparedClip, PreparedTrack};
        let track = |times| PreparedTrack {
            bone_id: "r:bone:000".into(),
            property: AnimationProperty::Position,
            mode: Interpolation::Linear,
            times,
            values: vec![],
        };
        let clip = PreparedClip {
            rig: m2m_document::AnimationRig {
                identifier: "r".into(),
                fingerprint: "a".repeat(64),
            },
            name: "witness".into(),
            duration_seconds: 1.,
            tracks: vec![track(vec![0., 0.5, 1.]), track(vec![-0., 0.25, 1.])],
        };
        assert_eq!(
            clip_schedule(&clip).unwrap(),
            vec![0., 0.125, 0.25, 0.375, 0.5, 0.75, 1.]
        );
    }

    #[test]
    fn full_clip_surface_refuses_midpoint_regression_even_with_large_fit_gain() {
        let points = |x, y| BTreeMap::from([(0, [0., 0., 0.]), (1, [x, 0., 0.]), (2, [0., y, 0.])]);
        let ranges = [[0, 1], [0, 2]].map(|edge| ReviewedEdgeRange {
            edge,
            reference_world_length: 1.,
            authored_log_range: Range { min: 0., max: 0. },
        });
        let edges = [
            EdgeChoice {
                edge: [0, 1],
                role: MetricRole::Fit,
                weight: 1.,
                hard_range: None,
            },
            EdgeChoice {
                edge: [0, 2],
                role: MetricRole::HeldOut {
                    max_residual_increase: 0.,
                },
                weight: 0.,
                hard_range: None,
            },
        ];
        let before = points(2., 1.1);
        assert!(surface_objectives(&before, &points(1.5, 1.1), &ranges, &edges).is_ok());
        assert_eq!(
            surface_objectives(&before, &points(1., 1.2), &ranges, &edges),
            Err(PoseProposalError::SurfaceWorsened)
        );
        assert_eq!(
            surface_objectives(&before, &points(2.2, 1.0), &ranges, &edges),
            Err(PoseProposalError::SurfaceWorsened)
        );
    }

}
