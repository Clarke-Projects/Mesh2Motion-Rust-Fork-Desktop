//! Original authored animation ownership, separate from a retargeted library
//! clip. The Rust FBX scene supplies the exact source node and shape identities;
//! no name matching or borrowed animation engine is used.
use crate::{
    catalog::Assets,
    import_scene::{ImportedModel, SourceScene},
    viewport::NativeRig,
};
use m2m_fbx_transfer::{animation::ClipTransfer, editor_route::EditorFbxScene};
use serde_json::{json, Value};
use std::sync::Arc;
const LIMIT: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct SourceAnimation {
    pub name: String,
    pub duration: f64,
    pub track_count: u32,
    pub prepared: NativeRig,
    bytes: Arc<Vec<u8>>,
}
impl SourceAnimation {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub(crate) fn build(assets: &Assets, model: &ImportedModel) -> Result<Option<Self>, String> {
        let bytes = match &model.source {
            SourceScene::Glb(scene) => {
                if !scene.scene().clips.iter().any(|clip| {
                    clip.channels
                        .iter()
                        .any(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
                }) {
                    return Ok(None);
                }
                crate::display_export::bounded(model.preview_path())?
            }
            SourceScene::Fbx(EditorFbxScene::Skin(s)) if s.schema_version == 6 => {
                let [binding] = s.bindings.as_slice() else {
                    return Err("Animated FBX requires one ordinary source attachment".into());
                };
                let geometry = s
                    .geometry
                    .nodes
                    .get(binding.node)
                    .and_then(|n| n.geometry_to_node)
                    .ok_or("Missing source geometry attachment")?;
                let rig = crate::retarget::preview_fbx_geometry(assets, model, false)?;
                let (base, source_nodes) = crate::rigging::geometry_skin_glb_with_source_map(
                    &rig,
                    Some((binding.node, m2m_scene::Affine64(geometry))),
                )?;
                let surfaces =
                    crate::native_materials::SurfacePlan::from_model(model, Some(binding.node))?;
                let glb = surfaces.append_to_rigged_glb(&base)?;
                append_source_animations(&glb, &s.clips, &source_nodes, binding.node)?
            }
            _ => return Ok(None),
        };
        let scene = m2m_glb_scene::decode(&bytes, &Default::default())
            .map_err(|e| format!("Native source animation: {e}"))?;
        let [clip] = scene.scene().clips.as_slice() else {
            return Err(
                "Animated morph source preview currently requires one authored take".into(),
            );
        };
        let name = clip.name.clone();
        let duration = clip.duration;
        let track_count =
            u32::try_from(clip.channels.len()).map_err(|_| "Source animation channel count")?;
        let prepared = NativeRig::for_animated_morph(&bytes)?;
        Ok(Some(Self {
            name,
            duration,
            track_count,
            prepared,
            bytes: Arc::new(bytes),
        }))
    }
    /// Retarget uses the accepted model default, not an unrelated source
    /// timeline. Original animation and full source bytes remain immutable.
    pub(crate) fn static_glb(&self) -> Result<Vec<u8>, String> {
        let (mut doc, bin) = m2m_glb::materialize_contained_glb(&self.bytes, LIMIT)
            .map_err(|e| e.to_string())?;
        doc.as_object_mut()
            .ok_or("Invalid source GLB")?
            .remove("animations");
        crate::full_glb_export::encode(&doc, &bin)
    }
}
pub(crate) fn append_source_animations(
    base: &[u8],
    clips: &[ClipTransfer],
    source_nodes: &[Option<usize>],
    source_mesh_node: usize,
) -> Result<Vec<u8>, String> {
    let parsed = m2m_glb::parse_glb(base).map_err(|e| e.to_string())?;
    let mut doc = parsed.json().clone();
    let nodes = doc["nodes"]
        .as_array()
        .ok_or("Missing exported source nodes")?;
    let mesh_nodes = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.get("mesh").is_some())
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let [mesh_node] = mesh_nodes.as_slice() else {
        return Err("Animated source GLB requires one exact mesh node".into());
    };
    let slot_count = doc["meshes"][0]["primitives"][0]["targets"]
        .as_array()
        .ok_or("Source morph targets not exported")?
        .len();
    let node_count = nodes.len();
    let mut bin = crate::full_glb_export::binary(base)?.to_vec();
    let mut views = doc["bufferViews"]
        .as_array()
        .ok_or("Missing source buffer views")?
        .clone();
    let mut accessors = doc["accessors"]
        .as_array()
        .ok_or("Missing source accessors")?
        .clone();
    fn push(
        bin: &mut Vec<u8>,
        views: &mut Vec<Value>,
        accessors: &mut Vec<Value>,
        values: &[f32],
        width: usize,
        kind: &str,
        time: bool,
    ) -> Result<usize, String> {
        if width == 0
            || values.is_empty()
            || !values.len().is_multiple_of(width)
            || values.iter().any(|v| !v.is_finite())
        {
            return Err("Invalid source animation accessor".into());
        }
        let n = values
            .len()
            .checked_mul(4)
            .and_then(|n| bin.len().checked_add(n))
            .filter(|n| *n <= LIMIT)
            .ok_or("Source animation buffer budget")?;
        let start = bin.len();
        bin.reserve(n - start);
        bin.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":start,"byteLength":bin.len()-start}));
        let id = accessors.len();
        let mut accessor =
            json!({"bufferView":view,"componentType":5126,"count":values.len()/width,"type":kind});
        if time {
            accessor["min"] = json!([values[0]]);
            accessor["max"] = json!([values[values.len() - 1]]);
        }
        accessors.push(accessor);
        Ok(id)
    }
    let mut animations = vec![];
    if clips.is_empty() || clips.len() > 512 {
        return Err("Source animation take inventory".into());
    }
    for clip in clips {
        let mut channels = vec![];
        let mut samplers = vec![];
        let mut seen = std::collections::BTreeSet::new();
        let mut max_time = 0_f32;
        for c in &clip.channels {
            let (path, width, kind, out_width, target) = match c.property {
                "translation" | "scale" | "rotation" => {
                    let width = if c.property == "rotation" { 4 } else { 3 };
                    let target = source_nodes
                        .get(c.node)
                        .and_then(|n| *n)
                        .ok_or("Animated source node not present in geometry graph")?;
                    (
                        c.property,
                        width,
                        if width == 4 { "VEC4" } else { "VEC3" },
                        width,
                        target,
                    )
                }
                "morph_weights" => {
                    if c.node != source_mesh_node {
                        return Err(
                            "Morph curve target differs from authenticated source mesh".into()
                        );
                    }
                    ("weights", slot_count, "SCALAR", 1, *mesh_node)
                }
                _ => return Err("Unrepresented source animation channel".into()),
            };
            if width != c.width || target >= node_count || !seen.insert((target, path)) {
                return Err("Source animation channel identity or width".into());
            }
            let interpolation =
                match c.interpolation {
                    "linear" => "LINEAR",
                    "step" => "STEP",
                    "cubic_spline" if path == "weights" => "CUBICSPLINE",
                    _ => return Err(
                        "Source channel interpolation is not qualified for native source playback"
                            .into(),
                    ),
                };
            let times = c.keys.iter().map(|k| k.time as f32).collect::<Vec<_>>();
            if times.is_empty()
                || times.iter().any(|t| !t.is_finite() || *t < 0.)
                || times.windows(2).any(|p| p[0] >= p[1])
            {
                return Err("Source key times collide at Float32 precision".into());
            }
            let mut values = Vec::new();
            for key in &c.keys {
                if key.value.len() != width {
                    return Err("Source key width".into());
                }
                if interpolation == "CUBICSPLINE" {
                    let incoming = key
                        .in_tangent
                        .as_ref()
                        .filter(|v| v.len() == width)
                        .ok_or("Missing source shape incoming tangent")?;
                    let outgoing = key
                        .out_tangent
                        .as_ref()
                        .filter(|v| v.len() == width)
                        .ok_or("Missing source shape outgoing tangent")?;
                    values.extend(
                        incoming
                            .iter()
                            .chain(&key.value)
                            .chain(outgoing)
                            .map(|v| *v as f32),
                    );
                } else {
                    if key.in_tangent.is_some() || key.out_tangent.is_some() {
                        return Err("Unexpected source tangent profile".into());
                    }
                    values.extend(key.value.iter().map(|v| *v as f32));
                }
            }
            max_time = max_time.max(times[times.len() - 1]);
            let input = push(
                &mut bin,
                &mut views,
                &mut accessors,
                &times,
                1,
                "SCALAR",
                true,
            )?;
            let output = push(
                &mut bin,
                &mut views,
                &mut accessors,
                &values,
                out_width,
                kind,
                false,
            )?;
            let sampler = samplers.len();
            samplers.push(json!({"input":input,"output":output,"interpolation":interpolation}));
            channels.push(json!({"sampler":sampler,"target":{"node":target,"path":path}}));
        }
        if channels.is_empty() || (max_time - clip.duration as f32).abs() > 1e-6 {
            return Err("Source take duration not preserved".into());
        }
        animations.push(json!({"name":clip.name,"channels":channels,"samplers":samplers}));
    }
    doc["animations"] = json!(animations);
    doc["bufferViews"] = json!(views);
    doc["accessors"] = json!(accessors);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let out = crate::full_glb_export::encode(&doc, &bin)?;
    m2m_glb_scene::decode(&out, &Default::default())
        .map_err(|e| format!("Source animation output validation: {e}"))?;
    Ok(out)
}

