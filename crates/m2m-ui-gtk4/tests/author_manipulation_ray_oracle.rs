//! Step-2 ray-plane acceptance (NATIVE-AUTHOR-DIRECT-MANIPULATION, HAL seq 3381/5723).
//!
//! Validates the ported drag-plane front-end against HAL's installed-source oracle
//! fixture — the ACTUAL `CustomTransformControls.ts` @137b697 on real Three r187,
//! captured through the PUBLIC `pointerHover/Down/Move` (capture.mjs observation
//! boundary: "Real Three camera/Object3D/Matrix4/Raycaster/picker geometry ... Source
//! controls own all math"). For all 12 cases (3 modes x 2 spaces x 2 projections;
//! axes X/Y/Z/XY/YZ/XYZ/E) x (1 down + 5 moves) we reproduce, from RAW pointer NDC +
//! camera matrices:
//!   (a) the drag-plane ORIENTATION   -> state.planeQuaternion (CTC updateMatrixWorld);
//!   (b) pointStart (pointerDown)     -> downState.pointStart;
//!   (c) pointEnd   (pointerMove i)   -> moves[i].state.pointEnd,
//! with HAL seq3035 plane timing: pointerMove(i) raycasts the plane captured BEFORE
//! move i (downState for i=0, else moves[i-1].state). Point checks use the fixture's
//! own plane (isolates ray+intersection); orientation checks isolate the plane math.
//! TOL 1e-9. No invented geometry.

use m2m_ui_gtk4::author_manipulation::{trs, ray as ray_plane};

use serde_json::Value;
use ray_plane::{drag_point, plane_quaternion, Camera};
use trs::{GizmoAxis, GizmoMode, Space};

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}
fn vec3(v: &Value) -> [f64; 3] {
    [f(&v[0]), f(&v[1]), f(&v[2])]
}
fn quat(v: &Value) -> [f64; 4] {
    [f(&v[0]), f(&v[1]), f(&v[2]), f(&v[3])]
}
fn mat4(v: &Value) -> [f64; 16] {
    let a = v.as_array().expect("matrix array");
    let mut m = [0.0f64; 16];
    for (i, x) in a.iter().enumerate() {
        m[i] = f(x);
    }
    m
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
        .zip(exp)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f64, f64::max)
}
/// Quaternion double-cover: q and -q denote the same rotation.
fn quat_close(a: &[f64; 4], b: &[f64; 4]) -> bool {
    let mut d1 = 0.0f64;
    let mut d2 = 0.0f64;
    for i in 0..4 {
        d1 = d1.max((a[i] - b[i]).abs());
        d2 = d2.max((a[i] + b[i]).abs());
    }
    d1.min(d2) < 1e-9
}

const TOL: f64 = 1e-9;

#[test]
fn ray_plane_matches_installed_source_oracle() {
    let text = installed_source_oracle::read();
    let doc: Value = serde_json::from_str(text).expect("oracle JSON");
    let cases = doc["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 12, "expected 12 oracle cases");

    let mut point_total = 0usize;
    let mut point_failed = 0usize;
    let mut orient_total = 0usize;
    let mut orient_failed = 0usize;
    let mut max_err = 0.0f64;

    for (ci, c) in cases.iter().enumerate() {
        let cfg = &c["config"];
        let m = mode(cfg["mode"].as_str().expect("mode"));
        let sp = space(cfg["space"].as_str().expect("space"));
        let ax = axis(cfg["axis"].as_str().expect("axis"));
        let perspective = cfg["projection"].as_str().expect("projection") == "perspective";
        let cam = Camera {
            perspective,
            matrix_world: mat4(&cfg["camera"]["matrixWorld"]),
            projection_matrix: mat4(&cfg["camera"]["projectionMatrix"]),
        };
        let camera_quaternion = quat(&cfg["camera"]["quaternion"]);

        let down = &c["downState"];
        let down_pointer = [f(&c["down"]["x"]), f(&c["down"]["y"])];
        let down_wpos = vec3(&down["worldPosition"]);
        let down_wq = quat(&down["worldQuaternion"]);
        let down_eye = vec3(&down["eye"]);
        let down_pq = quat(&down["planeQuaternion"]);
        let down_pp = vec3(&down["planePosition"]);

        // (a) plane orientation at downState
        orient_total += 1;
        let got_pq = plane_quaternion(down_wq, ax, m, sp, down_eye, camera_quaternion);
        if !quat_close(&got_pq, &down_pq) {
            orient_failed += 1;
            println!("FAIL case {ci} downState planeQuaternion got {got_pq:?} exp {down_pq:?}");
        }
        // (b) pointStart — fixture plane isolates ray+intersection
        point_total += 1;
        match drag_point(down_pointer, &cam, down_pq, down_pp, down_wpos) {
            Some(got) => {
                let exp = vec3(&down["pointStart"]);
                let e = max_abs_diff(&got, &exp);
                max_err = max_err.max(e);
                if e > TOL {
                    point_failed += 1;
                    println!("FAIL case {ci} pointStart got {got:?} exp {exp:?} err {e:e}");
                }
            }
            None => {
                point_failed += 1;
                println!("FAIL case {ci} pointStart: no hit (expected some)");
            }
        }

        let moves = c["moves"].as_array().expect("moves");
        for (mi, mv) in moves.iter().enumerate() {
            let s = &mv["state"];
            // HAL seq3035 plane timing: pointerMove(i) uses the plane BEFORE move i.
            let prior = if mi == 0 { down } else { &moves[mi - 1]["state"] };
            let prior_pq = quat(&prior["planeQuaternion"]);
            let prior_pp = vec3(&prior["planePosition"]);
            let pointer = [f(&mv["pointer"]["x"]), f(&mv["pointer"]["y"])];
            // (c) pointEnd
            point_total += 1;
            match drag_point(pointer, &cam, prior_pq, prior_pp, down_wpos) {
                Some(got) => {
                    let exp = vec3(&s["pointEnd"]);
                    let e = max_abs_diff(&got, &exp);
                    max_err = max_err.max(e);
                    if e > TOL {
                        point_failed += 1;
                        println!(
                            "FAIL case {ci} move {mi} pointEnd got {got:?} exp {exp:?} err {e:e}"
                        );
                    }
                }
                None => {
                    point_failed += 1;
                    println!("FAIL case {ci} move {mi} pointEnd: no hit");
                }
            }
            // (a) plane orientation at this (post-move) state
            orient_total += 1;
            let got_pq = plane_quaternion(
                quat(&s["worldQuaternion"]),
                ax,
                m,
                sp,
                vec3(&s["eye"]),
                camera_quaternion,
            );
            let exp_pq = quat(&s["planeQuaternion"]);
            if !quat_close(&got_pq, &exp_pq) {
                orient_failed += 1;
                println!("FAIL case {ci} move {mi} planeQuaternion got {got_pq:?} exp {exp_pq:?}");
            }
        }
    }

    println!(
        "ray-plane oracle: {point_total} point comparisons + {orient_total} plane-orientation checks; point_failed {point_failed}, orient_failed {orient_failed}, max_err {max_err:e}"
    );
    assert_eq!(
        point_failed + orient_failed,
        0,
        "{point_failed} point + {orient_failed} orientation failures (max_err {max_err:e})"
    );
}
#[path = "support/installed_source_oracle.rs"]
mod installed_source_oracle;
