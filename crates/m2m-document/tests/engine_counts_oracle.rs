use m2m_document::engine_counts::{has_model, triangle_add, vertex_add};
use serde_json::{json, Value};
fn val(v: &Value) -> f64 {
    let s = v.as_str().unwrap();
    if s == "NaN" {
        f64::NAN
    } else {
        f64::from_bits(u64::from_str_radix(s, 16).unwrap())
    }
}
fn bits(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else {
        format!("{:016x}", v.to_bits())
    }
}
#[test]
fn actual_legacy_engine_counts() {
    let root: Value =
        serde_json::from_str(include_str!("fixtures/engine-counts-actual-original.json")).unwrap();
    let cases = root["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 90);
    for c in cases {
        let meshes = c["meshes"].as_array().unwrap();
        let mut calls = vec![];
        let mut active = !meshes.is_empty();
        for (i, m) in meshes.iter().enumerate() {
            if m.is_null() || m["position"].is_null() {
                active = false;
                break;
            }
            calls.push(format!("p{i}"));
        }
        let (v, t) = if active {
            let mut v = 0.;
            let mut t = 0.;
            for (i, m) in meshes.iter().enumerate() {
                calls.push(format!("p{i}"));
                v = vertex_add(v, val(&m["position"]));
            }
            for (i, m) in meshes.iter().enumerate() {
                let n = if m["index"].is_null() {
                    calls.push(format!("p{i}"));
                    val(&m["position"])
                } else {
                    calls.push(format!("i{i}"));
                    val(&m["index"])
                };
                t = triangle_add(t, n);
            }
            (v, t)
        } else {
            calls.push("fallback-v".into());
            calls.push("fallback-t".into());
            (val(&c["fallback"][0]), val(&c["fallback"][1]))
        };
        let loaded = has_model(v, meshes.len() as f64);
        // Original always creates scene info, including fallback child count, before
        // deciding whether to expose it.
        if meshes.is_empty() {
            calls.push("fallback-m".into());
        }
        let model = if loaded {
            json!({"loaded":true,"mesh_count":if meshes.is_empty(){2}else{meshes.len()},"vertex_count":bits(v),"triangle_count":bits(t)})
        } else {
            Value::Null
        };
        assert_eq!(
            json!({"calls":calls,"vertex_count":bits(v),"has_model":loaded,"model":model}),
            c["output"],
            "{c}"
        );
    }
}
