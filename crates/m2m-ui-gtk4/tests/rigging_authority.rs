use m2m_rig_catalog::SkeletonType;
use m2m_ui_gtk4::{
    catalog::Assets, import_scene::ImportedModel, remix_core::PrivateClip, rigging::RiggingDraft,
};
use std::{path::Path, sync::Arc};

#[test]
fn explicit_reference_only_can_create_new_rig_from_existing_skin() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let row = assets
        .catalog
        .reference_models
        .iter()
        .find(|r| r.id == "bird")
        .unwrap();
    let path = assets.path(&row.model_file).unwrap();
    let raw = ImportedModel::open(&path).unwrap();
    assert!(raw.stats.skins > 0);
    let source = raw.geometry_preview().unwrap();
    assert!(
        RiggingDraft::prepare(&assets, raw, SkeletonType::Bird).is_err(),
        "external authored skin must not be discarded"
    );
    assert!(RiggingDraft::prepare_reference(&assets, "../bird", SkeletonType::Bird).is_err());
    let original = RiggingDraft::prepare_reference(&assets, "bird", SkeletonType::Bird).unwrap();
    assert_eq!(original.reference_id.as_deref(), Some("bird"));
    assert_eq!(original.mesh.positions, source.positions);
    assert_eq!(original.mesh.triangles, source.triangles);
    assert_eq!(original.preview.joint_names.len(), 55);
    let candidate = original.refit(&assets, SkeletonType::Fox).unwrap();
    assert_eq!(candidate.preview.joint_names.len(), 53);
    assert_eq!(original.preview.joint_names.len(), 55);
    assert!(Arc::ptr_eq(&candidate.model, &original.model));
    assert_eq!(candidate.mesh.positions, original.mesh.positions);
    assert_eq!(candidate.mesh.triangles, original.mesh.triangles);
    assert!(!original.bound && !candidate.bound);
}
#[test]
fn refit_worker_uses_exact_admitted_scene_without_reopening_removed_input() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = Assets::open(&repo.join("native-assets")).unwrap();
    let bytes = std::fs::read(
        repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
    )
    .unwrap();
    let private = PrivateClip::new(&[]).unwrap();
    let path = private.path().parent().unwrap().join("input.fbx");
    std::fs::write(&path, &bytes).unwrap();
    let original = RiggingDraft::prepare(
        &assets,
        ImportedModel::open(&path).unwrap(),
        SkeletonType::Human,
    )
    .unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut candidate = original.refit(&assets, SkeletonType::Bird).unwrap();
    assert!(Arc::ptr_eq(&candidate.model, &original.model));
    assert_eq!(candidate.mesh.positions, original.mesh.positions);
    assert_eq!(candidate.mesh.triangles, original.mesh.triangles);
    assert_eq!(candidate.preview.joint_names.len(), 55);
    candidate.bind().unwrap();
    assert!(candidate.bound);
    assert!(!original.bound);
    assert!(candidate.refit(&assets, SkeletonType::Human).is_err());
    let bytes = candidate.export_full_skin().unwrap();
    let restored =
        mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig::load_bytes(&bytes, None).unwrap();
    assert_eq!(restored.joint_count(), 55);
    assert!(restored
        .vertices
        .iter()
        .all(|v| (v.weights.iter().sum::<f32>() - 1.).abs() < 1e-5));
}
