//! Native Use Your Rigged Model application adapter. The actual imported
//! joint graph drives Rust auto-mapping; the existing HumanChainConfig/Pose/
//! Rig/whole-frame Rust core owns retarget math. Baked document and preview
//! share the very same sampled locals, and export remains an explicit skeleton
//! GLB (full original-material model export is a separate parity gate).
use crate::{
    catalog::{Assets, Clip},
    import_scene::{ImportBone, ImportedModel, SourceScene},
    remix_core::qualified_human_source,
};
use m2m_document::{
    rig_identity_v1, AnimationBone, AnimationProperty, AnimationRestTransform, AnimationRig,
    EvaluatedValue, Interpolation, RigRestBone,
};
use m2m_glb_animation_export::{write_animation_glb, PreparedClip, PreparedTrack, TrustedSkeleton};
use m2m_remix::{Property, RigBinding, SourceClip, Track, TrackMode, ValidatedSource};
use m2m_retarget_map::{
    auto_map_graphs,
    retarget_frame::apply_frame,
    retarget_humanchain::build_mapped_chain_configs,
    retarget_pose::{BoneInput, ParentWorld, Pose},
    retarget_retargeter::SourceWorld,
    retarget_rig::Rig,
    GraphBone, GraphMapping,
};
use m2m_rig_catalog::SkeletonType;
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, SkinnedRig, Vertex};
use std::{collections::HashMap, path::Path};
#[path = "retarget_adaptive.rs"]
mod adaptive_bake;
#[path = "retarget_motion.rs"]
mod motion_limits;
pub use adaptive_bake::{
    AdaptiveChainSelection, AdaptiveDrivenJoint, AdaptiveLegacyLocal, AdaptiveScope,
    ConfirmedAnatomicalFrame,
};

pub use motion_limits::{
    MotionApplied, MotionJointEvidence, MotionLimitSelection, MotionTakeEvidence,
};
/// GTK's existing JPEG loader supports native scaled JPEG decode, unlike the
/// full-raster source codec. Select it explicitly for oversized JPEG display
/// maps only (never for export). This avoids the transient 8K RGBA allocation;
/// source image bytes, source validation, geometry and skin remain unchanged.
pub(crate) fn desktop_preview_texture(
    mime: &str,
    bytes: &[u8],
    sampler: mesh2motion_rust_fork_desktop_wgpu_renderer::MaterialSampler,
    srgb: bool,
) -> Result<
    mesh2motion_rust_fork_desktop_wgpu_renderer::MaterialTexture,
    mesh2motion_rust_fork_desktop_wgpu_renderer::RendererError,
