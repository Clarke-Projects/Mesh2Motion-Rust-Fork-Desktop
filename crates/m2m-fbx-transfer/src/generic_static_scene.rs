//! Ordinary static source material transfer, paired with the exact bounded
//! geometry diagnostic. No unmaterialed fallback, guessed UV, or path reads.
use crate::{
    generic_skin_scene::{material, resolve_texture_views, LegacySkinMaterials},
    generic_texture_resources, StaticTransfer, TransferError, MAX_INPUT,
};
use m2m_fbx_scene::static_editor::MaterialEvidence;
use serde::Serialize;
use sha2::{Digest, Sha256};
#[derive(Debug, Serialize)]
pub struct GenericStaticSceneTransfer {
    pub schema_version: u32,
    pub geometry: StaticTransfer,
    pub legacy_materials: LegacySkinMaterials,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<crate::animation::ClipTransfer>,
}
pub fn decode_generic_static_material(
    bytes: &[u8],
) -> Result<GenericStaticSceneTransfer, TransferError> {
    decode_generic_static_material_with_dependencies(bytes, None)
}
pub fn decode_generic_static_material_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<GenericStaticSceneTransfer, TransferError> {
    decode_static_material_impl(bytes, dependencies, false, false)
}
/// Native GTK route only: authored static shape defaults and geometry preserved
/// through the native rigging GLB export. Other hosts retain typed refusal.
pub fn decode_native_static_morph_material(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<GenericStaticSceneTransfer, TransferError> {
    decode_static_material_impl(bytes, dependencies, true, false)
}
/// New native Create source retains exact scalar shape animation on static
/// model geometry; any changing source node transform is a typed refusal.
pub fn decode_native_animated_static_morph_material(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<GenericStaticSceneTransfer, TransferError> {
    decode_static_material_impl(bytes, dependencies, true, true)
}
fn decode_static_material_impl(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    allow_morphs: bool,
    animated: bool,
) -> Result<GenericStaticSceneTransfer, TransferError> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let (d, source) = if animated {
        m2m_fbx_scene::static_import::inspect_static_animated_morph_geometry(bytes)
    } else if allow_morphs {
        m2m_fbx_scene::static_import::inspect_static_morph_geometry(bytes)
    } else {
        m2m_fbx_scene::static_import::import_static_material_geometry(bytes)
    }
    .map_err(TransferError::Source)?;
    if allow_morphs {
        let s = source.validated().scene();
        let [m] = s.meshes.as_slice() else {
            return Err(TransferError::Unsupported(
                "native static morph requires one source mesh",
            ));
        };
        if m.morph_slots.is_empty() || s.nodes.iter().filter(|n| n.instance.is_some()).count() != 1
        {
            return Err(TransferError::Unsupported(
                "native static morph requires one source instance with authored shape targets",
            ));
        }
    }
    let clips = if animated {
        use m2m_scene::{AnimationClip, ChannelValue, NodeId};
        let scene = source.validated().scene();
        let mesh_nodes = scene
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.instance.is_some())
            .collect::<Vec<_>>();
        let [(mesh_node, _)] = mesh_nodes.as_slice() else {
            return Err(TransferError::Unsupported(
                "Animated static source needs one mesh instance",
            ));
        };
        let node = NodeId::new(*mesh_node as u32);
        // Any actual varying TRS would alter the world-space skin geometry
        // flattened by Create. Accept only source constant node curves.
        for layer in d.scene.animation_layers() {
            for b in &layer.bindings {
                if !matches!(
                    b.property.as_slice(),
                    b"Lcl Translation" | b"Lcl Rotation" | b"Lcl Scaling"
                ) {
                    continue;
                }
                for &ci in d.scene.animation_values()[b.value].curves.iter().flatten() {
                    let curve = &d.scene.animation_curves()[ci];
                    if curve.keys.windows(2).any(|p| {
                        p[0].value != p[1].value
                            || matches!(p[0].interpolation, fbx_rs::Interpolation::Cubic)
                    }) || curve.pre_extrapolation.mode != fbx_rs::ExtrapolationMode::Constant
                        || curve.post_extrapolation.mode != fbx_rs::ExtrapolationMode::Constant
                    {
                        return Err(TransferError::Unsupported(
                            "Animated static morph source contains varying node transforms",
                        ));
                    }
                }
            }
        }
        let fps = scene
            .source
            .space
            .as_ref()
            .and_then(|s| s.frame_rate)
            .ok_or(TransferError::Invalid("Static source frame rate"))?;
        let source_clips =
            crate::ordinary_animation_source::ordinary_clips_with_morphs(&d, fps, 0, node)?;
        let mut clips = Vec::<AnimationClip>::new();
        for mut clip in source_clips {
            // The raw constant proof is complemented by comparing every actual
            // projected local key to the source static local, including helper nodes.
            let mut retained = Vec::new();
            for c in clip.channels {
                let local = scene
                    .nodes
                    .get(c.node.index())
                    .ok_or(TransferError::Invalid(
                        "Animated static source node identity",
                    ))?
                    .local;
                let trs = crate::skin_scene_transfer::trs(local)?;
                let valid = match &c.values {
                    ChannelValue::MorphWeights(_) => {
                        if c.node != node {
                            return Err(TransferError::Invalid(
                                "Animated static shape target identity",
                            ));
                        }
                        retained.push(c);
                        continue;
                    }
                    ChannelValue::Translation(t) => t.keys.iter().all(|k| {
                        k.value
                            .iter()
                            .zip(trs.translation)
                            .all(|(a, b)| (a - b).abs() < 2e-6)
                    }),
                    ChannelValue::Scale(t) => t.keys.iter().all(|k| {
                        k.value
                            .iter()
                            .zip(trs.scale)
                            .all(|(a, b)| (a - b).abs() < 2e-6)
                    }),
                    ChannelValue::Rotation(t) => t.keys.iter().all(|k| {
                        k.value
                            .iter()
                            .zip(trs.rotation)
                            .all(|(a, b)| (a - b).abs() < 2e-6)
                            || k.value
                                .iter()
                                .zip(trs.rotation)
                                .all(|(a, b)| (a + b).abs() < 2e-6)
                    }),
                };
                if !valid {
                    return Err(TransferError::Unsupported(
                        "Animated static source node pose differs from bind geometry",
                    ));
                }
            }
            if retained.is_empty() {
                return Err(TransferError::Unsupported(
                    "Static source take has no morph channel",
                ));
            }
            clip.channels = retained;
            clips.push(clip);
        }
        let mut canonical = scene.clone();
        canonical.clips = clips;
        let validated = canonical
            .validate(&m2m_scene::Limits::default())
            .map_err(|_| TransferError::Invalid("Animated static source validation"))?;
        crate::animation::project_animations(&validated)
            .map_err(|_| TransferError::Unsupported("Animated static source transfer"))?
    } else {
        vec![]
    };
    let materials = d
        .scene
        .materials()
        .iter()
        .map(material)
        .collect::<Result<Vec<_>, _>>()?;
    if materials.is_empty() && !allow_morphs {
        return Err(TransferError::Unsupported("no authored static material"));
    }
    if allow_morphs && d.scene.textures().iter().any(|t| t.is_layered()) {
        return Err(TransferError::Unsupported(
            "layered FBX morph source not yet qualified",
        ));
    }
    let layered_resources = if d.scene.textures().iter().any(|t| t.is_layered()) {
        Some(crate::layered_editor_transfer::project_layered_editor(
            bytes,
            &d,
            dependencies,
        )?)
    } else {
        None
    };
    let texture_resources = if d.scene.textures().is_empty() || layered_resources.is_some() {
        None
    } else {
        Some(generic_texture_resources::project_with_dependencies(
            &d,
            dependencies,
        )?)
    };
    let mut mesh_materials = Vec::new();
    let mut texture_views = Vec::new();
    let scene = source.validated().scene();
    for provenance in source.mesh_provenance() {
        let MaterialEvidence::SeparatedMaterialBindings(ids) = &provenance.material else {
            return Err(TransferError::Invalid("static material evidence"));
        };
        let mesh = scene
            .meshes
            .get(provenance.mesh.index())
            .ok_or(TransferError::Invalid("static mesh material mapping"))?;
        if mesh.primitives.len() != ids.len() {
            return Err(TransferError::Invalid("static material primitive extent"));
        }
        for (primitive, mat) in mesh.primitives.iter().zip(ids) {
            if let Some(mat) = mat {
                let source_id = d
                    .scene
                    .materials()
                    .get(*mat)
                    .and_then(|m| m.source_id())
                    .ok_or(TransferError::Invalid("static material identity"))?;
                if let Some(resources) = texture_resources.as_ref() {
                    let primitive = scene
                        .primitives
                        .get(primitive.index())
                        .ok_or(TransferError::Invalid("static material primitive"))?;
                    resolve_texture_views(
                        *mat,
                        source_id,
                        &primitive.uv_sets,
                        primitive.corner_tangents.is_some(),
                        resources,
                        &mut texture_views,
                    )?;
                }
            }
        }
        mesh_materials.push(ids.clone());
    }
    let digest = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(GenericStaticSceneTransfer {
        schema_version: if animated { 5 } else { 4 },
        geometry: crate::project_geometry_with_morphs(
            source.validated(),
            digest,
            true,
            false,
            allow_morphs,
        )?,
        legacy_materials: LegacySkinMaterials {
            materials,
            mesh_materials,
            texture_resources,
            texture_views,
            layered_resources,
        },
        clips,
    })
}
#[cfg(test)]
mod tests {
    #[test]
    fn actual_static_corner_colors_match_original_three_and_refuse_alpha() {
        use crate::editor_route::{decode_editor_fbx, editor_error, EditorFbxScene};
        let source = include_bytes!("../tests/fixtures/static-colors.fbx");
        let oracle: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../tests/fixtures/static-colors-three-r187.json"
        ))
        .unwrap();
        let EditorFbxScene::GenericStatic(actual) = decode_editor_fbx(source).unwrap() else {
            panic!("ordinary static")
        };
        assert_eq!(
            actual.geometry.source_sha256,
            oracle["source_sha256"].as_str().unwrap()
        );
        assert_eq!(oracle["revision"], "187");
        let expected = oracle["meshes"][0]["rows"].as_array().unwrap();
        assert_eq!(actual.geometry.meshes[0].primitives.len(), 2);
        for (i, p) in actual.geometry.meshes[0].primitives.iter().enumerate() {
            let material = actual.legacy_materials.mesh_materials[0][i].unwrap();
            assert_eq!(
                actual.legacy_materials.materials[material].name,
                oracle["meshes"][0]["materials"][i]["name"]
                    .as_str()
                    .unwrap()
            );
            let colors = p.colors.as_ref().unwrap();
            assert_eq!(colors.len(), 3);
            for (j, (pos, col)) in p.positions.iter().zip(colors).enumerate() {
                let expected = expected[i * 3 + j].as_array().unwrap();
                for (a, e) in pos.iter().chain(col).zip(expected) {
                    assert!(
                        (a - e.as_f64().unwrap()).abs() < 2e-7,
                        "row {i}/{j}: {a} versus {e}"
                    );
                }
            }
        }
        let (_, canonical) =
            m2m_fbx_scene::static_import::import_static_material_geometry(source).unwrap();
        for p in &canonical.validated().scene().primitives {
            assert_eq!(p.color_sets.len(), 1);
            assert_eq!(p.color_sets[0].color_space, m2m_scene::ColorSpace::Srgb);
            assert!(p.color_sets[0].corners.iter().all(|v| v[3] == 1.));
        }
        let error = decode_editor_fbx(include_bytes!("../tests/fixtures/static-colors-alpha.fbx"))
            .unwrap_err();
        assert!(editor_error(&error).contains("NonopaqueOrOutOfRangeVertexColor"));
    }

    #[test]
    fn actual_static_textured_two_materials() {
        let source = include_bytes!("../tests/fixtures/generic-static-textured.fbx");
        let texture = include_bytes!("../tests/fixtures/generic-static-textured.png");
        let expected = include_bytes!("../tests/fixtures/generic-static-textured.json");
        let actual = super::decode_generic_static_material(source).unwrap();
        let matrix = &actual.legacy_materials.mesh_materials;
        assert_eq!(matrix.len(), 1);
        assert_eq!(matrix[0].len(), 2);
        assert_eq!(actual.geometry.meshes[0].primitives.len(), 2);
        assert_eq!(actual.legacy_materials.materials.len(), 2);
        let view = &actual.legacy_materials.texture_views;
        assert_eq!(view.len(), 1);
        assert_eq!(
            (view[0].slot, view[0].uv_set, view[0].srgb),
            ("map", 0, true)
        );
        let res = actual.legacy_materials.texture_resources.as_ref().unwrap();
        assert_eq!(res.images[0].bytes, texture);
        assert_eq!(res.images[0].dimensions, [2, 2]);
        assert!(matches!(
            crate::editor_route::decode_editor_fbx(source).unwrap(),
            crate::editor_route::EditorFbxScene::GenericStatic(_)
        ));
        assert_eq!(
            serde_json::to_value(&actual).unwrap(),
            serde_json::from_slice::<serde_json::Value>(expected).unwrap()
        );
    }
}
#[cfg(test)]
mod external_tests {
    use super::*;
    use crate::selected_dependencies::{SelectedDependencies, SelectedImage};
    #[test]
    fn actual_external_texture_requires_explicit_bytes_and_source_match() {
        let source = include_bytes!("../tests/fixtures/generic-static-external.fbx");
        let image = include_bytes!("../tests/fixtures/external-authored.png");
        let expected = include_bytes!("../tests/fixtures/generic-static-external.json");
        assert!(matches!(
            decode_generic_static_material(source),
            Err(TransferError::Unsupported(
                "external texture requires explicit local dependency selection"
            ))
        ));
        let deps = SelectedDependencies::new(vec![SelectedImage {
            name: "external-authored.png".into(),
            bytes: image.to_vec(),
        }])
        .unwrap();
        let result = decode_generic_static_material_with_dependencies(source, Some(&deps)).unwrap();
        let resources = result.legacy_materials.texture_resources.as_ref().unwrap();
        assert_eq!(resources.images.len(), 1);
        assert_eq!(resources.images[0].bytes, image);
        assert_eq!(resources.images[0].dimensions, [2, 2]);
        assert_eq!(
            resources.images[0].selected_dependency.as_deref(),
            Some("external-authored.png")
        );
        let wrong = SelectedDependencies::new(vec![SelectedImage {
            name: "other.png".into(),
            bytes: vec![0],
        }])
        .unwrap();
        assert!(matches!(
            decode_generic_static_material_with_dependencies(source, Some(&wrong)),
            Err(TransferError::Unsupported(
                "selected external texture missing"
            ))
        ));
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::from_slice::<serde_json::Value>(expected).unwrap()
        );
        let ambiguous = SelectedDependencies::new(vec![
            SelectedImage {
                name: "one/external-authored.png".into(),
                bytes: image.to_vec(),
            },
            SelectedImage {
                name: "two/external-authored.png".into(),
                bytes: image.to_vec(),
            },
        ])
        .unwrap();
        assert!(matches!(
            decode_generic_static_material_with_dependencies(source, Some(&ambiguous)),
            Err(TransferError::Unsupported(
                "ambiguous selected external texture"
            ))
        ));
    }
}
