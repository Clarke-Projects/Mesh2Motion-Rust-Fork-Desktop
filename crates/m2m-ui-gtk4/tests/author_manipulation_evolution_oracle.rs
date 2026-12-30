//! Evolution-parity oracle — verifies the step-3 rewire's NEW state-evolution code
//! (`author_manipulation::evolve_pose`) is 1:1 with the installed-source fixture
//! (ACTUAL `CustomTransformControls.ts` @137b697 on Three r187).
//!
//! For EVERY recorded state (downState + each of 5 moves × 12 cases), feeding the
//! state's ABSOLUTE local TRS (`position`, `quaternion`) into `evolve_pose` together
//! with the fixture's CONSTANT parent/camera geometry must reproduce that state's
//! recorded world pose:
//!   - world_position   = parent_world · position        (Affine12::transform_point)
//!   - world_quaternion = parent_rot ⊗ local_quat        (ray::quat_mul, Three order)
//!   - eye              = gizmo_eye(cam, world_pos) [perspective] | R(cam_q)·+Z [ortho]
//!   - plane_quaternion = plane_quaternion(world_quat, axis, mode, space, eye, cam_q)
//!   - plane_position   = world_position                 (fixture: planePos == worldPos)
//!
//! This closes the 1:1 loop on the evolution the trs/ray/extraction oracles do NOT
//! cover (they verify the result functions, the drag-plane front-end, and the
//! native-data extraction separately). Quaternions use the double-cover tolerance
//! (q ≡ -q). TOL 1e-9. No invented geometry — the fixture is the sole witness.
//!
//! Plus the camera-quaternion derivation check: the native `camera_quaternion`
//! input contract (`look_at` + `setFromRotationMatrix`, == `decompose(matrixWorld)`)
//! is verified against the fixture's recorded camera rotation for all 12 cases.

use m2m_ui_gtk4::author_manipulation;

