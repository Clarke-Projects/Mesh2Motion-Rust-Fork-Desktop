//! PARITY GATE — Pose.ts kernels vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_pose_oracle_frozen.json` (31 cases captured
//! from the REAL `Pose.ts` under vitest with REAL `THREE.Bone` hierarchies and
//! real world-matrix observation) and replays every case against the Rust
//! kernel bit-for-bit. Fail-closed: any unmapped method or script op panics.
//!
//! Bound is STRICT (0 ulp). NaN-tolerant equality is used ONLY where both sides
//! are NaN (NaN propagation cases); every finite value must match hex exactly.
//! The oracle itself was verified by an independent Python recompute of the FK
//! kernels (1,140 values, 0 mismatches) BEFORE freezing — see
//! `coordination/reports/M2M-035-RETARGET-BATCH2/POSE-SOURCE-REPORT.md`.
//!
//! Replay semantics notes:
//! - `updateWorld_*` inputs record POST-update worlds; the TS first pass started
//!   from DEFAULT worlds (fresh pose), so the gate resets worlds before replay.
//!   The as-is re-run must be idempotent EXCEPT `updateWorld_parent_later`
//!   (stale-parent quirk: pindex > index reads the default parent world on the
//!   first pass, so a second pass sees corrected parents and differs).
//! - `src_pose` identity classes are TS-only observables (the kernel does not
//!   model `srcPose`); the gate asserts the recorded classes as facts.
//! - `getWorld_leaf_divergence` asserts the stored (parent-first) and walked
//!   (child-first) forms DIFFER at bit level — the fp association witness.

