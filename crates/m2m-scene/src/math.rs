//! Canonical affine matrix: column vectors, contiguous column groups, meters.
//! Format conversions belong at codec boundaries, not in this domain.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine64(pub [f64; 12]);

impl Affine64 {
    pub const IDENTITY: Self = Self([1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]);

    pub fn translation(t: [f64; 3]) -> Self {
        let mut m = Self::IDENTITY;
        m.0[9..].copy_from_slice(&t);
        m
    }

    pub fn finite(self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }

    pub fn transform_vector(self, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|r| self.0[r] * p[0] + self.0[3 + r] * p[1] + self.0[6 + r] * p[2])
    }

    pub fn transform_point(self, p: [f64; 3]) -> [f64; 3] {
        let mut p = self.transform_vector(p);
        for (r, value) in p.iter_mut().enumerate() {
            *value += self.0[9 + r];
        }
        p
    }

    /// Parent * local. The right-hand transform applies first.
    pub fn compose(self, local: Self) -> Self {
        let mut out = [0.; 12];
        for c in 0..3 {
            let i = c * 3;
            out[i..i + 3].copy_from_slice(&self.transform_vector([
                local.0[i],
                local.0[i + 1],
                local.0[i + 2],
            ]));
        }
        out[9..].copy_from_slice(&self.transform_point([local.0[9], local.0[10], local.0[11]]));
        Self(out)
    }

    /// Reject singular or non-finite inverse (no identity fallback).
    pub fn inverse(self) -> Option<Self> {
        if !self.finite() {
            return None;
        }
        let [a, d, g, b, e, h, c, f, i, x, y, z] = self.0;
        let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
        if !det.is_finite() || det == 0. {
            return None;
        }
        let mut inv = Self([
            (e * i - f * h) / det,
            (f * g - d * i) / det,
            (d * h - e * g) / det,
            (c * h - b * i) / det,
            (a * i - c * g) / det,
            (b * g - a * h) / det,
            (b * f - c * e) / det,
            (c * d - a * f) / det,
            (a * e - b * d) / det,
            0.,
            0.,
            0.,
        ]);
        let t = inv.transform_vector([-x, -y, -z]);
        inv.0[9..].copy_from_slice(&t);
        inv.finite().then_some(inv)
    }

    pub fn max_abs_difference(self, other: Self) -> f64 {
        // Both actual operands must be finite; do not let NaN disappear via f64::max.
        if !self.finite() || !other.finite() {
            return f64::INFINITY;
        }
        self.0
            .iter()
            .zip(other.0)
            .map(|(a, b)| (a - b).abs())
            .fold(0., f64::max)
    }
}

/// Canonical additive morph law. Missing semantics make no contribution;
/// signed weights are not normalized. Direction normalization belongs to
/// the caller after all deltas have been accumulated.
pub fn evaluate_morph_deltas(
    mut base: [f64; 3],
    deltas: impl IntoIterator<Item = (f64, Option<[f64; 3]>)>,
) -> Option<[f64; 3]> {
    for (weight, delta) in deltas {
        if !weight.is_finite() {
            return None;
        }
        if let Some(delta) = delta {
            for (v, d) in base.iter_mut().zip(delta) {
                *v += weight * d;
            }
        }
    }
    base.iter().all(|v| v.is_finite()).then_some(base)
}
