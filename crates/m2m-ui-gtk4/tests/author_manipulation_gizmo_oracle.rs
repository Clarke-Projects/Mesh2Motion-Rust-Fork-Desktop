//! Oracle acceptance harness — validates the ported gizmo geometry/picker/
//! placement DTOs (`author_manipulation_gizmo.rs`) against the frozen
//! installed-source layout fixture for NATIVE-AUTHOR-GIZMO-GEOMETRY-SOURCE
//! (task 6545): the ACTUAL CustomTransformControls.ts (rev 137b697, sha256
//! 952acc53…) executed on Three r187 via the installed-source transpile infra
//! (real Three cameras/Object3D, public NDC pointer API, no DOM/rendering).
//! 12 cases (3 modes × 2 spaces × 2 projections; axes X/XY/YZ/Z/Y/X/Z/E/XY/XZ
//! with default/custom option variants), 7 captured states each (initial,
//! hovered, dragging, post-up, show-x-off, show-yz-off, disabled-hover), all
//! status "ok". The fixture is the SOLE authority — no invented geometry.
//!
//! Comparison semantics (identical to the verified rustc probe):
//!   - handles matched by (group, name, occurrence) — placement is identical
//!     within a (group, name) class, so occurrence matching is order-safe
//!     (setupGizmo reverses entries within each name group);
//!   - quaternion compare is sign-aware (q ≡ −q), raw component error tracked
//!     and reported separately;
//!   - tolerance 1e-9 (camera eye 1e-12);
//!   - material semantics: handle materials are SHARED instances (Mesh.clone
//!     shares the material) mutated in place by the highlight rule with a
//!     per-encounter base restore — the captured per-handle material is the
//!     FINAL state of its material instance after the whole pass (the last
//!     user per material decides). `gizmo_layout` reproduces this via
//!     last-user-per-MatKey resolution; helpers `continue` before the material
//!     block (CTC 1242) and always keep their base spec.

use m2m_ui_gtk4::author_manipulation_gizmo as gizmo;

