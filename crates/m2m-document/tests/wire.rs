use m2m_document::{
    rig_identity_v1, AnimationDocument, RigRestBone, ANIMATION_DOCUMENT_SCHEMA, MAX_BONES,
    MAX_CHANNELS, MAX_KEYFRAMES,
};
use serde_json::{json, Value};

// Independently authored public QA motion on the frozen real Human rest
// catalog. Preserve the legacy no-rest wire and current rest-bearing wire
// without distributing historical creative motion documents.
const CURRENT: &str =
    include_str!("fixtures/owned-animation-documents/current.animation-document.json");
const LEGACY: &str =
    include_str!("fixtures/owned-animation-documents/legacy.animation-document.json");
const LEGACY_COMPATIBLE: &str =
    include_str!("fixtures/owned-animation-documents/legacy-compatible.animation-document.json");
const FINGERPRINT: &str = "e02f544092433209e1360d242ed35e969bb50688d12cdc7136c5a51b61e4280a";

#[test]
fn golden_current_and_legacy_documents_keep_semantics_and_optional_rest() {
    let legacy: AnimationDocument = serde_json::from_str(LEGACY).unwrap();
    let current: AnimationDocument = serde_json::from_str(CURRENT).unwrap();
    let legacy_compatible: AnimationDocument = serde_json::from_str(LEGACY_COMPATIBLE).unwrap();
    assert_eq!(current.schema_version, ANIMATION_DOCUMENT_SCHEMA);
    assert_eq!(current.rig.fingerprint, FINGERPRINT);
    assert_eq!(legacy.rig.fingerprint, FINGERPRINT);
    // All documents use the same frozen real Human bone catalog.
    assert_eq!(current.bones.len(), 66);
    assert_eq!(legacy.bones, current.bones);
    assert_eq!(current.channels.len(), 16);
    assert_eq!(legacy.channels.len(), 11);
    assert_eq!(current.rest_transforms.as_ref().unwrap().len(), 66);
    assert_eq!(legacy.rest_transforms, None);
    assert_eq!(current.revision, 19);
    assert_eq!(legacy.revision, 1);
    assert_eq!(legacy_compatible.revision, 13);
    assert_eq!(legacy_compatible.channels.len(), 13);
    assert_eq!(legacy_compatible.bones, current.bones);
    assert_eq!(legacy_compatible.rig.fingerprint, FINGERPRINT);
    assert_eq!(legacy_compatible.rest_transforms, current.rest_transforms);
    let rest_bones: Vec<_> = current
        .bones
        .iter()
        .zip(current.rest_transforms.as_ref().unwrap())
        .map(|(bone, rest)| RigRestBone {
            name: bone.display_name.clone(),
            parent: bone
                .parent_id
                .as_ref()
                .map(|parent| current.bones.iter().position(|b| &b.id == parent).unwrap()),
            rest: rest.clone(),
        })
        .collect();
    let identity = rig_identity_v1("human", &rest_bones).unwrap();
    assert_eq!(identity.fingerprint, FINGERPRINT);
    assert_eq!(identity.bones, current.bones);
    for document in [current.clone(), legacy.clone(), legacy_compatible] {
        document.validate(FINGERPRINT, &current.bones).unwrap();
        let value = serde_json::to_value(&document).unwrap();
        assert_eq!(
            value.get("rest_transforms").is_some(),
            document.rest_transforms.is_some()
        );
        assert_eq!(value["bones"][0]["parent_id"], Value::Null);
        let roundtrip: AnimationDocument = serde_json::from_value(value).unwrap();
        assert_eq!(roundtrip, document);
    }
}

#[test]
fn exact_serde_shape_and_error_order_stay_frozen() {
    let mut value: Value = serde_json::from_str(CURRENT).unwrap();
    value["unexpected"] = json!(true);
    assert!(serde_json::from_value::<AnimationDocument>(value.clone()).is_err());
    value.as_object_mut().unwrap().remove("unexpected");
    value["channels"][0]["keyframes"][0]["interpolation"] = json!("cubic");
    assert!(serde_json::from_value::<AnimationDocument>(value).is_err());
    let mut invalid: AnimationDocument = serde_json::from_str(CURRENT).unwrap();
    let catalog = invalid.bones.clone();
    invalid.schema_version = "animation-document/v0".into();
    invalid.rig.fingerprint = "forged".into();
    invalid.clip.name = " ".into();
    invalid.clip.duration_seconds = f64::INFINITY;
    invalid.revision = 0;
    invalid.channels.clear();
    assert_eq!(
        invalid.validate(FINGERPRINT, &catalog).unwrap_err(),
        vec![
            "unsupported schema_version",
            "rig fingerprint mismatch",
            "fingerprint must be 64 hexadecimal characters",
            "invalid clip name",
            "duration must satisfy 0 < d <= 3600 seconds",
            "revision must be positive",
        ]
    );
    assert_eq!((MAX_BONES, MAX_CHANNELS, MAX_KEYFRAMES), (256, 512, 4096));
}

#[test]
fn characterize_current_optional_null_as_omitted_not_synthetic_rest() {
    let mut value: Value = serde_json::from_str(LEGACY).unwrap();
    value["rest_transforms"] = Value::Null;
    let document: AnimationDocument = serde_json::from_value(value).unwrap();
    assert_eq!(document.rest_transforms, None);
    assert!(serde_json::to_value(document)
        .unwrap()
        .get("rest_transforms")
        .is_none());
}
