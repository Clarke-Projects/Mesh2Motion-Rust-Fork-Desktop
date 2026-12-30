use m2m_observation_geometry::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    width: u32,
    height: u32,
    focus: Option<Vec<usize>>,
    positions: Vec<Vec3>,
    frame: RigFrame,
    framing: Framing,
    camera_cases: Vec<CameraCase>,
}
#[derive(Deserialize)]
struct CameraCase {
    view: View,
    projection: Projection,
    metadata: CameraMetadata,
    joints: Vec<ProjectedJoint>,
}
fn oracle() -> Oracle {
    serde_json::from_str(include_str!("fixtures/three-geometry.json")).unwrap()
}
fn close(a: f64, b: f64, context: &str) {
    assert!(
        (a - b).abs() <= 2e-10 * (1. + a.abs().max(b.abs())),
        "{context}: {a} != {b}"
    );
}
fn array(a: &[f64], b: &[f64], context: &str) {
    assert_eq!(a.len(), b.len());
    for (&x, &y) in a.iter().zip(b) {
        close(x, y, context);
    }
}
fn option(x: Option<f64>, y: Option<f64>, ctx: &str) {
    match (x, y) {
        (Some(a), Some(b)) => close(a, b, ctx),
        (None, None) => {}
        _ => panic!("{ctx}: metadata shape differs"),
    }
}
#[test]
fn actual_nine_rig_and_analytic_three_geometry_oracle() {
    let o = oracle();
    assert_eq!(o.cases.len(), 11);
    assert_eq!(
        o.cases[..9]
            .iter()
            .map(|c| c.positions.len())
            .collect::<Vec<_>>(),
        [66, 53, 55, 99, 58, 56, 28, 33, 56]
    );
    let mut camera_count = 0;
    let mut joint_count = 0;
    for c in o.cases {
        let f =
            compute_framing(&c.positions, c.frame, c.width, c.height, c.focus.as_deref()).unwrap();
        array(&f.center, &c.framing.center, &c.name);
        array(&f.bounds.min, &c.framing.bounds.min, &c.name);
        array(&f.bounds.max, &c.framing.bounds.max, &c.name);
        for (a, b) in [
            f.half_width,
            f.half_height,
            f.depth_extent,
            f.diagonal,
            f.margin,
        ]
        .into_iter()
        .zip([
            c.framing.half_width,
            c.framing.half_height,
            c.framing.depth_extent,
            c.framing.diagonal,
            c.framing.margin,
        ]) {
            close(a, b, &c.name);
        }
        assert_eq!(c.camera_cases.len(), 12);
        for expected in c.camera_cases {
            let ctx = format!("{} {:?}/{:?}", c.name, expected.view, expected.projection);
            let camera =
                create_observation_camera(expected.view, f, c.width, c.height, expected.projection)
                    .unwrap();
            let m = camera.metadata();
            let e = expected.metadata;
            assert_eq!(m.projection, e.projection);
            array(&m.position, &e.position, &ctx);
            array(&m.target, &e.target, &ctx);
            array(&m.up, &e.up, &ctx);
            close(m.near, e.near, &ctx);
            close(m.far, e.far, &ctx);
            array(&m.view_matrix, &e.view_matrix, &ctx);
            array(&m.projection_matrix, &e.projection_matrix, &ctx);
            for (a, b) in [
                (m.left, e.left),
                (m.right, e.right),
                (m.top, e.top),
                (m.bottom, e.bottom),
                (m.fov_degrees, e.fov_degrees),
                (m.aspect, e.aspect),
            ] {
                option(a, b, &ctx);
            }
            assert_eq!(c.positions.len(), expected.joints.len());
            for (&p, e) in c.positions.iter().zip(expected.joints) {
                let actual = camera.project_joint(p).unwrap();
                close(actual.u, e.u, &ctx);
                close(actual.v, e.v, &ctx);
                close(actual.depth, e.depth, &ctx);
                assert_eq!(actual.in_frame, e.in_frame, "{ctx}");
                joint_count += 1;
            }
            camera_count += 1;
        }
    }
    assert_eq!(camera_count, 132);
    assert_eq!(joint_count, 6120);
}
const FRAME: RigFrame = RigFrame {
    up: [0., 1., 0.],
    right: [-1., 0., 0.],
    forward: [0., 0., 1.],
};
#[test]
fn all_views_fit_long_geometry_and_have_opposite_sides() {
    let positions = [[0., 0., -8.], [0.2, 0.5, 8.], [-0.2, 1., 0.]];
    let f = compute_framing(&positions, FRAME, 256, 1024, None).unwrap();
    assert!(f.depth_extent > f.half_height);
    for v in View::ALL {
        for p in [Projection::Orthographic, Projection::Perspective] {
            let camera = create_observation_camera(v, f, 256, 1024, p).unwrap();
            for pos in positions {
                assert!(camera.project_joint(pos).unwrap().in_frame);
            }
        }
    }
    assert_eq!(view_basis(View::Front, FRAME).unwrap().0, [0., 0., 1.]);
    assert_eq!(view_basis(View::Back, FRAME).unwrap().0, [0., 0., -1.]);
    assert_eq!(view_basis(View::Left, FRAME).unwrap().0, [1., 0., 0.]);
    assert_eq!(view_basis(View::Right, FRAME).unwrap().0, [-1., 0., 0.]);
    assert_eq!(view_basis(View::Top, FRAME).unwrap().1, [0., 0., -1.]);
    assert_eq!(view_basis(View::Bottom, FRAME).unwrap().1, [0., 0., 1.]);
}
#[test]
fn degenerate_point_rig_valid_and_uses_actual_min_margin() {
    let f = compute_framing(&[[1., 2., 3.]], FRAME, 512, 512, None).unwrap();
    assert_eq!(f.center, [1., 2., 3.]);
    assert_eq!(f.diagonal, 0.001);
    assert_eq!(f.margin, 0.05);
    assert_eq!(f.depth_extent, 0.);
    for view in View::ALL {
        for p in [Projection::Orthographic, Projection::Perspective] {
            let projected = create_observation_camera(view, f, 512, 512, p)
                .unwrap()
                .project_joint(f.center)
                .unwrap();
            assert!(projected.in_frame);
            close(projected.u, 0.5, "point center");
            close(projected.v, 0.5, "point center");
        }
    }
}
#[test]
fn strict_geometry_refuses_invalid_axes_unknown_focus_dimensions_and_overflow() {
    let points = [[0., 0., 0.], [1., 2., 3.]];
    for frame in [
        RigFrame {
            right: FRAME.up,
            ..FRAME
        },
        RigFrame {
            forward: [0., 0., -1.],
            ..FRAME
        },
        RigFrame {
            up: [0., 0., 0.],
            ..FRAME
        },
        RigFrame {
            up: [0., f64::NAN, 0.],
            ..FRAME
        },
    ] {
        assert_eq!(
            compute_framing(&points, frame, 512, 512, None),
            Err(GeometryError::InvalidFrame)
        );
    }
    assert_eq!(
        compute_framing(&points, FRAME, 512, 512, Some(&[])),
        Err(GeometryError::EmptyFocus)
    );
    assert_eq!(
        compute_framing(&points, FRAME, 512, 512, Some(&[1, 2])),
        Err(GeometryError::UnknownJoint(2))
    );
    assert_eq!(
        compute_framing(&points, FRAME, 512, 512, Some(&[1, 1])),
        Err(GeometryError::DuplicateJoint(1))
    );
    assert_eq!(
        compute_framing(&[], FRAME, 512, 512, None),
        Err(GeometryError::EmptyRig)
    );
    assert_eq!(
        compute_framing(&points, FRAME, 0, 512, None),
        Err(GeometryError::InvalidDimensions)
    );
    assert_eq!(
        compute_framing(&points, FRAME, 512, 1025, None),
        Err(GeometryError::InvalidDimensions)
    );
    assert_eq!(
        compute_framing(&[[0., f64::INFINITY, 0.]], FRAME, 512, 512, None),
        Err(GeometryError::NonFinitePosition)
    );
    assert_eq!(
        compute_framing(&[[f64::MAX; 3]], FRAME, 512, 512, None),
        Err(GeometryError::GeometryOverflow)
    );
}
#[test]
fn near_far_behind_camera_and_undefined_perspective_plane_are_not_visible() {
    let f = compute_framing(&[[0., 0., 0.]], FRAME, 512, 512, None).unwrap();
    let camera =
        create_observation_camera(View::Front, f, 512, 512, Projection::Perspective).unwrap();
    let [x, y, z] = camera.metadata().position;
    // Projection at the camera's own plane has zero homogeneous denominator.
    assert_eq!(
        camera.project_joint([x, y, z]),
        Err(GeometryError::UndefinedProjection)
    );
    for world in [
        [x, y, z + 1.],
        [x, y, z - 0.001],
        [x, y, z - camera.metadata().far - 1.],
        [100., 0., 0.],
    ] {
        assert!(!camera.project_joint(world).unwrap().in_frame);
    }
    assert_eq!(
        camera.project_joint([f64::NAN, 0., 0.]),
        Err(GeometryError::NonFinitePosition)
    );
}
