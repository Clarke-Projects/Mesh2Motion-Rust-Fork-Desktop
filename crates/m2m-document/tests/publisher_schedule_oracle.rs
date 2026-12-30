use m2m_document::publisher_schedule::{action, delay};
use serde_json::Value;
fn value(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}
#[test]
fn actual_legacy_publisher_schedule() {
    let v: Value = serde_json::from_str(include_str!(
        "fixtures/publisher-schedule-actual-original.json"
    ))
    .unwrap();
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 156);
    for c in cases {
        let now = value(&c["input"][0]);
        let min = value(&c["input"][1]);
        let disposed = c["disposed"].as_bool().unwrap();
        let pending = c["pending"].as_bool().unwrap();
        let a = if disposed {
            0
        } else {
            action(now, 1000., min, pending)
        };
        assert_eq!(Some(u64::from(a)), c["output"]["action"].as_u64(), "{c}");
        assert_eq!(Some(!disposed), c["output"]["readClock"].as_bool(), "{c}");
        if a == 2 {
            let actual = delay(now, 1000., min);
            let expected = value(&c["output"]["delay"]);
            if expected.is_nan() {
                assert!(actual.is_nan());
            } else {
                assert_eq!(actual.to_bits(), expected.to_bits(), "{c}");
            }
        } else {
            assert!(c["output"]["delay"].is_null());
        }
    }
}