> {
    use gtk::{gdk_pixbuf, prelude::*};
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{
        decode_interactive_texture, MaterialTexture, RendererError,
    };
    let fail = |s: &str| RendererError::InvalidScene(s.into());
    if mime != "image/jpeg" {
        return decode_interactive_texture(mime, bytes, sampler, srgb);
    }
    let [sw, sh] = m2m_glb_scene::encoded_image_dimensions(bytes, m2m_scene::ImageMime::Jpeg)
        .ok_or_else(|| fail("Invalid embedded JPEG header"))?;
    if sw <= 2048 && sh <= 2048 {
        return decode_interactive_texture(mime, bytes, sampler, srgb);
    }
    if sw == 0 || sh == 0 || sw > 8192 || sh > 8192 {
        return Err(fail("Embedded JPEG edge outside desktop display budget"));
    }
    let (mut width, mut height) = (sw, sh);
    while width > 2048 || height > 2048 {
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
    let loader = gdk_pixbuf::PixbufLoader::with_type("jpeg").map_err(|e| fail(&e.to_string()))?;
    let header_seen = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = header_seen.clone();
    loader.connect_size_prepared(move |loader, w, h| {
        seen.set(w == sw as i32 && h == sh as i32);
        loader.set_size(width as i32, height as i32);
    });
    loader
        .write(bytes)
        .map_err(|e| fail(&format!("Scaled JPEG preview decode: {e}")))?;
    loader
        .close()
        .map_err(|e| fail(&format!("Scaled JPEG preview finish: {e}")))?;
    let pixbuf = loader
        .pixbuf()
        .ok_or_else(|| fail("Scaled JPEG preview yielded no pixels"))?;
    if !header_seen.get()
        || pixbuf.width() != width as i32
        || pixbuf.height() != height as i32
        || pixbuf.bits_per_sample() != 8
        || pixbuf.colorspace() != gdk_pixbuf::Colorspace::Rgb
        || pixbuf.has_alpha()
        || pixbuf.n_channels() != 3
    {
        return Err(fail(
            "Scaled JPEG preview returned inconsistent dimensions or layout",
        ));
    }
    let stride = pixbuf.rowstride() as usize;
    let row_len = width as usize * 3;
    let raw = pixbuf.read_pixel_bytes();
    if stride < row_len || raw.len() < stride * (height as usize - 1) + row_len {
        return Err(fail("Scaled JPEG preview row bounds"));
    }
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        for p in raw[y * stride..y * stride + row_len].as_chunks::<3>().0 {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    eprintln!(
        "Native GTK scaled JPEG preview: {sw}x{sh} → {width}x{height}; original source retained"
    );
    Ok(MaterialTexture {
        width,
        height,
        rgba,
        sampler,
    })
}

fn matrix(a: Affine64) -> [f32; 16] {
    let v = a.0;
    [
        v[0], v[1], v[2], 0., v[3], v[4], v[5], 0., v[6], v[7], v[8], 0., v[9], v[10], v[11], 1.,
    ]
    .map(|v| v as f32)
}
fn vec3(v: [f64; 3]) -> Result<[f32; 3], String> {
    let a = v.map(|v| v as f32);
    if a.iter().all(|v| v.is_finite()) {
        Ok(a)
    } else {
        Err("Source value outside Float32 preview".into())
    }
}
fn preview_fbx(assets: &Assets, model: &ImportedModel) -> Result<SkinnedRig, String> {
    preview_fbx_geometry(assets, model, true)
}
pub(crate) fn preview_fbx_geometry(
    assets: &Assets,
    model: &ImportedModel,
    apply_defaults: bool,
) -> Result<SkinnedRig, String> {
    use m2m_fbx_transfer::editor_route::EditorFbxScene;
    let SourceScene::Fbx(EditorFbxScene::Skin(s)) = &model.source else {
        return Err("Target FBX has no admitted skin".into());
    };
    if s.bindings.len() != 1 {
        return Err(
            "Native retarget preview currently requires one FBX binding; no flattening or fallback"
                .into(),
        );
    }
    let binding = &s.bindings[0];
    let geo = &s.geometry;
    let mut rig = SkinnedRig::load(
        &assets.path(&assets.rig(SkeletonType::Human).model_file)?,
        None,
    )
    .map_err(|e| e.to_string())?;
    let mut node = rig
        .nodes
        .first()
        .ok_or("Missing actual renderer node container")?
        .clone();
    rig.nodes.clear();
    for (i, n) in geo.nodes.iter().enumerate() {
        let t = s.node_trs.get(i).ok_or("FBX node TRS missing")?;
        node.name = n.name.clone();
        node.translation = vec3(t.translation)?;
        node.rotation = t.rotation.map(|v| v as f32);
        node.scale = vec3(t.scale)?;
        node.children = geo
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent == Some(i))
            .map(|(i, _)| i)
            .collect();
        rig.nodes.push(node.clone());
    }
    rig.joint_nodes = binding.joints.clone();
    rig.joint_names = rig
        .joint_nodes
        .iter()
        .map(|&i| {
            rig.nodes
                .get(i)
                .map(|n| n.name.clone())
                .ok_or("FBX joint missing")
        })
        .collect::<Result<Vec<_>, _>>()?;
    rig.inverse_bind = binding
        .inverse_bind
        .iter()
        .map(|m| Mat4::from_array(matrix(Affine64(*m))))
        .collect();
    rig.vertices.clear();
    rig.indices.clear();
    let mesh = geo
        .meshes
        .get(binding.mesh)
        .ok_or("FBX bound mesh missing")?;
    let ids = s
        .mesh_primitive_ids
        .get(binding.mesh)
        .ok_or("FBX primitive map missing")?;
    for (i, p) in mesh.primitives.iter().enumerate() {
        let rows = binding
            .primitives
            .iter()
            .find(|r| Some(&r.primitive) == ids.get(i))
            .ok_or("FBX binding rows missing")?;
        let normal = p
            .normals
            .as_ref()
            .ok_or("FBX retarget preview needs source normals")?;
        if p.positions.len() != normal.len()
            || p.positions.len() != rows.skin_indices.len()
            || p.positions.len() != rows.skin_weights.len()
        {
            return Err("FBX expanded source row mismatch".into());
        }
        for (j, &n) in normal.iter().enumerate() {
            let joints = rows.skin_indices[j].map(u16::try_from);
            let [Ok(a), Ok(b), Ok(c), Ok(d)] = joints else {
                return Err("FBX joint index range".into());
            };
            rig.vertices.push(Vertex {
                position: vec3(p.positions[j])?,
                normal: vec3(n)?,
                joints: [a, b, c, d],
                weights: rows.skin_weights[j].map(|v| v as f32),
                tex_coord: [0.; 2],
                pbr_uv: [[0.; 2]; 6],
                tangent: [0.; 4],
                color: [1.; 4],
            });
            rig.indices
                .push(u32::try_from(rig.indices.len()).map_err(|_| "FBX geometry index range")?);
        }
    }
    let surfaces = crate::native_materials::SurfacePlan::from_model(model, Some(binding.node))?;
    surfaces.apply(&mut rig)?;
    if apply_defaults && surfaces.has_active_morph_defaults() {
        let mut geometry = crate::import_scene::MeshData {
            positions: rig
                .vertices
                .iter()
                .map(|v| v.position.map(f64::from))
                .collect(),
            normals: rig
                .vertices
                .iter()
                .map(|v| v.normal.map(f64::from))
                .collect(),
            triangles: vec![],
        };
        surfaces.apply_static_morph_mesh(&mut geometry)?;
        surfaces.apply_static_morph_tangents(&mut rig)?;
        for (i, v) in rig.vertices.iter_mut().enumerate() {
            v.position = vec3(geometry.positions[i])?;
            v.normal = vec3(geometry.normals[i])?;
        }
    }
    rig.animation = None;
    rig.mesh_count = 1;
    Ok(rig)
}
fn graph(ordered: &[AnimationBone]) -> Result<Vec<GraphBone>, String> {
    let ids = ordered
        .iter()
        .map(|b| (b.id.as_str(), u32::from(b.index)))
        .collect::<HashMap<_, _>>();
    ordered
        .iter()
        .map(|b| {
            Ok(GraphBone {
                id: u32::from(b.index),
                name: b.display_name.clone(),
                parent: b
                    .parent_id
                    .as_ref()
                    .map(|p| ids.get(p.as_str()).copied().ok_or("Unknown actual parent"))
                    .transpose()?,
            })
        })
        .collect()
}
fn pose(
    bones: &[AnimationBone],
    rest: &[AnimationRestTransform],
    parent_world: Option<ParentWorld>,
) -> Result<Pose, String> {
    if bones.len() != rest.len() {
        return Err("Rest shape mismatch".into());
    }
    let names = bones
        .iter()
        .map(|b| (b.id.as_str(), b.display_name.as_str()))
        .collect::<HashMap<_, _>>();
    let inputs = bones
        .iter()
        .zip(rest)
        .map(|(b, r)| {
            Ok(BoneInput {
                name: &b.display_name,
                pos: r.position,
                rot: r.quaternion,
                scl: r.scale,
                parent_name: b
                    .parent_id
                    .as_ref()
                    .map(|p| names.get(p.as_str()).copied().ok_or("Unknown pose parent"))
                    .transpose()?,
                parent_is_bone: b.parent_id.is_some(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Pose::new_from_skeleton(&inputs, parent_world))
}
fn normalize(mut q: [f64; 4]) -> Result<[f64; 4], String> {
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !n.is_finite() || n < 1e-10 {
        return Err("Invalid target rotation".into());
    }
    for v in &mut q {
        *v /= n;
    }
    Ok(q)
}
fn parent_world(m: Affine64) -> Result<ParentWorld, String> {
    let s = std::array::from_fn(|i| {
        m.0[3 * i..3 * i + 3]
            .iter()
            .map(|v| v * v)
            .sum::<f64>()
            .sqrt()
    });
    let t = m2m_scene::local_trs_for_world(Affine64::IDENTITY, m, s)
        .map_err(|e| format!("Root parent TRS: {e:?}"))?;
    Ok(ParentWorld {
        pos: t.translation,
        rot: t.rotation,
        scl: t.scale,
    })
}
/// Resolve the exact user-selected bundled rig and cleaned source clip.
pub fn qualified_source(
    assets: &Assets,
    family: SkeletonType,
    clip: &Clip,
) -> Result<(std::path::PathBuf, SourceClip), String> {
    if family == SkeletonType::Human {
        return qualified_human_source(assets, clip);
    }
    let entry = assets
        .catalog
        .by_skeleton_type(family)
        .ok_or("Unknown source rig")?;
    if !assets
        .catalog
        .animations_for(family)
        .iter()
        .any(|a| a == &clip.animation)
    {
        return Err("Clip is not a member of selected source rig".into());
    }
    let path = assets.path(&entry.model_file)?;
    let model = crate::display_export::bounded(&path)?;
    let render = SkinnedRig::load_bytes(&model, None).map_err(|e| e.to_string())?;
    let trust = crate::display_export::trusted(&render, family.key())?;
    let source = crate::display_export::bounded(&clip.file)?;
    let display = crate::display_adjustment::animation_display(
        &source,
        &crate::display_adjustment::sha(&model),
        &crate::display_adjustment::DisplayAdjustment {
            source_id: clip.id.clone(),
            variant_id: None,
            tracking_bone: entry.position_tracking_bone_name.clone(),
            arm_warp: 0.,
            pelvis_scale: 1.,
        },
    )?;
    let ids = trust
        .bones
        .iter()
        .map(|b| (b.display_name.as_str(), b.id.as_str()))
        .collect::<HashMap<_, _>>();
    let mut tracks = Vec::new();
    let mut ordered = display.tracks.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|(name, _)| *name);
    for (name, row) in ordered {
        let id = ids
            .get(name.as_str())
            .ok_or_else(|| format!("Unknown source joint {name}"))?;
        macro_rules! copy_track {
            ($field:ident,$prop:ident,$mode:ident) => {
                if let Some(t) = &row.$field {
                    tracks.push(Track {
                        bone_id: (*id).into(),
                        property: Property::$prop,
                        mode: match t.interpolation {
                            mesh2motion_rust_fork_desktop_wgpu_renderer::Interpolation::Step => {
                                TrackMode::Step
                            }
                            mesh2motion_rust_fork_desktop_wgpu_renderer::Interpolation::Linear => {
                                TrackMode::$mode
                            }
                        },
                        times: t.times.clone(),
                        values: t.values.iter().flatten().copied().collect(),
                    });
                }
            };
        }
        copy_track!(rotations, Quaternion, Slerp);
        copy_track!(translations, Position, Linear);
        copy_track!(scales, Scale, Linear);
    }
    let rig = RigBinding {
        identifier: trust.rig.identifier.clone(),
        fingerprint: trust.rig.fingerprint.clone(),
        bones: trust.bones,
        rest: trust.bind_rest.ok_or("Missing source bind rest")?,
    };
    let src = SourceClip {
        rig: rig.clone(),
        duration: f64::from(display.duration),
        tracks,
    };
    ValidatedSource::new(src.clone(), &rig)
        .map_err(|e| format!("Invalid selected source: {e:?}"))?;
    Ok((path, src))
}
/// Exact stock hierarchy provenance, not semantic/anatomical inference. A
/// generated rig can contain the complete reference plus additional branches;
/// matching its graph never approves a mapping or assigns those branches.
type NamedGraph = std::collections::BTreeMap<String, Option<String>>;

fn named_joint_graph(bones: &[AnimationBone]) -> Option<NamedGraph> {
    let ids = bones
        .iter()
        .map(|b| (b.id.as_str(), b.display_name.as_str()))
        .collect::<HashMap<_, _>>();
    if ids.len() != bones.len() {
        return None;
    }
    let mut rows = NamedGraph::new();
    for b in bones {
        let parent = match b.parent_id.as_deref() {
            Some(id) => Some(ids.get(id)?.to_string()),
            None => None,
        };
        if b.display_name.is_empty() || rows.insert(b.display_name.clone(), parent).is_some() {
            return None;
        }
    }
    Some(rows)
}

fn contains_exact_reference(reference: &NamedGraph, target: &NamedGraph) -> bool {
    !reference.is_empty()
        && reference.values().filter(|p| p.is_none()).count() == 1
        && target.values().filter(|p| p.is_none()).count() == 1
        && reference
            .iter()
            .all(|(name, parent)| target.get(name) == Some(parent))
}

/// Read only the bounded GLB JSON chunk from trusted bundled model assets.
/// No texture/mesh/clip decode, no authored input mutation. Reject ambiguous
/// names, multiple skins, invalid child indices and intervening nonjoint
/// parents rather than guessing a reference identity.
fn reference_joint_graph(path: &Path) -> Result<NamedGraph, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0u8; 20];
    f.read_exact(&mut header).map_err(|e| e.to_string())?;
    let u32_at = |i| u32::from_le_bytes(header[i..i + 4].try_into().expect("fixed GLB header"));
    let len = u32_at(12) as usize;
    if &header[..4] != b"glTF"
        || u32_at(4) != 2
        || u32_at(16) != 0x4e4f534a
        || len == 0
        || len > 1024 * 1024
        || !len.is_multiple_of(4)
        || u64::from(u32_at(8)) != f.metadata().map_err(|e| e.to_string())?.len()
        || u64::from(u32_at(8)) < 20 + len as u64
    {
        return Err("Invalid bounded reference GLB header".into());
    }
    let mut json = vec![0u8; len];
    f.read_exact(&mut json).map_err(|e| e.to_string())?;
    let j: serde_json::Value = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
    let nodes = j["nodes"]
        .as_array()
        .filter(|x| !x.is_empty() && x.len() <= 4096)
        .ok_or("Invalid reference nodes")?;
    let skin = j["skins"]
        .as_array()
        .filter(|x| x.len() == 1)
        .ok_or("Expected one reference skin")?;
    let joint_rows = skin[0]["joints"]
        .as_array()
        .filter(|x| !x.is_empty() && x.len() <= 256)
        .ok_or("Invalid reference joints")?;
    let node_id = |v: &serde_json::Value| {
        v.as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|&i| i < nodes.len())
            .ok_or("Invalid reference node index")
    };
    let mut joints = std::collections::BTreeSet::new();
    for row in joint_rows {
        if !joints.insert(node_id(row)?) {
            return Err("Duplicate reference joint".into());
        }
    }
    let mut parents = vec![None; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        if let Some(children) = node.get("children") {
            for child in children.as_array().ok_or("Invalid reference child list")? {
                let child = node_id(child)?;
                if child == i || parents[child].replace(i).is_some() {
                    return Err("Invalid reference parent graph".into());
                }
            }
        }
    }
    let name = |i: usize| {
        nodes[i]["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .ok_or("Missing reference joint name")
    };
    let mut graph = NamedGraph::new();
    for &i in &joints {
        let parent = match parents[i] {
            Some(p) if joints.contains(&p) => Some(name(p)?.to_owned()),
            Some(p) => {
                // Refuse intervening ancestor between listed joints or cycles.
                let mut cur = Some(p);
                let mut steps = 0;
                while let Some(a) = cur {
                    if joints.contains(&a) || steps >= nodes.len() {
                        return Err("Unqualified reference ancestor".into());
                    }
                    steps += 1;
                    cur = parents[a];
                }
                None
            }
            None => None,
        };
        if graph.insert(name(i)?.to_owned(), parent).is_some() {
            return Err("Duplicate reference joint name".into());
        }
    }
    // A disconnected cycle plus one root is not a rooted graph.
    for &i in &joints {
        let mut cur = Some(i);
        let mut steps = 0;
        while let Some(a) = cur {
            if steps >= nodes.len() {
                return Err("Cyclic reference graph".into());
            }
            steps += 1;
            cur = parents[a];
        }
    }
    if graph.values().filter(|p| p.is_none()).count() != 1 {
        return Err("Expected one reference root".into());
    }
    Ok(graph)
}

#[derive(Clone, Debug, Default)]
pub struct ReferenceFamilyReview {
    pub exact_matches: Vec<(SkeletonType, usize)>,
    pub unavailable: Vec<(SkeletonType, String)>,
}
impl ReferenceFamilyReview {
    fn inspect(assets: &Assets, bones: &[AnimationBone]) -> Self {
        let Some(target) = named_joint_graph(bones) else {
            return Self {
                exact_matches: vec![],
                unavailable: assets
                    .catalog
                    .entries
                    .iter()
                    .map(|r| (r.skeleton_type, "Ambiguous target joint identity".into()))
                    .collect(),
            };
        };
        let mut out = Self::default();
        for r in &assets.catalog.entries {
            match assets
                .path(&r.model_file)
                .and_then(|p| reference_joint_graph(&p))
            {
                Ok(reference) if contains_exact_reference(&reference, &target) => {
                    out.exact_matches.push((r.skeleton_type, reference.len()));
                }
                Ok(_) => {}
                Err(e) => out.unavailable.push((r.skeleton_type, e)),
            }
        }
        out
    }
    pub fn unique(&self) -> Option<(SkeletonType, usize)> {
        if self.unavailable.is_empty() && self.exact_matches.len() == 1 {
            self.exact_matches.first().copied()
        } else {
            None
        }
    }
}

/// A source-authored skeletal take is distinct from a retargeted library clip.
/// The scene's exact GLB node IDs select target joints; no name matching or
/// retarget math is applied. Unsupported channels are reported per take.
pub struct OriginalSkeletalTake {
    pub name: String,
    pub duration: f64,
    pub track_count: u32,
    sampler: Result<ValidatedSource, String>,
    local_track_joint_ids: std::collections::BTreeSet<String>,
}
impl OriginalSkeletalTake {
    pub fn refusal(&self) -> Option<&str> {
        self.sampler.as_ref().err().map(String::as_str)
    }
    pub fn local_track_joint_ids(&self) -> &std::collections::BTreeSet<String> {
        &self.local_track_joint_ids
    }
    pub fn sample(&self, time: f64) -> Result<Vec<EvaluatedValue>, String> {
        sample_validated_source(self.sampler.as_ref().map_err(Clone::clone)?, time)
    }
}
fn original_skeletal_takes(
    model: &ImportedModel,
    target: &SkinnedRig,
    trusted: &TrustedSkeleton,
) -> Vec<OriginalSkeletalTake> {
    let SourceScene::Glb(scene) = &model.source else {
        return vec![];
    };
    let Some(rest) = trusted.bind_rest.as_ref() else {
        return vec![];
    };
    let rig = RigBinding {
        identifier: trusted.rig.identifier.clone(),
        fingerprint: trusted.rig.fingerprint.clone(),
        bones: trusted.bones.clone(),
        rest: rest.clone(),
    };
    let joints: HashMap<_, _> = target
        .joint_nodes
        .iter()
        .enumerate()
        .map(|(index, &node)| (node, index))
        .collect();
    scene
        .scene()
        .clips
        .iter()
        .map(|clip| {
            let sampler = (|| {
                let mut tracks = Vec::with_capacity(clip.channels.len());
                for channel in &clip.channels {
                    let index = joints.get(&channel.node.index()).ok_or_else(|| {
                        format!(
                            "Original take targets nonjoint node {}",
                            channel.node.index()
                        )
                    })?;
                    let bone_id = rig.bones[*index].id.clone();
                    macro_rules! track {
                        ($t:expr, $prop:expr, $linear:expr) => {{
                            let t = $t;
                            let mode =
                                match t.interpolation {
                                    m2m_scene::Interpolation::Step => TrackMode::Step,
                                    m2m_scene::Interpolation::Linear => $linear,
                                    m2m_scene::Interpolation::CubicSpline => return Err(
                                        "Original skeletal cubic spline playback is not qualified"
                                            .into(),
                                    ),
                                };
                            Track {
                                bone_id,
                                property: $prop,
                                mode,
                                times: t.keys.iter().map(|k| k.time as f32).collect(),
                                values: t
                                    .keys
                                    .iter()
                                    .flat_map(|k| k.value.map(|v| v as f32))
                                    .collect(),
                            }
                        }};
                    }
                    let row = match &channel.values {
                        m2m_scene::ChannelValue::Translation(t) => {
                            track!(t, Property::Position, TrackMode::Linear)
                        }
                        m2m_scene::ChannelValue::Rotation(t) => {
                            track!(t, Property::Quaternion, TrackMode::Slerp)
                        }
                        m2m_scene::ChannelValue::Scale(t) => {
                            track!(t, Property::Scale, TrackMode::Linear)
                        }
                        m2m_scene::ChannelValue::MorphWeights(_) => return Err(
                            "Original take contains morph weights; use the qualified morph preview"
                                .into(),
                        ),
                    };
                    tracks.push(row);
                }
                ValidatedSource::new(
                    SourceClip {
                        rig: rig.clone(),
                        duration: clip.duration,
                        tracks,
                    },
                    &rig,
                )
                .map_err(|e| format!("Original skeletal take: {e:?}"))
            })();
            let local_track_joint_ids = sampler
                .as_ref()
                .map(|s| s.clip().tracks.iter().map(|t| t.bone_id.clone()).collect())
                .unwrap_or_default();
            OriginalSkeletalTake {
                local_track_joint_ids,
                name: clip.name.clone(),
                duration: clip.duration,
                track_count: clip.channels.len() as u32,
                sampler,
            }
        })
        .collect()
}

const MAPPING_PROFILE_MAX: usize = 1024 * 1024;
pub(crate) fn read_mapping_profile(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("Mapping profile: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Mapping profile must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAPPING_PROFILE_MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.is_empty() || bytes.len() > MAPPING_PROFILE_MAX {
        return Err("Mapping profile exceeds bounds".into());
    }
    Ok(bytes)
}
pub(crate) fn write_mapping_profile(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if bytes.is_empty() || bytes.len() > MAPPING_PROFILE_MAX {
        return Err("Mapping profile exceeds bounds".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("Choose a new mapping profile filename: {e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Mapping profile save failed: {e}"))
}
pub(crate) fn read_mapping_profile_input(inputs: &crate::file_access::InputFiles) -> Result<Vec<u8>, String> {
    let paths = inputs.paths();
    let [path] = paths.as_slice() else { return Err("Choose one mapping profile".into()); };
    let Some(scope) = inputs.scope() else { return read_mapping_profile(path); };
    let bytes = scope.read(path, MAPPING_PROFILE_MAX as u64)?;
    if bytes.is_empty() || bytes.len() > MAPPING_PROFILE_MAX {
        return Err("Mapping profile exceeds bounds".into());
    }
    Ok(bytes)
}
pub(crate) fn write_mapping_profile_output(target: &crate::file_access::OutputFile, bytes: &[u8]) -> Result<(), String> {
    let Some(scope) = target.scope() else { return write_mapping_profile(target.path(), bytes); };
    if bytes.is_empty() || bytes.len() > MAPPING_PROFILE_MAX {
        return Err("Mapping profile exceeds bounds".into());
    }
    scope.write_atomic(bytes)
}
/// Structural route diagnostics, not a proof of animation value or quality.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MotionCoverageRoute {
    NoMapping,
    IdenticalDirect,
    FamilyDirect,
    Mesh2MotionDirect,
    HumanChains,
}
impl MotionCoverageRoute {
    pub fn key(self) -> &'static str {
        match self {
            Self::NoMapping => "no_mapping",
            Self::IdenticalDirect => "identical_direct",
            Self::FamilyDirect => "family_direct",
            Self::Mesh2MotionDirect => "mesh2motion_direct",
            Self::HumanChains => "human_chains",
        }
    }
}
/// The mode follows bake_adjusted's exact decision order. An identical
/// graph only uses the transient name route when no explicit pairs exist.
fn motion_coverage_route(
    family: SkeletonType,
    kind: m2m_retarget_map::MappingType,
    empty: bool,
    identical: bool,
) -> MotionCoverageRoute {
    if empty {
        return if identical {
            MotionCoverageRoute::IdenticalDirect
        } else {
            MotionCoverageRoute::NoMapping
        };
    }
    if family != SkeletonType::Human {
        MotionCoverageRoute::FamilyDirect
    } else if kind == m2m_retarget_map::MappingType::Mesh2Motion {
        MotionCoverageRoute::Mesh2MotionDirect
    } else {
        MotionCoverageRoute::HumanChains
    }
}
#[derive(Clone, Debug)]
pub struct MotionCoverage {
    pub route: MotionCoverageRoute,
    /// Direct-route (target, source) IDs; only clip channels present in the
    /// chosen source clip are copied, so these are eligibility, not writes.
    pub direct_eligible: Vec<(usize, usize)>,
    pub human: Option<Vec<m2m_retarget_map::adaptive_delta::CoverageRow>>,
}
/// Key-only evidence: maximum shortest angular difference from each
/// rotation channel's first key, aggregated per stable palette index.
/// Missing channels contribute no evidence; never a joint limit or a
/// measurement of runtime interpolation. Cache once during import/open.
#[derive(Clone, Debug)]
pub struct FunctionalMotionEvidence {
    pub spans: Vec<f64>,
    pub authored_spans: Vec<Option<f64>>,
    pub channel_count: usize,
    pub clip_count: usize,
    pub provenance: String,
}
const MAX_FUNCTIONAL_MOTION_KEYS: usize = 2_000_000;
fn key_excursion(mut keys: impl Iterator<Item = [f64; 4]>, budget: &mut usize) -> Option<f64> {
    let norm = |q: [f64; 4]| -> Option<[f64; 4]> {
        let n = q[0].hypot(q[1]).hypot(q[2]).hypot(q[3]);
        (n.is_finite() && n > 0.).then(|| q.map(|v| v / n))
    };
    let first = norm(keys.next()?)?;
    *budget = budget.checked_sub(1)?;
    let mut max = 0.0_f64;
    for q in keys {
        *budget = budget.checked_sub(1)?;
        let q = norm(q)?;
        let dot = first.into_iter().zip(q).map(|(a, b)| a * b).sum::<f64>();
        max = max.max(2. * dot.abs().min(1.).acos());
    }
    Some(max)
}
fn source_functional_motion(
    source: &SourceClip,
    clip_id: &str,
) -> Option<FunctionalMotionEvidence> {
    let ids = source
        .rig
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id.as_str(), i))
        .collect::<HashMap<_, _>>();
    let mut spans = vec![0.0_f64; source.rig.bones.len()];
    let mut authored_spans: Vec<Option<f64>> = vec![None; spans.len()];
    let mut budget = MAX_FUNCTIONAL_MOTION_KEYS;
    let mut channel_count = 0;
    for track in source
        .tracks
        .iter()
        .filter(|t| t.property == Property::Quaternion)
    {
        let index = *ids.get(track.bone_id.as_str())?;
        let (keys, rem) = track.values.as_chunks::<4>();
        if !rem.is_empty() {
            return None;
        }
        let v = key_excursion(keys.iter().map(|q| q.map(f64::from)), &mut budget)?;
        spans[index] = spans[index].max(v);
        authored_spans[index] = Some(authored_spans[index].map_or(v, |n| n.max(v)));
        channel_count += 1;
    }
    (channel_count > 0).then(|| FunctionalMotionEvidence {
        spans,
        authored_spans,
        channel_count,
        clip_count: 1,
        provenance: format!("qualified bundled representative clip: {clip_id}"),
    })
}
fn target_functional_motion(
    model: &ImportedModel,
    target: &SkinnedRig,
) -> Option<FunctionalMotionEvidence> {
    let scene = match &model.source {
        SourceScene::Glb(scene) => scene,
        SourceScene::Fbx(_) => model
            .nonordinary_fbx()
            .map(|a| a.canonical_scene())
            .or_else(|| model.material_source_fbx().map(|a| a.canonical_scene()))?,
    };
    let ids = target
        .joint_nodes
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect::<HashMap<_, _>>();
    let mut spans = vec![0.0_f64; target.joint_nodes.len()];
    let mut authored_spans: Vec<Option<f64>> = vec![None; spans.len()];
    let mut budget = MAX_FUNCTIONAL_MOTION_KEYS;
    let mut channel_count = 0;
    let mut clip_count = 0;
    for clip in &scene.scene().clips {
        let mut used = false;
        for channel in &clip.channels {
            let Some(&index) = ids.get(&channel.node.index()) else {
                continue;
            };
            if let m2m_scene::ChannelValue::Rotation(track) = &channel.values {
                let v = key_excursion(track.keys.iter().map(|k| k.value), &mut budget)?;
                spans[index] = spans[index].max(v);
                authored_spans[index] = Some(authored_spans[index].map_or(v, |n| n.max(v)));
                channel_count += 1;
                used = true;
            }
        }
        clip_count += usize::from(used);
    }
    (channel_count > 0).then(|| FunctionalMotionEvidence {
        spans,
        authored_spans,
        channel_count,
        clip_count,
        provenance: "imported source-authored canonical rotation keys".into(),
    })
}
pub struct NativeRetarget {
    pub model: ImportedModel,
    pub target: SkinnedRig,
    pub prepared: crate::viewport::NativeRig,
    pub source_animation: Option<crate::source_animation::SourceAnimation>,
    pub original_skeletal_takes: Vec<OriginalSkeletalTake>,
    pub source_bones: Vec<AnimationBone>,
    source_fingerprint: String,
    adaptive_source: Vec<m2m_retarget_map::adaptive_chain::Joint>,
    adaptive_target: Vec<m2m_retarget_map::adaptive_chain::Joint>,
    functional_source_motion: Option<FunctionalMotionEvidence>,
    functional_target_motion: Option<FunctionalMotionEvidence>,
    source_direct_support: Result<Vec<f64>, String>,
    target_direct_support: Result<Vec<f64>, String>,
    pub source_family: SkeletonType,
    pub reference_family_review: ReferenceFamilyReview,
    pub trusted: TrustedSkeleton,
    pub mapping: GraphMapping,
    pub target_parent: Option<ParentWorld>,
    pub source_parent: Option<ParentWorld>,
    // Source/target trusted graphs are fixed for the lifetime of this owner.
    // Avoid allocating/comparing an entire bone graph on every UI frame.
    identical_graph: bool,
    motion_policy: Option<motion_limits::MotionPolicy>,
    adaptive_policy: Option<adaptive_bake::AdaptivePolicy>,
}
pub type SemanticSupportEvidence<'a> = Result<&'a [f64], &'a str>;

