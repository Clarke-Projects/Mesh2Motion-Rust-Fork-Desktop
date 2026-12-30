//! PARITY GATE — ChainTwistAdditive.ts pure math core vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_chaintwist_oracle_frozen.json` (144 cases captured from
//! the REAL Quat/Vec3/Transform methods in `apply`'s exact source order) and verifies the
//! Rust kernel bit-for-bit. Fail-closed: any unmapped method name panics. NaN-aware: a
//! component where BOTH sides are NaN matches regardless of sign/payload (platform-defined);
//! a NaN vs a finite value still fails.
//!
//! `chain_twist_q` reuses verified `sub`/`norm` + `quat_from_axis_angle`/`quat_mul`/
//! `quat_pmul_invert`, so the bound is 0 (strict-exact) everywhere. Both the produced
//! quaternion `q` and the intermediate `axis` are checked.

use m2m_retarget_map::motion::{Quat, Vec3};
use m2m_retarget_map::retarget_chaintwist::chain_twist_q;
use m2m_retarget_map::retarget_math::{norm, sub};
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
fn val_vec3(v: &Value) -> Vec3 {
    let arr = v.as_array().unwrap();
    [
        f64_from_hex(arr[0].as_str().unwrap()),
        f64_from_hex(arr[1].as_str().unwrap()),
        f64_from_hex(arr[2].as_str().unwrap()),
    ]
}
fn val_quat(v: &Value) -> Quat {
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
fn retarget_chaintwist_parity() {
    let raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_chaintwist_oracle_frozen.json"
    ))
    .expect("frozen ChainTwistAdditive oracle fixture");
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
                "chainTwist" => {
                    // ctran is stored as rot[0..4] ++ pos[4..7] (scl unused by the math core)
                    let ctran = input["ctran"].as_array().unwrap();
                    let ctran_rot: Quat = val_quat(&Value::Array(ctran[0..4].to_vec()));
                    let ctran_pos: Vec3 = val_vec3(&Value::Array(ctran[4..7].to_vec()));
                    let ptran_rot = val_quat(&input["ptranRot"]);
                    let etran_pos = val_vec3(&input["etranPos"]);
                    let angle = f64_from_hex(input["angle"].as_str().unwrap());

                    let q = chain_twist_q(ctran_pos, ctran_rot, ptran_rot, etran_pos, angle);
                    let axis = norm(sub(etran_pos, ctran_pos));
                    cmp_slice(&q, &out["q"], 0, &case);
                    cmp_slice(&axis, &out["axis"], 0, &case);
                }
                other => panic!("unmapped oracle method: {other}"),
            }
            mapped.insert(method.as_str());
            total += 1;
        }
    }

    assert!(
        mapped.contains("chainTwist"),
        "oracle method never exercised: chainTwist"
    );

    let nan_skips = NAN_SIGN_SKIPS.load(Ordering::Relaxed);
    println!(
        "retarget_chaintwist parity: {total} cases — bit-exact except \
         {nan_skips} NaN components whose sign/payload bits are platform-defined (semantic matches)"
    );
    assert!(total > 0);
}
