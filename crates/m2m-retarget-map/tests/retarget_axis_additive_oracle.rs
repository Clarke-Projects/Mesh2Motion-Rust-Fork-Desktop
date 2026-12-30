use m2m_retarget_map::retarget_axis_additive::{axis_additive, AxisAdditiveOutcome, AxisJoint};
use m2m_retarget_map::retarget_transform::Transform;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn f(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}
fn vals<const N: usize>(v: &Value) -> [f64; N] {
    let a = v.as_array().unwrap();
    assert_eq!(a.len(), N);
    std::array::from_fn(|i| f(&a[i]))
}
fn trs(v: &Value) -> Transform {
    let a = vals::<10>(v);
    Transform {
        rot: a[..4].try_into().unwrap(),
        pos: a[4..7].try_into().unwrap(),
        scl: a[7..].try_into().unwrap(),
    }
}
#[test]
fn real_axis_additive_outcomes() {
    let raw = include_str!("fixtures/retarget_axis_additive_oracle.json");
    let root: Value = serde_json::from_str(raw).unwrap();
    let original = include_bytes!("fixtures/AxisAdditive.original.ts.txt");
    assert_eq!(
        root["source_sha256"].as_str().unwrap(),
        Sha256::digest(original)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let cases = root["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 1728);
    let mut max_error: f64 = 0.0;
    let mut bits_exact = 0;
    let mut finite_total = 0;
    let mut active = 0;
    for (i, c) in cases.iter().enumerate() {
        let angle = f(&c["angle"]);
        let axis = c["axis"].as_str().unwrap();
        let present = c["chain"] == "present";
        let j = AxisJoint {
            index: 1,
            parent_world: trs(&c["parent"]),
            local: trs(&c["local"]),
            twist: vals(&c["twist"]),
        };
        let actual = axis_additive(angle, axis, present.then_some(&j));
        let expected = &c["out"];
        match actual {
            AxisAdditiveOutcome::NoRotation => {
                assert_eq!(angle, 0.0);
                assert!(expected.is_null());
                assert_eq!(c["warnings"], 0);
                assert_eq!(c["logs"], 0);
                assert_eq!(c["worldCalls"], 0);
            }
            AxisAdditiveOutcome::MissingChain => {
                assert!(!present);
                assert!(expected.is_null());
                assert_eq!(c["warnings"], 1);
                assert_eq!(c["logs"], 0);
                assert_eq!(c["worldCalls"], 0);
            }
            AxisAdditiveOutcome::UnsupportedAxis => {
                assert!(present && axis != "y");
                assert!(expected.is_null());
                assert_eq!(c["warnings"], 0);
                assert_eq!(c["logs"], 1);
                assert_eq!(c["worldCalls"], 1);
            }
            AxisAdditiveOutcome::Rotation { index, rotation } => {
                active += 1;
                assert_eq!(expected["index"], index);
                assert_eq!(c["rotationCalls"], 1);
                assert_eq!(c["worldCalls"], 1);
                assert_eq!(c["warnings"], 0);
                assert_eq!(c["logs"], 0);
                for (a, e) in rotation.into_iter().zip(vals::<4>(&expected["rotation"])) {
                    if e.is_nan() {
                        assert!(a.is_nan(), "case {i}");
                        continue;
                    }
                    assert!(e.is_finite() && a.is_finite(), "case {i}");
                    finite_total += 1;
                    if a.to_bits() == e.to_bits() {
                        bits_exact += 1;
                    }
                    let err = (a - e).abs();
                    max_error = max_error.max(err);
                    assert_eq!(
                        a.to_bits(),
                        e.to_bits(),
                        "case {i} error {err} actual {a} expected {e}"
                    );
                }
            }
        }
        assert_eq!(
            c["rotationCalls"].as_u64().unwrap(),
            if matches!(actual, AxisAdditiveOutcome::Rotation { .. }) {
                1
            } else {
                0
            }
        );
    }
    assert_eq!(active, 216);
    assert_eq!(finite_total, 720);
    assert_eq!(bits_exact, finite_total);
    assert_eq!(max_error, 0.0);
    eprintln!("{active} applied rotations; {bits_exact}/{finite_total} finite components bit-exact, max error {max_error:e}");
}
