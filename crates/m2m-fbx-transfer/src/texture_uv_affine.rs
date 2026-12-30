//! FBX standard planar texture placement, not a Blender-specific import
//! convention. Autodesk FbxTexture documents rotations in degrees; the
//! pinned fbx-rs 0.1.4 scene_material::texture_transform independently
//! constructs texture-to-UV placement as scale about pivot, rotation
//! about pivot, translation, then inverts to sample image coordinates.
//! https://help.autodesk.com/cloudhelp/2020/ENU/FBX-API-Reference/cpp_ref/class_fbx_texture.html
//! No automatic exporter-dialect guessing. Non-planar mapping/UVSwap are
//! outside this proof. The renderer must use the inverse, not raw scaling.

use crate::TransferError;
use m2m_scene::Affine64;

#[derive(Debug, Clone, Copy)]
pub struct PlanarTexturePlacement {
    pub translation: [f64; 2],
    pub scale: [f64; 2],
    pub rotation_degrees: f64,
    pub scaling_pivot: [f64; 2],
    pub rotation_pivot: [f64; 2],
}
#[derive(Debug, Clone, Copy)]
pub struct TextureUvAffine {
    pub texture_to_uv: Affine64,
    pub uv_to_texture: Affine64,
}

pub fn planar_texture_affine(v: PlanarTexturePlacement) -> Result<TextureUvAffine, TransferError> {
    if !v
        .translation
        .iter()
        .chain(&v.scale)
        .chain(&v.scaling_pivot)
        .chain(&v.rotation_pivot)
        .chain([&v.rotation_degrees])
        .all(|x| x.is_finite())
    {
        return Err(TransferError::Invalid("nonfinite texture placement"));
    }
    if v.scale.contains(&0.) {
        return Err(TransferError::Unsupported("singular texture placement"));
    }
    let tr = |p: [f64; 2]| Affine64::translation([p[0], p[1], 0.]);
    let neg = |p: [f64; 2]| [-p[0], -p[1]];
    let (sin, cos) = v.rotation_degrees.to_radians().sin_cos();
    let rotation = Affine64([cos, sin, 0., -sin, cos, 0., 0., 0., 1., 0., 0., 0.]);
    let scale = Affine64([
        v.scale[0], 0., 0., 0., v.scale[1], 0., 0., 0., 1., 0., 0., 0.,
    ]);
    let texture_to_uv = tr(v.translation)
        .compose(tr(v.rotation_pivot))
        .compose(rotation)
        .compose(tr(neg(v.rotation_pivot)))
        .compose(tr(v.scaling_pivot))
        .compose(scale)
        .compose(tr(neg(v.scaling_pivot)));
    let uv_to_texture = texture_to_uv
        .inverse()
        .ok_or(TransferError::Invalid("noninvertible texture placement"))?;
    if !texture_to_uv.finite() || !uv_to_texture.finite() {
        return Err(TransferError::Invalid("nonfinite texture matrix"));
    }
    Ok(TextureUvAffine {
        texture_to_uv,
        uv_to_texture,
    })
}

