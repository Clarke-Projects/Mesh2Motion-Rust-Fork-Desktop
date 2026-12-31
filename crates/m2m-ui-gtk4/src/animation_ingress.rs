//! Exact selected animation ingress. Model/rig rest topology is independently
//! verified before the library changes; imported already-authored tracks never
//! receive the bundled display correction again. Source ID is content-addressed.
use crate::{
    catalog::Clip,
    display_export::trusted,
    import_scene::{fbx_request, selected_inputs, selected_inputs_for},
    remix_core::PrivateClip,
};
use m2m_document::{AnimationProperty, Interpolation};
use m2m_glb_animation_export::{write_animation_glb, PreparedClip, PreparedTrack, TrustedSkeleton};
use m2m_rig_catalog::RigAnimation;
use m2m_scene::{Affine64, ChannelValue};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};
pub struct ImportedClip {
    pub clip: Clip,
    _storage: PrivateClip,
}
struct SourceNode {
    name: String,
    parent: Option<usize>,
    local: Affine64,
}
fn property(p: &str) -> Result<AnimationProperty, String> {
    match p {
        "translation" => Ok(AnimationProperty::Position),
        "rotation" => Ok(AnimationProperty::Quaternion),
        "scale" => Ok(AnimationProperty::Scale),
        _ => Err(format!("Unsupported imported track {p}")),
    }
}
fn mode(p: &str, property: AnimationProperty) -> Result<Interpolation, String> {
    match p {
        "step" => Ok(Interpolation::Step),
        "linear" if property == AnimationProperty::Quaternion => Ok(Interpolation::Slerp),
        "linear" => Ok(Interpolation::Linear),
        _ => Err("Unsupported imported animation interpolation".into()),
    }
}
fn ordered_map(
    nodes: &[SourceNode],
    inventory: &HashSet<usize>,
    expected: &[SourceNode],
    order: &[usize],
    trust: &TrustedSkeleton,
    tolerance: f64,
) -> Result<HashMap<usize, String>, String> {
    let mut names = HashMap::new();
    for &i in inventory {
        let n = nodes.get(i).ok_or("Invalid imported joint ID")?;
        if names.insert(n.name.as_str(), i).is_some() {
            return Err("RIG_MISMATCH: ambiguous imported joint names".into());
        }
    }
    if inventory.len() != order.len() {
        return Err("RIG_MISMATCH: imported joint count".into());
    }
    let mut out = HashMap::new();
    for (i, &e) in order.iter().enumerate() {
        let exp = &expected[e];
        let src = *names
            .get(exp.name.as_str())
            .ok_or_else(|| format!("RIG_MISMATCH: missing {}", exp.name))?;
        let n = &nodes[src];
        let mut p = n.parent;
        let mut depth = 0;
        while p.is_some_and(|p| !inventory.contains(&p)) {
            depth += 1;
            if depth > nodes.len() {
                return Err("RIG_MISMATCH: hierarchy cycle".into());
            }
            p = nodes.get(p.unwrap()).ok_or("Missing source parent")?.parent;
        }
        let observed = p.map(|p| nodes[p].name.as_str());
        let target = trust.bones[i]
            .parent_id
            .as_ref()
            .and_then(|id| trust.bones.iter().find(|b| &b.id == id))
            .map(|b| b.display_name.as_str());
        if observed != target || n.local.max_abs_difference(exp.local) > tolerance {
            return Err(format!("RIG_MISMATCH: local rest/hierarchy {}", exp.name));
        }
        out.insert(src, trust.bones[i].id.clone());
    }
    Ok(out)
}
fn source_nodes(s: &m2m_scene::Scene) -> Vec<SourceNode> {
    s.nodes
        .iter()
        .map(|n| SourceNode {
            name: n.name.clone(),
            parent: n.parent.map(|p| p.index()),
            local: n.local,
        })
        .collect()
}
fn expected_palette(
    s: &m2m_scene::Scene,
    order: &[usize],
) -> Result<HashMap<String, Affine64>, String> {
    let mut result = HashMap::new();
    for skin in &s.skins {
        let p = skin
            .inverse_bind_palette
            .as_ref()
            .ok_or("Expected source inverse-bind palette")?;
        for (j, m) in skin.joints.iter().zip(p) {
            let name = s.nodes[j.index()].name.clone();
            if let Some(old) = result.insert(name, *m) {
                if old.max_abs_difference(*m) > 1e-12 {
                    return Err("RIG_MISMATCH: multiple expected bind palettes".into());
                }
            }
        }
    }
    if result.len() != order.len() {
        return Err("RIG_MISMATCH: expected joint palette count".into());
    }
    Ok(result)
}
fn floats(v: impl IntoIterator<Item = f64>) -> Result<Vec<f32>, String> {
    v.into_iter()
        .map(|x| {
            let v = x as f32;
            if v.is_finite() {
                Ok(v)
            } else {
                Err("Imported key exceeds f32 precision".into())
            }
        })
        .collect()
}
fn finish(
    trust: &TrustedSkeleton,
    clips: Vec<PreparedClip>,
    digest: &str,
) -> Result<Vec<ImportedClip>, String> {
    if clips.is_empty() || clips.len() > 128 {
        return Err("Import needs 1–128 playable clips".into());
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    for (i, c) in clips.into_iter().enumerate() {
        let duration = c.duration_seconds;
        let name = c.name.clone();
        let data = write_animation_glb(trust, &[c])
            .map_err(|e| format!("Imported source track validation: {e}"))?;
        total = total
            .checked_add(data.len())
            .filter(|n| *n <= 64 * 1024 * 1024)
            .ok_or("Imported animation aggregate budget")?;
        let storage = PrivateClip::new(&data)?;
        let id = format!("imported:{digest}:{i}");
        out.push(ImportedClip {
            clip: Clip {
                id: id.clone(),
                label: format!("{name} (Imported)"),
                animation: RigAnimation {
                    name,
                    file: id,
                    tags: vec!["imported".into()],
                    loop_: false,
                    root_motion: false,
                    frame_count: (duration * 30.).floor() as u32,
                    duration,
                },
                poster: PathBuf::new(),
                file: storage.path().to_path_buf(),
            },
            _storage: storage,
        });
    }
    Ok(out)
}
pub fn load(paths: &[PathBuf], model: &[u8], family: &str) -> Result<Vec<ImportedClip>, String> {
    load_inner(paths, None, model, family)
}
pub(crate) fn load_input_files(files: &crate::file_access::InputFiles, model: &[u8], family: &str) -> Result<Vec<ImportedClip>, String> {
    load_inner(&files.paths(), Some(files), model, family)
}
fn load_inner(paths: &[PathBuf], files: Option<&crate::file_access::InputFiles>, model: &[u8], family: &str) -> Result<Vec<ImportedClip>, String> {
    let rig = SkinnedRig::load_bytes(model, None).map_err(|e| e.to_string())?;
    let trust = trusted(&rig, family)?;
    let expected_doc =
        m2m_glb_scene::decode(model, &Default::default()).map_err(|e| e.to_string())?;
    let expected = source_nodes(expected_doc.scene());
    let palette = expected_palette(expected_doc.scene(), &rig.joint_nodes)?;
    let mut selected = match files {
        Some(files) => selected_inputs_for(files)?,
        None => selected_inputs(paths)?,
    };
    if selected.extension == "fbx" {
        let raw = selected.model_bytes(m2m_fbx_transfer::MAX_INPUT as u64)?;
        let request = fbx_request(raw, selected.resources);
        let source = m2m_fbx_transfer::editor_route::decode_animation_source_request(&request)
            .map_err(|e| format!("FBX animation: {e}"))?;
        use m2m_fbx_transfer::editor_route::EditorFbxScene;
        let (geometry, clips, inventory, bind) = match source {
            EditorFbxScene::Skin(s) => {
                let ids = s
                    .bindings
                    .iter()
                    .flat_map(|b| b.joints.iter().copied())
                    .collect::<HashSet<_>>();
                let mut bind: HashMap<usize, Affine64> = HashMap::new();
                for b in &s.bindings {
                    for (&j, m) in b.joints.iter().zip(b.inverse_bind.iter().copied()) {
                        if let Some(old) = bind.insert(j, Affine64(m)) {
                            if old.max_abs_difference(Affine64(m)) > 1e-8 {
                                return Err("RIG_MISMATCH: different source bind palettes".into());
                            }
                        }
                    }
                }
                (s.geometry, s.clips, ids, Some(bind))
            }
            EditorFbxScene::SkeletonAnimation(s) => (
                s.geometry,
                s.clips,
                s.authored_bone_nodes.into_iter().collect(),
                None,
            ),
            _ => return Err("FBX source does not contain a playable skeleton animation".into()),
        };
        let nodes = geometry
            .nodes
            .iter()
            .map(|n| SourceNode {
                name: n.name.clone(),
                parent: n.parent,
                local: Affine64(n.local),
            })
            .collect::<Vec<_>>();
        let names = ordered_map(
            &nodes,
            &inventory,
            &expected,
            &rig.joint_nodes,
            &trust,
            1e-6,
        )?;
        if let Some(bind) = bind {
            for (j, m) in bind {
                let exp = palette
                    .get(&nodes[j].name)
                    .ok_or("RIG_MISMATCH: unknown bind joint")?;
                if m.max_abs_difference(*exp) > 1e-6 {
                    return Err(format!("RIG_MISMATCH: source bind {}", nodes[j].name));
                }
            }
        }
        let mut prepared = Vec::new();
        for c in clips {
            let mut tracks = Vec::new();
            for ch in c.channels {
                let Some(bone) = names.get(&ch.node) else {
                    return Err("RIG_MISMATCH: non-bone FBX animation".into());
                };
                let prop = property(ch.property)?;
                tracks.push(PreparedTrack {
                    bone_id: bone.clone(),
                    property: prop,
                    mode: mode(ch.interpolation, prop)?,
                    times: floats(ch.keys.iter().map(|k| k.time))?,
                    values: floats(ch.keys.iter().flat_map(|k| k.value.iter().copied()))?,
                });
            }
            prepared.push(PreparedClip {
                rig: trust.rig.clone(),
                name: c.name,
                duration_seconds: c.duration,
                tracks,
            });
        }
        return finish(&trust, prepared, &crate::display_adjustment::sha(&request));
    }
    let bytes = match selected.extension.as_str() {
        "glb" => {
            if !selected.resources.is_empty() {
                return Err("GLB animation cannot have separate companion resources".into());
            }
            selected.model_bytes(64 * 1024 * 1024)?
        }
        "gltf" => {
            let raw = selected.model_bytes(64 * 1024 * 1024)?;
            crate::gltf_ingress::contain(&raw, &selected.resources)?
        },
        _ => return Err("Animation source must be GLB, glTF or FBX".into()),
    };
    let source = m2m_glb_scene::decode(&bytes, &Default::default())
        .map_err(|e| format!("Animation source: {e}"))?;
    let s = source.scene();
    let nodes = source_nodes(s);
    let inventory = if s.skins.is_empty() {
        if !s.meshes.is_empty() {
            return Err("RIG_MISMATCH: unbound model".into());
        }
        (0..nodes.len()).collect::<HashSet<_>>()
    } else {
        s.skins
            .iter()
            .flat_map(|skin| skin.joints.iter().map(|j| j.index()))
            .collect()
    };
    let names = ordered_map(
        &nodes,
        &inventory,
        &expected,
        &rig.joint_nodes,
        &trust,
        1e-12,
    )?;
    if !s.skins.is_empty() {
        let bind = expected_palette(s, &rig.joint_nodes)?;
        if bind != palette {
            return Err("RIG_MISMATCH: imported inverse-bind palette".into());
        }
    }
    let mut prepared = Vec::new();
    for c in &s.clips {
        let mut tracks = Vec::new();
        for ch in &c.channels {
            let bone = names
                .get(&ch.node.index())
                .ok_or("RIG_MISMATCH: non-bone animation channel")?;
            macro_rules! track {
                ($t:expr,$p:ident) => {{
                    let t = $t;
                    let property = AnimationProperty::$p;
                    let interp = match t.interpolation {
                        m2m_scene::Interpolation::Step => Interpolation::Step,
                        m2m_scene::Interpolation::Linear
                            if property == AnimationProperty::Quaternion =>
                        {
                            Interpolation::Slerp
                        }
                        m2m_scene::Interpolation::Linear => Interpolation::Linear,
                        _ => return Err("Unsupported imported cubic animation".into()),
                    };
                    PreparedTrack {
                        bone_id: bone.clone(),
                        property,
                        mode: interp,
                        times: floats(t.keys.iter().map(|k| k.time))?,
                        values: floats(t.keys.iter().flat_map(|k| k.value))?,
                    }
                }};
            }
            tracks.push(match &ch.values {
                ChannelValue::Translation(t) => track!(t, Position),
                ChannelValue::Rotation(t) => track!(t, Quaternion),
                ChannelValue::Scale(t) => track!(t, Scale),
                _ => return Err("Unsupported imported morph animation".into()),
            });
        }
        prepared.push(PreparedClip {
            rig: trust.rig.clone(),
            name: c.name.clone(),
            duration_seconds: c.duration,
            tracks,
        });
    }
    finish(&trust, prepared, &crate::display_adjustment::sha(&bytes))
}

/// Exact persisted animation document -> ordinary skeleton GLB using the
/// same author exporter. No bundled-display adjustment is reapplied.
pub fn authored(
    entry: &crate::author_library::SavedEntry,
    assets: &crate::catalog::Assets,
) -> Result<(m2m_rig_catalog::SkeletonType, String, ImportedClip), String> {
    let draft = entry.open(assets)?;
    let document = draft.document();
    let family = m2m_rig_catalog::SkeletonType::from_key(&document.rig.identifier)
        .ok_or("Unknown saved rig")?;
    let fingerprint = document.rig.fingerprint.clone();
    let duration = document.clip.duration_seconds;
    let name = document.clip.name.clone();
    let data = draft.export()?;
    let storage = PrivateClip::new(&data)?;
    Ok((
        family,
        fingerprint,
        ImportedClip {
            clip: Clip {
                id: entry.id.clone(),
                label: format!("{name} (Authored)"),
                animation: RigAnimation {
                    name,
                    file: entry.id.clone(),
                    tags: vec!["authored".into()],
                    loop_: false,
                    root_motion: false,
                    frame_count: (duration * 30.).floor() as u32,
                    duration,
                },
                poster: PathBuf::new(),
                file: storage.path().to_path_buf(),
            },
            _storage: storage,
        },
    ))
}
