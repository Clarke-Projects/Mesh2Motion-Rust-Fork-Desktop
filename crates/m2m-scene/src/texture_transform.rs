//! Effective, format-neutral 2D texture coordinate transform. Source dialect
//! interpretation is an explicit adapter responsibility, not this arithmetic.
use crate::TextureBinding;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvTransformError {
    NonFiniteTransform,
    NonFiniteCoordinate,
    NonFiniteResult,
}

/// Validated T * R * S on column coordinates, rotation radians, origin (0,0).
/// Zero and negative scales are legitimate effective transforms. No inverse,
/// addressing, filtering, image-origin flip or transfer operation is implied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectiveUvTransform {
    offset: [f64; 2],
    scale: [f64; 2],
    rotation: f64,
}
impl EffectiveUvTransform {
    pub fn new(offset: [f64; 2], scale: [f64; 2], rotation: f64) -> Result<Self, UvTransformError> {
        if !offset
            .into_iter()
            .chain(scale)
            .chain([rotation])
            .all(f64::is_finite)
        {
            return Err(UvTransformError::NonFiniteTransform);
        }
        Ok(Self {
            offset,
            scale,
            rotation,
        })
    }
    pub const fn offset(self) -> [f64; 2] {
        self.offset
    }
    pub const fn scale(self) -> [f64; 2] {
        self.scale
    }
    pub const fn rotation(self) -> f64 {
        self.rotation
    }
    pub fn is_identity(self) -> bool {
        self.offset == [0.; 2] && self.scale == [1.; 2] && self.rotation == 0.
    }
    pub fn apply(self, uv: [f64; 2]) -> Result<[f64; 2], UvTransformError> {
        if !uv.into_iter().all(f64::is_finite) {
            return Err(UvTransformError::NonFiniteCoordinate);
        }
        if self.is_identity() {
            return Ok(uv);
        }
        let [x, y] = [uv[0] * self.scale[0], uv[1] * self.scale[1]];
        let (sin, cos) = self.rotation.sin_cos();
        let out = [
            self.offset[0] + cos * x - sin * y,
            self.offset[1] + sin * x + cos * y,
        ];
        if !out.into_iter().all(f64::is_finite) {
            return Err(UvTransformError::NonFiniteResult);
        }
        Ok(out)
    }
}
impl TextureBinding {
    /// Binding fields represent already-qualified effective values, not raw
    /// source-specific vectors. Source adapters retain their evidence separately.
    pub fn effective_uv_transform(&self) -> Result<EffectiveUvTransform, UvTransformError> {
        EffectiveUvTransform::new(self.offset, self.scale, self.rotation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_order_identity_signed_zero_and_no_addressing() {
        let ident = EffectiveUvTransform::new([0.; 2], [1.; 2], -0.).unwrap();
        assert_eq!(
            ident.apply([-0., 2.]).unwrap().map(f64::to_bits),
            [-0.0f64, 2.0].map(f64::to_bits)
        );
        let tr =
            EffectiveUvTransform::new([1., -2.], [2., -3.], std::f64::consts::FRAC_PI_2).unwrap();
        let p = tr.apply([1., 2.]).unwrap();
        assert!((p[0] - 7.).abs() < 1e-14 && p[1].abs() < 1e-14);
        assert_eq!(
            EffectiveUvTransform::new([1., 2.], [0., 0.], 0.)
                .unwrap()
                .apply([5., 8.]),
            Ok([1., 2.])
        );
    }
    #[test]
    fn refuses_nonfinite_inputs_and_overflow() {
        assert_eq!(
            EffectiveUvTransform::new([f64::NAN, 0.], [1.; 2], 0.),
            Err(UvTransformError::NonFiniteTransform)
        );
        let tr = EffectiveUvTransform::new([1., 2.], [2., 1.], 0.).unwrap();
        assert_eq!(
            tr.apply([1., f64::INFINITY]),
            Err(UvTransformError::NonFiniteCoordinate)
        );
        assert_eq!(
            tr.apply([f64::MAX, 1.]),
            Err(UvTransformError::NonFiniteResult)
        );
    }
}
