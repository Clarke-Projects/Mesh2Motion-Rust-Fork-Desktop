use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets,
    display_adjustment::{load_display, DisplayAdjustment},
    display_export::export,
    import_scene::ImportedModel,
    remix_core::PrivateClip,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::path::Path;
#[test]
fn all_nine_bundled_rigs_export_actual_textured_model_and_compare_display() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    for entry in &assets.catalog.entries {
        let model = std::fs::read(assets.path(&entry.model_file).unwrap()).unwrap();
        let clip = entry.animations.first().unwrap();
        let source = std::fs::read(assets.path(&clip.file).unwrap()).unwrap();
        let adjust = DisplayAdjustment {
            source_id: clip.file.clone(),
            variant_id: None,
            tracking_bone: entry.position_tracking_bone_name.clone(),
            arm_warp: 0.,
            pelvis_scale: 1.,
        };
        let displayed = load_display(&model, &source, &adjust).unwrap();
        let result = export(
            &model,
            entry.skeleton_type.key(),
            &[(clip.name.clone(), source, adjust)],
        )
        .unwrap_or_else(|e| panic!("{}: {e}", entry.rig_display_name));
        let before = m2m_glb::parse_glb(&model).unwrap();
        let after = m2m_glb::parse_glb(&result).unwrap();
        for key in [
            "meshes",
            "materials",
            "textures",
            "images",
            "skins",
            "nodes",
            "scenes",
            "scene",
        ] {
            assert_eq!(
                before.json()[key],
                after.json()[key],
                "{} {key}",
                entry.rig_display_name
            );
        }
        let json = m2m_ui_gtk4::full_glb_export::gltf_json(&result).unwrap();
        let recovered = m2m_ui_gtk4::gltf_ingress::contain(&json, &Default::default()).unwrap();
        let recovered_model = m2m_glb::parse_glb(&recovered).unwrap();
        assert_eq!(
            recovered_model.json(),
            after.json(),
            "glTF roundtrip JSON changes"
        );
        let restored = SkinnedRig::load_bytes(&recovered, Some(&recovered)).unwrap();
        assert_eq!(restored.joint_names, displayed.joint_names);
        assert_eq!(restored.vertices.len(), displayed.vertices.len());
        assert_eq!(restored.indices, displayed.indices);
        for at in [0., displayed.duration() / 2., displayed.duration()] {
            let a = restored.skin_matrices(at);
            let b = displayed.skin_matrices(at);
            assert_eq!(a, b, "{} pose {at}", entry.rig_display_name);
        }
        let packed = PrivateClip::new(&result).unwrap();
        let data = ImportedModel::open(packed.path()).unwrap();
        assert_eq!(data.stats.animations, 1);
        assert!(data.stats.triangles > 0);
        println!(
            "{}: {} vertices, {} joints, actual pose parity",
            entry.rig_display_name,
            restored.vertices.len(),
            restored.joint_names.len()
        );
    }
}
fn corrected_bow_variations(
    root: &Path,
    explicit_catalog: Option<m2m_rig_catalog::Catalog>,
) -> Vec<String> {
    let mut assets = Assets::open(root).unwrap();
    // The local native runtime embeds its curated catalog. The two
    // historical-catalog tests retain their separate, exact inventory.
    if let Some(catalog) = explicit_catalog {
        assets.catalog = catalog;
    }
    let entry = assets.rig(SkeletonType::Human);
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let clip = clips.iter().find(|c| c.id == "Bow").unwrap();
    let source = std::fs::read(&clip.file).unwrap();
    let mut matched = Vec::new();
    for v in entry.model_variations.iter().filter(|v| {
        v.name.to_lowercase().contains("female") || v.name.to_lowercase().contains("sintel")
    }) {
        let model = std::fs::read(assets.path(&v.model_file).unwrap()).unwrap();
        let adjust = DisplayAdjustment {
            source_id: clip.animation.file.clone(),
            variant_id: Some(v.name.clone()),
            tracking_bone: entry.position_tracking_bone_name.clone(),
            arm_warp: v.expand_arms,
            pelvis_scale: v.pelvis_position_scale,
        };
        let display = load_display(&model, &source, &adjust).unwrap();
        let result = export(
            &model,
            entry.skeleton_type.key(),
            &[(clip.id.clone(), source.clone(), adjust)],
        )
        .unwrap();
        let restored = SkinnedRig::load_bytes(&result, Some(&result)).unwrap();
        assert_eq!(restored.skin_matrices(2.6), display.skin_matrices(2.6));
        matched.push(v.name.clone());
    }
    matched.sort();
    matched
}

