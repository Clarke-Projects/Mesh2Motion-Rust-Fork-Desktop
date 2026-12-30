//! Normal editor export authority. The renderer observes scene data; all
//! bind validation, topology, face-slot expansion, cluster construction,
//! compatibility mapping and encoded FBX bytes belong to Rust.
use crate::{
    flat_export::{checked_transform, f32_values, linear_color_to_srgb},
    legacy_material::{legacy_export_maps, legacy_material_properties, MaterialObservation},
    legacy_preset::LegacyExportPreset,
    legacy_writer::encode_editor_curve_modes_with_animated_morphs,
};
use m2m_scene::Affine64;
use m2m_scene_render_plan::layered_glsl::{
    opaque_mode_requires_full_opacity, opaque_mode_supported,
};
use mesh2motion_rust_fork_desktop_fbx::{
    export::{
        self, ExportAncestor, ExportBone, ExportClip, ExportCluster, ExportColorSet,
        ExportMapTexture, ExportMaterial, ExportMesh, ExportMorphShape, ExportParent, ExportScene,
        ExportTangentFrame, ExportTexture, ExportTrack, ExportTrackTarget, ExportUvSet,
        PreparedMorphCurveRows,
    },
    LayeredLayerOut, MappingOut, TrackProperty,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_EXPORT_INPUT: usize = 96 << 20;
pub const MAX_EXPORT_OUTPUT: usize = 96 << 20;
#[derive(Debug)]
pub enum NormalExportError {
    ResourceLimit,
    Invalid(&'static str),
    Unsupported(&'static str),
    Json,
    Writer(crate::legacy_writer::LegacyWriterError),
}
type Result<T> = std::result::Result<T, NormalExportError>;
fn invalid<T>(s: &'static str) -> Result<T> {
    Err(NormalExportError::Invalid(s))
}
fn unsupported<T>(s: &'static str) -> Result<T> {
    Err(NormalExportError::Unsupported(s))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    schema: u32,
    preset: String,
    nodes: Vec<Node>,
    materials: Vec<Material>,
    textures: Vec<Texture>,
    #[serde(default)]
    layered_textures: Vec<LayeredTextureObservation>,
    clips: Vec<Clip>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    name: String,
    parent: Option<usize>,
    local: [f64; 16],
    world: [f64; 16],
    bone: bool,
    mesh: Option<Mesh>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mesh {
    positions: Vec<[f64; 3]>,
    triangles: Vec<u32>,
    normals: Option<Vec<[f64; 3]>>,
    #[serde(default)]
    colors: Option<ObservedColor>,
    #[serde(default)]
    tangents: Option<Vec<[f64; 4]>>,
    uvs: Vec<Uv>,
    materials: Vec<usize>,
    groups: Vec<Group>,
    skin: Option<Skin>,
    #[serde(default)]
    morphs: Vec<ObservedMorph>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservedMorph {
    name: String,
    default_weight: f64,
    position_deltas: Vec<[f64; 3]>,
    normal_deltas: Option<Vec<[f64; 3]>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservedColor {
    name: String,
    values: Vec<[f64; 4]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Uv {
    name: String,
    source_name: Option<String>,
    values: Vec<[f64; 2]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    start: usize,
    count: usize,
    material: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Skin {
    joint_nodes: Vec<usize>,
    bind_matrix: [f64; 16],
    bone_inverses: Vec<[f64; 16]>,
    skin_indices: Vec<[u32; 4]>,
    skin_weights: Vec<[f64; 4]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Material {
    name: String,
    observation: MaterialObservation,
    bindings: Vec<TextureBinding>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextureBinding {
    slot: String,
    texture: usize,
    #[serde(default)]
    layered: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Texture {
    name: String,
    png: Vec<u8>,
    wrap: [u32; 2],
    uv_matrix: [f64; 9],
    channel: u16,
    uv_name: Option<String>,
    video_index: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayeredTextureObservation {
    name: String,
    layers: Vec<LayeredChildObservation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayeredChildObservation {
    texture: usize,
    mode: i32,
    alpha: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    name: String,
    duration: f64,
    tracks: Vec<Track>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    node: usize,
    property: String,
    interpolation: String,
    times: Vec<f64>,
    values: Vec<f64>,
}

fn affine(m: [f64; 16]) -> Result<Affine64> {
    if m.iter().any(|v| !v.is_finite()) || [m[3], m[7], m[11], m[15]] != [0., 0., 0., 1.] {
        return invalid("non-affine matrix");
    }
    let a = Affine64([
        m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13], m[14],
    ]);
    if a.inverse().is_none() {
        return invalid("singular matrix");
    }
    Ok(a)
}
fn transform(a: Affine64) -> Result<[f64; 16]> {
    checked_transform(a)
        .map_err(|_| NormalExportError::Unsupported("nonrepresentable FBX local transform"))
}
fn f32s<const N: usize>(v: [f64; N]) -> Result<[f32; N]> {
    f32_values(v).map_err(|_| NormalExportError::Invalid("float32 geometry overflow"))
}
fn near(a: Affine64, b: Affine64) -> bool {
    a.max_abs_difference(b) <= 1e-6
}
fn name(value: &str, i: usize) -> Result<String> {
    if value.len() > 4096 || value.contains('\0') {
        return invalid("invalid object name");
    }
    Ok(if value.is_empty() {
        format!("Node_{i}")
    } else {
        value.to_owned()
    })
}
fn material_slot(s: &str) -> Result<&'static str> {
    Ok(match s {
        "map" => "DiffuseColor",
        "emissiveMap" => "EmissiveColor",
        "normalMap" => "NormalMap",
        "bumpMap" => "Bump",
        "alphaMap" => "TransparentColor",
        "specularMap" => "SpecularColor",
        "aoMap" => "Maya|TEX_ao_map",
        "displacementMap" => "DisplacementColor",
        "envMap" => "ReflectionColor",
        _ => return unsupported("unrepresented texture slot"),
    })
}
fn png_dimensions(p: &[u8]) -> Result<(u32, u32)> {
    if p.len() < 33 || &p[..8] != b"\x89PNG\r\n\x1a\n" || &p[12..16] != b"IHDR" {
        return invalid("texture is not a PNG image");
    }
    let width = u32::from_be_bytes(p[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(p[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16_777_216 {
        return Err(NormalExportError::ResourceLimit);
    }
    Ok((width, height))
}
fn texture(t: Texture, i: usize) -> Result<ExportTexture> {
    png_dimensions(&t.png)?;
    if t.channel > 3 {
        return unsupported("texture UV channel");
    }
    let placement = crate::texture_uv_affine::placement_from_sampling_matrix(t.uv_matrix)
        .map_err(|_| NormalExportError::Unsupported("nonrepresentable texture sampling matrix"))?;
    let wrap_mode = |v| match v {
        1000 => Ok(0),
        1001 => Ok(1),
        _ => Err(NormalExportError::Unsupported(
            "mirrored/unknown texture wrap",
        )),
    };
    let wrap = [wrap_mode(t.wrap[0])?, wrap_mode(t.wrap[1])?];
    let name = name(&t.name, i)?;
    let video = t.video_index.unwrap_or(i);
    if video >= 4096 {
        return invalid("texture Video identity extent");
    }
    let filename = format!("texture_{video}.png");
    let uv_set = if let Some(name) = t.uv_name.as_ref() {
        if name.is_empty() || name.len() > 4096 || name.contains('\0') {
            return invalid("authored texture UV name");
        }
        name.clone()
    } else if t.channel == 0 {
        "uv".into()
    } else {
        format!("uv{}", t.channel)
    };
    Ok(ExportTexture {
        name: name.clone(),
        filename: filename.clone(),
        relative_filename: filename.clone(),
        content: t.png,
        uv_set,
        wrap,
        video_name: Some(format!("Image_{video}")),
        video_id: Some(video as i64 + 1),
        video_edge_count: 1,
        video_filename: Some(filename.clone()),
        video_relative_filename: Some(filename),
        mapping: Some(MappingOut {
            translation: Some([placement.translation[0], placement.translation[1], 0.]),
            rotation: Some([0., 0., placement.rotation_degrees]),
            scaling: Some([placement.scale[0], placement.scale[1], 1.]),
        }),
        layered: false,
        layered_layers: vec![],
        layered_raw_modes: None,
        layered_raw_alphas: None,
    })
}
type PlannedExport = (
    ExportScene,
    LegacyExportPreset,
    Vec<Vec<bool>>,
    Vec<Vec<ExportMorphShape>>,
    Vec<Vec<PreparedMorphCurveRows>>,
);
fn plan(input: Observation, native_explicit_bind: bool) -> Result<PlannedExport> {
    if input.schema != 2 || input.nodes.is_empty() {
        return invalid("normal export observation schema");
    }
    if input.nodes.len() > 4096
        || input.materials.len() > 4096
        || input.textures.len() > 4096
        || input.clips.len() > 4096
    {
        return Err(NormalExportError::ResourceLimit);
    }
    let preset = match input.preset.as_str() {
        "unity" => LegacyExportPreset::Unity,
        "unreal" => LegacyExportPreset::Unreal,
        _ => return invalid("FBX preset"),
    };
    let mut scene = ExportScene {
        bones: vec![],
        ancestors: vec![],
        meshes: vec![],
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        clips: vec![],
        source_metadata: None,
    };
    let mut worlds = Vec::with_capacity(input.nodes.len());
    let mut locals = Vec::with_capacity(input.nodes.len());
    let mut bone_ids = BTreeMap::new();
    let mut ancestor_ids = BTreeMap::new();
    let mut bone_names = BTreeSet::new();
    for (i, n) in input.nodes.iter().enumerate() {
        let local = affine(n.local)?;
        let world = affine(n.world)?;
        let parent = match n.parent {
            None => Affine64::IDENTITY,
            Some(p) if p < i => worlds[p],
            _ => return invalid("parent not before child"),
        };
        if !near(parent.compose(local), world) {
            return invalid("observed hierarchy/world mismatch");
        }
        worlds.push(world);
        locals.push(local);
        if n.bone {
            if n.mesh.is_some() || n.name.is_empty() || !bone_names.insert(&n.name) {
                return invalid("ambiguous bone inventory");
            }
            bone_ids.insert(i, bone_ids.len());
        } else if n.mesh.is_none() {
            ancestor_ids.insert(i, ancestor_ids.len());
        }
    }
    let parent = |p: Option<usize>| -> Result<Option<ExportParent>> {
        match p {
            None => Ok(None),
            Some(p) if bone_ids.contains_key(&p) => Ok(Some(ExportParent::Bone(bone_ids[&p]))),
            Some(p) if ancestor_ids.contains_key(&p) => {
                Ok(Some(ExportParent::Ancestor(ancestor_ids[&p])))
            }
            _ => unsupported("mesh-parented hierarchy"),
        }
    };
    for (i, n) in input.nodes.iter().enumerate() {
        if n.bone {
            scene.bones.push(ExportBone {
                name: name(&n.name, i)?,
                parent: parent(n.parent)?,
                to_parent: transform(locals[i])?,
                to_world: export::fbxrs_matrix_to_fbx(&worlds[i].0),
            })
        } else if n.mesh.is_none() {
            scene.ancestors.push(ExportAncestor {
                name: name(&n.name, i)?,
                parent: parent(n.parent)?,
                local: transform(locals[i])?,
            })
        }
    }
    let mut byte_budget = 0usize;
    let direct_count = input.textures.len();
    let composite_count = input.layered_textures.len();
    if direct_count
        .checked_add(composite_count)
        .is_none_or(|n| n > 4096)
    {
        return Err(NormalExportError::ResourceLimit);
    }
    // Browser observes actual draw texture image identity; one Video per
    // image, including shared images used by different UV/sampler views.
    if input.textures.iter().any(|t| t.video_index.is_some())
        && input.textures.iter().any(|t| t.video_index.is_none())
    {
        return invalid("incomplete texture Video identity observations");
    }
    for (i, t) in input.textures.into_iter().enumerate() {
        byte_budget = byte_budget
            .checked_add(t.png.len())
            .filter(|v| *v <= 32 << 20)
            .ok_or(NormalExportError::ResourceLimit)?;
        scene.textures.push(texture(t, i)?);
    }
    for (i, layered) in input.layered_textures.into_iter().enumerate() {
        if layered.layers.is_empty()
            || layered.layers.len() > 8
            || layered.layers[0].alpha != 1.
            || !matches!(layered.layers[0].mode, 0 | 4)
        {
            return unsupported("layered opaque texture inventory");
        }
        let mut children = Vec::new();
        let mut modes = Vec::new();
        let mut alphas = Vec::new();
        for l in layered.layers {
            if l.texture >= direct_count
                || !opaque_mode_supported(l.mode)
                || !(0. ..=1.).contains(&l.alpha)
                || (opaque_mode_requires_full_opacity(l.mode) && l.alpha != 1.)
            {
                return unsupported("layered editor source blend or child inventory");
            }
            children.push(LayeredLayerOut {
                texture: l.texture,
                blend_mode: i64::from(l.mode),
                alpha: l.alpha,
            });
            modes.push(l.mode);
            alphas.push(l.alpha);
        }
        scene.textures.push(ExportTexture {
            name: name(&layered.name, i + direct_count)?,
            filename: String::new(),
            relative_filename: String::new(),
            content: vec![],
            uv_set: String::new(),
            wrap: [0, 0],
            video_name: None,
            video_id: None,
            video_edge_count: 0,
            video_filename: None,
            video_relative_filename: None,
            mapping: None,
            layered: true,
            layered_layers: children,
            layered_raw_modes: Some(modes),
            layered_raw_alphas: Some(alphas),
        });
    }
    for (i, m) in input.materials.into_iter().enumerate() {
        let p = legacy_material_properties(&m.observation).map_err(NormalExportError::Invalid)?;
        let mut slots = BTreeSet::new();
        let mut bindings = Vec::new();
        for b in m.bindings {
            let index = if b.layered {
                if b.slot != "map" || b.texture >= composite_count {
                    return unsupported("layered material binding slot");
                }
                direct_count + b.texture
            } else {
                if b.texture >= direct_count {
                    return invalid("file texture reference");
                }
                b.texture
            };
            if !slots.insert(b.slot.clone()) {
                return invalid("duplicate material texture slot");
            }
            bindings.push(ExportMapTexture {
                material_prop: material_slot(&b.slot)?.into(),
                texture: index,
            });
        }
        scene.materials.push(ExportMaterial {
            name: name(&m.name, i)?,
            shading_model: if m.observation.lambert {
                "Lambert"
            } else {
                "Phong"
            }
            .into(),
            maps: legacy_export_maps(&p),
            textures: bindings,
        });
    }
    // A validated native glTF contains explicit inverse-bind matrices and
    // separate default node TRS. FBX supports this distinction through the
    // cluster TransformLink and the BindPose matrices; preserve both without
    // substituting the current default joint worlds. Legacy Three observations
    // still require an already-restored bind snapshot.
    let mut explicit_bind_worlds = BTreeMap::<usize, Affine64>::new();
    let mut corners_budget = 0usize;
    let mut morph_budget = 0usize;
    let mut all_morphs = Vec::new();
    let mut morph_mesh_ids = BTreeMap::new();
    for (nidx, n) in input.nodes.iter().enumerate() {
        let Some(m) = &n.mesh else { continue };
        if m.positions.is_empty()
            || m.triangles.is_empty()
            || m.triangles.len() % 3 != 0
            || m.triangles.iter().any(|i| *i as usize >= m.positions.len())
            || m.materials.is_empty()
            || m.materials.iter().any(|i| *i >= scene.materials.len())
        {
            return invalid("mesh topology/material inventory");
        }
        corners_budget = corners_budget
            .checked_add(m.triangles.len())
            .filter(|n| *n <= 500_000)
            .ok_or(NormalExportError::ResourceLimit)?;
        if m.normals
            .as_ref()
            .is_some_and(|v| v.len() != m.positions.len())
            || m.uvs.len() > 4
            || m.uvs.iter().enumerate().any(|(i, u)| {
                u.values.len() != m.positions.len()
                    || u.name
                        != if i == 0 {
                            "uv".to_string()
                        } else {
                            format!("uv{i}")
                        }
            })
        {
            return invalid("mesh attribute extent/UV identity");
        }
        let mut face_material = vec![u32::MAX; m.triangles.len() / 3];
        if m.groups.is_empty() {
            if m.materials.len() != 1 {
                return invalid("multi-material without groups");
            }
            face_material.fill(0);
        }
        for g in &m.groups {
            let end = g
                .start
                .checked_add(g.count)
                .ok_or(NormalExportError::ResourceLimit)?;
            if g.start % 3 != 0
                || g.count % 3 != 0
                || end > m.triangles.len()
                || g.material >= m.materials.len()
            {
                return invalid("material group extent");
            }
            for s in &mut face_material[g.start / 3..end / 3] {
                if *s != u32::MAX {
                    return invalid("overlapping material groups");
                }
                *s = g.material as u32;
            }
        }
        if face_material.contains(&u32::MAX) {
            return invalid("unassigned triangle");
        }
        let mut clusters = Vec::new();
        if let Some(skin) = &m.skin {
            if skin.joint_nodes.is_empty()
                || skin.joint_nodes.len() > 4096
                || skin.joint_nodes.len() != skin.bone_inverses.len()
                || skin.skin_indices.len() != m.positions.len()
                || skin.skin_weights.len() != m.positions.len()
            {
                return invalid("skin extent");
            }
            let mesh_bind = affine(skin.bind_matrix)?;
            if !near(mesh_bind, worlds[nidx]) {
                return invalid("mesh not in observed bind pose");
            }
            let mut armature = None;
            let mut unique = BTreeSet::new();
            for &j in &skin.joint_nodes {
                if !unique.insert(j) || !bone_ids.contains_key(&j) {
                    return invalid("joint inventory");
                }
                let mut root = j;
                while let Some(p) = input.nodes[root].parent {
                    if !bone_ids.contains_key(&p) {
                        break;
                    }
                    root = p;
                }
                let a = input.nodes[root].parent;
                if armature.is_some_and(|prev| prev != a) {
                    return unsupported("multiple armature roots");
                }
                armature = Some(a);
            }
            let assoc = armature
                .flatten()
                .filter(|a| input.nodes[*a].parent.is_some())
                .map(|a| export::fbxrs_matrix_to_fbx(&worlds[a].0));
            for (&j, &inv) in skin.joint_nodes.iter().zip(&skin.bone_inverses) {
                let inv = affine(inv)?;
                let b = inv
                    .inverse()
                    .ok_or(NormalExportError::Invalid("bone inverse"))?;
                if native_explicit_bind {
                    if let Some(previous) = explicit_bind_worlds.insert(j, b) {
                        if previous.max_abs_difference(b) > 1e-8 {
                            return unsupported("different source bind worlds for shared joint");
                        }
                    }
                    scene.bones[bone_ids[&j]].to_world = export::fbxrs_matrix_to_fbx(&b.0);
                } else if !near(b, worlds[j]) {
                    return invalid("bone not in observed bind pose");
                }
                clusters.push(ExportCluster {
                    source_id: None,
                    transform_associate_model: None,
                    edited_armature_bind: assoc,
                    bone: bone_ids[&j],
                    indices: vec![],
                    weights: vec![],
                    transform: export::fbxrs_matrix_to_fbx(&inv.compose(mesh_bind).0),
                    transform_link: export::fbxrs_matrix_to_fbx(&b.0),
                });
            }
            for (c, &j) in m.triangles.iter().enumerate() {
                let j = j as usize;
                let weights = skin.skin_weights[j];
                let indices = skin.skin_indices[j];
                if weights.iter().any(|v| !v.is_finite() || *v < 0.)
                    || (weights.iter().sum::<f64>() - 1.).abs() > 1e-5
                    || indices.iter().any(|i| *i as usize >= clusters.len())
                {
                    return invalid("skin weight row");
                }
                for (&slot, &weight) in indices.iter().zip(&weights) {
                    if weight > 0. {
                        let weight = weight as f32;
                        if weight == 0. || !weight.is_finite() {
                            return invalid("skin weight float32");
                        }
                        clusters[slot as usize].indices.push(c as u32);
                        clusters[slot as usize].weights.push(weight);
                    }
                }
            }
        }
        let corners = m
            .triangles
            .iter()
            .map(|&i| f32s(m.positions[i as usize]))
            .collect::<Result<Vec<_>>>()?;
        let normals = m
            .normals
            .as_ref()
            .map(|n| {
                m.triangles
                    .iter()
                    .map(|&i| f32s(n[i as usize]))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        let mut uv_names = BTreeSet::new();
        let uv_sets = m
            .uvs
            .iter()
            .map(|u| {
                let name = u.source_name.as_ref().unwrap_or(&u.name);
                if name.is_empty()
                    || name.len() > 4096
                    || name.contains('\0')
                    || !uv_names.insert(name.clone())
                {
                    return invalid("duplicate or invalid authored UV set");
                }
                Ok(ExportUvSet {
                    name: name.clone(),
                    uvs: m
                        .triangles
                        .iter()
                        .map(|&i| f32s(u.values[i as usize]))
                        .collect::<Result<Vec<_>>>()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let color_set = m
            .colors
            .as_ref()
            .map(|colors| {
                if composite_count > 0 {
                    return unsupported("layered vertex colors");
                }
                if colors.values.len() != m.positions.len()
                    || colors.name.len() > 4096
                    || colors.name.contains('\0')
                {
                    return invalid("vertex color extent/name");
                }
                // Validate every authored row before expanding referenced corners.
                let values = colors
                    .values
                    .iter()
                    .map(|&v| {
                        linear_color_to_srgb(v).map_err(|_| {
                            NormalExportError::Unsupported(
                                "vertex colors require opaque bounded linear RGBA",
                            )
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(ExportColorSet {
                    name: colors.name.clone(),
                    colors: m.triangles.iter().map(|&i| values[i as usize]).collect(),
                })
            })
            .transpose()?;
        let tangent_frame = m
            .tangents
            .as_ref()
            .map(|ts| {
                let n = m.normals.as_ref().ok_or(NormalExportError::Unsupported(
                    "tangent frame requires authored normals",
                ))?;
                let uv = uv_sets
                    .first()
                    .ok_or(NormalExportError::Unsupported("missing tangent UV0"))?;
                if ts.len() != m.positions.len() || n.len() != ts.len() {
                    return invalid("tangent frame extent");
                }
                let rows = n
                    .iter()
                    .copied()
                    .zip(ts.iter().copied())
                    .map(|(n, t)| {
                        mesh2motion_rust_fork_desktop_fbx::tangent_frame::gltf_to_authored(n, t)
                            .map_err(NormalExportError::Unsupported)
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(ExportTangentFrame {
                    uv_name: uv.name.clone(),
                    tangents: m.triangles.iter().map(|&i| rows[i as usize].0).collect(),
                    binormals: m.triangles.iter().map(|&i| rows[i as usize].1).collect(),
                })
            })
            .transpose()?;
        if !native_explicit_bind && !m.morphs.is_empty() {
            return unsupported("morph source requires native GLB observation");
        }
        let mut targets = Vec::new();
        let mut names = BTreeSet::new();
        for target in &m.morphs {
            if target.name.is_empty()
                || target.name.len() > 512
                || target.name.contains('\0')
                || !names.insert(&target.name)
                || !(0. ..=1.).contains(&target.default_weight)
            {
                return unsupported("morph name or weight");
            }
            if target.position_deltas.len() != m.positions.len()
                || target
                    .normal_deltas
                    .as_ref()
                    .is_some_and(|n| n.len() != m.positions.len() || m.normals.is_none())
            {
                return invalid("morph row extent");
            }
            if target
                .position_deltas
                .iter()
                .flatten()
                .chain(target.normal_deltas.iter().flatten().flatten())
                .any(|v| !v.is_finite())
            {
                return invalid("nonfinite morph row");
            }
            morph_budget = morph_budget
                .checked_add(m.triangles.len())
                .filter(|n| *n <= 4_000_000)
                .ok_or(NormalExportError::ResourceLimit)?;
            targets.push(ExportMorphShape {
                name: target.name.clone(),
                default_weight: target.default_weight,
                position_deltas: m
                    .triangles
                    .iter()
                    .map(|&i| target.position_deltas[i as usize])
                    .collect(),
                normal_deltas: target
                    .normal_deltas
                    .as_ref()
                    .map(|v| m.triangles.iter().map(|&i| v[i as usize]).collect()),
            });
        }
        if !targets.is_empty() {
            morph_mesh_ids.insert(nidx, all_morphs.len());
        }
        all_morphs.push(targets);
        scene.meshes.push(ExportMesh {
            name: name(&n.name, nidx)?,
            parent: parent(n.parent)?,
            corners,
            corner_normals: normals,
            color_set,
            tangent_frame,
            uv_sets,
            clusters,
            node_transform: transform(locals[nidx])?,
            materials: m.materials.clone(),
            face_material,
        });
    }
    let mut key_budget = 0usize;
    let mut step_modes = Vec::new();
    let mut morph_curves = Vec::new();
    for c in input.clips {
        if c.name.is_empty() || c.tracks.is_empty() || !c.duration.is_finite() || c.duration < 0. {
            return invalid("clip extent");
        }
        let mut tracks = Vec::new();
        let mut modes = Vec::new();
        let mut shape_tracks = Vec::new();
        let mut seen = BTreeSet::new();
        for t in c.tracks {
            if !seen.insert((t.node, t.property.clone())) {
                return invalid("duplicate animation track");
            }
            let step = match t.interpolation.as_str() {
                "linear" => false,
                "step" => true,
                _ => return unsupported("smooth editor track"),
            };
            if t.property == "weights" {
                if !native_explicit_bind {
                    return unsupported("morph animation requires native GLB observation");
                }
                let &mesh = morph_mesh_ids
                    .get(&t.node)
                    .ok_or(NormalExportError::Invalid("animated morph mesh identity"))?;
                let width = all_morphs[mesh].len();
                if t.times.is_empty()
                    || t.values.len()
                        != t.times
                            .len()
                            .checked_mul(width)
                            .ok_or(NormalExportError::ResourceLimit)?
                    || t.values.iter().any(|v| !(0. ..=1.).contains(v))
                    || t.times
                        .iter()
                        .any(|v| !v.is_finite() || *v < 0. || *v > c.duration)
                    || t.times.windows(2).any(|p| p[0] >= p[1])
                {
                    return invalid("animated morph track extent/domain");
                }
                key_budget = key_budget
                    .checked_add(t.values.len())
                    .filter(|n| *n <= 500_000)
                    .ok_or(NormalExportError::ResourceLimit)?;
                let ticks = t
                    .times
                    .iter()
                    .map(|&v| {
                        crate::legacy_animation::legacy_ticks(v).map_err(|_| {
                            NormalExportError::Invalid("animated morph time conversion")
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                if ticks.windows(2).any(|p| p[0] >= p[1]) {
                    return invalid("animated morph time collision");
                }
                for slot in 0..width {
                    shape_tracks.push(PreparedMorphCurveRows {
                        mesh,
                        slot,
                        ticks: ticks.clone(),
                        percents: t
                            .values
                            .chunks_exact(width)
                            .map(|row| (row[slot] * 100.) as f32)
                            .collect(),
                        step,
                    });
                }
                continue;
            }
            modes.push(step);
            let target = if let Some(&j) = bone_ids.get(&t.node) {
                ExportTrackTarget::Bone(j)
            } else if let Some(&j) = ancestor_ids.get(&t.node) {
                ExportTrackTarget::Ancestor(j)
            } else {
                return unsupported("mesh animation target");
            };
            let property = match t.property.as_str() {
                "position" => TrackProperty::Position,
                "quaternion" => TrackProperty::Quaternion,
                "scale" => TrackProperty::Scale,
                _ => return unsupported("animation property"),
            };
            key_budget = key_budget
                .checked_add(t.times.len())
                .filter(|n| *n <= 500_000)
                .ok_or(NormalExportError::ResourceLimit)?;
            tracks.push(ExportTrack {
                target,
                property,
                times: t.times,
                values: t.values,
            });
        }
        step_modes.push(modes);
        morph_curves.push(shape_tracks);
        scene.clips.push(ExportClip {
            name: c.name,
            duration_s: c.duration,
            tracks,
        });
    }
    if scene.bones.is_empty() && scene.meshes.is_empty() {
        return invalid("no exportable objects");
    }
    Ok((scene, preset, step_modes, all_morphs, morph_curves))
}
/// The editor observes canonical metres, while the two FBX presets declare
/// centimetres. Change length units exactly once at the normal editor
/// boundary; the legacy codec accepts file units. The affine translation
/// conversion is S * M * S^-1 (uniform length basis), not a node scale.
/// This keeps local/world/bind relationships and skin deformation invariant.
fn restore_file_units(scene: &mut ExportScene, preset: LegacyExportPreset) -> Result<()> {
    let factor = 100. / preset.metadata().unit_scale_factor;
    let length = |v: &mut f64| -> Result<()> {
        *v *= factor;
        if !v.is_finite() {
            return invalid("FBX length overflow");
        }
        Ok(())
    };
    let matrix = |m: &mut [f64; 16]| -> Result<()> {
        for v in &mut m[12..15] {
            length(v)?;
        }
        Ok(())
    };
    for bone in &mut scene.bones {
        matrix(&mut bone.to_parent)?;
        matrix(&mut bone.to_world)?;
    }
    for ancestor in &mut scene.ancestors {
        matrix(&mut ancestor.local)?;
    }
    for mesh in &mut scene.meshes {
        matrix(&mut mesh.node_transform)?;
        for corner in &mut mesh.corners {
            *corner = f32s(corner.map(|v| f64::from(v) * factor))?;
        }
        for cluster in &mut mesh.clusters {
            matrix(&mut cluster.transform)?;
            matrix(&mut cluster.transform_link)?;
            if let Some(associate) = &mut cluster.edited_armature_bind {
                matrix(associate)?;
            }
        }
    }
    for clip in &mut scene.clips {
        for track in &mut clip.tracks {
            if track.property == TrackProperty::Position {
                for value in &mut track.values {
                    length(value)?;
                }
            }
        }
    }
    Ok(())
}
pub fn encode_normal_export(bytes: &[u8]) -> Result<Vec<u8>> {
    encode_observation(bytes, false)
}
/// The native glTF scene adapter has decoded and validated an exact source
/// inverse-bind palette. glTF permits bind matrices distinct from default
/// node TRS; unlike the legacy Three snapshot, preserve that explicit source
/// distinction. This entry is not used by the normal web observation route.
pub fn encode_native_gltf_export(bytes: &[u8]) -> Result<Vec<u8>> {
    encode_observation(bytes, true)
}
fn encode_observation(bytes: &[u8], native_explicit_bind: bool) -> Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_EXPORT_INPUT {
        return Err(NormalExportError::ResourceLimit);
    }
    let input = serde_json::from_slice(bytes).map_err(|_| NormalExportError::Json)?;
    let (mut scene, preset, step_modes, mut morphs, morph_curves) =
        plan(input, native_explicit_bind)?;
    restore_file_units(&mut scene, preset)?;
    let factor = 100. / preset.metadata().unit_scale_factor;
    for target in morphs.iter_mut().flatten() {
        for v in target.position_deltas.iter_mut().flatten() {
            *v *= factor;
            if !v.is_finite() {
                return invalid("morph position unit conversion overflow");
            }
        }
    }
    let active = morphs.iter().any(|m| !m.is_empty());
    let result = encode_editor_curve_modes_with_animated_morphs(
        scene,
        preset,
        Some(&step_modes),
        active.then_some(morphs.as_slice()),
        morph_curves
            .iter()
            .any(|c| !c.is_empty())
            .then_some(morph_curves.as_slice()),
    )
    .map_err(NormalExportError::Writer)?;
    if result.len() > MAX_EXPORT_OUTPUT {
        return Err(NormalExportError::ResourceLimit);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_lengths_are_restored_once_for_both_presets() {
        let local = |x, y, z| [1., 0., 0., 0., 0., 2., 0., 0., 0., 0., 3., 0., x, y, z, 1.];
        for preset in [LegacyExportPreset::Unity, LegacyExportPreset::Unreal] {
            let mut scene = ExportScene {
                bones: vec![ExportBone {
                    name: "Bone".into(),
                    parent: None,
                    to_parent: local(1., 2., 3.),
                    to_world: local(4., 5., 6.),
                }],
                ancestors: vec![ExportAncestor {
                    name: "Armature".into(),
                    parent: None,
                    local: local(-1., -2., -3.),
                }],
                meshes: vec![ExportMesh {
                    name: "Mesh".into(),
                    parent: None,
                    corners: vec![[1., -2., 0.5]],
                    corner_normals: vec![[0., 1., 0.]],
                    color_set: None,
                    tangent_frame: None,
                    uv_sets: vec![ExportUvSet {
                        name: "uv".into(),
                        uvs: vec![[0.25, 0.75]],
                    }],
                    clusters: vec![ExportCluster {
                        source_id: None,
                        transform_associate_model: None,
                        edited_armature_bind: Some(local(4., 5., 6.)),
                        bone: 0,
                        indices: vec![0],
                        weights: vec![1.],
                        transform: local(-1., -2., -3.),
                        transform_link: local(4., 5., 6.),
                    }],
                    node_transform: local(1., 2., 3.),
                    materials: vec![],
                    face_material: vec![],
                }],
                materials: vec![],
                textures: vec![],
                pose_gaps: vec![],
                source_metadata: None,
                clips: vec![ExportClip {
                    name: "Clip".into(),
                    duration_s: 1.,
                    tracks: vec![
                        ExportTrack {
                            target: ExportTrackTarget::Bone(0),
                            property: TrackProperty::Position,
                            times: vec![0.],
                            values: vec![1., 2., 3.],
                        },
                        ExportTrack {
                            target: ExportTrackTarget::Bone(0),
                            property: TrackProperty::Scale,
                            times: vec![0.],
                            values: vec![1., 2., 3.],
                        },
                        ExportTrack {
                            target: ExportTrackTarget::Bone(0),
                            property: TrackProperty::Quaternion,
                            times: vec![0.],
                            values: vec![0., 0., 0., 1.],
                        },
                    ],
                }],
            };
            restore_file_units(&mut scene, preset).unwrap();
            assert_eq!(scene.bones[0].to_parent, local(100., 200., 300.));
            assert_eq!(scene.bones[0].to_world, local(400., 500., 600.));
            assert_eq!(scene.ancestors[0].local, local(-100., -200., -300.));
            let m = &scene.meshes[0];
            assert_eq!(m.node_transform, local(100., 200., 300.));
            assert_eq!(m.corners, vec![[100., -200., 50.]]);
            assert_eq!(m.corner_normals, vec![[0., 1., 0.]]);
            assert_eq!(m.uv_sets[0].uvs, vec![[0.25, 0.75]]);
            assert_eq!(m.clusters[0].transform, local(-100., -200., -300.));
            assert_eq!(m.clusters[0].transform_link, local(400., 500., 600.));
            assert_eq!(
                m.clusters[0].edited_armature_bind,
                Some(local(400., 500., 600.))
            );
            assert_eq!(m.clusters[0].weights, vec![1.]);
            let tracks = &scene.clips[0].tracks;
            assert_eq!(tracks[0].values, vec![100., 200., 300.]);
            assert_eq!(tracks[1].values, vec![1., 2., 3.]);
            assert_eq!(tracks[2].values, vec![0., 0., 0., 1.]);
            assert_eq!(scene.clips[0].duration_s, 1.);
            scene.meshes[0].corners[0][0] = f32::MAX;
            assert!(restore_file_units(&mut scene, preset).is_err());
        }
    }

    #[test]
    fn generated_lambert_preserves_shading_and_linear_diffuse() {
        let id = [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ];
        let linear = [0.03310476657, 0.1328683216, 0.3185467781];
        let input = serde_json::json!({"schema":2,"preset":"unity","nodes":[
            {"name":"Scene","parent":null,"local":id,"world":id,"bone":false,"mesh":null},
            {"name":"Triangle","parent":0,"local":id,"world":id,"bone":false,"mesh":{"positions":[[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],"triangles":[0,1,2],"normals":[[0.,0.,1.],[0.,0.,1.],[0.,0.,1.]],"uvs":[],"materials":[0],"groups":[],"skin":null}}
        ],"materials":[{"name":"LambertBody","observation":{"color":linear,"emissive":[0.,0.,0.],"emissive_intensity":1.,"metalness":null,"roughness":null,"opacity":1.,"normal_scale_x":1.,"phong":false,"lambert":true,"bump_scale":0.42,"shininess":null,"specular_r":null},"bindings":[]}],"textures":[],"clips":[]});
        let encoded = encode_normal_export(&serde_json::to_vec(&input).unwrap()).unwrap();
        let raw = fbx_rs::load(&encoded, &fbx_rs::LoadOptions::default()).unwrap();
        assert_eq!(raw.materials().len(), 1);
        assert!(raw.materials()[0]
            .shading_model()
            .eq_ignore_ascii_case("Lambert"));
        let m = crate::generic_skin_scene::material(&raw.materials()[0]).unwrap();
        assert!(m.lambert);
        for (x, y) in m.color.into_iter().zip(linear) {
            assert!((x - y).abs() < 2e-6, "{x} vs {y}");
        }
        assert!((m.bump_scale - 0.42).abs() < 1e-6);
    }

    #[test]
    fn actual_three_generated_lambert_export() {
        let Some(dir) = std::env::var_os("M2M_FBX_LAMBERT_EXPORT_ORACLE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let input = std::fs::read(dir.join("lambert-generated.json")).unwrap();
        let observed: serde_json::Value = serde_json::from_slice(&input).unwrap();
        let bytes = encode_normal_export(&input).unwrap();
        let raw = fbx_rs::load(&bytes, &fbx_rs::LoadOptions::default()).unwrap();
        let m = crate::generic_skin_scene::material(&raw.materials()[0]).unwrap();
        assert!(m.lambert);
        for (x, y) in m.color.into_iter().zip(
            observed["materials"][0]["observation"]["color"]
                .as_array()
                .unwrap(),
        ) {
            assert!((x - y.as_f64().unwrap()).abs() < 2e-6);
        }
        assert!((m.bump_scale - 0.42).abs() < 1e-6);
        std::fs::write(dir.join("lambert-generated.fbx"), bytes).unwrap();
    }
    #[test]
    fn real_editor_full_and_skeleton_only() {
        let Some(dir) = std::env::var_os("M2M_FBX_NORMAL_EXPORT_ORACLE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        for (name, expected_meshes) in [("full", 2), ("skeleton", 0)] {
            let original = std::fs::read(dir.join(format!("{name}.json"))).unwrap();
            let bytes = encode_normal_export(&original).unwrap();
            let s = fbx_rs::load(&bytes, &fbx_rs::LoadOptions::default()).unwrap();
            assert_eq!(s.meshes().len(), expected_meshes);
            assert_eq!(s.bones().len(), 2);
            assert_eq!(s.animation_stacks().len(), 1);
            if name == "full" {
                assert_eq!(s.skin_deformers().len(), 1);
                assert_eq!(s.materials().len(), 2);
            }
            std::fs::write(dir.join(format!("{name}.fbx")), bytes).unwrap();
            let mut bad: serde_json::Value = serde_json::from_slice(&original).unwrap();
            bad["nodes"][0]["world"][12] = serde_json::json!(900);
            assert!(encode_normal_export(&serde_json::to_vec(&bad).unwrap()).is_err());
        }
    }
}

#[cfg(test)]
mod step_export_tests {
    use crate::{legacy_preset::LegacyExportPreset, legacy_writer::encode_editor_curve_modes};
    use mesh2motion_rust_fork_desktop_fbx::{
        export::{ExportBone, ExportClip, ExportScene, ExportTrack, ExportTrackTarget},
        TrackProperty,
    };
    #[test]
    fn explicit_uniform_step_export() {
        const ID: [f64; 16] = [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ];
        let scene = ExportScene {
            bones: vec![ExportBone {
                name: "StepBone".into(),
                parent: None,
                to_parent: ID,
                to_world: ID,
            }],
            ancestors: vec![],
            meshes: vec![],
            materials: vec![],
            textures: vec![],
            pose_gaps: vec![],
            source_metadata: None,
            clips: vec![ExportClip {
                name: "StepClip".into(),
                duration_s: 1.,
                tracks: vec![ExportTrack {
                    target: ExportTrackTarget::Bone(0),
                    property: TrackProperty::Position,
                    times: vec![0., 0.5, 1.],
                    values: vec![0., 0., 0., 2., 0., 0., 3., 0., 0.],
                }],
            }],
        };
        let bytes =
            encode_editor_curve_modes(scene, LegacyExportPreset::Unity, Some(&[vec![true]]))
                .unwrap();
        let loaded = fbx_rs::load(&bytes, &fbx_rs::LoadOptions::default()).unwrap();
        let node = loaded
            .nodes()
            .iter()
            .find(|n| n.name() == "StepBone")
            .unwrap()
            .source_id()
            .unwrap();
        let points = [0., 0.25, 0.49, 0.5, 0.75, 0.99, 1.];
        let values = points.map(|time| {
            loaded
                .evaluate_property(Some(0), node, b"Lcl Translation", time)
                .unwrap()
                .components[0]
        });
        assert_eq!(values[0], values[1]);
        assert_eq!(values[0], values[2]);
        assert_eq!(values[3], values[4]);
        assert_eq!(values[3], values[5]);
        assert!((values[3] - values[0]).abs() > 0.1);
        assert!((values[6] - values[3]).abs() > 0.1);
        assert!((values[6] - values[0] - 1.5 * (values[3] - values[0])).abs() < 1e-6);
        if let Some(path) = std::env::var_os("M2M_FBX_STEP_ORACLE") {
            std::fs::write(path, bytes).unwrap();
        }
    }
}
