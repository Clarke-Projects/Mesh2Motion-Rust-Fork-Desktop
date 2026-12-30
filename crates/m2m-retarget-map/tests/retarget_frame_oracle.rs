use m2m_retarget_map::retarget_frame::apply_frame;
use m2m_retarget_map::retarget_joint::Joint;
use m2m_retarget_map::retarget_pose::Pose;
use m2m_retarget_map::retarget_retargeter::SourceWorld;
use m2m_retarget_map::retarget_rig::Rig;
use m2m_retarget_map::retarget_rigitem::RigItem;
use m2m_retarget_map::retarget_transform::Transform;
use serde_json::Value;

fn f(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().unwrap(), 16).unwrap())
}
fn arr<const N: usize>(v: &Value) -> [f64; N] {
    std::array::from_fn(|i| f(&v[i]))
}
fn tr(v: &Value) -> Transform {
    Transform {
        rot: arr(&v["rot"]),
        pos: arr(&v["pos"]),
        scl: arr(&v["scl"]),
    }
}
fn int(v: &Value) -> i32 {
    v.as_i64().unwrap() as i32
}
fn parse_pose(v: &Value) -> Pose {
    Pose {
        root_offset: tr(&v["rootOffset"]),
        pose_offset: tr(&v["poseOffset"]),
        name_idx: v["nameIdx"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e[0].as_str().unwrap().to_string(), int(&e[1])))
            .collect(),
        joints: v["joints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| Joint {
                name: j["name"].as_str().unwrap().to_string(),
                index: int(&j["index"]),
                pindex: int(&j["pindex"]),
                is_root: j["isRoot"].as_bool().unwrap(),
                idx: int(&j["idx"]),
                children: j["children"].as_array().unwrap().iter().map(int).collect(),
                local: tr(&j["local"]),
                world: tr(&j["world"]),
            })
            .collect(),
    }
}
fn parse_rig(v: &Value) -> Rig {
    Rig {
        scalar: f(&v["scalar"]),
        tpose: parse_pose(&v["tpose"]),
        chains: v["chains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e[0].as_str().unwrap().to_string(),
                    e[1].as_array()
                        .unwrap()
                        .iter()
                        .map(|i| RigItem {
                            idx: int(&i["idx"]),
                            pidx: int(&i["pidx"]),
                            swing: arr(&i["swing"]),
                            twist: arr(&i["twist"]),
                        })
                        .collect(),
                )
            })
            .collect(),
    }
}
fn eq_tr(a: &Transform, e: &Transform, name: &str, index: usize) {
    for (j, (x, y)) in a
        .rot
        .iter()
        .chain(&a.pos)
        .chain(&a.scl)
        .zip(e.rot.iter().chain(&e.pos).chain(&e.scl))
        .enumerate()
    {
        assert_eq!(
            x.to_bits(),
            y.to_bits(),
            "{name}, joint {index}, component {j}"
        );
    }
}
fn eq_local(p: &Pose, v: &Value, name: &str) {
    assert_eq!(p.joints.len(), v.as_array().unwrap().len());
    for (i, (j, e)) in p.joints.iter().zip(v.as_array().unwrap()).enumerate() {
        eq_tr(&j.local, &tr(e), name, i);
    }
}

