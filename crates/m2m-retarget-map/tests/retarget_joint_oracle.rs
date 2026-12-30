//! PARITY GATE — Joint.ts kernels vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_joint_oracle_frozen.json` (17 cases: 1 `defaults`,
//! 9 `fromBone`, 2 `fromBone_over_existing`, 3 `clone`, 1 `clone_children_independence`,
//! 1 `clone_nan`; captured from the REAL `Joint.ts` under vitest with REAL
//! `THREE.Bone` instances) and verifies the Rust kernel bit-for-bit. Fail-closed: any
//! unmapped method name panics.
//!
//! Bound is STRICT (0 ulp, no NaN waivers): `Joint` does pure field copies, so f64
//! bit patterns — including NaN payloads, ±0 and subnormals — must survive verbatim.
//! The TS `returns_this` chaining flag is a TS-only observable (mutating method
//! returns `this`); the Rust port mutates in place, so the gate compares state only.

use m2m_retarget_map::retarget_joint::Joint;
use serde_json::{json, Value};
use std::fs;

fn f64_from_hex(hex: &str) -> f64 {
    let bytes: Vec<u8> = (0..8)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    f64::from_bits(u64::from_be_bytes(bytes.try_into().unwrap()))
}
fn hex_of(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}
fn val_vec3(v: &Value) -> [f64; 3] {
    let arr = v.as_array().unwrap();
    [
        f64_from_hex(arr[0].as_str().unwrap()),
        f64_from_hex(arr[1].as_str().unwrap()),
        f64_from_hex(arr[2].as_str().unwrap()),
    ]
}
fn val_quat(v: &Value) -> [f64; 4] {
    let arr = v.as_array().unwrap();
    [
        f64_from_hex(arr[0].as_str().unwrap()),
        f64_from_hex(arr[1].as_str().unwrap()),
        f64_from_hex(arr[2].as_str().unwrap()),
        f64_from_hex(arr[3].as_str().unwrap()),
    ]
}

/// Serialize a Joint exactly like the capture harness's `jstate`.
fn jstate(j: &Joint) -> Value {
    json!({
        "name": j.name,
        "index": j.index,
        "pindex": j.pindex,
        "isRoot": j.is_root,
        "children": j.children,
        "local": {
            "rot": j.local.rot.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
            "pos": j.local.pos.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
            "scl": j.local.scl.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
        },
        "world": {
            "rot": j.world.rot.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
            "pos": j.world.pos.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
            "scl": j.world.scl.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
        },
        "idx": j.idx,
    })
}

fn i32_of(v: &Value) -> i32 {
    v.as_i64().unwrap() as i32
}

/// Build a Joint from a recorded full state object.
fn build_joint(state: &Value) -> Joint {
    let mut j = Joint::new();
    j.name = state["name"].as_str().unwrap().to_string();
    j.index = i32_of(&state["index"]);
    j.pindex = i32_of(&state["pindex"]);
    j.is_root = state["isRoot"].as_bool().unwrap();
    j.children = state["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(i32_of)
        .collect();
    j.local.rot = val_quat(&state["local"]["rot"]);
    j.local.pos = val_vec3(&state["local"]["pos"]);
    j.local.scl = val_vec3(&state["local"]["scl"]);
    j.world.rot = val_quat(&state["world"]["rot"]);
    j.world.pos = val_vec3(&state["world"]["pos"]);
    j.world.scl = val_vec3(&state["world"]["scl"]);
    j.idx = i32_of(&state["idx"]);
    j
}

#[test]
fn joint_oracle_parity() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_joint_oracle_frozen.json"
    );
    let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(fixture["version"].as_i64(), Some(1));
    let cases = fixture["cases"].as_object().unwrap();
    let mut total = 0u64;
    for (method, list) in cases {
        for case in list.as_array().unwrap() {
            let expected = &case["out"];
            let got = match method.as_str() {
                "defaults" => {
                    assert!(
                        case["in"].as_object().unwrap().is_empty(),
                        "defaults input must be empty"
                    );
                    Joint::new()
                }
                "fromBone" => {
                    let bone = &case["in"]["bone"];
                    let mut j = Joint::new();
                    j.from_bone(
                        bone["name"].as_str().unwrap(),
                        val_vec3(&bone["pos"]),
                        val_quat(&bone["rot"]),
                        val_vec3(&bone["scl"]),
                    );
                    j
                }
                "fromBone_over_existing" => {
                    let prior = &case["in"]["prior_state"];
                    let bone = &case["in"]["bone"];
                    let mut j = Joint::new();
                    j.name = prior["name"].as_str().unwrap().to_string();
                    j.index = i32_of(&prior["index"]);
                    j.pindex = i32_of(&prior["pindex"]);
                    j.is_root = prior["isRoot"].as_bool().unwrap();
                    j.children = prior["children"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(i32_of)
                        .collect();
                    j.idx = i32_of(&prior["idx"]);
                    // prior_state may be partial (case 2 records only the scalar fields)
                    if let Some(local) = prior.get("local") {
                        j.local.rot = val_quat(&local["rot"]);
                        j.local.pos = val_vec3(&local["pos"]);
                        j.local.scl = val_vec3(&local["scl"]);
                    }
                    if let Some(world) = prior.get("world") {
                        j.world.rot = val_quat(&world["rot"]);
                        j.world.pos = val_vec3(&world["pos"]);
                        j.world.scl = val_vec3(&world["scl"]);
                    }
                    j.from_bone(
                        bone["name"].as_str().unwrap(),
                        val_vec3(&bone["pos"]),
                        val_quat(&bone["rot"]),
                        val_vec3(&bone["scl"]),
                    );
                    j
                }
                "clone" | "clone_nan" => build_joint(&case["in"]["state"]).clone(),
                "clone_children_independence" => {
                    // The TS mutation happened AFTER the clone, so cloning the recorded
                    // pre-mutation fragment must reproduce the recorded output exactly.
                    let frag = &case["in"]["state_before_mutation"];
                    let mut j = Joint::new();
                    j.children = frag["children"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(i32_of)
                        .collect();
                    j.idx = i32_of(&frag["idx"]);
                    j.clone()
                }
                other => panic!("unmapped oracle method: {other}"),
            };
            let got_json = jstate(&got);
            assert_eq!(&got_json, expected, "{method} case {total}: state mismatch");
            total += 1;
        }
    }
    println!("joint oracle parity: {total} cases, strict bit-exact (pure field copies — 0 NaN waivers expected)");
    assert_eq!(total, 17, "case count must match the frozen oracle");
}