impl NativeRetarget {
    pub fn open(assets: &Assets, path: &Path, representative: &Clip) -> Result<Self, String> {
        Self::open_selected(assets, &[path.to_path_buf()], representative)
    }
    pub fn open_selected(
        assets: &Assets,
        paths: &[std::path::PathBuf],
        representative: &Clip,
    ) -> Result<Self, String> {
        Self::open_selected_family(assets, paths, representative, SkeletonType::Human)
    }
    pub fn open_selected_family(
        assets: &Assets,
        paths: &[std::path::PathBuf],
        representative: &Clip,
        family: SkeletonType,
    ) -> Result<Self, String> {
        let model = ImportedModel::open_selected_for_retarget(paths)?;
        Self::from_imported_model(assets, model, representative, family)
    }
    pub(crate) fn open_input_files_family(
        assets: &Assets,
        files: &crate::file_access::InputFiles,
        representative: &Clip,
        family: SkeletonType,
    ) -> Result<Self, String> {
        let model = ImportedModel::open_input_files(files, true)?;
        Self::from_imported_model(assets, model, representative, family)
    }
    fn from_imported_model(
        assets: &Assets,
        model: ImportedModel,
        representative: &Clip,
        family: SkeletonType,
    ) -> Result<Self, String> {
        let actual = model.bones()?;
        let source_animation = crate::source_animation::SourceAnimation::build(assets, &model)?;
        let target = match &model.source {
            SourceScene::Glb(_) => {
                if let Some(source) = &source_animation {
                    SkinnedRig::load_bytes(&source.static_glb()?, None)
                        .map_err(|e| e.to_string())?
                } else {
                    SkinnedRig::load_bytes_with_preview_decoder(
                        &crate::display_export::bounded(model.preview_path())?,
                        desktop_preview_texture,
                    )
                    .map_err(|e| e.to_string())?
                }
            }
            SourceScene::Fbx(_) => preview_fbx(assets, &model)?,
        };
        // A nonordinary source may use the target rig's graph metadata, but
        // only its canonical explicit render plan owns geometry and poses.
        let prepared = crate::viewport::NativeRig::for_retarget(target.clone(), &model)?;
        let (source_model, source) = qualified_source(assets, family, representative)?;
        let source_bones = source.rig.bones.clone();
        let source_import = ImportedModel::open(&source_model)?;
        let source_root = source_bones
            .iter()
            .find(|b| b.parent_id.is_none())
            .ok_or("Missing source root")?;
        let source_graph = source_import.bones()?;
        let sr = source_graph
            .iter()
            .find(|b| b.name == source_root.display_name)
            .ok_or("Reference source root mismatch")?;
        let source_parent = source_import
            .node_parent(sr.id as usize)?
            .map(|p| source_import.node_world(p))
            .transpose()?
            .map(parent_world)
            .transpose()?;
        let by_id = actual
            .iter()
            .map(|b| (b.id, b))
            .collect::<HashMap<u32, &ImportBone>>();
        let by_index = target
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| (n as u32, i))
            .collect::<HashMap<_, _>>();
        let mut rows = Vec::new();
        let mut target_parent = None;
        let mut roots = 0;
        for (i, &node) in target.joint_nodes.iter().enumerate() {
            let b = by_id
                .get(&(node as u32))
                .ok_or("Target native joint not present in actual source")?;
            let local = target.nodes.get(node).ok_or("Target node missing")?;
            if local.name != b.name {
                return Err("Target name mismatch".into());
            }
            let parent = b
                .parent
                .map(|p| {
                    by_index
                        .get(&p)
                        .copied()
                        .ok_or("Missing declared joint parent")
                })
                .transpose()?;
            if parent.is_some_and(|p| p >= i) {
                return Err(
                    "Target joint order is not topological; explicit reorder qualification needed"
                        .into(),
                );
            }
            let direct = model.node_parent(node)?;
            if let Some(p) = parent {
                if direct != Some(target.joint_nodes[p]) {
                    return Err("Intervening nonbone target ancestor requires separate retarget qualification".into());
                }
            } else {
                roots += 1;
                target_parent = direct
                    .map(|p| model.node_world(p))
                    .transpose()?
                    .map(parent_world)
                    .transpose()?;
            }
            rows.push(RigRestBone {
                name: b.name.clone(),
                parent,
                rest: AnimationRestTransform {
                    position: local.translation.map(f64::from),
                    quaternion: normalize(local.rotation.map(f64::from))?,
                    scale: local.scale.map(f64::from),
                },
            });
        }
        if roots != 1 {
            return Err(
                "Target multi-root composition needs the qualified multiroot cutover".into(),
            );
        }
        let id = rig_identity_v1("native-target", &rows)
            .map_err(|e| format!("Target identity: {e:?}"))?;
        let rest = rows.into_iter().map(|r| r.rest).collect::<Vec<_>>();
        let trusted = TrustedSkeleton {
            rig: AnimationRig {
                identifier: "native-target".into(),
                fingerprint: id.fingerprint,
            },
            bones: id.bones,
            snapshot_local: rest.clone(),
            bind_rest: Some(rest),
        };
        let mapping = auto_map_graphs(&graph(&source_bones)?, &graph(&trusted.bones)?)
            .map_err(|e| format!("Native auto-map: {e:?}"))?;
        // Cache actual bind/rest geometry once. The adaptive suggestions
        // never infer world axes from a model name or require a human topology.
        let adaptive_graph =
            |bones: &[AnimationBone],
             rest: &[AnimationRestTransform],
             parent|
             -> Result<Vec<m2m_retarget_map::adaptive_chain::Joint>, String> {
                let hierarchy = graph(bones)?;
                let rest_pose = pose(bones, rest, parent)?;
                // Match the adaptive baker's exact hierarchical affine FK.
                // Componentwise TRS world positions diverge beneath anisotropic
                // scale and rotated descendants, even with representable locals.
                let world = adaptive_bake::affine_worlds(&rest_pose)?;
                Ok(hierarchy
                    .iter()
                    .zip(world.iter())
                    .map(|(bone, affine)| m2m_retarget_map::adaptive_chain::Joint {
                        parent: bone.parent.map(|p| p as usize),
                        rest_position: [affine.0[9], affine.0[10], affine.0[11]],
                    })
                    .collect())
            };
        let adaptive_source = adaptive_graph(&source_bones, &source.rig.rest, source_parent)?;
        let adaptive_target = adaptive_graph(
            &trusted.bones,
            trusted.bind_rest.as_ref().ok_or("Target rest missing")?,
            target_parent,
        )?;
        let functional_source_motion = source_functional_motion(&source, &representative.id);
        let functional_target_motion = target_functional_motion(&model, &target);
        // Geometry evidence is optional. Refuse its own diagnostic rather than
        // reject an otherwise valid import, and do not weaken the mapping.
        let source_direct_support = if family == SkeletonType::Human {
            (|| {
                // Source names are the pinned canonical reference, used only
                // for stable node identity validation, never target semantics.
                let hierarchy = graph(&source_bones)?;
                let by_name = source_graph
                    .iter()
                    .map(|b| (b.name.as_str(), b))
                    .collect::<HashMap<_, _>>();
                if by_name.len() != source_bones.len() {
                    return Err("Canonical source joint palette mismatch".into());
                }
                let nodes = source_bones
                    .iter()
                    .map(|b| {
                        by_name
                            .get(b.display_name.as_str())
                            .copied()
                            .ok_or("Canonical source joint missing")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                for (i, n) in nodes.iter().enumerate() {
                    if n.parent != hierarchy[i].parent.map(|p| nodes[p as usize].id) {
                        return Err("Canonical source joint hierarchy mismatch".into());
                    }
                }
                crate::chain_coverage_native::direct_joint_support(
                    &source_import,
                    &nodes.iter().map(|n| n.id as usize).collect::<Vec<_>>(),
                )
            })()
        } else {
            Err("Semantic source role support requires qualified Human reference".into())
        };
        let target_direct_support = if family == SkeletonType::Human {
            crate::chain_coverage_native::direct_joint_support(&model, &target.joint_nodes)
        } else {
            Err("Semantic source role support requires qualified Human reference".into())
        };
        let identical_graph = same_graph(&source_bones, &trusted.bones);
        let original_skeletal_takes = if source_animation.is_none() {
            original_skeletal_takes(&model, &target, &trusted)
        } else {
            vec![]
        };
        let reference_family_review = ReferenceFamilyReview::inspect(assets, &trusted.bones);
        Ok(Self {
            model,
            target,
            prepared,
            source_animation,
            original_skeletal_takes,
            source_bones,
            source_fingerprint: source.rig.fingerprint.clone(),
            adaptive_source,
            adaptive_target,
            functional_source_motion,
            functional_target_motion,
            source_direct_support,
            target_direct_support,
            source_family: family,
            reference_family_review,
            trusted,
            mapping,
            target_parent,
            source_parent,
            identical_graph,
            motion_policy: None,
            adaptive_policy: None,
        })
    }
    /// Native exact graph qualification is intentionally stricter than the
    /// installed web target-name-subset predicate. Keep the existing graph
    /// proof until the broader source subset can be independently qualified.
    pub fn identical_rigs(&self) -> bool {
        self.identical_graph
    }
    pub fn can_continue(&self) -> bool {
        !self.mapping.report.pairs.is_empty() || self.identical_rigs()
    }
    pub fn clear_pairs(&mut self) {
        self.mapping.report.pairs.clear();
        // 137b697 reset_target_mapping_type() chooses Custom.
        self.mapping.kind = m2m_retarget_map::MappingType::Custom;
        self.refresh_unmapped();
    }
    pub fn map(&mut self) -> Result<(), String> {
        self.mapping = auto_map_graphs(&graph(&self.source_bones)?, &graph(&self.trusted.bones)?)
            .map_err(|e| format!("Native auto-map: {e:?}"))?;
        self.motion_policy = None;
        Ok(())
    }
    /// Reusable, explicit source/target-identity-bound map. Does not
    /// contain a mesh, animation or user asset bytes.
    pub fn mapping_profile(&self) -> Result<Vec<u8>, String> {
        use m2m_retarget_map::MappingType;
        let kind = match self.mapping.kind {
            MappingType::Mesh2Motion => "mesh2motion",
            MappingType::Mixamo => "mixamo",
            MappingType::Rigify => "rigify",
            MappingType::Custom => "custom",
        };
        let pairs = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| {
                serde_json::json!({"target":self.trusted.bones[p.target as usize].display_name,
                "source":self.source_bones[p.source as usize].display_name})
            })
            .collect::<Vec<_>>();
        let out=serde_json::to_vec_pretty(&serde_json::json!({
            "format":"mesh2motion-retarget-map-v1","source_family":self.source_family.key(),
            "source_fingerprint":self.source_fingerprint,"target_fingerprint":self.trusted.rig.fingerprint,
            "kind":kind,"pairs":pairs
        })).map_err(|e|format!("Mapping profile: {e}"))?;
        if out.len() > MAPPING_PROFILE_MAX {
            return Err("Mapping profile exceeds 1 MiB limit".into());
        }
        Ok(out)
    }
    /// Validate the complete profile before replacing any existing choice.
    /// Automatic modes must agree with the actual current auto-map proof;
    /// otherwise an untrusted JSON document could select the direct
    /// Mesh2Motion bake route for unrelated rig graphs.
    pub fn apply_mapping_profile(&mut self, bytes: &[u8]) -> Result<(), String> {
        use m2m_retarget_map::{MappingType, Pair, Pass};
        if bytes.is_empty() || bytes.len() > MAPPING_PROFILE_MAX {
            return Err("Mapping profile exceeds bounds".into());
        }
        let v: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("Mapping profile JSON: {e}"))?;
        let obj = v.as_object().ok_or("Mapping profile object required")?;
        if obj.len() != 6
            || v["format"].as_str() != Some("mesh2motion-retarget-map-v1")
            || v["source_family"].as_str() != Some(self.source_family.key())
            || v["source_fingerprint"].as_str() != Some(self.source_fingerprint.as_str())
            || v["target_fingerprint"].as_str() != Some(self.trusted.rig.fingerprint.as_str())
        {
            return Err("Mapping profile does not match the loaded source and target rigs".into());
        }
        let kind = match v["kind"].as_str() {
            Some("mesh2motion") => MappingType::Mesh2Motion,
            Some("mixamo") => MappingType::Mixamo,
            Some("rigify") => MappingType::Rigify,
            Some("custom") => MappingType::Custom,
            _ => return Err("Unknown mapping profile type".into()),
        };
        let rows = v["pairs"]
            .as_array()
            .ok_or("Mapping profile pairs required")?;
        if rows.len() > self.trusted.bones.len() {
            return Err("Too many mapping profile pairs".into());
        }
        let source = self
            .source_bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.display_name.as_str(), i as u32))
            .collect::<HashMap<_, _>>();
        let target = self
            .trusted
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.display_name.as_str(), i as u32))
            .collect::<HashMap<_, _>>();
        if source.len() != self.source_bones.len() || target.len() != self.trusted.bones.len() {
            return Err("Ambiguous mapping profile bone names".into());
        }
        let mut pairs = Vec::with_capacity(rows.len());
        let mut used = std::collections::BTreeSet::new();
        for row in rows {
            if row.as_object().is_none_or(|o| o.len() != 2) {
                return Err("Invalid mapping profile pair".into());
            }
            let t = *target
                .get(
                    row["target"]
                        .as_str()
                        .ok_or("Exact target bone name required")?,
                )
                .ok_or("Unknown mapping profile target bone")?;
            let s = *source
                .get(
                    row["source"]
                        .as_str()
                        .ok_or("Exact source bone name required")?,
                )
                .ok_or("Unknown mapping profile source bone")?;
            if !used.insert(t) {
                return Err("Duplicate mapping profile target".into());
            }
            pairs.push(Pair {
                target: t,
                source: s,
                pass: Pass::Existing,
            });
        }
        pairs.sort_by_key(|r| r.target);
        if kind != MappingType::Custom {
            let auto = auto_map_graphs(&graph(&self.source_bones)?, &graph(&self.trusted.bones)?)
                .map_err(|e| format!("Mapping profile auto-map: {e:?}"))?;
            let mut proof = auto
                .report
                .pairs
                .iter()
                .map(|p| (p.target, p.source))
                .collect::<Vec<_>>();
            proof.sort_unstable();
            if auto.kind != kind
                || proof
                    != pairs
                        .iter()
                        .map(|p| (p.target, p.source))
                        .collect::<Vec<_>>()
            {
                return Err("Automatic profile does not match the current auto-map; use a reviewed custom map".into());
            }
            self.mapping = auto;
            self.motion_policy = None;
        } else {
            self.mapping.kind = kind;
            self.mapping.report.pairs = pairs;
            self.refresh_unmapped();
        }
        Ok(())
    }
    /// Structural diagnostics for the current manual or auto mapping.
    /// No solver policy or user's existing mappings are changed here.
    pub fn mapping_review(
        &self,
    ) -> Result<m2m_retarget_map::adaptive_chain::MappingReview, String> {
        let pairs = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| (p.target as usize, p.source as usize))
            .collect::<Vec<_>>();
        m2m_retarget_map::adaptive_chain::review_mapping(
            &self.adaptive_source,
            &self.adaptive_target,
            &pairs,
        )
        .map_err(|e| format!("Mapping review: {e:?}"))
    }
    /// Read-only, from the same authoritative ordered map as bake_adjusted.
    /// No selected clip is required. Human chain scheduled writes do not
    /// imply a nonzero rotation; direct eligibility does not imply a track.
    pub fn motion_coverage(&self) -> Result<MotionCoverage, String> {
        let pairs = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| (p.target as usize, p.source as usize))
            .collect::<Vec<_>>();
        let route = motion_coverage_route(
            self.source_family,
            self.mapping.kind,
            pairs.is_empty(),
            self.identical_rigs(),
        );
        let target = &self.trusted.bones;
        let source = &self.source_bones;
        if target
            .iter()
            .enumerate()
            .any(|(i, b)| usize::from(b.index) != i)
            || source
                .iter()
                .enumerate()
                .any(|(i, b)| usize::from(b.index) != i)
            || pairs
                .iter()
                .any(|&(t, s)| t >= target.len() || s >= source.len())
        {
            return Err("Motion coverage refused: invalid palette identity".into());
        }
        let mut direct_eligible = Vec::new();
        let mut human = None;
        match route {
            MotionCoverageRoute::NoMapping => {}
            MotionCoverageRoute::IdenticalDirect => {
                let by_name = source
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (b.display_name.as_str(), i))
                    .collect::<HashMap<_, _>>();
                if by_name.len() != source.len() {
                    return Err("Motion coverage refused: ambiguous identical source names".into());
                }
                direct_eligible = target
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        by_name
                            .get(b.display_name.as_str())
                            .copied()
                            .map(|j| (i, j))
                            .ok_or_else(|| {
                                "Motion coverage refused: missing identical source name".to_owned()
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
            }
            MotionCoverageRoute::FamilyDirect | MotionCoverageRoute::Mesh2MotionDirect => {
                direct_eligible = pairs;
            }
            MotionCoverageRoute::HumanChains => {
                let sn = source
                    .iter()
                    .map(|b| b.display_name.as_str())
                    .collect::<Vec<_>>();
                let tn = target
                    .iter()
                    .map(|b| b.display_name.as_str())
                    .collect::<Vec<_>>();
                let parents = self
                    .adaptive_target
                    .iter()
                    .map(|j| j.parent)
                    .collect::<Vec<_>>();
                human = Some(
                    m2m_retarget_map::adaptive_delta::legacy_coverage(&sn, &tn, &parents, &pairs)
                        .map_err(|e| format!("Motion coverage refused: {e:?}"))?,
                );
            }
        }
        Ok(MotionCoverage {
            route,
            direct_eligible,
            human,
        })
    }
    /// Read-only Human-reference functional review. Literal source roles
    /// are resolved against the qualified canonical Human rig, then verified
    /// by unique stable index. Target names are never inspected.
    pub fn functional_chain_review(
        &self,
    ) -> Result<m2m_retarget_map::functional_chains::Review, String> {
        use m2m_retarget_map::functional_chains::{discover, SourceRoles};
        if self.source_family != SkeletonType::Human {
            return Err("Functional branch role review currently requires the qualified Human source; existing non-Human mapping remains unchanged.".into());
        }
        let role = |name: &str| {
            let mut found = self
                .source_bones
                .iter()
                .enumerate()
                .filter(|(_, b)| b.display_name == name);
            let Some((i, b)) = found.next() else {
                return Err(format!("Missing canonical Human source role {name}"));
            };
            if found.next().is_some() || usize::from(b.index) != i {
                return Err(format!("Ambiguous canonical Human source role {name}"));
            }
            Ok(i)
        };
        let roles = SourceRoles {
            upper: [role("clavicle_l")?, role("clavicle_r")?],
            lower: [role("thigh_l")?, role("thigh_r")?],
        };
        let anchors = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| (p.target as usize, p.source as usize))
            .collect::<Vec<_>>();
        let (s, t) = self.functional_motion_evidence();
        discover(
            &self.adaptive_source,
            &self.adaptive_target,
            roles,
            &anchors,
            s.map(|e| e.spans.as_slice()),
            t.map(|e| e.spans.as_slice()),
        )
        .map_err(|e| format!("Functional branch review refused: {e:?}"))
    }
    /// Optional skin support evidence; missing evidence is explicit, never zero.
    pub fn semantic_support_evidence(
        &self,
    ) -> (SemanticSupportEvidence<'_>, SemanticSupportEvidence<'_>) {
        (
            self.source_direct_support
                .as_deref()
                .map_err(String::as_str),
            self.target_direct_support
                .as_deref()
                .map_err(String::as_str),
        )
    }
    /// Read-only, live accepted-anchor-conditioned review; nothing is applied.
    pub fn semantic_anchor_review(
        &self,
    ) -> Result<m2m_retarget_map::semantic_anchors::AnchorReview, String> {
        let review = self.functional_chain_review()?;
        let anchors = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| (p.target as usize, p.source as usize))
            .collect::<Vec<_>>();
        let (source, target) = self.semantic_support_evidence();
        let (sm, tm) = self.functional_motion_evidence();
        m2m_retarget_map::semantic_anchors::suggest(
            &review,
            &self.adaptive_source,
            &self.adaptive_target,
            &anchors,
            m2m_retarget_map::semantic_anchors::SkinMotionEvidence {
                support: source.ok(),
                motion: sm.map(|e| e.authored_spans.as_slice()),
            },
            m2m_retarget_map::semantic_anchors::SkinMotionEvidence {
                support: target.ok(),
                motion: tm.map(|e| e.authored_spans.as_slice()),
            },
        )
        .map_err(|e| format!("Semantic anchor review refused: {e:?}"))
    }
    pub fn functional_motion_evidence(
        &self,
    ) -> (
        Option<&FunctionalMotionEvidence>,
        Option<&FunctionalMotionEvidence>,
    ) {
        (
            self.functional_source_motion.as_ref(),
            self.functional_target_motion.as_ref(),
        )
    }
    pub fn chain_suggestions(
        &self,
    ) -> Result<Vec<m2m_retarget_map::adaptive_chain::Suggestion>, String> {
        let anchors = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| (p.target as usize, p.source as usize))
            .collect::<Vec<_>>();
        use m2m_retarget_map::adaptive_chain::{Suggestion, SuggestionKind};
        use m2m_retarget_map::bilateral_anchor::{recover, Kind};
        let fail = |e| {
            format!("Chain suggestions: {e:?}. Confirm distinct, valid start and end mappings.")
        };
        let mut items = m2m_retarget_map::adaptive_chain::suggest_from_anchors(
            &self.adaptive_source,
            &self.adaptive_target,
            &anchors,
        )
        .map_err(fail)?;
        let recovered =
            recover(&self.adaptive_source, &self.adaptive_target, &anchors).map_err(fail)?;
        for p in recovered.candidates {
            items.push(Suggestion {
                target: p.target,
                source: p.source,
                arc_error: 0.,
                kind: match p.kind {
                    Kind::ConfirmedBilateralHub | Kind::MirroredBilateralHub => {
                        SuggestionKind::BilateralHub
                    }
                    Kind::MirroredCounterpart => SuggestionKind::MirroredCounterpart,
                    Kind::AxialInterior => SuggestionKind::AxialInterior,
                    Kind::AxialBranchStart => SuggestionKind::AxialBranchStart,
                },
            });
        }
        // Both independently bounded passes can propose the same pair.
        // If they disagree, expose neither conflicting suggestion.
        items.sort_by_key(|p| (p.target, p.source));
        items.dedup_by_key(|p| (p.target, p.source));
        let mut tc = std::collections::BTreeMap::new();
        let mut sc = std::collections::BTreeMap::new();
        for p in &items {
            *tc.entry(p.target).or_insert(0usize) += 1;
            *sc.entry(p.source).or_insert(0usize) += 1;
        }
        items.retain(|p| tc[&p.target] == 1 && sc[&p.source] == 1);
        Ok(items)
    }
    /// Accept only explicitly reviewed, still-current suggestions as one
    /// transaction; never replace an existing manual or name-derived mapping.
    pub fn accept_chain_suggestions(
        &mut self,
        confirmed: &[m2m_retarget_map::adaptive_chain::Suggestion],
    ) -> Result<(), String> {
        let current = self.chain_suggestions()?;
        let unique: std::collections::BTreeSet<_> =
            confirmed.iter().map(|p| (p.target, p.source)).collect();
        if confirmed.is_empty()
            || unique.len() != confirmed.len()
            || !confirmed.iter().all(|p| current.contains(p))
        {
            return Err("Chain suggestions changed or were duplicated; review again".into());
        }
        let mut pairs = self.mapping.report.pairs.clone();
        pairs.extend(confirmed.iter().map(|p| m2m_retarget_map::Pair {
            target: p.target as u32,
            source: p.source as u32,
            pass: m2m_retarget_map::Pass::Existing,
        }));
        pairs.sort_by_key(|p| p.target);
        self.mapping.report.pairs = pairs;
        self.mapping.kind = m2m_retarget_map::MappingType::Custom;
        self.refresh_unmapped();
        Ok(())
    }
    pub fn set_pair(&mut self, target: u32, source: u32) -> Result<(), String> {
        use m2m_retarget_map::{Pair, Pass};
        if self.trusted.bones.get(target as usize).is_none()
            || self.source_bones.get(source as usize).is_none()
        {
            return Err("Selected bone is outside the actual map".into());
        }
        self.mapping.report.pairs.retain(|p| p.target != target);
        self.mapping.report.pairs.push(Pair {
            target,
            source,
            pass: Pass::Existing,
        });
        self.mapping.report.pairs.sort_by_key(|p| p.target);
        // Installed StepBoneMapping.set_manual_mapping selects Custom.
        self.mapping.kind = m2m_retarget_map::MappingType::Custom;
        self.refresh_unmapped();
        Ok(())
    }
    pub fn remove_pair(&mut self, target: u32) {
        self.mapping.report.pairs.retain(|p| p.target != target);
        self.refresh_unmapped();
    }
    fn refresh_unmapped(&mut self) {
        // Explicit motion policy is bound to the reviewed mapping state.
        self.motion_policy = None;
        use m2m_retarget_map::{Unmapped, UnmappedReason};
        self.mapping.report.unmapped = self
            .trusted
            .bones
            .iter()
            .filter(|b| {
                !self
                    .mapping
                    .report
                    .pairs
                    .iter()
                    .any(|p| p.target == u32::from(b.index))
            })
            .map(|b| Unmapped {
                target: u32::from(b.index),
                reason: UnmappedReason::NoMatch,
            })
            .collect();
    }
    pub fn bake(&self, assets: &Assets, clip: &Clip) -> Result<RetargetBake, String> {
        self.bake_adjusted(assets, clip, 0., false)
    }
    /// Adjust the actual canonical source BEFORE applying target-specific IK.
    /// Mirroring a baked target would be incorrect for asymmetric target rigs.
    pub fn bake_adjusted(
        &self,
        assets: &Assets,
        clip: &Clip,
        arm: f64,
        mirror: bool,
    ) -> Result<RetargetBake, String> {
        // A stale adaptive selection never falls back to legacy silently.
        self.adaptive_chains()?;
        let limits = self.motion_limits()?;
        if self.adaptive_policy.is_some() {
            let ids = self
                .adaptive_driven_joints()?
                .into_iter()
                .map(|d| d.target_id)
                .collect::<std::collections::BTreeSet<_>>();
            if limits.iter().any(|r| !ids.contains(&r.bone_id)) {
                return Err(
                    "Adaptive motion limits may only affect explicitly driven joints".into(),
                );
            }
        }
        let bake = self.bake_adjusted_unlimited(assets, clip, arm, mirror)?;
        self.adapt_bake(bake)
    }
    fn bake_adjusted_unlimited(
        &self,
        assets: &Assets,
        clip: &Clip,
        arm: f64,
        mirror: bool,
    ) -> Result<RetargetBake, String> {
        if !self.can_continue() {
            return Err("Valid actual bone mapping required".into());
        }
        let (_, mut source) = qualified_source(assets, self.source_family, clip)?;
        if self.source_family != SkeletonType::Human && arm != 0. {
            return Err("Arm extension requires Human source".into());
        }
        adjust_source(&mut source, &clip.id, arm, mirror)?;
        if source.rig.bones != self.source_bones {
            return Err("Source rig identity changed".into());
        }
        if self.adaptive_policy.is_some() {
            // Same adjusted source, validated bake and shared preview/export.
            return self.bake_adaptive(source, clip, mirror);
        }
        if self.mapping.report.pairs.is_empty() {
            // Installed service returns the source clip when the identical
            // rig needs no manual map. Native tracks use stable target ids,
            // so project the same names onto those ids transiently, without
            // changing the authoritative mapping or user-visible counts.
            let by_name = self
                .source_bones
                .iter()
                .enumerate()
                .map(|(i, b)| (b.display_name.as_str(), i))
                .collect::<HashMap<_, _>>();
            let identity = self
                .trusted
                .bones
                .iter()
                .enumerate()
                .map(|(i, b)| -> Result<_, String> {
                    Ok(m2m_retarget_map::Pair {
                        target: i as u32,
                        source: *by_name
                            .get(b.display_name.as_str())
                            .ok_or("Missing exact source name")?
                            as u32,
                        pass: m2m_retarget_map::Pass::Existing,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            return self.bake_direct(source, clip, mirror, &identity);
        }
        if self.source_family != SkeletonType::Human
            || self.mapping.kind == m2m_retarget_map::MappingType::Mesh2Motion
        {
            return self.bake_direct(source, clip, mirror, &self.mapping.report.pairs);
        }
        self.bake_human_legacy_unlimited(source, clip, mirror)
    }

    /// Existing qualified Human-chain bake, without post limits or adaptive
    /// dispatch. Called only after source identity/adjustment and route checks.
    /// Keeping this body shared avoids a second legacy authority.
    fn bake_human_legacy_unlimited(
        &self,
        source: SourceClip,
        clip: &Clip,
        mirror: bool,
    ) -> Result<RetargetBake, String> {
        let source_rig = source.rig.clone();
        let duration = source.duration;
        let sampler = ValidatedSource::new(source, &source_rig)
            .map_err(|e| format!("Source validation: {e:?}"))?;
        let target_rest = self
            .trusted
            .bind_rest
            .as_ref()
            .ok_or("Target rest missing")?;
        let mut src_rig = Rig::new(pose(
            &source_rig.bones,
            &source_rig.rest,
            self.source_parent,
        )?);
        let mut tar_rig = Rig::new(pose(&self.trusted.bones, target_rest, self.target_parent)?);
        let map = self
            .mapping
            .report
            .pairs
            .iter()
            .map(|p| {
                let a = self
                    .trusted
                    .bones
                    .get(p.target as usize)
                    .ok_or("Missing target map row")?;
                let b = source_rig
                    .bones
                    .get(p.source as usize)
                    .ok_or("Missing actual source map row")?;
                Ok((a.display_name.as_str(), b.display_name.as_str()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let (src_cfg, tar_cfg) = build_mapped_chain_configs(&map);
        src_rig.from_config(&src_cfg);
        tar_rig.from_config(&tar_cfg);
        if src_rig.chains.is_empty() || tar_rig.chains.is_empty() {
            return Err("No qualified Human retarget chains".into());
        }
        let mut working = tar_rig.tpose.clone();
        let mut src_pose = src_rig.tpose.clone();
        let times = m2m_document::frame_times(duration, 30.)
            .map_err(|e| format!("Retarget bake schedule: {e:?}"))?;
        let n = self.trusted.bones.len();
        let total = times
            .len()
            .checked_mul(n)
            .and_then(|v| v.checked_mul(7))
            .ok_or("Retarget sample count overflow")?;
        if total > m2m_remix::MAX_SAMPLE_VALUES {
            return Err("Retarget bake sample budget exceeded".into());
        }
        let source_indices = source_rig
            .bones
            .iter()
            .map(|b| (b.id.as_str(), usize::from(b.index)))
            .collect::<HashMap<_, _>>();
        let mut rows = self
            .trusted
            .bones
            .iter()
            .map(|b| {
                [
                    Track {
                        bone_id: b.id.clone(),
                        property: Property::Position,
                        mode: TrackMode::Linear,
                        times: times.clone(),
                        values: Vec::with_capacity(times.len() * 3),
                    },
                    Track {
                        bone_id: b.id.clone(),
                        property: Property::Quaternion,
                        mode: TrackMode::Slerp,
                        times: times.clone(),
                        values: Vec::with_capacity(times.len() * 4),
                    },
                ]
            })
            .collect::<Vec<_>>();
        for &time in &times {
            src_pose.reset_from(&src_rig.tpose);
            for value in sampler
                .at(f64::from(time).min(duration))
                .map_err(|e| format!("Source sample: {e:?}"))?
            {
                let i = *source_indices
                    .get(value.bone_id.as_str())
                    .ok_or("Unknown actual source bone")?;
                let local = &mut src_pose.joints[i].local;
                let v = value.values.into_iter().map(f64::from).collect::<Vec<_>>();
                match value.property {
                    Property::Position => local.pos = v.try_into().map_err(|_| "Position width")?,
                    Property::Quaternion => {
                        local.rot = v.try_into().map_err(|_| "Rotation width")?
                    }
                    Property::Scale => local.scl = v.try_into().map_err(|_| "Scale width")?,
                    Property::Unsupported => {
                        return Err("Unsupported retarget source property".into());
                    }
                }
            }
            src_pose.update_world();
            let world = src_pose
                .joints
                .iter()
                .map(|j| SourceWorld {
                    pos: j.world.pos,
                    rot: j.world.rot,
                })
                .collect::<Vec<_>>();
            apply_frame(&src_rig, &tar_rig, &world, &mut working)
                .map_err(|e| format!("Native retarget frame: {e:?}"))?;
            for (i, j) in working.joints.iter().enumerate() {
                rows[i][0].values.extend(j.local.pos.map(|v| v as f32));
                rows[i][1]
                    .values
                    .extend(normalize(j.local.rot)?.map(|v| v as f32));
            }
        }
        let tracks = rows.into_iter().flatten().collect::<Vec<_>>();
        let rig = RigBinding {
            identifier: self.trusted.rig.identifier.clone(),
            fingerprint: self.trusted.rig.fingerprint.clone(),
            bones: self.trusted.bones.clone(),
            rest: target_rest.clone(),
        };
        let baked = SourceClip {
            rig: rig.clone(),
            duration,
            tracks: tracks.clone(),
        };
        let sampler = ValidatedSource::new(baked, &rig)
            .map_err(|e| format!("Native bake validation: {e:?}"))?;
        let prepared = PreparedClip {
            rig: self.trusted.rig.clone(),
            name: format!(
                "{}{}_Retarget",
                clip.id,
                if mirror { "_mirror" } else { "" }
            ),
            duration_seconds: duration,
            tracks: tracks
                .into_iter()
                .map(|t| PreparedTrack {
                    bone_id: t.bone_id,
                    property: if t.property == Property::Position {
                        AnimationProperty::Position
                    } else {
                        AnimationProperty::Quaternion
                    },
                    mode: if t.mode == TrackMode::Linear {
                        Interpolation::Linear
                    } else {
                        Interpolation::Slerp
                    },
                    times: t.times,
                    values: t.values,
                })
                .collect(),
        };
        Ok(RetargetBake {
            clip: prepared,
            sampler,
            motion_reports: Vec::new(),
            adaptive_driven: Vec::new(),
            adaptive_legacy_locals: Vec::new(),
        })
    }
    fn bake_direct(
        &self,
        source: SourceClip,
        clip: &Clip,
        mirror: bool,
        pairs: &[m2m_retarget_map::Pair],
    ) -> Result<RetargetBake, String> {
        let target_rest = self
            .trusted
            .bind_rest
            .clone()
            .ok_or("Missing target bind rest")?;
        let source_ids = source
            .rig
            .bones
            .iter()
            .map(|b| (b.id.as_str(), u32::from(b.index)))
            .collect::<HashMap<_, _>>();
        let mut tracks = Vec::new();
        for row in &source.tracks {
            let from = source_ids
                .get(row.bone_id.as_str())
                .ok_or("Unknown source bone")?;
            for pair in pairs.iter().filter(|p| &p.source == from) {
                let target = self
                    .trusted
                    .bones
                    .get(pair.target as usize)
                    .ok_or("Unknown target bone")?;
                let mut row = row.clone();
                row.bone_id = target.id.clone();
                tracks.push(row);
            }
        }
        let rig = RigBinding {
            identifier: self.trusted.rig.identifier.clone(),
            fingerprint: self.trusted.rig.fingerprint.clone(),
            bones: self.trusted.bones.clone(),
            rest: target_rest,
        };
        let duration = source.duration;
        let sampler = ValidatedSource::new(
            SourceClip {
                rig: rig.clone(),
                duration,
                tracks: tracks.clone(),
            },
            &rig,
        )
        .map_err(|e| format!("Direct source mapping: {e:?}"))?;
        let prepared = PreparedClip {
            rig: self.trusted.rig.clone(),
            name: format!(
                "{}{}_Retarget",
                clip.id,
                if mirror { "_mirror" } else { "" }
            ),
            duration_seconds: duration,
            tracks: tracks
                .into_iter()
                .map(|row| {
                    let property = match row.property {
                        Property::Position => AnimationProperty::Position,
                        Property::Quaternion => AnimationProperty::Quaternion,
                        Property::Scale => AnimationProperty::Scale,
                        Property::Unsupported => return Err("Invalid direct property"),
                    };
                    let mode = match row.mode {
                        TrackMode::Linear => Interpolation::Linear,
                        TrackMode::Step => Interpolation::Step,
                        TrackMode::Slerp => Interpolation::Slerp,
                        _ => return Err("Invalid direct mode"),
                    };
                    Ok(PreparedTrack {
                        bone_id: row.bone_id,
                        property,
                        mode,
                        times: row.times,
                        values: row.values,
                    })
                })
                .collect::<Result<Vec<_>, &str>>()?,
        };
        Ok(RetargetBake {
            clip: prepared,
            sampler,
            motion_reports: Vec::new(),
            adaptive_driven: Vec::new(),
            adaptive_legacy_locals: Vec::new(),
        })
    }
    /// The full nonordinary FBX export must not route through GLB, which
    /// lacks its exact raw influence mode. Use only the authenticated source
    /// material writer and preserve its typed animation/resource refusals.
    pub fn export_native_fbx(&self, bakes: &[RetargetBake]) -> Result<Vec<u8>, String> {
        use m2m_fbx_transfer::flat_export::CanonicalFbxPreset;
        use m2m_scene::{
            AnimationClip as CanonicalClip, Channel, ChannelValue, ClipProvenance, NodeId,
        };
        let (source_bytes, canonical, named_material) =
            if let Some(auth) = self.model.nonordinary_fbx() {
                (auth.source_bytes(), auth.canonical_scene(), false)
            } else if let Some(auth) = self.model.material_source_fbx() {
                (auth.source_bytes(), auth.canonical_scene(), true)
            } else {
                return Err("Missing authenticated source-skin FBX".into());
            };
        if bakes.is_empty() || bakes.len() > 16 {
            return Err("Invalid native FBX clip count".into());
        }
        fn keys<const N: usize>(t: &PreparedTrack) -> Result<m2m_scene::Track<N>, String> {
            let interpolation = match t.mode {
                Interpolation::Step => m2m_scene::Interpolation::Step,
                Interpolation::Linear | Interpolation::Slerp => m2m_scene::Interpolation::Linear,
            };
            if t.times.len().checked_mul(N) != Some(t.values.len()) {
                return Err("Invalid native FBX track shape".into());
            }
            let keys = t
                .times
                .iter()
                .zip(t.values.as_chunks::<N>().0.iter())
                .map(|(&time, v)| {
                    Ok(m2m_scene::Key {
                        time: f64::from(time),
                        value: std::array::from_fn(|i| f64::from(v[i])),
                        in_tangent: None,
                        out_tangent: None,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(m2m_scene::Track {
                interpolation,
                keys,
            })
        }
        let clips = bakes
            .iter()
            .map(|b| {
                if b.clip.rig != self.trusted.rig {
                    return Err("Native FBX clip rig binding mismatch".into());
                }
                let channels = b
                    .clip
                    .tracks
                    .iter()
                    .map(|t| {
                        let j = self
                            .trusted
                            .bones
                            .iter()
                            .find(|bone| bone.id == t.bone_id)
                            .ok_or("Unknown native FBX target bone")?;
                        let index = *self
                            .target
                            .joint_nodes
                            .get(usize::from(j.index))
                            .ok_or("Native FBX target node missing")?;
                        let node = NodeId::new(
                            u32::try_from(index).map_err(|_| "Native FBX target range")?,
                        );
                        if canonical
                            .scene()
                            .nodes
                            .get(index)
                            .is_none_or(|v| v.name != j.display_name)
                        {
                            return Err("Native FBX target identity mismatch".into());
                        }
                        let values = match t.property {
                            AnimationProperty::Position => ChannelValue::Translation(keys::<3>(t)?),
                            AnimationProperty::Quaternion => ChannelValue::Rotation(keys::<4>(t)?),
                            AnimationProperty::Scale => ChannelValue::Scale(keys::<3>(t)?),
                        };
                        Ok(Channel { node, values })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(CanonicalClip {
                    name: b.clip.name.clone(),
                    duration: b.clip.duration_seconds,
                    provenance: ClipProvenance::Baked {
                        source_take: b.clip.name.clone(),
                        sample_rate: None,
                    },
                    channels,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let preset = CanonicalFbxPreset::MetresYUp24DefaultMaterial;
        if named_material {
            let auth = self
                .model
                .material_source_fbx()
                .ok_or("Missing source material authentication")?;
            if auth.is_layered() {
                m2m_fbx_transfer::skin_export::encode_ordinary_layered_skin_source_with_dependencies(source_bytes,auth.dependencies(),Some(&clips),preset)
                    .map_err(|e|format!("Native layered FBX export: {e:?}"))
            } else {
                m2m_fbx_transfer::skin_export::encode_ordinary_direct_skin_source_with_dependencies(
                    source_bytes,
                    auth.dependencies(),
                    Some(&clips),
                    preset,
                )
                .map_err(|e| format!("Native direct source-material FBX export: {e:?}"))
            }
        } else {
            let auth = self
                .model
                .nonordinary_fbx()
                .ok_or("Missing source skin authentication")?;
            m2m_fbx_transfer::skin_export::encode_nonordinary_skin_source_material_with_dependencies(
                source_bytes,
                auth.dependencies(),
                Some(&clips),
                preset,
            )
            .map_err(|e| format!("Native nonordinary FBX export: {e:?}"))
        }
    }
    pub fn export_full(&self, bake: &RetargetBake) -> Result<Vec<u8>, String> {
        self.export_many(std::slice::from_ref(bake), true)
    }
    pub fn export_many(&self, bakes: &[RetargetBake], full: bool) -> Result<Vec<u8>, String> {
        if bakes.is_empty() || bakes.len() > 16 {
            return Err("Invalid retarget export clip count".into());
        }
        if !full {
            return write_animation_glb(
                &self.trusted,
                &bakes.iter().map(|b| b.clip.clone()).collect::<Vec<_>>(),
            )
            .map_err(|e| e.to_string());
        }
        if self.model.nonordinary_fbx().is_some() {
            return Err("Full nonordinary FBX skin cannot be represented by the ordinary GLB export path; use a qualified mode-aware FBX writer".into());
        }
        let model = match &self.model.source {
            SourceScene::Glb(_) => crate::display_export::bounded(self.model.preview_path())?,
            SourceScene::Fbx(m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(s)) => {
                let [binding] = s.bindings.as_slice() else {
                    return Err(
                        "Full FBX retarget export currently requires one exact binding".into(),
                    );
                };
                let surfaces = crate::native_materials::SurfacePlan::from_model(
                    &self.model,
                    Some(binding.node),
                )?;
                let geometry = s
                    .geometry
                    .nodes
                    .get(binding.node)
                    .and_then(|n| n.geometry_to_node)
                    .ok_or("Missing source geometry attachment")?;
                // The preview uses constant morphed positions, but export retains
                // the original source basis so external engines apply defaults once.
                let base = if surfaces.has_active_morph_defaults() {
                    let mut base = self.target.clone();
                    let source = s
                        .geometry
                        .meshes
                        .get(binding.mesh)
                        .ok_or("Morph source mesh")?;
                    let mut at = 0;
                    for p in &source.primitives {
                        let normals = p.normals.as_ref().ok_or("Morph source normals")?;
                        for (&position, &normal) in p.positions.iter().zip(normals) {
                            let v = base
                                .vertices
                                .get_mut(at)
                                .ok_or("Morph source vertex extent")?;
                            v.position = vec3(position)?;
                            v.normal = vec3(normal)?;
                            at += 1;
                        }
                    }
                    if at != base.vertices.len() {
                        return Err("Morph export basis extent".into());
                    }
                    std::borrow::Cow::Owned(base)
                } else {
                    std::borrow::Cow::Borrowed(&self.target)
                };
                surfaces.append_to_rigged_glb(
                    &crate::rigging::geometry_skin_glb_with_attachment(
                        &base,
                        Some((binding.node, Affine64(geometry))),
                    )?,
                )?
            }
            _ => return Err("No source skin for full retarget export".into()),
        };
        let clips = bakes
            .iter()
            .map(|bake| Ok((bake.clip.name.as_str(), self.export(bake)?)))
            .collect::<Result<Vec<_>, String>>()?;
        crate::full_glb_export::append_animations(&model, &clips)
    }
    pub fn export(&self, bake: &RetargetBake) -> Result<Vec<u8>, String> {
        write_animation_glb(&self.trusted, std::slice::from_ref(&bake.clip))
            .map_err(|e| e.to_string())
    }
}
fn adjust_source(
    source: &mut SourceClip,
    name: &str,
    arm: f64,
    mirror: bool,
) -> Result<(), String> {
    use m2m_document::animation_utility::{
        apply_animation_mirroring, apply_arm_extension_warp, plan_tracks, AnimationClip,
        KeyframeTrack, ObservedTrackName, TrackOperation,
    };
    if !arm.is_finite() || !(-120. ..=20.).contains(&arm) {
        return Err("Invalid arm extension".into());
    }
    if arm == 0. && !mirror {
        return Ok(());
    }
    let names = source
        .rig
        .bones
        .iter()
        .map(|b| (b.id.as_str(), b.display_name.as_str()))
        .collect::<HashMap<_, _>>();
    let mut clip = AnimationClip {
        name: name.into(),
        duration: source.duration,
        tracks: source
            .tracks
            .iter()
            .map(|t| {
                let bone = names
                    .get(t.bone_id.as_str())
                    .ok_or("Missing source track binding")?;
                let prop = match t.property {
                    Property::Position => "position",
                    Property::Quaternion => "quaternion",
                    Property::Scale => "scale",
                    Property::Unsupported => return Err("Unsupported source track property"),
                };
                Ok(KeyframeTrack {
                    name: format!("{bone}.{prop}"),
                    times: t.times.clone(),
                    values: t.values.clone(),
                })
            })
            .collect::<Result<Vec<_>, &str>>()?,
    };
    apply_arm_extension_warp(std::slice::from_mut(&mut clip), arm);
    if mirror {
        let observed = clip
            .tracks
            .iter()
            .map(|t| ObservedTrackName {
                original: t.name.encode_utf16().collect(),
                lower: t.name.to_lowercase().encode_utf16().collect(),
            })
            .collect::<Vec<_>>();
        let pairs = plan_tracks(&observed, &TrackOperation::Mirror).swaps;
        apply_animation_mirroring(std::slice::from_mut(&mut clip));
        for (l, r) in pairs {
            let mode = source.tracks[l].mode;
            source.tracks[l].mode = source.tracks[r].mode;
            source.tracks[r].mode = mode;
        }
    }
    for (dst, src) in source.tracks.iter_mut().zip(clip.tracks) {
        dst.times = src.times;
        dst.values = src.values;
    }
    Ok(())
}
/// Native baked animation is a validated full sampled clip, not an editable
/// 4096-key MCP draft. Both playback and export retain every baked key.
pub struct RetargetBake {
    pub clip: PreparedClip,
    sampler: ValidatedSource,
    motion_reports: Vec<MotionApplied>,
    adaptive_driven: Vec<AdaptiveDrivenJoint>,
    adaptive_legacy_locals: Vec<AdaptiveLegacyLocal>,
}
impl RetargetBake {
    /// Source-only transaction: reconstruct and validate a private sampler
    /// from exact existing serialized key arrays. No owner/export mutation.
    pub(crate) fn private_rotation_candidate(
        &self,
        replacements: &[(usize, usize, [f32; 4])],
    ) -> Result<Self, String> {
        let mut prepared = self.clip.clone();
        let mut source = self.sampler.clip().clone();
        let equal_bits = |a: &[f32], b: &[f32]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
        };
        if source.duration.to_bits() != prepared.duration_seconds.to_bits()
            || source.rig.identifier != prepared.rig.identifier
            || source.rig.fingerprint != prepared.rig.fingerprint
            || source.tracks.len() != prepared.tracks.len()
        {
            return Err("Private clip/sampler identity mismatch".into());
        }
        for (s, p) in source.tracks.iter().zip(&prepared.tracks) {
            let property = match s.property {
                Property::Position => AnimationProperty::Position,
                Property::Quaternion => AnimationProperty::Quaternion,
                Property::Scale => AnimationProperty::Scale,
                _ => return Err("Unsupported private track property".into()),
            };
            let mode = match s.mode {
                TrackMode::Linear => Interpolation::Linear,
                TrackMode::Slerp => Interpolation::Slerp,
                TrackMode::Step => Interpolation::Step,
                _ => return Err("Unsupported private track mode".into()),
            };
            if s.bone_id != p.bone_id
                || property != p.property
                || mode != p.mode
                || !equal_bits(&s.times, &p.times)
                || !equal_bits(&s.values, &p.values)
            {
                return Err("Private clip/sampler array mismatch".into());
            }
        }
        let mut used = std::collections::BTreeSet::new();
        for &(track, key, q) in replacements {
            if !used.insert((track, key)) {
                return Err("Duplicate private key edit".into());
            }
            let p = prepared
                .tracks
                .get_mut(track)
                .ok_or("Unknown private track")?;
            if p.property != AnimationProperty::Quaternion
                || p.mode != Interpolation::Slerp
                || key >= p.times.len()
            {
                return Err("Private edit must be an existing SLERP quaternion key".into());
            }
            let start = key.checked_mul(4).ok_or("Private key overflow")?;
            p.values
                .get_mut(start..start + 4)
                .ok_or("Malformed private key")?
                .copy_from_slice(&q);
            source.tracks[track].values[start..start + 4].copy_from_slice(&q);
        }
        let mut reports = self.motion_reports.clone();
        for report in &mut reports {
            let b = source
                .rig
                .bones
                .iter()
                .find(|b| b.id == report.bone_id)
                .ok_or("Unknown motion report bone")?;
            let rest = source
                .rig
                .rest
                .get(usize::from(b.index))
                .ok_or("Unknown motion bind rest")?;
            let track = source
                .tracks
                .iter()
                .find(|t| t.bone_id == b.id && t.property == Property::Quaternion)
                .ok_or("Missing motion report quaternion")?;
            if track.times.len().checked_mul(4) != Some(track.values.len()) {
                return Err("Malformed motion report quaternion track".into());
            }
            let keys = track
                .times
                .iter()
                .zip(track.values.as_chunks::<4>().0)
                .map(
                    |(&time, q)| m2m_retarget_map::motion_envelope::RotationKey {
                        time_seconds: f64::from(time),
                        local_xyzw: std::array::from_fn(|i| f64::from(q[i])),
                    },
                )
                .collect::<Vec<_>>();
            report.after = m2m_retarget_map::motion_envelope::observe(rest.quaternion, &keys)
                .map_err(|e| format!("Private motion evidence: {e:?}"))?;
        }
        let rig = source.rig.clone();
        let sampler = ValidatedSource::new(source, &rig)
            .map_err(|e| format!("Private sampler validation: {e:?}"))?;
        Ok(Self {
            clip: prepared,
            sampler,
            motion_reports: reports,
            adaptive_driven: self.adaptive_driven.clone(),
            adaptive_legacy_locals: self.adaptive_legacy_locals.clone(),
        })
    }

    /// Non-selected exact raw legacy local tracks retained by explicit
    /// override mode. A selected ancestor can change their world motion.
    pub fn adaptive_legacy_locals(&self) -> &[AdaptiveLegacyLocal] {
        &self.adaptive_legacy_locals
    }

    /// Actual selected per-joint rotation channels written by the adaptive
    /// bake; other exported tracks are target rest holds.
    pub fn adaptive_driven_joints(&self) -> &[AdaptiveDrivenJoint] {
        &self.adaptive_driven
    }

    pub fn motion_reports(&self) -> &[MotionApplied] {
        &self.motion_reports
    }
    pub fn sample(&self, time: f64) -> Result<Vec<EvaluatedValue>, String> {
        sample_validated_source(&self.sampler, time)
    }
}
fn sample_validated_source(
    sampler: &ValidatedSource,
    time: f64,
) -> Result<Vec<EvaluatedValue>, String> {
    let rig = &sampler.clip().rig;
    let indices = rig
        .bones
        .iter()
        .map(|b| (b.id.as_str(), b.index))
        .collect::<HashMap<_, _>>();
    sampler
        .at(time)
        .map_err(|e| format!("Native pose: {e:?}"))?
        .into_iter()
        .map(|r| {
            Ok(EvaluatedValue {
                index: *indices
                    .get(r.bone_id.as_str())
                    .ok_or("Missing native target bone")?,
                bone_id: r.bone_id,
                property: match r.property {
                    Property::Position => AnimationProperty::Position,
                    Property::Quaternion => AnimationProperty::Quaternion,
                    Property::Scale => AnimationProperty::Scale,
                    Property::Unsupported => return Err("Unsupported native property".into()),
                },
                values: r.values.into_iter().map(f64::from).collect(),
            })
        })
        .collect()
}

fn same_graph(a: &[AnimationBone], b: &[AnimationBone]) -> bool {
    fn rows(bones: &[AnimationBone]) -> std::collections::BTreeMap<&str, Option<&str>> {
        let names = bones
            .iter()
            .map(|b| (b.id.as_str(), b.display_name.as_str()))
            .collect::<HashMap<_, _>>();
        bones
            .iter()
            .map(|b| {
                (
                    b.display_name.as_str(),
                    b.parent_id.as_deref().and_then(|id| names.get(id).copied()),
                )
            })
            .collect()
    }
    !b.is_empty() && a.len() == b.len() && rows(a) == rows(b)
}

#[cfg(test)]
mod mapping_ui_tests {
    use super::*;
    use m2m_retarget_map::MappingType;
    use m2m_rig_catalog::PreviewTheme;

    #[test]
    fn exact_native_full_nonordinary_fbx_export_route() {
        use m2m_fbx_transfer::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
        use m2m_scene::ChannelValue;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let clips = assets
            .clips(SkeletonType::Human, PreviewTheme::Dark)
            .unwrap();
        let representative = clips.iter().find(|c| c.id == "Bow").unwrap();
        for file in [
            "generic-skin-total-one.fbx",
            "generic-skin-additive-order.fbx",
            "generic-skin-dual-quaternion.fbx",
            "generic-skin-blend-dual-linear.fbx",
        ] {
            let path = repo
                .join("crates/m2m-fbx-transfer/tests/fixtures")
                .join(file);
            let owner = NativeRetarget::open(&assets, &path, representative).unwrap();
            let auth = owner.model.nonordinary_fbx().unwrap();
            let rig = RigBinding {
                identifier: owner.trusted.rig.identifier.clone(),
                fingerprint: owner.trusted.rig.fingerprint.clone(),
                bones: owner.trusted.bones.clone(),
                rest: owner.trusted.snapshot_local.clone(),
            };
            let child = rig
                .bones
                .iter()
                .find(|b| b.display_name == "Child")
                .unwrap();
            let mut end = rig.rest[usize::from(child.index)]
                .position
                .map(|v| v as f32);
            let start = end;
            end[0] += 0.125;
            let row = Track {
                bone_id: child.id.clone(),
                property: Property::Position,
                mode: TrackMode::Linear,
                times: vec![0., 1.],
                values: start.into_iter().chain(end).collect(),
            };
            let sampler = ValidatedSource::new(
                SourceClip {
                    rig: rig.clone(),
                    duration: 1.,
                    tracks: vec![row.clone()],
                },
                &rig,
            )
            .unwrap();
            let mut bake = RetargetBake {
                clip: PreparedClip {
                    rig: owner.trusted.rig.clone(),
                    name: "Native source mode proof".into(),
                    duration_seconds: 1.,
                    tracks: vec![PreparedTrack {
                        bone_id: row.bone_id,
                        property: AnimationProperty::Position,
                        mode: Interpolation::Linear,
                        times: row.times,
                        values: row.values,
                    }],
                },
                sampler,
                motion_reports: Vec::new(),
                adaptive_driven: Vec::new(),
                adaptive_legacy_locals: Vec::new(),
            };
            assert!(owner
                .export_full(&bake)
                .unwrap_err()
                .contains("nonordinary FBX"));
            let encoded = owner
                .export_native_fbx(std::slice::from_ref(&bake))
                .unwrap_or_else(|e| panic!("{file}: {e}"));
            let (src, _) = decode_unassociated_nonordinary_skin_scene(auth.source_bytes()).unwrap();
            let (reloaded, canonical) =
                decode_unassociated_nonordinary_skin_scene(&encoded).unwrap();
            assert_eq!(src.bindings.len(), reloaded.bindings.len());
            for (a, b) in src.bindings.iter().zip(&reloaded.bindings) {
                assert_eq!(a.deformation, b.deformation);
                for (p, q) in a.primitives.iter().zip(&b.primitives) {
                    assert_eq!(p.skin_indices, q.skin_indices);
                    assert_eq!(p.skin_weights, q.skin_weights);
                    assert_eq!(p.dq_weights, q.dq_weights);
                }
            }
            let original = src.legacy_materials.as_ref().unwrap();
            let exported = reloaded.legacy_materials.as_ref().unwrap();
            assert_eq!(original.mesh_materials, exported.mesh_materials);
            assert_eq!(
                original.texture_resources.as_ref().unwrap().images[0].bytes,
                exported.texture_resources.as_ref().unwrap().images[0].bytes
            );
            let [clip] = canonical.scene().clips.as_slice() else {
                panic!("{file}: clip inventory")
            };
            assert_eq!(clip.name, bake.clip.name);
            assert_eq!(clip.duration, 1.);
            let channel = clip
                .channels
                .iter()
                .find(|c| {
                    canonical.scene().nodes[c.node.index()].name == "Child"
                        && matches!(c.values, ChannelValue::Translation(_))
                })
                .unwrap();
            let ChannelValue::Translation(track) = &channel.values else {
                unreachable!()
            };
            for (sample, expected) in [(0., start), (1., end)] {
                let key = track
                    .keys
                    .iter()
                    .find(|k| (k.time - sample).abs() < 1e-8)
                    .unwrap();
                for (x, y) in key.value.iter().zip(expected) {
                    assert!((*x - f64::from(y)).abs() < 1e-5, "{file}: {x} != {y}");
                }
            }
            bake.clip.tracks[0].mode = Interpolation::Step;
            let stepped = owner.export_native_fbx(&[bake]).unwrap();
            let (reloaded_step, canonical) =
                decode_unassociated_nonordinary_skin_scene(&stepped).unwrap();
            assert_eq!(
                src.bindings[0].deformation,
                reloaded_step.bindings[0].deformation
            );
            assert_eq!(
                original.texture_resources.as_ref().unwrap().images[0].bytes,
                reloaded_step
                    .legacy_materials
                    .as_ref()
                    .unwrap()
                    .texture_resources
                    .as_ref()
                    .unwrap()
                    .images[0]
                    .bytes
            );
            let t = canonical.scene().clips[0]
                .channels
                .iter()
                .find_map(|ch| match &ch.values {
                    ChannelValue::Translation(t)
                        if canonical.scene().nodes[ch.node.index()].name == "Child" =>
                    {
                        Some(t)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(t.interpolation, m2m_scene::Interpolation::Step);
            assert_eq!(t.keys.len(), 2);
            for (key, expected) in t.keys.iter().zip([start, end]) {
                for (x, y) in key.value.iter().zip(expected) {
                    assert!((*x - f64::from(y)).abs() < 1e-5);
                }
            }
        }
    }

    #[test]
    fn functional_motion_key_excursion_is_shortest_angle_and_bounded() {
        let mut budget = 3;
        let theta = 0.65_f64 / 2.;
        let q = [theta.sin(), 0., 0., theta.cos()];
        let v = key_excursion(
            [[0., 0., 0., 1.], q, q.map(|x| -x)].into_iter(),
            &mut budget,
        )
        .unwrap();
        assert!((v - 0.65).abs() < 1e-12);
        assert_eq!(budget, 0);
        assert!(key_excursion([[0., 0., 0., 1.]].into_iter(), &mut budget).is_none());
        let mut budget = 2;
        assert!(key_excursion([[0., 0., 0., 0.]].into_iter(), &mut budget).is_none());
    }

    #[test]
    fn coverage_route_respects_exact_bake_branch_precedence() {
        use MotionCoverageRoute::*;
        let f = motion_coverage_route;
        assert_eq!(
            f(SkeletonType::Human, MappingType::Custom, true, true),
            IdenticalDirect
        );
        assert_eq!(
            f(SkeletonType::Bird, MappingType::Custom, true, false),
            NoMapping
        );
        assert_eq!(
            f(SkeletonType::Bird, MappingType::Custom, false, false),
            FamilyDirect
        );
        assert_eq!(
            f(SkeletonType::Human, MappingType::Mesh2Motion, false, true),
            Mesh2MotionDirect
        );
        assert_eq!(
            f(SkeletonType::Human, MappingType::Custom, false, true),
            HumanChains
        );
    }


    #[test]
    fn exact_graph_clear_preserves_direct_source_without_manual_pairs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
        let assets = Assets::open(&root).unwrap();
        let target = assets.path("assets/human/variations/base.glb").unwrap();
        let clips = assets
            .clips(SkeletonType::Human, PreviewTheme::Dark)
            .unwrap();
        let clip = clips.iter().find(|c| c.id == "Bow").unwrap();
        let mut owner = NativeRetarget::open(&assets, &target, clip).unwrap();
        assert!(owner.identical_rigs());
        assert_eq!(owner.mapping.kind, MappingType::Mesh2Motion);
        let coverage = owner.motion_coverage().unwrap();
        assert_eq!(coverage.route, MotionCoverageRoute::Mesh2MotionDirect);
        assert!(coverage.human.is_none());
        assert_eq!(
            coverage.direct_eligible.len(),
            owner.mapping.report.pairs.len()
        );
        let reference = owner.bake(&assets, clip).unwrap();
        owner.set_pair(0, 0).unwrap();
        assert_eq!(owner.mapping.kind, MappingType::Custom);
        owner.remove_pair(0);
        assert_eq!(owner.mapping.kind, MappingType::Custom);
        owner.map().unwrap();
        assert_eq!(owner.mapping.kind, MappingType::Mesh2Motion);
        owner.clear_pairs();
        assert!(owner.mapping.report.pairs.is_empty());
        assert_eq!(owner.mapping.kind, MappingType::Custom);
        assert_eq!(
            owner.mapping.report.unmapped.len(),
            owner.trusted.bones.len()
        );
        assert!(owner.can_continue());
        let coverage = owner.motion_coverage().unwrap();
        assert_eq!(coverage.route, MotionCoverageRoute::IdenticalDirect);
        assert!(coverage.human.is_none());
        assert_eq!(coverage.direct_eligible.len(), owner.trusted.bones.len());
        let direct = owner.bake(&assets, clip).unwrap();
        assert!(owner.mapping.report.pairs.is_empty());
        assert_eq!(reference.clip.tracks.len(), direct.clip.tracks.len());
        for (a, b) in reference.clip.tracks.iter().zip(&direct.clip.tracks) {
            assert_eq!(a.bone_id, b.bone_id);
            assert_eq!(a.property, b.property);
            assert_eq!(a.mode, b.mode);
            assert_eq!(a.times, b.times);
            assert_eq!(a.values, b.values);
        }
        // A genuine different rig paired with Human cannot continue empty.
        let other_path = assets
            .path(&assets.rig(SkeletonType::Bird).model_file)
            .unwrap();
        let mut other = NativeRetarget::open(&assets, &other_path, clip).unwrap();
        assert!(!other.identical_rigs());
        other.clear_pairs();
        assert!(!other.can_continue());
        let coverage = other.motion_coverage().unwrap();
        assert_eq!(coverage.route, MotionCoverageRoute::NoMapping);
        assert!(coverage.human.is_none());
        assert!(coverage.direct_eligible.is_empty());
        assert_eq!(
            other.bake(&assets, clip).err().as_deref(),
            Some("Valid actual bone mapping required")
        );
    }
}

#[cfg(test)]
mod reference_family_authority_tests {
    use super::*;
    fn graph(rows: &[(&str, Option<&str>)]) -> NamedGraph {
        rows.iter()
            .map(|(n, p)| (n.to_string(), p.map(str::to_owned)))
            .collect()
    }
    #[test]
    fn exact_reference_subgraph_is_not_forced_anatomical_mapping() {
        let reference = graph(&[("a", None), ("b", Some("a")), ("c", Some("b"))]);
        let extended = graph(&[
            ("a", None),
            ("b", Some("a")),
            ("c", Some("b")),
            ("d", Some("b")),
            ("e", Some("d")),
        ]);
        assert!(contains_exact_reference(&reference, &extended));
        assert!(!contains_exact_reference(
            &reference,
            &graph(&[("a", None), ("b", Some("a")), ("c", Some("a"))])
        ));
        assert!(!contains_exact_reference(
            &reference,
            &graph(&[("x", None), ("y", Some("x")), ("z", Some("y"))])
        ));
        assert!(!contains_exact_reference(
            &reference,
            &graph(&[
                ("a", None),
                ("b", Some("a")),
                ("c", Some("b")),
                ("isolated", None)
            ])
        ));
    }
    #[test]
    fn reference_review_refuses_ties_and_partial_inventory() {
        let review = ReferenceFamilyReview {
            exact_matches: vec![(SkeletonType::Fish, 33)],
            unavailable: vec![],
        };
        assert_eq!(review.unique(), Some((SkeletonType::Fish, 33)));
        let review = ReferenceFamilyReview {
            exact_matches: vec![(SkeletonType::Fish, 33), (SkeletonType::Snake, 28)],
            unavailable: vec![],
        };
        assert_eq!(review.unique(), None);
        let review = ReferenceFamilyReview {
            exact_matches: vec![(SkeletonType::Fish, 33)],
            unavailable: vec![(SkeletonType::Snake, "missing".into())],
        };
        assert_eq!(review.unique(), None);
    }
}
