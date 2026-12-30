//! PARITY GATE — RigItem.ts kernels vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_rigitem_oracle_frozen.json` (43 cases: 42 `fromJoint` +
//! 1 `defaults`, captured from the REAL `RigItem.ts` under vitest) and verifies the Rust
//! kernel bit-for-bit. Fail-closed: any unmapped method name panics. NaN-aware: a component
//! where BOTH sides are NaN matches regardless of sign/payload (the sign of an
//! invalid-operation NaN is platform-defined); a NaN vs a finite value still fails.
//!
//! `from_joint` reuses the verified `quat_invert`/`from_quat`, so the bound is 0
//! (strict-exact) everywhere.

use m2m_retarget_map::retarget_rigitem::{self, RigItem};
use serde_json::Value;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

/// Components where BOTH sides are NaN but sign/payload bits differ (platform-defined);
/// counted for transparency rather than silently ignored.
static NAN_SIGN_SKIPS: AtomicU64 = AtomicU64::new(0);

fn f64_from_hex(hex: &str) -> f64 {
    let bytes: Vec<u8> = (0..8)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    f64::from_bits(u64::from_be_bytes(bytes.try_into().unwrap()))
}
fn hex_of(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}
fn ulp_dist(a: &str, b: &str) -> u64 {
    let ai = f64_from_hex(a).to_bits();
    let bi = f64_from_hex(b).to_bits();
    let (x, y) = if ai < bi { (ai, bi) } else { (bi, ai) };
    x.wrapping_sub(y)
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

/// Compare an f64 slice against a recorded hex array, bit-exact within `max_ulp`, NaN-aware.
fn cmp_slice(got: &[f64], exp: &Value, max_ulp: u64, case: &str) {
    let exp = exp.as_array().unwrap();
    assert_eq!(got.len(), exp.len(), "{case}: length mismatch");
    for (i, g) in got.iter().enumerate() {
        let e_hex = exp[i].as_str().unwrap();
        let e = f64_from_hex(e_hex);
        let gh = hex_of(*g);
        if g.is_nan() && e.is_nan() {
            if gh != e_hex {
                NAN_SIGN_SKIPS.fetch_add(1, Ordering::Relaxed);
            }
            continue;
        }
        let gd = ulp_dist(&gh, e_hex);
        assert!(
            gd <= max_ulp,
            "{case} comp {i}: got {gh} exp {e_hex} ulp {gd} > {max_ulp}"
        );
    }
}

#[test]
fn retarget_rigitem_parity() {
    let raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_rigitem_oracle_frozen.json"
    ))
    .expect("frozen RigItem oracle fixture");
    let data: Value = serde_json::from_str(&raw).expect("parse frozen oracle");
    let cases = data["cases"].as_object().expect("cases object").clone();

    let mut total = 0usize;
    let mut mapped = std::collections::HashSet::new();

    for (method, case_list) in cases.iter() {
        for (idx, c) in case_list.as_array().unwrap().iter().enumerate() {
            let input = &c["in"];
            let out = &c["out"];
            let case = format!("{method}#{idx}");
            match method.as_str() {
                "defaults" => {
                    let r = RigItem::new();
                    assert_eq!(r.idx, out["idx"].as_i64().unwrap() as i32, "{case} idx");
                    assert_eq!(r.pidx, out["pidx"].as_i64().unwrap() as i32, "{case} pidx");
                    cmp_slice(&r.swing, &out["swing"], 0, &case);
                    cmp_slice(&r.twist, &out["twist"], 0, &case);
                }
                "fromJoint" => {
                    let base = RigItem::new();
                    let j_idx = input["idx_in"].as_i64().unwrap() as i32;
                    let j_pidx = input["pidx_in"].as_i64().unwrap() as i32;
                    let world = val_quat(&input["world"]);
                    let swing = input["swing_in"]
                        .as_array()
                        .map(|_| val_vec3(&input["swing_in"]));
                    let twist = input["twist_in"]
                        .as_array()
                        .map(|_| val_vec3(&input["twist_in"]));
                    let r = retarget_rigitem::from_joint(base, j_idx, j_pidx, world, swing, twist);
                    assert_eq!(r.idx, out["idx"].as_i64().unwrap() as i32, "{case} idx");
                    assert_eq!(r.pidx, out["pidx"].as_i64().unwrap() as i32, "{case} pidx");
                    cmp_slice(&r.swing, &out["swing"], 0, &case);
                    cmp_slice(&r.twist, &out["twist"], 0, &case);
                }
                other => panic!("unmapped oracle method: {other}"),
            }
            mapped.insert(method.as_str());
            total += 1;
        }
    }

    for k in ["defaults", "fromJoint"] {
        assert!(mapped.contains(k), "oracle method never exercised: {k}");
    }

    let nan_skips = NAN_SIGN_SKIPS.load(Ordering::Relaxed);
    println!(
        "retarget_rigitem parity: {total} cases — bit-exact except \
         {nan_skips} NaN components whose sign/payload bits are platform-defined (semantic matches)"
    );
    assert!(total > 0);
}
