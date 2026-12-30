//! Bounded damped least-squares step for a local linearized pose correction.
//!
//! The caller supplies the measured residual and Jacobian in a consistent
//! coordinate system. This is a linear algebra primitive, not a rig mapper
//! or a guarantee of safe deformation. Actual nonlinear trial poses must be
//! checked by the caller before accepting a step.
use std::fmt;

const MAX_DOF: usize = 192;
const MAX_ROWS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StrainStepError {
    Dimensions,
    NonFinite,
    InvalidDamping,
    IllConditioned,
}
impl fmt::Display for StrainStepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "adaptive strain step: {self:?}")
    }
}
impl std::error::Error for StrainStepError {}

#[derive(Clone, Debug)]
pub struct StrainStep {
    pub increment: Vec<f64>,
    /// tr(J (JᵀJ + λI)⁻¹ Jᵀ), using the actual weighted Jacobian.
    /// Effective dimension of this *local* regularized linear model only.
    pub effective_dof: Option<f64>,
}

/// Minimize ||J δ + residual||² + λ ||δ - preferred_increment||².
/// All rows are already scaled by the square root of the caller's weights.
/// No matrix inverse is formed. EDF, when requested, uses the same
/// Cholesky factor and a sum of diagonal inverse entries from triangular
/// solves. The result is not a nonlinear acceptance decision.
pub fn damped_step(
    residual: &[f64],
    jacobian: &[f64],
    preferred_increment: &[f64],
    damping: f64,
    measure_edf: bool,
) -> Result<StrainStep, StrainStepError> {
    use StrainStepError::*;
    let n = preferred_increment.len();
    let m = residual.len();
    if !(1..=MAX_DOF).contains(&n) || !(1..=MAX_ROWS).contains(&m) || jacobian.len() != n * m {
        return Err(Dimensions);
    }
    if !damping.is_finite() || damping <= 0. {
        return Err(InvalidDamping);
    }
    if residual
        .iter()
        .chain(jacobian)
        .chain(preferred_increment)
        .any(|v| !v.is_finite())
    {
        return Err(NonFinite);
    }
    let mut lower = vec![0.; n * n];
    let mut rhs = preferred_increment
        .iter()
        .map(|&v| damping * v)
        .collect::<Vec<_>>();
    for (row, &r) in jacobian.chunks_exact(n).zip(residual) {
        for i in 0..n {
            rhs[i] -= row[i] * r;
            for j in 0..=i {
                lower[i * n + j] += row[i] * row[j];
            }
        }
    }
    // Cholesky factorization, overwriting only the lower triangle.
    // Reject nonfinite or nonpositive pivots instead of accepting an
    // unstable pose. The damping is explicit; never silently increase it.
    for i in 0..n {
        lower[i * n + i] += damping;
        for j in 0..=i {
            let mut value = lower[i * n + j];
            for k in 0..j {
                value -= lower[i * n + k] * lower[j * n + k];
            }
            if !value.is_finite() || (i == j && value <= 0.) {
                return Err(IllConditioned);
            }
            lower[i * n + j] = if i == j {
                value.sqrt()
            } else {
                value / lower[j * n + j]
            };
        }
    }
    let solve = |v: &mut [f64]| -> Result<(), StrainStepError> {
        for i in 0..n {
            for j in 0..i {
                v[i] -= lower[i * n + j] * v[j];
            }
            v[i] /= lower[i * n + i];
        }
        for i in (0..n).rev() {
            for j in i + 1..n {
                v[i] -= lower[j * n + i] * v[j];
            }
            v[i] /= lower[i * n + i];
        }
        if v.iter().any(|v| !v.is_finite()) {
            return Err(IllConditioned);
        }
        Ok(())
    };
    solve(&mut rhs)?;
    let effective_dof = if measure_edf {
        let mut diagonal_inverse_trace = 0.;
        let mut basis = vec![0.; n];
        for i in 0..n {
            basis.fill(0.);
            basis[i] = 1.;
            solve(&mut basis)?;
            diagonal_inverse_trace += basis[i];
        }
        let edf = n as f64 - damping * diagonal_inverse_trace;
        let upper = n.min(m) as f64;
        // Correct only insignificant roundoff at the mathematical bounds.
        if !edf.is_finite() || edf < -1e-8 || edf > upper + 1e-8 {
            return Err(IllConditioned);
        }
        Some(edf.clamp(0., upper))
    } else {
        None
    };
    Ok(StrainStep {
        increment: rhs,
        effective_dof,
    })
}

