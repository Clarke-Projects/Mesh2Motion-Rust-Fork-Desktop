use m2m_retarget_map::{resolve_hand_bone, HandSide};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Oracle {
    schema: String,
    source_sha256: String,
    rig_names_fixture_sha256: String,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    names: Vec<Option<String>>,
    left: Option<usize>,
    right: Option<usize>,
}

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

#[test]
fn actual_legacy_hand_resolver_identity_oracle() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/hand-bone-oracle.json")).unwrap();
    assert_eq!(oracle.schema, "m2m-hand-bone-oracle/v1");
    assert_eq!(oracle.cases.len(), 47);
    // Immutable original source at b89b86a, before the live WASM adapter.
    assert_eq!(
        oracle.source_sha256,
        "88282eb7fcb7370663e5804b3f8b705f0b00cff34b50c30366d237d97689310a"
    );
    assert_eq!(
        oracle.rig_names_fixture_sha256,
        digest(include_bytes!("fixtures/ts-oracle.json"))
    );
    for case in oracle.cases {
        let names = case
            .names
            .iter()
            .map(|name| name.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(
            resolve_hand_bone(&names, HandSide::Left),
            case.left,
            "{} left",
            case.name
        );
        assert_eq!(
            resolve_hand_bone(&names, HandSide::Right),
            case.right,
            "{} right",
            case.name
        );
    }
}
