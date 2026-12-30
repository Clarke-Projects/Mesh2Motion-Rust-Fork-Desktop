//! Resolved geometry-space affine influence evaluation only. No codec,
//! bind-space acquisition, cluster ordering inference, palette adaptation,
//! render normals or runtime ownership is implemented in this module.
//!
//! Mathematical scope: Autodesk's ViewScene linear deformation example
//! (2020 SDK), and FbxCluster link-mode API:
//! https://help.autodesk.com/cloudhelp/2020/ENU/FBX-API-Reference/cpp_ref/_view_scene_2_draw_scene_8cxx-example.html
//! https://help.autodesk.com/cloudhelp/2020/ENU/FBX-API-Reference/cpp_ref/class_fbx_cluster.html
//!
//! Normalized: weighted transformed points divided by the total influence.
//! Total-one: weighted transformed points plus the unassigned rest fraction
//! (as in ViewScene; the class API requires total 1, so a codec must decide
//! whether partial totals are admitted using source evidence). Additive:
//! ordered product of affine displacements, each interpolated from identity
//! by its authored scalar, which may exceed 1. This is not a weighted sum;
//! rotating/scaling influences need not commute. An associate-adjusted
//! geometry-space matrix must already have been independently established.
//! Do not substitute these formulas for dual-quaternion or blended skinning.

use crate::Affine64;

