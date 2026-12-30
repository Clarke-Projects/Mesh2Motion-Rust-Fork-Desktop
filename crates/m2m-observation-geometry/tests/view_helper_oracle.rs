//! Independent pre-port Three r187 CustomViewHelper observations. No duplicate
//! camera, renderer, or test implementation supplies the expected values.
use m2m_observation_geometry::{
    view_helper_pointer_ndc, view_helper_viewport, HelperAxis, HelperOrbit, HelperRect, Vec3,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    viewports: Vec<ViewportCase>,
    pointers: Vec<PointerCase>,
    states: Vec<OrbitCase>,
}
#[derive(Deserialize)]
struct ViewportCase {
    hitbox: HelperRect,
    canvas: HelperRect,
    dim: f64,
    webgpu: bool,
    expected: Viewport,
}
#[derive(Deserialize)]
struct Viewport {
    x: f64,
    y: f64,
}
#[derive(Deserialize)]
struct Edges {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PointerCase {
    rect: Edges,
    offset_width: f64,
    offset_height: f64,
    dim: f64,
    point: [f64; 2],
    expected: [f64; 2],
    handled: bool,
}
#[derive(Deserialize)]
struct OrbitCase {
    name: String,
    axis: HelperAxis,
    position: Vec3,
    center: Vec3,
    quaternion: [f64; 4],
    prepared: Snapshot,
    trace: Vec<Trace>,
}
#[derive(Deserialize)]
struct Trace {
    delta: f64,
    center: Vec3,
    #[serde(flatten)]
    expected: Snapshot,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    position: Vec3,
    quaternion: [f64; 4],
    q1: [f64; 4],
    q2: [f64; 4],
    target_position: Vec3,
    target_quaternion: [f64; 4],
    radius: f64,
    active: bool,
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("fixtures/view-helper.json")).unwrap()
}
fn close<const N: usize>(actual: [f64; N], expected: [f64; N], label: &str) {
    for (a, e) in actual.into_iter().zip(expected) {
        assert!(
            (a - e).abs() <= 2e-10 * (1.0 + a.abs().max(e.abs())),
            "{label}: {a} != {e}"
        );
    }
}
fn compare(
    orbit: HelperOrbit,
    position: Vec3,
    quaternion: [f64; 4],
    expected: Snapshot,
    label: &str,
) {
    close(position, expected.position, label);
    close(quaternion, expected.quaternion, label);
    close(orbit.q1, expected.q1, label);
    close(orbit.q2, expected.q2, label);
    close(orbit.target_position, expected.target_position, label);
    close(orbit.target_quaternion, expected.target_quaternion, label);
    close([orbit.radius], [expected.radius], label);
    assert_eq!(
        orbit.active, expected.active,
        "{label}: completion frame differs"
    );
}

#[test]
fn actual_three_css_renderer_viewports_and_pointer_mapping() {
    let input = fixture();
    assert_eq!(input.viewports.len(), 30);
    assert_eq!(input.pointers.len(), 20);
    for case in input.viewports {
        assert_eq!(
            view_helper_viewport(case.hitbox, case.canvas, case.dim, case.webgpu),
            [case.expected.x, case.expected.y]
        );
    }
    for case in input.pointers {
        assert!(
            !case.handled,
            "fixture stub refuses only the ray intersections"
        );
        let r = case.rect;
        close(
            view_helper_pointer_ndc(
                [r.left, r.top, r.right, r.bottom],
                [case.offset_width, case.offset_height],
                case.dim,
                case.point,
            ),
            case.expected,
            "pointer",
        );
    }
}

#[test]
fn actual_three_six_axis_orbit_and_camera_orientation() {
    let input = fixture();
    assert_eq!(input.states.len(), 31);
    let mut frames = 0;
    for case in input.states {
        let mut orbit = HelperOrbit::prepare(case.axis, case.position, case.center);
        let mut quaternion = case.quaternion;
        compare(orbit, case.position, quaternion, case.prepared, &case.name);
        for (index, trace) in case.trace.into_iter().enumerate() {
            let frame = orbit.advance(quaternion, trace.center, trace.delta);
            compare(
                orbit,
                frame.position,
                frame.quaternion,
                trace.expected,
                &format!("{} frame {index}", case.name),
            );
            quaternion = frame.quaternion;
            frames += 1;
        }
    }
    assert_eq!(frames, 245);
}
