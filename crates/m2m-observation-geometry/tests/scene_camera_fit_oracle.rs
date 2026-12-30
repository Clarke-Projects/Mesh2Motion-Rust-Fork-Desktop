//! Independent Three PerspectiveCamera actual projection binary-search oracle.
//! Historical bone bounds are not equivalent to actual skinned mesh bounds.
use m2m_observation_geometry::{
    plan_scene_camera_fit, Bounds, CameraFitBasis, CameraFitError, SceneCameraFitInput, Vec3,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    bounds: Bounds,
    basis: CameraFitBasis,
    effective_fov: f64,
    aspect: f64,
    near: f64,
    far: f64,
    ndc_margin: f64,
    min_distance: f64,
    max_distance: f64,
    hard_max: f64,
    expected_distance: f64,
    expected_target: Vec3,
    expected_position: Vec3,
    expected_max: f64,
}
fn close<const N: usize>(actual: [f64; N], expected: [f64; N], label: &str) {
    for (a, e) in actual.into_iter().zip(expected) {
        assert!(
            (a - e).abs() <= 2e-9 * (1.0 + a.abs().max(e.abs())),
            "{label}: {a} != {e}"
        );
    }
}

#[test]
fn actual_three_projection_search_for_nine_rig_bounds() {
    let input: Fixture =
        serde_json::from_str(include_str!("fixtures/scene-camera-fit.json")).unwrap();
    assert_eq!(input.cases.len(), 54);
    for c in input.cases {
        let plan = plan_scene_camera_fit(SceneCameraFitInput {
            bounds: c.bounds,
            basis: c.basis,
            effective_fov_degrees: c.effective_fov,
            aspect: c.aspect,
            near: c.near,
            far: c.far,
            ndc_margin: c.ndc_margin,
            min_distance: c.min_distance,
            max_distance: c.max_distance,
            hard_max: c.hard_max,
        })
        .unwrap();
        close([plan.distance], [c.expected_distance], &c.name);
        close(plan.target, c.expected_target, &c.name);
        close(plan.position, c.expected_position, &c.name);
        close([plan.max_distance], [c.expected_max], &c.name);
    }
}

fn test_input() -> SceneCameraFitInput {
    SceneCameraFitInput {
        bounds: Bounds {
            min: [-1.; 3],
            max: [1.; 3],
        },
        basis: CameraFitBasis {
            right: [1., 0., 0.],
            up: [0., 1., 0.],
            back: [0., 0., 1.],
        },
        effective_fov_degrees: 15.,
        aspect: 1.3,
        near: 0.1,
        far: 10000.,
        ndc_margin: 0.9,
        min_distance: 0.5,
        max_distance: 30.,
        hard_max: 1000.,
    }
}
#[test]
fn invalid_nonfinite_basis_reversed_bounds_and_impossible_fit_refused() {
    let input = test_input();
    assert!(plan_scene_camera_fit(input).is_ok());
    assert_eq!(
        plan_scene_camera_fit(SceneCameraFitInput {
            aspect: f64::NAN,
            ..input
        }),
        Err(CameraFitError::InvalidInput)
    );
    assert_eq!(
        plan_scene_camera_fit(SceneCameraFitInput {
            basis: CameraFitBasis {
                right: [0.; 3],
                ..input.basis
            },
            ..input
        }),
        Err(CameraFitError::InvalidInput)
    );
    assert_eq!(
        plan_scene_camera_fit(SceneCameraFitInput {
            bounds: Bounds {
                min: [1.; 3],
                max: [-1.; 3]
            },
            ..input
        }),
        Err(CameraFitError::InvalidInput)
    );
    assert_eq!(
        plan_scene_camera_fit(SceneCameraFitInput { far: 2., ..input }),
        Err(CameraFitError::CannotFit)
    );
    assert_eq!(
        plan_scene_camera_fit(SceneCameraFitInput {
            aspect: 0.001,
            hard_max: 30.,
            ..input
        }),
        Err(CameraFitError::CannotFit)
    );
    assert_eq!(
        plan_scene_camera_fit(SceneCameraFitInput {
            bounds: Bounds {
                min: [999., 999., 999.],
                max: [1000., 1000., 1000.]
            },
            ..input
        }),
        Err(CameraFitError::CannotFit)
    );
}
