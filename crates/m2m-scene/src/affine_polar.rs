//! Proper polar orientation of actual affine transforms and local rotation
//! solve under a fixed positive local diagonal scale. No TRS approximation,
//! uniformization, reflected rotation, or modification of the input affine.
use crate::Affine64;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolarError {
    NonFinite,
    Singular,
    Improper,
    IllConditioned,
    NonPositiveScale,
    InvalidDesiredRotation,
    NoConvergence,
    Residual,
}
const MAX_INVERSE_COMPONENT: f64 = 1e8;
const ORTHOGONAL_EPS: f64 = 128. * f64::EPSILON;
const RESIDUAL_EPS: f64 = 1e-10;
const MAX_STEPS: usize = 64;
fn linear(mut a: Affine64) -> Affine64 {
    a.0[9..].fill(0.);
    a
}
fn max_linear(a: Affine64) -> f64 {
    a.0[..9].iter().map(|x| x.abs()).fold(0., f64::max)
}
fn det(a: Affine64) -> f64 {
    let [a, d, g, b, e, h, c, f, i, _, _, _] = a.0;
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
}
fn transpose(a: Affine64) -> Affine64 {
    let mut m = Affine64::IDENTITY;
    for c in 0..3 {
        for r in 0..3 {
            m.0[3 * c + r] = a.0[3 * r + c];
        }
    }
    m
}
fn max_difference(a: Affine64, b: Affine64) -> f64 {
    a.0[..9]
        .iter()
        .zip(&b.0[..9])
        .map(|(x, y)| (x - y).abs())
        .fold(0., f64::max)
}
fn proper_orthogonal(a: Affine64) -> bool {
    a.finite()
        && max_difference(transpose(a).compose(a), Affine64::IDENTITY) <= ORTHOGONAL_EPS
        && (det(a) - 1.).abs() <= ORTHOGONAL_EPS
}
fn positive_symmetric(h: Affine64) -> bool {
    let mag = max_linear(h);
    if !h.finite() || mag <= 0. || max_difference(h, transpose(h)) > RESIDUAL_EPS * mag {
        return false;
    }
    // Normalize to avoid dimensional overflow/underflow; Sylvester's
    // criterion certifies positive leading minors of symmetric stretch.
    let mut s = h;
    for x in &mut s.0[..9] {
        *x /= mag;
    }
    let a = s.0[0];
    let b = 0.5 * (s.0[1] + s.0[3]);
    let d = s.0[4];
    a > 0. && a * d - b * b > 0. && det(s) > 0.
}
/// R from A=R H, with R proper orthogonal and H symmetric positive.
/// Positive uniform magnitude is factored for stable arithmetic and does
/// not change polar orientation. Actual translation/stretch are not edited.
pub fn proper_polar_matrix(a: Affine64) -> Result<Affine64, PolarError> {
    if !a.finite() {
        return Err(PolarError::NonFinite);
    }
    let mut a = linear(a);
    let scale = max_linear(a);
    if scale <= 0. {
        return Err(PolarError::Singular);
    }
    for x in &mut a.0[..9] {
        *x /= scale
    }
    let determinant = det(a);
    if !determinant.is_finite() {
        return Err(PolarError::NonFinite);
    }
    if determinant == 0. {
        return Err(PolarError::Singular);
    }
    if determinant < 0. {
        return Err(PolarError::Improper);
    }
    let inv = a.inverse().ok_or(PolarError::Singular)?;
    if max_linear(inv) > MAX_INVERSE_COMPONENT {
        return Err(PolarError::IllConditioned);
    }
    let mut x = a;
    for _ in 0..MAX_STEPS {
        let inv_t = transpose(x.inverse().ok_or(PolarError::Singular)?);
        let mut next = Affine64::IDENTITY;
        for i in 0..9 {
            next.0[i] = 0.5 * (x.0[i] + inv_t.0[i]);
        }
        if !next.finite() {
            return Err(PolarError::NonFinite);
        }
        if proper_orthogonal(next) {
            let stretch = transpose(next).compose(a);
            if !positive_symmetric(stretch)
                || max_difference(next.compose(stretch), a) > RESIDUAL_EPS
            {
                return Err(PolarError::Residual);
            }
            return Ok(next);
        }
        x = next;
    }
    Err(PolarError::NoConvergence)
}
/// Given actual parent affine A, proper desired world polar rotation R,
/// and fixed positive local scale S, solve pure local proper rotation Q.
/// Let B=S^-1 R^T A=H U (left polar, H SPD). Choose Q=U^T:
/// R^T A Q S = S H S, SPD, hence polar(A Q S)=R exactly.
/// This does not claim that arbitrary desired *world affine* has a TRS
/// representation; only proper orientation is constrained. Authored local
/// scale and translation remain exactly unchanged by the caller.
pub fn local_rotation_matrix_for_world_polar(
    parent: Affine64,
    desired: Affine64,
    scale: [f64; 3],
) -> Result<Affine64, PolarError> {
    if !parent.finite() || !desired.finite() {
        return Err(PolarError::NonFinite);
    }
    if scale.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err(PolarError::NonPositiveScale);
    }
    let a = linear(parent);
    let r = linear(desired);
    if !proper_orthogonal(r) {
        return Err(PolarError::InvalidDesiredRotation);
    }
    let mut b = transpose(r).compose(a);
    for c in 0..3 {
        for (row, factor) in scale.iter().enumerate() {
            b.0[3 * c + row] /= factor;
        }
    }
    let q = transpose(proper_polar_matrix(b)?);
    let mut local = q;
    for (c, factor) in scale.iter().enumerate() {
        for row in 0..3 {
            local.0[3 * c + row] *= factor;
        }
    }
    let realized = proper_polar_matrix(a.compose(local))?;
    if max_difference(realized, r) > RESIDUAL_EPS {
        return Err(PolarError::Residual);
    }
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rz(theta: f64) -> Affine64 {
        let (s, c) = theta.sin_cos();
        Affine64([c, s, 0., -s, c, 0., 0., 0., 1., 0., 0., 0.])
    }
    fn ry(theta: f64) -> Affine64 {
        let (s, c) = theta.sin_cos();
        Affine64([c, 0., -s, 0., 1., 0., s, 0., c, 0., 0., 0.])
    }
    fn diag(s: [f64; 3]) -> Affine64 {
        Affine64([s[0], 0., 0., 0., s[1], 0., 0., 0., s[2], 0., 0., 0.])
    }
    #[test]
    fn known_rotation_and_spd_shear() {
        let r = rz(0.7).compose(ry(-0.4));
        let h = Affine64([2., 0.3, -0.2, 0.3, 1.3, 0.1, -0.2, 0.1, 0.9, 0., 0., 0.]);
        assert!(max_difference(proper_polar_matrix(r.compose(h)).unwrap(), r) < 1e-12);
    }
    #[test]
    fn nonuniform_hierarchy_fixed_local_scale_exact_world_orientation() {
        let a = rz(0.8)
            .compose(diag([2., 0.4, 1.1]))
            .compose(ry(-0.8))
            .compose(diag([0.6, 1.2, 1.7]));
        let r = ry(0.6).compose(rz(-1.1));
        let s = [1.4, 0.8, 0.35];
        let q = local_rotation_matrix_for_world_polar(a, r, s).unwrap();
        let actual = a.compose(q.compose(diag(s)));
        assert!(max_difference(proper_polar_matrix(actual).unwrap(), r) < 1e-12);
        // The naive parent polar quaternion inverse is not sufficient with
        // both anisotropic parent and fixed anisotropic local scale.
        let naive = transpose(proper_polar_matrix(a).unwrap()).compose(r);
        assert!(
            max_difference(
                proper_polar_matrix(a.compose(naive.compose(diag(s)))).unwrap(),
                r
            ) > 0.01
        );
        let h = transpose(r).compose(actual);
        assert!(positive_symmetric(h));
        assert!(proper_orthogonal(q));
    }
    #[test]
    fn uniform_parent_reduces_to_old_rotation_math_and_extreme_magnitude() {
        let a = rz(-0.5).compose(diag([2., 2., 2.]));
        let r = ry(0.7);
        let s = [1., 1., 1.];
        assert!(
            max_difference(
                local_rotation_matrix_for_world_polar(a, r, s).unwrap(),
                transpose(rz(-0.5)).compose(r)
            ) < 1e-12
        );
        assert!(
            max_difference(
                proper_polar_matrix(r.compose(diag([1e-200; 3]))).unwrap(),
                r
            ) < 1e-12
        );
        assert!(
            max_difference(proper_polar_matrix(r.compose(diag([1e200; 3]))).unwrap(), r) < 1e-12
        );
    }
    #[test]
    fn singular_reflected_ill_conditioned_and_invalid_scale_refuse() {
        assert_eq!(
            proper_polar_matrix(diag([1., 0., 1.])),
            Err(PolarError::Singular)
        );
        assert_eq!(
            proper_polar_matrix(diag([-1., 1., 1.])),
            Err(PolarError::Improper)
        );
        assert_eq!(
            proper_polar_matrix(diag([1., 1e-12, 1.])),
            Err(PolarError::IllConditioned)
        );
        assert_eq!(
            local_rotation_matrix_for_world_polar(
                Affine64::IDENTITY,
                Affine64::IDENTITY,
                [1., -1., 1.]
            ),
            Err(PolarError::NonPositiveScale)
        );
        assert_eq!(
            local_rotation_matrix_for_world_polar(Affine64::IDENTITY, diag([2., 1., 1.]), [1.; 3]),
            Err(PolarError::InvalidDesiredRotation)
        );
    }
}
