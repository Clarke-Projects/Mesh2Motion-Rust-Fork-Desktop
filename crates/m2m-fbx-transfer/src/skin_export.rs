//! First canonical edited ordinary LBS FBX export scope. Uses the qualified
//! Rust writer, actual snapshot bind evidence and stable node IDs. This is
//! new export, not source-file replay. Unrepresented material/clip/morph,
//! shared geometry, non-root mesh nodes and ambiguous binds refuse atomically.
use crate::flat_export::{
    checked_transform, color_set_layout, f32_values, new_export_color_set,
    new_export_tangent_frame, push_export_color, push_export_tangent, CanonicalFbxPreset,
    FlatExportError,
};
use m2m_scene::*;
use mesh2motion_rust_fork_desktop_fbx::{
    export::{
        self, ExportAncestor, ExportBone, ExportCluster, ExportMesh, ExportParent, ExportScene,
        ExportUvSet,
    },
    SourceMetadata,
};
use std::collections::{BTreeMap, BTreeSet};

pub fn plan_skin_export(
    v: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<ExportScene, FlatExportError> {
    let s = v.scene();
    if s.bindings
        .iter()
        .any(|b| !b.deformation.is_linear_normalized())
    {
        return Err(FlatExportError::Unsupported(
            "nonordinary skin requires an explicit mode-aware FBX writer",
        ));
    }
    plan_skin_export_internal(v, preset, false).map(|(plan, _)| plan)
}

/// Explicit *new default-material* static export, not source-file replay.
/// The generic FBX importer stores source materials in a separate DTO,
/// which this canonical-only API deliberately does not accept. Never use as
/// a full textured source export or playback-pose snapshot.
pub fn encode_nonordinary_skin_default_material(
    v: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, FlatExportError> {
    let (plan, rows) = plan_skin_export_internal(v, preset, true)?;
    export::export_with_nonordinary_skin(&plan, &rows).map_err(FlatExportError::Codec)
}

/// Failure retains source acquisition and existing codec errors rather than
/// weakening material or raw skin validation.
#[derive(Debug)]
pub enum SourceMaterialExportError {
    Source(crate::TransferError),
    Plan(FlatExportError),
    Unsupported(&'static str),
    Codec(export::ExportError),
    MaterialEvidence(mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::Error),
}

pub type NonordinarySourceMaterialError = SourceMaterialExportError;

/// Source-authenticated FBX material-preserving nonordinary export. Source
/// bytes are the sole authority for the rest mesh, bind and material DTO;
/// an optional explicit nonempty edited clip inventory may replace the
/// source clips. None retains every qualified source clip. Named textured
/// materials reuse the checked graph and per-primitive assignment projection;
/// explicitly selected external bytes are retained only through the dedicated
/// dependency input. The older single untextured/diffuse route is unchanged.
pub fn encode_nonordinary_skin_source_material(
    bytes: &[u8],
    replacement_clips: Option<&[AnimationClip]>,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, SourceMaterialExportError> {
    encode_nonordinary_skin_source_material_with_dependencies(
        bytes,
        None,
        replacement_clips,
        preset,
    )
}
pub fn encode_nonordinary_skin_source_material_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    replacement_clips: Option<&[AnimationClip]>,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, SourceMaterialExportError> {
    use SourceMaterialExportError as E;
    let (dto, source) =
        crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene_with_dependencies(
            bytes,
            dependencies,
        )
        .map_err(E::Source)?;
    let legacy = dto
        .legacy_materials
        .as_ref()
        .ok_or(E::Unsupported("source material DTO missing"))?;
    // Textured materials use the same named graph/UV/source-record proof as
    // ordinary skins while retaining authored mode-specific f64 rows.
    let layered = legacy.layered_resources.is_some();
    if layered
        || legacy.materials.iter().any(|m| m.lambert)
        || legacy.texture_resources.as_ref().is_some_and(|r| {
            r.textures.len() > 1
                || r.images.iter().any(|i| i.selected_dependency.is_some())
                || legacy.materials.len() > 1
        })
        || legacy.texture_views.iter().any(|v| v.slot != "map")
    {
        return encode_named_skin_source(
            bytes,
            dependencies,
            replacement_clips,
            preset,
            layered,
            true,
        );
    }
    let [material] = legacy.materials.as_slice() else {
        return Err(E::Unsupported("exactly one source Phong material required"));
    };
    if legacy.mesh_materials.as_slice() != [vec![Some(0)]]
        || legacy.layered_resources.is_some()
        || source.scene().meshes.len() != 1
    {
        return Err(E::Unsupported(
            "single material mesh; layered resources unsupported",
        ));
    }

    // Reuse the qualified raw material map/texture/video projection, not the
    // legacy display color values (which apply sRGB conversion). This
    // second bounded source acquisition sees the same authenticated bytes.
    let export::NonordinarySourceResources {
        authored,
        diagnostic,
        materials,
        textures,
    } = export::source_nonordinary_material_resources(bytes).map_err(E::MaterialEvidence)?;
    let [mesh] = diagnostic.scene.meshes() else {
        return Err(E::Unsupported("exactly one raw mesh required"));
    };
    if materials.len() != 1
        || materials[0].name != material.name
        || !materials[0].shading_model.eq_ignore_ascii_case("phong")
        || mesh.name() != source.scene().meshes[0].name
        || mesh.materials() != [0]
        || mesh.face_material().len() != mesh.faces().len()
        || mesh.face_material().iter().any(|&slot| slot != 0)
    {
        return Err(E::Unsupported(
            "raw mesh/material assignment differs from qualified source DTO",
        ));
    }
    match (legacy.texture_resources.as_ref(), textures.as_slice()) {
        (None, []) if legacy.texture_views.is_empty() && materials[0].textures.is_empty() => {}
        (Some(resources), [texture]) => {
            let ([image], [direct], [binding], [view], [edge]) = (
                resources.images.as_slice(),
                resources.textures.as_slice(),
                resources.bindings.as_slice(),
                legacy.texture_views.as_slice(),
                materials[0].textures.as_slice(),
            ) else {
                return Err(E::Unsupported(
                    "exactly one directly embedded diffuse texture required",
                ));
            };
            if image.selected_dependency.is_some()
                || image.bytes.is_empty()
                || direct.image != 0
                || binding.texture != 0
                || binding.slot != "map"
                || !binding.srgb
                || view.material != 0
                || view.texture != 0
                || view.slot != "map"
                || !view.srgb
                || edge.texture != 0
                || edge.material_prop != "DiffuseColor"
                || texture.layered
                || texture.video_id != Some(image.video_source_id)
                || texture.video_edge_count != 1
                || texture.content != image.bytes
                || texture.name != direct.name
                || texture.uv_set != direct.uv_name
                || texture.wrap != direct.wrap
            {
                return Err(E::Unsupported(
                    "source diffuse texture/video/UV identity mismatch or unsupported resource",
                ));
            }
        }
        _ => {
            return Err(E::Unsupported(
                "unsupported or unrepresented source textures",
            ))
        }
    }

    let mut scene = source.scene().clone();
    if let Some(clips) = replacement_clips {
        if clips.is_empty() {
            return Err(E::Unsupported("empty explicit replacement clip inventory"));
        }
        scene.clips = clips.to_vec();
    }
    let scene = scene
        .validate(&Limits::default())
        .map_err(|_| E::Unsupported("invalid source or replacement animation"))?;
    let mut rest = scene.scene().clone();
    rest.clips.clear();
    let rest = rest
        .validate(&Limits::default())
        .map_err(|_| E::Unsupported("invalid source bind snapshot"))?;
    let (mut plan, rows) = plan_skin_export_internal(&rest, preset, true).map_err(E::Plan)?;
    let [planned] = plan.meshes.as_mut_slice() else {
        return Err(E::Unsupported("single canonical mesh required"));
    };
    // Source and canonical triangles have already been read from the same
    // file. The one material assignment is total, independent of geometry
    // corner ordering. Prove matching triangle extents and actual UV name.
    if planned.corners.len() != mesh.triangles().len() {
        return Err(E::Unsupported(
            "source and canonical material face extent mismatch",
        ));
    }
    if let [view] = legacy.texture_views.as_slice() {
        let uv = planned
            .uv_sets
            .get(usize::from(view.uv_set))
            .ok_or(E::Unsupported("source diffuse UV channel missing"))?;
        if !textures[0].uv_set.is_empty() && uv.name != textures[0].uv_set {
            return Err(E::Unsupported("source diffuse UV name mismatch"));
        }
    }
    planned.materials = vec![0];
    planned.face_material = vec![0; planned.corners.len() / 3];
    plan.materials = materials;
    plan.textures = textures;
    let prepared = if !scene.scene().clips.is_empty() {
        crate::animated_skin_export::append_prepared_animation(&scene, &mut plan)
            .map_err(E::Plan)?
    } else {
        None
    };
    let encoded = match prepared {
        Some(curves) => export::export_with_nonordinary_skin_source_material_curves(
            &plan, &rows, &authored, &curves,
        ),
        None => export::export_with_nonordinary_skin_source_material(&plan, &rows, &authored),
    }
    .map_err(E::Codec)?;
    mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::verify_source_material_p70(
        bytes, &encoded,
    )
    .map_err(E::MaterialEvidence)?;
    Ok(encoded)
}

/// Native ordinary FBX source-preserving layered export, never a GLB
/// approximation. Source bytes determine the mesh/bind, material/Video
/// records and named UVs; optional edited animation replaces only clips.
pub fn encode_ordinary_layered_skin_source(
    bytes: &[u8],
    replacement_clips: Option<&[AnimationClip]>,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, SourceMaterialExportError> {
    encode_ordinary_layered_skin_source_with_dependencies(bytes, None, replacement_clips, preset)
}
pub fn encode_ordinary_layered_skin_source_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    replacement_clips: Option<&[AnimationClip]>,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, SourceMaterialExportError> {
    encode_named_skin_source(bytes, dependencies, replacement_clips, preset, true, false)
}
pub fn encode_ordinary_direct_skin_source_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    replacement_clips: Option<&[AnimationClip]>,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, SourceMaterialExportError> {
    encode_named_skin_source(bytes, dependencies, replacement_clips, preset, false, false)
}
fn encode_named_skin_source(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    replacement_clips: Option<&[AnimationClip]>,
    preset: CanonicalFbxPreset,
    layered: bool,
    nonordinary: bool,
) -> Result<Vec<u8>, SourceMaterialExportError> {
    use SourceMaterialExportError as E;
    let (dto, source) = if nonordinary {
        crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene_with_dependencies(
            bytes,
            dependencies,
        )
    } else {
        crate::generic_skin_scene::decode_generic_skin_scene_with_dependencies(bytes, dependencies)
    }
    .map_err(E::Source)?;
    let legacy = dto
        .legacy_materials
        .as_ref()
        .ok_or(E::Unsupported("source material DTO missing"))?;
    let layers = legacy.layered_resources.as_ref();
    let direct = legacy.texture_resources.as_ref();
    let images: &[crate::generic_texture_resources::ImageResource] = match (layered, layers, direct)
    {
        (true, Some(l), None) => &l.images,
        (false, None, Some(d)) => &d.images,
        (false, None, None) if legacy.texture_views.is_empty() => &[],
        _ => return Err(E::Unsupported("source material graph type differs")),
    };
    if images.iter().any(|i| i.bytes.is_empty()) {
        return Err(E::Unsupported("missing source material image bytes"));
    }

    let export::OrdinaryNamedSourceResources {
        mut authored,
        diagnostic,
        materials,
        mut textures,
    } = if nonordinary {
        export::source_nonordinary_named_material_resources(bytes, layered)
    } else {
        export::source_ordinary_named_material_resources(bytes, layered)
    }
    .map_err(E::MaterialEvidence)?;
    // The independently validated layer plan resolves explicit companion bytes
    // using source Video and Texture identities. No source path IO is used.
    for image in images {
        if image.selected_dependency.is_none() {
            continue;
        }
        if dependencies.is_none() {
            return Err(E::Unsupported(
                "missing explicitly selected layer companion",
            ));
        }
        let mut names = BTreeSet::new();
        let mut count = 0usize;
        for t in textures
            .iter_mut()
            .filter(|t| !t.layered && t.video_id == Some(image.video_source_id))
        {
            if !t.content.is_empty() {
                return Err(E::Unsupported(
                    "selected companion would replace embedded texture",
                ));
            }
            let name = t
                .video_name
                .as_ref()
                .ok_or(E::Unsupported("source Video name missing"))?;
            names.insert(name.clone());
            count += 1;
            t.content = image.bytes.clone();
        }
        if count == 0 || names.len() != 1 {
            return Err(E::Unsupported(
                "selected companion source Video identity ambiguous",
            ));
        }
        authored
            .embed_selected_video(image.video_source_id, names.first().unwrap(), &image.bytes)
            .map_err(E::MaterialEvidence)?;
    }
    // One ordinary skinned mesh may contain multiple exact material groups.
    // The verified canonical primitive order, not original polygon index order,
    // determines the emitted face-material slots.
    let [mesh] = diagnostic.scene.meshes() else {
        return Err(E::Unsupported("one layered source mesh required"));
    };
    let [canonical_mesh] = source.scene().meshes.as_slice() else {
        return Err(E::Unsupported("one canonical mesh required"));
    };
    let [groups] = legacy.mesh_materials.as_slice() else {
        return Err(E::Unsupported("one material assignment inventory required"));
    };
    if materials.len() != legacy.materials.len()
        || materials
            .iter()
            .zip(&legacy.materials)
            .any(|(a, b)| a.name != b.name)
        || groups.len() != canonical_mesh.primitives.len()
        || groups.is_empty()
        || mesh.materials().is_empty()
        || mesh.materials().iter().any(|&i| i >= materials.len())
        || mesh.face_material().len() != mesh.faces().len()
    {
        return Err(E::Unsupported(
            "layered source material/primitive inventory mismatch",
        ));
    }
    let slots = mesh
        .materials()
        .iter()
        .copied()
        .enumerate()
        .map(|(i, m)| (m, i))
        .collect::<BTreeMap<_, _>>();
    if slots.len() != mesh.materials().len() {
        return Err(E::Unsupported("duplicate source material slot"));
    }
    let mut expected = BTreeMap::<usize, usize>::new();
    let mut face = 0usize;
    for tri in mesh.triangles().as_chunks::<3>().0 {
        while face < mesh.faces().len()
            && tri[0] >= mesh.faces()[face].begin + mesh.faces()[face].count
        {
            face += 1;
        }
        let f = mesh
            .faces()
            .get(face)
            .ok_or(E::Unsupported("source material face missing"))?;
        if tri.iter().any(|i| *i < f.begin || *i >= f.begin + f.count) {
            return Err(E::Unsupported("source triangle crosses material face"));
        }
        let slot = mesh.face_material()[face] as usize;
        let material = *mesh
            .materials()
            .get(slot)
            .ok_or(E::Unsupported("source material face slot missing"))?;
        *expected.entry(material).or_default() += 1;
    }
    let mut face_material = Vec::new();
    for (&pid, &mat) in canonical_mesh.primitives.iter().zip(groups) {
        let mat = mat.ok_or(E::Unsupported("unassigned layered source primitive"))?;
        let count = source.scene().primitives[pid.index()].triangles.len();
        if expected.remove(&mat) != Some(count) {
            return Err(E::Unsupported(
                "canonical layered material triangle extent mismatch",
            ));
        }
        let slot = *slots
            .get(&mat)
            .ok_or(E::Unsupported("canonical layered material slot missing"))?;
        face_material.extend(std::iter::repeat_n(slot as u32, count));
    }
    if !expected.is_empty() {
        return Err(E::Unsupported("unrepresented source material faces"));
    }
    let mut scene = source.scene().clone();
    if let Some(clips) = replacement_clips {
        if clips.is_empty() {
            return Err(E::Unsupported("empty explicit replacement clip inventory"));
        }
        scene.clips = clips.to_vec();
    }
    let scene = scene
        .validate(&Limits::default())
        .map_err(|_| E::Unsupported("invalid source or replacement clip"))?;
    let mut rest = scene.scene().clone();
    rest.clips.clear();
    let rest = rest
        .validate(&Limits::default())
        .map_err(|_| E::Unsupported("invalid bind snapshot"))?;
    let (mut plan, rows) = if nonordinary {
        plan_skin_export_internal(&rest, preset, true).map_err(E::Plan)?
    } else {
        (
            plan_skin_export(&rest, preset).map_err(E::Plan)?,
            Vec::new(),
        )
    };
    let [planned] = plan.meshes.as_mut_slice() else {
        return Err(E::Unsupported("one canonical mesh required"));
    };
    if planned.corners.len() != mesh.triangles().len() {
        return Err(E::Unsupported("source layered mesh corner extent mismatch"));
    }
    if let Some(frame) = &mut planned.tangent_frame {
        // Source-preserving writer has the independently authenticated
        // effective authored pair. Keep both f64 axes rather than derive
        // the source binormal again from glTF's sign-only representation.
        let uv = mesh
            .uv_sets()
            .first()
            .ok_or(E::Unsupported("missing source tangent UV0"))?;
        let t = uv
            .tangent()
            .ok_or(E::Unsupported("missing authored tangent"))?;
        let b = uv
            .bitangent()
            .ok_or(E::Unsupported("missing authored binormal"))?;
        if uv.name() != frame.uv_name {
            return Err(E::Unsupported("source tangent UV identity changed"));
        }
        frame.tangents.clear();
        frame.binormals.clear();
        for pid in &canonical_mesh.primitives {
            for &c in source.scene().primitives[pid.index()]
                .triangles
                .iter()
                .flatten()
            {
                let c = c as usize;
                frame.tangents.push(
                    *t.indices()
                        .get(c)
                        .and_then(|&i| t.values().get(i as usize))
                        .ok_or(E::Unsupported("missing authored tangent row"))?,
                );
                frame.binormals.push(
                    *b.indices()
                        .get(c)
                        .and_then(|&i| b.values().get(i as usize))
                        .ok_or(E::Unsupported("missing authored binormal row"))?,
                );
            }
        }
        if frame.tangents.len() != planned.corners.len()
            || frame.binormals.len() != planned.corners.len()
        {
            return Err(E::Unsupported("source tangent frame output extent"));
        }
    }
    if let Some(layers) = layers {
        for l in layers.draws.iter().flat_map(|d| &d.layers) {
            if planned
                .uv_sets
                .get(l.uv_index)
                .is_none_or(|u| u.name != l.uv_name)
            {
                return Err(E::Unsupported("source layered UV identity mismatch"));
            }
        }
    }
    if let Some(direct) = direct {
        for v in &legacy.texture_views {
            let uv = planned
                .uv_sets
                .get(usize::from(v.uv_set))
                .ok_or(E::Unsupported("source direct material UV missing"))?;
            let tex = direct
                .textures
                .get(v.texture)
                .ok_or(E::Unsupported("source direct texture identity missing"))?;
            if !tex.uv_name.is_empty() && uv.name != tex.uv_name {
                return Err(E::Unsupported(
                    "source direct material UV identity mismatch",
                ));
            }
        }
    }
    if face_material.len() != planned.corners.len() / 3 {
        return Err(E::Unsupported("layered material face extent"));
    }
    planned.materials = mesh.materials().to_vec();
    planned.face_material = face_material;
    plan.materials = materials;
    plan.textures = textures;
    let curves = if scene.scene().clips.is_empty() {
        None
    } else {
        crate::animated_skin_export::append_prepared_animation(&scene, &mut plan)
            .map_err(E::Plan)?
    };
    let encoded = if nonordinary {
        export::export_with_nonordinary_named_source_material(
            &plan,
            &rows,
            &authored,
            curves.as_deref(),
        )
    } else {
        export::export_with_ordinary_named_source_material(&plan, &authored, curves.as_deref())
    }
    .map_err(E::Codec)?;
    authored
        .verify_named_output(&encoded)
        .map_err(E::MaterialEvidence)?;
    let out = if nonordinary {
        crate::generic_skin_scene::decode_unassociated_nonordinary_skin(&encoded)
    } else {
        crate::generic_skin_scene::decode_generic_skin(&encoded)
    }
    .map_err(E::Source)?;
    if !nonordinary
        && scene
            .scene()
            .primitives
            .iter()
            .any(|p| !p.color_sets.is_empty())
    {
        let (_, observed) =
            crate::generic_skin_scene::decode_generic_skin_scene(&encoded).map_err(E::Source)?;
        let raw_rows = |scene: &ValidatedScene| -> Vec<(String, Vec<[f64; 4]>)> {
            scene
                .scene()
                .primitives
                .iter()
                .filter_map(|p| {
                    p.color_sets.first().map(|c| {
                        (
                            c.name.clone(),
                            p.triangles
                                .iter()
                                .flatten()
                                .map(|&i| c.corners[i as usize])
                                .collect(),
                        )
                    })
                })
                .collect()
        };
        if raw_rows(&scene) != raw_rows(&observed) {
            return Err(E::Unsupported(
                "encoded authored vertex color name or raw corners changed",
            ));
        }
    }
    if !nonordinary {
        let rows = |s: &crate::skin_scene_transfer::SkinSceneTransfer| {
            s.geometry
                .meshes
                .iter()
                .flat_map(|m| &m.primitives)
                .map(|p| p.tangents.clone())
                .collect::<Vec<_>>()
        };
        let original = rows(&dto);
        let actual = rows(&out);
        if original.len() != actual.len()
            || original.iter().zip(&actual).any(|(a, b)| match (a, b) {
                (None, None) => false,
                (Some(a), Some(b)) => {
                    a.len() != b.len()
                        || a.iter()
                            .flatten()
                            .zip(b.iter().flatten())
                            .any(|(x, y)| (x - y).abs() > 1e-10)
                }
                _ => true,
            })
        {
            return Err(E::Unsupported(
                "encoded authored tangent direction/handedness changed",
            ));
        }
    }
    let exported_materials = out
        .legacy_materials
        .as_ref()
        .ok_or(E::Unsupported("encoded source material missing"))?;
    if exported_materials.mesh_materials != legacy.mesh_materials {
        return Err(E::Unsupported(
            "encoded source material primitive assignments changed",
        ));
    }
    // The writer reassigns FBX numeric IDs; the exact authored raw
    // records are already compared. Independently re-read the semantic
    // texture graph, roles, sampler, image bytes, and per-primitive UV binding.
    fn normalize_ids(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(o) => {
                for k in [
                    "video_source_id",
                    "texture_source_id",
                    "source_id",
                    "material_source_id",
                    "selected_dependency",
                ] {
                    o.remove(k);
                }
                for x in o.values_mut() {
                    normalize_ids(x);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    normalize_ids(x);
                }
            }
            _ => {}
        }
    }
    let semantic=|m:&crate::generic_skin_scene::LegacySkinMaterials|->Result<serde_json::Value,SourceMaterialExportError>{
        let mut v=if layered {
            serde_json::to_value(m.layered_resources.as_ref().ok_or(E::Unsupported("encoded layered graph missing"))?)
        }else{
            serde_json::to_value((m.texture_resources.as_ref(),&m.texture_views))
        }.map_err(|_|E::Unsupported("source material graph observation serialization"))?;
        normalize_ids(&mut v);Ok(v)
    };
    let observed_images: &[crate::generic_texture_resources::ImageResource] = if layered {
        &exported_materials
            .layered_resources
            .as_ref()
            .ok_or(E::Unsupported("encoded layered resources missing"))?
            .images
    } else {
        exported_materials
            .texture_resources
            .as_ref()
            .map_or(&[], |r| r.images.as_slice())
    };
    if observed_images
        .iter()
        .any(|i| i.selected_dependency.is_some())
        || semantic(legacy)? != semantic(exported_materials)?
    {
        return Err(E::Unsupported("encoded material sampling graph changed"));
    }
    Ok(encoded)
}
#[cfg(test)]
mod layered_source_export_tests {
    use super::*;
    #[test]
    fn actual_direct_bump_alpha_source_preserves_all_original_roles() {
        let raw = include_bytes!("../tests/fixtures/generic-phong-bump-alpha-skin.fbx");
        let out = encode_ordinary_direct_skin_source_with_dependencies(
            raw,
            None,
            None,
            CanonicalFbxPreset::MetresYUp24DefaultMaterial,
        )
        .unwrap();
        let a = crate::generic_skin_scene::decode_generic_skin(raw)
            .unwrap()
            .legacy_materials
            .unwrap();
        let b = crate::generic_skin_scene::decode_generic_skin(&out)
            .unwrap()
            .legacy_materials
            .unwrap();
        assert_eq!(a.materials[0].bump_scale, 1.);
        assert_eq!(a.texture_views.len(), 5);
        assert!(a.texture_views.iter().any(|v| v.slot == "bumpMap"));
        assert!(a.texture_views.iter().any(|v| v.slot == "alphaMap"));
        for (x, y) in a.texture_views.iter().zip(&b.texture_views) {
            assert_eq!(
                (x.material, x.slot, x.texture, x.uv_set, x.srgb),
                (y.material, y.slot, y.texture, y.uv_set, y.srgb)
            );
        }
    }
    #[test]
    fn actual_direct_phong_roles_keep_exact_source_material_and_uv_graph() {
        let raw = include_bytes!("../tests/fixtures/generic-phong-roles-skin.fbx");
        let out = encode_ordinary_direct_skin_source_with_dependencies(
            raw,
            None,
            None,
            CanonicalFbxPreset::MetresYUp24DefaultMaterial,
        )
        .unwrap();
        let a = crate::generic_skin_scene::decode_generic_skin(raw)
            .unwrap()
            .legacy_materials
            .unwrap();
        let b = crate::generic_skin_scene::decode_generic_skin(&out)
            .unwrap()
            .legacy_materials
            .unwrap();
        assert_eq!(a.texture_views.len(), 4);
        assert_eq!(b.texture_views.len(), 4);
        for (x, y) in a.texture_views.iter().zip(&b.texture_views) {
            assert_eq!(
                (x.material, x.slot, x.texture, x.uv_set, x.srgb),
                (y.material, y.slot, y.texture, y.uv_set, y.srgb)
            );
        }
        let a = a.texture_resources.unwrap();
        let b = b.texture_resources.unwrap();
        assert_eq!(a.images.len(), 1);
        assert_eq!(b.images.len(), 1);
        assert_eq!(a.images[0].bytes, b.images[0].bytes);
    }
    #[test]
    fn actual_layered_external_source_requires_explicit_selection_and_embeds_exact_bytes() {
        use crate::selected_dependencies::{SelectedDependencies, SelectedImage};
        let raw = include_bytes!("../tests/fixtures/generic-layered-external-skin.fbx");
        let png = include_bytes!("../tests/fixtures/generic-textured-skin.png");
        let preset = CanonicalFbxPreset::MetresYUp24DefaultMaterial;
        assert!(encode_ordinary_layered_skin_source(raw, None, preset).is_err());
        let wrong = SelectedDependencies::new(vec![SelectedImage {
            name: "other.png".into(),
            bytes: png.to_vec(),
        }])
        .unwrap();
        assert!(encode_ordinary_layered_skin_source_with_dependencies(
            raw,
            Some(&wrong),
            None,
            preset
        )
        .is_err());
        let invalid = SelectedDependencies::new(vec![SelectedImage {
            name: "authored.png".into(),
            bytes: vec![0; 64],
        }])
        .unwrap();
        assert!(encode_ordinary_layered_skin_source_with_dependencies(
            raw,
            Some(&invalid),
            None,
            preset
        )
        .is_err());
        let selected = SelectedDependencies::new(vec![SelectedImage {
            name: "authored.png".into(),
            bytes: png.to_vec(),
        }])
        .unwrap();
        let out = encode_ordinary_layered_skin_source_with_dependencies(
            raw,
            Some(&selected),
            None,
            preset,
        )
        .unwrap();
        let reopened = crate::generic_skin_scene::decode_generic_skin(&out).unwrap();
        let layers = reopened
            .legacy_materials
            .unwrap()
            .layered_resources
            .unwrap();
        assert_eq!(layers.images.len(), 1);
        assert_eq!(layers.images[0].bytes, png);
        assert!(layers.images[0].selected_dependency.is_none());
        assert_eq!(layers.draws[0].layers.len(), 2);
        // Even a selected altered file cannot overwrite an existing embedded Video.
        let contained = include_bytes!("../tests/fixtures/generic-layered-skin.fbx");
        let a = encode_ordinary_layered_skin_source(contained, None, preset).unwrap();
        let b = encode_ordinary_layered_skin_source_with_dependencies(
            contained,
            Some(&invalid),
            None,
            preset,
        )
        .unwrap();
        assert_eq!(a, b);
    }
    #[test]
    fn actual_full_eight_layer_source_roundtrip_keeps_all_layers() {
        let bytes = include_bytes!("../tests/fixtures/generic-layered-eight-skin.fbx");
        let out = encode_ordinary_layered_skin_source(
            bytes,
            None,
            CanonicalFbxPreset::MetresYUp24DefaultMaterial,
        )
        .unwrap();
        let a = crate::generic_skin_scene::decode_generic_skin(bytes).unwrap();
        let b = crate::generic_skin_scene::decode_generic_skin(&out).unwrap();
        let a = a.legacy_materials.unwrap().layered_resources.unwrap();
        let b = b.legacy_materials.unwrap().layered_resources.unwrap();
        assert_eq!(a.images.len(), 1);
        assert_eq!(b.images.len(), 1);
        assert_eq!(a.draws[0].layers.len(), 8);
        assert_eq!(b.draws[0].layers.len(), 8);
        assert_eq!(a.images[0].bytes, b.images[0].bytes);
    }
    #[test]
    fn actual_two_material_layered_skin_retains_triangle_assignments_and_skin_weights() {
        let bytes = include_bytes!("../tests/fixtures/generic-layered-multimaterial-skin.fbx");
        let out = encode_ordinary_layered_skin_source(
            bytes,
            None,
            CanonicalFbxPreset::MetresYUp24DefaultMaterial,
        )
        .unwrap();
        let a = crate::generic_skin_scene::decode_generic_skin(bytes).unwrap();
        let b = crate::generic_skin_scene::decode_generic_skin(&out).unwrap();
        assert_eq!(a.geometry.meshes[0].primitives.len(), 2);
        assert_eq!(b.geometry.meshes[0].primitives.len(), 2);
        assert_eq!(
            a.legacy_materials.as_ref().unwrap().mesh_materials,
            b.legacy_materials.as_ref().unwrap().mesh_materials
        );
        for (x, y) in a.bindings[0]
            .primitives
            .iter()
            .zip(&b.bindings[0].primitives)
        {
            assert_eq!(x.skin_indices, y.skin_indices);
            assert_eq!(x.skin_weights, y.skin_weights);
        }
    }
    #[test]
    fn actual_ascii_layered_source_roundtrip_retains_semantic_named_material_and_graph() {
        let bytes = include_bytes!("../tests/fixtures/ascii-layered-skin.fbx");
        let out = encode_ordinary_layered_skin_source(
            bytes,
            None,
            CanonicalFbxPreset::MetresYUp24DefaultMaterial,
        )
        .unwrap();
        let a = crate::generic_skin_scene::decode_generic_skin(bytes).unwrap();
        let b = crate::generic_skin_scene::decode_generic_skin(&out).unwrap();
        assert_eq!(a.geometry.meshes[0].primitives[0].uvs.len(), 2);
        assert_eq!(b.geometry.meshes[0].primitives[0].uvs.len(), 2);
        assert_eq!(a.bindings.len(), b.bindings.len());
        if let Some(dir) = std::env::var_os("M2M_QA_LAYERED_EXPORT_OUTPUT") {
            std::fs::write(
                std::path::PathBuf::from(dir).join("ascii-layered-source-roundtrip.fbx"),
                &out,
            )
            .unwrap();
        }
    }
    #[test]
    fn actual_layered_source_roundtrip_retains_raw_named_material_and_graph() {
        let bytes = include_bytes!("../tests/fixtures/generic-layered-skin.fbx");
        let out = encode_ordinary_layered_skin_source(
            bytes,
            None,
            CanonicalFbxPreset::MetresYUp24DefaultMaterial,
        )
        .unwrap();
        let a = crate::generic_skin_scene::decode_generic_skin(bytes).unwrap();
        let b = crate::generic_skin_scene::decode_generic_skin(&out).unwrap();
        assert_eq!(a.geometry.meshes[0].primitives[0].uvs.len(), 2);
        assert_eq!(b.geometry.meshes[0].primitives[0].uvs.len(), 2);
        assert_eq!(a.bindings.len(), b.bindings.len());
        if let Some(dir) = std::env::var_os("M2M_QA_LAYERED_EXPORT_OUTPUT") {
            std::fs::write(
                std::path::PathBuf::from(dir).join("layered-source-roundtrip.fbx"),
                &out,
            )
            .unwrap();
        }
    }
}
pub(crate) fn plan_skin_export_internal(
    v: &ValidatedScene,
    preset: CanonicalFbxPreset,
    nonordinary: bool,
) -> Result<(ExportScene, Vec<export::NonordinarySkinRows>), FlatExportError> {
    let s = v.scene();
    if nonordinary
        && s.bindings
            .iter()
            .any(|b| b.deformation.is_linear_normalized())
    {
        return Err(FlatExportError::Unsupported(
            "mixed ordinary/nonordinary bindings",
        ));
    }
    if s.nodes.len() > 4096 || s.bindings.len() > 4096 || s.meshes.len() > 4096 {
        return Err(FlatExportError::ResourceLimit);
    }
    if s.roots.len() != 1
        || s.skins.is_empty()
        || s.bindings.is_empty()
        || !s.clips.is_empty()
        || !s.materials.is_empty()
        || !s.textures.is_empty()
        || !s.images.is_empty()
        || !s.samplers.is_empty()
    {
        return Err(FlatExportError::Unsupported(
            "unmaterialed static ordinary LBS snapshot only",
        ));
    }
    let mut bone_world: BTreeMap<NodeId, Affine64> = BTreeMap::new();
    for b in &s.bindings {
        let skin = &s.skins[b.skin.index()];
        let BindEvidence::ExplicitWorld {
            mesh_bind_world: _,
            joints,
        } = &b.evidence
        else {
            return Err(FlatExportError::Unsupported(
                "explicit authored world bind required",
            ));
        };
        for (&node, joint) in skin.joints.iter().zip(joints) {
            if bone_world
                .insert(node, joint.bone_bind_world)
                .is_some_and(|prior| prior != joint.bone_bind_world)
            {
                return Err(FlatExportError::Unsupported("ambiguous shared bone bind"));
            }
        }
    }
    let mut bone_ids = BTreeMap::new();
    let mut ancestor_ids = BTreeMap::new();
    let mut names = BTreeSet::new();
    for (i, n) in s.nodes.iter().enumerate() {
        let id = NodeId::new(i as u32);
        if !names.insert(n.name.as_str()) || n.name.is_empty() {
            return Err(FlatExportError::Unsupported("ambiguous source names"));
        }
        if bone_world.contains_key(&id) {
            if n.instance.is_some() {
                return Err(FlatExportError::Unsupported("mesh-bearing joint"));
            }
            bone_ids.insert(id, bone_ids.len());
        } else if n.instance.is_none() {
            ancestor_ids.insert(id, ancestor_ids.len());
        }
    }
    let parent = |p: Option<NodeId>| -> Result<Option<ExportParent>, FlatExportError> {
        match p {
            None => Ok(None),
            Some(id) if bone_ids.contains_key(&id) => Ok(Some(ExportParent::Bone(bone_ids[&id]))),
            Some(id) if ancestor_ids.contains_key(&id) => {
                Ok(Some(ExportParent::Ancestor(ancestor_ids[&id])))
            }
            _ => Err(FlatExportError::Unsupported("parent is not represented")),
        }
    };
    let mut bones = Vec::new();
    let mut ancestors = Vec::new();
    for (i, n) in s.nodes.iter().enumerate() {
        let id = NodeId::new(i as u32);
        if let Some(&world) = bone_world.get(&id) {
            // Current snapshot must contain bind locals (not animated ones).
            // Do not write a sampled playback pose as the default rest.
            if v.world(id)
                .is_none_or(|m| m.max_abs_difference(world) > 1e-6)
            {
                return Err(FlatExportError::Unsupported(
                    "live pose differs from source bind snapshot",
                ));
            }
            bones.push(ExportBone {
                name: n.name.clone(),
                parent: parent(n.parent)?,
                to_parent: checked_transform(n.local)?,
                to_world: export::fbxrs_matrix_to_fbx(&world.0),
            });
        } else if n.instance.is_none() {
            ancestors.push(ExportAncestor {
                name: n.name.clone(),
                local: checked_transform(n.local)?,
                parent: parent(n.parent)?,
            });
        }
    }
    let mut seen = BTreeSet::new();
    let mut mesh_budget = 0usize;
    let mut meshes = Vec::new();
    let mut mode_rows = Vec::new();
    for (node_index, n) in s.nodes.iter().enumerate() {
        let Some(instance) = &n.instance else {
            continue;
        };
        if instance.geometry_to_node != Affine64::IDENTITY
            || instance.morph_weights.is_some()
            || !seen.insert(instance.mesh)
        {
            return Err(FlatExportError::Unsupported(
                "mesh hierarchy/attachment/shared geometry",
            ));
        }
        let bind_id = instance.binding.ok_or(FlatExportError::Unsupported(
            "unskinned mesh in skin-only scope",
        ))?;
        let b = &s.bindings[bind_id.index()];
        let skin = &s.skins[b.skin.index()];
        let BindEvidence::ExplicitWorld {
            mesh_bind_world,
            joints,
        } = &b.evidence
        else {
            return Err(FlatExportError::Unsupported("explicit mesh bind required"));
        };
        let actual_world = v
            .geometry_world(NodeId::new(node_index as u32))
            .ok_or(FlatExportError::Unsupported("missing mesh world"))?;
        if mesh_bind_world.max_abs_difference(actual_world) > 1e-6 {
            return Err(FlatExportError::Unsupported(
                "mesh bind differs from snapshot",
            ));
        }
        let m = &s.meshes[instance.mesh.index()];
        let first_pid = m
            .primitives
            .first()
            .ok_or(FlatExportError::Unsupported("empty primitives"))?;
        if nonordinary && m.primitives.len() != 1 {
            return Err(FlatExportError::Unsupported(
                "multiple nonordinary primitives",
            ));
        }
        let first = &s.primitives[first_pid.index()];
        let mut count = 0usize;
        for &pid in &m.primitives {
            let p = &s.primitives[pid.index()];
            if m.default_morph_weights.is_some()
                || !m.morph_slots.is_empty()
                || !p.morph_targets.is_empty()
                || p.material.is_some()
            {
                return Err(FlatExportError::Unsupported(
                    "unrepresented authored attributes",
                ));
            }
            if p.corner_normals.is_some() != first.corner_normals.is_some()
                || p.uv_sets.len() != first.uv_sets.len()
                || p.uv_sets
                    .iter()
                    .zip(&first.uv_sets)
                    .any(|(a, b)| a.set != b.set || a.name != b.name)
            {
                return Err(FlatExportError::Unsupported(
                    "primitive normal/UV layouts differ",
                ));
            }
            count = count
                .checked_add(
                    p.triangles
                        .len()
                        .checked_mul(3)
                        .ok_or(FlatExportError::ResourceLimit)?,
                )
                .ok_or(FlatExportError::ResourceLimit)?;
        }
        mesh_budget = mesh_budget
            .checked_add(count)
            .filter(|n| *n <= 250_000)
            .ok_or(FlatExportError::ResourceLimit)?;
        let mut color_set = new_export_color_set(first)?;
        let mut tangent_frame = new_export_tangent_frame(first)?;
        if nonordinary && tangent_frame.is_some() {
            return Err(FlatExportError::Unsupported(
                "nonordinary authored tangent frame export",
            ));
        }
        if nonordinary && color_set.is_some() {
            return Err(FlatExportError::Unsupported(
                "nonordinary vertex color export",
            ));
        }
        let mut corners = Vec::with_capacity(count);
        let mut normals = Vec::new();
        let mut uv_sets = first
            .uv_sets
            .iter()
            .map(|u| ExportUvSet {
                name: u.name.clone(),
                uvs: Vec::with_capacity(count),
            })
            .collect::<Vec<_>>();
        let mut uv_names = BTreeSet::new();
        if first
            .uv_sets
            .iter()
            .enumerate()
            .any(|(i, u)| i != usize::from(u.set) || u.name.is_empty() || !uv_names.insert(&u.name))
        {
            return Err(FlatExportError::Unsupported(
                "UV set order or ambiguous name",
            ));
        }
        // Find the actual armature model above each joint chain. All
        // clusters of this ordinary skin must share the same armature.
        let mut armature = None;
        for &joint in &skin.joints {
            let mut j = joint;
            let root = loop {
                let Some(parent) = s.nodes[j.index()].parent else {
                    break None;
                };
                if !bone_ids.contains_key(&parent) {
                    break Some(parent);
                }
                j = parent;
            };
            if armature.is_some_and(|prev| prev != root) {
                return Err(FlatExportError::Unsupported("multiple armature roots"));
            }
            armature = Some(root);
        }
        let edited_armature_bind = (!nonordinary)
            .then_some(armature)
            .flatten()
            .flatten()
            .filter(|id| s.nodes[id.index()].parent.is_some())
            .map(|id| {
                v.world(id)
                    .map(|w| export::fbxrs_matrix_to_fbx(&w.0))
                    .ok_or(FlatExportError::Unsupported("missing armature world bind"))
            })
            .transpose()?;
        let mut clusters = skin
            .joints
            .iter()
            .zip(joints)
            .map(|(id, j)| ExportCluster {
                source_id: None,
                transform_associate_model: None,
                edited_armature_bind,
                bone: bone_ids[id],
                indices: Vec::new(),
                weights: Vec::new(),
                transform: export::fbxrs_matrix_to_fbx(&j.geometry_to_bone.0),
                transform_link: export::fbxrs_matrix_to_fbx(&j.bone_bind_world.0),
            })
            .collect::<Vec<_>>();
        let mut exact_weights = vec![Vec::new(); clusters.len()];
        let mut corner_dq_weights = Vec::new();
        for &pid in &m.primitives {
            let p = &s.primitives[pid.index()];
            let source_colors = color_set_layout(p)?;
            let rows = b
                .influences
                .iter()
                .find(|r| r.primitive == pid)
                .ok_or(FlatExportError::Unsupported("missing influence inventory"))?;
            let blend_weights = match &b.deformation {
                SkinDeformation::BlendedLinearDualQuaternion { weights } => Some(
                    &weights
                        .iter()
                        .find(|w| w.primitive == pid)
                        .ok_or(FlatExportError::Unsupported("missing authored DQ weights"))?
                        .weights,
                ),
                _ => None,
            };
            for tri in &p.triangles {
                for &corner in tri {
                    let c = corner as usize;
                    let cp = p.corner_to_position[c] as usize;
                    let rendered =
                        u32::try_from(corners.len()).map_err(|_| FlatExportError::ResourceLimit)?;
                    push_export_color(&mut color_set, source_colors, c)?;
                    push_export_tangent(&mut tangent_frame, p, c)?;
                    corners.push(f32_values(p.positions[cp])?);
                    if let Some(src) = &p.corner_normals {
                        normals.push(f32_values(src[c])?);
                    }
                    for (u, src) in uv_sets.iter_mut().zip(&p.uv_sets) {
                        u.uvs.push(f32_values(src.corners[c])?);
                    }
                    if let Some(dq) = blend_weights {
                        corner_dq_weights.push(dq[cp]);
                    }
                    for inf in &rows.rows[cp] {
                        let slot = inf.joint_slot as usize;
                        let out = if nonordinary {
                            exact_weights[slot].push(inf.weight);
                            0.
                        } else {
                            let out = inf.weight as f32;
                            if !out.is_finite() || (out == 0. && inf.weight != 0.) {
                                return Err(FlatExportError::Float32Overflow);
                            }
                            out
                        };
                        let cluster = &mut clusters[slot];
                        cluster.indices.push(rendered);
                        cluster.weights.push(out);
                    }
                }
            }
        }
        if nonordinary {
            let kind = match b.deformation {
                SkinDeformation::LinearTotalOne => export::NonordinarySkinKind::TotalOne,
                SkinDeformation::LinearAdditiveOrdered => {
                    export::NonordinarySkinKind::AdditiveOrdered
                }
                SkinDeformation::DualQuaternionNormalized => {
                    export::NonordinarySkinKind::DualQuaternion
                }
                SkinDeformation::BlendedLinearDualQuaternion { .. } => {
                    export::NonordinarySkinKind::Blend { corner_dq_weights }
                }
                SkinDeformation::LinearNormalized => {
                    return Err(FlatExportError::Unsupported(
                        "ordinary binding in nonordinary route",
                    ))
                }
            };
            mode_rows.push(export::NonordinarySkinRows {
                kind,
                weights: exact_weights,
            });
        }
        meshes.push(ExportMesh {
            parent: parent(n.parent)?,
            name: n.name.clone(),
            corners,
            corner_normals: normals,
            color_set,
            tangent_frame,
            uv_sets,
            clusters,
            node_transform: checked_transform(n.local)?,
            materials: vec![],
            face_material: vec![],
        });
    }
    if seen.len() != s.meshes.len() || meshes.is_empty() {
        return Err(FlatExportError::Unsupported("unattached/absent geometry"));
    }
    let source_metadata = match preset {
        CanonicalFbxPreset::MetresYUp24DefaultMaterial => SourceMetadata {
            unit_scale_factor: 100.,
            ..SourceMetadata::reference_defaults()
        },
    };
    Ok((
        ExportScene {
            bones,
            ancestors,
            meshes,
            materials: vec![],
            textures: vec![],
            pose_gaps: vec![],
            clips: vec![],
            source_metadata: Some(source_metadata),
        },
        mode_rows,
    ))
}
pub fn encode_skin_export(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, FlatExportError> {
    export::export(&plan_skin_export(scene, preset)?).map_err(FlatExportError::Codec)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::known_skin_scene::decode_known_bind_scene;
    use m2m_fbx_scene::node_graph::KnownGraphFixture;
    const PRESET: CanonicalFbxPreset = CanonicalFbxPreset::MetresYUp24DefaultMaterial;
    #[test]
    fn actual_edited_source_bind_export() {
        let original = decode_known_bind_scene(KnownGraphFixture::Bind.bytes()).unwrap();
        let mut s = original.scene().clone();
        let shift = Affine64::translation([2., 0., 0.]);
        for n in &mut s.nodes {
            if n.parent.is_none() {
                n.local = shift.compose(n.local);
            }
        }
        for b in &mut s.bindings {
            let BindEvidence::ExplicitWorld {
                mesh_bind_world,
                joints,
            } = &mut b.evidence
            else {
                panic!()
            };
            *mesh_bind_world = shift.compose(*mesh_bind_world);
            for joint in joints {
                joint.bone_bind_world = shift.compose(joint.bone_bind_world);
            }
        }
        let v = s.validate(&Limits::default()).unwrap();
        let plan = plan_skin_export(&v, PRESET).unwrap();
        assert_eq!(plan.bones.len(), 2);
        assert_eq!(plan.ancestors.len(), 1);
        assert_eq!(plan.meshes.len(), 1);
        assert_eq!(plan.meshes[0].clusters[0].weights, vec![1., 0.5]);
        assert_eq!(plan.meshes[0].clusters[1].weights, vec![1., 0.5]);
        let out = encode_skin_export(&v, PRESET).unwrap();
        assert_ne!(out, KnownGraphFixture::Bind.bytes());
        let reload = mesh2motion_rust_fork_desktop_fbx::load(&out).unwrap();
        assert_eq!(reload.bones.len(), 2);
        assert_eq!(reload.meshes.len(), 1);
        assert!(reload.pose_gaps.is_empty());
        if let Some(path) = std::env::var_os("M2M_FBX_SKIN_EXPORT_RECEIPT") {
            std::fs::write(path, out).unwrap();
        }
    }
    #[test]
    fn actual_nested_parent_is_retained_in_new_skin_export() {
        let original = decode_known_bind_scene(KnownGraphFixture::Bind.bytes()).unwrap();
        let mut s = original.scene().clone();
        let shift = Affine64::translation([2., 0., 0.]);
        let parent = NodeId::new(s.nodes.len() as u32);
        for n in &mut s.nodes {
            if n.parent.is_none() {
                n.parent = Some(parent);
            }
        }
        s.nodes.push(Node {
            name: "EditedParent".into(),
            source_id: None,
            parent: None,
            local: shift,
            instance: None,
        });
        s.roots[0].roots = vec![parent];
        for b in &mut s.bindings {
            let BindEvidence::ExplicitWorld {
                mesh_bind_world,
                joints,
            } = &mut b.evidence
            else {
                panic!()
            };
            *mesh_bind_world = shift.compose(*mesh_bind_world);
            for joint in joints {
                joint.bone_bind_world = shift.compose(joint.bone_bind_world);
            }
        }
        let v = s.validate(&Limits::default()).unwrap();
        let plan = plan_skin_export(&v, PRESET).unwrap();
        assert_eq!(plan.ancestors.len(), 2);
        assert!(matches!(
            plan.meshes[0].parent,
            Some(ExportParent::Ancestor(_))
        ));
        let bytes = encode_skin_export(&v, PRESET).unwrap();
        if let Some(path) = std::env::var_os("M2M_FBX_NESTED_EXPORT_RECEIPT") {
            std::fs::write(path, bytes).unwrap();
        }
    }
    #[test]
    fn ordinary_export_refuses_schema4_nonordinary_sources() {
        for bytes in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
        ] {
            let (_, scene) =
                crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene(bytes)
                    .unwrap();
            assert!(matches!(
                encode_skin_export(&scene, PRESET),
                Err(FlatExportError::Unsupported(
                    "nonordinary skin requires an explicit mode-aware FBX writer"
                ))
            ));
        }
    }

    #[test]
    fn source_mode_static_default_material_writer_preserves_rows_and_bind() {
        for (index, bytes) in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
        ]
        .into_iter()
        .enumerate()
        {
            let (source, v) =
                crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene(bytes)
                    .unwrap();
            let (plan, rows) = plan_skin_export_internal(&v, PRESET, true).unwrap();
            assert!(
                plan.meshes
                    .iter()
                    .flat_map(|m| &m.clusters)
                    .all(|c| c.edited_armature_bind.is_none()
                        && c.transform_associate_model.is_none())
            );
            // Source materials are a separate sidecar. This explicitly new
            // default-material export compares geometry/deformation only.
            let encoded = encode_nonordinary_skin_default_material(&v, PRESET).unwrap();
            let (reloaded, _) =
                crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene(&encoded)
                    .unwrap();
            assert_eq!(source.schema_version, 4);
            assert_eq!(reloaded.schema_version, 4);
            assert_eq!(source.bindings.len(), reloaded.bindings.len());
            let near = |a: [f64; 12], b: [f64; 12]| {
                assert!(Affine64(a).max_abs_difference(Affine64(b)) <= 1e-6);
            };
            for (a, b) in source.bindings.iter().zip(&reloaded.bindings) {
                assert_eq!(a.deformation, b.deformation);
                let joint_names = |transfer: &crate::skin_scene_transfer::SkinSceneTransfer,
                                   joints: &[usize]| {
                    joints
                        .iter()
                        .map(|&j| transfer.geometry.nodes[j].name.clone())
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    joint_names(&source, &a.joints),
                    joint_names(&reloaded, &b.joints)
                );
                near(a.mesh_bind_world.unwrap(), b.mesh_bind_world.unwrap());
                assert_eq!(a.inverse_bind.len(), b.inverse_bind.len());
                for (&x, &y) in a.inverse_bind.iter().zip(&b.inverse_bind) {
                    near(x, y);
                }
                for (&x, &y) in a
                    .bone_bind_world
                    .as_ref()
                    .unwrap()
                    .iter()
                    .zip(b.bone_bind_world.as_ref().unwrap())
                {
                    near(x, y);
                }
                assert_eq!(a.primitives.len(), b.primitives.len());
                for (x, y) in a.primitives.iter().zip(&b.primitives) {
                    // New corner-space control-point IDs are allowed; never
                    // change the actual corner's mode, order, or f64 weights.
                    assert_eq!(x.skin_indices, y.skin_indices);
                    assert_eq!(x.skin_weights, y.skin_weights);
                    assert_eq!(x.dq_weights, y.dq_weights);
                }
            }
            assert_eq!(rows.len(), 1);
            let mut rows = rows;
            if index == 0 {
                // A genuinely f64 value on the positive TotalOne row must
                // survive binary encode + independent source acquisition.
                let precise = 0.12345678901234567;
                assert_ne!(precise, precise as f32 as f64);
                rows[0].weights[0][0] = precise;
                let corner = plan.meshes[0].clusters[0].indices[0] as usize;
                let exact_output = export::export_with_nonordinary_skin(&plan, &rows).unwrap();
                let (r, _) = crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene(
                    &exact_output,
                )
                .unwrap();
                let p = &r.bindings[0].primitives[0];
                assert!(p.skin_indices[corner]
                    .iter()
                    .zip(&p.skin_weights[corner])
                    .any(|(&joint, &weight)| joint == 0 && weight.to_bits() == precise.to_bits()));
            }
            rows[0].weights[0][0] = -1.;
            assert!(matches!(
                export::export_with_nonordinary_skin(&plan, &rows),
                Err(export::ExportError::UnsupportedNonordinarySkin { .. })
            ));
            if let Some(dir) = std::env::var_os("M2M_FBX_NONORDINARY_WRITER_RECEIPTS") {
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("nonordinary-static-{index}.fbx")),
                    encoded,
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn actual_nonordinary_material_wrapped_single_axis_arc() {
        use m2m_scene::{
            AnimationClip, Channel, ChannelValue, ClipProvenance, Interpolation, Key, NodeId, Track,
        };
        use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
        let decode = crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
        let q = |axis: usize, degree: f64| {
            let mut out = [0.; 4];
            let angle = degree.to_radians() * 0.5;
            out[axis] = angle.sin();
            out[3] = angle.cos();
            out
        };
        for (index, bytes) in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
        ]
        .into_iter()
        .enumerate()
        {
            let (source, v) = decode(bytes).unwrap();
            let child = v
                .scene()
                .nodes
                .iter()
                .position(|n| n.name == "Child")
                .unwrap();
            for (axis, start, end) in [(0, 170., 190.), (2, -170., -190.), (1, 80., 100.)] {
                let node = NodeId::new(child as u32);
                let mut clip = AnimationClip {
                    name: format!("Continuous axis {axis}"),
                    duration: 1.,
                    provenance: ClipProvenance::Authored,
                    channels: vec![Channel {
                        node,
                        values: ChannelValue::Rotation(Track {
                            interpolation: Interpolation::Linear,
                            keys: vec![
                                Key {
                                    time: 0.,
                                    value: q(axis, start),
                                    in_tangent: None,
                                    out_tangent: None,
                                },
                                Key {
                                    time: 1.,
                                    value: q(axis, end),
                                    in_tangent: None,
                                    out_tangent: None,
                                },
                            ],
                        }),
                    }],
                };
                let bytes_out = encode_nonordinary_skin_source_material(
                    bytes,
                    Some(std::slice::from_ref(&clip)),
                    PRESET,
                )
                .unwrap_or_else(|e| panic!("fixture {index} axis {axis}: {e:?}"));
                let (reloaded, v) = decode(&bytes_out).unwrap();
                assert_eq!(v.scene().clips[0].duration, 1.);
                assert_eq!(
                    source.bindings[0].deformation,
                    reloaded.bindings[0].deformation
                );
                let a = source.legacy_materials.as_ref().unwrap();
                let b = reloaded.legacy_materials.as_ref().unwrap();
                assert_eq!(
                    a.texture_resources.as_ref().unwrap().images[0].bytes,
                    b.texture_resources.as_ref().unwrap().images[0].bytes
                );
                let raw =
                    editor_raw::acquire_unassociated_nonordinary_skin_evidence(&bytes_out).unwrap();
                let child_idx = raw
                    .scene
                    .nodes()
                    .iter()
                    .position(|n| n.name() == "Child")
                    .unwrap();
                for i in 0..=48 {
                    let t = f64::from(i) / 48.;
                    let actual = raw.scene.evaluate(Some(0), t).unwrap().nodes[child_idx]
                        .local_transform
                        .rotation;
                    let want = q(axis, start + (end - start) * t);
                    let dot = actual
                        .iter()
                        .zip(want)
                        .map(|(a, b)| a * b)
                        .sum::<f64>()
                        .abs();
                    assert!(
                        2. * dot.clamp(0., 1.).acos() < 2e-6,
                        "fixture {index} axis {axis} t{t} dot{dot}"
                    );
                }
                if let Some(dir) = std::env::var_os("M2M_FBX_NONORDINARY_WRAP_RECEIPTS") {
                    std::fs::write(
                        std::path::PathBuf::from(dir)
                            .join(format!("nonordinary-wrap-{index}-{axis}.fbx")),
                        bytes_out,
                    )
                    .unwrap();
                }
                // Differing axes are not silently approximated by a new
                // Euler branch. Explicit unsupported verdict remains.
                let ChannelValue::Rotation(track) = &mut clip.channels[0].values else {
                    unreachable!()
                };
                track.keys[1].value = q((axis + 1) % 3, 30.);
                assert!(
                    encode_nonordinary_skin_source_material(bytes, Some(&[clip]), PRESET).is_err()
                );
            }
        }
    }

    #[test]
    fn actual_nonordinary_material_mixed_step_linear_evaluated_subframes() {
        use m2m_scene::{
            AnimationClip, Channel, ChannelValue, ClipProvenance, Interpolation, Key, NodeId, Track,
        };
        use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
        let decode = crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
        // Test both per-property combinations, including STEP quaternion
        // changes around different axes. Linear rotations remain the strict
        // existing single Euler axis valid subset.
        let q = |axis: usize, angle: f64| {
            let mut out = [0.; 4];
            out[axis] = (angle * 0.5).sin();
            out[3] = (angle * 0.5).cos();
            out
        };
        let keys3 = |a, b| {
            vec![
                Key {
                    time: 0.,
                    value: a,
                    in_tangent: None,
                    out_tangent: None,
                },
                Key {
                    time: 0.5,
                    value: b,
                    in_tangent: None,
                    out_tangent: None,
                },
                Key {
                    time: 1.,
                    value: a,
                    in_tangent: None,
                    out_tangent: None,
                },
            ]
        };
        let keys4 = |a, b| {
            vec![
                Key {
                    time: 0.,
                    value: a,
                    in_tangent: None,
                    out_tangent: None,
                },
                Key {
                    time: 0.5,
                    value: b,
                    in_tangent: None,
                    out_tangent: None,
                },
                Key {
                    time: 1.,
                    value: a,
                    in_tangent: None,
                    out_tangent: None,
                },
            ]
        };
        for (index, bytes) in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
        ]
        .into_iter()
        .enumerate()
        {
            let (source, v) = decode(bytes).unwrap();
            let child = v
                .scene()
                .nodes
                .iter()
                .position(|n| n.name == "Child")
                .unwrap();
            let node = NodeId::new(child as u32);
            let start = [0.125, 0.25, 0.5];
            let end = [0.25, 0.125, 0.75];
            for translation_step in [true, false] {
                let (mode_t, mode_r, ra, rb) = if translation_step {
                    (
                        Interpolation::Step,
                        Interpolation::Linear,
                        q(2, 0.),
                        q(2, 0.4),
                    )
                } else {
                    (
                        Interpolation::Linear,
                        Interpolation::Step,
                        q(0, 0.25),
                        q(1, -0.5),
                    )
                };
                let name = if translation_step {
                    "StepTranslation"
                } else {
                    "StepRotation"
                };
                let clips = [AnimationClip {
                    name: name.into(),
                    duration: 1.,
                    provenance: ClipProvenance::Authored,
                    channels: vec![
                        Channel {
                            node,
                            values: ChannelValue::Translation(Track {
                                interpolation: mode_t,
                                keys: keys3(start, end),
                            }),
                        },
                        Channel {
                            node,
                            values: ChannelValue::Rotation(Track {
                                interpolation: mode_r,
                                keys: keys4(ra, rb),
                            }),
                        },
                    ],
                }];
                let out =
                    encode_nonordinary_skin_source_material(bytes, Some(&clips), PRESET).unwrap();
                let (reloaded, canonical) = decode(&out).unwrap();
                let actual = &canonical.scene().clips[0];
                assert_eq!(actual.name, name);
                assert_eq!(actual.duration, 1.);
                assert_eq!(actual.channels.len(), 2);
                for ch in &actual.channels {
                    assert_eq!(canonical.scene().nodes[ch.node.index()].name, "Child");
                    match &ch.values {
                        ChannelValue::Translation(t) => {
                            assert_eq!(t.interpolation, mode_t);
                            assert_eq!(
                                t.keys.iter().map(|k| k.time).collect::<Vec<_>>(),
                                vec![0., 0.5, 1.]
                            );
                        }
                        ChannelValue::Rotation(t) => {
                            assert_eq!(t.interpolation, mode_r);
                            assert_eq!(
                                t.keys.iter().map(|k| k.time).collect::<Vec<_>>(),
                                vec![0., 0.5, 1.]
                            );
                        }
                        _ => panic!("unexpected channel"),
                    }
                }
                let a = source.legacy_materials.as_ref().unwrap();
                let b = reloaded.legacy_materials.as_ref().unwrap();
                assert_eq!(a.mesh_materials, b.mesh_materials);
                assert_eq!(
                    a.texture_resources.as_ref().unwrap().images[0].bytes,
                    b.texture_resources.as_ref().unwrap().images[0].bytes
                );
                for (a, b) in source.bindings.iter().zip(&reloaded.bindings) {
                    assert_eq!(a.deformation, b.deformation);
                    for (a, b) in a.primitives.iter().zip(&b.primitives) {
                        assert_eq!(a.skin_weights, b.skin_weights);
                        assert_eq!(a.skin_indices, b.skin_indices);
                        assert_eq!(a.dq_weights, b.dq_weights);
                    }
                }
                // Independent actual FBX evaluator, including the instant
                // immediately before and at the constant-previous boundary.
                let raw = editor_raw::acquire_unassociated_nonordinary_skin_evidence(&out).unwrap();
                let child = raw
                    .scene
                    .nodes()
                    .iter()
                    .position(|n| n.name() == "Child")
                    .unwrap();
                for time in [0., 0.125, 0.25, 0.499, 0.5, 0.625, 0.75, 0.999, 1.] {
                    let actual =
                        raw.scene.evaluate(Some(0), time).unwrap().nodes[child].local_transform;
                    let fraction = if time <= 0.5 {
                        time * 2.
                    } else {
                        (1. - time) * 2.
                    };
                    let held = (0.5..1.).contains(&time);
                    let pos = if mode_t == Interpolation::Step {
                        if held {
                            end
                        } else {
                            start
                        }
                    } else {
                        std::array::from_fn(|i| start[i] + (end[i] - start[i]) * fraction)
                    };
                    let rot = if mode_r == Interpolation::Step {
                        if held {
                            rb
                        } else {
                            ra
                        }
                    } else {
                        q(2, 0.4 * fraction)
                    };
                    for (a, b) in actual.translation.iter().zip(pos) {
                        assert!(
                            (a - b).abs() < 2e-6,
                            "{index} {name} time {time}: translation {a} != {b}"
                        );
                    }
                    let dot = actual
                        .rotation
                        .iter()
                        .zip(rot)
                        .map(|(a, b)| a * b)
                        .sum::<f64>()
                        .abs();
                    assert!(
                        2. * dot.clamp(0., 1.).acos() < 2e-6,
                        "{index} {name} time {time}: rotation {dot}"
                    );
                }
                if let Some(dir) = std::env::var_os("M2M_FBX_NONORDINARY_MIXED_RECEIPTS") {
                    std::fs::write(
                        std::path::PathBuf::from(dir)
                            .join(format!("nonordinary-mixed-{index}-{name}.fbx")),
                        out,
                    )
                    .unwrap();
                }
            }
        }
    }

    #[test]
    fn actual_nonordinary_source_material_and_animation_roundtrip() {
        use m2m_fbx_scene::node_graph::KnownGraphFixture;
        let reference = crate::known_animation_scene::decode_known_animated_scene(
            KnownGraphFixture::Animated.bytes(),
        )
        .unwrap();
        let authored = &reference.scene().clips[0];
        let ChannelValue::Rotation(rotation) = &authored
            .channels
            .iter()
            .find(|c| {
                reference.scene().nodes[c.node.index()].name == "Child"
                    && matches!(&c.values, ChannelValue::Rotation(_))
            })
            .unwrap()
            .values
        else {
            panic!()
        };
        let mut track = rotation.clone();
        track.keys = vec![
            rotation.keys[0].clone(),
            rotation.keys.last().unwrap().clone(),
        ];
        for (index, bytes) in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
        ]
        .into_iter()
        .enumerate()
        {
            let decode = crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
            let (source, v) = decode(bytes).unwrap();
            let child = v
                .scene()
                .nodes
                .iter()
                .position(|n| n.name == "Child")
                .unwrap();
            let clips = [AnimationClip {
                name: "Edited source endpoints".into(),
                duration: authored.duration,
                provenance: ClipProvenance::Authored,
                channels: vec![Channel {
                    node: NodeId::new(child as u32),
                    values: ChannelValue::Rotation(track.clone()),
                }],
            }];
            for (suffix, replacement) in [("static", None), ("animated", Some(clips.as_slice()))] {
                let encoded =
                    encode_nonordinary_skin_source_material(bytes, replacement, PRESET).unwrap();
                let (reloaded, rv) = decode(&encoded).unwrap();
                assert_eq!(source.schema_version, reloaded.schema_version);
                let a = source.legacy_materials.as_ref().unwrap();
                let b = reloaded.legacy_materials.as_ref().unwrap();
                assert_eq!(a.mesh_materials, b.mesh_materials);
                let (x, y) = (&a.materials[0], &b.materials[0]);
                assert_eq!(x.name, y.name);
                for (u, w) in x
                    .color
                    .iter()
                    .chain(&x.specular)
                    .chain([&x.opacity, &x.shininess, &x.reflectivity, &x.bump_scale])
                    .zip(y.color.iter().chain(&y.specular).chain([
                        &y.opacity,
                        &y.shininess,
                        &y.reflectivity,
                        &y.bump_scale,
                    ]))
                {
                    assert!((u - w).abs() <= 1e-8, "material mismatch {u} vs {w}");
                }
                let a = a.texture_resources.as_ref().unwrap();
                let b = b.texture_resources.as_ref().unwrap();
                assert_eq!(a.images[0].bytes, b.images[0].bytes);
                assert_eq!(a.images[0].sha256, b.images[0].sha256);
                assert_eq!(a.textures[0].uv_name, b.textures[0].uv_name);
                assert_eq!(a.textures[0].wrap, b.textures[0].wrap);
                assert_eq!(a.textures[0].offset, b.textures[0].offset);
                assert_eq!(a.textures[0].repeat, b.textures[0].repeat);
                assert_eq!(a.textures[0].rotation, b.textures[0].rotation);
                assert_eq!(a.bindings[0].slot, b.bindings[0].slot);
                assert_eq!(source.bindings.len(), reloaded.bindings.len());
                for (a, b) in source.bindings.iter().zip(&reloaded.bindings) {
                    assert_eq!(a.deformation, b.deformation);
                    for (p, q) in a.primitives.iter().zip(&b.primitives) {
                        assert_eq!(p.skin_indices, q.skin_indices);
                        assert_eq!(p.skin_weights, q.skin_weights);
                        assert_eq!(p.dq_weights, q.dq_weights);
                    }
                }
                assert_eq!(rv.scene().clips.len(), usize::from(replacement.is_some()));
                if let Some(dir) = std::env::var_os("M2M_FBX_NONORDINARY_SOURCE_MATERIAL_RECEIPTS")
                {
                    std::fs::write(
                        std::path::PathBuf::from(dir)
                            .join(format!("nonordinary-material-{suffix}-{index}.fbx")),
                        encoded,
                    )
                    .unwrap();
                }
            }
            assert!(encode_nonordinary_skin_source_material(bytes, Some(&[]), PRESET).is_err());
        }
        assert!(encode_nonordinary_skin_source_material(
            include_bytes!("../tests/fixtures/generic-textured-skin.fbx"),
            None,
            PRESET
        )
        .is_err());
    }

    #[test]
    fn refuses_animated_local_in_bind_snapshot() {
        let original = decode_known_bind_scene(KnownGraphFixture::Bind.bytes()).unwrap();
        let mut s = original.scene().clone();
        let child = *s.skins[0]
            .joints
            .iter()
            .find(|id| s.nodes[id.index()].name == "Child")
            .unwrap();
        s.nodes[child.index()].local.0[9] += 1.;
        let v = s.validate(&Limits::default()).unwrap();
        assert!(matches!(
            plan_skin_export(&v, PRESET),
            Err(FlatExportError::Unsupported(_))
        ));
    }
}
