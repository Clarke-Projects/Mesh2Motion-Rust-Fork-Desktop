//! Explicit reviewed branch staging, never discovery, weighting or binding.
//! Translation-only children retain the selected donor linear frame. Existing
//! dense IDs and palette slots remain in place; only new IDs are appended.
use crate::{
    Affine64, BindEvidence, Limits, Node, NodeId, SceneError, Skin, SkinId, ValidatedScene,
};
use std::collections::BTreeSet;

const MAX_NEW_JOINTS: usize = 32;
const MAX_PALETTE: usize = 4096;
const ROUNDING: f64 = 128. * f64::EPSILON;

#[derive(Debug, Clone)]
pub enum ReviewedBranchTarget {
    ExistingSkin {
        skin: SkinId,
        /// Identity and order reviewed before this edit, not inferred names.
        expected_joints: Vec<NodeId>,
    },
    /// A geometry-only scene can explicitly designate existing transform nodes
    /// as an unbound seed hierarchy. No weights, binding or inverse bind is
    /// fabricated for it. A later owner-controlled binding is separate.
    UnboundSeed {
        name: String,
        root: NodeId,
        reviewed_joints: Vec<NodeId>,
    },
}

#[derive(Debug, Clone)]
pub struct ReviewedBranchPoint {
    pub name: String,
    /// Exact reviewed absolute world position. First starts at chosen parent.
    pub world_position: [f64; 3],
}

