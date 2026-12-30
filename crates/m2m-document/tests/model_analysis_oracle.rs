//! Bit-exact parity for the model-import diagnostic kernel
//! (`m2m_document::model_analysis_report`) against the frozen TypeScript oracle.
//!
//! Every case in `fixtures/model_analysis_report_oracle_frozen.json` (captured by
//! running the ACTUAL `ModelAnalysisReport.ts` pure functions) is reconstructed
//! here from its stored `{input}` and the Rust output is compared exactly. The
//! oracle stores full inputs, so there is no case duplication between TS and Rust.

use m2m_document::model_analysis_report::{
    collect_material_warnings, collect_object_warnings, collect_scene_warnings,
    describe_material_side, format_number, format_number_with_digits, group_object_warnings,
    is_uniform_scale, material_label, AnalyzedObject, GroupedWarning, MaterialInfo,
    ModelImportAnalysis, SceneSnapshot, Vec3,
};
use serde_json::Value;

fn oracle() -> Value {
    serde_json::from_str(include_str!(
        "fixtures/model_analysis_report_oracle_frozen.json"
    ))
    .expect("frozen oracle parses")
}

fn cases<'a>(o: &'a Value, key: &str) -> &'a [Value] {
    o[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is an array"))
}

#[test]
fn format_number_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "format_number") {
        let input_str = case["input"].as_str().expect("input is a string");
        let digits = case["digits"].as_u64().expect("digits") as usize;
        let expected = case["output"].as_str().expect("output is a string");
        let value = match input_str {
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            "NaN" => f64::NAN,
            s => s
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("input {input_str:?} parses: {e}")),
        };
        let got = format_number_with_digits(value, digits);
        assert_eq!(&got, expected, "format_number({input_str}, {digits})");
    }
    // The default-digit entry point used by every warning string.
    assert_eq!(format_number(123456.0), "1.23e+5");
    assert_eq!(format_number(2.3456), "2.346");
    assert_eq!(format_number(f64::NAN), "-");
}

#[test]
fn describe_material_side_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "describe_material_side") {
        let input = case["input"].as_f64().expect("input f64");
        let expected = case["output"].as_str().expect("output");
        assert_eq!(describe_material_side(input), expected, "side {input}");
    }
}

#[test]
fn material_label_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "material_label") {
        let name = case["input"]["name"].as_str().expect("name").to_string();
        let type_ = case["input"]["type"].as_str().expect("type").to_string();
        let expected = case["output"].as_str().expect("output");
        // material_label reads only name + type; the rest is irrelevant default.
        let m = MaterialInfo {
            name,
            type_,
            color_hex: None,
            emissive_hex: None,
            emissive_intensity: 1.0,
            emissive_strength: 0.0,
            exports_emissive_intensity: false,
            specular_hex: None,
            metalness: None,
            roughness: None,
            shininess: None,
            opacity: 1.0,
            transparent: false,
            vertex_colors: false,
            side: "front faces".to_string(),
            texture_slots: vec![],
        };
        assert_eq!(material_label(&m), expected, "label for {:?}", m);
    }
}

#[test]
fn is_uniform_scale_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "is_uniform_scale") {
        let v = &case["input"];
        let scale = Vec3 {
            x: v["x"].as_f64().expect("x"),
            y: v["y"].as_f64().expect("y"),
            z: v["z"].as_f64().expect("z"),
        };
        let expected = case["output"].as_bool().expect("bool");
        assert_eq!(is_uniform_scale(scale), expected, "scale {:?}", scale);
    }
}

#[test]
fn collect_material_warnings_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "collect_material_warnings") {
        let m: MaterialInfo =
            serde_json::from_value(case["input"].clone()).expect("MaterialInfo input");
        let expected: Vec<String> =
            serde_json::from_value(case["output"].clone()).expect("Vec<String> output");
        assert_eq!(
            collect_material_warnings(&m),
            expected,
            "material {:?}",
            m.name
        );
    }
}

#[test]
fn collect_object_warnings_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "collect_object_warnings") {
        let obj: AnalyzedObject =
            serde_json::from_value(case["input"].clone()).expect("AnalyzedObject input");
        let expected: Vec<String> =
            serde_json::from_value(case["output"].clone()).expect("Vec<String> output");
        assert_eq!(
            collect_object_warnings(&obj),
            expected,
            "object {:?}",
            obj.name
        );
    }
}

#[test]
fn collect_scene_warnings_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "collect_scene_warnings") {
        let a: ModelImportAnalysis =
            serde_json::from_value(case["input"].clone()).expect("ModelImportAnalysis input");
        let expected: Vec<String> =
            serde_json::from_value(case["output"].clone()).expect("Vec<String> output");
        assert_eq!(
            collect_scene_warnings(&a),
            expected,
            "scene {:?}",
            case["label"].as_str().unwrap_or("?")
        );
    }
}

#[test]
fn group_object_warnings_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "group_object_warnings") {
        let snap: SceneSnapshot =
            serde_json::from_value(case["input"].clone()).expect("SceneSnapshot input");
        let expected: Vec<GroupedWarning> =
            serde_json::from_value(case["output"].clone()).expect("Vec<GroupedWarning> output");
        assert_eq!(group_object_warnings(&snap), expected);
    }
}

#[test]
fn oracle_coverage_is_complete() {
    let o = oracle();
    assert_eq!(
        o["version"].as_u64(),
        Some(2),
        "oracle must be v2 (fixed keying)"
    );
    assert_eq!(cases(&o, "format_number").len(), 44);
    assert_eq!(cases(&o, "describe_material_side").len(), 7);
    assert_eq!(cases(&o, "material_label").len(), 4);
    assert_eq!(cases(&o, "is_uniform_scale").len(), 11);
    assert_eq!(cases(&o, "collect_material_warnings").len(), 7);
    assert_eq!(cases(&o, "collect_object_warnings").len(), 11);
    assert_eq!(cases(&o, "collect_scene_warnings").len(), 6);
    assert_eq!(cases(&o, "group_object_warnings").len(), 1);
}
