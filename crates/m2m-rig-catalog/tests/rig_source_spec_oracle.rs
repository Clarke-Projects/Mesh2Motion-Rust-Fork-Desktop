//! Full-catalog parity for the rig-source resolution core against the frozen TS oracle
//! (`FROZEN_ORACLE_RIG_SOURCE_SPEC_20261227.json`, sha256 `16b888348ed6dc0d…`), captured
//! from the ACTUAL TS functions running against the REAL shipped catalog. M2M-035 rows
//! 285/286.
//!
//! The catalog under test is `bundled_catalog()` — the same shipped manifest+settings the
//! WASM bridge (`rustRigCatalogEntries`) serves, so this is a genuine Rust-vs-TS
//! cross-check, not a self-comparison.

mod common;
use std::collections::BTreeMap;

use m2m_rig_catalog::bundled_catalog;
use m2m_rig_catalog::historical_evidence::historical_evidence;
use m2m_rig_catalog::rig_source_spec::{
    list_rig_sources, preflight_historical_rig, private_source_choices, resolve_historical_rig,
    resolve_rig_source, BoneIdentity, HistoricalCandidate, HistoricalResolution, SavedDocument,
    SavedRig, StagedCatalog, StagedRig, LEGACY_AUTHORING_SOURCE_ID, REFERENCE_SOURCE_ID,
};
use serde_json::Value;

fn oracle() -> Value {
    let mut oracle: Value =
        serde_json::from_str(include_str!("fixtures/rig_source_spec_frozen.json"))
            .expect("fixture json");
    let scope = common::publication_scope();
    for (family, ids) in scope["withheld"].as_object().unwrap() {
        let exp = &mut oracle["resolution"]["per_family"][family];
        for id in ids.as_array().unwrap() {
            let id = id.as_str().unwrap();
            assert!(exp["variants"]
                .as_object_mut()
                .unwrap()
                .remove(id)
                .is_some());
            assert!(exp["private_choices"]
                .as_object_mut()
                .unwrap()
                .remove(&format!("qa-variant-{id}"))
                .is_some());
            let list = exp["list"].as_array_mut().unwrap();
            let count = list.len();
            list.retain(|spec| spec["variation_id"].as_str() != Some(id));
            assert_eq!(count - list.len(), 1);
        }
    }
    oracle
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serialize")
}

