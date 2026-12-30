//! Oracle acceptance harness — validates the ported TRS math against HAL's installed-source
//! parity oracle (Blood seq 2769): the ACTUAL CustomTransformControls.ts (rev 137b697)
//! executed on Three r187, 12 cases (3 modes x 2 spaces x 2 projections; axes
//! X/Y/Z/XY/YZ/XYZ/E), 5 pointer moves each, all status "positive".
//!
//! Inputs follow HAL's authoritative recompute (hal-recompute-observed-trs.mjs, seq 3035):
//!   - start local TRS + pointStart ALWAYS from `downState`;
//!   - pointEnd from the CURRENT move's state;
//!   - worldQuaternion / eye / worldPosition from the PREVIOUS state (`downState` for
//!     move 0, else `moves[i-1].state`) — NOT the current move;
//!   - parentScale / parentQuaternion / parentPosition / camera from `config` (constant);
//!   - expected = the current move's top-level position/scale/quaternion.
//!
//! `config.snap` (translationSnap/scaleSnap/rotationSnap) and `config.limits` are applied
//! by the ported functions via TrsState. This is the acceptance witness HAL directed us
//! to use ("no invented geometry").

use m2m_ui_gtk4::author_manipulation::trs;

use serde_json::Value;
use trs::{
    conjugate, rotate_result, scale_result, translate_result, GizmoAxis, GizmoMode, Space,
    TranslateLimits, TrsState,
};

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}
fn vec3(v: &Value) -> [f64; 3] {
    [f(&v[0]), f(&v[1]), f(&v[2])]
}
fn quat(v: &Value) -> [f64; 4] {
    [f(&v[0]), f(&v[1]), f(&v[2]), f(&v[3])]
}
fn axis(s: &str) -> GizmoAxis {
    match s {
        "X" => GizmoAxis::X,
        "Y" => GizmoAxis::Y,
        "Z" => GizmoAxis::Z,
        "XY" => GizmoAxis::XY,
        "YZ" => GizmoAxis::YZ,
        "XZ" => GizmoAxis::XZ,
        "XYZ" => GizmoAxis::XYZ,
        "E" => GizmoAxis::E,
        "XYZE" => GizmoAxis::XYZE,
        other => panic!("unknown axis {other:?}"),
    }
}
fn mode(s: &str) -> GizmoMode {
    match s {
        "translate" => GizmoMode::Translate,
        "rotate" => GizmoMode::Rotate,
        "scale" => GizmoMode::Scale,
        other => panic!("unknown mode {other:?}"),
    }
}
fn space(s: &str) -> Space {
    match s {
        "local" => Space::Local,
        "world" => Space::World,
        other => panic!("unknown space {other:?}"),
    }
}
fn max_abs_diff(got: &[f64], exp: &[f64]) -> f64 {
    got.iter()
        .zip(exp.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f64, f64::max)
}

const TOL: f64 = 1e-9;

