//! Actual TypeScript oracle; exact IEEE bit strings preserve -0/NaN/Inf.
use m2m_document::{identity_quaternion, lerp_vector, normalize_quaternion, slerp_quaternion};
use serde::Deserialize;

#[derive(Deserialize)]
struct Corpus {
    schema: String,
    source_sha256: String,
    case_count: usize,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    id: String,
    operation: String,
    a: Vec<String>,
    b: Vec<String>,
    t: String,
    expected: Expected,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Expected {
    Values { values: Vec<String> },
    Error { error: String },
}
fn value(bits: &str) -> f64 {
    assert_eq!(bits.len(), 16);
    f64::from_bits(u64::from_str_radix(bits, 16).unwrap())
}
fn ordered_bits(value: f64) -> u64 {
    let bits = value.to_bits();
    if bits >> 63 == 0 {
        bits | (1 << 63)
    } else {
        !bits
    }
}

#[test]
fn exact_actual_typescript_convention_corpus() {
    let corpus: Corpus = serde_json::from_str(include_str!("fixtures/conventions-oracle.json"))
        .expect("independent TypeScript oracle JSON");
    assert_eq!(corpus.schema, "m2m-conventions-number-bits/v1");
    assert_eq!(
        corpus.source_sha256,
        "30aa578109b84eca337fbdbf48d64635c147d90593689d0e35deac711630538a"
    );
    assert_eq!(corpus.case_count, 259);
    assert_eq!(corpus.cases.len(), corpus.case_count);
    let mut ids = std::collections::BTreeSet::new();
    let mut counts = std::collections::BTreeMap::new();
    let mut error_count = 0;
    let mut trig_max_abs = 0.0f64;
    let mut trig_max_ulp = 0u64;
    for case in corpus.cases {
        assert!(
            ids.insert(case.id.clone()),
            "duplicate oracle identity: {}",
            case.id
        );
        *counts.entry(case.operation.clone()).or_insert(0usize) += 1;
        let a: Vec<_> = case.a.iter().map(|x| value(x)).collect();
        let b: Vec<_> = case.b.iter().map(|x| value(x)).collect();
        let t = value(&case.t);
        let result = match case.operation.as_str() {
            "identity" => Ok(identity_quaternion().to_vec()),
            "normalize" => normalize_quaternion(&a).map(|q| q.to_vec()),
            "slerp" => slerp_quaternion(&a, &b, t).map(|q| q.to_vec()),
            "lerp" => lerp_vector(&a, &b, t),
            other => panic!("unknown oracle operation: {other}"),
        };
        match case.expected {
            Expected::Error { error } => {
                error_count += 1;
                assert_eq!(result.unwrap_err().to_string(), error, "{}", case.id);
            }
            Expected::Values { values } => {
                let actual = result.unwrap_or_else(|error| panic!("{}: {error}", case.id));
                assert_eq!(actual.len(), values.len(), "{} arity", case.id);
                for (i, (actual, expected)) in actual.into_iter().zip(values).enumerate() {
                    let expected = value(&expected);
                    if expected.is_nan() {
                        // JS does not prescribe a NaN payload.
                        assert!(actual.is_nan(), "{}[{i}] expected NaN", case.id);
                    } else if case.operation != "slerp" || !expected.is_finite() {
                        // Sqrt/basic f64 arithmetic, signed zero and infinities
                        // must match the source bit-for-bit. No broad tolerance.
                        assert_eq!(actual.to_bits(), expected.to_bits(), "{}[{i}]", case.id);
                    } else {
                        // JS and native standard libraries may independently
                        // round sin/acos. Compare quaternion *components*, not
                        // rotations up to sign, and keep a tight absolute bound.
                        assert!(actual.is_finite(), "{}[{i}] non-finite slerp", case.id);
                        if actual == 0.0 && expected == 0.0 {
                            assert_eq!(
                                actual.to_bits(),
                                expected.to_bits(),
                                "{}[{i}] signed zero",
                                case.id
                            );
                        }
                        let delta = (actual - expected).abs();
                        trig_max_abs = trig_max_abs.max(delta);
                        trig_max_ulp =
                            trig_max_ulp.max(ordered_bits(actual).abs_diff(ordered_bits(expected)));
                        assert!(delta <= 8.0 * f64::EPSILON, "{}[{i}]: actual={actual:.17e}, expected={expected:.17e}, delta={delta:.17e}", case.id);
                    }
                }
            }
        }
    }
    assert_eq!(
        counts,
        std::collections::BTreeMap::from([
            ("identity".to_owned(), 1),
            ("lerp".to_owned(), 80),
            ("normalize".to_owned(), 81),
            ("slerp".to_owned(), 97),
        ])
    );
    assert_eq!(error_count, 20);
    eprintln!("259 actual TS cases, 20 exact failures; max slerp absolute delta={trig_max_abs:.17e}; max ULP distance={trig_max_ulp}");
}
