//! Exact two-source ordinary structural canonical Phong scene. Source property
//! provenance, explicit refusal and actual typed material IDs are retained.
//! No filtering, rendered shading, generic FBX or production activation claim.
use crate::geometry_graph::project_acquired_geometry;
use crate::node_graph::GraphError;
use crate::primitive_split::{split_acquired_geometry, SplitError, SplitProjection};
use crate::uv_graph::KnownUvFixture;
use m2m_scene as scene;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, SourceId,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawScalar {
    I32(i32),
    F64(u64),
    String(&'static [u8]),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawProperty {
    pub record: usize,
    pub name: &'static [u8],
    pub descriptors: [&'static [u8]; 3],
    pub values: &'static [RawScalar],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawPhongMaterial {
    pub id: i64,
    pub shading: (usize, &'static [u8]),
    pub multilayer: (usize, i32),
    pub props: &'static [RawProperty],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawPhongTexture {
    pub id: i64,
    pub props: &'static [RawProperty],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PngProof {
    pub dimensions: [u32; 2],
    pub srgb_intent: u8,
    pub cicp: [u8; 4],
    pub iccp_sha256: [u8; 32],
    /// Independent exact tiny source raster receipt; not a runtime decoder.
    pub rgba: &'static [u8],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawPhongVideo {
    pub id: i64,
    pub png: PngProof,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawPhongProfile {
    pub name: &'static str,
    pub model: i64,
    pub culling: (usize, &'static [u8]),
    pub material_template_record: usize,
    pub material_template: &'static [RawProperty],
    pub texture_template_record: usize,
    pub texture_template: &'static [RawProperty],
    pub materials: &'static [RawPhongMaterial],
    pub textures: &'static [RawPhongTexture],
    pub videos: &'static [RawPhongVideo],
}
include!("phong_fixture_data.rs");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedPhong {
    UnspecifiedTransferOrTextureTint,
    NormalAndOpacityBinding,
    TextureTransformAndSpecularRole,
}
#[derive(Debug)]
pub enum PhongError {
    Source(GraphError),
    Split(SplitError),
    Unsupported(UnsupportedPhong),
    Evidence(&'static str),
    Limit(&'static str),
    Validation(scene::SceneError),
}
type Result<T> = std::result::Result<T, PhongError>;
fn evidence<T>(s: &'static str) -> Result<T> {
    Err(PhongError::Evidence(s))
}
#[derive(Debug)]
pub struct CanonicalPhongScene {
    scene: scene::ValidatedScene,
    split: SplitProjection,
    raw: RawPhongProfile,
    material_map: BTreeMap<SourceId, scene::MaterialId>,
    texture_map: BTreeMap<SourceId, scene::TextureId>,
    image_map: BTreeMap<SourceId, scene::ImageId>,
    sampler_map: BTreeMap<SourceId, scene::SamplerId>,
}
impl CanonicalPhongScene {
    pub fn validated(&self) -> &scene::ValidatedScene {
        &self.scene
    }
    pub fn split(&self) -> &SplitProjection {
        &self.split
    }
    pub fn raw(&self) -> &RawPhongProfile {
        &self.raw
    }
    pub fn material_map(&self) -> &BTreeMap<SourceId, scene::MaterialId> {
        &self.material_map
    }
    pub fn texture_map(&self) -> &BTreeMap<SourceId, scene::TextureId> {
        &self.texture_map
    }
    pub fn image_map(&self) -> &BTreeMap<SourceId, scene::ImageId> {
        &self.image_map
    }
    pub fn sampler_map(&self) -> &BTreeMap<SourceId, scene::SamplerId> {
        &self.sampler_map
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
    pub const fn exact_filtering_supported(&self) -> bool {
        false
    }
    pub const fn rendered_shading_supported(&self) -> bool {
        false
    }
}
fn profile(f: KnownUvFixture) -> Result<&'static RawPhongProfile> {
    match f {
        KnownUvFixture::Independent | KnownUvFixture::Sampling => RAW_PHONG_PROFILES
            .iter()
            .find(|p| p.name == f.filename())
            .ok_or(PhongError::Evidence("missing known raw Phong profile")),
        KnownUvFixture::Textured => Err(PhongError::Unsupported(
            UnsupportedPhong::UnspecifiedTransferOrTextureTint,
        )),
        KnownUvFixture::Variants => Err(PhongError::Unsupported(
            UnsupportedPhong::NormalAndOpacityBinding,
        )),
        _ => Err(PhongError::Unsupported(
            UnsupportedPhong::TextureTransformAndSpecularRole,
        )),
    }
}
pub fn project_known_phong(
    fixture: KnownUvFixture,
    bytes: &[u8],
    limits: &scene::Limits,
) -> Result<CanonicalPhongScene> {
    if fixture.bytes() != bytes {
        return Err(PhongError::Source(GraphError::UnapprovedBytes));
    }
    let p = profile(fixture)?;
    let d = raw::acquire(bytes).map_err(|e| PhongError::Source(GraphError::Acquisition(e)))?;
    let geometry = project_acquired_geometry(fixture, bytes, &d).map_err(PhongError::Source)?;
    let split = split_acquired_geometry(geometry, limits).map_err(PhongError::Split)?;
    project_scene(p, split, &d, bytes, limits)
}
fn effective<'a>(
    own: &'a [RawProperty],
    template: &'a [RawProperty],
    name: &[u8],
) -> Result<&'a RawProperty> {
    own.iter()
        .find(|p| p.name == name)
        .or_else(|| template.iter().find(|p| p.name == name))
        .ok_or(PhongError::Evidence(
            "missing exact authored/template property",
        ))
}
fn scalar(own: &[RawProperty], template: &[RawProperty], name: &[u8]) -> Result<f64> {
    let [RawScalar::F64(bits)] = effective(own, template, name)?.values else {
        return evidence("expected raw scalar factor");
    };
    let v = f64::from_bits(*bits);
    if !v.is_finite() {
        return evidence("nonfinite raw scalar factor");
    }
    Ok(v)
}
fn integer(own: &[RawProperty], template: &[RawProperty], name: &[u8]) -> Result<i32> {
    let [RawScalar::I32(v)] = effective(own, template, name)?.values else {
        return evidence("expected raw integer property");
    };
    Ok(*v)
}
fn color(own: &[RawProperty], template: &[RawProperty], name: &[u8]) -> Result<[f64; 3]> {
    let [RawScalar::F64(a), RawScalar::F64(b), RawScalar::F64(c)] =
        effective(own, template, name)?.values
    else {
        return evidence("expected raw RGB/vector value");
    };
    let v = [*a, *b, *c].map(f64::from_bits);
    if !v.iter().all(|v| v.is_finite()) {
        return evidence("nonfinite raw RGB/vector");
    }
    Ok(v)
}
fn exact_property(actual: &fbx_rs::Material, p: &RawProperty) -> bool {
    let Some(v) = actual.source_property(p.name) else {
        return false;
    };
    match p.values {
        [RawScalar::I32(i)] => v.value_int == i64::from(*i),
        [RawScalar::String(s)] => v.value_str == *s,
        _ => {
            p.values.len() <= 4
                && p.values
                    .iter()
                    .zip(v.value_real)
                    .all(|(raw, actual)| matches!(raw,RawScalar::F64(b) if actual.to_bits()==*b))
        }
    }
}
fn check_map(
    actual: &fbx_rs::Material,
    name: &str,
    values: &[f64],
    texture: Option<usize>,
) -> Result<()> {
    let m = actual
        .fbx_map(name)
        .ok_or(PhongError::Evidence("missing codec FBX map"))?;
    if m.value[..values.len()]
        .iter()
        .zip(values)
        .any(|(a, b)| a.to_bits() != b.to_bits())
        || m.texture != texture
        || (texture.is_some() && (!m.texture_enabled || m.feature_disabled))
    {
        return evidence("actual codec FBX map factor/texture differs");
    }
    Ok(())
}
fn qualify_material(
    raw: &RawPhongMaterial,
    template: &[RawProperty],
    actual: &fbx_rs::Material,
    texture: Option<usize>,
) -> Result<scene::MaterialModel> {
    if raw.shading.1 != b"Phong"
        || raw.multilayer.1 != 0
        || actual.shading_model() != "Phong"
        || actual.source_id() != Some(raw.id)
    {
        return evidence("unqualified exact Phong source material identity");
    }
    let names = raw
        .props
        .iter()
        .chain(template)
        .map(|p| p.name)
        .collect::<BTreeSet<_>>();
    for name in names {
        if !exact_property(actual, effective(raw.props, template, name)?) {
            return evidence(
                "codec material resolved property differs from exact raw property/template",
            );
        }
    }
    let c = |name| color(raw.props, template, name);
    let s = |name| scalar(raw.props, template, name);
    let diffuse = c(b"DiffuseColor")?;
    let df = s(b"DiffuseFactor")?;
    let specular = c(b"SpecularColor")?;
    let sf = s(b"SpecularFactor")?;
    let emissive = c(b"EmissiveColor")?;
    let ef = s(b"EmissiveFactor")?;
    let shininess = s(b"ShininessExponent")?;
    if s(b"Shininess")? != shininess
        || s(b"Opacity")? != 1.
        || s(b"TransparencyFactor")? != 0.
        || c(b"TransparentColor")? != [0.; 3]
        || s(b"AmbientFactor")? != 0.
        || s(b"ReflectionFactor")? != 0.
        || s(b"BumpFactor")? != 0.
        || c(b"NormalMap")? != [0.; 3]
        || c(b"Bump")? != [0.; 3]
        || c(b"DisplacementColor")? != [0.; 3]
        || c(b"VectorDisplacementColor")? != [0.; 3]
        || (texture.is_some() && (diffuse != [1.; 3] || df != 1.))
    {
        return evidence("unsupported material contribution or ambiguous linked texture tint");
    }
    check_map(actual, "diffuse_color", &diffuse, texture)?;
    check_map(actual, "diffuse_factor", &[df], None)?;
    check_map(actual, "specular_color", &specular, None)?;
    check_map(actual, "specular_factor", &[sf], None)?;
    check_map(actual, "specular_exponent", &[shininess], None)?;
    check_map(actual, "emission_color", &emissive, None)?;
    check_map(actual, "emission_factor", &[ef], None)?;
    let diffuse = diffuse.map(|v| v * df);
    Ok(scene::MaterialModel::Phong {
        diffuse: [diffuse[0], diffuse[1], diffuse[2], 1.],
        specular: specular.map(|v| v * sf),
        shininess,
        emissive: emissive.map(|v| v * ef),
    })
}
fn qualify_texture(raw: &RawPhongTexture, template: &[RawProperty]) -> Result<()> {
    let i = |name| integer(raw.props, template, name);
    let c = |name| color(raw.props, template, name);
    // Exact known single direct diffuse image; all alpha pixels opaque.
    // Preserve template mip flag separately; no guessed min/mag filtering.
    if i(b"UseMaterial")? != 1
        || i(b"UseMipMap")? != 0
        || i(b"UVSwap")? != 0
        || i(b"CurrentMappingType")? != 0
        || i(b"TextureTypeUse")? != 0
        || i(b"AlphaSource")? != 2
        || i(b"PremultiplyAlpha")? != 1
        || i(b"CurrentTextureBlendMode")? != 1
        || scalar(raw.props, template, b"Texture alpha")? != 1.
        || c(b"Translation")? != [0.; 3]
        || c(b"Rotation")? != [0.; 3]
        || c(b"Scaling")? != [1.; 3]
        || c(b"TextureRotationPivot")? != [0.; 3]
        || c(b"TextureScalingPivot")? != [0.; 3]
    {
        return evidence("unsupported texture mapping or source flags");
    }
    Ok(())
}
fn name(label: &[u8]) -> Result<String> {
    let Some(s) = label.split(|b| *b == 0).next() else {
        return evidence("missing source display label");
    };
    std::str::from_utf8(s)
        .map(str::to_owned)
        .map_err(|_| PhongError::Evidence("source display label not UTF-8"))
}
fn next_id(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| PhongError::Limit("canonical ID extent"))
}
fn wrap(n: i64) -> Result<scene::Wrap> {
    match n {
        0 => Ok(scene::Wrap::Repeat),
        1 => Ok(scene::Wrap::Clamp),
        _ => evidence("unsupported source wrap"),
    }
}
fn project_scene(
    p: &RawPhongProfile,
    split: SplitProjection,
    d: &Diagnostic,
    bytes: &[u8],
    limits: &scene::Limits,
) -> Result<CanonicalPhongScene> {
    let g = split.geometry();
    let uv = g.uv();
    let mg = uv.material();
    if p.model != g.raw().model
        || p.culling.1 != b"CullingOff"
        || p.materials.len() != mg.materials.len()
        || p.textures.len() != mg.textures.len()
        || p.videos.len() != mg.videos.len()
        || g.source_space().source_meters_per_unit() != 1.
        || g.raw().time_mode.1 != 6
        || f64::from_bits(g.raw().custom_rate.1) != 30.
    {
        return evidence("unqualified exact Phong scene inventory/source unit");
    }
    let mut out = scene::Scene {
        source: scene::SourceIdentity {
            format: "FBX".into(),
            version: d.evidence.version.to_string(),
            content_sha256: Some(Sha256::digest(bytes).into()),
            space: Some(scene::SourceSpace {
                right: scene::Axis::PosX,
                up: scene::Axis::PosY,
                forward: scene::Axis::PosZ,
                unit_meters: g.source_space().source_meters_per_unit(),
                frame_rate: Some(scene::FrameRate {
                    numerator: 30,
                    denominator: 1,
                }),
            }),
        },
        ..scene::Scene::default()
    };
    let mut texture_map = BTreeMap::new();
    let mut image_map = BTreeMap::new();
    let mut sampler_map = BTreeMap::new();
    let mut material_map = BTreeMap::new();
    for video in &mg.videos {
        let proof = p
            .videos
            .iter()
            .find(|v| v.id == video.raw.id)
            .ok_or(PhongError::Evidence("missing exact PNG source proof"))?;
        let source = mg
            .textures
            .iter()
            .find(|t| t.raw.video == video.raw.id)
            .ok_or(PhongError::Evidence(
                "missing authenticated Video attachment",
            ))?;
        let bytes = d.scene.textures()[source.effective_index].content();
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        if bytes.len() != video.raw.content.length
            || digest != video.raw.content.sha256
            || proof.png.dimensions != [2, 2]
            || proof.png.cicp != [1, 13, 0, 1]
            || proof.png.srgb_intent != 3
            || proof.png.rgba.len() != 16
            || proof
                .png
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[3] != 255)
        {
            return evidence("unqualified exact embedded opaque sRGB payload");
        }
        let id = scene::ImageId::new(next_id(out.images.len())?);
        if image_map.insert(SourceId(video.raw.id), id).is_some() {
            return evidence("duplicate Video identity");
        }
        out.images.push(scene::Image {
            name: name(&video.raw_label)?,
            mime: scene::ImageMime::Png,
            encoded: bytes.to_vec(),
            sha256: Some(digest),
            dimensions: Some(proof.png.dimensions),
        });
    }
    for t in &mg.textures {
        let raw = p
            .textures
            .iter()
            .find(|r| r.id == t.raw.id)
            .ok_or(PhongError::Evidence(
                "missing exact texture property source",
            ))?;
        qualify_texture(raw, p.texture_template)?;
        if t.raw.property != b"DiffuseColor" {
            return evidence("unsupported ordinary source texture role");
        }
        let uv_binding = uv
            .texture_bindings()
            .iter()
            .find(|u| u.raw.id == t.raw.id)
            .ok_or(PhongError::Evidence("missing exact UV binding"))?;
        let source = SourceId(t.raw.id);
        let sampler = scene::SamplerId::new(next_id(out.samplers.len())?);
        if sampler_map.insert(source, sampler).is_some() {
            return evidence("duplicate texture sampler source");
        }
        out.samplers.push(scene::Sampler {
            wrap_u: wrap(uv_binding.codec_wrap[0])?,
            wrap_v: wrap(uv_binding.codec_wrap[1])?,
            mag: None,
            min: None,
        });
        let id = scene::TextureId::new(next_id(out.textures.len())?);
        if texture_map.insert(source, id).is_some() {
            return evidence("duplicate source texture identity");
        }
        let image = *image_map
            .get(&SourceId(t.raw.video))
            .ok_or(PhongError::Evidence("missing mapped source Video ID"))?;
        out.textures.push(scene::Texture {
            name: name(&t.raw_label)?,
            image,
            sampler: Some(sampler),
        });
    }
    for m in &mg.materials {
        let raw = p
            .materials
            .iter()
            .find(|r| r.id == m.raw.id)
            .ok_or(PhongError::Evidence(
                "missing exact source material properties",
            ))?;
        let actual = &d.scene.materials()[m.effective_index];
        let attachments = mg
            .textures
            .iter()
            .filter(|t| t.raw.material == m.raw.id)
            .collect::<Vec<_>>();
        let mut bindings = Vec::new();
        let texture = match attachments.as_slice() {
            [] => None,
            [t] => {
                let ub = uv
                    .texture_bindings()
                    .iter()
                    .find(|u| u.raw.id == t.raw.id)
                    .ok_or(PhongError::Evidence(
                        "missing exact material/UV association",
                    ))?;
                let index = u16::try_from(ub.bound_set_index)
                    .map_err(|_| PhongError::Limit("UV set ID extent"))?;
                let id = *texture_map
                    .get(&SourceId(t.raw.id))
                    .ok_or(PhongError::Evidence("missing mapped texture ID"))?;
                bindings.push(scene::TextureBinding {
                    role: scene::TextureRole::BaseColor,
                    texture: id,
                    uv_set: index,
                    offset: [0., 0.],
                    scale: [1., 1.],
                    rotation: 0.,
                    color_space: scene::ColorSpace::Srgb,
                });
                Some(t.effective_index)
            }
            _ => return evidence("unsupported multiple material attachments"),
        };
        let model = qualify_material(raw, p.material_template, actual, texture)?;
        let id = scene::MaterialId::new(next_id(out.materials.len())?);
        if material_map.insert(SourceId(m.raw.id), id).is_some() {
            return evidence("duplicate material source identity");
        }
        out.materials.push(scene::Material {
            name: actual.name().to_owned(),
            model,
            alpha: scene::AlphaMode::Opaque,
            double_sided: true,
            gltf: None,
            textures: bindings,
        });
    }
    for prim in split.primitives() {
        let id = *material_map
            .get(&prim.source_material)
            .ok_or(PhongError::Evidence(
                "missing actual canonical material binding",
            ))?;
        out.primitives.push(scene::Primitive {
            positions: prim.positions.clone(),
            corner_to_position: prim.corner_to_position.clone(),
            triangles: prim.triangles.clone(),
            corner_normals: Some(prim.corner_normals.clone()),
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: prim.uv_sets.clone(),
            morph_targets: vec![],
            material: Some(id),
        });
    }
    let ids = (0..out.primitives.len())
        .map(|i| next_id(i).map(scene::PrimitiveId::new))
        .collect::<Result<Vec<_>>>()?;
    let mesh = &d.scene.meshes()[mg.effective_geometry_index];
    let node = &d.scene.nodes()[mg.effective_node_index];
    out.meshes.push(scene::Mesh {
        name: mesh.name().to_owned(),
        primitives: ids,
        morph_slots: vec![],
        default_morph_weights: None,
    });
    out.nodes.push(scene::Node {
        name: node.name().to_owned(),
        source_id: Some(p.model.to_string()),
        parent: None,
        local: g.node_world(),
        instance: Some(scene::MeshInstance {
            mesh: scene::MeshId::new(0),
            geometry_to_node: scene::Affine64::IDENTITY,
            binding: None,
            morph_weights: None,
        }),
    });
    out.roots.push(scene::RootSet {
        name: "FBX source roots".into(),
        roots: vec![scene::NodeId::new(0)],
    });
    out.default_root_set = Some(scene::RootSetId::new(0));
    let validated = out.validate(limits).map_err(PhongError::Validation)?;
    if validated.world(scene::NodeId::new(0)) != Some(g.node_world())
        || validated.geometry_world(scene::NodeId::new(0)) != Some(g.geometry_world())
    {
        return evidence("actual validated world transform differs");
    }
    Ok(CanonicalPhongScene {
        scene: validated,
        split,
        raw: *p,
        material_map,
        texture_map,
        image_map,
        sampler_map,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupted_raw_shading_texture_identity_or_transform_refuses() {
        let f = KnownUvFixture::Independent;
        let p = profile(f).unwrap();
        let d = raw::acquire(f.bytes()).unwrap();
        let m = &p.materials[0];
        let actual = d
            .scene
            .materials()
            .iter()
            .find(|m2| m2.source_id() == Some(m.id))
            .unwrap();
        let texture = d
            .scene
            .textures()
            .iter()
            .position(|t| t.source_id() == Some(p.textures[0].id))
            .unwrap();
        assert!(qualify_material(m, p.material_template, actual, Some(texture)).is_ok());
        let mut bad = *m;
        bad.shading.1 = b"Lambert";
        assert!(qualify_material(&bad, p.material_template, actual, Some(texture)).is_err());
        let mut bad = *m;
        bad.id = 123;
        assert!(qualify_material(&bad, p.material_template, actual, Some(texture)).is_err());
        let mut bad = p.textures[0];
        bad.props = &[RawProperty {
            record: 1,
            name: b"UseMaterial",
            descriptors: [b"", b"", b""],
            values: &[RawScalar::I32(0)],
        }];
        assert!(qualify_texture(&bad, p.texture_template).is_err());
        bad.props = &[
            RawProperty {
                record: 1,
                name: b"UseMaterial",
                descriptors: [b"", b"", b""],
                values: &[RawScalar::I32(1)],
            },
            RawProperty {
                record: 2,
                name: b"Translation",
                descriptors: [b"", b"", b""],
                values: &[
                    RawScalar::F64(4607182418800017408),
                    RawScalar::F64(0),
                    RawScalar::F64(0),
                ],
            },
        ];
        assert!(qualify_texture(&bad, p.texture_template).is_err());
    }
}
