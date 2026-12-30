//! Parity gate: `retarget_multiroot::plan_mesh_rebind` vs the frozen oracle
//! `retarget_multiroot_oracle_frozen.json` (sha256 ecdc8b66…, 10 scenes).
//!
//! Fail-closed, strict bit-exact. For every scene the gate:
//!   1. derives `removed_bone_uuids` INDEPENDENTLY from the graph DTO + chain
//!      receipts (removed roots' Bone subtrees; a chain root is disambiguated as
//!      the node whose parent is not a Bone), then
//!   2. feeds each KEPT mesh's recorded inputs into `plan_mesh_rebind` and
//!      compares the plan against the POST receipts:
//!        - kept skeleton uuids (order-exact),
//!        - remapped skinIndex items (integer-exact),
//!        - renormalized skinWeight (Float32-rounded, NaN-tolerant bit compare),
//!   3. cross-checks host receipts the kernel does not own: chain bone_count,
//!      dispose of removed meshes' geometry/material, and mesh membership.
//!
//! Root detection / mesh membership / scene traversal stay host-side (object
//! identity); they are verified here only as consistency receipts, not recomputed.

use m2m_retarget_map::retarget_multiroot::{
    plan_mesh_rebind, MeshRebindInput, MultiRootError, SkinIndex, SkinWeight,
};
use serde_json::Value;
use std::collections::HashSet;

fn ub(h: &str) -> f64 {
    let mut bytes = [0u8; 8];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).expect("hex");
    }
    f64::from_bits(u64::from_be_bytes(bytes))
}

/// f64 -> Float32 -> f64: models Float32BufferAttribute storage of an f64 value.
fn f32w(x: f64) -> f64 {
    (x as f32) as f64
}

fn bit_eq_nan(a: f64, b: f64) -> bool {
    if a.is_nan() && b.is_nan() {
        return true;
    }
    a.to_bits() == b.to_bits()
}

struct Node {
    order: usize,
    uuid: String,
    ntype: String,
    parent_uuid: Option<String>,
    is_bone: bool,
}

fn parse_nodes(g: &Value) -> Vec<Node> {
    g["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .map(|n| Node {
            order: n["order"].as_u64().expect("order") as usize,
            uuid: n["uuid"].as_str().expect("uuid").to_string(),
            ntype: n["type"].as_str().expect("type").to_string(),
            parent_uuid: n["parent_uuid"].as_str().map(|s| s.to_string()),
            is_bone: n["is_bone"].as_bool().expect("is_bone"),
        })
        .collect()
}

fn node_type(nodes: &[Node], uuid: &Option<String>) -> Option<String> {
    uuid.as_ref()
        .and_then(|u| nodes.iter().find(|n| &n.uuid == u).map(|n| n.ntype.clone()))
}

/// Bone uuids in the subtree rooted at `root` (root + descendants via parent links).
/// Children are matched by parent_uuid; for the fixture's removed subtrees (single
/// nodes) this is exact. A UUID DTO cannot fully disambiguate duplicate-uuid
/// children — documented limitation, not exercised by these subtrees.
fn subtree_bone_uuids(nodes: &[Node], root_order: usize) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack = vec![root_order];
    let mut visited: HashSet<usize> = HashSet::new();
    while let Some(ord) = stack.pop() {
        if !visited.insert(ord) {
            continue;
        }
        let node = nodes.iter().find(|n| n.order == ord).expect("node");
        if node.is_bone {
            out.insert(node.uuid.clone());
        }
        for child in nodes
            .iter()
            .filter(|n| n.order != ord && n.parent_uuid.as_deref() == Some(node.uuid.as_str()))
        {
            stack.push(child.order);
        }
    }
    out
}

fn parse_skin_index(v: &Value) -> Option<SkinIndex> {
    if v.is_null() {
        return None;
    }
    Some(SkinIndex {
        count: v["count"].as_u64().expect("si count") as usize,
        items: v["items"]
            .as_array()
            .expect("si items")
            .iter()
            .map(|x| x.as_f64().expect("si item"))
            .collect(),
    })
}

