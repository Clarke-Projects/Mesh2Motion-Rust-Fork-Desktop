//! Opt-in exact arithmetic leaf for the legacy human HeadWeightCorrector.
//! No scene mutation, implicit rig inference, slot sorting, or tolerance-based
//! normalization. Malformed input and ambiguous anatomical names refuse before
//! mutation; returned rows are detached and only the owner may publish them.
use crate::SkinVertex;
use std::collections::HashMap;

// The legacy list contains redundant `forearm`, `upperarm`, and `thumb`
// entries; keeping it verbatim records the original substring contract.
const ARM: &[&str] = &[
    "arm", "shoulder", "hand", "finger", "thumb", "elbow", "forearm", "upperarm", "thumb", "index",
    "middle", "ring", "pinky",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadCorrectionError {
    InvalidPlane,
    JointCount,
    InvalidBoneName {
        joint: usize,
    },
    DuplicateBoneName {
        first: usize,
        second: usize,
    },
    AmbiguousHeadArm {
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
    Allocation,
}

/// Count means changed *assignments*, not unique vertices. The old private
/// correct_vertex_weights returned this count; its public caller ignored it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadCorrection {
    pub rows: Vec<SkinVertex>,
    pub head_joint: Option<u32>,
    pub corrected_assignments: usize,
}

struct Names {
    head: Option<u32>,
    arms: Vec<bool>,
    any_arm: bool,
}

fn qualify_names(bones: &[&str]) -> Result<Names, HeadCorrectionError> {
    if u32::try_from(bones.len()).is_err() {
        return Err(HeadCorrectionError::JointCount);
    }
    let mut arms = Vec::new();
    arms.try_reserve_exact(bones.len())
        .map_err(|_| HeadCorrectionError::Allocation)?;
    let mut seen = HashMap::new();
    seen.try_reserve(bones.len())
        .map_err(|_| HeadCorrectionError::Allocation)?;
    let mut head = None;
    let mut any_arm = false;
    for (i, name) in bones.iter().enumerate() {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err(HeadCorrectionError::InvalidBoneName { joint: i });
        }
        let lower = name.to_lowercase();
        // Identity collisions are ambiguous even though raw numeric slots are
        // different. Never guess which same-name transform is the intended one.
        if let Some(first) = seen.insert(lower.clone(), i) {
            return Err(HeadCorrectionError::DuplicateBoneName { first, second: i });
        }
        // Legacy ['DEF-head','head','Head','HEAD'] partial scan is equivalent
        // to lowercase substring 'head'. It scans bones, not name priorities.
        let is_head = lower.contains("head");
        let is_arm = ARM.iter().any(|keyword| lower.contains(keyword));
        if is_head && is_arm {
            // Legacy selected-head overlap could transfer a slot to itself,
            // then zero that exact slot. Refuse ambiguous dual-role names.
            return Err(HeadCorrectionError::AmbiguousHeadArm { joint: i });
        }
        if is_head && head.is_none() {
            head = Some(i as u32);
        }
        arms.push(is_arm);
        any_arm |= is_arm;
    }
    Ok(Names {
        head,
        arms,
        any_arm,
    })
}

/// Exact sequential addition order of the four-slot JavaScript array.
fn total(weights: &[f64; 4]) -> f64 {
    ((weights[0] + weights[1]) + weights[2]) + weights[3]
}

