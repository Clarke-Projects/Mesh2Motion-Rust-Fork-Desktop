//! Detached exact ordered WeightSmoother candidate; no scene or input mutation.
use crate::{
    bone_classifier::{BoneClassificationInput, BoneClassifier},
    smoother_position_groups, smoother_vertex_adjacency, AdjacencyBudget, AdjacencyError,
    SkinVertex, SmootherGroupingError, SmootherPositionGroups, Triangles,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmootherBone<'a> {
    pub name: &'a str,
    /// Direct parent in supplied catalog. An external Bone parent is None
    /// with has_bone_parent=true; no invented ancestry.
    pub parent: Option<usize>,
    pub has_bone_parent: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmootherBoundaryKind {
    Torso,
    Limb,
    Extremity,
    Standard,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmootherBoundaryPair {
    pub vertex_a: usize,
    pub vertex_b: usize,
    pub bone_a: u32,
    pub bone_b: u32,
    pub kind: SmootherBoundaryKind,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmootherBudget {
    pub adjacency: AdjacencyBudget,
    /// Counts adjacency inspection and every actual coincident-row write.
    pub max_operations: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmootherError {
    BoneCount,
    ParentTopology,
    Shape,
    InvalidJoint { vertex: usize, slot: usize },
    InvalidWeight { vertex: usize, slot: usize },
    NoInfluence { vertex: usize },
    Adjacency(AdjacencyError),
    Grouping(SmootherGroupingError),
    OperationBudget,
    Allocation,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SmootherResult {
    pub rows: Vec<SkinVertex>,
    pub pairs: Vec<SmootherBoundaryPair>,
}
fn allocate<T: Clone>(count: usize, value: T) -> Result<Vec<T>, SmootherError> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(count)
        .map_err(|_| SmootherError::Allocation)?;
    result.resize(count, value);
    Ok(result)
}
fn spend(remaining: &mut usize, amount: usize) -> Result<(), SmootherError> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or(SmootherError::OperationBudget)?;
    Ok(())
}
fn validate(rows: &[SkinVertex], bones: &[SmootherBone<'_>]) -> Result<(), SmootherError> {
    use SmootherError::*;
    if !(1..=65536).contains(&bones.len()) {
        return Err(BoneCount);
    }
    for bone in bones {
        if bone
            .parent
            .is_some_and(|p| p >= bones.len() || !bone.has_bone_parent)
        {
            return Err(ParentTopology);
        }
    }
    let mut states = allocate(bones.len(), 0u8)?;
    for start in 0..bones.len() {
        let mut current = Some(start);
        while let Some(i) = current {
            if states[i] == 1 {
                return Err(ParentTopology);
            }
            if states[i] == 2 {
                break;
            }
            states[i] = 1;
            current = bones[i].parent;
        }
        let mut current = Some(start);
        while let Some(i) = current {
            if states[i] != 1 {
                break;
            }
            states[i] = 2;
            current = bones[i].parent;
        }
    }
    for (vertex, row) in rows.iter().enumerate() {
        for slot in 0..4 {
            if row.joints[slot] as usize >= bones.len() {
                return Err(InvalidJoint { vertex, slot });
            }
            if !row.weights[slot].is_finite() || !(0.0..=1.0).contains(&row.weights[slot]) {
                return Err(InvalidWeight { vertex, slot });
            }
        }
        if row.weights.iter().all(|&weight| weight == 0.0) {
            return Err(NoInfluence { vertex });
        }
    }
    Ok(())
}
fn discover(
    rows: &[SkinVertex],
    adjacency: &[Vec<u32>],
    classifier: &BoneClassifier,
    remaining: &mut usize,
) -> Result<Vec<SmootherBoundaryPair>, SmootherError> {
    let mut pairs = Vec::new();
    // Private adjacency is symmetric and unique. Ascending outer vertex order
    // means the unordered visited pair is first seen at smaller endpoint.
    // A skipped initial non-rigid endpoint cannot become eligible in this
    // immutable discovery pass. Self-edge has same bone and is skipped.
    for (i, a) in rows.iter().enumerate() {
        if a.weights[0] != 1.0 {
            continue;
        }
        for &j in &adjacency[i] {
            spend(remaining, 1)?;
            let j = j as usize;
            let b = &rows[j];
            if j <= i || a.joints[0] == b.joints[0] || b.weights[0] != 1.0 {
                continue;
            }
            let (x, y) = (a.joints[0] as usize, b.joints[0] as usize);
            use SmootherBoundaryKind::*;
            let kind = if classifier.is_torso_boundary(x, y) {
                Torso
            } else if classifier.is_limb_boundary(x, y) {
                Limb
            } else if classifier.is_extremity_boundary(x, y) {
                Extremity
            } else {
                Standard
            };
            pairs
                .try_reserve(1)
                .map_err(|_| SmootherError::Allocation)?;
            pairs.push(SmootherBoundaryPair {
                vertex_a: i,
                vertex_b: j,
                bone_a: a.joints[0],
                bone_b: b.joints[0],
                kind,
            });
        }
    }
    Ok(pairs)
}
fn blend(
    rows: &mut [SkinVertex],
    groups: &SmootherPositionGroups,
    vertex: usize,
    primary: u32,
    secondary: u32,
    weight: f64,
    remaining: &mut usize,
) -> Result<(), SmootherError> {
    let shared = groups.shared_vertices(vertex).ok_or(SmootherError::Shape)?;
    spend(remaining, shared.len())?;
    for &i in shared {
        rows[i as usize] = SkinVertex {
            joints: [primary, secondary, 0, 0],
            weights: [1.0 - weight, weight, 0.0, 0.0],
        };
    }
    Ok(())
}
fn blend_pair(
    rows: &mut [SkinVertex],
    groups: &SmootherPositionGroups,
    pair: &SmootherBoundaryPair,
    remaining: &mut usize,
) -> Result<(), SmootherError> {
    blend(
        rows,
        groups,
        pair.vertex_a,
        pair.bone_a,
        pair.bone_b,
        0.5,
        remaining,
    )?;
    blend(
        rows,
        groups,
        pair.vertex_b,
        pair.bone_b,
        pair.bone_a,
        0.5,
        remaining,
    )
}
/// Requires authoritative getter XYZ and direct parent identity. Existing
/// private adjacency and grouping are the sole topology owners. All writes
/// are to detached results, so malformed/budget refusal is transactional.
pub fn smooth_bone_weight_boundaries(
    positions: &[[f64; 3]],
    triangles: Triangles<'_>,
    bones: &[SmootherBone<'_>],
    rows: &[SkinVertex],
    budget: SmootherBudget,
) -> Result<SmootherResult, SmootherError> {
    use SmootherBoundaryKind::*;
    if positions.len() != rows.len() {
        return Err(SmootherError::Shape);
    }
    let adjacency = smoother_vertex_adjacency(positions.len(), triangles, budget.adjacency)
        .map_err(SmootherError::Adjacency)?;
    let groups =
        smoother_position_groups(positions, positions.len(), budget.adjacency.max_vertices)
            .map_err(SmootherError::Grouping)?;
    validate(rows, bones)?;
    let classifier = BoneClassifier::new(
        &bones
            .iter()
            .map(|b| BoneClassificationInput {
                name: b.name,
                has_bone_parent: b.has_bone_parent,
            })
            .collect::<Vec<_>>(),
    );
    let mut remaining = budget.max_operations;
    let pairs = discover(rows, &adjacency, &classifier, &mut remaining)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(rows.len())
        .map_err(|_| SmootherError::Allocation)?;
    output.extend_from_slice(rows);
    let mut processed = allocate(rows.len(), false)?;
    let mut ring = Vec::new();
    ring.try_reserve_exact(rows.len())
        .map_err(|_| SmootherError::Allocation)?;
    // Ring 0: exact pair order, both A and B writes even if already blended.
    for pair in pairs.iter().filter(|p| p.kind == Torso) {
        blend_pair(&mut output, &groups, pair, &mut remaining)?;
        for vertex in [pair.vertex_a, pair.vertex_b] {
            if !processed[vertex] {
                processed[vertex] = true;
                ring.push(vertex);
            }
        }
    }
    // Rings 1 and 2, using then-current primary/secondary rows. Preserve
    // root index 0 sentinel even though it can be a valid secondary bone.
    for weight in [0.25, 0.10] {
        let mut next = Vec::new();
        for vertex in ring {
            let primary = output[vertex].joints[0];
            for &neighbor in &adjacency[vertex] {
                spend(&mut remaining, 1)?;
                let n = neighbor as usize;
                if processed[n] || output[n].joints[0] != primary || output[n].weights[0] != 1.0 {
                    continue;
                }
                let secondary = output[vertex].joints[1];
                if secondary == primary || secondary == 0 {
                    continue;
                }
                blend(
                    &mut output,
                    &groups,
                    n,
                    primary,
                    secondary,
                    weight,
                    &mut remaining,
                )?;
                processed[n] = true;
                next.try_reserve(1).map_err(|_| SmootherError::Allocation)?;
                next.push(n);
            }
        }
        ring = next;
    }
    // Limb pass is direct parent identity, not ancestry (legacy comment
    // incorrectly says walking); unrelated valid bones blend symmetrically.
    for pair in pairs.iter().filter(|p| p.kind == Limb) {
        if bones[pair.bone_b as usize].parent == Some(pair.bone_a as usize) {
            blend(
                &mut output,
                &groups,
                pair.vertex_b,
                pair.bone_b,
                pair.bone_a,
                0.5,
                &mut remaining,
            )?;
        } else if bones[pair.bone_a as usize].parent == Some(pair.bone_b as usize) {
            blend(
                &mut output,
                &groups,
                pair.vertex_a,
                pair.bone_a,
                pair.bone_b,
                0.5,
                &mut remaining,
            )?;
        } else {
            blend_pair(&mut output, &groups, pair, &mut remaining)?;
        }
    }
    for pair in pairs.iter().filter(|p| p.kind == Standard) {
        blend_pair(&mut output, &groups, pair, &mut remaining)?;
    }
    // Extremity deliberately no-op.
    Ok(SmootherResult {
        rows: output,
        pairs,
    })
}