fn assert_catalog_source(root: &Path, expected: &str) {
    use sha2::{Digest, Sha256};
    let raw = std::fs::read(root.join("assets/manifest.json")).unwrap();
    let actual: String = Sha256::digest(raw)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(actual, expected, "exact manifest source identity");
}

#[test]
fn public_female_corrected_tracks_survive_full_export() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    assert_catalog_source(
        &root,
        "1fc37bce9a04d069e47196a96328ed7251886f9cf67e3c7d842c46614843b253",
    );
    assert_eq!(
        corrected_bow_variations(&root, Some(m2m_rig_catalog::bundled_catalog().unwrap())),
        ["mannequin-female"]
    );
}

#[test]
fn curated_female_and_sintel_tracks_survive_full_export() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    assert_catalog_source(
        &root,
        "1fc37bce9a04d069e47196a96328ed7251886f9cf67e3c7d842c46614843b253",
    );
    assert_eq!(
        corrected_bow_variations(&root, None),
        ["mannequin-female", "sintel"]
    );
}

#[test]
fn curated_humanoids_keep_actual_model_textures_and_playback_pose_on_private_export() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let entry = assets.rig(SkeletonType::Human);
    let clip = entry.animations.iter().find(|c| c.name == "Bow").unwrap();
    let source = std::fs::read(assets.path(&clip.file).unwrap()).unwrap();
    assert_eq!(entry.model_variations.len(), 5);
    for v in &entry.model_variations {
        let model = std::fs::read(assets.path(&v.model_file).unwrap()).unwrap();
        let adjustment = DisplayAdjustment {
            source_id: clip.file.clone(),
            variant_id: Some(v.name.clone()),
            tracking_bone: entry.position_tracking_bone_name.clone(),
            arm_warp: v.expand_arms,
            pelvis_scale: v.pelvis_position_scale,
        };
        let displayed = load_display(&model, &source, &adjustment).unwrap();
        let result = export(
            &model,
            entry.skeleton_type.key(),
            &[(clip.name.clone(), source.clone(), adjustment)],
        )
        .unwrap_or_else(|e| panic!("{}: {e}", v.name));
        let before = m2m_glb::parse_glb(&model).unwrap();
        let after = m2m_glb::parse_glb(&result).unwrap();
        for key in [
            "meshes",
            "materials",
            "textures",
            "images",
            "skins",
            "nodes",
            "scenes",
            "scene",
        ] {
            assert_eq!(before.json()[key], after.json()[key], "{} {key}", v.name);
        }
        let restored = SkinnedRig::load_bytes(&result, Some(&result)).unwrap();
        assert_eq!(restored.joint_names, displayed.joint_names, "{}", v.name);
        for at in [0., displayed.duration() / 2., displayed.duration()] {
            assert_eq!(
                restored.skin_matrices(at),
                displayed.skin_matrices(at),
                "{} at {at}",
                v.name
            );
        }
    }
}

