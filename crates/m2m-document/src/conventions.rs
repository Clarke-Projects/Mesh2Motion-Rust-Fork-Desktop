//! Pure local transform conventions, ported from the exact frontend
//! `animation-document/conventions.ts` contract. These functions do not
//! validate an AnimationDocument or mutate scene/runtime state.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConventionError {
    QuaternionArity { actual: usize },
    QuaternionNorm,
    VectorArityMismatch { left: usize, right: usize },
}

impl fmt::Display for ConventionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QuaternionArity { actual } => {
                write!(formatter, "quaternion must have 4 values, got {actual}")
            }
            Self::QuaternionNorm => {
                formatter.write_str("cannot normalize a zero-length or non-finite quaternion")
            }
            Self::VectorArityMismatch { .. } => {
                formatter.write_str("lerp_vector: vector length mismatch")
            }
        }
    }
}

impl std::error::Error for ConventionError {}

/// Normalize a local XYZW quaternion. Match the frontend's ordered sum of
/// squares (including its finite overflow/underflow refusal); changing to a
/// hypot/scaled norm would not be transparent for extreme numeric inputs.
pub fn normalize_quaternion(values: &[f64]) -> Result<[f64; 4], ConventionError> {
    let [x, y, z, w]: [f64; 4] =
        values
            .try_into()
            .map_err(|_| ConventionError::QuaternionArity {
                actual: values.len(),
            })?;
    let length = (x * x + y * y + z * z + w * w).sqrt();
    if !length.is_finite() || length == 0.0 {
        return Err(ConventionError::QuaternionNorm);
    }
    Ok([x / length, y / length, z / length, w / length])
}

/// Local identity quaternion in XYZW order.
pub const fn identity_quaternion() -> [f64; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// Shortest-arc spherical interpolation with the same strict `dot > 0.9995`
/// linear fallback as the frontend. `t` is not clamped: the pure helper
/// accepts extrapolation and lets normalization reject non-finite output.
pub fn slerp_quaternion(a: &[f64], b: &[f64], t: f64) -> Result<[f64; 4], ConventionError> {
    let a = normalize_quaternion(a)?;
    let mut b = normalize_quaternion(b)?;
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        b = b.map(|value| -value);
        dot = -dot;
    }
    if dot > 0.9995 {
        let values: [f64; 4] = std::array::from_fn(|i| a[i] + t * (b[i] - a[i]));
        return normalize_quaternion(&values);
    }
    let theta_0 = dot.clamp(-1.0, 1.0).acos();
    let theta = theta_0 * t;
    let sin_theta_0 = theta_0.sin();
    let scale_a = (theta_0 - theta).sin() / sin_theta_0;
    let scale_b = theta.sin() / sin_theta_0;
    let values: [f64; 4] = std::array::from_fn(|i| scale_a * a[i] + scale_b * b[i]);
    normalize_quaternion(&values)
}

/// Equal-length vector interpolation, preserving the frontend's pure
/// arithmetic (including IEEE non-finite results). Domain callers such as
/// `evaluate_document_at_time` retain their stricter finite-input/output gate.
pub fn lerp_vector(a: &[f64], b: &[f64], t: f64) -> Result<Vec<f64>, ConventionError> {
    if a.len() != b.len() {
        return Err(ConventionError::VectorArityMismatch {
            left: a.len(),
            right: b.len(),
        });
    }
    Ok(a.iter().zip(b).map(|(x, y)| x + t * (y - x)).collect())
}