/// serde_json distinguishes `Number(0.0)` (float) from `Number(0)` (int), but the TS
/// oracle emits whole numbers as ints while the Rust `f64` fields serialize as floats.
/// In JS both are the same number, so normalize whole-valued floats to ints on BOTH
/// sides before comparing (semantically correct for the JS-origin oracle).
fn normalize_numbers(value: &Value) -> Value {
    match value {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.is_finite() && f == f.trunc() && f.abs() < 1e15 {
                    return Value::Number(serde_json::Number::from(f as i64));
                }
            }
            value.clone()
        }
        Value::Array(items) => Value::Array(items.iter().map(normalize_numbers).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), normalize_numbers(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Every real family: reference / legacy / full list / each variant / private choices.
#[test]
fn resolution_matches_frozen_oracle() {
    let catalog = bundled_catalog().expect("bundled catalog");
    let oracle = oracle();
    let per_family = &oracle["resolution"]["per_family"];
    let families = oracle["resolution"]["families"]
        .as_array()
        .expect("families array");
    assert_eq!(families.len(), per_family.as_object().expect("map").len());

    for family_val in families {
        let family = family_val.as_str().expect("family str");
        let expected = &per_family[family];

        let got = resolve_rig_source(&catalog, family, REFERENCE_SOURCE_ID);
        assert_eq!(
            normalize_numbers(&to_value(&got)),
            normalize_numbers(&expected["reference"]),
            "{family} reference"
        );

        let got = resolve_rig_source(&catalog, family, LEGACY_AUTHORING_SOURCE_ID);
        assert_eq!(
            normalize_numbers(&to_value(&got)),
            normalize_numbers(&expected["legacy"]),
            "{family} legacy"
        );

        let got = list_rig_sources(&catalog, family);
        assert_eq!(
            normalize_numbers(&to_value(&got)),
            normalize_numbers(&expected["list"]),
            "{family} list"
        );

        for (name, exp) in expected["variants"].as_object().expect("variants map") {
            let got = resolve_rig_source(&catalog, family, &format!("variant/{name}"));
            assert_eq!(
                normalize_numbers(&to_value(&got)),
                normalize_numbers(exp),
                "{family} variant {name}"
            );
        }

        let got = private_source_choices(&catalog, family).expect("valid private choices");
        let mut got_map = serde_json::Map::new();
        for (id, spec) in &got {
            got_map.insert(id.clone(), to_value(spec));
        }
        assert_eq!(
            normalize_numbers(&Value::Object(got_map)),
            normalize_numbers(&expected["private_choices"]),
            "{family} private_choices"
        );
    }
}

/// Unknown family and bogus source ids resolve to nothing / empty list.
#[test]
fn unknown_and_bogus_match_oracle() {
    let catalog = bundled_catalog().expect("catalog");
    let oracle = oracle();

    let got = resolve_rig_source(&catalog, "nonexistent-family", REFERENCE_SOURCE_ID);
    assert_eq!(
        to_value(&got),
        oracle["resolution"]["unknown_family"]["resolve"]
    );
    let got = list_rig_sources(&catalog, "nonexistent-family");
    assert_eq!(
        to_value(&got),
        oracle["resolution"]["unknown_family"]["list"]
    );

    let first = oracle["resolution"]["families"][0]
        .as_str()
        .expect("first family");
    let got = resolve_rig_source(&catalog, first, "bogus");
    assert_eq!(
        to_value(&got),
        oracle["resolution"]["bogus_source"]["resolve"]
    );
    let got = resolve_rig_source(&catalog, first, "variant/nonexistent");
    assert_eq!(
        to_value(&got),
        oracle["resolution"]["bogus_source"]["variant_nonexistent"]
    );
}

/// Historical resolution for every evidence family (reference + legacy fingerprints),
/// plus unknown-family and wrong-fingerprint refusals.
#[test]
fn historical_matches_frozen_oracle() {
    let catalog = bundled_catalog().expect("catalog");
    let oracle = oracle();
    let per_family = &oracle["historical"]["per_family"];

    for (family, expected) in per_family.as_object().expect("map") {
        let evidence = historical_evidence(family).expect("evidence family");
        let got = resolve_historical_rig(&catalog, family, evidence.reference_fingerprint);
        assert_eq!(
            to_value(&got),
            expected["reference"],
            "{family} reference candidate"
        );
        let got = resolve_historical_rig(&catalog, family, evidence.legacy_fingerprint);
        assert_eq!(
            to_value(&got),
            expected["legacy"],
            "{family} legacy candidate"
        );
    }

    let got = resolve_historical_rig(&catalog, "nonexistent-family", "any");
    assert_eq!(to_value(&got), oracle["historical"]["unknown_family"]);
    let got = resolve_historical_rig(&catalog, "human", "wrong-fingerprint");
    assert_eq!(to_value(&got), oracle["historical"]["wrong_fp"]);
}

/// preflight_historical_rig: every branch (verified, source/asset/live-identity/bone
/// topology mismatch, legacy verified) against the synthetic snake oracle inputs.
#[test]
fn preflight_matches_frozen_oracle() {
    let catalog = bundled_catalog().expect("catalog");
    let oracle = oracle();
    let snake = "snake";
    let evidence = historical_evidence(snake).expect("snake evidence");

    let ref_candidate =
        match resolve_historical_rig(&catalog, snake, evidence.reference_fingerprint) {
            HistoricalResolution::Candidate(candidate) => candidate,
            other => panic!("snake reference candidate expected, got {other:?}"),
        };
    let legacy_candidate =
        match resolve_historical_rig(&catalog, snake, evidence.legacy_fingerprint) {
            HistoricalResolution::Candidate(candidate) => candidate,
            other => panic!("snake legacy candidate expected, got {other:?}"),
        };

    let synth_bones = |count: u32| {
        (0..count)
            .map(|i| BoneIdentity {
                id: format!("bone_{i}"),
                display_name: format!("Bone {i}"),
                index: i as i64,
                parent_id: if i > 0 {
                    Some(format!("bone_{}", i - 1))
                } else {
                    None
                },
            })
            .collect::<Vec<_>>()
    };
    let digests = |candidate: &HistoricalCandidate| -> BTreeMap<String, String> {
        candidate
            .assets
            .iter()
            .map(|a| (a.path.to_string(), a.sha256.to_string()))
            .collect()
    };

    let saved_ref = SavedDocument {
        rig: SavedRig {
            identifier: snake.to_string(),
            fingerprint: evidence.reference_fingerprint.to_string(),
        },
        bones: synth_bones(ref_candidate.expected_bone_count),
    };
    let staged_ref = StagedRig {
        source: ref_candidate.source.clone(),
        asset_digests: digests(&ref_candidate),
        catalog: StagedCatalog {
            rig: SavedRig {
                identifier: snake.to_string(),
                fingerprint: evidence.reference_fingerprint.to_string(),
            },
            bones: synth_bones(ref_candidate.expected_bone_count),
        },
    };

    // verified
    assert_eq!(
        to_value(&preflight_historical_rig(&catalog, &saved_ref, &staged_ref)),
        oracle["preflight"]["snake_reference_verified"]
    );

    // source mismatch: stage the legacy source instead of the expected reference source.
    let legacy_source =
        resolve_rig_source(&catalog, snake, LEGACY_AUTHORING_SOURCE_ID).expect("legacy source");
    assert_eq!(
        to_value(&preflight_historical_rig(
            &catalog,
            &saved_ref,
            &StagedRig {
                source: legacy_source,
                ..staged_ref.clone()
            }
        )),
        oracle["preflight"]["snake_source_mismatch"]
    );

    // asset mismatch: wrong sha256 for the first expected asset (matches the capture's i===0).
    let mut bad_digests = digests(&ref_candidate);
    bad_digests.insert(
        ref_candidate.assets[0].path.to_string(),
        "deadbeef".to_string(),
    );
    assert_eq!(
        to_value(&preflight_historical_rig(
            &catalog,
            &saved_ref,
            &StagedRig {
                asset_digests: bad_digests,
                ..staged_ref.clone()
            }
        )),
        oracle["preflight"]["snake_asset_mismatch"]
    );

    // live identity mismatch: staged catalog fingerprint differs.
    let mut bad_catalog = staged_ref.catalog.clone();
    bad_catalog.rig.fingerprint = "wrong-fingerprint".to_string();
    assert_eq!(
        to_value(&preflight_historical_rig(
            &catalog,
            &saved_ref,
            &StagedRig {
                catalog: bad_catalog,
                ..staged_ref.clone()
            }
        )),
        oracle["preflight"]["snake_live_identity_mismatch"]
    );

    // bone topology mismatch: one saved bone id differs.
    let mut bad_bones = saved_ref.bones.clone();
    bad_bones[3].id = "wrong-bone".to_string();
    assert_eq!(
        to_value(&preflight_historical_rig(
            &catalog,
            &SavedDocument {
                bones: bad_bones,
                ..saved_ref.clone()
            },
            &staged_ref
        )),
        oracle["preflight"]["snake_bone_topology_mismatch"]
    );

    // legacy candidate verified path.
    let saved_legacy = SavedDocument {
        rig: SavedRig {
            identifier: snake.to_string(),
            fingerprint: evidence.legacy_fingerprint.to_string(),
        },
        bones: synth_bones(legacy_candidate.expected_bone_count),
    };
    let staged_legacy = StagedRig {
        source: legacy_candidate.source.clone(),
        asset_digests: digests(&legacy_candidate),
        catalog: StagedCatalog {
            rig: SavedRig {
                identifier: snake.to_string(),
                fingerprint: evidence.legacy_fingerprint.to_string(),
            },
            bones: synth_bones(legacy_candidate.expected_bone_count),
        },
    };
    assert_eq!(
        to_value(&preflight_historical_rig(
            &catalog,
            &saved_legacy,
            &staged_legacy
        )),
        oracle["preflight"]["snake_legacy_verified"]
    );
}