#[test]
fn exact_bundled_variant_projection_never_silently_drops_imported_unknown_joints() {
    use m2m_ui_gtk4::display_export::export_mixed;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let entry = assets.rig(SkeletonType::Human);
    let zombie = entry
        .model_variations
        .iter()
        .find(|v| v.name == "zombie")
        .unwrap();
    let clip = entry.animations.iter().find(|c| c.name == "Bow").unwrap();
    let model = std::fs::read(assets.path(&zombie.model_file).unwrap()).unwrap();
    let source = std::fs::read(assets.path(&clip.file).unwrap()).unwrap();
    let adjustment = DisplayAdjustment {
        source_id: clip.file.clone(),
        variant_id: Some(zombie.name.clone()),
        tracking_bone: entry.position_tracking_bone_name.clone(),
        arm_warp: zombie.expand_arms,
        pelvis_scale: zombie.pelvis_position_scale,
    };
    let preview = load_display(&model, &source, &adjustment).unwrap();
    let unknown_count = preview
        .animation
        .as_ref()
        .unwrap()
        .tracks
        .keys()
        .filter(|name| !preview.joint_names.contains(name))
        .count();
    assert_eq!(preview.joint_count(), 42);
    assert!(unknown_count > 0);
    let result = export_mixed(
        &model,
        "human",
        &[("Bow".into(), source.clone(), Some(adjustment.clone()))],
    )
    .unwrap();
    let recovered = SkinnedRig::load_bytes(&result, Some(&result)).unwrap();
    assert!(recovered
        .animation
        .as_ref()
        .unwrap()
        .tracks
        .keys()
        .all(|n| recovered.joint_names.contains(n)));
    for at in [0., preview.duration() / 2., preview.duration()] {
        assert_eq!(recovered.skin_matrices(at), preview.skin_matrices(at));
    }

    let refusal =
        |candidate_model: &[u8], candidate_source: &[u8], adjustment: Option<DisplayAdjustment>| {
            let err = export_mixed(
                candidate_model,
                "human",
                &[("Bow".into(), candidate_source.to_vec(), adjustment)],
            )
            .unwrap_err();
            assert!(err.contains("Display track names unknown joint:"), "{err}");
        };
    refusal(&model, &source, None); // Imported/author source.
    let mut canonical = adjustment.clone();
    canonical.variant_id = None;
    refusal(&model, &source, Some(canonical));
    let mut unknown = adjustment.clone();
    unknown.variant_id = Some("unverified".into());
    refusal(&model, &source, Some(unknown));
    let mut false_path = adjustment.clone();
    false_path.source_id = entry
        .animations
        .iter()
        .find(|c| c.file != clip.file)
        .unwrap()
        .file
        .clone();
    refusal(&model, &source, Some(false_path));

    // Mutate only harmless JSON metadata, leaving valid geometry and channels:
    // a known-looking source path or variant ID must not authorize projection.
    fn alter_generator(original: &[u8]) -> Vec<u8> {
        let parsed = m2m_glb::parse_glb(original).unwrap();
        let generator = parsed.json()["asset"]["generator"].as_str().unwrap();
        let offset = original
            .windows(generator.len())
            .position(|w| w == generator.as_bytes())
            .unwrap();
        let mut changed = original.to_vec();
        changed[offset] = if changed[offset] == b'X' { b'Y' } else { b'X' };
        assert!(m2m_glb::parse_glb(&changed).is_ok());
        changed
    }
    refusal(&alter_generator(&model), &source, Some(adjustment.clone()));
    refusal(&model, &alter_generator(&source), Some(adjustment));
}

