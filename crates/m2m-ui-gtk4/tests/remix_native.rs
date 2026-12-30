use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets,
    remix_core::{build, PrivateClip},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::path::Path;
#[test]
fn actual_native_remix_is_previewable_and_roundtrips_as_skeleton_glb() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).expect("exact shipped catalog");
    let rows = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let get = |name: &str| rows.iter().find(|c| c.id == name).unwrap();
    for (upper, lower) in [
        ("Idle_A", "Idle_A"),
        ("Bow", "Idle_A"),
        ("Attack_Ground_Pound", "Bow"),
    ] {
        let result = build(&assets, get(upper), get(lower))
            .unwrap_or_else(|e| panic!("{upper}/{lower}: {e}"));
        assert!(result.bytes.starts_with(b"glTF"));
        assert!(result.duration > 0.);
        let file = PrivateClip::new(&result.bytes).unwrap();
        let rig = SkinnedRig::load(&result.model, Some(file.path()))
            .expect("actual native renderer's independent GLB reload");
        assert_eq!(rig.duration(), result.duration);
        assert_eq!(rig.joint_names.len(), 66);
        let pose = rig.skin_matrices(result.duration / 2.);
        assert_eq!(pose.len(), 66);
        assert!(pose.iter().flatten().all(|v| v.is_finite()));
    }
}
