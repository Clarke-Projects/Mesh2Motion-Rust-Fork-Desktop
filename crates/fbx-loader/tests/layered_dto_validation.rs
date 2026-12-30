//! Public DTO exporter validation, independent fixture corpus.
use mesh2motion_rust_fork_desktop_fbx::{
    self as fbx,
    export::{export, from_loader_scene, ExportError, ExportScene},
};
use std::path::PathBuf;

fn fixture(name: &str) -> ExportScene {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let raw = std::fs::read(path).expect("independent authored fixture");
    from_loader_scene(&fbx::load(&raw).expect("source parses")).expect("source converted")
}
const MULTI: &str = "fixture-extended-texture-multi-uv.fbx";
const LAYERED: &str = "fixture-extended-texture-layered.fbx";
const SHARED: &str = "fixture-extended-texture-transform-shared.fbx";
const COMBINED: &str = "fixture-layered-combined-multi-uv.fbx";

#[test]
fn every_uv_layer_has_exact_finite_corner_data() {
    let mut scene = fixture(MULTI);
    scene.meshes[0].uv_sets[1].uvs.pop().unwrap();
    assert!(matches!(
        export(&scene),
        Err(ExportError::LengthMismatch(_))
    ));
    let mut scene = fixture(MULTI);
    scene.meshes[0].uv_sets[1].uvs[0][0] = f32::NAN;
    assert!(matches!(export(&scene), Err(ExportError::NonFinite(_))));
    let mut scene = fixture(MULTI);
    scene.meshes[0].uv_sets[0].uvs[0][1] = f32::INFINITY;
    assert!(matches!(export(&scene), Err(ExportError::NonFinite(_))));
}

#[test]
fn layered_children_require_unique_uv_binding_on_each_mesh() {
    let mut scene = fixture(LAYERED);
    scene
        .textures
        .iter_mut()
        .find(|t| t.name == "base_color_texture")
        .unwrap()
        .uv_set = "MissingLayer".into();
    assert!(
        matches!(export(&scene), Err(ExportError::TextureUvSetUnsupported { requested, .. }) if requested == "MissingLayer")
    );
    let mut scene = fixture(COMBINED);
    let duplicate = scene.meshes[0].uv_sets[1].clone();
    scene.meshes[0].uv_sets.push(duplicate);
    assert!(
        matches!(export(&scene), Err(ExportError::TextureUvSetUnsupported { requested, .. }) if requested == "DetailUV")
    );
    let scene = fixture(COMBINED);
    let bytes = export(&scene).expect("valid named layered children preserved");
    let re = fbx::load(&bytes).unwrap();
    assert_eq!(re.meshes[0].uv_sets.len(), 2);
    assert_eq!(
        re.textures
            .iter()
            .find(|t| t.name == "base_color_texture")
            .unwrap()
            .uv_set,
        "DetailUV"
    );
}

#[test]
fn layer_values_are_finite_and_modes_never_coerce_or_truncate() {
    for value in [f64::NAN, f64::INFINITY] {
        let mut scene = fixture(LAYERED);
        scene
            .textures
            .iter_mut()
            .find(|t| t.layered)
            .unwrap()
            .layered_layers[0]
            .alpha = value;
        assert!(matches!(export(&scene), Err(ExportError::NonFinite(_))));
    }
    for mode in [-1, 31, 999, i64::MAX] {
        let mut scene = fixture(LAYERED);
        scene
            .textures
            .iter_mut()
            .find(|t| t.layered)
            .unwrap()
            .layered_layers[0]
            .blend_mode = mode;
        assert!(matches!(
            export(&scene),
            Err(ExportError::LayeredTextureMalformed { .. })
        ));
    }
}

#[test]
fn texture_mapping_vectors_are_finite() {
    for field in 0..3 {
        let mut scene = fixture(SHARED);
        let mapping = scene.textures[0].mapping.as_mut().unwrap();
        let value = match field {
            0 => &mut mapping.translation,
            1 => &mut mapping.rotation,
            _ => &mut mapping.scaling,
        };
        value.as_mut().unwrap()[0] = f64::NAN;
        assert!(matches!(export(&scene), Err(ExportError::NonFinite(_))));
    }
}
