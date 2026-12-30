//! PARITY GATE — Retargeter math-core kernels vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_retargeter_oracle_frozen.json` (7 method
//! groups / 68 scenarios captured through a REAL `Retargeter` with REAL rigs
//! and real world-matrix observation) and replays every scenario against the
//! Rust kernels bit-for-bit. Fail-closed: unmapped scenario kinds panic.
//!
//! Bound is STRICT (0 ulp); NaN-tolerant equality ONLY where both sides are
//! NaN. The oracle was verified by an independent Python recompute (11,959
//! checks, 0 errors) BEFORE freezing — see
//! `coordination/reports/M2M-035-RETARGET-BATCH2/RETARGETER-SOURCE-REPORT.md`.
//!
//! Replay notes:
//! - TS-runtime `null` chain slots cannot exist in the Rust domain model; the
//!   gate pins the recorded null-slot FACTS (throw / no-op) and maps the
//!   representable slots through [`ChainSlot`]/`Option`.
//! - `applyEndInterp` null-slot no-ops use `ChainSlot::Null`; missing/empty
//!   src and missing tar are `Err` (TS `TypeError`); empty tar is a silent
//!   no-op (empty loop range).
//! - Working poses are compared as FULL recorded state (locals + stale worlds
//!   + name_idx + offsets) — `setRot`/`setPos` mutate locals only.

use m2m_retarget_map::retarget_joint::Joint;
use m2m_retarget_map::retarget_pose::Pose;
use m2m_retarget_map::retarget_retargeter::{
    apply_chain, apply_end_interp, apply_scaled_translation, apply_swing_twist, is_full_chain,
    root_correction, root_motion_bone_name, ChainSlot, RetargeterError, SourceWorld,
};
use m2m_retarget_map::retarget_rigitem::RigItem;
use m2m_retarget_map::retarget_transform::Transform;
use serde_json::{json, Value};
use std::fs;

const IDENT: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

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
fn i32_of(v: &Value) -> i32 {
    v.as_i64().unwrap() as i32
}

