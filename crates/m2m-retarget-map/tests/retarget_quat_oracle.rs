//! Parity gate: `retarget_quat` kernels vs the frozen TypeScript oracle
//! (`fixtures/retarget_quat_oracle_frozen.json`, 24 methods / 1032 cases).
//!
//! Each oracle case is decoded from LOGICAL IEEE-754 16-hex bit patterns, the mapped
//! pure kernel function is called, and the result is compared bit-for-bit. NaN matches
//! NaN regardless of payload; arithmetic-only methods must be exact. The sin/cos-dependent
//! methods (axis-angle, rot*, polar, swing 180° branch) allow a documented <=2 ulp bound
//! for cross-language libm differences; a near-miss diagnostic reports whether they were
//! in fact exact or needed the bound. Unmapped methods fail closed (panic).

use m2m_retarget_map::retarget_quat as rq;
use serde_json::Value;
use std::collections::BTreeMap;

const ORACLE: &str = include_str!("fixtures/retarget_quat_oracle_frozen.json");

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
fn val_mat3(v: &Value) -> [f64; 9] {
    let a = v.as_array().expect("[9] hex array");
    let mut m = [0.0f64; 9];
    for i in 0..9 {
        m[i] = val_f64(&a[i]);
    }
    m
}
/// `up` argument: the literal marker `DEFAULT(0,1,0)` (string) or an explicit [3] array.
fn val_up(v: &Value) -> [f64; 3] {
    if v.is_string() {
        [0.0, 1.0, 0.0]
    } else {
        val_vec3(v)
    }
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
fn retarget_quat_matches_frozen_oracle() {
    let oracle: Value = serde_json::from_str(ORACLE).expect("parse frozen oracle");
    let src = oracle["source_sha256"].as_object().expect("source_sha256");
    assert!(
        src.contains_key("Quat.ts") && src.contains_key("Vec3.ts"),
        "source provenance"
    );

    let cases = oracle["cases"].as_object().expect("cases object");
    let mut mismatches: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut per_method: BTreeMap<&str, usize> = BTreeMap::new();
    let mut near_miss = 0u64; // components within the tol bound but NOT strict-exact
    let mut max_near_ulp = 0u64;

    macro_rules! check_quat {
        ($got:expr, $out:expr, $ctx:expr, $max_ulp:expr) => {{
            let exp = $out.as_array().expect("out [4]");
            let g: [f64; 4] = $got;
            let max_u: u64 = $max_ulp;
            for i in 0..4 {
                let eh = exp[i].as_str().expect("hex");
                let e = f64_from_hex(eh);
                if bit_match(eh, g[i]) {
                    continue; // exact (or NaN-aware) match
                }
                let u = ulp_dist(e, g[i]);
                if max_u > 0 && !e.is_nan() && !g[i].is_nan() && u <= max_u {
                    near_miss += 1;
                    if u > max_near_ulp {
                        max_near_ulp = u;
                    }
                } else {
                    let note = if max_u > 0 {
                        format!(" (tol<={}ulp)", max_u)
                    } else {
                        String::new()
                    };
                    mismatches.push(format!(
                        "{} comp[{}]: exp {} got {} ulp={}{}",
                        $ctx,
                        i,
                        eh,
                        hex_of(g[i]),
                        u,
                        note
                    ));
                }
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
                // --- trivial setters / getters (exact) ---
                "identity" => check_quat!(rq::identity(), output, &ctx, 0),
                "copy" => check_quat!(rq::copy(val_quat(&input["src"])), output, &ctx, 0),
                "clone" => check_quat!(rq::clone(val_quat(&input["q"])), output, &ctx, 0),
                "xyzw" => check_quat!(
                    rq::xyzw(
                        val_f64(&input["x"]),
                        val_f64(&input["y"]),
                        val_f64(&input["z"]),
                        val_f64(&input["w"])
                    ),
                    output,
                    &ctx,
                    0
                ),
                "getters" => {
                    // output is an {x,y,z,w} OBJECT (component reads), not a 4-array
                    let q = val_quat(&input["q"]);
                    for (i, key) in ["x", "y", "z", "w"].iter().enumerate() {
                        let eh = output[key].as_str().expect("hex");
                        if !bit_match(eh, q[i]) {
                            mismatches.push(format!(
                                "{}.{}: exp {} got {}",
                                ctx,
                                key,
                                eh,
                                hex_of(q[i])
                            ));
                        }
                    }
                }
                // --- product family (arithmetic, exact) ---
                "mul" => check_quat!(
                    rq::quat_mul(val_quat(&input["a"]), val_quat(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "pmul" => check_quat!(
                    rq::quat_pmul(val_quat(&input["a"]), val_quat(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "fromMul" => check_quat!(
                    rq::quat_mul(val_quat(&input["a"]), val_quat(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "pmulInvert" => check_quat!(
                    rq::quat_pmul_invert(val_quat(&input["a"]), val_quat(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "dotNegate" => check_quat!(
                    rq::quat_dot_negate(val_quat(&input["a"]), val_quat(&input["b"])),
                    output,
                    &ctx,
                    0
                ),
                "invert" => check_quat!(rq::quat_invert(val_quat(&input["q"])), output, &ctx, 0),
                "fromInvert" => {
                    check_quat!(rq::quat_invert(val_quat(&input["q"])), output, &ctx, 0)
                }
                "norm" => check_quat!(rq::quat_norm(val_quat(&input["q"])), output, &ctx, 0),
                // --- axis-angle (sin/cos, <=2 ulp) ---
                "fromAxisAngle" => check_quat!(
                    rq::quat_from_axis_angle(val_vec3(&input["axis"]), val_f64(&input["rad"])),
                    output,
                    &ctx,
                    2
                ),
                "pmulAxisAngle" => check_quat!(
                    rq::quat_pmul_axis_angle(
                        val_quat(&input["q"]),
                        val_vec3(&input["axis"]),
                        val_f64(&input["rad"])
                    ),
                    output,
                    &ctx,
                    2
                ),
                // --- swing (180-deg branch uses axis-angle PI => sin/cos; <=2 ulp) ---
                "fromSwing" => check_quat!(
                    rq::quat_from_swing(val_vec3(&input["a"]), val_vec3(&input["b"])),
                    output,
                    &ctx,
                    2
                ),
                "pmulSwing" => check_quat!(
                    rq::quat_pmul_swing(
                        val_quat(&input["q"]),
                        val_vec3(&input["a"]),
                        val_vec3(&input["b"])
                    ),
                    output,
                    &ctx,
                    2
                ),
                // --- Shoemake conversions (sqrt only, exact) ---
                "fromLook" => check_quat!(
                    rq::from_look(val_vec3(&input["fwd"]), val_up(&input["up"])),
                    output,
                    &ctx,
                    0
                ),
                "fromAxes" => check_quat!(
                    rq::from_axes(
                        val_vec3(&input["x"]),
                        val_vec3(&input["y"]),
                        val_vec3(&input["z"])
                    ),
                    output,
                    &ctx,
                    0
                ),
                "fromMat3" => check_quat!(rq::from_mat3(val_mat3(&input["m"])), output, &ctx, 0),
                // --- polar (sin/cos via from_look; <=2 ulp) ---
                "fromPolar" => {
                    let up = if input["up"].is_string() {
                        None
                    } else {
                        Some(val_vec3(&input["up"]))
                    };
                    check_quat!(
                        rq::from_polar(val_f64(&input["lon"]), val_f64(&input["lat"]), up),
                        output,
                        &ctx,
                        2
                    );
                }
                // --- in-place axis rotations (sin/cos, <=2 ulp) ---
                "rotX" => check_quat!(
                    rq::quat_rot_x(val_quat(&input["q"]), val_f64(&input["rad"])),
                    output,
                    &ctx,
                    2
                ),
                "rotY" => check_quat!(
                    rq::quat_rot_y(val_quat(&input["q"]), val_f64(&input["rad"])),
                    output,
                    &ctx,
                    2
                ),
                "rotZ" => check_quat!(
                    rq::quat_rot_z(val_quat(&input["q"]), val_f64(&input["rad"])),
                    output,
                    &ctx,
                    2
                ),
                other => panic!("unmapped oracle method: {}", other),
            }
        }
    }

    println!(
        "retarget_quat parity: {} cases across {} methods",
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
    if near_miss > 0 {
        println!(
            "near-miss (within tol, not strict-exact): {} components, max ulp = {}",
            near_miss, max_near_ulp
        );
    } else {
        println!("all components strict-exact (sin/cos libm bound NOT needed)");
    }
    if !mismatches.is_empty() {
        println!("MISMATCHES ({}):", mismatches.len());
        for m in mismatches.iter().take(60) {
            println!("  {}", m);
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} parity mismatches (see stdout)",
        mismatches.len()
    );
}
