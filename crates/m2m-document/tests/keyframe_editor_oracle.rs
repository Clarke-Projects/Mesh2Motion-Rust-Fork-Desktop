use m2m_document::keyframe_editor::*;
use m2m_document::{AnimationKeyframe, AnimationProperty, Interpolation};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn eq_keys(actual: &[AnimationKeyframe], expected: &[AnimationKeyframe], name: &str) {
    assert_eq!(actual.len(), expected.len(), "{name}");
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!(a.time_seconds.to_bits(), e.time_seconds.to_bits(), "{name}");
        assert_eq!(a.interpolation, e.interpolation, "{name}");
        assert_eq!(
            a.values.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            e.values.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            "{name}"
        );
    }
}
#[test]
fn actual_original_editor_write_oracle() {
    let r: Value = serde_json::from_str(include_str!(
        "fixtures/keyframe-editor-original-oracle.json"
    ))
    .unwrap();
    assert_eq!(
        r["source_sha256"].as_str().unwrap(),
        Sha256::digest(include_bytes!("fixtures/keyframeEditor.original.ts.txt"))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let cases = r["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 69);
    for row in cases {
        let c = &row["case"];
        let name = c["name"].as_str().unwrap();
        let before: Vec<AnimationKeyframe> = serde_json::from_value(row["before"].clone()).unwrap();
        let time = c["time"].as_f64().unwrap().clamp(0.0, 2.0);
        let selected = selected_key(&before, c["selected"].as_f64()).unwrap();
        let property = serde_json::from_value(
            c.get("property")
                .cloned()
                .unwrap_or(Value::String("quaternion".into())),
        )
        .unwrap();
        let actual = match c["operation"].as_str().unwrap() {
            "move" => match move_keyframe(
                &before,
                c["from"].as_f64().unwrap(),
                c["time"].as_f64().unwrap(),
                2.0,
            )
            .unwrap()
            {
                MovePlan::Overlap => None,
                MovePlan::Write { target, keyframes } => {
                    assert_eq!(
                        target.to_bits(),
                        row["selected"].as_f64().unwrap().to_bits(),
                        "{name}"
                    );
                    Some(keyframes)
                }
            },
            "remove" => {
                remove_keyframe(&before, selected.as_ref().map_or(time, |k| k.time_seconds))
                    .unwrap()
            }
            "upsert" | "add" | "interpolation" => {
                let is_add = c["operation"] == "add";
                let is_interpolation = c["operation"] == "interpolation";
                let edit_time = if is_add {
                    time
                } else {
                    selected.as_ref().map_or(time, |k| k.time_seconds)
                };
                let values = if is_interpolation {
                    selected.unwrap().values
                } else {
                    serde_json::from_value(row["values"].clone()).unwrap()
                };
                let interpolation = c["interpolation"].as_str().map(|_| {
                    serde_json::from_value::<Interpolation>(c["interpolation"].clone()).unwrap()
                });
                Some(upsert_keyframe(&before, property, edit_time, values, interpolation).unwrap())
            }
            _ => panic!("{name}"),
        };
        let writes = row["writes"].as_array().unwrap();
        match actual {
            None => assert!(writes.is_empty(), "{name}"),
            Some(keys) => {
                assert_eq!(writes.len(), 1, "{name}");
                let expected: Vec<AnimationKeyframe> =
                    serde_json::from_value(writes[0]["keyframes"].clone()).unwrap();
                eq_keys(&keys, &expected, name);
            }
        }
    }
}
#[test]
fn bounded_and_signed_zero_preservation() {
    let keys = upsert_keyframe(
        &[],
        AnimationProperty::Position,
        -0.0,
        vec![-0.0, 1.0, 2.0],
        None,
    )
    .unwrap();
    assert_eq!(keys[0].time_seconds.to_bits(), (-0.0f64).to_bits());
    assert_eq!(keys[0].values[0].to_bits(), (-0.0f64).to_bits());
    assert!(upsert_keyframe(&[], AnimationProperty::Position, f64::NAN, vec![], None).is_err());
    assert!(move_keyframe(&keys, 0.0, f64::INFINITY, 1.0).is_err());
    assert!(remove_keyframe(&vec![keys[0].clone(); 4097], 0.0).is_err());
}