/// Create uses the source default to fit and bind the new skeleton. Preserve
/// exact original scalar shape channels on the new skinned mesh; no changing
/// source object/bone motion is baked into the unrelated new skeleton.
pub(crate) fn append_new_skin_source_morphs(
    model: &ImportedModel,
    base: Vec<u8>,
) -> Result<Vec<u8>, String> {
    match &model.source {
        SourceScene::Fbx(EditorFbxScene::GenericStatic(s)) if !s.clips.is_empty() => {
            let nodes = s
                .geometry
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.mesh.is_some())
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            let [node] = nodes.as_slice() else {
                return Err("Animated static source mesh inventory".into());
            };
            if s.clips.iter().any(|c| {
                c.channels
                    .iter()
                    .any(|c| c.property != "morph_weights" || c.node != *node)
            }) {
                return Err("Animated source contains unsupported new skin node motion".into());
            }
            append_source_animations(&base, &s.clips, &[], *node)
        }
        SourceScene::Glb(scene)
            if scene.scene().clips.iter().any(|c| {
                c.channels
                    .iter()
                    .any(|ch| matches!(ch.values, m2m_scene::ChannelValue::MorphWeights(_)))
            }) =>
        {
            let nodes = scene
                .scene()
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.instance.is_some())
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            let [node] = nodes.as_slice() else {
                return Err("Animated static GLB source mesh inventory".into());
            };
            let clips = m2m_fbx_transfer::animation::project_animations(scene)
                .map_err(|e| format!("Source static GLB animation: {e:?}"))?;
            if clips.iter().any(|c| {
                c.channels
                    .iter()
                    .any(|c| c.property != "morph_weights" || c.node != *node)
            }) {
                return Err("Animated static GLB contains unsupported new skin node motion".into());
            }
            append_source_animations(&base, &clips, &[], *node)
        }
        _ => Ok(base),
    }
}
