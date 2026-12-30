//! The same synthetic wire cases are executed by the frontend and this test.
//! Expected legacy differences are intentionally visible, never normalized away.
use m2m_document::{AnimationBone, AnimationDocument};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Corpus {
    live_fingerprint: String,
    catalog: Vec<AnimationBone>,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    id: String,
    document: Value,
    rust: String,
    ts: String,
    reason: String,
    catalog: Option<Vec<AnimationBone>>,
    live_fingerprint: Option<String>,
}

#[test]
fn shared_document_validation_characterization() {
    let source = include_str!(
        "fixtures/validation-parity-v1.json"
    );
    let corpus: Corpus = serde_json::from_str(source).expect("synthetic corpus");
    assert_eq!(corpus.cases.len(), 34);
    let mut ids = std::collections::BTreeSet::new();
    let mut mismatches = Vec::new();
    for case in corpus.cases {
        assert!(ids.insert(case.id.clone()), "duplicate fixture ID");
        let verdict = match serde_json::from_value::<AnimationDocument>(case.document) {
            Err(_) => "parse_error",
            Ok(doc) => {
                let expected_fingerprint = case
                    .live_fingerprint
                    .as_deref()
                    .unwrap_or(&corpus.live_fingerprint);
                let expected_catalog = case.catalog.as_deref().unwrap_or(&corpus.catalog);
                let first = doc.validate(expected_fingerprint, expected_catalog);
                assert_eq!(
                    first,
                    doc.validate(expected_fingerprint, expected_catalog),
                    "{} non-deterministic",
                    case.id
                );
                if first.is_ok() {
                    "valid"
                } else {
                    "invalid"
                }
            }
        };
        assert_eq!(verdict, case.rust, "{}: {}", case.id, case.reason);
        if verdict != case.ts {
            mismatches.push(case.id);
        }
    }
    // These are deliberate legacy discrepancies, not a parity claim.
    assert_eq!(
        mismatches.len(),
        11,
        "characterized outcome differences: {mismatches:?}"
    );
}
