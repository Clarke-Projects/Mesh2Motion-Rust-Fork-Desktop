use m2m_deform_physics::intrinsic_rod_bend::{
    IntrinsicBendDomain, IntrinsicBendError, IntrinsicRestBend,
};
type V = [f64; 3];
const DOMAIN: IntrinsicBendDomain = IntrinsicBendDomain {
    minimum_segment_m: 1e-5,
    minimum_turn_sine: 1e-6,
};
// This is an analytical test coefficient, not a fitted animal/material value.
const B: f64 = 0.07;
const REST: [V; 3] = [[0., 0., 0.], [0.12, 0.03, 0.02], [0.19, 0.10, 0.04]];
const DEFORMED: [V; 3] = [
    [0.01, -0.01, 0.04],
    [0.13, 0.02, 0.01],
    [0.20, 0.085, 0.075],
];

// Independent scalar-energy reference: acos(dot/(length product)), explicit
// scalar square and dual rest length. No derivative implementation reused.
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn norm(a: V) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn angle(p: [V; 3]) -> f64 {
    let a = sub(p[1], p[0]);
    let b = sub(p[2], p[1]);
    let dot = a.iter().zip(b).map(|(&x, y)| x * y).sum::<f64>();
    (dot / (norm(a) * norm(b))).clamp(-1., 1.).acos()
}
fn energy_reference(rest: [V; 3], current: [V; 3], rigidity: f64) -> f64 {
    let dual = (norm(sub(rest[1], rest[0])) + norm(sub(rest[2], rest[1]))) / 2.;
    rigidity / (2. * dual) * (angle(current) - angle(rest)).powi(2)
}
fn close(a: f64, b: f64, abs: f64, rel: f64) {
    assert!(
        (a - b).abs() <= abs + rel * a.abs().max(b.abs()),
        "{a:.17e} != {b:.17e}"
    );
}
#[test]
fn intrinsic_turn_magnitude_zero_at_reviewed_curved_rest_and_gradient_matches_independent_energy() {
    let bend = IntrinsicRestBend::from_reviewed_rest(REST, B, DOMAIN).unwrap();
    assert!(bend.rest_angle_rad() > 0.1);
    let at_rest = bend.evaluate(REST).unwrap();
    assert_eq!(at_rest.energy_j, 0.);
    assert_eq!(at_rest.gradient_n, [[0.; 3]; 3]);
    let evaluated = bend.evaluate(DEFORMED).unwrap();
    assert!(evaluated.energy_j > 0.);
    close(
        evaluated.energy_j,
        energy_reference(REST, DEFORMED, B),
        1e-15,
        1e-12,
    );
    close(bend.rest_angle_rad(), angle(REST), 1e-15, 1e-12);
    close(
        bend.effective_stiffness_j(),
        B / (0.5 * bend.rest_lengths_m().iter().sum::<f64>()),
        1e-15,
        1e-12,
    );
    let h = 1e-7;
    // All nine coordinates, independent central differences of scalar energy.
    for j in 0..3 {
        for k in 0..3 {
            let mut plus = DEFORMED;
            let mut minus = DEFORMED;
            plus[j][k] += h;
            minus[j][k] -= h;
            let numeric =
                (energy_reference(REST, plus, B) - energy_reference(REST, minus, B)) / (2. * h);
            close(evaluated.gradient_n[j][k], numeric, 1e-8, 2e-7);
        }
    }
}

fn rotate(v: V) -> V {
    // Independently compose two proper orthogonal rotations, no fit.
    let (sx, cx) = (-0.41f64).sin_cos();
    let (sz, cz) = (0.63f64).sin_cos();
    let w = [v[0], cx * v[1] - sx * v[2], sx * v[1] + cx * v[2]];
    [cz * w[0] - sz * w[1], sz * w[0] + cz * w[1], w[2]]
}
fn rigid(v: V) -> V {
    let r = rotate(v);
    [r[0] + 3.1, r[1] - 2.4, r[2] + 1.2]
}
#[test]
fn objective_energy_gradient_covariance_force_and_torque_balance() {
    let bend = IntrinsicRestBend::from_reviewed_rest(REST, B, DOMAIN).unwrap();
    let original = bend.evaluate(DEFORMED).unwrap();
    let moved = bend.evaluate(DEFORMED.map(rigid)).unwrap();
    let requalified = IntrinsicRestBend::from_reviewed_rest(REST.map(rigid), B, DOMAIN).unwrap();
    let moved2 = requalified.evaluate(DEFORMED.map(rigid)).unwrap();
    close(moved.energy_j, original.energy_j, 1e-14, 1e-12);
    close(moved2.energy_j, original.energy_j, 1e-14, 1e-12);
    for j in 0..3 {
        let expected = rotate(original.gradient_n[j]);
        for (k, &target) in expected.iter().enumerate() {
            close(moved.gradient_n[j][k], target, 1e-12, 1e-12);
            close(moved2.gradient_n[j][k], target, 1e-12, 1e-12);
        }
    }
    let rigid_rest = bend.evaluate(REST.map(rigid)).unwrap();
    assert!(rigid_rest.energy_j < 1e-26);
    assert!(rigid_rest
        .gradient_n
        .iter()
        .flatten()
        .all(|v| v.abs() < 1e-12));
    let f: [f64; 3] = std::array::from_fn(|k| original.gradient_n.iter().map(|g| g[k]).sum());
    assert!(norm(f) < 1e-12);
    let torque_terms: Vec<_> = DEFORMED
        .iter()
        .zip(original.gradient_n)
        .map(|(&x, g)| cross(sub(x, DEFORMED[1]), g))
        .collect();
    let torque: [f64; 3] = std::array::from_fn(|k| torque_terms.iter().map(|g| g[k]).sum());
    assert!(norm(torque) < 1e-12);
    // Current uniform scale changes neither angle nor bending energy;
    // gradient scales inversely. Stretch remains a separate energy.
    let scaled = bend.evaluate(DEFORMED.map(|p| p.map(|v| v * 2.))).unwrap();
    close(scaled.energy_j, original.energy_j, 1e-14, 1e-12);
    for (a, b) in scaled
        .gradient_n
        .iter()
        .flatten()
        .zip(original.gradient_n.iter().flatten())
    {
        close(*a, 0.5 * *b, 1e-12, 1e-12);
    }
}