use author_manipulation::trs::GizmoAxis;
use author_manipulation::{evolve_pose, ray, Affine12, GizmoMode, Space};
use serde_json::Value;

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
/// Column-major THREE `Matrix4.elements` -> `Affine12` via viewport.rs's index map
/// `[0,1,2, 4,5,6, 8,9,10, 12,13,14]`.
fn affine12_from_mat4(m: &[f64; 16]) -> Affine12 {
    Affine12([m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13], m[14]])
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
fn max_abs(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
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
fn evolve_pose_matches_installed_source_oracle() {
    let text = installed_source_oracle::read();
    let doc: Value = serde_json::from_str(text).expect("oracle JSON");
    let cases = doc["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 12, "expected 12 oracle cases");

    let mut total = 0usize;
    let mut failed = 0usize;
    let mut max_err = 0.0f64;

    for (ci, c) in cases.iter().enumerate() {
        let cfg = &c["config"];
        let m = mode(cfg["mode"].as_str().expect("mode"));
        let sp = space(cfg["space"].as_str().expect("space"));
        let ax = axis(cfg["axis"].as_str().expect("axis"));
        let perspective = cfg["projection"].as_str().expect("projection") == "perspective";
        // Constant parent / camera geometry (config in fixture terms).
        let parent_mat4 = mat4(&cfg["parent"]["matrixWorld"]);
        let parent_world = affine12_from_mat4(&parent_mat4);
        let camera_position = vec3(&cfg["camera"]["position"]);
        let camera_quaternion = quat(&cfg["camera"]["quaternion"]);

        // Every recorded state: downState + each move's state.
        let moves = c["moves"].as_array().expect("moves");
        let mut states: Vec<&Value> = Vec::with_capacity(moves.len() + 1);
        states.push(&c["downState"]);
        for mv in moves.iter() {
            states.push(&mv["state"]);
        }

        for (si, s) in states.iter().enumerate() {
            // Feed the state's ABSOLUTE local TRS into the driver's evolve_pose.
            let new_pos = vec3(&s["position"]);
            let new_quat = quat(&s["quaternion"]); // Three [x,y,z,w] (fixture order)
            let new_scale = vec3(&s["scale"]);
            let pose = evolve_pose(
                new_pos,
                new_quat,
                new_scale,
                parent_world,
                camera_position,
                camera_quaternion,
                ax,
                m,
                sp,
                perspective,
            );
            // Vector fields (exact).
            let vec_errs = [
                max_abs(&pose.world_position, &vec3(&s["worldPosition"])),
                max_abs(&pose.eye, &vec3(&s["eye"])),
                max_abs(&pose.plane_position, &vec3(&s["planePosition"])),
            ];
            for err in vec_errs {
                total += 1;
                max_err = max_err.max(err);
                if err > TOL {
                    failed += 1;
                    if failed <= 12 {
                        println!("FAIL case {ci} state {si} vector field: err {err:e}");
                    }
                }
            }
            // Quaternion fields (double-cover tolerant).
            total += 2;
            if !quat_close(&pose.world_quaternion, &quat(&s["worldQuaternion"])) {
                failed += 1;
                if failed <= 12 {
                    println!(
                        "FAIL case {ci} state {si} worldQuaternion: got {:?} exp {:?}",
                        pose.world_quaternion,
                        quat(&s["worldQuaternion"])
                    );
                }
            }
            if !quat_close(&pose.plane_quaternion, &quat(&s["planeQuaternion"])) {
                failed += 1;
                if failed <= 12 {
                    println!(
                        "FAIL case {ci} state {si} planeQuaternion: got {:?} exp {:?}",
                        pose.plane_quaternion,
                        quat(&s["planeQuaternion"])
                    );
                }
            }
        }
    }

    println!(
        "evolution-parity oracle: {total} checks, {failed} failed, max_err {max_err:e}"
    );
    assert_eq!(
        failed, 0,
        "{failed} of {total} evolution-parity checks exceeded {TOL:e} (max_err {max_err:e})"
    );
}

/// Camera-quaternion derivation — grounds the driver's `camera_quaternion` input
/// contract with executable evidence. The native viewport builds its camera with
/// `Mat4::look_at(eye, center, [0,1,0])` (viewport.rs:45); the installed capture
/// (capture.mjs:53) sets the oracle camera with
/// `camera.position.set(3.1,2.2,4.7); camera.lookAt(new Vector3(.3,.4,.1))` and the
/// default up `[0,1,0]`. Three's `Object3D.lookAt` for cameras computes
/// `quaternion = setFromRotationMatrix(Matrix4.lookAt(position, target, up))`, so:
///   A) `quat_set_from_rotation_matrix(mat4_look_at(eye, target, up))` must reproduce
///      the fixture's recorded `camera.quaternion` (the derivation HAL wires natively);
///   B) `affine_rotation_quat(camera.matrixWorld)` (the decompose path, == CTC's
///      `camera.getWorldQuaternion()`) must agree with it too.
#[test]
fn camera_quaternion_derivation_matches_installed_source() {
    let text = installed_source_oracle::read();
    let doc: Value = serde_json::from_str(text).expect("oracle JSON");
    let cases = doc["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 12, "expected 12 oracle cases");

    // capture.mjs:53 — the oracle camera's lookAt target; Three's default up is [0,1,0].
    let target = [0.3f64, 0.4, 0.1];
    let up = [0.0f64, 1.0, 0.0];

    let mut failed = 0usize;
    for (ci, c) in cases.iter().enumerate() {
        let cam = &c["config"]["camera"];
        let eye = vec3(&cam["position"]);
        let expected = quat(&cam["quaternion"]); // Three [x,y,z,w]

        // A: the native derivation (viewport.rs:45 look_at + Three setFromRotationMatrix).
        let look = ray::mat4_look_at(eye, target, up);
        let q_a = ray::quat_set_from_rotation_matrix(look);
        // B: decompose(camera.matrixWorld) == camera.getWorldQuaternion().
        let mw = mat4(&cam["matrixWorld"]);
        let q_b = ray::affine_rotation_quat(mw);

        if !quat_close(&q_a, &expected) {
            failed += 1;
            println!("FAIL case {ci} look_at derivation: got {q_a:?} exp {expected:?}");
        }
        if !quat_close(&q_b, &expected) {
            failed += 1;
            println!("FAIL case {ci} matrixWorld decompose: got {q_b:?} exp {expected:?}");
        }
    }
    assert_eq!(failed, 0, "{failed} of 24 camera-quaternion derivation checks failed");
}
#[path = "support/installed_source_oracle.rs"]
mod installed_source_oracle;
