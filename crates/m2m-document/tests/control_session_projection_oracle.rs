use m2m_document::control_session_projection::{scene_count_plan, select_animations};
use serde_json::Value;

#[test]
fn actual_legacy_control_session_projection() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/control-session-projection-actual-original.json"
    ))
    .unwrap();
    let cases = f["animationCases"].as_array().unwrap();
    assert_eq!(cases.len(), 144);
    for c in cases {
        let rows: Vec<u8> = serde_json::from_value(c["observed"].clone()).unwrap();
        let wanted: Vec<usize> = serde_json::from_value(c["positions"].clone()).unwrap();
        assert_eq!(
            select_animations(
                &rows,
                c["params"]["includeCustom"] == true,
                c["params"]["includeManifest"] == true
            )
            .unwrap(),
            wanted
        );
    }
    let cases = f["sceneCases"].as_array().unwrap();
    assert_eq!(cases.len(), 54);
    for c in cases {
        let original = &c["scene"];
        let params = &c["params"];
        let mut predicted = original.clone();
        let plan = scene_count_plan(
            original["skeleton"]["bone_count"].as_f64().unwrap(),
            params["maxBones"].as_f64(),
            params["includeCounts"] != false,
        );
        if plan & 1 != 0 {
            predicted["skeleton"]["bone_count"] = params["maxBones"].clone();
        }
        predicted["skeleton"]["truncated"] = Value::Bool(plan & 1 != 0);
        if plan & 2 != 0 {
            predicted["model"]["vertex_count"] = Value::from(0);
            predicted["model"]["triangle_count"] = Value::from(0);
        }
        assert_eq!(predicted, c["receipt"]["data"]);
    }
    assert!(select_animations(&[3], true, true).is_err());
    assert!(select_animations(&[16], true, true).is_err());
}
