//! Detached native candidate for the exact parent-side extremity decision.
//! Caller supplies actual observed bone world positions and ordered hierarchy;
//! no world-matrix reconstruction, skin bind, GPU or scene-owner mutation.
use crate::{
    bone_classifier::{classify_bone, BoneCategory, BoneClassificationInput},
    SkinVertex,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ExtremityBoneSnapshot {
    pub name: String,
    pub world_position: [f64; 3],
    /// Direct parent Bone present in the skinning list, not a guessed ancestor.
    /// None can also represent an actual parent outside the list.
    pub parent_joint: Option<usize>,
    /// Actual parent.isBone, including a parent outside the list.
    pub has_bone_parent: bool,
    /// Direct Bone children in actual Object3D.children insertion order.
    pub bone_children: Vec<usize>,
    /// Total actual children including non-Bone objects (leaf check uses ALL).
    pub child_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtremityAxis {
    pub joint: u32,
    pub parent_joint: u32,
    pub primary_child: Option<u32>,
    pub head: [f64; 3],
    pub direction: [f64; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtremityCorrection {
    pub rows: Vec<SkinVertex>,
    pub axes: Vec<ExtremityAxis>,
    pub corrected_vertices: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtremityCorrectionError {
    JointCount,
    InvalidParent {
        joint: usize,
    },
    InvalidChild {
        joint: usize,
    },
    InvalidTopology,
    NonFiniteBonePosition {
        joint: usize,
        component: usize,
    },
    InvalidAxis {
        joint: usize,
    },
    PositionShape,
    SkinShape,
    RowCount,
    NonFinitePosition {
        vertex: usize,
        component: usize,
    },
    JointOutOfRange {
        vertex: usize,
        slot: usize,
        joint: u32,
    },
    NonFiniteWeight {
        vertex: usize,
        slot: usize,
    },
    WeightOutOfRange {
        vertex: usize,
        slot: usize,
    },
    NoInfluence {
        vertex: usize,
    },
    NonFiniteProjection {
        vertex: usize,
    },
    Allocation,
}

pub(crate) fn validate_hierarchy(
    bones: &[ExtremityBoneSnapshot],
) -> Result<(), ExtremityCorrectionError> {
    if bones.is_empty() || bones.len() > 65536 {
        return Err(ExtremityCorrectionError::JointCount);
    }
    let mut incoming = vec![false; bones.len()];
    for (joint, bone) in bones.iter().enumerate() {
        for (component, value) in bone.world_position.iter().enumerate() {
            if !value.is_finite() {
                return Err(ExtremityCorrectionError::NonFiniteBonePosition { joint, component });
            }
        }
        if bone
            .parent_joint
            .is_some_and(|p| p >= bones.len() || p == joint || !bone.has_bone_parent)
        {
            return Err(ExtremityCorrectionError::InvalidParent { joint });
        }
        if bone.child_count < bone.bone_children.len() {
            return Err(ExtremityCorrectionError::InvalidChild { joint });
        }
        for &child in &bone.bone_children {
            if child >= bones.len()
                || child == joint
                || incoming[child]
                || bones[child].parent_joint != Some(joint)
            {
                return Err(ExtremityCorrectionError::InvalidChild { joint });
            }
            incoming[child] = true;
        }
    }
    for (joint, bone) in bones.iter().enumerate() {
        if bone.parent_joint.is_some() != incoming[joint] {
            return Err(ExtremityCorrectionError::InvalidParent { joint });
        }
    }
    let mut visit = vec![0u8; bones.len()];
    for start in 0..bones.len() {
        let mut current = Some(start);
        while let Some(index) = current {
            match visit[index] {
                1 => return Err(ExtremityCorrectionError::InvalidTopology),
                2 => break,
                _ => visit[index] = 1,
            }
            current = bones[index].parent_joint;
        }
        let mut current = Some(start);
        while let Some(index) = current {
            if visit[index] != 1 {
                break;
            }
            visit[index] = 2;
            current = bones[index].parent_joint;
        }
    }
    Ok(())
}

pub(crate) fn primary_child(
    bone: &ExtremityBoneSnapshot,
    bones: &[ExtremityBoneSnapshot],
) -> Option<usize> {
    // Utility.primary_child_bone prefers the FIRST direct child whose total
    // children count is zero and lowercase name contains leaf or tip.
    bone.bone_children
        .iter()
        .copied()
        .find(|&index| {
            let c = &bones[index];
            crate::bone_midpoint::is_leaf_name(&c.name, c.child_count)
        })
        .or_else(|| bone.bone_children.first().copied())
}

fn direction_between(
    joint: usize,
    from: [f64; 3],
    to: [f64; 3],
) -> Result<[f64; 3], ExtremityCorrectionError> {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    if d.iter().any(|v| !v.is_finite()) {
        return Err(ExtremityCorrectionError::InvalidAxis { joint });
    }
    let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !length.is_finite() || (length == 0.0 && d.iter().any(|&v| v != 0.0)) {
        return Err(ExtremityCorrectionError::InvalidAxis { joint });
    }
    // Actual Three Vector3.normalize() = multiplyScalar(1/(length||1)).
    // Exact coincident finite joints yield a zero direction/no correction;
    // a nonzero vector underflow or nonfinite length is explicitly refused.
    let reciprocal = 1.0 / if length == 0.0 { 1.0 } else { length };
    let unit = d.map(|v| v * reciprocal);
    if unit.iter().any(|v| !v.is_finite()) {
        return Err(ExtremityCorrectionError::InvalidAxis { joint });
    }
    Ok(unit)
}

/// Build actual category/primary-child decisions in supplied catalog order.
/// No fallback to a guessed name or nearest bone, duplicate names are legal
/// because this source uses direct object identity/index rather than lookup.
pub fn build_extremity_axes(
    bones: &[ExtremityBoneSnapshot],
) -> Result<Vec<ExtremityAxis>, ExtremityCorrectionError> {
    validate_hierarchy(bones)?;
    let mut axes = Vec::new();
    axes.try_reserve_exact(bones.len())
        .map_err(|_| ExtremityCorrectionError::Allocation)?;
    for (joint, bone) in bones.iter().enumerate() {
        if classify_bone(BoneClassificationInput {
            name: &bone.name,
            has_bone_parent: bone.has_bone_parent,
        }) != BoneCategory::Extremity
        {
            continue;
        }
        let Some(parent) = bone.parent_joint else {
            continue;
        };
        let child = primary_child(bone, bones);
        let head = bone.world_position;
        let direction = if let Some(child) = child {
            direction_between(joint, head, bones[child].world_position)?
        } else {
            direction_between(joint, bones[parent].world_position, head)?
        };
        axes.push(ExtremityAxis {
            joint: joint as u32,
            parent_joint: parent as u32,
            primary_child: child.map(|c| c as u32),
            head,
            direction,
        });
    }
    Ok(axes)
}

pub fn correct_extremity_weights(
    bones: &[ExtremityBoneSnapshot],
    positions: &[[f64; 3]],
    rows: &[SkinVertex],
) -> Result<ExtremityCorrection, ExtremityCorrectionError> {
    if positions.len() != rows.len() {
        return Err(ExtremityCorrectionError::RowCount);
    }
    let axes = build_extremity_axes(bones)?;
    let mut by_joint = vec![None; bones.len()];
    for axis in &axes {
        by_joint[axis.joint as usize] = Some(axis);
    }
    for (vertex, (position, row)) in positions.iter().zip(rows).enumerate() {
        for (component, value) in position.iter().enumerate() {
            if !value.is_finite() {
                return Err(ExtremityCorrectionError::NonFinitePosition { vertex, component });
            }
        }
        let mut sum = 0.;
        for (slot, (&joint, &weight)) in row.joints.iter().zip(&row.weights).enumerate() {
            if joint as usize >= bones.len() {
                return Err(ExtremityCorrectionError::JointOutOfRange {
                    vertex,
                    slot,
                    joint,
                });
            }
            if !weight.is_finite() {
                return Err(ExtremityCorrectionError::NonFiniteWeight { vertex, slot });
            }
            if !(0.0..=1.0).contains(&weight) {
                return Err(ExtremityCorrectionError::WeightOutOfRange { vertex, slot });
            }
            sum += weight;
        }
        if sum <= 0.0 {
            return Err(ExtremityCorrectionError::NoInfluence { vertex });
        }
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(rows.len())
        .map_err(|_| ExtremityCorrectionError::Allocation)?;
    output.extend_from_slice(rows);
    let mut corrected_vertices = 0;
    for (vertex, (position, row)) in positions.iter().zip(&mut output).enumerate() {
        if let Some(axis) = by_joint[row.joints[0] as usize] {
            let d = [
                position[0] - axis.head[0],
                position[1] - axis.head[1],
                position[2] - axis.head[2],
            ];
            let dot =
                d[0] * axis.direction[0] + d[1] * axis.direction[1] + d[2] * axis.direction[2];
            if d.iter().any(|v| !v.is_finite()) || !dot.is_finite() {
                return Err(ExtremityCorrectionError::NonFiniteProjection { vertex });
            }
            if dot < 0.0 {
                row.joints[0] = axis.parent_joint;
                corrected_vertices += 1;
            }
        }
    }
    Ok(ExtremityCorrection {
        rows: output,
        axes,
        corrected_vertices,
    })
}

/// Checked flat source adapter. Joint slots are already exact integer input
/// from the future owner decoder; positions are observed BufferAttribute
/// getter values, not inferred rest or transformed mesh coordinates.
pub fn correct_extremity_weights_flat(
    bones: &[ExtremityBoneSnapshot],
    positions: &[f64],
    joints: &[u32],
    weights: &[f64],
) -> Result<ExtremityCorrection, ExtremityCorrectionError> {
    if !positions.len().is_multiple_of(3) {
        return Err(ExtremityCorrectionError::PositionShape);
    }
    if joints.len() != weights.len() || !joints.len().is_multiple_of(4) {
        return Err(ExtremityCorrectionError::SkinShape);
    }
    if positions.len() / 3 != joints.len() / 4 {
        return Err(ExtremityCorrectionError::RowCount);
    }
    let count = positions.len() / 3;
    let mut rows = Vec::new();
    rows.try_reserve_exact(count)
        .map_err(|_| ExtremityCorrectionError::Allocation)?;
    for (j, w) in joints
        .as_chunks::<4>()
        .0
        .iter()
        .zip(weights.as_chunks::<4>().0)
    {
        rows.push(SkinVertex {
            joints: *j,
            weights: *w,
        });
    }
    correct_extremity_weights(bones, positions.as_chunks::<3>().0, &rows)
}
