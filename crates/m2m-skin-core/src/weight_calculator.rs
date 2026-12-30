//! Pure initial median assignment. Actual world/mesh/cache observations are
//! caller-owned; this module neither reconstructs midpoints nor raycasts.
use crate::SkinVertex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MedianRig {
    Human,
    Fox,
    Bird,
    Dragon,
    Kaiju,
    Spider,
    Snake,
    Fish,
    Horse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MedianBone<'a> {
    pub name: &'a str,
    pub median: [f64; 3],
    /// Actual direct parent in the current ordered bone list, if present.
    pub parent: Option<usize>,
    /// Actual total child count, including non-Bone children.
    pub child_count: usize,
    /// Actual initialized skip set membership, verified before use.
    pub excluded: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MedianAssignment {
    pub rows: Vec<SkinVertex>,
    /// Exact sparse JS array extent: interior absent entries are None;
    /// no trailing empty entries. Vertex indices retain input order.
    pub segmentation: Vec<Option<Vec<usize>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MedianError {
    JointCount,
    InvalidParent { joint: usize },
    InvalidTopology { joint: usize },
    InvalidExclusion { joint: usize },
    InvalidMedian { joint: usize },
    InvalidPosition { vertex: usize },
    InvalidTrackingDistance,
    PositionShape,
    NoEligibleBone { vertex: usize },
    NonFiniteDistance { vertex: usize, joint: usize },
    Allocation,
}

fn qualify(bones: &[MedianBone<'_>]) -> Result<(), MedianError> {
    if bones.is_empty() || bones.len() > 65536 {
        return Err(MedianError::JointCount);
    }
    let mut counted = vec![0usize; bones.len()];
    for (joint, bone) in bones.iter().enumerate() {
        if !bone.median.iter().all(|v| v.is_finite()) {
            return Err(MedianError::InvalidMedian { joint });
        }
        if let Some(parent) = bone.parent {
            if parent == joint || parent >= bones.len() {
                return Err(MedianError::InvalidParent { joint });
            }
            counted[parent] += 1;
        }
        let expected =
            bone.name == "root" || crate::bone_midpoint::is_leaf_name(bone.name, bone.child_count);
        if expected != bone.excluded {
            return Err(MedianError::InvalidExclusion { joint });
        }
    }
    for (joint, bone) in bones.iter().enumerate() {
        if counted[joint] > bone.child_count {
            return Err(MedianError::InvalidTopology { joint });
        }
    }
    // Iterative parent-chain coloring, including parent indices after children.
    let mut marks = vec![0u8; bones.len()];
    for start in 0..bones.len() {
        let mut current = Some(start);
        while let Some(joint) = current {
            match marks[joint] {
                2 => break,
                1 => return Err(MedianError::InvalidTopology { joint }),
                _ => {
                    marks[joint] = 1;
                    current = bones[joint].parent;
                }
            }
        }
        current = Some(start);
        while let Some(joint) = current {
            if marks[joint] != 1 {
                break;
            }
            marks[joint] = 2;
            current = bones[joint].parent;
        }
    }
    Ok(())
}

pub fn calculate_median_weights(
    bones: &[MedianBone<'_>],
    positions: &[[f64; 3]],
    rig: MedianRig,
    tracking_distance: f64,
) -> Result<MedianAssignment, MedianError> {
    qualify(bones)?;
    if !tracking_distance.is_finite() || tracking_distance < 0.0 {
        return Err(MedianError::InvalidTrackingDistance);
    }
    for (vertex, p) in positions.iter().enumerate() {
        if !p.iter().all(|v| v.is_finite()) {
            return Err(MedianError::InvalidPosition { vertex });
        }
    }
    let mut rows = Vec::new();
    rows.try_reserve_exact(positions.len())
        .map_err(|_| MedianError::Allocation)?;
    let mut segmentation: Vec<Option<Vec<usize>>> = Vec::new();
    segmentation
        .try_reserve_exact(bones.len())
        .map_err(|_| MedianError::Allocation)?;
    for (vertex, p) in positions.iter().enumerate() {
        let mut best: Option<(usize, f64)> = None;
        for (joint, bone) in bones.iter().enumerate() {
            // Legacy exact case-sensitive hips/pelvis names and strict sign.
            if bone.excluded
                || (rig == MedianRig::Human
                    && (bone.name.contains("hips") || bone.name.contains("pelvis"))
                    && tracking_distance < p[1])
            {
                continue;
            }
            // Three Vector3.distanceTo -> sqrt(distanceToSquared). Do not use
            // squared comparisons: rounded sqrt ties must remain first-wins.
            let x = bone.median[0] - p[0];
            let y = bone.median[1] - p[1];
            let z = bone.median[2] - p[2];
            let distance = (x * x + y * y + z * z).sqrt();
            if !distance.is_finite() {
                return Err(MedianError::NonFiniteDistance { vertex, joint });
            }
            if best.is_none_or(|(_, d)| distance < d) {
                best = Some((joint, distance));
            }
        }
        // Unlike old arbitrary cutoff and root=0 fallback, any finite eligible
        // distance may win; absence is typed refusal, never fabricated root.
        let (joint, _) = best.ok_or(MedianError::NoEligibleBone { vertex })?;
        if segmentation.len() <= joint {
            segmentation.resize_with(joint + 1, || None);
        }
        let group = segmentation[joint].get_or_insert_with(Vec::new);
        group.try_reserve(1).map_err(|_| MedianError::Allocation)?;
        group.push(vertex);
        rows.push(SkinVertex {
            joints: [joint as u32, 0, 0, 0],
            weights: [1., 0., 0., 0.],
        });
    }
    Ok(MedianAssignment { rows, segmentation })
}

pub fn calculate_median_weights_flat(
    bones: &[MedianBone<'_>],
    positions: &[f64],
    rig: MedianRig,
    tracking_distance: f64,
) -> Result<MedianAssignment, MedianError> {
    let (positions, remainder) = positions.as_chunks::<3>();
    if !remainder.is_empty() {
        return Err(MedianError::PositionShape);
    }
    calculate_median_weights(bones, positions, rig, tracking_distance)
}
