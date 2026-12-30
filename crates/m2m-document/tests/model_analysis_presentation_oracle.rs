//! Bit-exact parity for the ModelAnalysisReport presentation-projection kernels
//! (`m2m_document::model_analysis_report`) against the frozen TypeScript oracle.
//!
//! Every case in `fixtures/model_analysis_presentation_oracle_frozen.json`
//! (captured by running the ACTUAL `ModelAnalysisReport.ts` presentation methods
//! against real MaterialInfo / AnalyzedObject shapes) is reconstructed here from
//! its stored `{input}` and the Rust output is compared exactly. f64 values that
//! feed epsilon comparisons or bit-exact arithmetic are stored as 16-hex f64 bit
//! patterns, because JSON flattens `-0` to `"0"` and NaN to `null` — erasing the
//! sign classes the kernels must reproduce. Strings, bools and ordered
//! label/value pairs are stored as JSON.

use m2m_document::model_analysis_report::{
    describe_exported_emissive, describe_parentage, format_vector, is_unit_vector,
    is_zero_rotation, is_zero_vector, material_properties, radians_to_degrees, AnalyzedObject,
    MaterialInfo, Vec3,
};
use serde_json::Value;

fn oracle() -> Value {
    serde_json::from_str(include_str!(
        "fixtures/model_analysis_presentation_oracle_frozen.json"
    ))
    .expect("frozen presentation oracle parses")
}

fn cases<'a>(o: &'a Value, key: &str) -> &'a [Value] {
    o[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is an array"))
}

/// Decode a 16-hex f64 bit pattern (the oracle's signed-zero / NaN-faithful form).
fn bits(hex: &str) -> f64 {
    f64::from_bits(
        u64::from_str_radix(hex, 16).unwrap_or_else(|e| panic!("hex f64 bits {hex:?}: {e}")),
    )
}

/// `describe_exported_emissive` reads only these five fields; the rest is
/// irrelevant default (mirrors the existing `material_label` test's approach).
fn material(
    emissive_strength: f64,
    emissive_intensity: f64,
    emissive_hex: Option<String>,
    exports: bool,
    type_: String,
) -> MaterialInfo {
    MaterialInfo {
        name: String::new(),
        type_,
        color_hex: None,
        emissive_hex,
        emissive_intensity,
        emissive_strength,
        exports_emissive_intensity: exports,
        specular_hex: None,
        metalness: None,
        roughness: None,
        shininess: None,
        opacity: 1.0,
        transparent: false,
        vertex_colors: false,
        side: "front faces".to_string(),
        texture_slots: vec![],
    }
}

/// `describe_parentage` reads only parent + transformed ancestors; the rest is
/// irrelevant default.
fn object(parent_name: String, transformed_ancestors: Vec<String>) -> AnalyzedObject {
    AnalyzedObject {
        name: String::new(),
        type_: "Mesh".to_string(),
        parent_name,
        depth: 0,
        position: Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        rotation_degrees: Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        scale: Vec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        world_scale: Vec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        world_size: Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        transformed_ancestors,
        vertex_count: 0,
        triangle_count: 0,
        materials: vec![],
        has_uvs: false,
        has_normals: false,
        has_skin_weights: false,
        warnings: vec![],
    }
}

#[test]
fn radians_to_degrees_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "radians_to_degrees") {
        let input = bits(case["input_bits"].as_str().expect("input_bits"));
        let expected_hex = case["output_bits"].as_str().expect("output_bits");
        let expected_bits = u64::from_str_radix(expected_hex, 16).expect("output_bits is 16-hex");
        // Compare by BITS, not value: the -0 sign class and NaN sign must survive
        // exactly (a plain f64 == would treat -0 == 0 and NaN != NaN).
        let input_bits = input.to_bits();
        assert_eq!(
            radians_to_degrees(input).to_bits(),
            expected_bits,
            "radians_to_degrees input bits {input_bits:#018x}"
        );
    }
}

#[test]
fn is_zero_vector_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "is_zero_vector") {
        let v = &case["input"];
        let vec = Vec3 {
            x: bits(v["x_bits"].as_str().expect("x_bits")),
            y: bits(v["y_bits"].as_str().expect("y_bits")),
            z: bits(v["z_bits"].as_str().expect("z_bits")),
        };
        assert_eq!(
            is_zero_vector(vec),
            case["output"].as_bool().expect("bool"),
            "is_zero_vector {vec:?}"
        );
    }
}