/// Positions are the values returned by the real BufferAttribute getters
/// (converted to f64 on the adapter boundary), in unchanged vertex order.
/// Every input row is qualified first; all-or-nothing detached result.
pub fn correct_head_weights(
    bones: &[&str],
    positions: &[[f64; 3]],
    rows: &[SkinVertex],
    plane: f64,
) -> Result<HeadCorrection, HeadCorrectionError> {
    if !plane.is_finite() {
        return Err(HeadCorrectionError::InvalidPlane);
    }
    if positions.len() != rows.len() {
        return Err(HeadCorrectionError::RowCount);
    }
    let names = qualify_names(bones)?;
    for (vertex, (xyz, row)) in positions.iter().zip(rows).enumerate() {
        for (component, value) in xyz.iter().enumerate() {
            if !value.is_finite() {
                return Err(HeadCorrectionError::NonFinitePosition { vertex, component });
            }
        }
        for (slot, (joint, weight)) in row.joints.iter().zip(row.weights.iter()).enumerate() {
            // Including zero-weight slots: legacy compares stored indices,
            // even where weight=0. Never synthesize a replacement sentinel.
            if *joint as usize >= bones.len() {
                return Err(HeadCorrectionError::JointOutOfRange {
                    vertex,
                    slot,
                    joint: *joint,
                });
            }
            if !weight.is_finite() {
                return Err(HeadCorrectionError::NonFiniteWeight { vertex, slot });
            }
            if !(0.0..=1.0).contains(weight) {
                return Err(HeadCorrectionError::WeightOutOfRange { vertex, slot });
            }
        }
        if total(&row.weights) <= 0.0 {
            return Err(HeadCorrectionError::NoInfluence { vertex });
        }
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(rows.len())
        .map_err(|_| HeadCorrectionError::Allocation)?;
    output.extend_from_slice(rows);
    let mut corrected_assignments = 0usize;
    if let Some(head) = names.head.filter(|_| names.any_arm) {
        for (xyz, row) in positions.iter().zip(output.iter_mut()) {
            if xyz[1] <= plane {
                continue;
            }
            if names.arms[row.joints[0] as usize] && row.weights[0] > 0.5 {
                row.joints = [head, 0, 0, 0];
                row.weights = [1.0, 0.0, 0.0, 0.0];
                corrected_assignments = corrected_assignments
                    .checked_add(1)
                    .ok_or(HeadCorrectionError::Allocation)?;
                continue;
            }
            // j=0..3 includes the primary slot if <=0.5 but >0.3. Re-scan
            // current row for FIRST matching head index EVERY correction,
            // including inactive indices, because earlier replacements mutate it.
            for j in 0..4 {
                let joint = row.joints[j];
                let weight = row.weights[j];
                if names.arms[joint as usize] && weight > 0.3 {
                    if let Some(k) = row.joints.iter().position(|&id| id == head) {
                        // Qualification ensures selected head is NOT an arm,
                        // so this transfer cannot target and zero itself.
                        row.weights[k] += weight;
                        row.weights[j] = 0.0;
                        row.joints[j] = 0;
                    } else {
                        row.joints[j] = head;
                    }
                    corrected_assignments = corrected_assignments
                        .checked_add(1)
                        .ok_or(HeadCorrectionError::Allocation)?;
                }
            }
            // Legacy normalizes every above-plane non-primary row whether
            // changed or not; no epsilon and no WeightNormalizer behavior.
            let sum = total(&row.weights);
            for weight in &mut row.weights {
                *weight /= sum;
            }
        }
    }
    Ok(HeadCorrection {
        rows: output,
        head_joint: names.head,
        corrected_assignments,
    })
}

/// Detached flat-array adapter for the existing SkinningAlgorithm's shapes.
/// Joint indices are already exact validated integers from a future boundary
/// decoder; malformed lengths refuse before any output is published. A caller
/// must independently qualify the human enabled/rig binding before invoking.
pub fn correct_head_weights_flat(
    bones: &[&str],
    positions: &[f64],
    joints: &[u32],
    weights: &[f64],
    plane: f64,
) -> Result<HeadCorrection, HeadCorrectionError> {
    if !positions.len().is_multiple_of(3) {
        return Err(HeadCorrectionError::PositionShape);
    }
    if joints.len() != weights.len() || !joints.len().is_multiple_of(4) {
        return Err(HeadCorrectionError::SkinShape);
    }
    if positions.len() / 3 != joints.len() / 4 {
        return Err(HeadCorrectionError::RowCount);
    }
    let count = positions.len() / 3;
    let mut xyz = Vec::new();
    let mut rows = Vec::new();
    xyz.try_reserve_exact(count)
        .map_err(|_| HeadCorrectionError::Allocation)?;
    rows.try_reserve_exact(count)
        .map_err(|_| HeadCorrectionError::Allocation)?;
    for (i, p) in positions.as_chunks::<3>().0.iter().enumerate() {
        xyz.push([p[0], p[1], p[2]]);
        let j = i * 4;
        rows.push(SkinVertex {
            joints: [joints[j], joints[j + 1], joints[j + 2], joints[j + 3]],
            weights: [weights[j], weights[j + 1], weights[j + 2], weights[j + 3]],
        });
    }
    correct_head_weights(bones, &xyz, &rows, plane)
}