fn parse_skin_weight(v: &Value) -> Option<SkinWeight> {
    if v.is_null() {
        return None;
    }
    let rows = v["rows"]
        .as_array()
        .expect("sw rows")
        .iter()
        .map(|row| {
            let a = row.as_array().expect("row");
            [
                ub(a[0].as_str().expect("w0")),
                ub(a[1].as_str().expect("w1")),
                ub(a[2].as_str().expect("w2")),
                ub(a[3].as_str().expect("w3")),
            ]
        })
        .collect();
    Some(SkinWeight {
        count: v["count"].as_u64().expect("sw count") as usize,
        rows,
    })
}

#[test]
fn multiroot_oracle_parity() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_multiroot_oracle_frozen.json"
    );
    let text = std::fs::read_to_string(path).expect("read fixture");
    let fixture: Value = serde_json::from_str(&text).expect("parse fixture");

    // source pin integrity (authoritative revision the oracle was captured against)
    let pin = fixture["source_sha256"]["MultiRootSkeletonResolver.ts"]
        .as_str()
        .expect("source pin");
    assert!(
        pin.starts_with("77c058a3"),
        "unexpected MultiRootSkeletonResolver.ts pin {pin}"
    );

    let cases = fixture["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 10, "expected 10 scenes");

    let mut meshes_checked = 0usize;
    let mut scenes_with_remaps = 0usize;

    for case in cases {
        let tag = case["tag"].as_str().expect("tag");
        let kept = case["kept_root_uuid"].as_str().expect("kept");
        let nodes = parse_nodes(&case["pre"]["graph"]);
        let chains = case["chains"].as_array().expect("chains");

        // ---- derive removed_bone_uuids independently (graph + chain receipts) ----
        let mut removed: HashSet<String> = HashSet::new();
        for ch in chains {
            let ru = ch["root_uuid"].as_str().expect("chain root");
            if ru == kept {
                continue;
            }
            // a chain root IS a root: its parent is null or not a Bone. Disambiguate
            // duplicate-uuid candidates by that constraint.
            let root_nodes: Vec<&Node> = nodes
                .iter()
                .filter(|n| {
                    n.uuid == ru
                        && n.is_bone
                        && match node_type(&nodes, &n.parent_uuid) {
                            Some(t) => t != "Bone",
                            None => true,
                        }
                })
                .collect();
            assert!(
                !root_nodes.is_empty(),
                "{tag}: removed chain root {ru} is not a Bone-root in graph"
            );
            for rn in root_nodes {
                for u in subtree_bone_uuids(&nodes, rn.order) {
                    removed.insert(u);
                }
            }
        }

        // ---- pre/post mesh maps by name ----
        let pre_meshes: Vec<&Value> = case["pre"]["meshes"]
            .as_array()
            .expect("pre meshes")
            .iter()
            .collect();
        let post_meshes: Vec<&Value> = case["post"]["meshes"]
            .as_array()
            .expect("post meshes")
            .iter()
            .collect();
        let find_pre = |name: &str| pre_meshes.iter().find(|m| m["name"].as_str() == Some(name));

        // ---- kernel rebind plan per kept mesh vs POST receipts ----
        for pm in &post_meshes {
            let name = pm["name"].as_str().expect("mesh name");
            let pre = find_pre(name)
                .unwrap_or_else(|| panic!("{tag}/{name}: kept mesh missing from pre"));
            let old_uuids: Vec<String> = pre["skeleton_bones"]
                .as_array()
                .expect("skeleton_bones")
                .iter()
                .map(|x| x.as_str().expect("bone uuid").to_string())
                .collect();
            let sidx = parse_skin_index(&pre["skinIndex"]);
            let swt = parse_skin_weight(&pre["skinWeight"]);

            let plan = plan_mesh_rebind(MeshRebindInput {
                old_bone_uuids: &old_uuids,
                removed_bone_uuids: &removed,
                skin_index: sidx.as_ref(),
                skin_weight: swt.as_ref(),
            })
            .expect("canonical fixture buffers are well-formed");
            meshes_checked += 1;
            if plan.skin_index.is_some() {
                scenes_with_remaps += 1;
            }

            // (a) kept skeleton uuids, order-exact
            let want_skel: Vec<&str> = pm["skeleton_bones"]
                .as_array()
                .expect("post skeleton")
                .iter()
                .map(|x| x.as_str().expect("bone uuid"))
                .collect();
            let got_skel: Vec<&str> = plan
                .kept_skeleton_uuids
                .iter()
                .map(|s| s.as_str())
                .collect();
            assert_eq!(
                got_skel, want_skel,
                "{tag}/{name}: kept skeleton mismatch\n  got  {got_skel:?}\n  want {want_skel:?}"
            );

            // (b) remapped skinIndex items (integer-exact)
            if let (Some(got), Some(want)) =
                (plan.skin_index.as_ref(), parse_skin_index(&pm["skinIndex"]))
            {
                assert_eq!(got.count, want.count, "{tag}/{name}: skinIndex count");
                assert_eq!(
                    got.items, want.items,
                    "{tag}/{name}: skinIndex items mismatch\n  got  {:?}\n  want {:?}",
                    got.items, want.items
                );
            } else {
                assert!(
                    plan.skin_index.is_none() && pm["skinIndex"].is_null(),
                    "{tag}/{name}: skinIndex presence mismatch (missing-attrs no-op)"
                );
            }

            // (c) renormalized skinWeight (Float32-rounded, NaN-tolerant bit compare)
            if let (Some(got), Some(want)) = (
                plan.skin_weight.as_ref(),
                parse_skin_weight(&pm["skinWeight"]),
            ) {
                assert_eq!(got.count, want.count, "{tag}/{name}: skinWeight count");
                for v in 0..want.count {
                    for c in 0..4 {
                        let g = f32w(got.rows[v][c]);
                        let w = want.rows[v][c];
                        assert!(
                            bit_eq_nan(g, w),
                            "{tag}/{name}: skinWt[{v}][{c}] {} != {} (raw {:?} vs {:?})",
                            g.to_bits(),
                            w.to_bits(),
                            got.rows[v][c],
                            want.rows[v][c]
                        );
                    }
                }
            } else {
                assert!(
                    plan.skin_weight.is_none() && pm["skinWeight"].is_null(),
                    "{tag}/{name}: skinWeight presence mismatch (missing-attrs no-op)"
                );
            }
        }

        // ---- consistency: chain bone_count (subtree bones) ----
        for ch in chains {
            let ru = ch["root_uuid"].as_str().expect("chain root");
            let want_bc = ch["bone_count"].as_u64().expect("bone_count") as usize;
            // root node(s) with this uuid that are roots; sum is per-chain (roots are
            // distinct objects; for unique-uuid graphs exactly one node matches).
            let root_nodes: Vec<&Node> = nodes
                .iter()
                .filter(|n| {
                    n.uuid == ru
                        && n.is_bone
                        && match node_type(&nodes, &n.parent_uuid) {
                            Some(t) => t != "Bone",
                            None => true,
                        }
                })
                .collect();
            let mut total = 0usize;
            for rn in root_nodes {
                total += subtree_bone_uuids(&nodes, rn.order).len();
            }
            assert_eq!(
                total, want_bc,
                "{tag}: chain root {ru} bone_count {total} != receipt {want_bc}"
            );
        }

        // ---- consistency: membership + dispose of removed meshes ----
        let pre_names: HashSet<&str> = pre_meshes
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        let post_names: HashSet<&str> = post_meshes
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert!(
            post_names.is_subset(&pre_names),
            "{tag}: post mesh not in pre (membership)"
        );
        let removed_meshes: HashSet<&str> = pre_names.difference(&post_names).copied().collect();
        let disp_geo: HashSet<&str> = case["dispose"]
            .as_array()
            .expect("dispose")
            .iter()
            .filter(|d| d["kind"].as_str() == Some("geometry"))
            .filter_map(|d| d["uuid"].as_str())
            .collect();
        let disp_mat: HashSet<&str> = case["dispose"]
            .as_array()
            .expect("dispose")
            .iter()
            .filter(|d| d["kind"].as_str() == Some("material"))
            .filter_map(|d| d["uuid"].as_str())
            .collect();
        for rm in &removed_meshes {
            let pre = find_pre(rm).expect("removed mesh in pre");
            let g = pre["geometry_uuid"].as_str().expect("geometry_uuid");
            assert!(
                disp_geo.contains(g),
                "{tag}: removed mesh {rm} geometry {g} not disposed"
            );
            let mats: Vec<Value> = match &pre["material_uuid"] {
                Value::Array(a) => a.clone(),
                Value::Null => vec![],
                single => vec![single.clone()],
            };
            for m in mats {
                if let Some(mu) = m.as_str() {
                    assert!(
                        disp_mat.contains(mu),
                        "{tag}: removed mesh {rm} material {mu} not disposed"
                    );
                }
            }
        }
    }

    assert!(
        meshes_checked >= 10,
        "too few meshes checked: {meshes_checked}"
    );
    assert!(
        scenes_with_remaps >= 8,
        "too few remapped meshes: {scenes_with_remaps}"
    );
    println!(
        "multiroot rebind-plan parity: 10 scenes / {meshes_checked} kept meshes, strict bit-exact \
         (Float32-rounded weights, NaN-tolerant); removed-set + bone_count + dispose + membership \
         consistency receipts verified; oracle independently recomputed (314 checks) before freezing"
    );
}

