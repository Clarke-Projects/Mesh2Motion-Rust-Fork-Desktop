use m2m_document::render_failure::{advance, stops};
use serde_json::{json, Value};
#[test]
fn actual_legacy_render_failure_traces() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/render-failure-actual-original.json")).unwrap();
    let cases = f["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 156);
    for c in cases {
        let max = c["maximum"]
            .as_str()
            .map(|s| f64::from_bits(u64::from_str_radix(s, 16).unwrap()))
            .unwrap_or(3.);
        let mut count = 0f64;
        let mut stopped = false;
        let mut actual = vec![];
        for op in c["trace"].as_str().unwrap().chars() {
            let result = match op {
                'F' => {
                    if !stopped {
                        count = advance(count);
                        stopped = stops(count, max);
                    }
                    Some(stopped)
                }
                'S' => {
                    count = 0.;
                    None
                }
                'R' => {
                    count = 0.;
                    stopped = false;
                    None
                }
                'Q' => None,
                _ => panic!("invalid trace"),
            };
            actual.push(json!({"result":result,"stopped":stopped,"count":format!("{:016x}",count.to_bits())}));
        }
        assert_eq!(json!(actual), c["output"], "{c}");
    }
}
