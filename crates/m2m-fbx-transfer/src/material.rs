//! Bounded canonical ordinary Phong transfer. This preserves exact resource
//! identity, UV association, factors and raw image content; unspecified
//! filtering remains unspecified. Shading and texture sampling qualification
//! belongs to the actual host, not this transport.
use m2m_scene::{
    AlphaMode, ColorSpace, ImageMime, MagFilter, MaterialModel, MinFilter, TextureRole,
    ValidatedScene, Wrap,
};
use serde::Serialize;

const MAX_RECORDS: usize = 4096;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialTransferError {
    ResourceLimit,
    UnsupportedMaterial,
    UnsupportedBinding,
}
#[derive(Debug, Serialize)]
pub struct PhongTransfer {
    pub materials: Vec<PhongMaterial>,
    pub textures: Vec<TransferTexture>,
    pub images: Vec<TransferImage>,
    pub samplers: Vec<TransferSampler>,
    pub primitive_materials: Vec<Option<usize>>,
}
#[derive(Debug, Serialize)]
pub struct PhongMaterial {
    pub name: String,
    pub diffuse: [f64; 4],
    pub specular: [f64; 3],
    pub shininess: f64,
    pub emissive: [f64; 3],
    pub double_sided: bool,
    pub bindings: Vec<TransferBinding>,
}
#[derive(Debug, Serialize)]
pub struct TransferBinding {
    pub role: &'static str,
    pub texture: usize,
    pub uv_set: u16,
    pub offset: [f64; 2],
    pub scale: [f64; 2],
    pub rotation: f64,
    pub color_space: &'static str,
}
#[derive(Debug, Serialize)]
pub struct TransferTexture {
    pub name: String,
    pub image: usize,
    pub sampler: Option<usize>,
}
#[derive(Debug, Serialize)]
pub struct TransferImage {
    pub name: String,
    pub mime: &'static str,
    pub encoded: Vec<u8>,
    pub sha256: Option<[u8; 32]>,
    pub dimensions: Option<[u32; 2]>,
}
#[derive(Debug, Serialize)]
pub struct TransferSampler {
    pub wrap_u: &'static str,
    pub wrap_v: &'static str,
    pub mag: Option<&'static str>,
    pub min: Option<&'static str>,
}
fn wrap(w: Wrap) -> &'static str {
    match w {
        Wrap::Clamp => "clamp",
        Wrap::Repeat => "repeat",
        Wrap::Mirror => "mirror",
    }
}
fn mag(m: MagFilter) -> &'static str {
    match m {
        MagFilter::Nearest => "nearest",
        MagFilter::Linear => "linear",
    }
}
fn min(m: MinFilter) -> &'static str {
    match m {
        MinFilter::Nearest => "nearest",
        MinFilter::Linear => "linear",
        MinFilter::NearestMipmapNearest => "nearest_mipmap_nearest",
        MinFilter::LinearMipmapNearest => "linear_mipmap_nearest",
        MinFilter::NearestMipmapLinear => "nearest_mipmap_linear",
        MinFilter::LinearMipmapLinear => "linear_mipmap_linear",
    }
}
pub fn project_phong(scene: &ValidatedScene) -> Result<PhongTransfer, MaterialTransferError> {
    let s = scene.scene();
    if [
        s.materials.len(),
        s.textures.len(),
        s.images.len(),
        s.samplers.len(),
        s.primitives.len(),
    ]
    .into_iter()
    .any(|n| n > MAX_RECORDS)
    {
        return Err(MaterialTransferError::ResourceLimit);
    }
    let mut budget = 0usize;
    // Bound payload before copying contained images.
    for image in &s.images {
        budget = budget
            .checked_add(image.encoded.len())
            .filter(|n| *n <= MAX_IMAGE_BYTES)
            .ok_or(MaterialTransferError::ResourceLimit)?;
    }
    let mut materials = Vec::with_capacity(s.materials.len());
    for m in &s.materials {
        let MaterialModel::Phong {
            diffuse,
            specular,
            shininess,
            emissive,
        } = m.model
        else {
            return Err(MaterialTransferError::UnsupportedMaterial);
        };
        // The source-qualified ordinary Phong scope is opaque with at most
        // one direct diffuse image and no ambiguous texture tint.
        if m.alpha != AlphaMode::Opaque
            || m.gltf.is_some()
            || m.textures.len() > 1
            || diffuse[3] != 1.
        {
            return Err(MaterialTransferError::UnsupportedMaterial);
        }
        let mut bindings = Vec::with_capacity(m.textures.len());
        for t in &m.textures {
            if t.role != TextureRole::BaseColor
                || t.color_space != ColorSpace::Srgb
                || diffuse != [1.; 4]
                || t.uv_set > 3
            {
                return Err(MaterialTransferError::UnsupportedBinding);
            }
            // Nonidentity transforms are not part of the current ordinary
            // Phong source qualification. Refuse rather than drop them.
            if t.offset != [0.; 2] || t.scale != [1.; 2] || t.rotation != 0. {
                return Err(MaterialTransferError::UnsupportedBinding);
            }
            bindings.push(TransferBinding {
                role: "base_color",
                texture: t.texture.index(),
                uv_set: t.uv_set,
                offset: t.offset,
                scale: t.scale,
                rotation: t.rotation,
                color_space: "srgb",
            });
        }
        materials.push(PhongMaterial {
            name: m.name.clone(),
            diffuse,
            specular,
            shininess,
            emissive,
            double_sided: m.double_sided,
            bindings,
        });
    }
    Ok(PhongTransfer {
        materials,
        textures: s
            .textures
            .iter()
            .map(|t| TransferTexture {
                name: t.name.clone(),
                image: t.image.index(),
                sampler: t.sampler.map(|id| id.index()),
            })
            .collect(),
        images: s
            .images
            .iter()
            .map(|i| TransferImage {
                name: i.name.clone(),
                mime: match i.mime {
                    ImageMime::Png => "image/png",
                    ImageMime::Jpeg => "image/jpeg",
                },
                encoded: i.encoded.clone(),
                sha256: i.sha256,
                dimensions: i.dimensions,
            })
            .collect(),
        samplers: s
            .samplers
            .iter()
            .map(|m| TransferSampler {
                wrap_u: wrap(m.wrap_u),
                wrap_v: wrap(m.wrap_v),
                mag: m.mag.map(mag),
                min: m.min.map(min),
            })
            .collect(),
        primitive_materials: s
            .primitives
            .iter()
            .map(|p| p.material.map(|id| id.index()))
            .collect(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use m2m_fbx_scene::{phong_scene::project_known_phong, uv_graph::KnownUvFixture};
    use sha2::{Digest, Sha256};
    #[test]
    fn exact_independent_and_sampling_fixture_resource_identity() {
        for fixture in [KnownUvFixture::Independent, KnownUvFixture::Sampling] {
            let scene =
                project_known_phong(fixture, fixture.bytes(), &m2m_scene::Limits::default())
                    .unwrap();
            let v = scene.validated();
            let source = v.scene();
            let wire = project_phong(v).unwrap();
            assert_eq!(wire.materials.len(), source.materials.len());
            assert_eq!(wire.textures.len(), source.textures.len());
            assert_eq!(wire.images.len(), source.images.len());
            assert_eq!(
                wire.primitive_materials,
                source
                    .primitives
                    .iter()
                    .map(|p| p.material.map(|id| id.index()))
                    .collect::<Vec<_>>()
            );
            for (w, i) in wire.images.iter().zip(&source.images) {
                assert_eq!(w.encoded, i.encoded);
                let actual: [u8; 32] = Sha256::digest(&w.encoded).into();
                assert_eq!(w.sha256, Some(actual));
                assert_eq!(w.dimensions, i.dimensions);
            }
            for (w, m) in wire.materials.iter().zip(&source.materials) {
                let MaterialModel::Phong {
                    diffuse,
                    specular,
                    shininess,
                    emissive,
                } = m.model
                else {
                    panic!()
                };
                assert_eq!(w.diffuse, diffuse);
                assert_eq!(w.specular, specular);
                assert_eq!(w.shininess, shininess);
                assert_eq!(w.emissive, emissive);
                for (b, t) in w.bindings.iter().zip(&m.textures) {
                    assert_eq!(b.texture, t.texture.index());
                    assert_eq!(b.uv_set, t.uv_set);
                }
            }
            assert!(wire
                .samplers
                .iter()
                .all(|sampler| sampler.min.is_none() && sampler.mag.is_none()));
        }
    }
    #[test]
    fn refuses_unsupported_material_before_returning_partial_transfer() {
        let fixture = KnownUvFixture::Independent;
        let original =
            project_known_phong(fixture, fixture.bytes(), &m2m_scene::Limits::default()).unwrap();
        let mut s = original.validated().scene().clone();
        s.materials[0].model = MaterialModel::Pbr {
            base: [1.; 4],
            metallic: 0.,
            roughness: 1.,
            emissive: [0.; 3],
        };
        let v = s.validate(&m2m_scene::Limits::default()).unwrap();
        assert_eq!(
            project_phong(&v).unwrap_err(),
            MaterialTransferError::UnsupportedMaterial
        );
    }
}
