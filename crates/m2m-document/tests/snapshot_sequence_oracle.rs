use m2m_document::snapshot_sequence::{advance_sequence, recover_sequence};
use serde_json::Value;

fn bits(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}
#[test]
fn actual_legacy_snapshot_sequence_decisions() {
    let fixture: Value = serde_json::from_str(include_str!(
        "fixtures/snapshot-sequence-actual-original.json"
    ))
    .unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 39);
    for c in cases {
        let mut current = recover_sequence(bits(&c["observed"]));
        assert_eq!(current.to_bits(), bits(&c["initial"]).to_bits());
        for v in c["next"].as_array().unwrap() {
            current = advance_sequence(current);
            assert_eq!(current.to_bits(), bits(v).to_bits(), "{}", c["raw"]);
        }
        let reload_observed = if c["noStorage"] == true || c["failRead"] == true {
            0.0
        } else if c["failWrite"] == true {
            bits(&c["observed"])
        } else {
            // JS storage writes the safe-integer decimal; -0 advances before write.
            current
        };
        let reloaded = recover_sequence(reload_observed);
        assert_eq!(reloaded.to_bits(), bits(&c["reloadInitial"]).to_bits());
        assert_eq!(
            advance_sequence(reloaded).to_bits(),
            bits(&c["reloadNext"]).to_bits()
        );
    }
}