#[test]
fn actual_original_frame_sequence_and_chunk_reconstruction() {
    let r: Value =
        serde_json::from_str(include_str!("fixtures/retarget_frame_original.json")).unwrap();
    assert_eq!(
        r["source_sha256"],
        "9f455ca9d516ca2b03239a9a0e001edea951cab6bc8fd4370f8bb202f77c91e3"
    );
    let cases = r["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 4);
    let mut total = 0;
    for c in cases {
        let name = c["scenario"]["name"].as_str().unwrap();
        let source = parse_rig(&c["source"]);
        let target = parse_rig(&c["target"]);
        let frames = c["frames"].as_array().unwrap();
        for chunk in [1, 3, 7, frames.len()] {
            let mut work = parse_pose(&c["working"]);
            for (i, frame) in frames.iter().enumerate() {
                if i > 0 && i % chunk == 0 {
                    // faithful DTO reconstruction, NOT Pose::clone (which drops idx).
                    let mut next = parse_pose(&c["working"]);
                    for (dst, src) in next.joints.iter_mut().zip(&work.joints) {
                        dst.local = src.local;
                    }
                    work = next;
                }
                eq_local(&work, &frame["before"], name);
                let obs: Vec<_> = frame["observed"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .map(|(i, o)| {
                        assert_eq!(o["index"].as_u64().unwrap() as usize, i);
                        SourceWorld {
                            pos: arr(&o["position"]),
                            rot: arr(&o["quaternion"]),
                        }
                    })
                    .collect();
                apply_frame(&source, &target, &obs, &mut work).unwrap();
                eq_local(&work, &frame["after"], name);
            }
        }
        total += frames.len();
    }
    assert_eq!(total, 56);
}

// Production regression: one mapped spine bone is a valid adapted rig,
// not a two-end interpolation interval. Use frozen real source frame
// observations, and compare the dispatcher to the independently qualified
// single-joint swing/twist route rather than the old NaN-producing primitive.
#[test]
fn actual_observed_single_spine_joint_remains_finite_and_moves() {
    use m2m_retarget_map::retarget_retargeter::apply_chain;
    let r: Value =
        serde_json::from_str(include_str!("fixtures/retarget_frame_original.json")).unwrap();
    let mut checked = 0;
    let mut moved = false;
    for case in r["cases"].as_array().unwrap() {
        let mut source = parse_rig(&case["source"]);
        let mut target = parse_rig(&case["target"]);
        source
            .chains
            .retain(|(name, items)| name == "spine" && !items.is_empty());
        target
            .chains
            .retain(|(name, items)| name == "spine" && !items.is_empty());
        if source.chains.is_empty() || target.chains.is_empty() {
            continue;
        }
        source.chains[0].1.truncate(1);
        target.chains[0].1.truncate(1);
        let source_index = source.chains[0].1[0].idx as usize;
        let target_index = target.chains[0].1[0].idx as usize;
        for frame in case["frames"].as_array().unwrap() {
            let obs: Vec<_> = frame["observed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| SourceWorld {
                    pos: arr(&o["position"]),
                    rot: arr(&o["quaternion"]),
                })
                .collect();
            let mut work = parse_pose(&case["working"]);
            let mut reference = parse_pose(&case["working"]);
            let before = work.joints[target_index].local.rot;
            apply_frame(&source, &target, &obs, &mut work).unwrap();
            apply_chain(
                Some(&source.chains[0].1),
                Some(&target.chains[0].1),
                &[obs[source_index]],
                &target.tpose,
                &mut reference,
            )
            .unwrap();
            let got = work.joints[target_index].local.rot;
            assert!(got.iter().all(|v| v.is_finite()));
            assert!(got.iter().map(|v| v * v).sum::<f64>() > 0.99);
            assert_eq!(got, reference.joints[target_index].local.rot);
            moved |= got.iter().zip(before).any(|(a, b)| (a - b).abs() > 1e-6);
            checked += 1;
        }
    }
    assert!(
        checked > 0 && moved,
        "actual observed singleton spine motion"
    );
}

fn append_u32(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&(n as u32).to_le_bytes());
}
fn append_i32(out: &mut Vec<u8>, n: i32) {
    out.extend_from_slice(&n.to_le_bytes());
}
fn append_f64(out: &mut Vec<u8>, n: f64) {
    out.extend_from_slice(&n.to_le_bytes());
}
fn append_tr(out: &mut Vec<u8>, t: &Transform) {
    for n in t.rot.iter().chain(&t.pos).chain(&t.scl) {
        append_f64(out, *n);
    }
}
fn append_chains(out: &mut Vec<u8>, r: &Rig) {
    for (name, items) in &r.chains {
        append_u32(out, name.len());
        out.extend_from_slice(name.as_bytes());
        append_u32(out, items.len());
        for i in items {
            append_i32(out, i.idx);
            append_i32(out, i.pidx);
            for n in i.swing.iter().chain(&i.twist) {
                append_f64(out, *n);
            }
        }
    }
}
fn encode_wire(source: &Rig, target: &Rig, work: &Pose, frames: &[Value]) -> Vec<u8> {
    let mut b = b"RTS1".to_vec();
    for n in [
        source.tpose.joints.len(),
        target.tpose.joints.len(),
        source.chains.len(),
        target.chains.len(),
        frames.len(),
    ] {
        append_u32(&mut b, n);
    }
    append_f64(&mut b, source.scalar);
    append_f64(&mut b, target.scalar);
    for j in &source.tpose.joints {
        append_i32(&mut b, j.pindex);
        for n in j.world.pos {
            append_f64(&mut b, n);
        }
    }
    for j in &target.tpose.joints {
        append_i32(&mut b, j.pindex);
        append_tr(&mut b, &j.local);
    }
    append_tr(&mut b, &work.root_offset);
    append_tr(&mut b, &work.pose_offset);
    for j in &work.joints {
        append_i32(&mut b, j.pindex);
        append_tr(&mut b, &j.local);
    }
    append_chains(&mut b, source);
    append_chains(&mut b, target);
    for frame in frames {
        for o in frame["observed"].as_array().unwrap() {
            for n in arr::<3>(&o["position"])
                .into_iter()
                .chain(arr::<4>(&o["quaternion"]))
            {
                append_f64(&mut b, n);
            }
        }
    }
    b
}
#[test]
fn actual_frame_binary_wire_and_malformed_refusal() {
    use m2m_retarget_map::retarget_frame_wire::run_frame_wire;
    let r: Value =
        serde_json::from_str(include_str!("fixtures/retarget_frame_original.json")).unwrap();
    for c in r["cases"].as_array().unwrap() {
        let name = c["scenario"]["name"].as_str().unwrap();
        let source = parse_rig(&c["source"]);
        let target = parse_rig(&c["target"]);
        let frames = c["frames"].as_array().unwrap();
        for count in [1, 3, 7, frames.len()] {
            let mut work = parse_pose(&c["working"]);
            for chunk in frames.chunks(count) {
                let b = encode_wire(&source, &target, &work, chunk);
                let out = run_frame_wire(&b).unwrap();
                let mut expected = b"RTO1".to_vec();
                append_u32(&mut expected, work.joints.len());
                append_u32(&mut expected, chunk.len());
                for frame in chunk {
                    for local in frame["after"].as_array().unwrap() {
                        append_tr(&mut expected, &tr(local));
                    }
                }
                assert_eq!(out, expected, "{name}");
                for (j, local) in work
                    .joints
                    .iter_mut()
                    .zip(chunk.last().unwrap()["after"].as_array().unwrap())
                {
                    j.local = tr(local);
                }
                if count == 1 {
                    assert!(run_frame_wire(&b[..b.len() - 1]).is_err());
                    let mut extra = b.clone();
                    extra.push(0);
                    assert!(run_frame_wire(&extra).is_err());
                    let mut bad = b.clone();
                    bad[0] = 0;
                    assert!(run_frame_wire(&bad).is_err());
                    let mut cycle = b.clone();
                    cycle[40..44].copy_from_slice(&0i32.to_le_bytes());
                    assert!(run_frame_wire(&cycle).is_err());
                }
            }
        }
    }
}
