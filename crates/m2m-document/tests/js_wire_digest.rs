//! JS-confirmation digest byte contract: do not reconstruct digest input from
//! serde DTO serialization. Public motion fixtures generated independently
//! using Node JSON.stringify and crypto, checked with OpenSSL and Rust WASM.
//! The original numeric Unicode case remains unchanged.
use m2m_document::AnimationDocument;
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    id: String,
    compact: String,
    sha256: String,
    utf8_bytes: usize,
    compact_library_contains_exact_document: bool,
}
#[test]
fn exact_js_document_wire_is_not_rust_reserialization() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/js-wire-digest-oracle.json")).unwrap();
    assert_eq!(oracle.cases.len(), 3);
    for case in oracle.cases {
        assert_eq!(case.compact.len(), case.utf8_bytes, "{}", case.id);
        assert_eq!(case.sha256.len(), 64);
        assert!(case.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(case.compact_library_contains_exact_document);
        let parsed: AnimationDocument = serde_json::from_str(&case.compact).unwrap();
        parsed
            .validate(&parsed.rig.fingerprint, &parsed.bones)
            .unwrap();
        let reencoded = serde_json::to_string(&parsed).unwrap();
        // Same typed DTO need not have the same key ordering or float spelling.
        // Approval binds exact JS wire bytes, not semantic JSON equivalence.
        assert_ne!(reencoded.as_bytes(), case.compact.as_bytes(), "{}", case.id);
    }
}
