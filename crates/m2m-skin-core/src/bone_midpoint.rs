//! Candidate for actual Utility world-position/primary-child midpoint and
//! WeightCalculator skip cache. No TRS composition, mesh query or publication.
use crate::{
    extremity_weight_corrector::{primary_child, validate_hierarchy},
    weight_calculator::MedianBone,
    ExtremityBoneSnapshot, ExtremityCorrectionError,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldBone<'a> {
    pub name: &'a str,
    /// Existing current world matrix, Three column-major storage. Must be
    /// captured by actual owner after updateWorldMatrix(true,false), or by
    /// an independently verified native scene owner. Not a local TRS.
    pub matrix_world: [f64; 16],
    pub parent_joint: Option<usize>,
    pub has_bone_parent: bool,
    /// Direct Bone children in actual Object3D.children relative order.
    pub bone_children: &'a [usize],
    /// All children, including non-Bone objects.
    pub child_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Midpoint {
    pub world_position: [f64; 3],
    pub primary_child: Option<usize>,
    pub median: [f64; 3],
    pub excluded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MidpointError {
    JointCount,
    InvalidWorldMatrix { joint: usize },
    Hierarchy(ExtremityCorrectionError),
    NonFiniteMedian { joint: usize },
    Allocation,
}

pub(crate) fn is_leaf_name(name: &str, child_count: usize) -> bool {
    if child_count != 0 {
        return false;
    }
    let lower = name.to_lowercase();
    lower.contains("leaf") || lower.contains("tip")
}

/// Validates the complete known ordered bone graph using the previously
/// qualified extremity shared hierarchy and primary-child implementation.
/// Singular affine matrices are not inverted: extracting a world translation
/// is still well-defined. Actual bind/inversion qualification is separate.
pub fn observed_bone_midpoints(bones: &[WorldBone<'_>]) -> Result<Vec<Midpoint>, MidpointError> {
    if bones.is_empty() || bones.len() > 65536 {
        return Err(MidpointError::JointCount);
    }
    let mut snapshot = Vec::new();
    snapshot
        .try_reserve_exact(bones.len())
        .map_err(|_| MidpointError::Allocation)?;
    for (joint, bone) in bones.iter().enumerate() {
        let m = bone.matrix_world;
        if !m.iter().all(|v| v.is_finite())
            || m[3] != 0.
            || m[7] != 0.
            || m[11] != 0.
            || m[15] != 1.
        {
            return Err(MidpointError::InvalidWorldMatrix { joint });
        }
        // Three Vector3.setFromMatrixPosition: direct cells 12,13,14, no
        // decomposition, scaling, perspective divide or re-normalization.
        snapshot.push(ExtremityBoneSnapshot {
            name: bone.name.to_owned(),
            world_position: [m[12], m[13], m[14]],
            parent_joint: bone.parent_joint,
            has_bone_parent: bone.has_bone_parent,
            bone_children: bone.bone_children.to_vec(),
            child_count: bone.child_count,
        });
    }
    validate_hierarchy(&snapshot).map_err(MidpointError::Hierarchy)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(bones.len())
        .map_err(|_| MidpointError::Allocation)?;
    for (joint, bone) in snapshot.iter().enumerate() {
        let child = primary_child(bone, &snapshot);
        let a = bone.world_position;
        let median = if let Some(c) = child {
            let b = snapshot[c].world_position;
            // Actual lerpVectors evaluation order, including rounding and
            // signed zero. No average `(a+b)/2` or reassociation.
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * 0.5)
        } else {
            a
        };
        if !median.iter().all(|v| v.is_finite()) {
            return Err(MidpointError::NonFiniteMedian { joint });
        }
        result.push(Midpoint {
            world_position: a,
            primary_child: child,
            median,
            excluded: bone.name == "root" || is_leaf_name(&bone.name, bone.child_count),
        });
    }
    Ok(result)
}

/// Prepare prior median calculator inputs from this exact snapshot in one
/// call. Return proof rows as well so the caller can verify tracking origin.
pub fn median_inputs<'a>(
    bones: &'a [WorldBone<'a>],
) -> Result<(Vec<Midpoint>, Vec<MedianBone<'a>>), MidpointError> {
    let observed = observed_bone_midpoints(bones)?;
    let mut input = Vec::new();
    input
        .try_reserve_exact(bones.len())
        .map_err(|_| MidpointError::Allocation)?;
    for (bone, mid) in bones.iter().zip(&observed) {
        input.push(MedianBone {
            name: bone.name,
            median: mid.median,
            parent: bone.parent_joint,
            child_count: bone.child_count,
            excluded: mid.excluded,
        });
    }
    Ok((observed, input))
}

/// Narrow pre/post-query boundary. Actual mesh ray remains a separate owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackingRayError {
    InvalidTrackingName,
    TrackingBoneMissing,
    NonFiniteOrigin,
    NonFiniteHit,
    NonFiniteDistance,
}

/// Caller supplies actual RigConfig tracking name (no UNKNOWN fallback). The
/// legacy rule is first case-insensitive substring in current bone order.
pub fn tracking_origin(
    bones: &[MedianBone<'_>],
    configured_name: &str,
) -> Result<(usize, [f64; 3]), TrackingRayError> {
    if configured_name.trim().is_empty() {
        return Err(TrackingRayError::InvalidTrackingName);
    }
    let lower = configured_name.to_lowercase();
    let (index, bone) = bones
        .iter()
        .enumerate()
        .find(|(_, b)| b.name.to_lowercase().contains(&lower))
        .ok_or(TrackingRayError::TrackingBoneMissing)?;
    if !bone.median.iter().all(|v| v.is_finite()) {
        return Err(TrackingRayError::NonFiniteOrigin);
    }
    Ok((index, bone.median))
}

/// None means independently verified miss, not missing/stale/invalid mesh.
/// This is only scalar conversion of the actual first world hit, not a raycast.
pub fn tracking_distance(
    origin: [f64; 3],
    actual_hit: Option<[f64; 3]>,
) -> Result<f64, TrackingRayError> {
    if !origin.iter().all(|v| v.is_finite()) {
        return Err(TrackingRayError::NonFiniteOrigin);
    }
    let Some(hit) = actual_hit else {
        return Ok(0.);
    };
    if !hit.iter().all(|v| v.is_finite()) {
        return Err(TrackingRayError::NonFiniteHit);
    }
    let x = hit[0] - origin[0];
    let y = hit[1] - origin[1];
    let z = hit[2] - origin[2];
    let result = (x * x + y * y + z * z).sqrt() * 1.1;
    if !result.is_finite() {
        return Err(TrackingRayError::NonFiniteDistance);
    }
    Ok(result)
}