/// Parent-to-world linear transform times the current joint rotation,
/// excluding its local scale. Rows use xyz order. This represents a local
/// *right-multiplied* rotation increment, even under affine parent scaling.
#[derive(Clone, Copy, Debug)]
pub struct AffineRotationBasis {
    forward: [[f64; 3]; 3],
    inverse: [[f64; 3]; 3],
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn mul3(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|r| dot3(r, v))
}

impl AffineRotationBasis {
    pub fn new(forward: [[f64; 3]; 3]) -> Result<Self, StrainStepError> {
        use StrainStepError::*;
        if forward.iter().flatten().any(|v| !v.is_finite()) {
            return Err(NonFinite);
        }
        let max = forward.iter().flatten().map(|x| x.abs()).fold(0., f64::max);
        if max <= 0. {
            return Err(IllConditioned);
        }
        let scaled = forward.map(|row| row.map(|v| v / max));
        let cof = [
            cross3(scaled[1], scaled[2]),
            cross3(scaled[2], scaled[0]),
            cross3(scaled[0], scaled[1]),
        ];
        let det = dot3(scaled[0], cof[0]);
        if !det.is_finite() || det.abs() <= 1e-12 {
            return Err(IllConditioned);
        }
        let inverse = std::array::from_fn(|i| std::array::from_fn(|j| (cof[j][i] / det) / max));
        if inverse.iter().flatten().any(|v| !v.is_finite()) {
            return Err(IllConditioned);
        }
        Ok(Self { forward, inverse })
    }

    /// Signed projection derivative of a weighted affected offset difference,
    /// in actual world space. Unlike a log-length derivative it is defined
    /// at coincident contact and uses the caller's reviewed unit normal.
    pub fn projected_offset_derivative(
        self,
        world_normal: [f64; 3],
        affected_offset_a: [f64; 3],
        affected_offset_b: [f64; 3],
    ) -> Result<[f64; 3], StrainStepError> {
        if world_normal
            .iter()
            .chain(&affected_offset_a)
            .chain(&affected_offset_b)
            .any(|v| !v.is_finite())
            || (dot3(world_normal, world_normal) - 1.).abs() > 1e-6
        {
            return Err(StrainStepError::NonFinite);
        }
        let local = mul3(
            self.inverse,
            std::array::from_fn(|i| affected_offset_a[i] - affected_offset_b[i]),
        );
        let d = std::array::from_fn(|i| {
            let axis = std::array::from_fn(|j| if i == j { 1. } else { 0. });
            dot3(world_normal, mul3(self.forward, cross3(axis, local)))
        });
        if d.iter().any(|v| !v.is_finite()) {
            return Err(StrainStepError::IllConditioned);
        }
        Ok(d)
    }