#[derive(Debug, Clone)]
pub struct ReviewedBranchRequest {
    /// Owner-supplied snapshot revision; caller must also compare it before
    /// publishing the returned candidate. Source hash alone isn't a revision.
    pub expected_revision: u64,
    pub expected_source_sha256: Option<[u8; 32]>,
    pub expected_node_count: usize,
    pub expected_skin_count: usize,
    pub expected_binding_count: usize,
    pub target: ReviewedBranchTarget,
    pub parent: NodeId,
    pub expected_parent_slot: usize,
    pub expected_parent_name: String,
    pub expected_parent_world: Affine64,
    /// Explicit nonnegative minimum. Zero still rejects zero-length segments.
    pub minimum_segment_length: f64,
    pub chain: Vec<ReviewedBranchPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewedBranchError {
    StaleReview,
    ResourceLimit,
    UnknownSkin,
    UnknownParent,
    ParentNotInPalette,
    AmbiguousParent,
    InvalidSeed,
    UnsupportedBinding,
    InvalidName { chain_index: usize },
    InvalidMinimumSegment,
    NonFinitePoint { chain_index: usize },
    ZeroOrShortSegment { chain_index: usize },
    SingularParent { chain_index: usize },
    UnrepresentablePoint { chain_index: usize },
    BindPreservationFailed { chain_index: usize },
    Validation(SceneError),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppendedBranchJoint {
    pub node: NodeId,
    pub joint_slot: usize,
    pub parent: NodeId,
    pub local_translation: [f64; 3],
    pub world_position: [f64; 3],
    /// Present only when actual source skin inverse-bind evidence existed.
    pub inverse_bind: Option<Affine64>,
}

#[derive(Debug, Clone)]
pub struct ReviewedBranchPreview {
    pub scene: ValidatedScene,
    pub source_revision: u64,
    pub skin: SkinId,
    pub prior_joint_count: usize,
    pub appended: Vec<AppendedBranchJoint>,
    /// This describes only pre-existing source mesh bindings. No new joint
    /// has any weight assignment; no new binding is created by this plan.
    pub preexisting_binding_count: usize,
    pub max_local_bind_residual: f64,
}

fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.trim() == name
        && !name.chars().any(char::is_control)
}
fn origin(world: Affine64) -> [f64; 3] {
    [world.0[9], world.0[10], world.0[11]]
}
fn finite(p: [f64; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let v: [f64; 3] = std::array::from_fn(|i| a[i] - b[i]);
    v[0].hypot(v[1]).hypot(v[2])
}
fn close(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= ROUNDING * a.abs().max(b.abs()).max(1.)
}
fn affine_close(a: Affine64, b: Affine64) -> bool {
    a.0.iter().zip(b.0).all(|(&x, y)| close(x, y))
}
fn exact_affine(a: Affine64, b: Affine64) -> bool {
    a.0.map(f64::to_bits) == b.0.map(f64::to_bits)
}

/// Stage a detached scene from one explicitly reviewed chain. The old
/// palette, nodes, old influences, meshes, UVs/materials/textures and clips
/// are cloned without modification. No new vertices or influences are made.
/// The existing skin must use ordinary source inverse-bind evidence; explicit
/// world and nonordinary skin modes deliberately fail closed.
pub fn preview_reviewed_branch(
    scene: &ValidatedScene,
    current_revision: u64,
    request: &ReviewedBranchRequest,
    limits: &Limits,
) -> Result<ReviewedBranchPreview, ReviewedBranchError> {
    use ReviewedBranchError::*;
    let src = scene.scene();
    if request.expected_revision != current_revision
        || request.expected_source_sha256 != src.source.content_sha256
        || request.expected_node_count != src.nodes.len()
        || request.expected_skin_count != src.skins.len()
        || request.expected_binding_count != src.bindings.len()
    {
        return Err(StaleReview);
    }
    if request.chain.is_empty()
        || request.chain.len() > MAX_NEW_JOINTS
        || src
            .nodes
            .len()
            .checked_add(request.chain.len())
            .is_none_or(|n| n > limits.nodes || u32::try_from(n).is_err())
    {
        return Err(ResourceLimit);
    }
    if !request.minimum_segment_length.is_finite() || request.minimum_segment_length < 0. {
        return Err(InvalidMinimumSegment);
    }
    let parent = src.nodes.get(request.parent.index()).ok_or(UnknownParent)?;
    let parent_world = scene.world(request.parent).ok_or(UnknownParent)?;
    if parent.name != request.expected_parent_name
        || !exact_affine(parent_world, request.expected_parent_world)
    {
        return Err(StaleReview);
    }
    // A transform node that carries mesh geometry is not silently designated
    // as a new joint. Choose an explicit current bone instead.
    if parent.instance.is_some() {
        return Err(AmbiguousParent);
    }
    let (skin_id, joints, old_palette, seed) = match &request.target {
        ReviewedBranchTarget::ExistingSkin {
            skin,
            expected_joints,
        } => {
            let selected = src.skins.get(skin.index()).ok_or(UnknownSkin)?;
            if &selected.joints != expected_joints {
                return Err(StaleReview);
            }
            if src
                .skins
                .iter()
                .enumerate()
                .any(|(i, s)| i != skin.index() && s.joints.contains(&request.parent))
            {
                return Err(AmbiguousParent);
            }
            (
                *skin,
                selected.joints.as_slice(),
                selected.inverse_bind_palette.as_deref(),
                None,
            )
        }
        ReviewedBranchTarget::UnboundSeed {
            name,
            root,
            reviewed_joints,
        } => {
            if !src.skins.is_empty()
                || !src.bindings.is_empty()
                || !name_ok(name)
                || reviewed_joints.is_empty()
            {
                return Err(InvalidSeed);
            }
            let set: BTreeSet<_> = reviewed_joints.iter().copied().collect();
            if set.len() != reviewed_joints.len() || !set.contains(root) {
                return Err(InvalidSeed);
            }
            for &id in reviewed_joints {
                let n = src.nodes.get(id.index()).ok_or(InvalidSeed)?;
                if n.instance.is_some()
                    || (id != *root && !n.parent.is_some_and(|p| set.contains(&p)))
                    || (id == *root && n.parent.is_some_and(|p| set.contains(&p)))
                {
                    return Err(InvalidSeed);
                }
            }
            // ValidatedScene already excludes cycles. Each non-root direct
            // parent is in the reviewed set; hence every joint reaches root.
            (
                SkinId::new(0),
                reviewed_joints.as_slice(),
                None,
                Some((name.as_str(), *root)),
            )
        }
    };
    if joints
        .len()
        .checked_add(request.chain.len())
        .is_none_or(|n| n > MAX_PALETTE)
    {
        return Err(ResourceLimit);
    }
    if !joints.contains(&request.parent) {
        return Err(ParentNotInPalette);
    }
    if joints.get(request.expected_parent_slot) != Some(&request.parent) {
        return Err(StaleReview);
    }
    let mut existing_names = BTreeSet::new();
    for &id in joints {
        let name = src.nodes.get(id.index()).ok_or(InvalidSeed)?.name.as_str();
        // Current authored editor uses exact unique joint names. Do not
        // select or rename ambiguous old joints to make a plan appear valid.
        if name.is_empty() || !existing_names.insert(name) {
            return Err(AmbiguousParent);
        }
    }
    let bindings = src.bindings.iter().filter(|b| b.skin == skin_id);
    let mut bound_count = 0;
    for b in bindings {
        if !b.deformation.is_linear_normalized()
            || !matches!(b.evidence, BindEvidence::SkinInverseBindPalette)
            || old_palette.is_none()
        {
            return Err(UnsupportedBinding);
        }
        bound_count += 1;
    }
    let donor_ibm = old_palette.map(|palette| palette[request.expected_parent_slot]);
    let mut all_names = src
        .nodes
        .iter()
        .map(|n| n.name.as_str())
        .collect::<BTreeSet<_>>();
    let mut appended = Vec::with_capacity(request.chain.len());
    let mut nodes = Vec::with_capacity(request.chain.len());
    let mut prior_id = request.parent;
    let mut prior_world = parent_world;
    let mut cumulative = [0.; 3];
    let mut max_residual = 0f64;
    for (i, p) in request.chain.iter().enumerate() {
        if !name_ok(&p.name) || !all_names.insert(&p.name) {
            return Err(InvalidName { chain_index: i });
        }
        if !finite(p.world_position) {
            return Err(NonFinitePoint { chain_index: i });
        }
        let length = distance(origin(prior_world), p.world_position);
        if !length.is_finite() {
            return Err(NonFinitePoint { chain_index: i });
        }
        if length <= request.minimum_segment_length {
            return Err(ZeroOrShortSegment { chain_index: i });
        }
        let local = prior_world
            .inverse()
            .ok_or(SingularParent { chain_index: i })?
            .transform_point(p.world_position);
        if !finite(local) || local == [0.; 3] {
            return Err(UnrepresentablePoint { chain_index: i });
        }
        let world = prior_world.compose(Affine64::translation(local));
        let actual = origin(world);
        let actual_length = distance(origin(prior_world), actual);
        if !world.finite()
            || !actual_length.is_finite()
            || actual_length <= request.minimum_segment_length
            || !actual
                .iter()
                .zip(p.world_position)
                .all(|(&a, b)| close(a, b))
        {
            return Err(UnrepresentablePoint { chain_index: i });
        }
        for (sum, offset) in cumulative.iter_mut().zip(local) {
            *sum += offset;
        }
        if !finite(cumulative)
            || !affine_close(
                parent_world.compose(Affine64::translation(cumulative)),
                world,
            )
        {
            return Err(UnrepresentablePoint { chain_index: i });
        }
        // Same donor-local algebra as distal_append. No new bind pose claim:
        // for every original pose P, P*T*T^-1*B = P*B.
        let inverse_bind = if let Some(donor) = donor_ibm {
            let ibm = Affine64::translation(cumulative.map(|v| -v)).compose(donor);
            let restored = Affine64::translation(cumulative).compose(ibm);
            if ibm.inverse().is_none() || !affine_close(restored, donor) {
                return Err(BindPreservationFailed { chain_index: i });
            }
            max_residual = max_residual.max(restored.max_abs_difference(donor));
            Some(ibm)
        } else {
            None
        };
        let node = NodeId::new((src.nodes.len() + i) as u32);
        nodes.push(Node {
            name: p.name.clone(),
            source_id: None,
            parent: Some(prior_id),
            local: Affine64::translation(local),
            instance: None,
        });
        appended.push(AppendedBranchJoint {
            node,
            joint_slot: joints.len() + i,
            parent: prior_id,
            local_translation: local,
            world_position: actual,
            inverse_bind,
        });
        prior_id = node;
        prior_world = world;
    }
    // Clone only after all branch evidence and numeric preflight succeeded.
    let mut candidate = src.clone();
    if let Some((name, root)) = seed {
        candidate.skins.push(Skin {
            name: name.into(),
            joints: joints.to_vec(),
            skeleton_root: Some(root),
            inverse_bind_palette: None,
        });
    }
    candidate.nodes.extend(nodes);
    let target = &mut candidate.skins[skin_id.index()];
    target.joints.extend(appended.iter().map(|j| j.node));
    if let Some(palette) = &mut target.inverse_bind_palette {
        for (i, j) in appended.iter().enumerate() {
            palette.push(
                j.inverse_bind
                    .ok_or(BindPreservationFailed { chain_index: i })?,
            );
        }
    }
    let validated = candidate.validate(limits).map_err(Validation)?;
    // Static old-world evidence: existing graph and local transforms never
    // changed, and complete scene validation reconstructs their exact worlds.
    for i in 0..src.nodes.len() {
        let id = NodeId::new(i as u32);
        let before = scene.world(id).ok_or(StaleReview)?;
        let after = validated.world(id).ok_or(StaleReview)?;
        if !exact_affine(before, after) {
            return Err(StaleReview);
        }
    }
    Ok(ReviewedBranchPreview {
        scene: validated,
        source_revision: current_revision,
        skin: skin_id,
        prior_joint_count: joints.len(),
        appended,
        preexisting_binding_count: bound_count,
        max_local_bind_residual: max_residual,
    })
}