#[test]
#[ignore = "requires explicit authorized local original full asset catalog"]
fn bow_female_and_sintel_corrected_tracks_survive_full_export() {
    let root = std::env::var_os("M2M_PRIVATE_MODEL_STATIC_ROOT")
        .map(std::path::PathBuf::from)
        .expect("supply the authorized local original full asset catalog");
    assert_catalog_source(
        &root,
        "8923c433cc1aab1161e5fd6e62205144ace5e31af4213bd50c45dc28d98efa84",
    );
    let settings_path = std::env::var_os("M2M_PRIVATE_CATALOG_SETTINGS")
        .map(std::path::PathBuf::from)
        .expect("supply the hash-pinned original local catalog settings");
    let settings = std::fs::read_to_string(settings_path).unwrap();
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(settings.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hash,
        "feda6165980a146d84e9b9ebd3209794f9fb53f3964195813ace3b83ee7743d5"
    );
    let manifest = std::fs::read_to_string(root.join("assets/manifest.json")).unwrap();
    let catalog = m2m_rig_catalog::build_catalog(&settings, &manifest).unwrap();
    assert_eq!(
        corrected_bow_variations(&root, Some(catalog)),
        [
            "mannequin-female",
            "psx-17-female-police",
            "psx-28-female-hm",
            "psx-31-female",
            "psx-female-08",
            "psx-female-09",
            "sintel"
        ]
    );
}

#[test]
fn normal_rust_fbx_export_observes_native_textured_animated_model() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let entry = assets.rig(SkeletonType::Human);
    let model = std::fs::read(assets.path("assets/human/variations/base.glb").unwrap()).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let source = std::fs::read(&clip.file).unwrap();
    let adjust = DisplayAdjustment {
        source_id: clip.animation.file.clone(),
        variant_id: None,
        tracking_bone: entry.position_tracking_bone_name.clone(),
        arm_warp: 0.,
        pelvis_scale: 1.,
    };
    let glb = export(
        &model,
        entry.skeleton_type.key(),
        &[(clip.id, source, adjust)],
    )
    .unwrap();
    let fbx = m2m_ui_gtk4::fbx_export::encode(&glb, "unity").unwrap();
    if let Some(path) = std::env::var_os("M2M_FBX_EXPORT_ORACLE_DIR") {
        std::fs::write(std::path::Path::new(&path).join("native-model.fbx"), &fbx).unwrap();
        std::fs::write(std::path::Path::new(&path).join("native-model.glb"), &glb).unwrap();
    }
    let imported = m2m_fbx_transfer::editor_route::decode_editor_fbx(&fbx).unwrap();
    assert!(matches!(
        imported,
        m2m_fbx_transfer::editor_route::EditorFbxScene::Skin(_)
    ));
}

#[test]
fn actual_imported_animation_matches_selected_model_and_reexports_without_double_warp() {
    use m2m_ui_gtk4::animation_ingress::load;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let entry = assets.rig(SkeletonType::Human);
    let model = std::fs::read(assets.path("assets/human/variations/base.glb").unwrap()).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let source = std::fs::read(&clip.file).unwrap();
    let adjust = DisplayAdjustment {
        source_id: clip.animation.file.clone(),
        variant_id: None,
        tracking_bone: entry.position_tracking_bone_name.clone(),
        arm_warp: 0.,
        pelvis_scale: 1.,
    };
    let display = load_display(&model, &source, &adjust).unwrap();
    let full = export(
        &model,
        entry.skeleton_type.key(),
        &[(clip.id, source, adjust)],
    )
    .unwrap();
    let fixture = PrivateClip::new(&full).unwrap();
    let imported = load(
        &[fixture.path().to_path_buf()],
        &model,
        entry.skeleton_type.key(),
    )
    .unwrap();
    assert_eq!(imported.len(), 1);
    let imported_bytes = std::fs::read(&imported[0].clip.file).unwrap();
    let playback = SkinnedRig::load_bytes(&model, Some(&imported_bytes)).unwrap();
    assert_eq!(playback.skin_matrices(2.6), display.skin_matrices(2.6));
    let again = m2m_ui_gtk4::display_export::export_mixed(
        &model,
        entry.skeleton_type.key(),
        &[("Imported Bow".into(), imported_bytes.clone(), None)],
    )
    .unwrap();
    let twice = SkinnedRig::load_bytes(&again, Some(&again)).unwrap();
    assert_eq!(twice.skin_matrices(2.6), display.skin_matrices(2.6));
    // Explicit skeleton-only source contains the entire independently checked
    // rest graph, not an arbitrary matching channel name subset.
    let skeleton = PrivateClip::new(&imported_bytes).unwrap();
    assert!(load(
        &[skeleton.path().to_path_buf()],
        &model,
        entry.skeleton_type.key()
    )
    .is_ok());
    let fox = std::fs::read(
        assets
            .path(&assets.rig(SkeletonType::Fox).model_file)
            .unwrap(),
    )
    .unwrap();
    assert!(load(&[fixture.path().to_path_buf()], &fox, "fox").is_err());
    let folder = fixture.path().parent().unwrap();
    let json = folder.join("roundtrip.gltf");
    m2m_ui_gtk4::full_glb_export::write_selected(&json, &full).unwrap();
    let imported_gltf = load(
        std::slice::from_ref(&json),
        &model,
        entry.skeleton_type.key(),
    )
    .unwrap();
    assert_eq!(
        imported_gltf[0].clip.animation.duration,
        imported[0].clip.animation.duration
    );
    std::fs::remove_file(json).unwrap();
    let fbx = folder.join("roundtrip.fbx");
    m2m_ui_gtk4::full_glb_export::write_selected_with_preset(&fbx, &full, Some("unity")).unwrap();
    let from_fbx = load(
        std::slice::from_ref(&fbx),
        &model,
        entry.skeleton_type.key(),
    )
    .unwrap();
    assert_eq!(from_fbx.len(), 1);
    assert!((from_fbx[0].clip.animation.duration - display.duration() as f64).abs() < 1e-5);
    std::fs::remove_file(fbx).unwrap();
}

