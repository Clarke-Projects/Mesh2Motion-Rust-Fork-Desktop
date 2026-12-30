//! Exact known-fixture effective UV mapping in the independently observed
//! Blender 5.3 import convention. This is not a universal FBX SDK mapping or
//! equivalence with the current TS loader. No material/render route changes.
use crate::node_graph::GraphError;
use crate::uv_graph::{project_known_uv, KnownUvFixture, RawSampler};
use m2m_scene::EffectiveUvTransform;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveMappingConvention {
    Blender53ObservedFileTexture,
}

#[derive(Debug, Clone, Copy)]
pub struct ExactTextureMapping {
    pub source_texture: i64,
    pub source: RawSampler,
    pub template: RawSampler,
    pub bound_set_index: usize,
    pub effective: EffectiveUvTransform,
    pub convention: EffectiveMappingConvention,
}

fn effective(raw: RawSampler, template: RawSampler) -> Result<EffectiveUvTransform, GraphError> {
    let absent = || GraphError::Evidence("missing source/template mapping property");
    let t = raw
        .translation
        .or(template.translation)
        .ok_or_else(absent)?
        .1
        .map(f64::from_bits);
    let r = raw
        .rotation
        .or(template.rotation)
        .ok_or_else(absent)?
        .1
        .map(f64::from_bits);
    let s = raw
        .scaling
        .or(template.scaling)
        .ok_or_else(absent)?
        .1
        .map(f64::from_bits);
    if !t.into_iter().chain(r).chain(s).all(f64::is_finite)
        || t[2] != 0.
        || r[0] != 0.
        || r[1] != 0.
        || s[2] != 1.
        || s[0] <= 0.
        || s[1] <= 0.
    {
        return Err(GraphError::Evidence(
            "mapping outside independently observed 2D positive source scale",
        ));
    }
    EffectiveUvTransform::new([t[0], t[1]], [1. / s[0], 1. / s[1]], -r[2])
        .map_err(|_| GraphError::Evidence("nonfinite effective texture transform"))
}

