use m2m_rig_catalog::license::{variation_license_description, UNKNOWN_LICENSE};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    name: String,
    description: Option<String>,
}

const CORRECTED: &[&str] = &[
    "  constructor  ",
    "__proto__",
    "cc-by-nc",
    "cc-by-nc-sa",
    "cc-by-nd",
    "CC-BY-NC-ND",
    "cc0-ish",
    "cc-by-ish",
    "cc0 cc-by",
    "cc-by-sa cc-by",
];

#[test]
fn original_asset_labels_and_conservative_unknowns() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/variation-license-oracle.json")).unwrap();
    assert_eq!(cases.len(), 22);
    for case in cases {
        let expected = if CORRECTED.contains(&case.name.as_str()) {
            UNKNOWN_LICENSE
        } else {
            case.description.as_deref().unwrap()
        };
        assert_eq!(
            variation_license_description(&case.name),
            expected,
            "{}",
            case.name
        );
    }
}
