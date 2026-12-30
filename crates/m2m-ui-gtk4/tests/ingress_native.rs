use base64::{engine::general_purpose::STANDARD, Engine};
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use m2m_ui_gtk4::{
    catalog::Assets, gltf_ingress::contain, import_scene::ImportedModel, remix_core::PrivateClip,
    retarget::NativeRetarget,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

fn repack() -> (Vec<u8>, Value, Vec<u8>) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../native-assets/assets/human/variations/base.glb");
    let bytes = std::fs::read(source).unwrap();
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let mut doc: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    let bin_len = doc["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    let bin = bytes[28 + len..28 + len + bin_len].to_vec();
    doc["buffers"][0]["uri"] = json!("mesh.bin");
    (bytes, doc, bin)
}

#[test]
fn actual_reference_mesh_selected_companion_and_data_uri_preserve_scene() {
    let (source, mut doc, bin) = repack();
    let original = PrivateClip::new(&source).unwrap();
    let directory = original.path().parent().unwrap();
    let model = directory.join("model.gltf");
    let companion = directory.join("mesh.bin");
    std::fs::write(&model, serde_json::to_vec(&doc).unwrap()).unwrap();
    std::fs::write(&companion, &bin).unwrap();
    let expected = ImportedModel::open(original.path()).unwrap();
    assert!(ImportedModel::open(&model)
        .unwrap_err()
        .contains("Select the referenced"));
    let imported = ImportedModel::open_selected(&[companion.clone(), model.clone()]).unwrap();
    assert_eq!(imported.stats, expected.stats);
    assert_eq!(imported.bones().unwrap(), expected.bones().unwrap());
    assert_eq!(imported.preview_path().extension().unwrap(), "glb");
    let contained = std::fs::read(imported.preview_path()).unwrap();
    let parsed = m2m_glb_scene::decode(&contained, &Default::default()).unwrap();
    let initial = m2m_glb_scene::decode(&source, &Default::default()).unwrap();
    for (a, b) in parsed.scene().images.iter().zip(&initial.scene().images) {
        assert_eq!(a.encoded, b.encoded, "texture bytes changed");
    }
    assert_eq!(parsed.scene().images.len(), initial.scene().images.len());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Assets::open(&root).unwrap();
    let clips = assets
        .clips(SkeletonType::Human, PreviewTheme::Dark)
        .unwrap();
    let clip = clips.iter().find(|c| c.id == "Bow").unwrap();
    let owner =
        NativeRetarget::open_selected(&assets, &[model.clone(), companion.clone()], clip).unwrap();
    assert_eq!(owner.trusted.bones.len(), 66);
    assert!(owner.mapping.report.pairs.len() > 50);
    let bake = owner.bake(&assets, clip).unwrap();
    assert!(!bake.clip.tracks.is_empty());
    drop(owner);
    doc["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(&bin)
    ));
    // A real external image, independently selected, also retains encoded bytes.
    let first_image = doc["images"][0].clone();
    let v = &doc["bufferViews"][first_image["bufferView"].as_u64().unwrap() as usize];
    let begin = v["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = v["byteLength"].as_u64().unwrap() as usize;
    let texture = bin[begin..begin + length].to_vec();
    let image = doc["images"][0].as_object_mut().unwrap();
    image.remove("bufferView");
    image.insert("uri".into(), json!("texture.png"));
    let image_selection = BTreeMap::from([("texture.png".into(), texture)]);
    assert!(contain(&serde_json::to_vec(&doc).unwrap(), &BTreeMap::new()).is_err());
    let contained = contain(&serde_json::to_vec(&doc).unwrap(), &image_selection).unwrap();
    let data = PrivateClip::new(&contained).unwrap();
    let actual = ImportedModel::open(data.path()).unwrap();
    assert_eq!(actual.stats, expected.stats);
    assert_eq!(actual.bones().unwrap(), expected.bones().unwrap());
    std::fs::remove_file(model).unwrap();
    std::fs::remove_file(companion).unwrap();
}

#[test]
fn missing_unsafe_invalid_and_mismatched_resources_refuse() {
    let (_, mut doc, bin) = repack();
    let empty = BTreeMap::new();
    for uri in [
        "https://example.invalid/x.bin",
        "../mesh.bin",
        "/mesh.bin",
        "file:///mesh.bin",
        "mesh%2Ebin",
        "mesh\\bin",
    ] {
        doc["buffers"][0]["uri"] = json!(uri);
        assert!(
            contain(&serde_json::to_vec(&doc).unwrap(), &empty).is_err(),
            "{uri}"
        );
    }
    doc["buffers"][0]["uri"] = json!("mesh.bin");
    let selected = BTreeMap::from([("mesh.bin".into(), bin.clone())]);
    assert!(contain(&serde_json::to_vec(&doc).unwrap(), &empty).is_err());
    let wrong = BTreeMap::from([("mesh.bin".into(), vec![1, 2, 3])]);
    assert!(contain(&serde_json::to_vec(&doc).unwrap(), &wrong).is_err());
    doc["bufferViews"][0]["byteOffset"] = json!(bin.len() + 1);
    assert!(contain(&serde_json::to_vec(&doc).unwrap(), &selected).is_err());
}

#[test]
fn actual_meshopt_source_gltf_materialization_and_virtual_fallback_containment() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../native-assets/assets/spider/animations/attack.glb");
    let raw = std::fs::read(path).unwrap();
    let original = m2m_glb::parse_glb(&raw).unwrap();
    // JSON glTF export contains decoded actual rows (including signed shorts
    // whose normalization metadata must remain untouched).
    let gltf = m2m_ui_gtk4::full_glb_export::gltf_json(&raw).unwrap();
    let contained = contain(&gltf, &Default::default()).unwrap();
    let restored = m2m_glb::parse_glb_strict(&contained, &Default::default()).unwrap();
    assert_eq!(restored.json()["accessors"], original.json()["accessors"]);
    assert_eq!(restored.json()["skins"], original.json()["skins"]);
    assert_eq!(restored.json()["animations"], original.json()["animations"]);
    assert_eq!(restored.json()["buffers"].as_array().unwrap().len(), 1);
    assert!(restored.json().get("extensionsUsed").is_none());
    for index in 0..original.json()["bufferViews"].as_array().unwrap().len() {
        assert_eq!(
            m2m_glb::read_buffer_view_bytes(&restored, index).unwrap(),
            m2m_glb::read_buffer_view_bytes(&original, index).unwrap()
        );
    }
    // Original compressed glTF JSON with a physical data URI and a virtual
    // URI-less buffer must also remain a valid *compressed* contained GLB.
    let json_len = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
    let mut compressed: Value = serde_json::from_slice(&raw[20..20 + json_len]).unwrap();
    let physical_len = compressed["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    let binary = &raw[28 + json_len..28 + json_len + physical_len];
    compressed["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(binary)
    ));
    let contained = contain(
        &serde_json::to_vec(&compressed).unwrap(),
        &Default::default(),
    )
    .unwrap();
    let restored = m2m_glb::parse_glb_strict(&contained, &Default::default()).unwrap();
    assert_eq!(restored.json()["buffers"].as_array().unwrap().len(), 2);
    assert_eq!(
        restored.json()["extensionsRequired"],
        json!(["EXT_meshopt_compression"])
    );
    for index in 0..original.json()["bufferViews"].as_array().unwrap().len() {
        assert_eq!(
            m2m_glb::read_buffer_view_bytes(&restored, index).unwrap(),
            m2m_glb::read_buffer_view_bytes(&original, index).unwrap()
        );
    }
    let mut malformed = compressed.clone();
    malformed["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer":1,"byteLength":4}));
    assert!(contain(
        &serde_json::to_vec(&malformed).unwrap(),
        &Default::default()
    )
    .is_err());
    // Appending native animation to the compressed skeleton-model must retain
    // the original model storage and emit valid remapped new channel rows.
    let appended =
        m2m_ui_gtk4::full_glb_export::append_animations(&raw, &[("Appended", raw.clone())])
            .unwrap();
    let appended = m2m_glb::parse_glb_strict(&appended, &Default::default()).unwrap();
    assert_eq!(appended.json()["animations"][0]["name"], "Appended");
    let count = original.json()["accessors"].as_array().unwrap().len();
    assert_eq!(
        &appended.json()["accessors"].as_array().unwrap()[..count],
        original.json()["accessors"].as_array().unwrap()
    );
    for index in 0..original.json()["bufferViews"].as_array().unwrap().len() {
        assert_eq!(
            m2m_glb::read_buffer_view_bytes(&appended, index).unwrap(),
            m2m_glb::read_buffer_view_bytes(&original, index).unwrap()
        );
    }
}
