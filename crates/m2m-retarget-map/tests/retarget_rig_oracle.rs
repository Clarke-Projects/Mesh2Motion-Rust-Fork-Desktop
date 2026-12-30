//! PARITY GATE — Rig.ts kernels vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_rig_oracle_frozen.json` (16 cases captured
//! from the REAL `Rig.ts` under vitest with REAL `THREE.Bone` hierarchies,
//! `THREE.Skeleton` and real world-matrix observation) and replays every case
//! against the Rust kernel bit-for-bit. Fail-closed: any unmapped op panics.
//!
//! Bound is STRICT (0 ulp). The oracle itself was verified by an independent
//! Python recompute (tpose FK + chains + scalar + console events, 14,797
//! checks, 0 errors) BEFORE freezing — see
//! `coordination/reports/M2M-035-RETARGET-BATCH2/RIG-SOURCE-REPORT.md`.
//!
//! Replay notes:
//! - The recorded `cfg` is the ordered [key, names] pair list; the runtime call
//!   converts it via `Object.fromEntries` (a tuple ARRAY would yield index keys
//!   the switch silently ignores — a harness bug caught during verification).
//! - `ops` axes are recorded as PLAIN JSON floats (literals), not hex bits.
//! - Console events are TS-side facts (the Rust kernel is silent by design);
//!   the gate pins the expected events per case.

use m2m_retarget_map::retarget_pose::{BoneInput, ParentWorld, Pose};
use m2m_retarget_map::retarget_rig::Rig;
use m2m_retarget_map::retarget_transform::Transform;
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
fn val_vec3_floats(v: &Value) -> [f64; 3] {
    let arr = v.as_array().unwrap();
    [
        arr[0].as_f64().unwrap(),
        arr[1].as_f64().unwrap(),
        arr[2].as_f64().unwrap(),
    ]
}

fn ser_transform(t: &Transform) -> Value {
    json!({
        "rot": t.rot.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
        "pos": t.pos.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
        "scl": t.scl.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
    })
}
fn ser_pose(p: &Pose) -> Value {
    json!({
        "name_idx": p.name_idx.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "joints": p.joints.iter().map(|j| json!({
            "name": j.name, "index": j.index, "pindex": j.pindex, "isRoot": j.is_root,
            "children": j.children, "local": ser_transform(&j.local),
            "world": ser_transform(&j.world), "idx": j.idx,
        })).collect::<Vec<_>>(),
        "root_offset": ser_transform(&p.root_offset),
        "pose_offset": ser_transform(&p.pose_offset),
    })
}
fn expected_from_recorded(exp: &Value) -> Value {
    json!({
        "name_idx": exp["name_idx"], "joints": exp["joints"],
        "root_offset": exp["root_offset"], "pose_offset": exp["pose_offset"],
    })
}
fn diff_values(g: &Value, e: &Value, path: &str, out: &mut Vec<String>, cap: usize) {
    if out.len() >= cap {
        return;
    }
    match (g, e) {
        (Value::Object(go), Value::Object(eo)) => {
            let mut keys: Vec<&String> = go.keys().collect();
            for k in eo.keys() {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            for k in keys {
                match (go.get(k), eo.get(k)) {
                    (Some(gv), Some(ev)) => diff_values(gv, ev, &format!("{path}.{k}"), out, cap),
                    _ => out.push(format!("{path}.{k}: missing on one side")),
                }
            }
        }
        (Value::Array(ga), Value::Array(ea)) => {
            if ga.len() != ea.len() {
                out.push(format!(
                    "{path}: array len rust={} ts={}",
                    ga.len(),
                    ea.len()
                ));
            }
            for i in 0..ga.len().min(ea.len()) {
                diff_values(&ga[i], &ea[i], &format!("{path}[{i}]"), out, cap);
            }
        }
        _ => {
            if g != e {
                out.push(format!("{path}: rust={g} ts={e}"));
            }
        }
    }
}
fn cmp_pose(got: &Pose, exp: &Value, ctx: &str) {
    let g = ser_pose(got);
    let e = expected_from_recorded(exp);
    if g != e {
        let mut diffs: Vec<String> = Vec::new();
        diff_values(&g, &e, "", &mut diffs, 12);
        panic!(
            "{ctx}: pose state mismatch — differences:\n{}",
            diffs.join("\n")
        );
    }
}

struct RawBone {
    name: String,
    pos: [f64; 3],
    rot: [f64; 4],
    scl: [f64; 3],
    parent_name: Option<String>,
    parent_is_bone: bool,
}
fn parse_bones(v: &Value) -> Vec<RawBone> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|b| RawBone {
            name: b["name"].as_str().unwrap().to_string(),
            pos: val_vec3(&b["pos"]),
            rot: val_quat(&b["rot"]),
            scl: val_vec3(&b["scl"]),
            parent_name: b["parent_name"].as_str().map(|s| s.to_string()),
            parent_is_bone: b["parent_is_bone"].as_bool().unwrap(),
        })
        .collect()
}
fn parse_parent_world(v: Option<&Value>) -> Option<ParentWorld> {
    v.filter(|x| !x.is_null()).map(|x| ParentWorld {
        pos: val_vec3(&x["pos"]),
        rot: val_quat(&x["rot"]),
        scl: val_vec3(&x["scl"]),
    })
}

