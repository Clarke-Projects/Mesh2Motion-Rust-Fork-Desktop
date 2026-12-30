use m2m_document::{
    create_empty_document, rig_identity_v1, with_animation_channel, with_channel, AnimationChannel,
    AnimationDocument, AnimationRestTransform, DocumentCandidateContext, LiveRigCatalog,
    RigIdentityError, RigRestBone, ValidationState,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Oracle {
    schema: String,
    creation: Vec<Creation>,
    edits: Vec<Edit>,
}
#[derive(Deserialize)]
struct Creation {
    name: String,
    rig: String,
    bones: Vec<Bone>,
    clip: String,
    duration_bits: String,
    expected: Value,
    native_refusal: Option<String>,
    native_state: Option<String>,
}
#[derive(Clone, Deserialize)]
struct Bone {
    name: String,
    parent: Option<usize>,
    rest: AnimationRestTransform,
}
#[derive(Deserialize)]
struct Edit {
    name: String,
    input: AnimationDocument,
    channel: AnimationChannel,
    method: String,
    expected: Value,
    native_state: Option<String>,
    trusted_rig: String,
}
fn oracle() -> Oracle {
    serde_json::from_str(include_str!("fixtures/create-oracle.json")).unwrap()
}
fn rest(bones: &[Bone]) -> Vec<RigRestBone> {
    bones
        .iter()
        .map(|b| RigRestBone {
            name: b.name.clone(),
            parent: b.parent,
            rest: b.rest.clone(),
        })
        .collect()
}
/// JSON number spellings differ between JS and serde (e.g. 1 vs 1.0).
/// Compare exact value/key/array semantics, not raw JS wire serialization.
fn exact_json_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            if let (Some(a), Some(b)) = (a.as_u64(), b.as_u64()) {
                a == b
            } else {
                a.as_f64() == b.as_f64()
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| exact_json_value(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, value)| {
                    b.get(key)
                        .is_some_and(|expected| exact_json_value(value, expected))
                })
        }
        _ => a == b,
    }
}
fn assert_document(
    actual: &AnimationDocument,
    mut expected: Value,
    native_state: Option<&str>,
    name: &str,
) {
    let state = native_state.unwrap_or_else(|| expected["validation"]["state"].as_str().unwrap());
    assert_eq!(
        actual.validation.state,
        if state == "valid" {
            ValidationState::Valid
        } else {
            ValidationState::Invalid
        },
        "{name}"
    );
    if actual.validation.state == ValidationState::Valid {
        assert!(actual.validation.errors.is_empty(), "{name}");
    } else {
        assert!(!actual.validation.errors.is_empty(), "{name}");
    }
    let mut actual = serde_json::to_value(actual).unwrap();
    // In the invalid domain, Rust diagnostics and stricter authoritative-context
    // checks intentionally differ from TS's text. Compare all remaining payload.
    actual.as_object_mut().unwrap().remove("validation");
    expected.as_object_mut().unwrap().remove("validation");
    assert!(
        exact_json_value(&actual, &expected),
        "{name}: actual {actual}; expected {expected}"
    );
}
#[test]
fn actual_ts_empty_document_constructor_oracle() {
    let oracle = oracle();
    assert_eq!(oracle.schema, "m2m-create-oracle/v1");
    assert_eq!(oracle.creation.len(), 14);
    for case in oracle.creation {
        let duration = f64::from_bits(u64::from_str_radix(&case.duration_bits, 16).unwrap());
        let candidate = create_empty_document(&case.rig, &rest(&case.bones), &case.clip, duration);
        if let Some(refusal) = case.native_refusal {
            assert_eq!(refusal, "AmbiguousName");
            assert_eq!(
                candidate,
                Err(RigIdentityError::AmbiguousName),
                "{}",
                case.name
            );
            continue;
        }
        let candidate = candidate.unwrap();
        assert_eq!(candidate.revision, 1, "{}", case.name);
        assert!(candidate.rest_transforms.is_none(), "{}", case.name);
        assert!(candidate.channels.is_empty(), "{}", case.name);
        assert_eq!(
            candidate.clip.duration_seconds.to_bits(),
            duration.to_bits(),
            "{}",
            case.name
        );
        assert_document(
            &candidate,
            case.expected,
            case.native_state.as_deref(),
            &case.name,
        );
    }
}
#[test]
fn actual_ts_append_replace_order_and_metadata_oracle() {
    let oracle = oracle();
    assert_eq!(oracle.edits.len(), 25);
    // Each edit obtains its authoritative context from known synthetic rest
    // input, separately from the input DTO (which may be stale or forged).
    let human = oracle
        .creation
        .iter()
        .find(|c| c.name == "human-valid")
        .unwrap();
    let fox = oracle
        .creation
        .iter()
        .find(|c| c.name == "fox-valid-forward-parent")
        .unwrap();
    let human = rig_identity_v1(&human.rig, &rest(&human.bones)).unwrap();
    let fox = rig_identity_v1(&fox.rig, &rest(&fox.bones)).unwrap();
    for case in oracle.edits {
        let before = case.input.clone();
        let replacement = case.channel.clone();
        let qualified = match case.trusted_rig.as_str() {
            "human" => &human,
            "fox" => &fox,
            _ => panic!("{} unknown trusted rig", case.name),
        };
        let ctx = DocumentCandidateContext {
            rig_identifier: &case.trusted_rig,
            live: LiveRigCatalog {
                fingerprint: &qualified.fingerprint,
                bones: &qualified.bones,
            },
        };
        let edited = match case.method.as_str() {
            "prebuilt" => with_animation_channel(&case.input, case.channel, ctx),
            "parts" => with_channel(
                &case.input,
                &case.channel.bone_id,
                case.channel.property,
                case.channel.keyframes,
                ctx,
            ),
            _ => panic!("{} unknown edit method", case.name),
        };
        assert_eq!(case.input, before, "{} input changed", case.name);
        assert_eq!(
            edited.revision, before.revision,
            "{} revision changed",
            case.name
        );
        assert_eq!(
            edited.rest_transforms, before.rest_transforms,
            "{} optional rest changed",
            case.name
        );
        assert_eq!(
            edited.channels.last(),
            Some(&replacement),
            "{} replacement not at end",
            case.name
        );
        let matches = edited
            .channels
            .iter()
            .filter(|c| c.bone_id == replacement.bone_id && c.property == replacement.property)
            .count();
        assert_eq!(matches, 1, "{} duplicate target remained", case.name);
        if case.name.starts_with("validator-divergence") {
            assert_eq!(case.expected["validation"]["state"], json!("valid"));
            assert_eq!(edited.validation.state, ValidationState::Invalid);
        }
        assert_document(
            &edited,
            case.expected,
            case.native_state.as_deref(),
            &case.name,
        );
    }
}