/// Decompose the actual host's column-major 3x3 sampling matrix into
/// an equivalent FBX planar placement (zero pivots, translation includes
/// any source pivot). Reject unrepresentable perspective/shear; never
/// approximate it as offset/repeat. Scale signs may be re-expressed with
/// a half-turn, but the resultant matrix must agree numerically.
pub fn placement_from_sampling_matrix(
    m: [f64; 9],
) -> Result<PlanarTexturePlacement, TransferError> {
    if m.iter().any(|v| !v.is_finite()) || [m[2], m[5], m[8]] != [0., 0., 1.] {
        return Err(TransferError::Invalid(
            "texture sampling matrix is non-affine",
        ));
    }
    let sample = Affine64([m[0], m[1], 0., m[3], m[4], 0., 0., 0., 1., m[6], m[7], 0.]);
    let forward = sample
        .inverse()
        .ok_or(TransferError::Invalid("singular texture sampling matrix"))?;
    let [a, b, _, c, d, _, _, _, _, tx, ty, _] = forward.0;
    let sx = a.hypot(b);
    let mut sy = c.hypot(d);
    if sx == 0. || sy == 0. || !sx.is_finite() || !sy.is_finite() {
        return Err(TransferError::Invalid(
            "singular texture placement decomposition",
        ));
    }
    if a * d - b * c < 0. {
        sy = -sy;
    }
    if ((a / sx) * (c / sy) + (b / sx) * (d / sy)).abs() > 1e-10 {
        return Err(TransferError::Unsupported(
            "texture sampling matrix contains shear",
        ));
    }
    let zero = |v: f64| if v == 0. { 0. } else { v };
    let value = PlanarTexturePlacement {
        translation: [zero(tx), zero(ty)],
        scale: [sx, sy],
        rotation_degrees: zero(b.atan2(a).to_degrees()),
        scaling_pivot: [0.; 2],
        rotation_pivot: [0.; 2],
    };
    let reconstructed = planar_texture_affine(value)?.uv_to_texture;
    for (a, b) in sample.0.iter().zip(reconstructed.0) {
        if (a - b).abs() > 1e-10 * a.abs().max(b.abs()).max(1.) {
            return Err(TransferError::Unsupported(
                "texture sampling matrix cannot roundtrip",
            ));
        }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn placement(
        translation: [f64; 2],
        scale: [f64; 2],
        rotation_degrees: f64,
    ) -> PlanarTexturePlacement {
        PlanarTexturePlacement {
            translation,
            scale,
            rotation_degrees,
            scaling_pivot: [0.; 2],
            rotation_pivot: [0.; 2],
        }
    }
    fn near(a: [f64; 3], b: [f64; 3]) {
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < 1e-12, "{a:?} != {b:?}");
        }
    }
    #[test]
    fn inverse_uses_placement_not_raw_repeat_or_offset() {
        let v = planar_texture_affine(placement([0.125, -0.25], [0.5, 2.], 0.)).unwrap();
        near(
            v.texture_to_uv.transform_point([0.5, 0.25, 0.]),
            [0.375, 0.25, 0.],
        );
        near(
            v.uv_to_texture.transform_point([0.375, 0.25, 0.]),
            [0.5, 0.25, 0.],
        );
        let m = planar_texture_affine(placement([0., 0.], [2., 4.], 90.)).unwrap();
        near(m.texture_to_uv.transform_point([1., 2., 0.]), [-8., 2., 0.]);
        near(m.uv_to_texture.transform_point([-8., 2., 0.]), [1., 2., 0.]);
    }
    #[test]
    fn independent_actual_fixture_raw_sdk_degree_samples() {
        // Raw values previously verified in two actual layered fixtures.
        // Expected inverse samples were independently calculated with 60-digit
        // Decimal sine/cosine Taylor series; not extracted from our kernel.
        // This is the SDK degree interpretation, not Blender's radian Mapping
        // convention for this Blender-authored file.
        let a = planar_texture_affine(placement([0.125, -0.25], [0.5, 2.], -0.25)).unwrap();
        let b = planar_texture_affine(placement([-0.25, 0.125], [2., 0.5], 0.125)).unwrap();
        near(
            a.uv_to_texture.transform_point([0.375, 0.625, 0.]),
            [0.49235944911206075, 0.4380412489759147, 0.],
        );
        near(
            b.uv_to_texture.transform_point([0.375, 0.625, 0.]),
            [0.31304467126400665, 0.9972705453844308, 0.],
        );
    }
    #[test]
    fn distinct_pivots_order_and_negative_scale() {
        let mut p = placement([0.25, 0.75], [-2., 3.], 90.);
        p.scaling_pivot = [1., 2.];
        p.rotation_pivot = [3., 4.];
        let m = planar_texture_affine(p).unwrap();
        // independent point sequence: (2,3) - (1,2) -> (-2,3) +
        // (1,2) -> (-1,5); relative to (3,4) -> (-4,1), turn
        // +90 -> (-1,-4), restore pivot -> (2,0), translate.
        near(
            m.texture_to_uv.transform_point([2., 3., 0.]),
            [2.25, 0.75, 0.],
        );
        near(
            m.uv_to_texture.transform_point([2.25, 0.75, 0.]),
            [2., 3., 0.],
        );
    }
    #[test]
    fn actual_three_matrix_convention_export_decomposition() {
        // Three Matrix3.setUvTransform: per-axis repeat then clockwise
        // sampling rotation, with offset. 90 degrees, nonuniform repeat,
        // signed axis. Includes nonzero UV center absorbed in translation.
        let m = [0., -0.5, 0., 2., 0., 0., -0.375, 0.875, 1.];
        let placement = placement_from_sampling_matrix(m).unwrap();
        let recovered = planar_texture_affine(placement).unwrap();
        near(
            recovered.uv_to_texture.transform_point([0.25, 0.75, 0.]),
            [1.125, 0.75, 0.],
        );
        assert!((placement.rotation_degrees - 90.).abs() < 1e-12);
        assert_eq!(placement.scale, [0.5, 2.]);
        assert!(placement_from_sampling_matrix([1., 0.4, 0., 0., 1., 0., 0., 0., 1.]).is_err());
    }
    #[test]
    fn rejects_nonfinite_and_singular_without_default() {
        assert!(planar_texture_affine(placement([0.; 2], [0., 1.], 0.)).is_err());
        assert!(planar_texture_affine(placement([0.; 2], [1.; 2], f64::NAN)).is_err());
        assert!(planar_texture_affine(placement([f64::INFINITY, 0.], [1.; 2], 0.)).is_err());
        assert!(planar_texture_affine(placement([0.; 2], [f64::MAX, f64::MAX], 0.)).is_err());
    }
}