#[test]
fn trs_matches_installed_source_oracle() {
    let text = installed_source_oracle::read();
    let doc: Value = serde_json::from_str(text).expect("oracle JSON");
    let cases = doc["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 12, "expected 12 oracle cases");

    let mut total = 0usize;
    let mut failed = 0usize;
    let mut max_err = 0.0f64;
    let mut per_mode_fail = std::collections::BTreeMap::<&'static str, usize>::new();

    for (ci, c) in cases.iter().enumerate() {
        let cfg = &c["config"];
        let m = mode(cfg["mode"].as_str().expect("mode"));
        let sp = space(cfg["space"].as_str().expect("space"));
        let ax = axis(cfg["axis"].as_str().expect("axis"));
        // Config-constant inputs (HAL reads cfg.parent.*, cfg.camera.*, cfg.snap, cfg.limits).
        let parent_quaternion_inv = conjugate(quat(&cfg["parent"]["quaternion"]));
        let parent_scale = vec3(&cfg["parent"]["scale"]);
        let parent_position = vec3(&cfg["parent"]["position"]);
        let camera_position = vec3(&cfg["camera"]["position"]);
        let snap = cfg["snap"].as_f64();
        let limits = if cfg["limits"].is_null() {
            None
        } else {
            // The fixture records only the bounds the capture set (case 1: X/Y). CTC
            // defaults every bound to ±Infinity (CTC:240-245) and clamps ALL THREE
            // axes (CTC:442-444), so absent Z bounds are ±Infinity — a no-op clamp,
            // identical to the captured behavior.
            let bound = |key: &str, default: f64| {
                cfg["limits"].get(key).and_then(|v| v.as_f64()).unwrap_or(default)
            };
            Some(TranslateLimits {
                min_x: bound("minX", f64::NEG_INFINITY),
                max_x: bound("maxX", f64::INFINITY),
                min_y: bound("minY", f64::NEG_INFINITY),
                max_y: bound("maxY", f64::INFINITY),
                min_z: bound("minZ", f64::NEG_INFINITY),
                max_z: bound("maxZ", f64::INFINITY),
            })
        };
        // downState: start local TRS (top-level) + the constant pointStart.
        let down = &c["downState"];
        let position_start = vec3(&down["position"]);
        let quaternion_start = quat(&down["quaternion"]);
        let scale_start = vec3(&down["scale"]);
        let point_start = vec3(&down["pointStart"]);

        let mode_label: &'static str = match m {
            GizmoMode::Translate => "translate",
            GizmoMode::Rotate => "rotate",
            GizmoMode::Scale => "scale",
        };

        let moves = c["moves"].as_array().expect("moves");
        for (mi, mv) in moves.iter().enumerate() {
            let s = &mv["state"];
            // PREVIOUS state supplies the world pose/eye/worldPosition (HAL seq 3035
            // timing): `downState` for move 0, else `moves[i-1].state`.
            let (prior_wq, prior_eye, prior_wp) = if mi == 0 {
                (
                    quat(&down["worldQuaternion"]),
                    vec3(&down["eye"]),
                    vec3(&down["worldPosition"]),
                )
            } else {
                let pm = &moves[mi - 1];
                (
                    quat(&pm["state"]["worldQuaternion"]),
                    vec3(&pm["state"]["eye"]),
                    vec3(&pm["state"]["worldPosition"]),
                )
            };
            let st = TrsState {
                point_start,
                point_end: vec3(&s["pointEnd"]),
                position_start,
                quaternion_start,
                scale_start,
                world_quaternion: prior_wq,
                parent_quaternion_inv,
                parent_scale,
                parent_position,
                eye: prior_eye,
                world_position: prior_wp,
                camera_position,
                snap,
                limits,
            };
            let (got, exp, what): (Vec<f64>, Vec<f64>, &str) = match m {
                GizmoMode::Translate => (
                    translate_result(&st, ax, sp).to_vec(),
                    vec3(&s["position"]).to_vec(),
                    "position",
                ),
                GizmoMode::Rotate => (
                    rotate_result(&st, ax, sp).to_vec(),
                    quat(&s["quaternion"]).to_vec(),
                    "quaternion",
                ),
                GizmoMode::Scale => (
                    scale_result(&st, ax).to_vec(),
                    vec3(&s["scale"]).to_vec(),
                    "scale",
                ),
            };
            let err = max_abs_diff(&got, &exp);
            total += 1;
            max_err = max_err.max(err);
            if err > TOL {
                failed += 1;
                *per_mode_fail.entry(mode_label).or_insert(0) += 1;
                if failed <= 12 {
                    println!(
                        "FAIL case {ci} move {mi} [{} {} {} proj={:?}] {what}: got {got:?} exp {exp:?} err {err:e}",
                        cfg["mode"].as_str().unwrap(),
                        cfg["space"].as_str().unwrap(),
                        cfg["axis"].as_str().unwrap(),
                        cfg["projection"].as_str().unwrap(),
                    );
                }
            }
        }
    }

    println!(
        "oracle TRS acceptance: {total} comparisons, {failed} failed, max_err {max_err:e}, per-mode-fail {per_mode_fail:?}"
    );
    assert_eq!(
        failed, 0,
        "{failed} of {total} oracle TRS comparisons exceeded {TOL:e} (max_err {max_err:e}); per-mode {per_mode_fail:?}"
    );
}
#[path = "support/installed_source_oracle.rs"]
mod installed_source_oracle;
