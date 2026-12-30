//! Parity gate: `retarget_math` kernels vs the frozen TypeScript oracle
//! (`fixtures/retarget_vec3_oracle_frozen.json`, 33 methods / 1948 cases).
//!
//! Each oracle case is decoded from LOGICAL IEEE-754 16-hex bit patterns, the mapped
//! pure kernel function is called, and the result is compared bit-for-bit. NaN matches
//! NaN regardless of payload (platform-dependent); every other value must be exact.
//! Mismatches report ulp distance so cross-language `sin/cos/atan2` libm differences
//! (axis_angle, angle) are visible and bounded rather than silently guessed.

use m2m_retarget_map::retarget_math as rm;
use serde_json::Value;
use std::collections::BTreeMap;

const ORACLE: &str = include_str!("fixtures/retarget_vec3_oracle_frozen.json");

fn f64_from_hex(h: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(h, 16).expect("16-hex bit pattern"))
}
fn hex_of(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}
fn val_f64(v: &Value) -> f64 {
    f64_from_hex(v.as_str().expect("hex string"))
}
fn val_vec3(v: &Value) -> [f64; 3] {
    let a = v.as_array().expect("[3] hex array");
    [val_f64(&a[0]), val_f64(&a[1]), val_f64(&a[2])]
}
fn val_quat(v: &Value) -> [f64; 4] {
    let a = v.as_array().expect("[4] hex array");
    [
        val_f64(&a[0]),
        val_f64(&a[1]),
        val_f64(&a[2]),
        val_f64(&a[3]),
    ]
}
/// Order-preserving bit map so ulp distance is meaningful across signs.
fn ordered(x: f64) -> u64 {
    let b = x.to_bits();
    if b >> 63 == 1 {
        !b
    } else {
        b | (1u64 << 63)
    }
}
fn ulp_dist(a: f64, b: f64) -> u64 {
    ordered(a).abs_diff(ordered(b))
}
/// NaN-aware exact comparison: expected-NaN matches any NaN; else bits must be equal.
fn bit_match(exp_hex: &str, got: f64) -> bool {
    let e = f64_from_hex(exp_hex);
    if e.is_nan() {
        got.is_nan()
    } else {
        got.to_bits() == e.to_bits()
    }
}

