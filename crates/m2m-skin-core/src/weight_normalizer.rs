//! Flat actual solver WeightNormalizer adapter. Distinct from existing typed
//! SkinVertex normalization (including Paint's different epsilon).
use crate::NormalizePolicy;

const JS_MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug)]
pub struct FlatJointValidation<'a> {
    /// Actual numeric source indices, before Uint16 conversion.
    pub indices: &'a [f64],
    /// Actual observed skeleton count, before integer conversion.
    pub count: f64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FlatSkinWeightError {
    InvalidVertexCount,
    InvalidWeightLength {
        expected: u64,
        actual: usize,
    },
    InvalidJointCount {
        count_bits: u64,
    },
    InvalidJointLength {
        expected: u64,
        actual: usize,
    },
    JointOutOfRange {
        vertex: usize,
        slot: usize,
        joint_bits: u64,
    },
    NonFiniteWeight {
        vertex: usize,
        slot: usize,
    },
    WeightOutOfRange {
        vertex: usize,
        slot: usize,
        weight_bits: u64,
    },
    NoInfluence {
        vertex: usize,
    },
}

fn safe_nonnegative_integer(number: f64) -> bool {
    number.is_finite()
        && number.fract() == 0.0
        && (0.0..=JS_MAX_SAFE_INTEGER as f64).contains(&number)
}

/// Validate the whole logical shape independently of any bounded row buffer.
/// The live bridge must call this before splitting into chunks so the source
/// API's shape-failure precedence remains exact.
pub fn validate_solver_flat_shape(
    position_count: Option<f64>,
    weight_len: usize,
    joints: Option<(f64, usize)>,
) -> Result<(), FlatSkinWeightError> {
    let count = position_count
        .filter(|&count| safe_nonnegative_integer(count))
        .ok_or(FlatSkinWeightError::InvalidVertexCount)?;
    let expected = count as u64 * 4;
    if expected > JS_MAX_SAFE_INTEGER || usize::try_from(expected).ok() != Some(weight_len) {
        return Err(FlatSkinWeightError::InvalidWeightLength {
            expected,
            actual: weight_len,
        });
    }
    if let Some((count, length)) = joints {
        if !safe_nonnegative_integer(count) || !(1.0..=65536.0).contains(&count) {
            return Err(FlatSkinWeightError::InvalidJointCount {
                count_bits: count.to_bits(),
            });
        }
        if length != weight_len {
            return Err(FlatSkinWeightError::InvalidJointLength {
                expected,
                actual: length,
            });
        }
    }
    Ok(())
}

fn validated_corrections(
    position_count: Option<f64>,
    weights: &[f64],
    joints: Option<FlatJointValidation<'_>>,
    policy: NormalizePolicy,
    keep_first_on_zero: bool,
) -> Result<Vec<(usize, f64)>, FlatSkinWeightError> {
    validate_solver_flat_shape(
        position_count,
        weights.len(),
        joints.map(|j| (j.count, j.indices.len())),
    )?;
    let mut corrections = Vec::new();
    for (vertex, row) in weights.as_chunks::<4>().0.iter().enumerate() {
        // Source TS starts at positive zero and adds each weight in slot
        // order. Do not combine validation passes or reorder additions.
        let mut sum = 0.0f64;
        for (slot, &weight) in row.iter().enumerate() {
            if !weight.is_finite() {
                return Err(FlatSkinWeightError::NonFiniteWeight { vertex, slot });
            }
            if !(0.0..=1.0).contains(&weight) {
                return Err(FlatSkinWeightError::WeightOutOfRange {
                    vertex,
                    slot,
                    weight_bits: weight.to_bits(),
                });
            }
            // Source checks the weight first, then optional joint, even for
            // zero-weight slots. Earlier row/slot failures win.
            if let Some(joints) = joints {
                let joint = joints.indices[vertex * 4 + slot];
                if !joint.is_finite()
                    || joint.fract() != 0.0
                    || joint < 0.0
                    || joint >= joints.count
                {
                    return Err(FlatSkinWeightError::JointOutOfRange {
                        vertex,
                        slot,
                        joint_bits: joint.to_bits(),
                    });
                }
            }
            sum += weight;
        }
        if sum == 0.0 && !keep_first_on_zero {
            return Err(FlatSkinWeightError::NoInfluence { vertex });
        }
        if (sum - 1.0).abs() > policy.epsilon() {
            corrections.push((vertex, sum));
        }
    }
    Ok(corrections)
}

/// Exact ordered list of valid rows requiring solver correction. Absent
/// geometry position count is distinct from a legitimate zero-row mesh;
/// absent optional joint validation is not a fabricated joint count.
pub fn find_solver_vertices_with_incorrect_weight_sum(
    position_count: Option<f64>,
    weights: &[f64],
    joints: Option<FlatJointValidation<'_>>,
) -> Result<Vec<usize>, FlatSkinWeightError> {
    Ok(validated_corrections(
        position_count,
        weights,
        joints,
        NormalizePolicy::AutoSkin,
        false,
    )?
    .into_iter()
    .map(|(vertex, _)| vertex)
    .collect())
}

fn apply_corrections(weights: &mut [f64], corrections: &[(usize, f64)]) {
    for &(vertex, sum) in corrections {
        let row = &mut weights[vertex * 4..vertex * 4 + 4];
        if sum == 0.0 {
            // Explicit existing manual-paint policy: retain the already
            // validated first joint; never introduce a new or guessed ID.
            row.copy_from_slice(&[1., 0., 0., 0.]);
        } else {
            for weight in row {
                *weight /= sum;
            }
        }
    }
}

/// Validate every row/slot before touching even the first correction. Do
/// not change joint IDs/order or normalized rows; signed zero remains exact.
pub fn normalize_solver_flat_weights(
    position_count: Option<f64>,
    weights: &mut [f64],
    joints: Option<FlatJointValidation<'_>>,
) -> Result<(), FlatSkinWeightError> {
    let corrections = validated_corrections(
        position_count,
        weights,
        joints,
        NormalizePolicy::AutoSkin,
        false,
    )?;
    apply_corrections(weights, &corrections);
    Ok(())
}

/// Same authoritative normalization with an ordered report of changed rows.
/// Only a disposable Rust chunk may be mutated by the bridge; the host
/// publishes all changed rows after every chunk has succeeded.
pub fn normalize_solver_flat_weights_with_report(
    position_count: Option<f64>,
    weights: &mut [f64],
    joints: Option<FlatJointValidation<'_>>,
) -> Result<Vec<usize>, FlatSkinWeightError> {
    let corrections = validated_corrections(
        position_count,
        weights,
        joints,
        NormalizePolicy::AutoSkin,
        false,
    )?;
    apply_corrections(weights, &corrections);
    Ok(corrections.into_iter().map(|(vertex, _)| vertex).collect())
}

/// Manual painting uses its historical 1e-6 threshold and, only for a valid
/// all-zero row, preserves the existing first slot joint at full influence.
/// Every joint and weight is validated before any row changes, unlike the
/// former browser loop. Automatic skinning continues to refuse zero rows.
pub fn normalize_paint_flat_weights_with_report(
    position_count: Option<f64>,
    weights: &mut [f64],
    joints: FlatJointValidation<'_>,
) -> Result<Vec<usize>, FlatSkinWeightError> {
    let corrections = validated_corrections(
        position_count,
        weights,
        Some(joints),
        NormalizePolicy::Paint,
        true,
    )?;
    apply_corrections(weights, &corrections);
    Ok(corrections.into_iter().map(|(vertex, _)| vertex).collect())
}
