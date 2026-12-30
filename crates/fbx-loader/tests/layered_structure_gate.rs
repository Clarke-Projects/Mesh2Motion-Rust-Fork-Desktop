//! Independent full-file structural oracle.
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(format!("fixture-layer-structure-{name}.fbx")),
    )
    .unwrap()
}

#[test]
fn known_malformed_layered_structure_refuses_before_third_party_parse() {
    for suffix in [
        "child-end-backwards",
        "child-end-cross-parent",
        "property-extent-too-short",
        "property-extent-past-node",
        "zero-property-count",
        "missing-second-property",
        "two-valid-properties",
        "extra-property-byte",
    ] {
        let result = fbx::load(&fixture(suffix));
        assert!(
            matches!(result, Err(fbx::FbxError::Malformed(_))),
            "{suffix}: {result:?}"
        );
    }
}

#[test]
fn layer_mode_boundary_is_preserved_or_refused() {
    let scene = fbx::load(&fixture("mode-29-valid")).unwrap();
    let dto = fbx::export::from_loader_scene(&scene).unwrap();
    let re = fbx::load(&fbx::export::export(&dto).unwrap()).unwrap();
    assert_eq!(
        re.textures
            .iter()
            .find(|t| t.layered)
            .unwrap()
            .layered_raw_modes
            .as_ref()
            .unwrap(),
        &[29, 4]
    );
    // Historical fixture name reflects the old pinned codec ceiling.
    // Autodesk FBX SDK explicitly defines Overlay as mode 30.
    let scene = fbx::load(&fixture("mode-30-invalid")).unwrap();
    let source = scene.textures.iter().find(|t| t.layered).unwrap();
    assert_eq!(
        source.layered_raw_modes.as_deref(),
        Some([30, 4].as_slice())
    );
    assert_eq!(source.layered_layers[0].blend_mode, 30);
    let mut dto = fbx::export::from_loader_scene(&scene).unwrap();
    let re = fbx::load(&fbx::export::export(&dto).unwrap()).unwrap();
    let layered = re.textures.iter().find(|t| t.layered).unwrap();
    assert_eq!(
        layered.layered_raw_modes.as_deref(),
        Some([30, 4].as_slice())
    );
    assert_eq!(layered.layered_layers[0].blend_mode, 30);
    let invalid = dto.textures.iter_mut().find(|t| t.layered).unwrap();
    invalid.layered_raw_modes.as_mut().unwrap()[0] = 31;
    invalid.layered_layers[0].blend_mode = 31;
    assert!(matches!(
        fbx::export::export(&dto),
        Err(fbx::export::ExportError::LayeredTextureMalformed { .. })
    ));
}