fn parse_transform(v: &Value) -> Transform {
    Transform {
        rot: val_quat(&v["rot"]),
        pos: val_vec3(&v["pos"]),
        scl: val_vec3(&v["scl"]),
    }
}
fn parse_joint(v: &Value) -> Joint {
    let mut j = Joint::new();
    j.name = v["name"].as_str().unwrap().to_string();
    j.index = i32_of(&v["index"]);
    j.pindex = i32_of(&v["pindex"]);
    j.is_root = v["isRoot"].as_bool().unwrap();
    j.children = v["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(i32_of)
        .collect();
    j.local = parse_transform(&v["local"]);
    j.world = parse_transform(&v["world"]);
    j.idx = i32_of(&v["idx"]);
    j
}
fn parse_pose(v: &Value) -> Pose {
    let mut p = Pose::new();
    p.joints = v["joints"]
        .as_array()
        .unwrap()
        .iter()
        .map(parse_joint)
        .collect();
    p.name_idx = v["name_idx"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e[0].as_str().unwrap().to_string(), i32_of(&e[1])))
        .collect();
    p.root_offset = parse_transform(&v["root_offset"]);
    p.pose_offset = parse_transform(&v["pose_offset"]);
    p
}
fn parse_rigitem(v: &Value) -> RigItem {
    RigItem {
        idx: i32_of(&v["idx"]),
        pidx: i32_of(&v["pidx"]),
        swing: val_vec3(&v["swing"]),
        twist: val_vec3(&v["twist"]),
    }
}
fn parse_items(v: &Value) -> Vec<RigItem> {
    v.as_array().unwrap().iter().map(parse_rigitem).collect()
}
/// Recorded chain-slot value → (owned items or None); 'missing'/'null' → None
/// (the CALLER distinguishes them via the raw string; used where both behave
/// identically: applyChain guard, applyScaledTranslation throw).
fn parse_items_opt(v: &Value) -> Option<Vec<RigItem>> {
    match v {
        Value::Array(_) => Some(parse_items(v)),
        _ => None,
    }
}
fn slot_is(v: &Value, tag: &str) -> bool {
    v.as_str() == Some(tag)
}
/// Bit-exact equality with NaN tolerance (both-NaN → equal, payload/sign not
/// compared) — mirrors the oracle verifier's `hex_eq`. Signed zeros stay
/// STRICT (bit patterns differ), matching the verifier.
fn hex_eq_nan(g: f64, e: f64, ctx: &str) {
    assert!(
        hex_of(g) == hex_of(e) || (g.is_nan() && e.is_nan()),
        "{ctx}: {} != {}",
        hex_of(g),
        hex_of(e)
    );
}
fn cmp_transform(g: &Transform, e: &Transform, ctx: &str) {
    for k in 0..3 {
        hex_eq_nan(g.pos[k], e.pos[k], &format!("{ctx}.pos[{k}]"));
    }
    for k in 0..4 {
        hex_eq_nan(g.rot[k], e.rot[k], &format!("{ctx}.rot[{k}]"));
    }
    for k in 0..3 {
        hex_eq_nan(g.scl[k], e.scl[k], &format!("{ctx}.scl[{k}]"));
    }
}
fn cmp_working(got: &Pose, exp: &Value, ctx: &str) {
    let e = parse_pose(exp);
    assert_eq!(got.joints.len(), e.joints.len(), "{ctx}: joint count");
    for (i, (gj, ej)) in got.joints.iter().zip(e.joints.iter()).enumerate() {
        assert_eq!(gj.name, ej.name, "{ctx} j{i}: name");
        assert_eq!(gj.index, ej.index, "{ctx} j{i}: index");
        assert_eq!(gj.pindex, ej.pindex, "{ctx} j{i}: pindex");
        assert_eq!(gj.is_root, ej.is_root, "{ctx} j{i}: isRoot");
        assert_eq!(gj.children, ej.children, "{ctx} j{i}: children");
        assert_eq!(gj.idx, ej.idx, "{ctx} j{i}: idx");
        cmp_transform(&gj.local, &ej.local, &format!("{ctx} j{i}.local"));
        cmp_transform(&gj.world, &ej.world, &format!("{ctx} j{i}.world"));
    }
    cmp_transform(
        &got.root_offset,
        &e.root_offset,
        &format!("{ctx}.root_offset"),
    );
    cmp_transform(
        &got.pose_offset,
        &e.pose_offset,
        &format!("{ctx}.pose_offset"),
    );
    assert_eq!(got.name_idx, e.name_idx, "{ctx}: name_idx");
}
fn assert_threw(row: &Value, err_name: &str, ctx: &str) {
    let threw = row["threw"]
        .as_object()
        .unwrap_or_else(|| panic!("{ctx}: expected a throw"));
    assert_eq!(
        threw["errName"].as_str().unwrap(),
        err_name,
        "{ctx}: errName"
    );
}