    /// The xyz derivative of log(current edge length / rest edge length).
    ///
    /// For each endpoint, the affected offset is the weighted sum of
    /// (each current joint-transformed vertex position - edited joint pivot)
    /// over only those skin influences descended from the edited joint,
    /// including the joint itself. Nonaffected weights do not enter this
    /// sum. The two endpoints and the actual deformed edge must share a
    /// coordinate frame. Caller must preserve skin semantics and hierarchy.
    ///
    /// A collapsed edge has no finite log-length derivative; refuse it
    /// rather than silently dividing through an arbitrary epsilon.
    pub fn log_edge_derivative(
        self,
        world_edge: [f64; 3],
        affected_offset_a: [f64; 3],
        affected_offset_b: [f64; 3],
    ) -> Result<[f64; 3], StrainStepError> {
        use StrainStepError::*;
        if world_edge
            .iter()
            .chain(&affected_offset_a)
            .chain(&affected_offset_b)
            .any(|v| !v.is_finite())
        {
            return Err(NonFinite);
        }
        let len_sq = dot3(world_edge, world_edge);
        if !len_sq.is_finite() || len_sq <= 1e-18 {
            return Err(IllConditioned);
        }
        let difference = std::array::from_fn(|i| affected_offset_a[i] - affected_offset_b[i]);
        let local = mul3(self.inverse, difference);
        let derivative = std::array::from_fn(|i| {
            let axis = std::array::from_fn(|j| if i == j { 1. } else { 0. });
            dot3(world_edge, mul3(self.forward, cross3(axis, local))) / len_sq
        });
        if derivative.iter().any(|v| !v.is_finite()) {
            return Err(IllConditioned);
        }
        Ok(derivative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-10, "{a} != {b}");
    }
    #[test]
    fn projected_contact_derivative_at_coincident_point_respects_affine_basis() {
        let basis = AffineRotationBasis::new([[2., 0., 0.], [0., 3., 0.], [0., 0., 4.]]).unwrap();
        // a-b is world x offset of 2, i.e. local +x. Local +z rotation
        // sends it toward world +y with scale 3, even at zero contact gap.
        let d = basis
            .projected_offset_derivative([0., 1., 0.], [2., 0., 0.], [0., 0., 0.])
            .unwrap();
        assert_eq!(d, [0., 0., 3.]);
        assert!(basis
            .projected_offset_derivative([0., 2., 0.], [2., 0., 0.], [0., 0., 0.])
            .is_err());
    }
    #[test]
    fn diagonal_closed_form() {
        let result = damped_step(&[2., -1.], &[2., 0., 0., 3.], &[1., 2.], 2., true).unwrap();
        close(result.increment[0], -2. / 6.);
        close(result.increment[1], 7. / 11.);
        close(result.effective_dof.unwrap(), 4. / 6. + 9. / 11.);
    }
    #[test]
    fn rank_deficient_and_unobservable_axes() {
        let result = damped_step(&[4.], &[1., 1., 0.], &[0., 0., 3.], 2., true).unwrap();
        close(result.increment[0], -1.);
        close(result.increment[1], -1.);
        close(result.increment[2], 3.);
        close(result.effective_dof.unwrap(), 0.5);
    }
    #[test]
    fn zero_observations_and_optional_measurement() {
        let result = damped_step(&[10.], &[0., 0.], &[1., -2.], 0.5, true).unwrap();
        close(result.increment[0], 1.);
        close(result.increment[1], -2.);
        close(result.effective_dof.unwrap(), 0.);
        assert!(damped_step(&[0.], &[1.], &[0.], 1., false)
            .unwrap()
            .effective_dof
            .is_none());
    }
    #[test]
    fn refuses_invalid_or_overflowing_inputs() {
        use StrainStepError::*;
        assert_eq!(
            damped_step(&[1.], &[], &[0.], 1., true).unwrap_err(),
            Dimensions
        );
        assert_eq!(
            damped_step(&[f64::NAN], &[1.], &[0.], 1., true).unwrap_err(),
            NonFinite
        );
        assert_eq!(
            damped_step(&[1.], &[1.], &[0.], 0., true).unwrap_err(),
            InvalidDamping
        );
        assert_eq!(
            damped_step(&[1.], &[1e200], &[0.], 1., true).unwrap_err(),
            IllConditioned
        );
    }
    #[test]
    fn affine_log_edge_matches_independent_central_difference() {
        let b = [[1.8, 0.4, 0.2], [0.0, 0.7, -0.3], [0.1, 0.3, 1.3]];
        let basis = AffineRotationBasis::new(b).unwrap();
        let a = [0.2, 0.4, -0.7];
        let c = [-0.6, 0.5, 0.2];
        let difference = std::array::from_fn(|i| a[i] - c[i]);
        let transformed = mul3(b, difference);
        let unaffected = [0.7, -0.2, 0.9];
        let edge = std::array::from_fn(|i| transformed[i] + unaffected[i]);
        let analytic = basis
            .log_edge_derivative(edge, mul3(b, a), mul3(b, c))
            .unwrap();
        // Direct Rodrigues rotation of affected positions followed by affine
        // transform, plus unaffected offset. No derivative formula used.
        let sample = |axis: usize, t: f64| {
            let unit = std::array::from_fn(|i| if i == axis { 1. } else { 0. });
            let crossed = cross3(unit, difference);
            let aligned = unit.map(|v| v * difference[axis]);
            let rotated = std::array::from_fn(|i| {
                difference[i] * t.cos() + crossed[i] * t.sin() + aligned[i] * (1. - t.cos())
            });
            let w = mul3(b, rotated);
            let v = std::array::from_fn(|i| w[i] + unaffected[i]);
            0.5 * dot3(v, v).ln()
        };
        for (i, &v) in analytic.iter().enumerate() {
            let h = 1e-5;
            let central = (sample(i, h) - sample(i, -h)) / (2. * h);
            assert!((v - central).abs() < 1e-9, "{v} != {central}");
        }
    }

    #[test]
    fn rigid_motion_does_not_change_log_edge_and_degenerate_refuses() {
        let basis = AffineRotationBasis::new([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]).unwrap();
        let a = [1., 2., 3.];
        assert_eq!(basis.log_edge_derivative(a, a, [0.; 3]).unwrap(), [0.; 3]);
        assert_eq!(
            basis.log_edge_derivative([0.; 3], a, a).unwrap_err(),
            StrainStepError::IllConditioned
        );
        assert!(AffineRotationBasis::new([[1., 0., 0.], [1., 0., 0.], [0., 0., 1.]]).is_err());
    }
}