#[test]
fn is_unit_vector_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "is_unit_vector") {
        let v = &case["input"];
        let vec = Vec3 {
            x: bits(v["x_bits"].as_str().expect("x_bits")),
            y: bits(v["y_bits"].as_str().expect("y_bits")),
            z: bits(v["z_bits"].as_str().expect("z_bits")),
        };
        assert_eq!(
            is_unit_vector(vec),
            case["output"].as_bool().expect("bool"),
            "is_unit_vector {vec:?}"
        );
    }
}

#[test]
fn is_zero_rotation_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "is_zero_rotation") {
        let v = &case["input"];
        let rot = Vec3 {
            x: bits(v["x_bits"].as_str().expect("x_bits")),
            y: bits(v["y_bits"].as_str().expect("y_bits")),
            z: bits(v["z_bits"].as_str().expect("z_bits")),
        };
        assert_eq!(
            is_zero_rotation(rot),
            case["output"].as_bool().expect("bool"),
            "is_zero_rotation {rot:?}"
        );
    }
}

#[test]
fn format_vector_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "format_vector") {
        let v = &case["input"];
        let vec = Vec3 {
            x: bits(v["x_bits"].as_str().expect("x_bits")),
            y: bits(v["y_bits"].as_str().expect("y_bits")),
            z: bits(v["z_bits"].as_str().expect("z_bits")),
        };
        let separator = case["separator"].as_str().expect("separator");
        let expected = case["output"].as_str().expect("output");
        assert_eq!(
            format_vector(vec, separator),
            expected,
            "format_vector({vec:?}, {separator:?})"
        );
    }
}

#[test]
fn describe_exported_emissive_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "describe_exported_emissive") {
        let input = &case["input"];
        let m = material(
            bits(
                input["emissive_strength_bits"]
                    .as_str()
                    .expect("strength_bits"),
            ),
            input["emissive_intensity"].as_f64().expect("intensity"),
            input["emissive_hex"].as_str().map(str::to_string),
            input["exports_emissive_intensity"]
                .as_bool()
                .expect("exports_emissive_intensity"),
            input["type"].as_str().expect("type").to_string(),
        );
        let expected = case["output"].as_str().expect("output");
        assert_eq!(
            describe_exported_emissive(&m),
            expected,
            "emissive strength bits {:?}",
            input["emissive_strength_bits"]
        );
    }
}

#[test]
fn describe_parentage_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "describe_parentage") {
        let input = &case["input"];
        let obj = object(
            input["parent_name"]
                .as_str()
                .expect("parent_name")
                .to_string(),
            serde_json::from_value(input["transformed_ancestors"].clone())
                .expect("transformed_ancestors"),
        );
        let expected = case["output"].as_str().expect("output");
        assert_eq!(
            describe_parentage(&obj),
            expected,
            "parentage of {:?}",
            input["parent_name"]
        );
    }
}

#[test]
fn material_properties_matches_oracle() {
    let o = oracle();
    for case in cases(&o, "material_properties") {
        let m: MaterialInfo =
            serde_json::from_value(case["input"].clone()).expect("MaterialInfo input");
        let expected: Vec<(String, String)> =
            serde_json::from_value(case["output"].clone()).expect("ordered rows output");
        assert_eq!(
            material_properties(&m),
            expected,
            "material_properties for {:?}",
            m.name
        );
    }
}

#[test]
fn presentation_oracle_coverage_is_complete() {
    let o = oracle();
    assert_eq!(
        o["version"].as_u64(),
        Some(1),
        "presentation oracle must be v1"
    );
    assert_eq!(cases(&o, "radians_to_degrees").len(), 17);
    assert_eq!(cases(&o, "is_zero_vector").len(), 12);
    assert_eq!(cases(&o, "is_unit_vector").len(), 11);
    assert_eq!(cases(&o, "is_zero_rotation").len(), 11);
    assert_eq!(cases(&o, "format_vector").len(), 7);
    assert_eq!(cases(&o, "describe_exported_emissive").len(), 10);
    assert_eq!(cases(&o, "describe_parentage").len(), 8);
    assert_eq!(cases(&o, "material_properties").len(), 11);
}
