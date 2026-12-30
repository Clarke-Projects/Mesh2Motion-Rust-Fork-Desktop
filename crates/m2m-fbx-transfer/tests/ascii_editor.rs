use m2m_fbx_transfer::editor_route::{
    decode_editor_fbx, decode_native_retarget_request, EditorFbxScene,
};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::{editor_raw, ordinary_associate};

const ASCII: &[u8] =
    include_bytes!("../../fbx-loader/tests/fixtures/fixture-ascii-bind-twin.fbx");
const BINARY: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");
#[test]
fn actual_ascii_ordinary_source_has_same_bind_and_native_transfer() {
    let a = ordinary_associate::acquire_ordinary(ASCII).unwrap();
    let b = ordinary_associate::acquire_ordinary(BINARY).unwrap();
    assert_eq!(a.associate_proofs, b.associate_proofs);
    assert_eq!(a.associate_proofs.len(), 2);
    let matrix = |x: &editor_raw::Diagnostic| {
        x.evidence
            .objects
            .iter()
            .flat_map(|o| {
                o.matrices
                    .iter()
                    .map(move |m| (o.id, m.name.clone(), m.f64_bits))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(matrix(&a.diagnostic), matrix(&b.diagnostic));
    let mut a = serde_json::to_value(
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(ASCII).unwrap(),
    )
    .unwrap();
    let mut b = serde_json::to_value(
        m2m_fbx_transfer::generic_skin_scene::decode_generic_skin(BINARY).unwrap(),
    )
    .unwrap();
    // Exact geometry, weights, bind, source identity, actual clip inventory and material DTO.
    a["geometry"]
        .as_object_mut()
        .unwrap()
        .remove("source_sha256")
        .unwrap();
    b["geometry"]
        .as_object_mut()
        .unwrap()
        .remove("source_sha256")
        .unwrap();
    assert_eq!(a, b);
    assert!(matches!(
        decode_native_retarget_request(ASCII).unwrap().scene,
        EditorFbxScene::Skin(_)
    ));
    assert!(matches!(
        decode_editor_fbx(ASCII),
        Ok(EditorFbxScene::Skin(_))
    ));
}
#[test]
fn malformed_ascii_cannot_skip_raw_identity_and_matrix_checks() {
    let s = std::str::from_utf8(ASCII).unwrap();
    for text in [
        s.replacen("\"UpAxis\"", "\"UnrecognizedAxis\"", 1),
        s.replacen("TransformLink: *16", "TransformLink: *15", 1),
        s.replacen(
            "Connections:  {",
            "Connections:  {\n C: \"OO\", 9999999999999, 0",
            1,
        ),
    ] {
        assert_ne!(text, s);
        assert!(editor_raw::acquire(text.as_bytes()).is_err());
    }
}

#[test]
fn ascii_layered_duplicate_rejected_before_both_editor_acquisitions() {
    let original =
        include_str!("../../fbx-loader/tests/fixtures/fixture-ascii-layered-twin.fbx");
    let invalid = original.replacen(
        "BlendModes: *2 { a: 0, 4 }",
        "BlendModes: *2 { a: 0, 4 }\n BlendModes: *2 { a: 0, 4 }",
        1,
    );
    assert_ne!(invalid, original);
    assert!(editor_raw::acquire(invalid.as_bytes()).is_err());
    assert!(editor_raw::acquire_texture_sampler_evidence(invalid.as_bytes()).is_err());
}

#[test]
fn ascii_static_and_skeleton_step_match_independent_binary_twins() {
    use m2m_fbx_transfer::{
        decode_static_scene, ordinary_animation_source::decode_skeleton_animation,
    };
    const STATIC_ASCII: &[u8] = include_bytes!("fixtures/ascii-static.fbx");
    const STATIC_BINARY: &[u8] = include_bytes!(
        "../../fbx-loader/tests/fixtures/generic-unit-axis/metre-y.fbx"
    );
    const STEP_ASCII: &[u8] = include_bytes!("fixtures/ascii-step.fbx");
    const STEP_BINARY: &[u8] = include_bytes!("fixtures/one-bone-native-step.fbx");
    let mut a = serde_json::to_value(decode_static_scene(STATIC_ASCII).unwrap()).unwrap();
    let mut b = serde_json::to_value(decode_static_scene(STATIC_BINARY).unwrap()).unwrap();
    a.as_object_mut().unwrap().remove("source_sha256").unwrap();
    b.as_object_mut().unwrap().remove("source_sha256").unwrap();
    assert_eq!(a, b);
    assert!(matches!(
        decode_editor_fbx(STATIC_ASCII),
        Ok(EditorFbxScene::Static(_))
    ));
    let mut a = serde_json::to_value(decode_skeleton_animation(STEP_ASCII).unwrap()).unwrap();
    let mut b = serde_json::to_value(decode_skeleton_animation(STEP_BINARY).unwrap()).unwrap();
    a["geometry"]
        .as_object_mut()
        .unwrap()
        .remove("source_sha256")
        .unwrap();
    b["geometry"]
        .as_object_mut()
        .unwrap()
        .remove("source_sha256")
        .unwrap();
    assert_eq!(a, b);
    assert!(matches!(
        m2m_fbx_transfer::editor_route::decode_animation_source_request(STEP_ASCII),
        Ok(EditorFbxScene::SkeletonAnimation(_))
    ));
}

#[test]
fn actual_ascii_embedded_direct_and_layered_resources_match_binary() {
    use m2m_fbx_transfer::generic_skin_scene::decode_generic_skin;
    const DIRECT_A: &[u8] = include_bytes!("fixtures/ascii-rotated-textured-skin.fbx");
    const DIRECT_B: &[u8] = include_bytes!("fixtures/generic-textured-skin-mapping.fbx");
    const LAYER_A: &[u8] = include_bytes!("fixtures/ascii-layered-skin.fbx");
    const LAYER_B: &[u8] = include_bytes!("fixtures/generic-layered-skin.fbx");
    for (ascii, binary) in [(DIRECT_A, DIRECT_B), (LAYER_A, LAYER_B)] {
        let mut a = serde_json::to_value(decode_generic_skin(ascii).unwrap()).unwrap();
        let mut b = serde_json::to_value(decode_generic_skin(binary).unwrap()).unwrap();
        a["geometry"]
            .as_object_mut()
            .unwrap()
            .remove("source_sha256")
            .unwrap();
        b["geometry"]
            .as_object_mut()
            .unwrap()
            .remove("source_sha256")
            .unwrap();
        assert_eq!(a, b);
        let text = std::str::from_utf8(ascii).unwrap();
        let start = text.find("Content: \"").unwrap() + "Content: \"".len();
        let end = start + text[start..].find('"').unwrap();
        // Noncanonical byte and noncanonical length must fail before
        // permissive upstream base64 can produce a false image.
        let mut malformed = text.to_string();
        malformed.replace_range(start..start + 1, "!");
        assert!(editor_raw::acquire(malformed.as_bytes()).is_err());
        let mut malformed = text.to_string();
        malformed.replace_range(end - 1..end, "");
        assert!(editor_raw::acquire_texture_sampler_evidence(malformed.as_bytes()).is_err());
        let mut malformed = text.to_string();
        let line = &text[start - "Content: \"".len()..end + 1];
        malformed.insert_str(end + 1, &format!("\n {line}"));
        assert!(editor_raw::acquire(malformed.as_bytes()).is_err());
    }
}

#[test]
fn ascii_same_filename_video_alias_cannot_inherit_another_objects_embedded_image() {
    const ORIGINAL: &str = include_str!("fixtures/ascii-rotated-textured-skin.fbx");
    let start = ORIGINAL.find("    Video: 782339938,").unwrap();
    let end = start + ORIGINAL[start..].find("\n    }\n").unwrap() + "\n    }\n".len();
    let alias = ORIGINAL[start..end]
        .lines()
        .filter(|l| !l.trim_start().starts_with("Content:"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("782339938", "782339939")
        .replace("AuthoredColors", "AuthoredAlias")
        + "\n";
    let mut bad = ORIGINAL.to_string();
    bad.insert_str(end, &alias);
    bad = bad.replacen(
        "C: \"OO\", 782339938, 248818115",
        "C: \"OO\", 782339939, 248818115",
        1,
    );
    // Pinned upstream codec intentionally fills absent Video content by
    // matching filenames. The editor must never treat that as authored
    // embedded bytes belonging to this different selected Video object.
    let loose = fbx_rs::load(bad.as_bytes(), &Default::default()).unwrap();
    assert!(!loose.textures()[0].content().is_empty());
    assert!(matches!(
        editor_raw::acquire_texture_sampler_evidence(bad.as_bytes()),
        Err(editor_raw::Error::Capability(
            "ASCII Video embedded content/source identity mismatch"
        ))
    ));
}
