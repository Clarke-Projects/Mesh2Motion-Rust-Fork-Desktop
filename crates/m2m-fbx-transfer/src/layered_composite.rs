//! Normalized sampled-color composition, NOT FBX image sampling or a live
//! renderer. Autodesk SDK specifies ordered back-to-front layer connections
//! and identifies eTranslucent (0) and eOver (4) as equivalent.
//! https://help.autodesk.com/cloudhelp/2020/ENU/FBX-API-Reference/cpp_ref/class_fbx_layered_texture.html
//! The source-over arithmetic follows W3C Compositing and Blending Level 1:
//! https://www.w3.org/TR/compositing-1/#simplealphacompositing
//! Callers must establish image alpha source, color encoding, UV transform,
//! texture filtering and material transparency separately. Nothing here
//! interprets or flattens textures, or claims other FBX mode semantics.

use crate::TransferError;

#[derive(Clone, Copy, Debug)]
pub struct LayerSample {
    pub mode: i32,
    /// Straight RGB in the already-resolved common linear color space,
    /// effective image coverage in alpha (NOT raw unvalidated PNG alpha).
    pub rgba: [f64; 4],
    /// Authored layer opacity, normalized [0,1].
    pub opacity: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PremultipliedSample {
    pub rgb: [f64; 3],
    pub alpha: f64,
}
impl PremultipliedSample {
    pub fn straight_rgba(self) -> [f64; 4] {
        if self.alpha == 0. {
            [0.; 4]
        } else {
            [
                self.rgb[0] / self.alpha,
                self.rgb[1] / self.alpha,
                self.rgb[2] / self.alpha,
                self.alpha,
            ]
        }
    }
}

pub fn composite_over_samples(
    layers: &[LayerSample],
) -> Result<PremultipliedSample, TransferError> {
    if layers.is_empty() {
        return Err(TransferError::Invalid("empty layered sample stack"));
    }
    if layers.len() > 4096 {
        return Err(TransferError::ResourceLimit);
    }
    for l in layers {
        if !matches!(l.mode, 0 | 4) {
            return Err(TransferError::Unsupported(
                "layered sample blend mode not qualified",
            ));
        }
        if !l
            .rgba
            .iter()
            .chain([&l.opacity])
            .all(|v| (0. ..=1.).contains(v))
        {
            return Err(TransferError::Invalid("layered sample or opacity domain"));
        }
    }
    let mut out = PremultipliedSample {
        rgb: [0.; 3],
        alpha: 0.,
    };
    for l in layers {
        let a = l.rgba[3] * l.opacity;
        let remain = 1. - a;
        out.rgb = std::array::from_fn(|i| l.rgba[i] * a + out.rgb[i] * remain);
        out.alpha = a + out.alpha * remain;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(mode: i32, rgba: [f64; 4], opacity: f64) -> LayerSample {
        LayerSample {
            mode,
            rgba,
            opacity,
        }
    }

    #[test]
    fn actual_authored_layer_order_and_opacity_with_opaque_samples() {
        // Existing independent layered fixture has authored arrays [0,4]
        // and [1,.35]. Its asymmetric RGBA source contains opaque red and
        // green texels. This tests composition of resolved samples, NOT
        // the fixture's UV/filter or rendered interpretation.
        let layers = [s(0, [1., 0., 0., 1.], 1.), s(4, [0., 1., 0., 1.], 0.35)];
        assert_eq!(
            composite_over_samples(&layers).unwrap().straight_rgba(),
            [0.65, 0.35, 0., 1.]
        );
        let swapped = [layers[1], layers[0]];
        assert_eq!(
            composite_over_samples(&swapped).unwrap().straight_rgba(),
            [1., 0., 0., 1.]
        );
    }

    #[test]
    fn transparent_and_partial_coverage() {
        // Independent closed-form visible areas: opaque result alpha is
        // sum of each layer's coverage not hidden by any higher layer.
        let layers = [
            s(0, [1., 0., 0., 0.5], 0.5),
            s(4, [0., 1., 0., 0.5], 0.5),
            s(0, [0., 0., 1., 0.5], 1.),
        ];
        let result = composite_over_samples(&layers).unwrap();
        assert_eq!(result.rgb, [3. / 32., 1. / 8., 1. / 2.]);
        assert_eq!(result.alpha, 23. / 32.);
        assert_eq!(
            result.straight_rgba(),
            [3. / 23., 4. / 23., 16. / 23., 23. / 32.]
        );
        assert_eq!(
            composite_over_samples(&[s(4, [1., 0., 0., 0.], 1.)])
                .unwrap()
                .straight_rgba(),
            [0.; 4]
        );
        assert_eq!(
            composite_over_samples(&[s(0, [1., 0., 0., 1.], 0.)])
                .unwrap()
                .straight_rgba(),
            [0.; 4]
        );
    }

    #[test]
    fn exact_closed_form_three_layer_corpus_and_equivalent_modes() {
        // All 125 exact dyadic alpha triples: independently accumulate
        // coverage using products of every higher layer's uncovered area,
        // not the iterative recurrence used by the kernel.
        let as_ = [0., 0.25, 0.5, 0.75, 1.];
        for a in as_ {
            for b in as_ {
                for c in as_ {
                    let layers = [
                        s(0, [1., 0., 0., a], 1.),
                        s(4, [0., 1., 0., b], 1.),
                        s(0, [0., 0., 1., c], 1.),
                    ];
                    let out = composite_over_samples(&layers).unwrap();
                    let rgb = [a * (1. - b) * (1. - c), b * (1. - c), c];
                    assert_eq!(out.rgb, rgb);
                    assert_eq!(out.alpha, rgb.iter().sum::<f64>());
                    let same = layers.map(|mut l| {
                        l.mode = 4 - l.mode;
                        l
                    });
                    assert_eq!(out, composite_over_samples(&same).unwrap());
                }
            }
        }
    }

    #[test]
    fn rejects_other_blends_and_invalid_domains_without_fallback() {
        for mode in (-1..=31).filter(|m| !matches!(m, 0 | 4)) {
            assert!(matches!(
                composite_over_samples(&[s(mode, [0.; 4], 1.)]),
                Err(TransferError::Unsupported(_))
            ));
        }
        for opacity in [-0.01, 1.01, f64::INFINITY, f64::NAN] {
            assert!(matches!(
                composite_over_samples(&[s(4, [0.; 4], opacity)]),
                Err(TransferError::Invalid(_))
            ));
        }
        assert!(composite_over_samples(&[]).is_err());
        assert!(composite_over_samples(&[s(0, [f64::NAN, 0., 0., 0.], 1.)]).is_err());
        assert!(matches!(
            composite_over_samples(&vec![s(0, [0.; 4], 0.); 4097]),
            Err(TransferError::ResourceLimit)
        ));
    }
}