use gizmo::{
    camera_eye, gizmo_layout, Group, GizmoCamera, GizmoDefaults, LayoutState, MaterialLib, Mode,
    Space,
};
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
fn mode(s: &str) -> Mode {
    match s {
        "translate" => Mode::Translate,
        "rotate" => Mode::Rotate,
        "scale" => Mode::Scale,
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
const EYE_TOL: f64 = 1e-12;

/// `cfg.options` → GizmoDefaults: `{}` → library defaults; the custom variant
/// (CTC constructor options) overrides arm/arrow/picker/plane dimensions.
/// `arm_half`/`picker_off` are derived exactly as the capture's options class
/// does (armLength/2 and armLength*0.6).
fn defaults_from(options: &Value) -> GizmoDefaults {
    if options.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        GizmoDefaults::default()
    } else {
        let arm = f(&options["armLength"]);
        GizmoDefaults {
            arm,
            arm_half: arm / 2.0,
            picker_off: arm * 0.6,
            arrow_r: f(&options["arrowBaseRadius"]),
            arrow_h: f(&options["arrowHeight"]),
            pick_cyl_r: f(&options["pickerCylinderRadius"]),
            pick_cyl_h: f(&options["pickerCylinderHeight"]),
            pick_torus: f(&options["pickerTorusTube"]),
            pick_sph: f(&options["pickerSphereRadius"]),
            pick_box: f(&options["pickerBox"]),
            arm_cyl_r: f(&options["armCylinderRadius"]),
            plane_size: f(&options["planeSize"]),
        }
    }
}

fn camera_from(cam: &Value) -> GizmoCamera {
    let top = cam["top"].as_f64();
    GizmoCamera {
        orthographic: top.is_some(),
        top: top.unwrap_or(0.0),
        bottom: cam["bottom"].as_f64().unwrap_or(0.0),
        zoom: f(&cam["zoom"]),
        fov: cam["fov"].as_f64().unwrap_or(0.0),
        position: vec3(&cam["position"]),
        forward: vec3(&cam["forward"]),
    }
}

#[test]
fn gizmo_layout_matches_installed_source_oracle() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/gizmo-geometry-layout-oracle-137b697.json"
    );
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("gizmo layout fixture missing at {path}: {e}"));
    let doc: Value = serde_json::from_str(&text).expect("oracle JSON");

    // Source provenance (task 6545: frozen from installed source, provenance recorded).
    assert_eq!(
        doc["schema"].as_str().unwrap(),
        "m2m-gizmo-geometry-layout-oracle/v1"
    );
    assert_eq!(
        doc["gitRevision"].as_str().unwrap(),
        "137b69788a8b4a7e348a3051d2497110e97f4256"
    );
    assert_eq!(
        doc["sourceSha256"].as_str().unwrap(),
        "952acc5377986c35447c1c936fc93f0055e36e392a31cbb8806edc97d05d1fcc"
    );
    assert!(doc["threeRevision"].to_string().contains("187"));

    let cases = doc["cases"].as_array().expect("cases array");
    assert_eq!(cases.len(), 12, "expected 12 oracle cases");

    let lib = MaterialLib::default();
    let mut total_handles = 0usize;
    let mut total_states = 0usize;
    let mut failed = 0usize;
    let mut missing = 0usize;
    let mut sign_flips = 0usize;
    let mut max_eye = 0.0f64;
    let mut max_pos = 0.0f64;
    let mut max_scale = 0.0f64;
    let mut max_quat_raw = 0.0f64;
    let mut max_quat = 0.0f64;
    let mut max_color = 0.0f64;
    let mut max_opacity = 0.0f64;
    let mut examples: Vec<String> = Vec::new();

    for (ci, c) in cases.iter().enumerate() {
        assert_eq!(
            c["status"].as_str().unwrap(),
            "ok",
            "case {ci} not ok in fixture: {}",
            c["error"].as_str().unwrap_or("?")
        );
        let defaults = defaults_from(&c["config"]["options"]);
        for st in c["states"].as_array().expect("states") {
            total_states += 1;
            let cam = camera_from(&st["camera"]);
            let wp = vec3(&st["worldPosition"]);
            let state = LayoutState {
                mode: mode(st["mode"].as_str().expect("mode")),
                space: space(st["space"].as_str().expect("space")),
                axis: st["axis"].as_str(),
                world_position: wp,
                world_quaternion: quat(&st["worldQuaternion"]),
                world_position_start: vec3(&st["worldPositionStart"]),
                world_quaternion_start: quat(&st["worldQuaternionStart"]),
                camera: cam,
                size: f(&st["size"]),
                show_x: st["showX"].as_bool().expect("showX"),
                show_y: st["showY"].as_bool().expect("showY"),
                show_z: st["showZ"].as_bool().expect("showZ"),
                dragging: st["dragging"].as_bool().expect("dragging"),
                enabled: st["enabled"].as_bool().expect("enabled"),
                rotation_axis: vec3(&st["rotationAxis"]),
            };

            // Camera eye convention cross-check (every state).
            let eye_dev = max_abs_diff(&camera_eye(&cam, wp), &vec3(&st["eye"]));
            max_eye = max_eye.max(eye_dev);
            if eye_dev > EYE_TOL && examples.len() < 12 {
                examples.push(format!(
                    "case {ci} '{}': camera_eye dev {eye_dev:e}",
                    st["label"].as_str().unwrap_or("?")
                ));
            }

            let layouts = gizmo_layout(&state, &defaults, &lib);
            let mut seen: std::collections::BTreeMap<(String, String), usize> =
                std::collections::BTreeMap::new();
            let mut got_map: std::collections::BTreeMap<
                (String, String, usize),
                &gizmo::HandleLayout,
            > = std::collections::BTreeMap::new();
            for l in &layouts {
                let g = match l.group {
                    Group::Picker => "picker",
                    Group::Gizmo => "gizmo",
                    Group::Helper => "helper",
                };
                let key = (g.to_string(), l.name.to_string());
                let occ = seen.entry(key.clone()).or_insert(0);
                got_map.insert((key.0, key.1, *occ), l);
                *occ += 1;
            }

            let mut occ2: std::collections::BTreeMap<(String, String), usize> =
                std::collections::BTreeMap::new();
            for h in st["handles"].as_array().expect("handles") {
                let group = h["group"].as_str().expect("group").to_string();
                let name = h["name"].as_str().expect("name").to_string();
                let key = (group.clone(), name.clone());
                let occ = occ2.entry(key.clone()).or_insert(0);
                let k = (key.0.clone(), key.1.clone(), *occ);
                *occ += 1;
                total_handles += 1;
                let Some(got) = got_map.get(&k) else {
                    missing += 1;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}': missing layout for {k:?}", st["label"].as_str().unwrap_or("?")));
                    }
                    continue;
                };

                let mut bad = false;
                let pe = max_abs_diff(&got.position, &vec3(&h["position"]));
                max_pos = max_pos.max(pe);
                if pe > TOL {
                    bad = true;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}' {group}:{name}: pos err {pe:e}", st["label"].as_str().unwrap_or("?")));
                    }
                }
                let se = max_abs_diff(&got.scale, &vec3(&h["scale"]));
                max_scale = max_scale.max(se);
                if se > TOL {
                    bad = true;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}' {group}:{name}: scale err {se:e}", st["label"].as_str().unwrap_or("?")));
                    }
                }
                // Quaternion: sign-aware (q ≡ -q) + raw, flips reported.
                let exp_q = quat(&h["quaternion"]);
                let dot: f64 = (0..4).map(|i| got.quaternion[i] * exp_q[i]).sum();
                let sign = if dot < 0.0 { -1.0 } else { 1.0 };
                let qe_raw = max_abs_diff(&got.quaternion, &exp_q);
                let got_flip: Vec<f64> = got.quaternion.iter().map(|x| sign * x).collect();
                let qe = max_abs_diff(&got_flip, &exp_q);
                max_quat_raw = max_quat_raw.max(qe_raw);
                max_quat = max_quat.max(qe);
                if qe_raw > TOL {
                    sign_flips += 1;
                }
                if qe > TOL {
                    bad = true;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}' {group}:{name}: quat err {qe:e} (raw {qe_raw:e})", st["label"].as_str().unwrap_or("?")));
                    }
                }
                if got.visible != h["visible"].as_bool().expect("visible") {
                    bad = true;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}' {group}:{name}: visible got={} exp={}", st["label"].as_str().unwrap_or("?"), got.visible, h["visible"].as_bool().unwrap()));
                    }
                }
                let exp_color = vec3(&h["color"]);
                let me = max_abs_diff(
                    &[got.material.r, got.material.g, got.material.b],
                    &exp_color,
                );
                max_color = max_color.max(me);
                if me > TOL {
                    bad = true;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}' {group}:{name}: color err {me:e}", st["label"].as_str().unwrap_or("?")));
                    }
                }
                let oe = (got.material.opacity - f(&h["opacity"])).abs();
                max_opacity = max_opacity.max(oe);
                if oe > TOL {
                    bad = true;
                    if examples.len() < 12 {
                        examples.push(format!("case {ci} '{}' {group}:{name}: opacity err {oe:e}", st["label"].as_str().unwrap_or("?")));
                    }
                }
                if bad {
                    failed += 1;
                }
            }
        }
    }

    println!(
        "gizmo layout oracle: {total_states} states, {total_handles} handles, {failed} failed, {missing} missing, {sign_flips} sign flips"
    );
    println!(
        "max errs: eye {max_eye:e} pos {max_pos:e} scale {max_scale:e} quat {max_quat:e} (raw {max_quat_raw:e}) color {max_color:e} opacity {max_opacity:e}"
    );
    if !examples.is_empty() {
        println!("examples:");
        for e in &examples {
            println!("  {e}");
        }
    }
    assert_eq!(total_states, 84, "expected 84 fixture states");
    assert_eq!(total_handles, 1848, "expected 1848 fixture handles");
    assert_eq!(
        failed + missing,
        0,
        "{failed} mismatches + {missing} missing of {total_handles} gizmo layout comparisons exceeded {TOL:e} (eye {max_eye:e}, pos {max_pos:e}, scale {max_scale:e}, quat {max_quat:e}, color {max_color:e}, opacity {max_opacity:e})"
    );
    assert!(max_eye <= EYE_TOL, "camera eye dev {max_eye:e} > {EYE_TOL:e}");
}