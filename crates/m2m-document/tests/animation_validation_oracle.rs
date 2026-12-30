//! Frozen-oracle gate for the pure animation bone-name validation core.
//!
//! The fixture was captured from the ACTUAL
//! `mesh2motion-app/src/lib/processes/animations-listing/CustomAnimationValidation.ts`
//! (see `CustomAnimationValidationOracle.test.ts`). This gate feeds the Rust
//! kernel the exact same inputs and requires byte-identical results: the
//! extracted bone names, the validate outcome plus full error message, and the
//! formatted mismatch report including the `•` bullet and `', '` joins.
use std::collections::{BTreeMap, BTreeSet};

use m2m_document::animation_validation::{
    extract_bone_name_from_track, format_bone_mismatch_details, validate_bones_match,
    ValidationOutcome,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    schema: String,
    source_sha256: String,
    case_counts: CaseCounts,
    extract_cases: Vec<ExtractCase>,
    validate_cases: Vec<ValidateCase>,
    format_cases: Vec<FormatCase>,
}

#[derive(Deserialize)]
struct CaseCounts {
    extract: usize,
    validate: usize,
    format: usize,
}

#[derive(Deserialize)]
struct ExtractCase {
    id: String,
    track_name: String,
    expected: Option<String>,
}

#[derive(Deserialize)]
struct ValidateCase {
    id: String,
    meshes: Vec<Vec<String>>,
    clips: Vec<Clip>,
    expected: ExpectedOutcome,
}

#[derive(Deserialize)]
struct Clip {
    name: String,
    tracks: Vec<String>,
}

#[derive(Deserialize)]
struct ExpectedOutcome {
    outcome: String,
    message: Option<String>,
}

#[derive(Deserialize)]
struct FormatCase {
    id: String,
    missing: Vec<String>,
    extra: Vec<String>,
    bone_to_clips: Vec<(String, Vec<String>)>,
    expected: String,
}

#[test]
fn exact_actual_typescript_animation_validation_oracle() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/animation-validation-oracle.json"))
            .expect("independent TypeScript oracle JSON");

    // Pin the provenance: schema, the exact TS source this was captured from,
    // and the per-section case counts.
    assert_eq!(oracle.schema, "m2m-animation-validation-oracle/v1");
    assert_eq!(
        oracle.source_sha256,
        "284733cdd39cb0118fde57992a6d1e0aef832839e963cf6d7abc3cf87e899642"
    );
    assert_eq!(oracle.case_counts.extract, 32);
    assert_eq!(oracle.case_counts.validate, 16);
    assert_eq!(oracle.case_counts.format, 7);
    assert_eq!(oracle.extract_cases.len(), oracle.case_counts.extract);
    assert_eq!(oracle.validate_cases.len(), oracle.case_counts.validate);
    assert_eq!(oracle.format_cases.len(), oracle.case_counts.format);

    // ---- extract_bone_name_from_track ----
    let mut seen = BTreeSet::new();
    for case in &oracle.extract_cases {
        assert!(
            seen.insert(case.id.clone()),
            "duplicate oracle identity: {}",
            case.id
        );
        let actual = extract_bone_name_from_track(&case.track_name);
        assert_eq!(
            actual.as_deref(),
            case.expected.as_deref(),
            "extract {}: track_name={:?}",
            case.id,
            case.track_name
        );
    }

    // ---- validate_bones_match (full flow: extraction, sets, ordering, report) ----
    let mut seen = BTreeSet::new();
    for case in &oracle.validate_cases {
        assert!(
            seen.insert(case.id.clone()),
            "duplicate oracle identity: {}",
            case.id
        );
        // Rebuild (clip_name, track_name) in clip-then-track order, exactly as
        // the source iterates `clips.forEach(clip => clip.tracks.forEach(...))`.
        let tracks: Vec<(String, String)> = case
            .clips
            .iter()
            .flat_map(|clip| {
                clip.tracks
                    .iter()
                    .map(move |track| (clip.name.clone(), track.clone()))
            })
            .collect();
        let outcome = validate_bones_match(&case.meshes, &tracks);
        let (outcome_str, message): (&str, Option<&str>) = match &outcome {
            ValidationOutcome::Match => ("match", None),
            ValidationOutcome::NoSkinnedMeshes { message } => ("no_skinned_meshes", Some(message)),
            ValidationOutcome::NoAnimations { message } => ("no_animations", Some(message)),
            ValidationOutcome::Mismatch { message } => ("mismatch", Some(message)),
        };
        assert_eq!(
            outcome_str, case.expected.outcome,
            "validate {} outcome",
            case.id
        );
        assert_eq!(
            message,
            case.expected.message.as_deref(),
            "validate {} message",
            case.id
        );
    }

    // ---- format_bone_mismatch_details (byte-exact report, bullet, joins) ----
    let mut seen = BTreeSet::new();
    for case in &oracle.format_cases {
        assert!(
            seen.insert(case.id.clone()),
            "duplicate oracle identity: {}",
            case.id
        );
        let map: BTreeMap<String, Vec<String>> = case.bone_to_clips.iter().cloned().collect();
        let actual = format_bone_mismatch_details(&case.missing, &case.extra, &map);
        assert_eq!(actual, case.expected, "format {}", case.id);
    }

    eprintln!(
        "{} extract + {} validate + {} format cases: exact parity with the actual TypeScript oracle",
        oracle.case_counts.extract, oracle.case_counts.validate, oracle.case_counts.format
    );
}
