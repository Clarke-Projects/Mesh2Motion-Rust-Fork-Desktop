use m2m_document::snapshot_sanitize::{is_bundle_asset_key, sanitize_control_snapshot, REDACTED};
use serde_json::Value;

#[test]
fn actual_legacy_projection_and_explicit_privacy_corrections() {
    let frozen: Value =
        serde_json::from_str(include_str!("fixtures/control-sanitizer-original.json")).unwrap();
    let cases = frozen["fixtures"].as_array().unwrap();
    assert_eq!(cases.len(), 42);
    // Intentional privacy deltas are explicit, not based on the new scanner's own
    // output. All other fields/cases must remain identical to actual legacy.
    let redact_text = [
        "file_embedded",
        "tmp_embedded",
        "mnt_embedded",
        "opt_embedded",
        "quoted_posix",
        "equals_posix",
        "win_other_embedded",
        "win_slash",
        "win_slash_embedded",
        "unc_embedded",
        "unc_slash",
        "bracket_path",
    ];
    let redact_asset_only = [
        "remote_url",
        "path_traversal_key",
        "double_slash_key",
        "dot_key",
        "scheme_key",
        "backslash_key",
        "empty",
        "negative_relative",
        "bare_drive_relative",
    ];
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let mut expected = case["output"].clone();
        if redact_text.contains(&name) {
            for k in ["version", "build", "last_error"] {
                expected["application"][k] = Value::String(REDACTED.into());
            }
            for k in ["vendor", "renderer", "version"] {
                expected["renderer"]["gl"][k] = Value::String(REDACTED.into());
            }
            expected["renderer"]["last_error"] = Value::String(REDACTED.into());
            expected["rigs"][0]["display_name"] = Value::String(REDACTED.into());
            expected["animations"][0]["name"] = Value::String(REDACTED.into());
            expected["animations"][0]["tags"][0] = Value::String(REDACTED.into());
            expected["scene"]["skeleton"]["root_name"] = Value::String(REDACTED.into());
        }
        if redact_text.contains(&name) || redact_asset_only.contains(&name) {
            for k in ["model_asset", "rig_asset"] {
                expected["rigs"][0][k] = Value::String(REDACTED.into());
            }
            expected["rigs"][0]["animation_assets"][0] = Value::String(REDACTED.into());
        }
        if name == "phase_inputs_extra_original" {
            let map = expected["application"]["phase_inputs"]
                .as_object_mut()
                .unwrap();
            assert!(map.remove("unexpected_private_path").is_some());
        }
        assert_eq!(
            sanitize_control_snapshot(&case["input"]).unwrap(),
            expected,
            "{name}"
        );
    }
}

#[test]
fn invalid_schema_enum_and_asset_rules_fail_closed() {
    let frozen: Value =
        serde_json::from_str(include_str!("fixtures/control-sanitizer-original.json")).unwrap();
    let mut input = frozen["fixtures"][0]["input"].clone();
    input["meta"]["schema_version"] = Value::String("2.0".into());
    assert!(sanitize_control_snapshot(&input).is_err());
    input["meta"]["schema_version"] = Value::String("1.0".into());
    input["meta"]["captured_at"] = Value::String("/tmp/synthetic".into());
    assert!(sanitize_control_snapshot(&input).is_err());
    input = frozen["fixtures"][0]["input"].clone();
    input["application"]["phase"] = Value::String("/tmp/synthetic".into());
    assert!(sanitize_control_snapshot(&input).is_err());
    for key in [
        "",
        "/tmp/file",
        "../file",
        "rigs//file",
        "rigs/./file",
        "C:/file",
        "rigs\\file",
        "file:fake",
    ] {
        assert!(!is_bundle_asset_key(key), "{key}");
    }
    assert!(is_bundle_asset_key("rigs/human.glb"));
}