/// HAL hardening (2026-12-28 06:55): JS `old_bone_uuids[raw]` yields `undefined`
/// for negative / fractional / non-finite / out-of-range observations. The kernel
/// must zero those slots and NEVER truncate a fractional index onto a valid one.
#[test]
fn index_semantics_negative_fractional_nonfinite_oob_are_undefined() {
    let old: Vec<String> = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let removed: HashSet<String> = HashSet::new(); // nothing removed -> all kept
                                                   // zero weights isolate the index behaviour (total 0 -> renorm skips)
    let sw = SkinWeight {
        count: 1,
        rows: vec![[0.0; 4]],
    };

    // one vertex: valid(2.0 -> "c"), negative, fractional, NaN
    let si = SkinIndex {
        count: 1,
        items: vec![2.0, -1.0, 1.5, f64::NAN],
    };
    let plan = plan_mesh_rebind(MeshRebindInput {
        old_bone_uuids: &old,
        removed_bone_uuids: &removed,
        skin_index: Some(&si),
        skin_weight: Some(&sw),
    })
    .expect("well-formed");
    // comp0: 2.0 -> old[2]="c" -> kept position 2; comp1..3 undefined -> 0
    assert_eq!(plan.skin_index.unwrap().items, vec![2.0, 0.0, 0.0, 0.0]);

    // out-of-range integer is undefined too (a separate vertex)
    let si2 = SkinIndex {
        count: 1,
        items: vec![99.0, 0.0, 1.0, 2.0],
    };
    let plan2 = plan_mesh_rebind(MeshRebindInput {
        old_bone_uuids: &old,
        removed_bone_uuids: &removed,
        skin_index: Some(&si2),
        skin_weight: Some(&sw),
    })
    .expect("well-formed");
    // 99.0 OOB -> 0; 0.0->"a"->0; 1.0->"b"->1; 2.0->"c"->2
    assert_eq!(plan2.skin_index.unwrap().items, vec![0.0, 0.0, 1.0, 2.0]);
}

