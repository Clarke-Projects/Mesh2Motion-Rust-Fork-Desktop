//! Pure ordered v1 signature. The caller supplies authoritative local rest
//! transforms; this does not recover them from live animation or inverse binds.
use crate::{AnimationBone, AnimationRestTransform, MAX_BONES};
use sha2::{Digest, Sha256};

pub const MAX_RIG_IDENTIFIER_BYTES: usize = 1024;
pub const MAX_BONE_NAME_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct RigRestBone {
    pub name: String,
    /// None is the v1 -1 encoding. Indices refer to the supplied ordered list.
    pub parent: Option<usize>,
    pub rest: AnimationRestTransform,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RigIdentityError {
    InvalidIdentifier,
    BoneLimit,
    InvalidParentIndex,
    InvalidParentTopology,
    NameLimit,
    AmbiguousName,
    UnsupportedRestValue,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RigIdentity {
    pub signature: String,
    pub fingerprint: String,
    pub bones: Vec<AnimationBone>,
}

fn validate_identifier(identifier: &str) -> Result<(), RigIdentityError> {
    if identifier.is_empty() || identifier.len() > MAX_RIG_IDENTIFIER_BYTES {
        return Err(RigIdentityError::InvalidIdentifier);
    }
    Ok(())
}

/// Scene selection may address more than the bounded document bone count.
/// Preserve the original ordered stable-ID format for nonnegative JS safe integers.
pub fn stable_scene_bone_id(identifier: &str, index: u64) -> Result<String, RigIdentityError> {
    validate_identifier(identifier)?;
    if index > 9_007_199_254_740_991 {
        return Err(RigIdentityError::BoneLimit);
    }
    Ok(format!("{identifier}:bone:{index:03}"))
}

pub fn stable_bone_id(identifier: &str, index: usize) -> Result<String, RigIdentityError> {
    validate_identifier(identifier)?;
    if index >= MAX_BONES {
        return Err(RigIdentityError::BoneLimit);
    }
    stable_scene_bone_id(identifier, index as u64)
}

fn validate_bone_name(name: &str) -> Result<(), RigIdentityError> {
    if name.len() > MAX_BONE_NAME_BYTES {
        return Err(RigIdentityError::NameLimit);
    }
    if name.contains(['|', '\n']) {
        return Err(RigIdentityError::AmbiguousName);
    }
    Ok(())
}

fn identity_row(
    identifier: &str,
    index: usize,
    name: &str,
    parent: Option<usize>,
) -> Result<AnimationBone, RigIdentityError> {
    Ok(AnimationBone {
        id: stable_bone_id(identifier, index)?,
        display_name: name.to_owned(),
        index: index as u16,
        parent_id: parent
            .map(|parent| stable_bone_id(identifier, parent))
            .transpose()?,
    })
}

/// Ordered name/parent observation independent of inverse-bind rest math.
#[derive(Clone, Debug, PartialEq)]
pub struct RigBoneIdentityInput {
    pub name: String,
    pub parent: Option<usize>,
}

pub fn rig_bone_identities_v1(
    identifier: &str,
    bones: &[RigBoneIdentityInput],
) -> Result<Vec<AnimationBone>, RigIdentityError> {
    validate_identifier(identifier)?;
    if bones.len() > MAX_BONES {
        return Err(RigIdentityError::BoneLimit);
    }
    validate_parent_topology(&bones.iter().map(|bone| bone.parent).collect::<Vec<_>>())?;
    bones
        .iter()
        .enumerate()
        .map(|(index, bone)| {
            validate_bone_name(&bone.name)?;
            identity_row(identifier, index, &bone.name, bone.parent)
        })
        .collect()
}

/// Exact ECMAScript Number.toFixed(6) in its fixed-point finite range, with
/// ties towards the larger absolute integer. A negative zero is not negative
/// in JS comparison; a negative nonzero value rounding to zero keeps its sign.
/// Values whose original v1 JS formatting is exponential or nonfinite are
/// outside the accepted native identity domain; no replacement fingerprint.
pub fn rig_quantize_v1(value: f64) -> Result<String, RigIdentityError> {
    m2m_numeric::fixed_six(value)
        .map(|key| key.to_string())
        .ok_or(RigIdentityError::UnsupportedRestValue)
}

/// Validate only the graph domain needed for a real skeleton. Multiple roots
/// and parents appearing after their children are legitimate; never reorder.
fn validate_parent_topology(parents: &[Option<usize>]) -> Result<(), RigIdentityError> {
    if parents
        .iter()
        .any(|parent| parent.is_some_and(|parent| parent >= parents.len()))
    {
        return Err(RigIdentityError::InvalidParentIndex);
    }
    // Each bounded node transitions unvisited -> visiting -> completed.
    // Encountering a visiting node is exactly a self or multi-node cycle.
    let mut visit = vec![0u8; parents.len()];
    for start in 0..parents.len() {
        let mut current = Some(start);
        while let Some(index) = current {
            match visit[index] {
                1 => return Err(RigIdentityError::InvalidParentTopology),
                2 => break,
                _ => visit[index] = 1,
            }
            current = parents[index];
        }
        let mut current = Some(start);
        while let Some(index) = current {
            if visit[index] != 1 {
                break;
            }
            visit[index] = 2;
            current = parents[index];
        }
    }
    Ok(())
}

/// Build the existing v1 identity from an ordered, independently supplied rest
/// catalog. Refuse delimiter-bearing names (v1 has no escaping and actual
/// collisions), excessive input, invalid parent indices, and unsupported
/// numeric formatting. Reject self and multi-node cycles without altering a
/// valid topology. The empty catalog retains the legacy digest of the empty
/// preimage, but this does not assert that it is a valid animation scene.
pub fn rig_identity_v1(
    identifier: &str,
    bones: &[RigRestBone],
) -> Result<RigIdentity, RigIdentityError> {
    validate_identifier(identifier)?;
    if bones.len() > MAX_BONES {
        return Err(RigIdentityError::BoneLimit);
    }
    validate_parent_topology(&bones.iter().map(|bone| bone.parent).collect::<Vec<_>>())?;
    let mut signature = String::new();
    let mut identities = Vec::with_capacity(bones.len());
    for (index, bone) in bones.iter().enumerate() {
        validate_bone_name(&bone.name)?;
        if index != 0 {
            signature.push('\n');
        }
        signature.push_str(&bone.name);
        signature.push('|');
        match bone.parent {
            None => signature.push_str("-1"),
            Some(parent) => signature.push_str(&parent.to_string()),
        }
        for value in bone
            .rest
            .position
            .iter()
            .chain(&bone.rest.quaternion)
            .chain(&bone.rest.scale)
        {
            signature.push('|');
            signature.push_str(&rig_quantize_v1(*value)?);
        }
        identities.push(identity_row(identifier, index, &bone.name, bone.parent)?);
    }
    let fingerprint: String = Sha256::digest(signature.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(RigIdentity {
        signature,
        fingerprint,
        bones: identities,
    })
}
