//! Generic direct, contained FBX texture resource projection. Raw source OO
//! Video identity and material OP edges are authoritative. No external path
//! opens, image alias guessing or unknown texture fallback.
use crate::TransferError;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    Diagnostic, EdgeKind, Scalar, SourceId,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
type Result<T> = std::result::Result<T, TransferError>;
fn bad<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Invalid(s))
}
fn refuse<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Unsupported(s))
}
const MAX_IMAGES: usize = 4096;
const MAX_PAYLOAD: usize = 8 << 20;
const MAX_PIXELS: u64 = 16_777_216;
#[derive(Debug, Serialize)]
pub struct ImageResource {
    pub video_source_id: i64,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub dimensions: [u32; 2],
    pub sha256: [u8; 32],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_dependency: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct DirectTexture {
    pub source_id: i64,
    pub name: String,
    pub image: usize,
    pub uv_name: String,
    pub wrap: [i64; 2],
    pub offset: [f64; 2],
    pub repeat: [f64; 2],
    #[serde(skip_serializing_if = "is_zero")]
    pub rotation: f64,
}
fn is_zero(v: &f64) -> bool {
    *v == 0.
}
#[derive(Debug, Serialize)]
pub struct DirectBinding {
    pub material_source_id: i64,
    pub slot: &'static str,
    pub texture: usize,
    pub srgb: bool,
}
#[derive(Debug, Serialize, Default)]
pub struct GenericTextureResources {
    pub images: Vec<ImageResource>,
    pub textures: Vec<DirectTexture>,
    pub bindings: Vec<DirectBinding>,
}
fn image_header(bytes: &[u8]) -> Result<(&'static str, [u32; 2])> {
    let (mime, dim) = if bytes.len() >= 33
        && &bytes[..8] == b"\x89PNG\r\n\x1a\n"
        && &bytes[12..16] == b"IHDR"
        && u32::from_be_bytes(bytes[8..12].try_into().unwrap()) == 13
    {
        (
            "image/png",
            [
                u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
                u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
            ],
        )
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        let mut i = 2usize;
        let mut found = None;
        while i < bytes.len() {
            if bytes[i] != 0xff {
                return bad("JPEG marker");
            }
            while i < bytes.len() && bytes[i] == 0xff {
                i += 1
            }
            let marker = *bytes.get(i).ok_or(TransferError::Invalid("JPEG marker"))?;
            i += 1;
            if matches!(marker, 0xd9 | 0xda) {
                break;
            }
            if matches!(marker, 0x01 | 0xd0..=0xd7) {
                continue;
            }
            let len = usize::from(u16::from_be_bytes(
                bytes
                    .get(i..i + 2)
                    .ok_or(TransferError::Invalid("JPEG segment length"))?
                    .try_into()
                    .unwrap(),
            ));
            let end = i
                .checked_add(len)
                .filter(|v| *v <= bytes.len())
                .ok_or(TransferError::Invalid("JPEG segment extent"))?;
            if len < 2 {
                return bad("JPEG segment");
            }
            if matches!(marker,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
                if len < 8 {
                    return bad("JPEG SOF");
                }
                let h = u16::from_be_bytes(bytes[i + 3..i + 5].try_into().unwrap());
                let w = u16::from_be_bytes(bytes[i + 5..i + 7].try_into().unwrap());
                found = Some([u32::from(w), u32::from(h)]);
                break;
            }
            i = end;
        }
        (
            "image/jpeg",
            found.ok_or(TransferError::Invalid("JPEG dimensions"))?,
        )
    } else {
        return refuse("embedded image encoding not PNG or JPEG");
    };
    if dim.contains(&0) || u64::from(dim[0]) * u64::from(dim[1]) > MAX_PIXELS {
        return Err(TransferError::ResourceLimit);
    }
    Ok((mime, dim))
}
fn scalar(v: &Scalar) -> f64 {
    match v {
        Scalar::I32(x) => f64::from(*x),
        Scalar::I64(x) => *x as f64,
        Scalar::F32(x) => f64::from(f32::from_bits(*x)),
        Scalar::F64(x) => f64::from_bits(*x),
    }
}
fn binding_slot(prop: &[u8]) -> Result<(&'static str, bool)> {
    Ok(match prop {
        b"DiffuseColor" | b"Maya|TEX_color_map" => ("map", true),
        b"NormalMap" | b"Maya|TEX_normal_map" => ("normalMap", false),
        b"Bump" => ("bumpMap", false),
        b"TransparentColor" | b"TransparencyFactor" => ("alphaMap", false),
        b"SpecularColor" => ("specularMap", true),
        b"Maya|TEX_ao_map" => ("aoMap", false),
        b"DisplacementColor" => ("displacementMap", false),
        b"ReflectionColor" => ("envMap", true),
        // Original editor intentionally ignores emissive; no hidden omission.
        b"EmissiveColor" => return refuse("emissive texture needs qualified export roundtrip"),
        _ => return refuse("unrepresented material texture slot"),
    })
}
pub fn project(d: &Diagnostic) -> Result<GenericTextureResources> {
    project_with_dependencies(d, None)
}
fn dependency_error(error: crate::selected_dependencies::DependencyError) -> TransferError {
    use crate::selected_dependencies::DependencyError as E;
    match error {
        E::ResourceLimit => TransferError::ResourceLimit,
        E::Missing => TransferError::Unsupported("selected external texture missing"),
        E::Ambiguous => TransferError::Unsupported("ambiguous selected external texture"),
        E::ConflictingAuthoredNames => {
            TransferError::Unsupported("conflicting authored external texture names")
        }
        E::InvalidAuthoredReference => {
            TransferError::Unsupported("invalid authored external texture reference")
        }
        E::InvalidSelectedName | E::DuplicateSelectedName => {
            TransferError::Invalid("invalid or duplicate selected dependency name")
        }
    }
}
fn raw_reference(
    o: &mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::Object,
) -> Result<(&str, &str)> {
    let value = |name: &[u8]| -> Result<&str> {
        o.resource_names
            .iter()
            .find(|(k, _)| k == name)
            .map_or(Ok(""), |(_, v)| {
                std::str::from_utf8(v)
                    .map_err(|_| TransferError::Unsupported("non-UTF8 authored texture reference"))
            })
    };
    Ok((value(b"RelativeFilename")?, value(b"Filename")?))
}

/// Checked resource projection for the layered source graph. The original
/// source texture index is retained even when a composite occupies a slot.
/// No renderer/material substitution is authorized by this source-only DTO.
#[derive(Debug, Serialize)]
pub struct SourceFileTexture {
    pub source_index: usize,
    pub source_id: i64,
    pub name: String,
    pub image: usize,
    pub uv_name: String,
    pub wrap: [i64; 2],
    pub translation: Option<[f64; 3]>,
    pub rotation: Option<[f64; 3]>,
    pub scaling: Option<[f64; 3]>,
}
#[derive(Debug, Default, Serialize)]
pub struct SourceFileResources {
    pub images: Vec<ImageResource>,
    pub textures: Vec<SourceFileTexture>,
}
#[derive(Debug, Serialize)]
pub struct SourceMaterialBinding {
    pub material_source_id: i64,
    pub texture_source_index: usize,
    pub texture_source_id: i64,
    pub property: Vec<u8>,
}
#[derive(Debug, Serialize)]
pub struct SourceUvBinding {
    pub mesh_source_id: i64,
    pub material_source_id: i64,
    pub texture_source_id: i64,
    pub uv_index: usize,
    pub uv_name: String,
}
#[derive(Debug, Serialize)]
pub struct LayeredResourceGraph {
    pub files: SourceFileResources,
    pub composites: Vec<crate::layered_texture_source::LayeredSource>,
    pub material_bindings: Vec<SourceMaterialBinding>,
    pub uv_bindings: Vec<SourceUvBinding>,
}

fn file_resources(
    d: &Diagnostic,
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    layered_allowed: bool,
) -> Result<SourceFileResources> {
    let s = &d.scene;
    if s.textures().len() > MAX_IMAGES {
        return Err(TransferError::ResourceLimit);
    }
    let objects = d
        .evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    let mut out = SourceFileResources::default();
    let mut images = BTreeMap::<SourceId, usize>::new();
    let mut texture_ids = BTreeMap::new();
    let mut budget = 0usize;
    let mut pixels = 0u64;
    for (i, t) in s.textures().iter().enumerate() {
        if t.is_layered() {
            if layered_allowed {
                continue;
            }
            return refuse("layered FBX texture compositing");
        }
        let id = SourceId(
            t.source_id()
                .ok_or(TransferError::Invalid("texture source ID"))?,
        );
        if texture_ids.insert(id, out.textures.len()).is_some() {
            return bad("duplicate texture ID");
        }
        let raw = objects
            .get(&id)
            .filter(|o| o.kind == b"Texture")
            .ok_or(TransferError::Invalid("raw texture object"))?;
        let videos = d
            .evidence
            .edges
            .iter()
            .filter(|e| {
                e.to == id
                    && e.kind == EdgeKind::Object
                    && objects.get(&e.from).is_some_and(|o| o.kind == b"Video")
            })
            .map(|e| e.from)
            .collect::<Vec<_>>();
        let [video] = videos.as_slice() else {
            return refuse("ambiguous or missing texture Video identity");
        };
        let (payload, selected_dependency) = if t.content().is_empty() {
            let dependencies = dependencies.ok_or(TransferError::Unsupported(
                "external texture requires explicit local dependency selection",
            ))?;
            let video_object = objects
                .get(video)
                .ok_or(TransferError::Invalid("raw Video object"))?;
            let (relative, filename) = raw_reference(video_object)?;
            let (tr, tf) = raw_reference(raw)?;
            let chosen = if relative.is_empty() && filename.is_empty() {
                dependencies.resolve(tr, tf).map_err(dependency_error)?
            } else {
                let chosen = dependencies
                    .resolve(relative, filename)
                    .map_err(dependency_error)?;
                if !tr.is_empty() || !tf.is_empty() {
                    let from_texture = dependencies.resolve(tr, tf).map_err(dependency_error)?;
                    if chosen.name != from_texture.name {
                        return refuse("Video/Texture selected dependency identity differs");
                    }
                }
                chosen
            };
            (chosen.bytes, Some(chosen.name.to_owned()))
        } else {
            (t.content(), None)
        };
        let image = if let Some(&j) = images.get(video) {
            if out.images[j].bytes != payload
                || out.images[j].selected_dependency != selected_dependency
            {
                return bad("shared Video payload differs");
            }
            j
        } else {
            let (mime, dimensions) = image_header(payload)?;
            budget = budget
                .checked_add(payload.len())
                .filter(|n| *n <= MAX_PAYLOAD)
                .ok_or(TransferError::ResourceLimit)?;
            pixels = pixels
                .checked_add(u64::from(dimensions[0]) * u64::from(dimensions[1]))
                .filter(|n| *n <= MAX_PIXELS)
                .ok_or(TransferError::ResourceLimit)?;
            let j = out.images.len();
            images.insert(*video, j);
            out.images.push(ImageResource {
                video_source_id: video.0,
                mime,
                bytes: payload.to_vec(),
                dimensions,
                sha256: Sha256::digest(payload).into(),
                selected_dependency,
            });
            j
        };
        let vector = |n: &[u8]| -> Result<Option<[f64; 3]>> {
            let mut props = raw.properties.iter().filter(|p| p.name == n);
            let Some(p) = props.next() else {
                return Ok(None);
            };
            if props.next().is_some() {
                return bad("duplicate texture transform property");
            }
            if p.values.len() != 3 {
                return bad("texture transform property extent");
            }
            let v = std::array::from_fn(|i| scalar(&p.values[i]));
            if v.iter().any(|v| !v.is_finite()) {
                return bad("nonfinite texture transform");
            }
            Ok(Some(v))
        };
        let translation = vector(b"Translation")?;
        let scaling = vector(b"Scaling")?;
        let rotation = vector(b"Rotation")?;
        let wrap = t.wrap();
        out.textures.push(SourceFileTexture {
            source_index: i,
            source_id: id.0,
            name: t.name().into(),
            image,
            uv_name: t.uv_set().into(),
            wrap,
            translation,
            rotation,
            scaling,
        });
    }
    Ok(out)
}
pub fn project_with_dependencies(
    d: &Diagnostic,
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<GenericTextureResources> {
    let source = file_resources(d, dependencies, false)?;
    let mut out = GenericTextureResources {
        images: source.images,
        ..Default::default()
    };
    let s = &d.scene;
    let objects = d
        .evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    for t in source.textures {
        let obj = objects
            .get(&SourceId(t.source_id))
            .ok_or(TransferError::Invalid("direct sampler source object"))?;
        let prop = |name: &[u8]| {
            obj.properties.iter().find(|p| p.name == name).or_else(|| {
                d.evidence
                    .file_texture_template
                    .as_ref()
                    .and_then(|props| props.iter().find(|p| p.name == name))
            })
        };
        let vector = |name: &[u8], default: [f64; 3]| -> Result<[f64; 3]> {
            match prop(name) {
                None => Ok(default),
                Some(p) if p.values.len() == 3 => Ok(std::array::from_fn(|i| scalar(&p.values[i]))),
                _ => bad("direct sampler property extent"),
            }
        };
        let flag = |name: &[u8], default: i64| -> Result<i64> {
            match prop(name).map(|p| p.values.as_slice()) {
                None => Ok(default),
                Some([Scalar::I32(v)]) => Ok(i64::from(*v)),
                Some([Scalar::I64(v)]) => Ok(*v),
                _ => bad("direct sampler flag type"),
            }
        };
        let translation = vector(b"Translation", [0.; 3])?;
        let scale = vector(b"Scaling", [1.; 3])?;
        let rotation = vector(b"Rotation", [0.; 3])?;
        let sp = vector(b"TextureScalingPivot", [0.; 3])?;
        let rp = vector(b"TextureRotationPivot", [0.; 3])?;
        if rotation[..2] != [0.; 2]
            || translation[2] != 0.
            || scale[2] != 1.
            || sp[2] != 0.
            || rp[2] != 0.
            || flag(b"UVSwap", 0)? != 0
            || !matches!(flag(b"CurrentMappingType", 0)?, 0 | 6)
        {
            return refuse("unqualified nonplanar texture mapping");
        }
        if t.wrap.iter().any(|v| !matches!(v, 0 | 1))
            || flag(b"WrapModeU", t.wrap[0])? != t.wrap[0]
            || flag(b"WrapModeV", t.wrap[1])? != t.wrap[1]
        {
            return refuse("texture sampler wrap");
        }
        let mapping = crate::texture_uv_affine::planar_texture_affine(
            crate::texture_uv_affine::PlanarTexturePlacement {
                translation: [translation[0], translation[1]],
                scale: [scale[0], scale[1]],
                rotation_degrees: rotation[2],
                scaling_pivot: [sp[0], sp[1]],
                rotation_pivot: [rp[0], rp[1]],
            },
        )?;
        let m = mapping.uv_to_texture.0;
        let zero = |v: f64| if v == 0. { 0. } else { v };
        // Three's sampling convention is inverse scale times inverse
        // rotation, then the already composed affine translation.
        let offset = [zero(m[9]), zero(m[10])];
        let repeat = [1. / scale[0], 1. / scale[1]];
        let rotation_radians = zero(rotation[2].to_radians());
        out.textures.push(DirectTexture {
            source_id: t.source_id,
            name: t.name,
            image: t.image,
            uv_name: t.uv_name,
            wrap: t.wrap,
            offset,
            repeat,
            rotation: rotation_radians,
        });
    }
    for m in s.materials() {
        let id = SourceId(
            m.source_id()
                .ok_or(TransferError::Invalid("material source ID"))?,
        );
        if objects.get(&id).is_none_or(|o| o.kind != b"Material") {
            return bad("raw material identity");
        }
        let mut used = BTreeSet::new();
        for b in m.textures() {
            let tx = out
                .textures
                .get(b.texture)
                .ok_or(TransferError::Invalid("material texture reference"))?;
            let n = d
                .evidence
                .edges
                .iter()
                .filter(|e| {
                    e.from == SourceId(tx.source_id)
                        && e.to == id
                        && matches!(&e.kind,EdgeKind::Property(p)if p==&b.material_prop)
                })
                .count();
            if n != 1 {
                return bad("raw material texture OP identity");
            }
            let (slot, srgb) = binding_slot(&b.material_prop)?;
            if !used.insert(slot) {
                return refuse("multiple maps for a single material slot");
            }
            out.bindings.push(DirectBinding {
                material_source_id: id.0,
                slot,
                texture: b.texture,
                srgb,
            });
        }
    }
    Ok(out)
}
/// Read the same byte slice through the authoritative raw-array gate and
/// public codec. Keep source material slots, all child sampler records and
/// exact Video identity, without performing pixel compositing or changing
/// the live direct-only renderer route.
pub fn project_layered_source_resources(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<LayeredResourceGraph> {
    let (d, composites) = crate::layered_texture_source::acquire_layered_source(bytes)?;
    layered_resource_graph(&d, composites, dependencies)
}
pub(crate) fn layered_resources_from_diagnostic(
    bytes: &[u8],
    d: &Diagnostic,
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<LayeredResourceGraph> {
    let composites = crate::layered_texture_source::layered_from_diagnostic(bytes, d)?;
    layered_resource_graph(d, composites, dependencies)
}
fn layered_resource_graph(
    d: &Diagnostic,
    composites: Vec<crate::layered_texture_source::LayeredSource>,
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<LayeredResourceGraph> {
    if composites.is_empty() {
        return refuse("source has no layered texture");
    }
    let files = file_resources(d, dependencies, true)?;
    let s = &d.scene;
    let mut material_bindings = Vec::new();
    let mut uv_bindings = Vec::new();
    for (material_index, m) in s.materials().iter().enumerate() {
        let id = m
            .source_id()
            .ok_or(TransferError::Invalid("material source ID"))?;
        let mut properties = BTreeSet::new();
        for b in m.textures() {
            let tx = s
                .textures()
                .get(b.texture)
                .ok_or(TransferError::Invalid("material texture reference"))?;
            let tid = tx
                .source_id()
                .ok_or(TransferError::Invalid("texture source ID"))?;
            let n = d
                .evidence
                .edges
                .iter()
                .filter(|e| {
                    e.from == SourceId(tid)
                        && e.to == SourceId(id)
                        && matches!(&e.kind,EdgeKind::Property(p) if p == &b.material_prop)
                })
                .count();
            if n != 1 || !properties.insert(b.material_prop.clone()) {
                return bad("raw material texture OP identity");
            }
            material_bindings.push(SourceMaterialBinding {
                material_source_id: id,
                texture_source_index: b.texture,
                texture_source_id: tid,
                property: b.material_prop.clone(),
            });
            let children = if tx.is_layered() {
                let comp = composites
                    .iter()
                    .find(|c| c.texture == b.texture && c.source_id == tid)
                    .ok_or(TransferError::Invalid("composite material source identity"))?;
                comp.layers.iter().map(|l| l.texture).collect::<Vec<_>>()
            } else {
                vec![b.texture]
            };
            for (mi, mesh) in s.meshes().iter().enumerate() {
                if !mesh.materials().contains(&material_index) {
                    continue;
                }
                let mesh_id = d
                    .meshes
                    .get(mi)
                    .ok_or(TransferError::Invalid("mesh source identity"))?
                    .source
                    .0;
                for child in &children {
                    let file = files
                        .textures
                        .iter()
                        .find(|t| t.source_index == *child)
                        .ok_or(TransferError::Invalid("missing composite file resource"))?;
                    let sets = mesh.uv_sets();
                    let matches = sets
                        .iter()
                        .enumerate()
                        .filter(|(_, u)| u.name() == file.uv_name)
                        .collect::<Vec<_>>();
                    let (uv_index, uv) = match matches.as_slice() {
                        [(index, uv)] => (*index, *uv),
                        [] if file.uv_name.is_empty() && sets.len() == 1 => (0, &sets[0]),
                        _ => return refuse("missing or ambiguous layered child UV binding"),
                    };
                    uv_bindings.push(SourceUvBinding {
                        mesh_source_id: mesh_id,
                        material_source_id: id,
                        texture_source_id: file.source_id,
                        uv_index,
                        uv_name: uv.name().into(),
                    });
                }
            }
        }
    }
    // Check the reverse inventory too: a codec must not silently drop a
    // raw texture/material property connection.
    let texture_ids = s
        .textures()
        .iter()
        .map(|t| {
            t.source_id()
                .map(SourceId)
                .ok_or(TransferError::Invalid("texture source ID"))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let material_ids = s
        .materials()
        .iter()
        .map(|m| {
            m.source_id()
                .map(SourceId)
                .ok_or(TransferError::Invalid("material source ID"))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let authored = d
        .evidence
        .edges
        .iter()
        .filter(|e| {
            texture_ids.contains(&e.from)
                && material_ids.contains(&e.to)
                && matches!(&e.kind, EdgeKind::Property(_))
        })
        .count();
    if authored != material_bindings.len() {
        return bad("incomplete raw material texture inventory");
    }
    Ok(LayeredResourceGraph {
        files,
        composites,
        material_bindings,
        uv_bindings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
    #[test]
    fn actual_direct_texture_source_resources() {
        for bytes in [
            include_bytes!(
                "../../fbx-loader/tests/fixtures/fixture-independent-material.fbx"
            )
            .as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-texture-sampling.fbx")
                .as_slice(),
        ] {
            let d = editor_raw::acquire(bytes).unwrap();
            let projected = project(&d).unwrap();
            assert_eq!(projected.textures.len(), 1);
            assert_eq!(projected.images.len(), 1);
            assert_eq!(projected.bindings.len(), 1);
            assert_eq!(projected.bindings[0].slot, "map");
            assert_eq!(projected.images[0].bytes, d.scene.textures()[0].content());
            assert_eq!(projected.textures[0].wrap, d.scene.textures()[0].wrap());
        }
    }
    #[test]
    fn actual_layered_resources_preserve_shared_video_and_child_uvs() {
        for (bytes,expected) in [
            (include_bytes!("../../fbx-loader/tests/fixtures/fixture-extended-texture-layered.fbx").as_slice(),"PanelUV"),
            (include_bytes!("../../fbx-loader/tests/fixtures/fixture-layered-combined-multi-uv.fbx").as_slice(),"DetailUV"),
        ] {
            let graph=project_layered_source_resources(bytes,None).unwrap();
            assert_eq!(graph.files.images.len(),1);
            let image=&graph.files.images[0];
            assert_eq!(image.dimensions,[2,2]);
            let expected_sha = [0x7f, 0xb5, 0x91, 0x8a, 0xc2, 0x9f, 0xcb, 0xc8, 0xb7, 0x09, 0x82, 0xe9, 0x17, 0x5e, 0x39, 0x43, 0x73, 0x14, 0x86, 0xd1, 0xd8, 0x98, 0x12, 0xbd, 0xd4, 0x99, 0x1e, 0x15, 0x37, 0x44, 0x62, 0x76];
            assert_eq!(image.sha256, expected_sha);
            assert_eq!(<[u8;32]>::from(Sha256::digest(&image.bytes)), expected_sha);
            assert_eq!(graph.files.textures.len(),2);
            let comp=&graph.composites[0];
            let [a,b]=comp.layers.as_slice() else {panic!("ordered source layers")};
            assert_eq!([a.mode,b.mode],[0,4]);
            assert_eq!([a.alpha,b.alpha],[1.,0.35]);
            let first=graph.files.textures.iter().find(|t|t.source_index==a.texture).unwrap();
            let second=graph.files.textures.iter().find(|t|t.source_index==b.texture).unwrap();
            assert_eq!(first.image,second.image);
            assert_eq!(first.uv_name,expected);
            assert_eq!(second.uv_name,"PanelUV");
            assert_eq!(first.translation,Some([0.125,-0.25,0.]));
            assert_eq!(first.rotation,Some([0.,0.,-0.25]));
            assert_eq!(first.scaling,Some([0.5,2.,1.]));
            assert_eq!(first.wrap,[1,1]);
            assert_eq!(second.translation,Some([-0.25,0.125,0.]));
            assert_eq!(second.rotation,Some([0.,0.,0.125]));
            assert_eq!(second.scaling,Some([2.,0.5,1.]));
            assert_eq!(second.wrap,[0,0]);
            assert_eq!(graph.material_bindings.len(),2);
            assert!(graph.material_bindings.iter().any(|b|b.property==b"DiffuseColor" && b.texture_source_id==comp.source_id));
            assert!(graph.material_bindings.iter().any(|b|b.property==b"SpecularFactor" && b.texture_source_id==second.source_id));
            assert!(graph.uv_bindings.iter().any(|b| b.texture_source_id==first.source_id && b.uv_name==expected));
            assert!(graph.uv_bindings.iter().any(|b| b.texture_source_id==second.source_id && b.uv_name=="PanelUV"));
            // No renderer cutover: unchanged normal route refuses composite.
            let d=editor_raw::acquire(bytes).unwrap();
            assert!(project(&d).is_err());
        }
        let missing = include_bytes!(
            "../../fbx-loader/tests/fixtures/fixture-layered-missing-child-uv.fbx"
        );
        assert!(project_layered_source_resources(missing, None).is_err());
    }
    #[test]
    fn actual_sdk_placement_with_pivots_to_direct_host_sampler() {
        let bytes = include_bytes!("../tests/fixtures/generic-textured-skin-mapping.fbx");
        let d = editor_raw::acquire_texture_sampler_evidence(bytes).unwrap();
        let r = project(&d).unwrap();
        let t = &r.textures[0];
        assert!((t.offset[0] + 0.25).abs() < 1e-12);
        assert!((t.offset[1] - 0.6875).abs() < 1e-12);
        assert_eq!(t.repeat, [2., 0.5]);
        assert!((t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert_eq!(t.wrap, [0, 0]);
        let actual = crate::generic_skin_scene::decode_generic_skin(bytes).unwrap();
        assert_eq!(
            actual
                .legacy_materials
                .unwrap()
                .texture_resources
                .unwrap()
                .textures[0]
                .repeat,
            [2., 0.5]
        );
    }
    #[test]
    fn bounds_and_format_refusal() {
        assert!(image_header(b"bad").is_err());
        assert!(image_header(&[0xff, 0xd8, 0xff, 0xc0, 0, 10]).is_err());
    }
}
