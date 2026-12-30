use m2m_document::control_phase::{derive_phase, empty_observation};
use serde_json::Value;

#[test]
fn actual_legacy_control_phase_decisions() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/control-phase-actual-original.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 256);
    for (expected_flags, c) in cases.iter().enumerate() {
        let flags = c["flags"].as_u64().unwrap() as u32;
        assert_eq!(flags as usize, expected_flags);
        assert_eq!(
            derive_phase(flags).unwrap().as_str(),
            c["expected"].as_str().unwrap()
        );
    }
    assert_eq!(empty_observation(), fixture["empty"]);
    assert!(derive_phase(256).is_none());
    assert!(derive_phase(u32::MAX).is_none());
}
