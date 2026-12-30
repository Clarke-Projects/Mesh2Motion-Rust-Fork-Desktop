use m2m_rig_catalog::SkeletonType;
use m2m_ui_gtk4::{
    catalog::Assets, import_scene::ImportedModel, remix_core::PrivateClip, rigging::RiggingDraft,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::path::Path;
#[test]
fn actual_fbx_geometry_fits_binds_and_reloads_rigged_glb() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let imported = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    assert_eq!(imported.stats.skins, 0);
    assert!(imported.stats.triangles > 0);
    let mut draft = RiggingDraft::prepare(&assets, imported, SkeletonType::Human).unwrap();
    assert!(!draft.bound);
    assert!(draft.export_geometry_skin().is_err());
    draft.bind().unwrap();
    assert!(draft.bound);
    for vertex in &draft.preview.vertices {
        assert!((vertex.weights.iter().sum::<f32>() - 1.).abs() < 1e-5);
        assert!(vertex
            .joints
            .iter()
            .all(|i| usize::from(*i) < draft.preview.joint_names.len()));
    }
    let bytes = draft.export_geometry_skin().unwrap();
    let file = PrivateClip::new(&bytes).unwrap();
    let imported = ImportedModel::open(file.path()).unwrap();
    assert_eq!(imported.stats.skins, 1);
    assert_eq!(imported.stats.bones, draft.preview.joint_names.len());
    let actual = SkinnedRig::load(file.path(), None).unwrap();
    assert_eq!(actual.vertices.len(), draft.preview.vertices.len());
    assert_eq!(actual.joint_count(), draft.preview.joint_count());
}

#[test]
fn create_model_alignment_preserves_source_geometry_and_exports_same_working_pose() {
    use m2m_ui_gtk4::rigging::ModelTransform;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    let initial = draft.preview.vertices.clone();
    let source_mesh = draft.mesh.clone();
    let bones = draft.preview.skin_matrices(0.);
    draft.transform_model(ModelTransform::RotateX).unwrap();
    assert_eq!(draft.preview.skin_matrices(0.), bones);
    for (v, b) in draft.preview.vertices.iter().zip(&initial) {
        assert_eq!(v.position, [b.position[0], -b.position[2], b.position[1]]);
        assert_eq!(v.normal, [b.normal[0], -b.normal[2], b.normal[1]]);
        if b.tangent[3] != 0. {
            assert_eq!(
                v.tangent,
                [b.tangent[0], -b.tangent[2], b.tangent[1], b.tangent[3]]
            );
        }
        assert_eq!(v.tex_coord, b.tex_coord);
        assert_eq!(v.pbr_uv, b.pbr_uv);
    }
    draft
        .transform_model(ModelTransform::Translate([0.3, 1.2, -0.4]))
        .unwrap();
    draft.transform_model(ModelTransform::AlignFloor).unwrap();
    assert_eq!(draft.model_position, [0.3, 0., -0.4]);
    assert!(draft.model_bounds()[0][1].abs() < 1e-9);
    assert_eq!(draft.preview.skin_matrices(0.), bones);
    let reset = draft.clone();
    draft.transform_model(ModelTransform::Reset).unwrap();
    assert_eq!(draft.mesh.positions, source_mesh.positions);
    assert_eq!(draft.mesh.normals, source_mesh.normals);
    for (v, b) in draft.preview.vertices.iter().zip(&initial) {
        assert_eq!(v.position, b.position);
        assert_eq!(v.normal, b.normal);
        assert_eq!(v.tangent, b.tangent);
    }
    let mut draft = reset
        .refit_with_scale(&assets, SkeletonType::Human, Some(1.0))
        .unwrap();
    assert_eq!(draft.fitted_scale, 1.0);
    assert_eq!(draft.model_position, [0.3, 0., -0.4]);
    assert!(draft.model_bounds()[0][1].abs() < 1e-9);
    draft.bind().unwrap();
    let full = draft.export_full_skin().unwrap();
    let rig = SkinnedRig::load_bytes(&full, None).unwrap();
    assert_eq!(rig.vertices.len(), draft.preview.vertices.len());
    for (v, b) in rig.vertices.iter().zip(&draft.preview.vertices) {
        assert_eq!(v.position, b.position);
        assert_eq!(v.normal, b.normal);
    }
    assert!(draft.transform_model(ModelTransform::RotateY).is_err());
}