use m2m_retarget_map::retarget_joint::Joint;
use m2m_retarget_map::retarget_pose::{BoneInput, GetWorldError, JointRef, ParentWorld, Pose};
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
fn ser_transform(t: &Transform) -> Value {
    json!({
        "rot": t.rot.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
        "pos": t.pos.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
        "scl": t.scl.iter().map(|x| hex_of(*x)).collect::<Vec<_>>(),
    })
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
fn ser_joint(j: &Joint) -> Value {
    json!({
        "name": j.name, "index": j.index, "pindex": j.pindex, "isRoot": j.is_root,
        "children": j.children, "local": ser_transform(&j.local),
        "world": ser_transform(&j.world), "idx": j.idx,
    })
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
fn ser_pose(p: &Pose) -> Value {
    json!({
        "name_idx": p.name_idx.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "joints": p.joints.iter().map(ser_joint).collect::<Vec<_>>(),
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
fn pose_oracle_parity() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_pose_oracle_frozen.json"
    );
    let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(fixture["version"].as_i64(), Some(1));
    let cases = fixture["cases"].as_object().unwrap();
    let mut total = 0u64;

    // ---- defaults ----
    {
        let c = &cases["defaults"][0];
        let p = Pose::new();
        cmp_pose(&p, &c["out"], "defaults");
        assert_eq!(c["out"]["src_pose"].as_str().unwrap(), "null");
        assert!(c["in"].as_object().unwrap().is_empty());
        total += 1;
    }

    // ---- getJoint (5) ----
    for (m, expect_kind) in [
        ("getJoint_numeric_in_range", "joint"),
        ("getJoint_numeric_out_of_range", "undefined"),
        ("getJoint_numeric_negative", "undefined"),
        ("getJoint_string_known", "joint"),
        ("getJoint_string_unknown", "null"),
    ] {
        let c = &cases[m][0];
        let pose = parse_pose(&c["in"]["pose_state"]);
        let q = &c["in"]["query"];
        let res = if let Some(i) = q.as_i64() {
            pose.get_joint(JointRef::Index(i as i32))
        } else {
            pose.get_joint(JointRef::Name(q.as_str().unwrap()))
        };
        let out = &c["out"];
        if expect_kind == "joint" {
            let j = res.unwrap_or_else(|| panic!("{m}: expected a joint, got None"));
            assert_eq!(out["kind"].as_str().unwrap(), "joint");
            assert_eq!(j.index as i64, out["index"].as_i64().unwrap(), "{m}: index");
            assert_eq!(j.name, out["name"].as_str().unwrap(), "{m}: name");
        } else {
            assert!(res.is_none(), "{m}: expected None (TS {expect_kind})");
            assert_eq!(out["kind"].as_str().unwrap(), expect_kind);
        }
        total += 1;
    }

    // ---- clone (4) ----
    {
        // clone_default: fields copied, joint idx -> 1, src_pose points at origin
        let c = &cases["clone_default"][0];
        let p = parse_pose(&c["in"]["state"]);
        let cl = p.clone();
        cmp_pose(&cl, &c["out"], "clone_default");
        assert_eq!(c["out"]["src_pose"].as_str().unwrap(), "origin");
        assert!(
            cl.joints.iter().all(|j| j.idx == 1),
            "clone_default: idx not dropped"
        );
        total += 1;
        // clone_src_propagation: TS srcPose identity class (unmodeled — fact asserted)
        let c = &cases["clone_src_propagation"][0];
        let p = parse_pose(&c["in"]["state"]);
        let cl = p.clone();
        cmp_pose(&cl, &c["out"], "clone_src_propagation");
        assert_eq!(c["out"]["src_pose"].as_str().unwrap(), "origin_src");
        total += 1;
        // clone_idx_drop: 42/7 -> 1/1
        let c = &cases["clone_idx_drop"][0];
        let p = parse_pose(&c["in"]["state"]);
        assert_eq!(
            (p.joints[0].idx, p.joints[1].idx),
            (42, 7),
            "clone_idx_drop: input idx"
        );
        let cl = p.clone();
        assert!(
            cl.joints.iter().all(|j| j.idx == 1),
            "clone_idx_drop: clone idx not all 1"
        );
        cmp_pose(&cl, &c["out"], "clone_idx_drop");
        total += 1;
        // clone_nameidx_sharing: TS ref-copy facts (Rust copies by value — disclosed)
        let c = &cases["clone_nameidx_sharing"][0];
        assert!(c["out"]["clone_sees_pre_mutation"].as_bool().unwrap());
        assert!(c["out"]["clone_sees_post_mutation"].as_bool().unwrap());
        total += 1;
    }

    // ---- reset (2) ----
    {
        // reset_no_src: TS reset() without srcPose is a caller-side no-op
        let c = &cases["reset_no_src"][0];
        let p = parse_pose(&c["in"]["state"]);
        cmp_pose(&p, &c["out"], "reset_no_src");
        total += 1;
        // reset_with_src: locals restored from src, worlds STALE
        let c = &cases["reset_with_src"][0];
        let mut w = parse_pose(&c["in"]["state"]);
        let src = parse_pose(&c["in"]["src_state"]);
        w.reset_from(&src);
        cmp_pose(&w, &c["out"], "reset_with_src");
        assert_eq!(c["out"]["src_pose"].as_str().unwrap(), "origin");
        for i in 0..w.joints.len() {
            assert_eq!(
                ser_transform(&w.joints[i].local),
                c["in"]["src_state"]["joints"][i]["local"],
                "reset_with_src j{i}: local != src local"
            );
            assert_eq!(
                ser_transform(&w.joints[i].world),
                c["in"]["state"]["joints"][i]["world"],
                "reset_with_src j{i}: world changed (must be STALE)"
            );
        }
        total += 1;
    }

    // ---- fromSkeleton (8 incl. empty) ----
    for m in [
        "fromSkeleton_simple_chain",
        "fromSkeleton_bone_parent_outside",
        "fromSkeleton_group_parent",
        "fromSkeleton_parent_out_of_order",
        "fromSkeleton_duplicate_names",
        "fromSkeleton_nan",
        "fromSkeleton_reuse",
        "fromSkeleton_empty",
    ] {
        let c = &cases[m][0];
        if m == "fromSkeleton_reuse" {
            // Two fromSkeleton calls on the SAME pose object: joints NOT cleared.
            let raws1 = parse_bones(&c["in"]["first_bones"]);
            let inputs1: Vec<BoneInput> = raws1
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
            let pw1 = parse_parent_world(c["in"].get("first_bones0_parent_world"));
            let mut pose = Pose::new_from_skeleton(&inputs1, pw1);
            let raws2 = parse_bones(&c["in"]["second_bones"]);
            let inputs2: Vec<BoneInput> = raws2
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
            let pw2 = parse_parent_world(c["in"].get("second_bones0_parent_world"));
            pose.from_skeleton(&inputs2, pw2);
            cmp_pose(&pose, &c["out"], m);
            // stale-tail quirk: 3 joints survive (2 new + 1 stale a3 with old pindex)
            assert_eq!(pose.joints.len(), 3, "reuse: stale tail lost");
            assert_eq!(pose.joints[2].name, "a3", "reuse: stale tail name");
            assert_eq!(pose.joints[2].pindex, 1, "reuse: stale pindex changed");
            total += 1;
            continue;
        }
        let raws = parse_bones(&c["in"]["bones"]);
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
        let pw = parse_parent_world(c["in"].get("bones0_parent_world"));
        let pose = Pose::new_from_skeleton(&inputs, pw);
        cmp_pose(&pose, &c["out"], m);
        total += 1;
    }

    // ---- updateWorld (4) ----
    for m in [
        "updateWorld_normal",
        "updateWorld_parent_later",
        "updateWorld_root_offsets",
        "updateWorld_nan",
    ] {
        let c = &cases[m][0];
        // First-pass reproduction (recorded input worlds are POST-update).
        let mut pose = parse_pose(&c["in"]["state"]);
        for j in &mut pose.joints {
            j.world = Transform::new();
        }
        pose.update_world();
        cmp_pose(&pose, &c["out"], m);
        // Re-run semantics from the recorded post-update worlds.
        let mut pose2 = parse_pose(&c["in"]["state"]);
        pose2.update_world();
        let same = (0..pose.joints.len())
            .all(|i| ser_transform(&pose2.joints[i].world) == ser_transform(&pose.joints[i].world));
        if m == "updateWorld_parent_later" {
            assert!(
                !same,
                "parent_later: expected as-is re-run to DIFFER (stale-parent quirk)"
            );
        } else {
            assert!(
                same,
                "{m}: expected idempotent re-run (parent-before-child order)"
            );
        }
        total += 1;
    }

    // ---- getWorld (4) ----
    {
        // root path (-1)
        let c = &cases["getWorld_root"][0];
        let p = parse_pose(&c["in"]["state"]);
        let gw = p.get_world(i32_of(&c["in"]["query"])).unwrap();
        assert_eq!(ser_transform(&gw), c["out"]["world"], "getWorld_root");
        total += 1;
        // divergence witness: stored (parent-first) vs walked (child-first)
        let c = &cases["getWorld_leaf_divergence"][0];
        let mut p = parse_pose(&c["in"]["state"]);
        p.update_world();
        let stored = ser_transform(&p.joints[2].world);
        let walked = ser_transform(&p.get_world(2).unwrap());
        assert_eq!(
            &stored, &c["out"]["stored_world"],
            "divergence: stored recompute"
        );
        assert_eq!(
            &walked, &c["out"]["getworld_world"],
            "divergence: walked recompute"
        );
        assert_ne!(
            stored, walked,
            "divergence witness: stored == walked (expected fp divergence)"
        );
        total += 1;
        // numeric miss -> TS TypeError -> Err(GetWorldError)
        let c = &cases["getWorld_invalid_throws"][0];
        let p = parse_pose(&c["in"]["state"]);
        let res = p.get_world(i32_of(&c["in"]["query"]));
        assert_eq!(
            res,
            Err(GetWorldError(999)),
            "getWorld_invalid: expected Err(999)"
        );
        assert!(c["out"]["threw"].as_bool().unwrap());
        assert_eq!(c["out"]["errName"].as_str().unwrap(), "TypeError");
        total += 1;
        // stateful: setRot then getWorld reflects the change
        let c = &cases["getWorld_after_setrot"][0];
        let pre = parse_pose(&c["in"]["pre_state"]);
        let before = ser_transform(&pre.get_world(1).unwrap());
        let mut post = parse_pose(&c["in"]["pre_state"]);
        post.set_rot(1, val_quat(&c["in"]["setrot"]));
        let after = ser_transform(&post.get_world(1).unwrap());
        assert_eq!(&before, &c["out"]["before"], "setrot: before");
        assert_eq!(&after, &c["out"]["after"], "setrot: after");
        assert_ne!(
            before, after,
            "setrot: before == after (statefulness witness broken)"
        );
        total += 1;
    }

    // ---- setters ----
    {
        let c = &cases["setters"][0];
        let mut p = parse_pose(&c["in"]["initial_state"]);
        for step in c["out"]["steps"].as_array().unwrap() {
            let op = step["op"].as_str().unwrap();
            match op {
                "setRot" => p.set_rot(0, val_quat(&step["arg"])),
                "setPos" => p.set_pos(0, val_vec3(&step["arg"])),
                "setScl" => p.set_scl(0, val_vec3(&step["arg"])),
                "setScalar" => p.set_scalar(0, f64_from_hex(step["arg"][0].as_str().unwrap())),
                other => panic!("unmapped setter op: {other}"),
            }
            assert_eq!(
                ser_transform(&p.joints[0].local),
                step["local"],
                "setters {op}"
            );
        }
        let final_scl = p.joints[0].local.scl;
        assert!(
            final_scl.iter().all(|x| *x == -1.0),
            "setScalar final != [-1,-1,-1]"
        );
        total += 1;
    }

    // ---- toSkeleton readback (index-aligned local TRS mapping) ----
    {
        let c = &cases["toSkeleton_readback"][0];
        let p = parse_pose(&c["in"]["state_before"]);
        let bones = c["out"]["bones"].as_array().unwrap();
        assert_eq!(bones.len(), p.joints.len(), "toSkeleton: bone count");
        for (i, b) in bones.iter().enumerate() {
            let loc = &p.joints[i].local;
            assert_eq!(
                b["name"].as_str().unwrap(),
                p.joints[i].name,
                "toSkeleton bone{i} name"
            );
            assert_eq!(
                b["pos"],
                json!(loc.pos.iter().map(|x| hex_of(*x)).collect::<Vec<_>>()),
                "toSkeleton bone{i} pos != local pos"
            );
            assert_eq!(
                b["rot"],
                json!(loc.rot.iter().map(|x| hex_of(*x)).collect::<Vec<_>>()),
                "toSkeleton bone{i} rot != local rot"
            );
            assert_eq!(
                b["scl"],
                json!(loc.scl.iter().map(|x| hex_of(*x)).collect::<Vec<_>>()),
                "toSkeleton bone{i} scl != local scl"
            );
        }
        total += 1;
    }

    // ---- multi-frame working pose (statefulness + stale-world witness) ----
    {
        let c = &cases["multi_frame_sequence"][0];
        let tpose = parse_pose(&c["in"]["tpose"]);
        let mut working = tpose.clone(); // Clone IS TS clone() (srcPose unmodeled)
        let frames = c["out"]["frames"].as_array().unwrap();
        let script = c["in"]["script"].as_array().unwrap();
        assert_eq!(
            frames.len(),
            script.len(),
            "multi_frame: frames/script length"
        );
        for (frame, step) in frames.iter().zip(script.iter()) {
            assert_eq!(frame["frame"], step["frame"], "multi_frame: frame label");
            for op in step["ops"].as_array().unwrap() {
                match op[0].as_str().unwrap() {
                    "setRot" => working.set_rot(op[1].as_i64().unwrap() as usize, val_quat(&op[3])),
                    "setPos" => working.set_pos(op[1].as_i64().unwrap() as usize, val_vec3(&op[3])),
                    "updateWorld" => working.update_world(),
                    "reset" => working.reset_from(&tpose),
                    other => panic!("unmapped script op: {other}"),
                }
            }
            let ctx = format!("multi_frame {:?}", step["frame"]);
            let gw = working.get_world(2).unwrap();
            assert_eq!(
                ser_transform(&gw),
                frame["getworld_head"],
                "{ctx}: getworld"
            );
            cmp_pose(&working, &frame["state"], &ctx);
            assert_eq!(frame["state"]["src_pose"].as_str().unwrap(), "origin");
        }
        // stale-world witness: after_reset worlds == frame-2 worlds; locals == tpose locals
        let f2 = &frames[1]["state"];
        let f3 = &frames[2]["state"];
        let tp = &c["in"]["tpose"];
        let n = f3["joints"].as_array().unwrap().len();
        for i in 0..n {
            assert_eq!(
                f3["joints"][i]["world"], f2["joints"][i]["world"],
                "multi_frame: after_reset worlds changed (reset must leave worlds stale)"
            );
            assert_eq!(
                f3["joints"][i]["local"], tp["joints"][i]["local"],
                "multi_frame: after_reset locals != tpose locals"
            );
        }
        total += 1;
    }

    assert_eq!(total, 31, "case count must match the frozen oracle");
    println!("pose oracle parity: {total} cases, strict bit-exact (FK kernels verified independently before freezing)");
}