#[test]
fn angle_only_rest_does_not_claim_director_twist_or_bend_plane_lock() {
    let h = 3f64.sqrt() / 2.;
    let rest = [[0., 0., 0.], [1., 0., 0.], [1.5, h, 0.]];
    let same_turn_other_plane = [[0., 0., 0.], [1., 0., 0.], [1.5, 0., h]];
    let b = IntrinsicRestBend::from_reviewed_rest(rest, B, DOMAIN).unwrap();
    let e = b.evaluate(same_turn_other_plane).unwrap();
    assert_eq!(e.energy_j, 0.);
    assert_eq!(e.gradient_n, [[0.; 3]; 3]);
}

#[test]
fn straight_rest_limiting_gradient_and_singular_curved_turn_refusal() {
    use IntrinsicBendError::*;
    let d = IntrinsicBendDomain {
        minimum_turn_sine: 1e-4,
        ..DOMAIN
    };
    let straight = [[0., 0., 0.], [1., 0., 0.], [2., 0., 0.]];
    let b = IntrinsicRestBend::from_reviewed_rest(straight, B, d).unwrap();
    assert_eq!(b.evaluate(straight).unwrap().gradient_n, [[0.; 3]; 3]);
    let eps = 1e-10f64;
    let near = [[0., 0., 0.], [1., 0., 0.], [2., eps, 0.]];
    let e = b.evaluate(near).unwrap();
    let theta = eps.atan2(1.);
    close(e.energy_j, 0.5 * B * theta * theta, 1e-33, 1e-12);
    // dE/dy2 for atan2(y2,1) and L*=1.
    close(
        e.gradient_n[2][1],
        B * theta / (1. + eps * eps),
        1e-24,
        1e-12,
    );
    let curved = IntrinsicRestBend::from_reviewed_rest(REST, B, d).unwrap();
    assert_eq!(curved.evaluate(straight), Err(SingularTurn));
    assert_eq!(curved.evaluate(near), Err(SingularTurn));
    let folded = [[0., 0., 0.], [1., 0., 0.], [0., 0., 0.]];
    assert_eq!(curved.evaluate(folded), Err(SingularTurn));
    assert_eq!(b.evaluate(folded), Err(SingularTurn));
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(folded, B, d),
        Err(SingularTurn)
    );
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(near, B, d),
        Err(SingularTurn)
    );
}

#[test]
fn invalid_domain_material_and_geometry_refuse() {
    use IntrinsicBendError::*;
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(REST, 0., DOMAIN),
        Err(InvalidMaterial)
    );
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(REST, f64::INFINITY, DOMAIN),
        Err(InvalidMaterial)
    );
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(
            REST,
            B,
            IntrinsicBendDomain {
                minimum_turn_sine: 0.,
                ..DOMAIN
            }
        ),
        Err(InvalidDomain)
    );
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(
            REST,
            B,
            IntrinsicBendDomain {
                minimum_segment_m: f64::NAN,
                ..DOMAIN
            }
        ),
        Err(InvalidDomain)
    );
    let mut bad = REST;
    bad[1] = bad[0];
    assert_eq!(
        IntrinsicRestBend::from_reviewed_rest(bad, B, DOMAIN),
        Err(DegenerateSegment { segment: 0 })
    );
    let b = IntrinsicRestBend::from_reviewed_rest(REST, B, DOMAIN).unwrap();
    assert_eq!(b.evaluate(bad), Err(DegenerateSegment { segment: 0 }));
    bad = REST;
    bad[2][0] = f64::NAN;
    assert_eq!(b.evaluate(bad), Err(NonfinitePoint));
}
