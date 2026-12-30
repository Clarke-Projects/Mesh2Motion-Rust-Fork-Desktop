use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{catalog::Assets, remix_core::PrivateClip, retarget::NativeRetarget};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::path::Path;
#[test]
fn actual_native_retarget_maps_bakes_and_reloads_reference_target() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let target = assets.path("assets/human/variations/base.glb").unwrap();
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let clip = clips.iter().find(|c| c.id == "Bow").unwrap();
    let owner = NativeRetarget::open(&assets, &target, clip).unwrap();
    assert!(owner.mapping.report.pairs.len() > 50);
    let doc = owner.bake(&assets, clip).unwrap();
    assert_eq!(owner.trusted.bones.len(), 66);
    assert!(!doc.clip.tracks.is_empty());
    assert!(doc
        .sample(doc.clip.duration_seconds / 2.)
        .unwrap()
        .iter()
        .all(|v| v.values.iter().all(|x| x.is_finite())));
    let bytes = owner.export(&doc).unwrap();
    let file = PrivateClip::new(&bytes).unwrap();
    let rig = SkinnedRig::load(&target, Some(file.path())).unwrap();
    assert_eq!(rig.joint_names.len(), 66);
    assert!(rig.duration() > 0.);
    assert!(rig
        .skin_matrices(rig.duration() / 2.)
        .iter()
        .flatten()
        .all(|v| v.is_finite()));
}