#[test]
fn splitface_source_material_survives_normal_full_glb_and_gltf_roundtrip() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let human = assets.rig(SkeletonType::Human);
    let split = human
        .model_variations
        .iter()
        .find(|v| v.name == "mannequin-split-face")
        .unwrap();
    let model = std::fs::read(assets.path(&split.model_file).unwrap()).unwrap();
    let clip = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap()
        .into_iter()
        .find(|c| c.id == "Bow")
        .unwrap();
    let source = std::fs::read(&clip.file).unwrap();
    let adjust = DisplayAdjustment {
        source_id: clip.animation.file.clone(),
        variant_id: Some(split.name.clone()),
        tracking_bone: human.position_tracking_bone_name.clone(),
        arm_warp: split.expand_arms,
        pelvis_scale: split.pelvis_position_scale,
    };
    let displayed = load_display(&model, &source, &adjust).unwrap();
    let result = export(&model, "human", &[(clip.id, source, adjust)]).unwrap();
    let before = m2m_glb::parse_glb(&model).unwrap();
    let after = m2m_glb::parse_glb(&result).unwrap();
    for key in [
        "meshes",
        "materials",
        "textures",
        "images",
        "skins",
        "nodes",
        "scenes",
        "scene",
    ] {
        assert_eq!(before.json()[key], after.json()[key], "source graph {key}");
    }
    let json = m2m_ui_gtk4::full_glb_export::gltf_json(&result).unwrap();
    let recovered = m2m_ui_gtk4::gltf_ingress::contain(&json, &Default::default()).unwrap();
    for bytes in [&result, &recovered] {
        let restored = SkinnedRig::load_bytes(bytes, Some(bytes)).unwrap();
        let material = restored.material.base_color_texture.as_ref().unwrap();
        let original = displayed.material.base_color_texture.as_ref().unwrap();
        assert_eq!(material.rgba, original.rgba);
        assert_eq!(restored.indices, displayed.indices);
        assert_eq!(restored.vertices.len(), displayed.vertices.len());
        for (a, b) in restored.vertices.iter().zip(&displayed.vertices) {
            assert_eq!(a.tex_coord, b.tex_coord);
        }
        for time in [0., 1.4, 2.6, displayed.duration()] {
            assert_eq!(restored.skin_matrices(time), displayed.skin_matrices(time));
        }
    }
}