#[test]
fn create_staged_edit_uses_actual_rig_mirror_history_and_bind_export() {
    use m2m_ui_gtk4::rigging_edit::EditMode;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    let l = draft
        .preview
        .joint_names
        .iter()
        .position(|v| v == "upperarm_l")
        .unwrap();
    let r = draft
        .preview
        .joint_names
        .iter()
        .position(|v| v == "upperarm_r")
        .unwrap();
    let ln = draft.preview.joint_nodes[l];
    let rn = draft.preview.joint_nodes[r];
    let pose = |d: &RiggingDraft| {
        d.preview
            .nodes
            .iter()
            .map(|n| (n.translation, n.rotation, n.scale))
            .collect::<Vec<_>>()
    };
    let bind = |d: &RiggingDraft| {
        d.preview
            .inverse_bind
            .iter()
            .map(|m| m.to_array())
            .collect::<Vec<_>>()
    };
    let old = (pose(&draft), bind(&draft));
    assert!(draft
        .edit_bone(l, EditMode::Translate, &[0., 0., 0.])
        .is_err());
    draft.begin_edit().unwrap();
    assert!(draft.begin_edit().is_err());
    assert!(draft.refit(&assets, SkeletonType::Bird).is_err());
    assert!(draft.editor.as_ref().unwrap().selectable("upperarm_l"));
    assert!(!draft.editor.as_ref().unwrap().selectable("upperarm_r"));
    let p = draft.preview.nodes[ln].translation.map(f64::from);
    let p = [p[0] + 0.01, p[1] + 0.015, p[2]];
    assert!(draft.edit_bone(r, EditMode::Translate, &p).is_err());
    draft.edit_bone(l, EditMode::Translate, &p).unwrap();
    assert_eq!(draft.preview.nodes[ln].translation, p.map(|v| v as f32));
    assert_eq!(
        draft.preview.nodes[rn].translation,
        [-p[0] as f32, p[1] as f32, p[2] as f32]
    );
    let translated = (pose(&draft), bind(&draft));
    assert_ne!(translated, old);
    assert_eq!(draft.preview.vertices.len(), draft.mesh.positions.len());
    for skin in draft.preview.skin_matrices(0.) {
        for (i, v) in skin.into_iter().enumerate() {
            assert!(
                (v - if i % 5 == 0 { 1. } else { 0. }).abs() < 2e-5,
                "bind {i} {v}"
            );
        }
    }
    draft.edit_history(false).unwrap();
    assert_eq!((pose(&draft), bind(&draft)), old);
    draft.edit_history(true).unwrap();
    assert_eq!((pose(&draft), bind(&draft)), translated);
    let q = [0., (0.13f64).sin(), 0., (0.13f64).cos()];
    draft.edit_bone(l, EditMode::Rotate, &q).unwrap();
    assert!((draft.preview.nodes[rn].rotation[1] + q[1] as f32).abs() < 2e-6);
    let rotated = (pose(&draft), bind(&draft));
    draft.editor.as_mut().unwrap().independent = true;
    // Installed independent edit pins direct bone children during translation
    // and after the parent's and moved bone's rest-axis re-aim.
    let world = |d: &RiggingDraft, j: usize| {
        m2m_skeleton_edit::math::Mat4(d.preview.inverse_bind[j].to_array().map(f64::from))
            .inverse()
            .unwrap()
            .translation()
            .0
    };
    let pinned = [ln, rn]
        .into_iter()
        .flat_map(|node| {
            draft.preview.nodes[node]
                .children
                .iter()
                .filter_map(|n| draft.preview.joint_nodes.iter().position(|v| v == n))
                .map(|j| (j, world(&draft, j)))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert!(!pinned.is_empty());
    let before_world = world(&draft, l);
    let target = [p[0] + 0.012, p[1] + 0.012, p[2]];
    draft.edit_bone(l, EditMode::Translate, &target).unwrap();
    assert_ne!(world(&draft, l), before_world);
    for (j, expected) in pinned {
        assert!(
            world(&draft, j)
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 2e-5),
            "pinned {}",
            draft.preview.joint_names[j]
        );
    }
    let independent = (pose(&draft), bind(&draft));
    assert_ne!(independent, rotated);
    assert_ne!(independent.0[ln].1, rotated.0[ln].1);
    assert!(draft
        .edit_bone(l, EditMode::Rotate, &[0., 0., 0., 0.])
        .is_err());
    assert_eq!((pose(&draft), bind(&draft)), independent);
    draft.edit_history(false).unwrap();
    assert_eq!((pose(&draft), bind(&draft)), rotated);
    draft.edit_history(true).unwrap();
    assert_eq!((pose(&draft), bind(&draft)), independent);
    draft.edit_history(false).unwrap();
    draft.editor.as_mut().unwrap().independent = false;
    draft.edit_history(false).unwrap();
    assert_eq!((pose(&draft), bind(&draft)), translated);
    draft.editor.as_mut().unwrap().mirror = false;
    draft
        .edit_bone(r, EditMode::Translate, &[-p[0], p[1] + 0.01, p[2]])
        .unwrap();
    assert_eq!(draft.preview.nodes[ln].translation, translated.0[ln].0);
    assert!(!draft.editor.as_ref().unwrap().can_redo());
    let final_bind = bind(&draft);
    draft.bind().unwrap();
    assert!(draft.edit_history(false).is_err());
    let reloaded = SkinnedRig::load_bytes(&draft.export_full_skin().unwrap(), None).unwrap();
    assert_eq!(reloaded.joint_names, draft.preview.joint_names);
    assert_eq!(bind(&draft), final_bind);
    for (a, b) in reloaded.inverse_bind.iter().zip(final_bind) {
        for (a, b) in a.to_array().into_iter().zip(b) {
            assert!((a - b).abs() < 2e-6);
        }
    }
}

#[test]
fn actual_human_all_hand_presets_match_installed_hierarchy_oracle_and_native_skin() {
    use m2m_rig_catalog::HandSkeletonType;
    use serde_json::Value;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let base = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    // The full historical fixture also intentionally contains unpaired JS UTF16
    // surrogate names in a synthetic record. Parse exactly the four earlier
    // human receipts rather than coercing those unrelated adversarial strings.
    let frozen =
        include_str!("../../m2m-rig-catalog/tests/fixtures/hand-helper-hierarchy-oracle.json");
    let (human, _) = frozen.split_once(",{\"rig\":\"fox\"").unwrap();
    let oracle: Value = serde_json::from_str(&format!("{human}]}}")).unwrap();
    let rows = oracle["receipts"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let initial_pos = base.mesh.positions.clone();
    for (&hand, receipt) in HandSkeletonType::ALL.iter().zip(rows) {
        assert_eq!(serde_json::to_value(hand).unwrap(), receipt["hand"]);
        assert_eq!(receipt["rig"], "human");
        let mut candidate = base
            .refit_with_options(&assets, SkeletonType::Human, None, Some(hand))
            .unwrap();
        assert_eq!(candidate.hand_type, hand);
        assert_eq!(candidate.mesh.positions, initial_pos);
        let after = &receipt["after"];
        let nodes = after["nodes"].as_array().unwrap();
        let reachable = after["reachable"].as_array().unwrap();
        let expected = reachable
            .iter()
            .map(|n| &nodes[n.as_u64().unwrap() as usize])
            .filter(|n| n[0] == "Bone")
            .map(|n| n[1].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            candidate
                .preview
                .joint_names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            expected
        );
        let parent_by_node = candidate
            .preview
            .nodes
            .iter()
            .enumerate()
            .flat_map(|(i, n)| n.children.iter().map(move |&c| (c, i)))
            .collect::<std::collections::HashMap<_, _>>();
        for (i, &node) in candidate.preview.joint_nodes.iter().enumerate() {
            let name = &candidate.preview.joint_names[i];
            let j = base
                .preview
                .joint_names
                .iter()
                .position(|v| v == name)
                .unwrap();
            let original_node = &base.preview.nodes[base.preview.joint_nodes[j]];
            let actual = &candidate.preview.nodes[node];
            assert_eq!(
                (actual.translation, actual.rotation, actual.scale),
                (
                    original_node.translation,
                    original_node.rotation,
                    original_node.scale
                )
            );
            assert_eq!(
                candidate.preview.inverse_bind[i].to_array(),
                base.preview.inverse_bind[j].to_array()
            );
            let expected_node = nodes
                .iter()
                .find(|row| row[0] == "Bone" && row[1].as_str() == Some(name))
                .unwrap();
            let oracle_parent = expected_node[2]
                .as_u64()
                .map(|id| nodes[id as usize][1].as_str().unwrap());
            assert_eq!(
                parent_by_node
                    .get(&node)
                    .map(|p| candidate.preview.nodes[*p].name.as_str()),
                oracle_parent
            );
        }
        let count = candidate.preview.joint_count();
        assert_eq!(
            count,
            match hand {
                HandSkeletonType::AllFingers => 66,
                HandSkeletonType::ThumbAndIndex => 38,
                HandSkeletonType::SimplifiedHand => 56,
                HandSkeletonType::SingleBone => 28,
            }
        );
        candidate.begin_edit().unwrap();
        candidate.bind().unwrap();
        assert!(candidate.preview.vertices.iter().all(|v| v
            .joints
            .iter()
            .all(|&j| usize::from(j) < count)
            && (v.weights.iter().sum::<f32>() - 1.).abs() < 1e-5));
        let reloaded =
            SkinnedRig::load_bytes(&candidate.export_full_skin().unwrap(), None).unwrap();
        assert_eq!(reloaded.joint_names, candidate.preview.joint_names);
        assert_eq!(reloaded.joint_count(), count);
    }
    assert!(base
        .refit_with_options(
            &assets,
            SkeletonType::Bird,
            None,
            Some(HandSkeletonType::SingleBone)
        )
        .is_err());
    let reduced = base
        .refit_with_options(
            &assets,
            SkeletonType::Human,
            None,
            Some(HandSkeletonType::SingleBone),
        )
        .unwrap();
    let restored = reduced
        .refit_with_options(
            &assets,
            SkeletonType::Human,
            None,
            Some(HandSkeletonType::AllFingers),
        )
        .unwrap();
    assert_eq!(restored.preview.joint_names, base.preview.joint_names);
}

#[test]
fn physical_weight_stroke_groups_dabs_and_cancel_preserves_redo() {
    use m2m_ui_gtk4::rigging_weights::{Dab, Mode};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    draft.begin_edit().unwrap();
    draft.bind_with_weights(true).unwrap();
    let rows = |r: &SkinnedRig| {
        r.vertices
            .iter()
            .map(|v| (v.joints, v.weights))
            .collect::<Vec<_>>()
    };
    let initial = rows(&draft.preview);
    let editor = draft.weight_editor.as_mut().unwrap();
    let joint = *editor
        .options
        .iter()
        .find(|&&j| {
            !initial[0]
                .0
                .iter()
                .zip(initial[0].1)
                .any(|(&id, w)| usize::from(id) == j && w > 0.)
        })
        .unwrap();
    let dab = |v, f| Dab {
        vertex: v,
        falloff: f,
    };
    editor.begin_stroke().unwrap();
    assert!(editor.active_stroke());
    assert!(editor.begin_stroke().is_err());
    editor
        .paint(
            &mut draft.preview,
            joint,
            &[dab(0, 0.3)],
            0.5,
            Mode::Add,
            false,
        )
        .unwrap();
    let first = rows(&draft.preview);
    assert_ne!(first, initial);
    editor
        .paint(
            &mut draft.preview,
            joint,
            &[dab(0, 0.5), dab(1, 1.)],
            0.5,
            Mode::Add,
            false,
        )
        .unwrap();
    let final_rows = rows(&draft.preview);
    assert_ne!(first, final_rows);
    assert!(!editor.can_undo());
    assert!(editor.undo(&mut draft.preview, false).is_err());
    assert!(editor.finish_stroke(&mut draft.preview).unwrap() >= 2);
    assert!(!editor.active_stroke());
    editor.undo(&mut draft.preview, false).unwrap();
    assert_eq!(rows(&draft.preview), initial);
    assert!(editor.can_redo());
    editor.begin_stroke().unwrap();
    editor
        .paint(
            &mut draft.preview,
            joint,
            &[dab(0, 1.)],
            0.8,
            Mode::Add,
            false,
        )
        .unwrap();
    assert!(editor
        .paint(
            &mut draft.preview,
            joint,
            &[dab(0, 1.), dab(0, 1.)],
            0.5,
            Mode::Add,
            false
        )
        .is_err());
    editor.cancel_stroke(&mut draft.preview);
    assert_eq!(rows(&draft.preview), initial);
    assert!(!editor.painted(0));
    assert!(editor.can_redo());
    editor.undo(&mut draft.preview, true).unwrap();
    assert_eq!(rows(&draft.preview), final_rows);
    assert!(editor.painted(0));
    editor.undo(&mut draft.preview, false).unwrap();
    assert_eq!(rows(&draft.preview), initial);
    assert!(!editor.can_undo());
}

#[test]
fn actual_bound_weight_editor_preserves_raw_strokes_normalization_history_and_export() {
    use m2m_ui_gtk4::rigging_weights::{Dab, Mode};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    draft.begin_edit().unwrap();
    draft.bind_with_weights(true).unwrap();
    let rows = |d: &RiggingDraft| {
        d.preview
            .vertices
            .iter()
            .map(|v| (v.joints, v.weights))
            .collect::<Vec<_>>()
    };
    let original = rows(&draft);
    let joint = draft
        .weight_editor
        .as_ref()
        .unwrap()
        .options
        .iter()
        .copied()
        .find(|&j| {
            !original[0]
                .0
                .iter()
                .zip(original[0].1)
                .any(|(&id, w)| usize::from(id) == j && w > 0.)
        })
        .unwrap();
    let stroke = [Dab {
        vertex: 0,
        falloff: 1.,
    }];
    assert_eq!(
        draft
            .weight_editor
            .as_mut()
            .unwrap()
            .paint(&mut draft.preview, joint, &stroke, 0.5, Mode::Add, false)
            .unwrap(),
        1
    );
    let added = rows(&draft);
    assert_ne!(added, original);
    assert!(draft.weight_editor.as_ref().unwrap().painted(0));
    assert!(
        (added[0]
            .0
            .iter()
            .zip(added[0].1)
            .filter(|(&id, _)| usize::from(id) == joint)
            .map(|(_, w)| w)
            .sum::<f32>()
            - 0.5)
            .abs()
            < 0.1
    );
    assert!(draft
        .weight_editor
        .as_mut()
        .unwrap()
        .paint(
            &mut draft.preview,
            joint,
            &[stroke[0], stroke[0]],
            0.5,
            Mode::Add,
            false
        )
        .is_err());
    assert_eq!(rows(&draft), added);
    draft
        .weight_editor
        .as_mut()
        .unwrap()
        .undo(&mut draft.preview, false)
        .unwrap();
    assert_eq!(rows(&draft), original);
    assert!(!draft.weight_editor.as_ref().unwrap().painted(0));
    draft
        .weight_editor
        .as_mut()
        .unwrap()
        .undo(&mut draft.preview, true)
        .unwrap();
    assert_eq!(rows(&draft), added);
    draft
        .weight_editor
        .as_mut()
        .unwrap()
        .paint(
            &mut draft.preview,
            joint,
            &stroke,
            0.5,
            Mode::Subtract,
            false,
        )
        .unwrap();
    let removed = rows(&draft);
    assert_ne!(removed, added);
    draft
        .weight_editor
        .as_mut()
        .unwrap()
        .undo(&mut draft.preview, false)
        .unwrap();
    assert_eq!(rows(&draft), added);
    draft
        .weight_editor
        .as_mut()
        .unwrap()
        .paint(&mut draft.preview, joint, &stroke, 0.5, Mode::Smooth, true)
        .unwrap();
    assert!(!draft.weight_editor.as_ref().unwrap().can_redo());
    let committed = rows(&draft);
    assert!(committed.iter().all(|(j, w)| j
        .iter()
        .all(|&id| usize::from(id) < draft.preview.joint_count())
        && (w.iter().sum::<f32>() - 1.).abs() < 1e-5));
    // Preserve the actual edited weights in final export; no heatmap or
    // presentation material is attached to the authoritative source mesh.
    draft.finish_weights().unwrap();
    assert!(draft.weight_editor.is_none());
    let actual = SkinnedRig::load_bytes(&draft.export_full_skin().unwrap(), None).unwrap();
    assert_eq!(actual.joint_names, draft.preview.joint_names);
    assert_eq!(
        actual
            .vertices
            .iter()
            .map(|v| (v.joints, v.weights))
            .collect::<Vec<_>>(),
        committed
    );
}

#[test]
fn actual_create_can_return_from_bound_to_edit_and_then_alignment() {
    use m2m_ui_gtk4::{rigging::ModelTransform, rigging_edit::EditMode};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = ImportedModel::open(
        &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
    draft
        .transform_model(ModelTransform::Translate([0.3, 0.1, -0.2]))
        .unwrap();
    let mesh = draft.mesh.clone();
    draft.begin_edit().unwrap();
    let j = draft
        .preview
        .joint_names
        .iter()
        .position(|v| v == "pelvis")
        .unwrap();
    let mut local = draft.preview.nodes[draft.preview.joint_nodes[j]]
        .translation
        .map(f64::from);
    local[1] += 0.01;
    draft.edit_bone(j, EditMode::Translate, &local).unwrap();
    let edited = draft.preview.nodes[draft.preview.joint_nodes[j]].translation;
    draft.bind_with_weights(true).unwrap();
    assert!(draft.bound && draft.weight_editor.is_some());
    draft.return_to_edit().unwrap();
    assert!(
        !draft.bound && draft.weight_editor.is_none() && draft.editor.as_ref().unwrap().can_undo()
    );
    assert_eq!(
        draft.preview.nodes[draft.preview.joint_nodes[j]].translation,
        edited
    );
    assert_eq!(draft.mesh.positions, mesh.positions);
    draft.bind_with_weights(false).unwrap();
    assert!(draft.export_full_skin().is_ok());
    draft.return_to_edit().unwrap();
    draft.return_to_alignment(&assets).unwrap();
    assert!(!draft.bound && draft.editor.is_none());
    assert_eq!(draft.model_position, [0.3, 0.1, -0.2]);
    assert_eq!(draft.mesh.positions, mesh.positions);
    draft.begin_edit().unwrap();
    assert!(draft.editor.is_some());
}

#[test]
fn explicit_rerig_uses_private_geometry_copy_and_keeps_authored_source() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let source = assets
        .catalog
        .by_skeleton_type(SkeletonType::Human)
        .unwrap();
    let path = assets.path(&source.model_file).unwrap();
    let before = std::fs::read(&path).unwrap();
    let model = ImportedModel::open(&path).unwrap();
    assert!(model.stats.skins > 0);
    assert!(RiggingDraft::prepare(
        &assets,
        ImportedModel::open(&path).unwrap(),
        SkeletonType::Human
    )
    .is_err());
    let original_triangles = model.stats.triangles;
    let original_mesh = model.geometry_preview().unwrap();
    let geometry = model.into_geometry_for_rerig().unwrap();
    assert_ne!(geometry.preview_path(), path);
    assert_eq!(geometry.stats.skins, 0);
    assert_eq!(geometry.stats.animations, 0);
    assert_eq!(geometry.stats.triangles, original_triangles);
    let new_mesh = geometry.geometry_preview().unwrap();
    assert_eq!(original_mesh.positions, new_mesh.positions);
    assert_eq!(original_mesh.normals, new_mesh.normals);
    assert_eq!(original_mesh.triangles, new_mesh.triangles);
    let mut draft = RiggingDraft::prepare(&assets, geometry, SkeletonType::Human).unwrap();
    draft.bind().unwrap();
    let bytes = draft.export_full_skin().unwrap();
    let private = PrivateClip::new(&bytes).unwrap();
    let output = ImportedModel::open(private.path()).unwrap();
    assert_eq!(output.stats.skins, 1);
    assert_eq!(output.stats.triangles, original_triangles);
    assert_eq!(std::fs::read(path).unwrap(), before);
}
