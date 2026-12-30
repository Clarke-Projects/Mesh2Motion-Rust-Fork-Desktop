//! PARITY GATE — Transform.ts TRS kernels vs the frozen oracle.
//!
//! Loads `tests/fixtures/retarget_transform_oracle_frozen.json` (11 methods / 598 cases
//! captured from the REAL `Transform.ts` under vitest) and verifies every Rust kernel
//! bit-for-bit against the recorded IEEE-754 bit patterns. `toLocalPos` additionally
//! verifies the throw-vs-output behavior AND that the `TransformError` variant matches the
//! recorded RangeError message. Fail-closed: any unmapped method name panics.
//!
//! All methods reuse the verified `from_quat`/`quat_invert`/`quat_mul`, so the bound is 0
//! (strict-exact) everywhere; a mismatch would indicate a composition bug.

use m2m_retarget_map::retarget_transform::{self, Transform, TransformError};
use serde_json::Value;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

/// Components where BOTH sides are NaN but the sign/payload bits differ. A NaN produced by
/// an invalid operation (e.g. `0 * Inf` in `fromInvert` of a zero-scale transform) has an
/// implementation-defined sign (V8 vs Rust libm); both-NaN is a semantic match, counted here
/// for transparency rather than silently ignored.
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
fn val_transform(v: &Value) -> Transform {
    let arr = v.as_array().unwrap();
    let f = |i: usize| f64_from_hex(arr[i].as_str().unwrap());
    Transform {
        rot: [f(0), f(1), f(2), f(3)],
        pos: [f(4), f(5), f(6)],
        scl: [f(7), f(8), f(9)],
    }
}

/// Compare an f64 slice against a recorded hex array, bit-exact within `max_ulp`.
/// NaN-aware: a component where BOTH sides are NaN matches regardless of sign/payload (the
/// sign of an invalid-operation NaN is platform-defined); a NaN vs a finite value is still a
/// real mismatch and fails the ulp check below.
fn cmp_slice(got: &[f64], exp: &Value, max_ulp: u64, case: &str) {
    let exp = exp.as_array().unwrap();
    assert_eq!(got.len(), exp.len(), "{case}: length mismatch");
    for (i, g) in got.iter().enumerate() {
        let e_hex = exp[i].as_str().unwrap();
        let e = f64_from_hex(e_hex);
        let gh = hex_of(*g);
        if g.is_nan() && e.is_nan() {
            // both-NaN: semantic match. Count only when the bits actually differ across
            // platforms (identical NaNs would pass ulp=0 anyway).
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
fn cmp_transform(t: &Transform, exp: &Value, max_ulp: u64, case: &str) {
    let got = [
        t.rot[0], t.rot[1], t.rot[2], t.rot[3], t.pos[0], t.pos[1], t.pos[2], t.scl[0], t.scl[1],
        t.scl[2],
    ];
    cmp_slice(&got, exp, max_ulp, case);
}

#[test]
fn retarget_transform_parity() {
    let raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retarget_transform_oracle_frozen.json"
    ))
    .expect("frozen Transform oracle fixture");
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
                "copy" => {
                    let src = val_transform(&input["src"]);
                    cmp_transform(&retarget_transform::copy(&src), out, 0, &case);
                }
                "clone" => {
                    let t = val_transform(&input["t"]);
                    cmp_transform(&retarget_transform::clone(&t), out, 0, &case);
                }
                "set" => {
                    let base = Transform::new();
                    let r = input.get("r").map(val_quat);
                    let p = input.get("p").map(val_vec3);
                    let s = input.get("s").map(val_vec3);
                    cmp_transform(&retarget_transform::set(&base, r, p, s), out, 0, &case);
                }
                "mul" => {
                    let a = val_transform(&input["a"]);
                    let b = val_transform(&input["b"]);
                    cmp_transform(&retarget_transform::mul(&a, &b), out, 0, &case);
                }
                "pmul" => {
                    let a = val_transform(&input["a"]);
                    let b = val_transform(&input["b"]);
                    cmp_transform(&retarget_transform::pmul(&a, &b), out, 0, &case);
                }
                "fromMul" => {
                    let parent = val_transform(&input["parent"]);
                    let child = val_transform(&input["child"]);
                    cmp_transform(
                        &retarget_transform::from_mul(&parent, &child),
                        out,
                        0,
                        &case,
                    );
                }
                "fromInvert" => {
                    let t = val_transform(&input["t"]);
                    cmp_transform(&retarget_transform::from_invert(&t), out, 0, &case);
                }
                "transformVec3" => {
                    let t = val_transform(&input["t"]);
                    let v = val_vec3(&input["v"]);
                    cmp_slice(&retarget_transform::transform_vec3(&t, v), out, 0, &case);
                }
                "transformVec3Rev" => {
                    let t = val_transform(&input["t"]);
                    let v = val_vec3(&input["v"]);
                    cmp_slice(
                        &retarget_transform::transform_vec3_rev(&t, v),
                        out,
                        0,
                        &case,
                    );
                }
                "toLocalPos" => {
                    let t = val_transform(&input["t"]);
                    let wp = val_vec3(&input["wp"]);
                    let res = retarget_transform::to_local_pos(&t, wp);
                    let threw = out["threw"].as_bool().unwrap();
                    match (threw, res) {
                        (true, Err(e)) => {
                            let msg = out["message"].as_str().unwrap_or("");
                            let exp_var = if msg.contains("overflowed") {
                                TransformError::Overflow
                            } else {
                                TransformError::NonfiniteOrSingular
                            };
                            assert_eq!(e, exp_var, "{case}: error variant mismatch (msg {msg:?})");
                        }
                        (true, Ok(v)) => panic!("{case}: expected throw, got Ok({v:?})"),
                        (false, Err(e)) => panic!("{case}: expected output, got Err({e:?})"),
                        (false, Ok(v)) => cmp_slice(&v, &out["out"], 0, &case),
                    }
                }
                "toLocalRot" => {
                    let t = val_transform(&input["t"]);
                    let wq = val_quat(&input["wq"]);
                    cmp_slice(&retarget_transform::to_local_rot(&t, wq), out, 0, &case);
                }
                other => panic!("unmapped oracle method: {other}"),
            }
            mapped.insert(method.as_str());
            total += 1;
        }
    }

    // Fail-closed: every oracle method must have been mapped.
    let known = [
        "copy",
        "clone",
        "set",
        "mul",
        "pmul",
        "fromMul",
        "fromInvert",
        "transformVec3",
        "transformVec3Rev",
        "toLocalPos",
        "toLocalRot",
    ];
    for k in known {
        assert!(mapped.contains(k), "oracle method never exercised: {k}");
    }

    let nan_skips = NAN_SIGN_SKIPS.load(Ordering::Relaxed);
    println!(
        "retarget_transform parity: {total} cases across {} methods — bit-exact except \
         {nan_skips} NaN components whose sign/payload bits are platform-defined (semantic matches)",
        mapped.len()
    );
    assert!(total > 0);
}