#[test]
fn rig_oracle_parity() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_rig_oracle_frozen.json"
    );
    let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(fixture["version"].as_i64(), Some(1));
    let cases = fixture["cases"].as_object().unwrap();
    let mut total = 0u64;

    for (m, case_list) in cases {
        let c = &case_list[0];
        let cin = &c["in"];
        let cout = &c["out"];

        // tpose from recorded bone inputs (raw Three-observed values)
        let raws = parse_bones(&cin["bones"]);
        let inputs: Vec<BoneInput> = raws
            .iter()
            .map(|r| BoneInput {
                name: &r.name,
                pos: r.pos,
                rot: r.rot,
                scl: r.scl,
                parent_name: r.parent_name.as_deref(),
                parent_is_bone: r.parent_is_bone,
            })
            .collect();
        let pw = parse_parent_world(cin.get("bones0_parent_world"));
        let tpose = Pose::new_from_skeleton(&inputs, pw);
        let mut rig = Rig::new(tpose);

        // cfg replay (ordered pairs → owned tuples)
        let mut cfg_owned: Vec<(String, Vec<String>)> = Vec::new();
        if !cin["cfg"].is_null() {
            for pair in cin["cfg"].as_array().unwrap() {
                let k = pair[0].as_str().unwrap().to_string();
                let names: Vec<String> = pair[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_string())
                    .collect();
                cfg_owned.push((k, names));
            }
            rig.from_config(&cfg_owned);
        }

        // direct buildItem ops (axes recorded as PLAIN floats)
        if !cin["ops"].is_null() {
            for op in cin["ops"].as_array().unwrap() {
                assert_eq!(op["op"].as_str().unwrap(), "buildItem", "{m}: unmapped op");
                let k = op["k"].as_str().unwrap().to_string();
                let names: Vec<String> = op["names"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_string())
                    .collect();
                let swing = val_vec3_floats(&op["swing"]);
                let twist = val_vec3_floats(&op["twist"]);
                rig.build_item(&k, &names, swing, twist);
            }
        }

        // tpose full state
        cmp_pose(&rig.tpose, &cout["tpose"], m);

        // chains: ORDER + items (idx/pidx ints, swing/twist hex)
        let rec_chains = cout["chains"].as_array().unwrap();
        assert_eq!(rig.chains.len(), rec_chains.len(), "{m}: chain count");
        for (i, (gk, gitems)) in rig.chains.iter().enumerate() {
            let e = &rec_chains[i];
            assert_eq!(gk, e[0].as_str().unwrap(), "{m}: chain key ORDER");
            let eitems = e[1].as_array().unwrap();
            assert_eq!(gitems.len(), eitems.len(), "{m}: chain {gk} item count");
            for (j, (gi, ei)) in gitems.iter().zip(eitems.iter()).enumerate() {
                assert_eq!(
                    gi.idx as i64,
                    ei["idx"].as_i64().unwrap(),
                    "{m}: {gk}[{j}].idx"
                );
                assert_eq!(
                    gi.pidx as i64,
                    ei["pidx"].as_i64().unwrap(),
                    "{m}: {gk}[{j}].pidx"
                );
                assert_eq!(
                    json!(gi.swing.iter().map(|x| hex_of(*x)).collect::<Vec<_>>()),
                    ei["swing"],
                    "{m}: {gk}[{j}].swing"
                );
                assert_eq!(
                    json!(gi.twist.iter().map(|x| hex_of(*x)).collect::<Vec<_>>()),
                    ei["twist"],
                    "{m}: {gk}[{j}].twist"
                );
            }
        }

        // scalar
        assert_eq!(
            hex_of(rig.scalar),
            cout["scalar"].as_str().unwrap(),
            "{m}: scalar"
        );

        // console events (TS-side facts; Rust kernel silent by design)
        let exp_console: Value = match m.as_str() {
            "fromConfig_empty_chain" => {
                json!([[
                    "log",
                    [
                        "Error - Rig.fromConfig : No joint names for chain ",
                        "pelvis"
                    ]
                ]])
            }
            "fromConfig_pelvis_all_missing" => {
                json!([["warn", ["Rig.buildRigScalar: chain \"pelvis\" resolved to no joints, keeping default scalar."]]])
            }
            _ => json!([]),
        };
        assert_eq!(&cout["console"], &exp_console, "{m}: console events");

        total += 1;
    }

    assert_eq!(total, 16, "case count must match the frozen oracle");
    println!("rig oracle parity: {total} cases, strict bit-exact (oracle verified independently before freezing)");
}
