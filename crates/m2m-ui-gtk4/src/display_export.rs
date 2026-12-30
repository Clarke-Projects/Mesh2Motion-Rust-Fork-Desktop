//! Export the exact native Explore display tracks with the original selected
//! model and bind transforms, not the current animated snapshot.
use crate::display_adjustment::{animation_display, sha, DisplayAdjustment};
use m2m_document::{
    create_empty_document, AnimationProperty, AnimationRestTransform, Interpolation, RigRestBone,
};
use m2m_glb_animation_export::{write_animation_glb, PreparedClip, PreparedTrack, TrustedSkeleton};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{
    Interpolation as RenderInterpolation, SkinnedRig,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
pub fn bounded(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !f.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected regular GLB source".into());
    }
    let mut b = Vec::new();
    f.take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut b)
        .map_err(|e| e.to_string())?;
    if b.is_empty() || b.len() > 64 * 1024 * 1024 {
        return Err("Source GLB exceeds size bound".into());
    }
    Ok(b)
}
pub(crate) fn trusted(model: &SkinnedRig, family: &str) -> Result<TrustedSkeleton, String> {
    let mut parents = HashMap::new();
    for (i, node) in model.nodes.iter().enumerate() {
        for &child in &node.children {
            if parents.insert(child, i).is_some() {
                return Err("Multiple joint ancestors".into());
            }
        }
    }
    let indices: HashMap<_, _> = model
        .joint_nodes
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect();
    let mut unique = HashSet::new();
    let mut rows = Vec::new();
    for (&node, name) in model.joint_nodes.iter().zip(&model.joint_names) {
        if !unique.insert(name) {
            return Err("Ambiguous joint names".into());
        }
        let local = model.nodes.get(node).ok_or("Missing joint node")?;
        let parent = parents.get(&node).and_then(|p| indices.get(p)).copied();
        rows.push(RigRestBone {
            name: name.clone(),
            parent,
            rest: AnimationRestTransform {
                position: local.translation.map(f64::from),
                quaternion: local.rotation.map(f64::from),
                scale: local.scale.map(f64::from),
            },
        });
    }
    let doc = create_empty_document(family, &rows, "Native export", 1.)
        .map_err(|e| format!("Invalid display export identity: {e:?}"))?;
    let rest = rows.into_iter().map(|r| r.rest).collect::<Vec<_>>();
    Ok(TrustedSkeleton {
        rig: doc.rig,
        bones: doc.bones,
        snapshot_local: rest.clone(),
        bind_rest: Some(rest),
    })
}
pub fn export(
    model: &[u8],
    family: &str,
    clips: &[(String, Vec<u8>, DisplayAdjustment)],
) -> Result<Vec<u8>, String> {
    let clips = clips
        .iter()
        .map(|(name, data, adj)| (name.clone(), data.clone(), Some(adj.clone())))
        .collect::<Vec<_>>();
    export_mixed(model, family, &clips)
}
/// Projection is permitted only for an exact, pinned shipped variant and an
/// exact shipped animation from the same family. The native preview evaluates
/// only actual skin joints, so surplus channels of a larger template have no
/// effect on the selected model (e.g. the zombie's absent finger chains).
/// Never grant that policy to author/import inputs or an edited GLB, even when
/// a caller supplies a known-looking variant or source file name.
fn proven_variant_projection(
    family: &str,
    model_sha: &str,
    source: &[u8],
    adjustment: &DisplayAdjustment,
) -> bool {
    let Some(variant_id) = adjustment.variant_id.as_deref() else {
        return false;
    };
    let Ok(catalog) = m2m_rig_catalog::bundled_native_catalog() else {
        return false;
    };
    let Some(entry) = catalog.by_key(family) else {
        return false;
    };
    let Some(variant) = entry.model_variations.iter().find(|v| v.name == variant_id) else {
        return false;
    };
    if adjustment.tracking_bone != entry.position_tracking_bone_name
        || adjustment.arm_warp != variant.expand_arms
        || adjustment.pelvis_scale != variant.pelvis_position_scale
        || !entry
            .animations
            .iter()
            .any(|clip| clip.file == adjustment.source_id)
    {
        return false;
    }
    let Ok(pins) = serde_json::from_str::<serde_json::Value>(include_str!(
        "../data/bundled-export-provenance.json"
    )) else {
        return false;
    };
    pins["schema"] == "m2m-bundled-export-provenance/v1"
        && pins["assets"][&variant.model_file].as_str() == Some(model_sha)
        && pins["assets"][&adjustment.source_id].as_str() == Some(sha(source).as_str())
}

pub fn export_mixed(
    model: &[u8],
    family: &str,
    clips: &[(String, Vec<u8>, Option<DisplayAdjustment>)],
) -> Result<Vec<u8>, String> {
    let rig = SkinnedRig::load_bytes(model, None).map_err(|e| e.to_string())?;
    let trust = trusted(&rig, family)?;
    let names: HashMap<_, _> = trust
        .bones
        .iter()
        .map(|b| (b.display_name.as_str(), b.id.as_str()))
        .collect();
    let hash = sha(model);
    let mut prepared = Vec::new();
    for (label, source, adjustment) in clips {
        let display = if let Some(adjustment) = adjustment {
            animation_display(source, &hash, adjustment)?
        } else {
            SkinnedRig::animation_from_bytes(source)
                .map_err(|e| e.to_string())?
                .ok_or("Imported animation missing")?
        };
        let mut tracks = Vec::new();
        let mut sorted = display.tracks.iter().collect::<Vec<_>>();
        sorted.sort_by_key(|(name, _)| *name);
        let mut allow_projection = None;
        for (name, row) in sorted {
            let Some(id) = names.get(name.as_str()) else {
                if *allow_projection.get_or_insert_with(|| {
                    adjustment.as_ref().is_some_and(|adjustment| {
                        proven_variant_projection(family, &hash, source, adjustment)
                    })
                }) {
                    continue;
                }
                return Err(format!("Display track names unknown joint: {name}"));
            };
            macro_rules! track {
                ($field:ident,$property:ident,$mode:ident) => {
                    if let Some(t) = &row.$field {
                        tracks.push(PreparedTrack {
                            bone_id: (*id).into(),
                            property: AnimationProperty::$property,
                            mode: match t.interpolation {
                                RenderInterpolation::Step => Interpolation::Step,
                                RenderInterpolation::Linear => Interpolation::$mode,
                            },
                            times: t.times.clone(),
                            values: t.values.iter().flatten().copied().collect(),
                        });
                    }
                };
            }
            track!(rotations, Quaternion, Slerp);
            track!(translations, Position, Linear);
            track!(scales, Scale, Linear);
        }
        let clip = PreparedClip {
            rig: trust.rig.clone(),
            name: label.clone(),
            duration_seconds: f64::from(display.duration),
            tracks,
        };
        let animation = write_animation_glb(&trust, &[clip])
            .map_err(|e| format!("Display export: {label}: {e}"))?;
        prepared.push((label.as_str(), animation));
    }
    crate::full_glb_export::append_animations(model, &prepared)
}
