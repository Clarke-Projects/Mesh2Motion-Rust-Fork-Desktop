//! Actual original JavaScript formatting oracle with exact f64 bit transport.
use m2m_document::model_analysis_report::format_report_number;
use serde::Deserialize;

#[derive(Deserialize)]
struct Receipt {
    value: String,
    digits: String,
    result: Option<String>,
    error: Option<String>,
}
#[derive(Deserialize)]
struct Oracle {
    receipts: Vec<Receipt>,
}
fn number(bits: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(bits, 16).expect("exact f64 bits"))
}
#[test]
fn actual_legacy_formatting_extreme_values_and_halfway_cases() {
    let oracle: Oracle = serde_json::from_str(include_str!(
        "fixtures/model-analysis-number-exact-oracle.json"
    ))
    .expect("frozen oracle");
    assert_eq!(oracle.receipts.len(), 5971);
    let mut mismatches = Vec::new();
    for row in oracle.receipts {
        let got = format_report_number(number(&row.value), number(&row.digits));
        let expected = match row.error.as_deref() {
            Some("RangeError") => None,
            None => row.result,
            other => panic!("unexpected error {other:?}"),
        };
        if got.ok() != expected {
            mismatches.push((
                row.value.clone(),
                row.digits.clone(),
                expected,
                format_report_number(number(&row.value), number(&row.digits)),
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} exact mismatches: {:?}",
        mismatches.len(),
        &mismatches[..mismatches.len().min(30)]
    );
}
