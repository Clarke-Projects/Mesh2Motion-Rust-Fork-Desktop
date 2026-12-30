use m2m_retarget_map::rig_assembly_wire::run_rig_assembly_wire;
use serde_json::{json, Value};

fn call(v: Value) -> Value {
    serde_json::from_slice(&run_rig_assembly_wire(&serde_json::to_vec(&v).unwrap()).unwrap())
        .unwrap()
}
fn parent(v: &Value) -> Value {
    if v.is_null() {
        Value::Null
    } else {
        json!({"rot":v["rot"],"pos":v["pos"],"scl":v["scl"]})
    }
}
fn numeric_axes(v: &Value) -> Value {
    Value::Array(
        v.as_array()
            .unwrap()
            .iter()
            .map(|n| Value::String(format!("{:016x}", n.as_f64().unwrap().to_bits())))
            .collect(),
    )
}
fn comparable(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    // The original exceptional NaN payload/sign is a classification oracle,
    // not a portable bit-identity promise. All finite values remain exact.
    if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
        if a.len() == 16 && b.len() == 16 {
            if let (Ok(a), Ok(b)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) {
                return f64::from_bits(a).is_nan() && f64::from_bits(b).is_nan();
            }
        }
    }
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| comparable(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, a)| b.get(k).is_some_and(|b| comparable(a, b)))
        }
        _ => false,
    }
}
#[test]
fn actual_legacy_pose_construction_wire() {
    let r: Value =
        serde_json::from_str(include_str!("fixtures/retarget_pose_oracle_frozen.json")).unwrap();
    let cases = r["cases"].as_object().unwrap();
    let mut count = 0;
    for (name, rows) in cases {
        if !name.starts_with("fromSkeleton") || name == "fromSkeleton_reuse" {
            continue;
        }
        for row in rows.as_array().unwrap() {
            let i = &row["in"];
            let out = call(
                json!({"op":"construct","bones":i["bones"],"parent_world":parent(&i["bones0_parent_world"])}),
            );
            assert!(comparable(&out["tpose"], &row["out"]), "{name}");
            assert_eq!(out["chains"], json!([]));
            count += 1;
        }
    }
    assert_eq!(count, 7);
}
#[test]
fn actual_legacy_rig_config_build_and_order_wire() {
    let r: Value =
        serde_json::from_str(include_str!("fixtures/retarget_rig_oracle_frozen.json")).unwrap();
    let mut count = 0;
    for (name, rows) in r["cases"].as_object().unwrap() {
        for row in rows.as_array().unwrap() {
            let i = &row["in"];
            let mut rig = call(
                json!({"op":"construct","bones":i["bones"],"parent_world":parent(&i["bones0_parent_world"])}),
            );
            if !i["cfg"].is_null() {
                rig = call(json!({"op":"configure","rig":rig,"cfg":i["cfg"]}));
            }
            if let Some(ops) = i["ops"].as_array() {
                for op in ops {
                    assert_eq!(op["op"], "buildItem");
                    rig = call(
                        json!({"op":"build_item","rig":rig,"key":op["k"],"names":op["names"],"swing":numeric_axes(&op["swing"]),"twist":numeric_axes(&op["twist"])}),
                    );
                }
            }
            let changed = rig.as_object_mut().unwrap().remove("changed_keys").unwrap();
            assert!(changed.is_array());
            assert!(comparable(&rig, &row["out"]), "{name}");
            count += 1;
        }
    }
    assert_eq!(count, 16);
}
#[test]
fn malformed_wire_never_reaches_legacy_panics() {
    let r: Value =
        serde_json::from_str(include_str!("fixtures/retarget_rig_oracle_frozen.json")).unwrap();
    let i = &r["cases"]["fromConfig_full"][0]["in"];
    let mut rig = call(
        json!({"op":"construct","bones":i["bones"],"parent_world":parent(&i["bones0_parent_world"])}),
    );
    rig["tpose"]["name_idx"][0][1] = json!(1000000);
    let request = json!({"op":"configure","rig":rig,"cfg":[["pelvis",["hips"]]]});
    assert!(run_rig_assembly_wire(&serde_json::to_vec(&request).unwrap()).is_err());
}