/// HAL hardening: a malformed attribute buffer (inconsistent dimension) is a
/// typed refusal, never a panic and never a silent shape coercion.
#[test]
fn malformed_buffers_are_typed_refusals_not_panics() {
    let old: Vec<String> = vec!["a".to_string()];
    let removed: HashSet<String> = HashSet::new();
    let sw_ok = SkinWeight {
        count: 1,
        rows: vec![[1.0, 0.0, 0.0, 0.0]],
    };

    // skinIndex dimension mismatch: count=2 needs 8 items, got 4
    let si_bad = SkinIndex {
        count: 2,
        items: vec![0.0; 4],
    };
    let err = plan_mesh_rebind(MeshRebindInput {
        old_bone_uuids: &old,
        removed_bone_uuids: &removed,
        skin_index: Some(&si_bad),
        skin_weight: Some(&sw_ok),
    })
    .unwrap_err();
    assert_eq!(
        err,
        MultiRootError::SkinIndexDimension {
            expected: 8,
            actual: 4
        }
    );

    // skinWeight dimension mismatch: count=2 needs 2 rows, got 1
    let si_ok = SkinIndex {
        count: 1,
        items: vec![0.0, 0.0, 0.0, 0.0],
    };
    let sw_bad = SkinWeight {
        count: 2,
        rows: vec![[1.0, 0.0, 0.0, 0.0]],
    };
    let err2 = plan_mesh_rebind(MeshRebindInput {
        old_bone_uuids: &old,
        removed_bone_uuids: &removed,
        skin_index: Some(&si_ok),
        skin_weight: Some(&sw_bad),
    })
    .unwrap_err();
    assert_eq!(
        err2,
        MultiRootError::SkinWeightDimension {
            expected: 2,
            actual: 1
        }
    );
}
