//! Bit-exact parity for the hand-bone removal kernel
//! ([`m2m_rig_catalog::hand_bone_removal`]) against the frozen TS oracle
//! (`tests/fixtures/hand_helper_oracle_frozen.json`), captured by running the ACTUAL
//! `HandHelper.modify_hand_skeleton` against a synthetic Three `Bone` armature for
//! every (hand_type, bone_name) pair. M2M-035 row 174.
//!
//! The oracle froze the TypeScript CODE (not its comments): e.g. ThumbAndIndex keeps
//! thumb+middle even though the source comment claims "thumb and index", and the
//! end-tip keyword is `leaf`, not `tip`. These parity tests are the contract.

use std::fs;

use m2m_rig_catalog::hand_bone_removal::should_remove_hand_bone;
use m2m_rig_catalog::HandSkeletonType;
use serde_json::Value;

fn oracle_path() -> String {
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/hand_helper_oracle_frozen.json"
    )
    .to_string()
}

fn parse_hand_type(s: &str) -> HandSkeletonType {
    match s {
        "all-fingers" => HandSkeletonType::AllFingers,
        "thumb-and-index" => HandSkeletonType::ThumbAndIndex,
        "simplified-hand" => HandSkeletonType::SimplifiedHand,
        "single-bone" => HandSkeletonType::SingleBone,
        other => panic!("unknown hand type in oracle: {other}"),
    }
}

#[test]
fn hand_helper_removal_parity_with_frozen_oracle() {
    let raw = fs::read_to_string(oracle_path()).expect("frozen oracle missing");
    let oracle: Value = serde_json::from_str(&raw).expect("oracle is not valid JSON");
    let table = oracle["removal_table"]
        .as_object()
        .expect("removal_table must be a JSON object");

    let mut checked = 0usize;
    for (key, expected) in table {
        let expected_removed = expected
            .as_bool()
            .unwrap_or_else(|| panic!("non-bool removal value for {key}"));
        let (ht, name) = key
            .split_once("::")
            .unwrap_or_else(|| panic!("oracle key missing '::' separator: {key}"));
        let hand_type = parse_hand_type(ht);
        let actual = should_remove_hand_bone(name, hand_type);
        assert_eq!(actual, expected_removed, "parity mismatch for {key}");
        checked += 1;
    }
    // 4 hand types x 44 adversarial bone names.
    assert_eq!(checked, 176, "expected 176 oracle entries");
}

#[test]
fn oracle_covers_every_hand_skeleton_type() {
    let raw = fs::read_to_string(oracle_path()).expect("frozen oracle missing");
    let oracle: Value = serde_json::from_str(&raw).expect("oracle JSON");
    let hand_types = oracle["hand_types"].as_array().expect("hand_types array");

    let mut parsed: Vec<HandSkeletonType> = Vec::new();
    for ht in hand_types {
        parsed.push(parse_hand_type(
            ht.as_str().expect("hand type must be a string"),
        ));
    }
    assert_eq!(
        parsed.len(),
        HandSkeletonType::ALL.len(),
        "oracle hand-type count must match the Rust enum"
    );
    for variant in HandSkeletonType::ALL {
        assert!(
            parsed.contains(&variant),
            "oracle is missing hand type {variant:?}"
        );
    }
}