#[test]
fn retarget_vec3_matches_frozen_oracle() {
    let oracle: Value = serde_json::from_str(ORACLE).expect("parse frozen oracle");
    // Provenance: the fixture pins the exact captured source.
    let src = oracle["source_sha256"].as_object().expect("source_sha256");
    assert!(
        src.contains_key("Vec3.ts") && src.contains_key("Quat.ts"),
        "source provenance"
    );

    let cases = oracle["cases"].as_object().expect("cases object");
    let mut mismatches: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut per_method: BTreeMap<&str, usize> = BTreeMap::new();
    let mut max_ulp_transcendental: u64 = 0;

    macro_rules! check_vec {
        ($got:expr, $out:expr, $ctx:expr) => {{
            let exp = $out.as_array().expect("out [3]");
            let g: [f64; 3] = $got;
            for i in 0..3 {
                let eh = exp[i].as_str().expect("hex");
                if !bit_match(eh, g[i]) {
                    let u = ulp_dist(f64_from_hex(eh), g[i]);
                    mismatches.push(format!(
                        "{} comp[{}]: exp {} got {} ulp={}",
                        $ctx,
                        i,
                        eh,
                        hex_of(g[i]),
                        u
                    ));
                }
            }
        }};
    }
    macro_rules! check_scalar {
        ($got:expr, $out:expr, $ctx:expr, $max_ulp:expr) => {{
            let eh = $out.as_str().expect("out hex");
            let e = f64_from_hex(eh);
            let g: f64 = $got;
            let max_u: u64 = $max_ulp;
            // exact (NaN-aware) OR, for transcendentals only, within the documented ulp bound
            let tol = !e.is_nan() && !g.is_nan() && ulp_dist(e, g) <= max_u;
            if !bit_match(eh, g) && !tol {
                let u = ulp_dist(e, g);
                if max_u > 0 && u > max_ulp_transcendental {
                    max_ulp_transcendental = u;
                }
                let note = if max_u > 0 {
                    format!(" (tol<={}ulp)", max_u)
                } else {
                    String::new()
                };
                mismatches.push(format!(
                    "{}: exp {} got {} ulp={}{}",
                    $ctx,
                    eh,
                    hex_of(g),
                    u,
                    note
                ));
            }
        }};
    }

    for (method, case_list) in cases {
        let arr = case_list.as_array().expect("cases array");
        per_method.insert(method.as_str(), arr.len());
        for (idx, case) in arr.iter().enumerate() {
            total += 1;
            let input = &case["in"];
            let output = &case["out"];
            let ctx = format!("{}#{}", method, idx);
            match method.as_str() {
                "fromAdd" | "add" => check_vec!(
                    rm::add(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx
                ),
                "fromSub" | "sub" => check_vec!(
                    rm::sub(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx
                ),
                "mul" => check_vec!(
                    rm::mul(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx
                ),
                "cross" | "fromCross" | "static.cross" => check_vec!(
                    rm::cross(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx
                ),
                "scale" | "fromScale" => check_vec!(
                    rm::scale(val_vec3(&input["v"]), val_f64(&input["s"])),
                    output,
                    &ctx
                ),
                "invScale" => check_vec!(
                    rm::inv_scale(val_vec3(&input["v"]), val_f64(&input["s"])),
                    output,
                    &ctx
                ),
                "scaleThenAdd" => check_vec!(
                    rm::scale_then_add(
                        val_vec3(&input["v"]),
                        val_f64(&input["s"]),
                        val_vec3(&input["add"])
                    ),
                    output,
                    &ctx
                ),
                "fromScaleThenAdd" => check_vec!(
                    rm::from_scale_then_add(
                        val_f64(&input["s"]),
                        val_vec3(&input["a"]),
                        val_vec3(&input["b"])
                    ),
                    output,
                    &ctx
                ),
                "fromLerp" => check_vec!(
                    rm::from_lerp(
                        val_vec3(&input["a"]),
                        val_vec3(&input["b"]),
                        val_f64(&input["t"])
                    ),
                    output,
                    &ctx
                ),
                // fromNorm was captured with a fresh `new Vec3()` receiver = [0,0,0]; its
                // zero-guard preserves the RECEIVER (not the input), so pass that receiver.
                "fromNorm" => {
                    check_vec!(rm::from_norm([0.0; 3], val_vec3(&input["v"])), output, &ctx)
                }
                "norm" => check_vec!(rm::norm(val_vec3(&input["v"])), output, &ctx),
                "negate" => check_vec!(rm::negate(val_vec3(&input["v"])), output, &ctx),
                "len" | "static.len" => {
                    let v = if input.get("v").is_some() {
                        val_vec3(&input["v"])
                    } else {
                        val_vec3(&input["a"])
                    };
                    check_scalar!(rm::len(v), output, &ctx, 0);
                }
                "lenSqr" | "static.lenSqr" => {
                    let v = if input.get("v").is_some() {
                        val_vec3(&input["v"])
                    } else {
                        val_vec3(&input["a"])
                    };
                    check_scalar!(rm::len_sqr(v), output, &ctx, 0);
                }
                "x" => check_scalar!(rm::x(val_vec3(&input["v"])), output, &ctx, 0),
                "y" => check_scalar!(rm::y(val_vec3(&input["v"])), output, &ctx, 0),
                "z" => check_scalar!(rm::z(val_vec3(&input["v"])), output, &ctx, 0),
                "static.dist" => check_scalar!(
                    rm::dist(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "static.distSqr" => check_scalar!(
                    rm::dist_sqr(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "static.dot" => check_scalar!(
                    rm::dot(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "fromQuat" => {
                    let q = val_quat(&input["q"]);
                    let v = if input["vec"].is_string() {
                        [0.0, 0.0, 1.0]
                    } else {
                        val_vec3(&input["vec"])
                    };
                    check_vec!(rm::from_quat(q, v), output, &ctx);
                }
                "transformQuat" => check_vec!(
                    rm::transform_quat(val_vec3(&input["v"]), val_quat(&input["q"])),
                    output,
                    &ctx
                ),
                "axisAngle" => check_vec!(
                    rm::axis_angle(
                        val_vec3(&input["v"]),
                        val_vec3(&input["axis"]),
                        val_f64(&input["rad"])
                    ),
                    output,
                    &ctx
                ),
                "angle" => check_scalar!(
                    rm::angle(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx,
                    2
                ),
                "look" => {
                    let fwd = val_vec3(&input["fwd"]);
                    let up = if input["up"].is_string() {
                        [0.0, 1.0, 0.0]
                    } else {
                        val_vec3(&input["up"])
                    };
                    let [x, y, z] = rm::look(fwd, up);
                    check_vec!(x, &output["x"], &format!("{}.x", ctx));
                    check_vec!(y, &output["y"], &format!("{}.y", ctx));
                    check_vec!(z, &output["z"], &format!("{}.z", ctx));
                }
                "fromPlaneSnap" => {
                    let n = val_vec3(&input["n"]);
                    let (this, pnt, pos) = if input["pnt"].is_string() {
                        (val_vec3(&input["v_this"]), None, [0.0; 3])
                    } else {
                        let p = val_vec3(&input["pnt"]);
                        let pos = match input.get("pos") {
                            None => [0.0; 3],
                            Some(v) if v.is_string() => [0.0; 3],
                            Some(v) => val_vec3(v),
                        };
                        ([0.0; 3], Some(p), pos)
                    };
                    check_vec!(rm::from_plane_snap(this, pnt, n, pos), output, &ctx);
                }
                other => panic!("unmapped oracle method: {}", other),
            }
        }
    }

    println!(
        "retarget_vec3 parity: {} cases across {} methods",
        total,
        per_method.len()
    );
    println!(
        "per-method: {}",
        per_method
            .iter()
            .map(|(m, c)| format!("{}={}", m, c))
            .collect::<Vec<_>>()
            .join(" ")
    );
    if !mismatches.is_empty() {
        println!(
            "MISMATCHES ({}), max transcendental ulp = {}:",
            mismatches.len(),
            max_ulp_transcendental
        );
        for m in mismatches.iter().take(50) {
            println!("  {}", m);
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} parity mismatches (see stdout)",
        mismatches.len()
    );
}
