use m2m_document::viewport_measurement::{
    aspect, extent, has_extent, pixel_ratio, size_changed, MAX_PIXEL_RATIO,
};
use serde_json::{json, Value};

fn f64_bits(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}
fn bits(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}
/// JS engines may canonicalize NaN differently. Only NaN classification,
/// not sign/payload, has meaning for explicit invalid measurements.
fn normalize_nans(v: &mut Value) {
    match v {
        Value::Array(values) => values.iter_mut().for_each(normalize_nans),
        Value::Object(map) => map.values_mut().for_each(normalize_nans),
        Value::String(s)
            if s.len() == 16
                && u64::from_str_radix(s, 16).is_ok_and(|v| f64::from_bits(v).is_nan()) =>
        {
            *s = "NaN".into();
        }
        _ => {}
    }
}
#[test]
fn actual_legacy_viewport_resize_measurements() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/viewport-measurement-actual-original.json"
    ))
    .unwrap();
    let cases = f["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 301);
    assert_eq!(f["max"].as_f64().unwrap(), MAX_PIXEL_RATIO);
    for c in cases {
        let v = c["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(f64_bits)
            .collect::<Vec<_>>();
        let (w, h, pw, ph, dpr, prior) = (v[0], v[1], v[2], v[3], v[4], v[5]);
        let mut calls = vec![];
        let (mut width, mut height, mut ratio, mut a) = (pw, ph, prior, 1.777);
        if c["disposed"] != true {
            calls.push(json!("width"));
            calls.push(json!("height"));
            if has_extent(w, h) {
                let (nw, nh) = (extent(w), extent(h));
                calls.push(json!("dpr"));
                calls.push(json!("get-ratio"));
                let nr = pixel_ratio(dpr);
                if nr != prior {
                    ratio = nr;
                    calls.push(json!(["set-ratio", bits(nr)]));
                }
                calls.push(json!("get-size"));
                if size_changed(nw, nh, pw, ph) {
                    width = nw;
                    height = nh;
                    a = aspect(nw, nh);
                    calls.push(json!(["set-size", bits(nw), bits(nh), false]));
                    calls.push(json!(["aspect", bits(a)]));
                    calls.push(json!("projection"));
                }
            }
        }
        let mut actual = json!({"calls":calls,"size":[bits(width),bits(height)],"ratio":bits(ratio),"aspect":bits(a)});
        let mut expected = c["output"].clone();
        normalize_nans(&mut actual);
        normalize_nans(&mut expected);
        assert_eq!(actual, expected, "{}", c["input"]);
    }
}