const MAX_ROW: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearLinkMode {
    Normalize,
    TotalOneResidual,
    AdditiveOrdered,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedLinearInfluence {
    pub transform: Affine64,
    pub weight: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearDeformationError {
    ResourceLimit,
    NonfiniteInput,
    NegativeWeight,
    TotalOneAboveOne,
    NonfiniteResult,
}

/// Returns one evaluated geometry-space point. An empty/all-zero row remains
/// at rest. The caller supplies influences in actual source application order;
/// this function neither sorts nor deduplicates them. Negative weights and
/// total-one sums above one are outside this source-independent qualified
/// domain, rather than silently clamped or renormalized.
pub fn evaluate_linear_influences(
    mode: LinearLinkMode,
    rest: [f64; 3],
    row: &[ResolvedLinearInfluence],
) -> Result<[f64; 3], LinearDeformationError> {
    use LinearDeformationError as E;
    if row.len() > MAX_ROW {
        return Err(E::ResourceLimit);
    }
    if !rest.iter().all(|v| v.is_finite())
        || row
            .iter()
            .any(|i| !i.transform.finite() || !i.weight.is_finite())
    {
        return Err(E::NonfiniteInput);
    }
    if row.iter().any(|i| i.weight < 0.) {
        return Err(E::NegativeWeight);
    }

    let result = if mode == LinearLinkMode::AdditiveOrdered {
        let mut p = rest;
        for i in row.iter().filter(|i| i.weight != 0.) {
            let moved = i.transform.transform_point(p);
            // Apply one interpolated affine operator to the previously
            // transformed point; mathematically (I + w(M-I)) * p.
            p = std::array::from_fn(|k| p[k] + i.weight * (moved[k] - p[k]));
            if !p.iter().all(|v| v.is_finite()) {
                return Err(E::NonfiniteResult);
            }
        }
        p
    } else {
        let mut sum = 0.;
        let mut weighted = [0.; 3];
        for i in row.iter().filter(|i| i.weight != 0.) {
            sum += i.weight;
            let moved = i.transform.transform_point(rest);
            weighted = std::array::from_fn(|k| weighted[k] + i.weight * moved[k]);
            if !sum.is_finite() || !weighted.iter().all(|v| v.is_finite()) {
                return Err(E::NonfiniteResult);
            }
        }
        if sum == 0. {
            rest
        } else if mode == LinearLinkMode::Normalize {
            weighted.map(|v| v / sum)
        } else {
            if sum > 1. {
                return Err(E::TotalOneAboveOne);
            }
            std::array::from_fn(|k| weighted[k] + (1. - sum) * rest[k])
        }
    };
    result
        .iter()
        .all(|v| v.is_finite())
        .then_some(result)
        .ok_or(E::NonfiniteResult)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn i(transform: Affine64, weight: f64) -> ResolvedLinearInfluence {
        ResolvedLinearInfluence { transform, weight }
    }
    #[test]
    fn independent_closed_form_translation_corpus() {
        let p = [2., -3., 4.];
        let a = [4., 2., -1.];
        let b = [-2., 1., 8.];
        for wa in [0., 0.125, 0.25, 0.5, 0.75, 1., 2.] {
            for wb in [0., 0.125, 0.25, 0.5, 0.75, 1., 2.] {
                let row = [
                    i(Affine64::translation(a), wa),
                    i(Affine64::translation(b), wb),
                ];
                let d: [f64; 3] = std::array::from_fn(|k| wa * a[k] + wb * b[k]);
                let add = std::array::from_fn(|k| p[k] + d[k]);
                assert_eq!(
                    evaluate_linear_influences(LinearLinkMode::AdditiveOrdered, p, &row),
                    Ok(add)
                );
                if wa + wb <= 1. {
                    assert_eq!(
                        evaluate_linear_influences(LinearLinkMode::TotalOneResidual, p, &row),
                        Ok(add)
                    );
                } else {
                    assert_eq!(
                        evaluate_linear_influences(LinearLinkMode::TotalOneResidual, p, &row),
                        Err(LinearDeformationError::TotalOneAboveOne)
                    );
                }
                let normalized: [f64; 3] = std::array::from_fn(|k| {
                    p[k] + if wa + wb == 0. { 0. } else { d[k] / (wa + wb) }
                });
                let actual =
                    evaluate_linear_influences(LinearLinkMode::Normalize, p, &row).unwrap();
                for k in 0..3 {
                    assert!((actual[k] - normalized[k]).abs() < 1e-14);
                }
            }
        }
    }
    #[test]
    fn ordered_rotation_and_translation_are_not_a_linear_sum() {
        // Rz(90) and translate +2X, both at half influence. On (2,0,1)
        // half rotation gives (1,1,1), then half translation (2,1,1).
        // Reverse: (3,0,1) then half rotation gives (1.5,1.5,1).
        let rot = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
        let tx = Affine64::translation([2., 0., 0.]);
        let row = [i(rot, 0.5), i(tx, 0.5)];
        let p = [2., 0., 1.];
        assert_eq!(
            evaluate_linear_influences(LinearLinkMode::AdditiveOrdered, p, &row).unwrap(),
            [2., 1., 1.]
        );
        assert_eq!(
            evaluate_linear_influences(LinearLinkMode::AdditiveOrdered, p, &[row[1], row[0]])
                .unwrap(),
            [1.5, 1.5, 1.]
        );
        assert_eq!(
            evaluate_linear_influences(LinearLinkMode::Normalize, p, &row).unwrap(),
            [2., 1., 1.]
        );
        // Distinct point where additive order also differs from normalization.
        let row = [i(tx, 0.5), i(rot, 0.5)];
        assert_ne!(
            evaluate_linear_influences(LinearLinkMode::AdditiveOrdered, p, &row),
            evaluate_linear_influences(LinearLinkMode::Normalize, p, &row)
        );
    }
    #[test]
    fn rest_fraction_and_unsummed_weights_not_normalized_away() {
        let row = [i(Affine64::translation([2., 0., 0.]), 0.25)];
        let p = [1., 2., 3.];
        assert_eq!(
            evaluate_linear_influences(LinearLinkMode::Normalize, p, &row).unwrap(),
            [3., 2., 3.]
        );
        assert_eq!(
            evaluate_linear_influences(LinearLinkMode::TotalOneResidual, p, &row).unwrap(),
            [1.5, 2., 3.]
        );
        assert_eq!(
            evaluate_linear_influences(
                LinearLinkMode::AdditiveOrdered,
                p,
                &[i(row[0].transform, 2.)]
            )
            .unwrap(),
            [5., 2., 3.]
        );
    }
    #[test]
    fn zero_row_and_typed_refusals() {
        use LinearDeformationError as E;
        for mode in [
            LinearLinkMode::Normalize,
            LinearLinkMode::TotalOneResidual,
            LinearLinkMode::AdditiveOrdered,
        ] {
            let p = [1., 2., 3.];
            assert_eq!(evaluate_linear_influences(mode, p, &[]), Ok(p));
            assert_eq!(
                evaluate_linear_influences(mode, p, &[i(Affine64::IDENTITY, -0.)]),
                Ok(p)
            );
            assert_eq!(
                evaluate_linear_influences(mode, p, &[i(Affine64::IDENTITY, -0.1)]),
                Err(E::NegativeWeight)
            );
            assert_eq!(
                evaluate_linear_influences(mode, p, &[i(Affine64::IDENTITY, f64::NAN)]),
                Err(E::NonfiniteInput)
            );
            assert_eq!(
                evaluate_linear_influences(mode, [f64::INFINITY, 0., 0.], &[]),
                Err(E::NonfiniteInput)
            );
            assert_eq!(
                evaluate_linear_influences(mode, p, &vec![i(Affine64::IDENTITY, 0.); MAX_ROW + 1]),
                Err(E::ResourceLimit)
            );
            let bad = Affine64::translation([f64::INFINITY, 0., 0.]);
            assert_eq!(
                evaluate_linear_influences(mode, p, &[i(bad, 0.)]),
                Err(E::NonfiniteInput)
            );
            let huge = Affine64::translation([f64::MAX, 0., 0.]);
            assert_eq!(
                evaluate_linear_influences(mode, p, &[i(huge, 2.)]),
                Err(E::NonfiniteResult)
            );
        }
    }
}

/// DQ is a rigid-transform method. Do not silently drop scaling/shear or
/// use an arbitrary identity rotation for a nonrigid palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualQuaternionDeformationError {
    ResourceLimit,
    NonfiniteInput,
    InvalidWeight,
    NonrigidTransform,
    DegenerateRotation,
    NonfiniteResult,
}
type Quaternion = [f64; 4];
fn dot4(a: Quaternion, b: Quaternion) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn conjugate(q: Quaternion) -> Quaternion {
    [-q[0], -q[1], -q[2], q[3]]
}
fn mul_q(a: Quaternion, b: Quaternion) -> Quaternion {
    let [x, y, z, w] = a;
    let [u, v, t, s] = b;
    [
        w * u + x * s + y * t - z * v,
        w * v - x * t + y * s + z * u,
        w * t + x * v - y * u + z * s,
        w * s - x * u - y * v - z * t,
    ]
}
fn q_pure(p: [f64; 3]) -> Quaternion {
    [p[0], p[1], p[2], 0.]
}

/// Blend rigid, geometry-space cluster transforms with hemisphere correction.
/// The source cluster order must be supplied by the caller. DQ's normalization
/// is homogeneous in a common positive scale; normalized source weights
/// are explicitly enforced by canonical binding validation.
/// The returned geometry-space position can be mapped to world once by the
/// actual mesh transform; never blend world matrices and then add rest in
/// incompatible coordinate spaces.
pub fn evaluate_dual_quaternion_influences(
    rest: [f64; 3],
    row: &[ResolvedLinearInfluence],
) -> Result<[f64; 3], DualQuaternionDeformationError> {
    use DualQuaternionDeformationError as E;
    if row.len() > MAX_ROW {
        return Err(E::ResourceLimit);
    }
    if !rest.iter().all(|v| v.is_finite())
        || row
            .iter()
            .any(|i| !i.transform.finite() || !i.weight.is_finite())
    {
        return Err(E::NonfiniteInput);
    }
    let sum: f64 = row.iter().map(|i| i.weight).sum();
    if row.iter().any(|i| i.weight < 0.) || !sum.is_finite() || (sum - 1.).abs() > 1e-6 {
        return Err(E::InvalidWeight);
    }
    let mut real = [0.; 4];
    let mut dual = [0.; 4];
    for i in row.iter().filter(|i| i.weight > 0.) {
        let trs = crate::local_trs_for_world(Affine64::IDENTITY, i.transform, [1.; 3])
            .map_err(|_| E::NonrigidTransform)?;
        let r = trs.rotation;
        let d = mul_q(q_pure(trs.translation), r).map(|x| x * 0.5);
        let sign = if dot4(real, r) < 0. { -1. } else { 1. };
        let weight = i.weight * sign;
        real = std::array::from_fn(|k| real[k] + r[k] * weight);
        dual = std::array::from_fn(|k| dual[k] + d[k] * weight);
    }
    let len = dot4(real, real).sqrt();
    if !len.is_finite() || len <= f64::EPSILON {
        return Err(E::DegenerateRotation);
    }
    real = real.map(|x| x / len);
    dual = dual.map(|x| x / len);
    // Enforce the unit dual quaternion constraint before extracting
    // translation. Parallel dual component cannot affect translation.
    let parallel = dot4(real, dual);
    dual = std::array::from_fn(|k| dual[k] - parallel * real[k]);
    let rotated = mul_q(mul_q(real, q_pure(rest)), conjugate(real));
    let translated = mul_q(dual, conjugate(real));
    let result = std::array::from_fn(|k| rotated[k] + 2. * translated[k]);
    result
        .iter()
        .all(|v| v.is_finite())
        .then_some(result)
        .ok_or(E::NonfiniteResult)
}

pub fn evaluate_blended_dual_quaternion(
    rest: [f64; 3],
    row: &[ResolvedLinearInfluence],
    blend: f64,
) -> Result<[f64; 3], DualQuaternionDeformationError> {
    use DualQuaternionDeformationError as E;
    if !(0. ..=1.).contains(&blend) {
        return Err(E::InvalidWeight);
    }
    let dq = evaluate_dual_quaternion_influences(rest, row)?;
    let linear = evaluate_linear_influences(LinearLinkMode::Normalize, rest, row)
        .map_err(|_| E::NonfiniteResult)?;
    let result = std::array::from_fn(|k| (1. - blend) * linear[k] + blend * dq[k]);
    result
        .iter()
        .all(|v| v.is_finite())
        .then_some(result)
        .ok_or(E::NonfiniteResult)
}

#[cfg(test)]
mod dual_tests {
    use super::*;
    fn i(transform: Affine64, weight: f64) -> ResolvedLinearInfluence {
        ResolvedLinearInfluence { transform, weight }
    }
    fn rz(a: f64) -> Affine64 {
        let (s, c) = a.sin_cos();
        Affine64([c, s, 0., -s, c, 0., 0., 0., 1., 0., 0., 0.])
    }
    #[test]
    fn rigid_blending_prevents_linear_collapse_and_preserves_endpoints() {
        let a = std::f64::consts::PI / 3.;
        let row = [i(rz(a), 0.5), i(rz(-a), 0.5)];
        let p = [1., 0., 0.];
        let dq = evaluate_dual_quaternion_influences(p, &row).unwrap();
        let lin = evaluate_linear_influences(LinearLinkMode::Normalize, p, &row).unwrap();
        for (result, expected) in [
            (dq, [1., 0., 0.]),
            (lin, [0.5, 0., 0.]),
            (
                evaluate_blended_dual_quaternion(p, &row, 0.5).unwrap(),
                [0.75, 0., 0.],
            ),
        ] {
            for (x, y) in result.into_iter().zip(expected) {
                assert!((x - y).abs() < 2e-14);
            }
        }
    }
    #[test]
    fn exact_translation_and_hemisphere() {
        let row = [
            i(Affine64::translation([2., 0., 0.]), 0.25),
            i(Affine64::translation([4., 0., 0.]), 0.75),
        ];
        assert_eq!(
            evaluate_dual_quaternion_influences([1., 2., 3.], &row).unwrap(),
            [4.5, 2., 3.]
        );
        let a = 179_f64.to_radians();
        let q = evaluate_dual_quaternion_influences([1., 0., 0.], &[i(rz(a), 0.5), i(rz(-a), 0.5)])
            .unwrap();
        assert!((q[0] + 1.).abs() < 1e-12 && q[1].abs() < 1e-12);
    }
    #[test]
    fn refuses_nonrigid_and_bad_weight_not_approximate() {
        let mut scale = Affine64::IDENTITY;
        scale.0[0] = 2.;
        assert_eq!(
            evaluate_dual_quaternion_influences([1., 0., 0.], &[i(scale, 1.)]),
            Err(DualQuaternionDeformationError::NonrigidTransform)
        );
        assert_eq!(
            evaluate_dual_quaternion_influences([1., 0., 0.], &[i(Affine64::IDENTITY, 0.5)]),
            Err(DualQuaternionDeformationError::InvalidWeight)
        );
    }
}