#[test]
fn retargeter_math_core_parity() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_retargeter_oracle_frozen.json"
    );
    let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(fixture["version"].as_i64(), Some(1));
    let cases = fixture["cases"].as_object().unwrap();
    assert_eq!(cases.len(), 7, "case count must match the frozen oracle");
    let mut scenarios = 0u64;

    // ---- 1) set_root_correction_x ----
    for row in cases["set_root_correction_x"][0]["out"]["rows"]
        .as_array()
        .unwrap()
    {
        let deg = f64_from_hex(row["degrees"].as_str().unwrap());
        let (q, has) = root_correction(deg);
        let exp_q = row["quat"].as_array().unwrap();
        for k in 0..4 {
            assert_eq!(
                hex_of(q[k]),
                exp_q[k].as_str().unwrap(),
                "rootcorr deg={deg} quat[{k}]"
            );
        }
        assert_eq!(row["has"].as_bool().unwrap(), has, "rootcorr deg={deg} has");
        assert!(
            row["console"].as_array().unwrap().is_empty(),
            "rootcorr deg={deg} console"
        );
        assert!(row["threw"].is_null(), "rootcorr deg={deg} threw");
        scenarios += 1;
    }

    // ---- 2) root_motion_bone_name ----
    let in_scens = cases["root_motion_bone_name"][0]["in"]["scenarios"]
        .as_array()
        .unwrap();
    let out_rows = cases["root_motion_bone_name"][0]["out"]["rows"]
        .as_array()
        .unwrap();
    assert_eq!(in_scens.len(), out_rows.len(), "rmn rows/scenarios");
    for (scen, row) in in_scens.iter().zip(out_rows.iter()) {
        let pelvis = &scen["pelvis"];
        let bone_names: Vec<String> = scen["bone_names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        let ctx = format!("rmn(pelvis={pelvis})");
        if slot_is(pelvis, "null") {
            // TS fact: null !== undefined → null.length throws. Rust domain
            // cannot hold null chains; pin the recorded throw.
            assert_threw(row, "TypeError", &ctx);
            scenarios += 1;
            continue;
        }
        let items: Vec<RigItem> = match pelvis {
            Value::Array(idxs) => idxs
                .iter()
                .map(|i| {
                    let mut it = RigItem::new();
                    it.idx = i32_of(i);
                    it
                })
                .collect(),
            _ => Vec::new(), // 'missing' / 'empty' → None / Some(empty)
        };
        let chain_arg: Option<&[RigItem]> = if slot_is(pelvis, "missing") {
            None
        } else {
            Some(&items)
        };
        let res = root_motion_bone_name(chain_arg, &bone_names);
        if let Some(name) = &res {
            assert_eq!(
                row["result"]["kind"].as_str().unwrap(),
                "name",
                "{ctx}: kind"
            );
            assert_eq!(
                row["result"]["name"].as_str().unwrap(),
                name.as_str(),
                "{ctx}: name"
            );
            assert!(
                row["console"].as_array().unwrap().is_empty(),
                "{ctx}: console"
            );
        } else {
            assert_eq!(
                row["result"]["kind"].as_str().unwrap(),
                "null",
                "{ctx}: kind"
            );
            assert_eq!(
                row["console"],
                json!([["warn", ["Retargeter: Could not find a root motion bone. Baked animation will have no position track"]]]),
                "{ctx}: console warn"
            );
        }
        assert!(row["threw"].is_null(), "{ctx}: threw");
        scenarios += 1;
    }

    // ---- 3) is_full_chain ----
    for row in cases["is_full_chain"][0]["out"]["rows"].as_array().unwrap() {
        let scen = row["scenario"].as_str().unwrap();
        let chain = &row["chain"];
        let ctx = format!("is_full_chain({scen})");
        if scen == "missing" {
            let res = is_full_chain(None);
            assert!(
                matches!(res, Err(RetargeterError::TsTypeError(_))),
                "{ctx}: expected Err"
            );
            assert_threw(row, "TypeError", &ctx);
        } else if scen == "null_slot" {
            // TS fact: null.length throws; unrepresentable in Rust — pin the fact.
            assert_threw(row, "TypeError", &ctx);
        } else {
            let items = if slot_is(chain, "missing") || slot_is(chain, "null") {
                Vec::new()
            } else {
                parse_items(chain)
            };
            let arg: Option<&[RigItem]> = if slot_is(chain, "missing") {
                None
            } else {
                Some(&items)
            };
            let res = is_full_chain(arg).unwrap();
            assert_eq!(
                row["result"]["value"].as_bool().unwrap(),
                res,
                "{ctx}: value"
            );
            assert!(row["threw"].is_null(), "{ctx}: threw");
        }
        assert!(
            row["console"].as_array().unwrap().is_empty(),
            "{ctx}: console"
        );
        scenarios += 1;
    }

    // ---- 4) applySwingTwist ----
    for row in cases["applySwingTwist"][0]["out"]["rows"]
        .as_array()
        .unwrap()
    {
        let tag = row["tag"].as_str().unwrap();
        let ctx = format!("swingtwist({tag})");
        let tpose = parse_pose(&row["tpose"]);
        let working = parse_pose(&row["working_pre"]);
        let item = parse_rigitem(&row["item"]);
        let sdir = val_vec3(&row["sdir"]);
        let tdir = val_vec3(&row["tdir"]);
        let q = apply_swing_twist(&item, sdir, tdir, &tpose, &working)
            .unwrap_or_else(|e| panic!("{ctx}: {e}"));
        let exp_q = row["result"]["quat"].as_array().unwrap();
        for k in 0..4 {
            assert_eq!(hex_of(q[k]), exp_q[k].as_str().unwrap(), "{ctx} quat[{k}]");
        }
        // the method does NOT mutate the working pose
        cmp_working(&working, &row["working_post"], &ctx);
        assert!(
            row["console"].as_array().unwrap().is_empty(),
            "{ctx}: console"
        );
        assert!(row["threw"].is_null(), "{ctx}: threw");
        scenarios += 1;
    }

    // ---- 5) applyChain ----
    for row in cases["applyChain"][0]["out"]["rows"].as_array().unwrap() {
        let tag = row["tag"].as_str().unwrap();
        let key = row["key"].as_str().unwrap().to_string();
        let ctx = format!("applyChain({tag})");
        let src_owned = parse_items_opt(&row["src_chain"]);
        let tar_owned = parse_items_opt(&row["tar_chain"]);
        let tpose = parse_pose(&row["tar_tpose"]);
        let mut working = parse_pose(&row["working_pre"]);
        let observations: Vec<SourceWorld> = row["observations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| {
                assert!(
                    o.get("kind").is_none(),
                    "{ctx}: undefined observation (DTO contract)"
                );
                SourceWorld {
                    pos: val_vec3(&o["pos"]),
                    rot: val_quat(&o["rot"]),
                }
            })
            .collect();
        let res = apply_chain(
            src_owned.as_deref(),
            tar_owned.as_deref(),
            &observations,
            &tpose,
            &mut working,
        )
        .unwrap_or_else(|e| panic!("{ctx}: {e}"));
        // guard expectation: missing/empty src or tar → warn + no-op
        let guarded = src_owned.as_ref().is_none_or(Vec::is_empty)
            || tar_owned.as_ref().is_none_or(Vec::is_empty);
        let exp_console = if guarded {
            json!([[
                "warn",
                ["Retargeter: Missing source or target chain for key ", key]
            ]])
        } else {
            json!([])
        };
        assert_eq!(&row["console"], &exp_console, "{ctx}: console");
        if guarded {
            assert!(res.is_none(), "{ctx}: expected guard (Ok(None))");
        } else {
            assert!(res.is_some(), "{ctx}: expected applied steps");
        }
        assert!(row["threw"].is_null(), "{ctx}: threw");
        cmp_working(&working, &row["working_post"], &ctx);
        scenarios += 1;
    }

    // ---- 6) applyEndInterp ----
    for row in cases["applyEndInterp"][0]["out"]["rows"]
        .as_array()
        .unwrap()
    {
        let tag = row["tag"].as_str().unwrap();
        let ctx = format!("applyEndInterp({tag})");
        let src_owned = parse_items_opt(&row["src_chain"]);
        let tar_owned = parse_items_opt(&row["tar_chain"]);
        let src_slot = if slot_is(&row["src_chain"], "null") {
            ChainSlot::Null
        } else if slot_is(&row["src_chain"], "missing") {
            ChainSlot::Missing
        } else {
            ChainSlot::Items(src_owned.as_deref().unwrap_or(&[]))
        };
        let tar_slot = if slot_is(&row["tar_chain"], "null") {
            ChainSlot::Null
        } else if slot_is(&row["tar_chain"], "missing") {
            ChainSlot::Missing
        } else {
            ChainSlot::Items(tar_owned.as_deref().unwrap_or(&[]))
        };
        let tpose = parse_pose(&row["tar_tpose"]);
        let mut working = parse_pose(&row["working_pre"]);
        let (a_rot, b_rot) = if row["ends"].is_null() {
            (IDENT, IDENT) // kernel errors before using them when src is missing/empty
        } else {
            (
                val_quat(&row["ends"]["first"]["rot"]),
                val_quat(&row["ends"]["last"]["rot"]),
            )
        };
        let res = apply_end_interp(src_slot, tar_slot, a_rot, b_rot, &tpose, &mut working);
        let null_slot = matches!(src_slot, ChainSlot::Null) || matches!(tar_slot, ChainSlot::Null);
        let src_bad = match src_slot {
            ChainSlot::Missing => true,
            ChainSlot::Items(s) => s.is_empty(),
            ChainSlot::Null => false,
        };
        let tar_missing = matches!(tar_slot, ChainSlot::Missing);
        if null_slot {
            assert!(
                res.is_ok() && res.unwrap().is_none(),
                "{ctx}: expected silent no-op"
            );
            assert!(row["threw"].is_null(), "{ctx}: threw");
        } else if src_bad || tar_missing {
            assert!(
                matches!(res, Err(RetargeterError::TsTypeError(_))),
                "{ctx}: expected Err"
            );
            assert_threw(row, "TypeError", &ctx);
        } else {
            let n = res.unwrap().unwrap();
            let tar_len = match tar_slot {
                ChainSlot::Items(t) => t.len(),
                _ => 0,
            };
            // empty tar → 0 applied; else count+1 iterations
            let expected = if tar_len == 0 { 0 } else { tar_len };
            assert_eq!(n, expected, "{ctx}: applied count");
            assert!(row["threw"].is_null(), "{ctx}: threw");
        }
        assert!(
            row["console"].as_array().unwrap().is_empty(),
            "{ctx}: console"
        );
        cmp_working(&working, &row["working_post"], &ctx);
        scenarios += 1;
    }

    // ---- 7) applyScaledTranslation ----
    for row in cases["applyScaledTranslation"][0]["out"]["rows"]
        .as_array()
        .unwrap()
    {
        let tag = row["tag"].as_str().unwrap();
        let ctx = format!("applyScaledTranslation({tag})");
        let src_owned = parse_items_opt(&row["src_chain"]);
        let tar_owned = parse_items_opt(&row["tar_chain"]);
        let tpose = parse_pose(&row["tar_tpose"]);
        let mut working = parse_pose(&row["working_pre"]);
        let src_scalar = f64_from_hex(row["src_scalar"].as_str().unwrap());
        let tar_scalar = f64_from_hex(row["tar_scalar"].as_str().unwrap());
        let obs = &row["src_world_pos_observed"];
        let swp = if obs.is_null() || obs.get("kind").is_some() {
            [0.0; 3] // kernel errors at the slot check before reading it
        } else {
            val_vec3(&obs["pos"])
        };
        let stp = if row["src_tpose_world_pos"].is_null() {
            [0.0; 3] // kernel errors at the slot check before reading it (missing/empty chain scenarios)
        } else {
            val_vec3(&row["src_tpose_world_pos"])
        };
        let res = apply_scaled_translation(
            src_owned.as_deref(),
            tar_owned.as_deref(),
            swp,
            stp,
            tar_scalar,
            src_scalar,
            &tpose,
            &mut working,
        );
        let chain_bad = src_owned.as_ref().is_none_or(Vec::is_empty)
            || tar_owned.as_ref().is_none_or(Vec::is_empty);
        if chain_bad {
            assert!(
                matches!(res, Err(RetargeterError::TsTypeError(_))),
                "{ctx}: expected Err"
            );
            assert_threw(row, "TypeError", &ctx);
        } else {
            match res {
                Ok(()) => {
                    assert!(row["threw"].is_null(), "{ctx}: threw");
                }
                Err(RetargeterError::RangeError(_)) => {
                    assert_threw(row, "RangeError", &ctx);
                }
                Err(e) => panic!("{ctx}: unexpected error {e}"),
            }
        }
        assert!(
            row["console"].as_array().unwrap().is_empty(),
            "{ctx}: console"
        );
        cmp_working(&working, &row["working_post"], &ctx);
        scenarios += 1;
    }

    assert_eq!(scenarios, 68, "scenario count must match the frozen oracle");
    println!(
        "retargeter math-core parity: 7 method groups / {scenarios} scenarios, strict bit-exact (oracle verified independently before freezing)"
    );
}
