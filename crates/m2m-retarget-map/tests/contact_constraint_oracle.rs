use m2m_retarget_map::{
    contact_constraint::{solve_target, Arm, ContactCorrection, ContactError, Limits},
    motion::Vec3,
    retarget_math::dist,
};
use serde::Deserialize;
#[derive(Deserialize)]
struct Row {
    model: String,
    frame: u32,
    upper: Vec3,
    elbow: Vec3,
    wrist: Vec3,
    target: Vec3,
    expected_elbow: Vec3,
    expected_wrist: Vec3,
    upper_angle_deg: f64,
    lower_angle_deg: f64,
}
#[test]
fn actual_bow_40_public_candidate_source_pose_rows() {
    let rows: Vec<Row> =
        serde_json::from_str(include_str!("fixtures/bow-contact-kernel-oracle.json")).unwrap();
    assert_eq!(rows.len(), 40);
    assert!(rows
        .iter()
        .all(|r| matches!(r.model.as_str(), "base" | "mannequin-female")));
    let mut max_elbow = 0_f64;
    let mut max_wrist = 0_f64;
    let mut refused = 0;
    for r in &rows {
        let arm = Arm {
            shoulder: r.upper,
            elbow: r.elbow,
            wrist: r.wrist,
        };
        let limits = Limits {
            identity_fraction: 0.,
            max_upper_radians: 2.,
            max_lower_radians: 2.,
        };
        let ContactCorrection::Corrected {
            elbow,
            wrist,
            upper_radians,
            lower_radians,
            ..
        } = solve_target(arm, r.target, limits).unwrap()
        else {
            panic!("nonzero source row {} {}", r.model, r.frame)
        };
        let e = dist(elbow, r.expected_elbow);
        let w = dist(wrist, r.expected_wrist);
        max_elbow = max_elbow.max(e);
        max_wrist = max_wrist.max(w);
        assert!(
            e < 5e-5 && w < 5e-5,
            "{} frame {} residual {e} {w}",
            r.model,
            r.frame
        );
        assert!(
            (r.upper_angle_deg - upper_radians.to_degrees()).abs() < 0.03
                && (r.lower_angle_deg - lower_radians.to_degrees()).abs() < 0.03,
            "{} frame {} angles",
            r.model,
            r.frame
        );
        let limited = Limits {
            identity_fraction: 1e-4,
            max_upper_radians: 0.65,
            max_lower_radians: 0.65,
        };
        if matches!(
            solve_target(arm, r.target, limited),
            Err(ContactError::AngularLimit)
        ) {
            refused += 1;
        }
    }
    // This exact retained source subset has no broad-angle rows. Keep the
    // separate independent synthetic refusal test rather than invent a witness.
    assert_eq!(refused, 0);
    println!("Actual 40 public candidate IK rows maximum elbow residual {max_elbow:.8} m; wrist {max_wrist:.8} m; {refused} broad-angle rows refused by explicit experimental safety cap");
}

#[test]
fn independent_synthetic_angular_limit_refuses_nonzero_correction() {
    let arm = Arm {
        shoulder: [0., 0., 0.],
        elbow: [0.5, 0.5, 0.],
        wrist: [1., 0., 0.],
    };
    assert!(matches!(
        solve_target(
            arm,
            [0.8, 0.1, 0.2],
            Limits {
                identity_fraction: 0.,
                max_upper_radians: 0.001,
                max_lower_radians: 0.001
            }
        ),
        Err(ContactError::AngularLimit)
    ));
}