/// Admission is only the existing exact-byte gate for all seven ordinary UV
/// sources. Only three transformed profiles have the observed nonidentity
/// Blender mapping; source/template records and source texture IDs retained.
/// This separate witness neither changes UV projection generic capability
/// nor grants permission to use this mapping on the normal GUI path.
pub fn project_known_blender_texture_mappings(
    fixture: KnownUvFixture,
    bytes: &[u8],
) -> Result<Vec<ExactTextureMapping>, GraphError> {
    let source = project_known_uv(fixture, bytes)?;
    let template = source.raw().template;
    source
        .texture_bindings()
        .iter()
        .map(|b| {
            let transform = effective(b.raw.sampler, template)?;
            if !transform.is_identity()
                && !matches!(
                    fixture,
                    KnownUvFixture::SharedVideo
                        | KnownUvFixture::DistinctVideo
                        | KnownUvFixture::MultiUv
                )
            {
                return Err(GraphError::Evidence(
                    "nonidentity mapping lacks observed independent convention",
                ));
            }
            Ok(ExactTextureMapping {
                source_texture: b.raw.id,
                source: b.raw.sampler,
                template,
                bound_set_index: b.bound_set_index,
                effective: transform,
                convention: EffectiveMappingConvention::Blender53ObservedFileTexture,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_three_nonidentity_profiles_and_four_identity_profiles() {
        for fixture in [
            KnownUvFixture::Independent,
            KnownUvFixture::Textured,
            KnownUvFixture::Sampling,
            KnownUvFixture::Variants,
        ] {
            let mappings =
                project_known_blender_texture_mappings(fixture, fixture.bytes()).unwrap();
            assert!(!mappings.is_empty());
            assert!(mappings
                .iter()
                .all(|m| m.source.translation.is_none() && m.effective.is_identity()));
        }
        for fixture in [
            KnownUvFixture::SharedVideo,
            KnownUvFixture::DistinctVideo,
            KnownUvFixture::MultiUv,
        ] {
            let mappings =
                project_known_blender_texture_mappings(fixture, fixture.bytes()).unwrap();
            assert_eq!(mappings.len(), 2);
            let base = mappings
                .iter()
                .find(|m| m.source_texture == 339800721)
                .unwrap();
            let spec = mappings
                .iter()
                .find(|m| m.source_texture == 155769979)
                .unwrap();
            assert_eq!(
                base.bound_set_index,
                usize::from(fixture == KnownUvFixture::MultiUv)
            );
            assert_eq!(spec.bound_set_index, 0);
            assert_eq!(
                (
                    base.effective.offset(),
                    base.effective.scale(),
                    base.effective.rotation()
                ),
                ([0.125, -0.25], [2., 0.5], 0.25)
            );
            assert_eq!(
                (
                    spec.effective.offset(),
                    spec.effective.scale(),
                    spec.effective.rotation()
                ),
                ([-0.25, 0.125], [0.5, 2.], -0.125)
            );
            // Independent Python column-coordinate math on all six exact
            // source corner UVs. DetailUV is independently selected for base
            // color only in MultiUv, not substituted with PanelUV.
            let panel_base = [
                [0.35176535797425346, -0.12759198382945397],
                [1.8051339905402206, 0.24351395505233042],
                [0.2589888732538074, 0.23575017431203782],
                [0.5785307159485069, -0.005183967658907926],
                [1.485592147845521, 0.4844480970232762],
                [0.5166797261348762, 0.23704413776875327],
            ];
            let detail_base = [
                [0.475454379096605, -0.005701545791783502],
                [1.2629545559600055, 0.1437760065174241],
                [0.8011683637424002, 0.33548814481232936],
                [1.8566721147307594, 0.2437727366684294],
                [0.40123319574417565, 0.2849721633959057],
                [1.4072561765685885, 0.38703927512129166],
            ];
            let panel_spec = [
                [-0.15681896245186, 0.36525724597075554],
                [0.2152551627591384, 0.31850422095129516],
                [0.030193137625981525, 1.8535537468147492],
                [-0.06363792490372001, 0.6055144919415111],
                [0.3090862252888399, 1.5665434758245331],
                [0.061036808481507665, 1.59771215917084],
            ];
            let uv = project_known_uv(fixture, fixture.bytes()).unwrap();
            let base_expected = if fixture == KnownUvFixture::MultiUv {
                detail_base
            } else {
                panel_base
            };
            for (m, expected) in [(base, base_expected), (spec, panel_spec)] {
                let set = &uv.sets()[m.bound_set_index];
                assert_eq!(set.codec_corner_indices.len(), expected.len());
                for (&index, expect) in set.codec_corner_indices.iter().zip(expected) {
                    let source_uv = set.codec_pool_bits[index as usize].map(f64::from_bits);
                    let got = m.effective.apply(source_uv).unwrap();
                    assert!(got
                        .into_iter()
                        .zip(expect)
                        .all(|(a, b)| (a - b).abs() < 2e-15));
                }
            }
        }
        let mut bytes = KnownUvFixture::SharedVideo.bytes().to_vec();
        bytes[30] ^= 1;
        assert!(
            project_known_blender_texture_mappings(KnownUvFixture::SharedVideo, &bytes).is_err()
        );
    }
    #[test]
    fn invalid_source_vectors_and_missing_template_refuse() {
        let source = project_known_uv(
            KnownUvFixture::SharedVideo,
            KnownUvFixture::SharedVideo.bytes(),
        )
        .unwrap();
        let template = source.raw().template;
        let mut raw = source.texture_bindings()[0].raw.sampler;
        for scale in [
            [0., 1., 1.],
            [f64::from_bits(1), 1., 1.],
            [-1., 1., 1.],
            [1., 1., 2.],
        ] {
            raw.scaling = Some((1, scale.map(f64::to_bits)));
            assert!(effective(raw, template).is_err());
        }
        raw.scaling = None;
        let mut absent = template;
        absent.scaling = None;
        assert!(effective(raw, absent).is_err());
        raw.rotation = Some((1, [1.0f64.to_bits(), 0, 0]));
        assert!(effective(raw, template).is_err());
    }
}
