//! PARITY GATE — HumanChainConfig.ts string/data logic vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_humanchainconfig_oracle_frozen.json` (23 cases: the two
//! static bone-name tables + `build_custom_source_config` / `build_custom_target_config` /
//! `build_mapped_chain_configs` over 7 adversarial `bone_mapping`s, captured from the REAL
//! TS static methods) and verifies the Rust kernels. Fail-closed: any unmapped method name
//! panics. This is STRING logic — comparison is exact string equality over ORDERED
//! `[chain, bones[]]` arrays (JS `Map`/object insertion order is load-bearing).

use m2m_retarget_map::retarget_humanchain::{
    build_custom_source_config, build_custom_target_config, build_mapped_chain_configs,
    ChainConfig, MESH2MOTION_CONFIG, MIXAMO_CONFIG,
};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;

/// Parse an ordered `[[chain, bones[]], ...]` into a `ChainConfig`.
fn parse_config(v: &Value) -> Vec<(String, Vec<String>)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            let arr = pair.as_array().unwrap();
            (
                arr[0].as_str().unwrap().to_string(),
                arr[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b.as_str().unwrap().to_string())
                    .collect(),
            )
        })
        .collect()
}
/// Parse an ordered `[[other_rig, mesh2motion], ...]` into `Vec<(String, String)>`.
fn parse_mapping(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            let arr = pair.as_array().unwrap();
            (
                arr[0].as_str().unwrap().to_string(),
                arr[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}
/// `&[(String,String)]` -> `Vec<(&str,&str)>` for the kernel's `bone_mapping` argument.
fn as_refs(m: &[(String, String)]) -> Vec<(&str, &str)> {
    m.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect()
}
/// Ordered, exact string comparison of a kernel `ChainConfig` against a recorded array.
fn assert_eq_config(got: &ChainConfig, exp: &Value, case: &str) {
    let exp = parse_config(exp);
    assert_eq!(got.len(), exp.len(), "{case}: chain count");
    for (i, (g, e)) in got.iter().zip(exp.iter()).enumerate() {
        assert_eq!(g.0, e.0, "{case} chain#{i} name");
        assert_eq!(g.1, e.1, "{case} chain#{i} bones");
    }
}
fn table_to_config(t: &[(&str, &[&str])]) -> ChainConfig {
    t.iter()
        .map(|&(c, b)| (c.to_string(), b.iter().map(|&s| s.to_string()).collect()))
        .collect()
}

#[test]
fn retarget_humanchain_parity() {
    let raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_humanchainconfig_oracle_frozen.json"
    ))
    .expect("frozen HumanChainConfig oracle fixture");
    let data: Value = serde_json::from_str(&raw).expect("parse frozen oracle");
    let cases = data["cases"].as_object().expect("cases object").clone();

    let mut total = 0usize;
    let mut mapped = HashSet::new();

    for (method, case_list) in cases.iter() {
        for (idx, c) in case_list.as_array().unwrap().iter().enumerate() {
            let input = &c["in"];
            let out = &c["out"];
            let case = format!("{method}#{idx}");
            match method.as_str() {
                "mesh2motion_config" => {
                    assert_eq_config(&table_to_config(MESH2MOTION_CONFIG), out, &case)
                }
                "mixamo_config" => assert_eq_config(&table_to_config(MIXAMO_CONFIG), out, &case),
                "build_custom_source_config" => {
                    let mapping = parse_mapping(&input["mapping"]);
                    let refs = as_refs(&mapping);
                    assert_eq_config(&build_custom_source_config(&refs), out, &case);
                }
                "build_custom_target_config" => {
                    let mapping = parse_mapping(&input["mapping"]);
                    let refs = as_refs(&mapping);
                    let source = parse_config(&input["source"]);
                    assert_eq_config(&build_custom_target_config(&source, &refs), out, &case);
                }
                "build_mapped_chain_configs" => {
                    let mapping = parse_mapping(&input["mapping"]);
                    let refs = as_refs(&mapping);
                    let (m2m, other) = build_mapped_chain_configs(&refs);
                    assert_eq_config(&m2m, &out["mesh2motion_config"], &case);
                    assert_eq_config(&other, &out["other_rig_config"], &case);
                }
                other => panic!("unmapped oracle method: {other}"),
            }
            mapped.insert(method.as_str());
            total += 1;
        }
    }

    for k in [
        "mesh2motion_config",
        "mixamo_config",
        "build_custom_source_config",
        "build_custom_target_config",
        "build_mapped_chain_configs",
    ] {
        assert!(mapped.contains(k), "oracle method never exercised: {k}");
    }

    println!(
        "retarget_humanchain parity: {total} cases — string-exact over ordered chain/bone arrays"
    );
    assert!(total > 0);
}
