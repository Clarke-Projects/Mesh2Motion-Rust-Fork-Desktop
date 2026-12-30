//! Convert a constrained posed-space corrective displacement into an ordinary
//! pre-skin POSITION morph delta. Existing skin weights, skeleton and motion
//! remain unchanged. No correction is inferred here: the caller supplies the
//! proven desired displacement and both displacement limits.
//!
//! Four-influence linear blend skinning, column-major linear 3x3 matrices.
//! Translation cancels when subtracting the original deformed point. This
//! equation is not applicable to DQ, additive FBX links or normalized normals.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorrectiveMorphError {
    NonFinite,
    InvalidWeight,
    InvalidLimit,
    PoseLimit,
    Singular,
    RestLimit,
    Residual,
}

fn norm(v: [f64; 3]) -> f64 {
    v.iter().fold(0., |r, x| f64::hypot(r, *x))
}

/// Maximum posed/rest displacement in meters, both nonnegative and finite.
/// The relative determinant and inverse norm checks prevent unstable morph
/// deltas near a collapsed blend even if the requested displacement is tiny.
pub fn solve_linear_position_delta(
    linear: [[f64; 9]; 4],
    weights: [f64; 4],
    posed_delta: [f64; 3],
    max_posed: f64,
    max_rest: f64,
) -> Result<[f64; 3], CorrectiveMorphError> {
    use CorrectiveMorphError as E;
    if !max_posed.is_finite() || !max_rest.is_finite() || max_posed < 0. || max_rest < 0. {
        return Err(E::InvalidLimit);
    }
    if !posed_delta
        .iter()
        .chain(linear.iter().flatten())
        .all(|x| x.is_finite())
    {
        return Err(E::NonFinite);
    }
    if !weights
        .iter()
        .all(|w| w.is_finite() && *w >= 0. && *w <= 1.)
        || (weights.iter().sum::<f64>() - 1.).abs() > 1e-4
    {
        return Err(E::InvalidWeight);
    }
    if norm(posed_delta) > max_posed {
        return Err(E::PoseLimit);
    }
    if posed_delta == [0.; 3] {
        return Ok([0.; 3]);
    }
    let m: [f64; 9] = std::array::from_fn(|i| (0..4).map(|j| weights[j] * linear[j][i]).sum());
    let scale = m.iter().fold(0.0_f64, |a, b| a.max(b.abs()));
    if !scale.is_finite() || scale <= f64::MIN_POSITIVE {
        return Err(E::Singular);
    }
    let [a, d, g, b, e, h, c, f, i] = m.map(|v| v / scale);
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if !det.is_finite() || det.abs() < 1e-8 {
        return Err(E::Singular);
    }
    let inverse = [
        e * i - f * h,
        f * g - d * i,
        d * h - e * g,
        c * h - b * i,
        a * i - c * g,
        b * g - a * h,
        b * f - c * e,
        c * d - a * f,
        a * e - b * d,
    ]
    .map(|v| v / det / scale);
    let delta = std::array::from_fn(|r| {
        inverse[r] * posed_delta[0]
            + inverse[r + 3] * posed_delta[1]
            + inverse[r + 6] * posed_delta[2]
    });
    if !delta.iter().all(|x| x.is_finite()) {
        return Err(E::Singular);
    }
    if norm(delta) > max_rest {
        return Err(E::RestLimit);
    }
    let reconstructed: [f64; 3] =
        std::array::from_fn(|r| m[r] * delta[0] + m[r + 3] * delta[1] + m[r + 6] * delta[2]);
    let residual = norm(std::array::from_fn(|r| reconstructed[r] - posed_delta[r]));
    if !residual.is_finite() || residual > 1e-10 * norm(posed_delta).max(1e-6) {
        return Err(E::Residual);
    }
    Ok(delta)
}

#[cfg(test)]
mod tests {
    use super::*;
    const I: [f64; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
    #[test]
    fn exact_identity_and_independent_rotated_blend() {
        let p = [0.002, -0.003, 0.001];
        assert_eq!(
            solve_linear_position_delta([I; 4], [0.25; 4], p, 0.005, 0.012),
            Ok(p)
        );
        // Half identity + half 90 degree rotation around Z:
        // x'=(x-y)/2; y'=(x+y)/2; z'=z.
        let z90 = [0., 1., 0., -1., 0., 0., 0., 0., 1.];
        let d = solve_linear_position_delta([I, z90, I, I], [0.5, 0.5, 0., 0.], p, 0.005, 0.012)
            .unwrap();
        let expected = [-0.001, -0.005, 0.001];
        assert!(d.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-15));
    }
    #[test]
    fn limits_singularity_and_invalid_source_are_typed() {
        use CorrectiveMorphError as E;
        let z180 = [-1., 0., 0., 0., -1., 0., 0., 0., 1.];
        assert_eq!(
            solve_linear_position_delta(
                [I, z180, I, I],
                [0.5, 0.5, 0., 0.],
                [0.001, 0., 0.],
                0.005,
                0.012
            ),
            Err(E::Singular)
        );
        assert_eq!(
            solve_linear_position_delta([I; 4], [0.25; 4], [0.006, 0., 0.], 0.005, 0.012),
            Err(E::PoseLimit)
        );
        let tiny = I.map(|x| x * 0.1);
        assert_eq!(
            solve_linear_position_delta([tiny; 4], [0.25; 4], [0.004, 0., 0.], 0.005, 0.012),
            Err(E::RestLimit)
        );
        assert_eq!(
            solve_linear_position_delta([I; 4], [0.1; 4], [0.001, 0., 0.], 0.005, 0.012),
            Err(E::InvalidWeight)
        );
        assert_eq!(
            solve_linear_position_delta([I; 4], [0.25; 4], [f64::NAN, 0., 0.], 0.005, 0.012),
            Err(E::NonFinite)
        );
        assert_eq!(
            solve_linear_position_delta([I; 4], [0.25; 4], [0.; 3], -1., 0.012),
            Err(E::InvalidLimit)
        );
    }
}
