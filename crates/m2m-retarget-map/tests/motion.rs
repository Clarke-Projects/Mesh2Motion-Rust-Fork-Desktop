use m2m_retarget_map::motion::*;
use serde::Deserialize;
#[derive(Deserialize)]
struct Rotation {
    name: String,
    #[serde(flatten)]
    request: JointRotationRequest,
    expected: Quat,
    #[serde(rename = "tsParent")]
    ts_parent: Affine,
}
#[derive(Deserialize)]
struct Translation {
    name: String,
    #[serde(flatten)]
    request: PelvisRequest,
    expected: Vec3,
    #[serde(rename = "tsParent")]
    ts_parent: Affine,
}
#[derive(Deserialize)]
struct Inversion {
    scale: Vec3,
    affine: Affine,
    world: Vec3,
    #[serde(rename = "actualTs")]
    actual_ts: Vec<Option<f64>>,
    #[serde(rename = "independentLocal")]
    independent_local: Option<Vec3>,
}
#[derive(Deserialize)]
struct Oracle {
    rotations: Vec<Rotation>,
    translations: Vec<Translation>,
    inversion: Vec<Inversion>,
}
fn oracle() -> Oracle {
    serde_json::from_str(include_str!("fixtures/motion-oracle.json")).unwrap()
}
fn max_diff(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max)
}
fn q_error(a: Quat, b: Quat) -> f64 {
    max_diff(&a, &b).min(max_diff(&a, &b.map(|x| -x)))
}
#[test]
fn actual_ts_real_clip_single_joint_and_pelvis_samples() {
    let o = oracle();
    let mut max_q = 0f64;
    let mut max_p = 0f64;
    let mut accepted = 0;
    let mut ambiguous = 0;
    for r in &o.rotations {
        assert!(
            max_diff(&r.request.target_parent, &r.ts_parent) < 1e-6,
            "actual parent vs TS pose: {}",
            r.name
        );
        let s = r.request.source_id;
        let t = r.request.target_id;
        let b = MotionBindings::new(&[s], &[t], &[(s, t)]).unwrap();
        match retarget_joint(&b, &r.request) {
            Ok(q) => {
                let diff = q_error(q, r.expected);
                assert!(
                    diff < 1e-4,
                    "{} {:?} vs {:?} error {}",
                    r.name,
                    q,
                    r.expected,
                    diff
                );
                max_q = max_q.max(diff);
                accepted += 1
            }
            Err(MotionError::AmbiguousAntiparallelSwing) => {
                ambiguous += 1;
                println!("explicit antiparallel refusal {}", r.name)
            }
            Err(e) => panic!("{} {e:?}", r.name),
        }
    }
    for r in &o.translations {
        assert!(
            max_diff(&r.request.target_parent, &r.ts_parent) < 1e-6,
            "actual parent vs TS pose: {}",
            r.name
        );
        let s = r.request.source_id;
        let t = r.request.target_id;
        let b = MotionBindings::new(&[s], &[t], &[(s, t)]).unwrap();
        let p = retarget_pelvis(&b, &r.request).unwrap_or_else(|e| panic!("{} {e:?}", r.name));
        let diff = max_diff(&p, &r.expected);
        assert!(
            diff < 1e-6,
            "{} {:?} vs {:?} error {}",
            r.name,
            p,
            r.expected,
            diff
        );
        max_p = max_p.max(diff)
    }
    assert!(accepted >= 24);
    assert_eq!(accepted + ambiguous, o.rotations.len());
    println!("{accepted} real rotation samples max component {max_q:.8}; {ambiguous} ambiguous refusal; {} real pelvis samples max component {max_p:.8}",o.translations.len());
}
#[test]
fn analytical_rotated_scaled_parent_and_ts_nonuniform_defect() {
    let o = oracle();
    let good = &o.inversion[0];
    let p = Similarity::from_affine(good.affine)
        .unwrap()
        .to_local_position(good.world)
        .unwrap();
    assert!(max_diff(&p, &good.independent_local.unwrap()) < 1e-12);
    assert!(
        max_diff(
            &p,
            &good
                .actual_ts
                .iter()
                .map(|v| v.unwrap())
                .collect::<Vec<_>>()
        ) < 1e-12
    );
    let bad = &o.inversion[1];
    assert_eq!(bad.scale, [2., 3., 4.]);
    let expected = bad.independent_local.unwrap();
    let actual = bad.actual_ts.iter().map(|v| v.unwrap()).collect::<Vec<_>>();
    assert!(
        max_diff(&expected, &actual) > 0.9,
        "actual TS inverse math defect"
    );
    assert!(matches!(
        Similarity::from_affine(bad.affine),
        Err(MotionError::NonUniformScale)
    ));
    assert!(matches!(
        Similarity::from_affine(o.inversion[2].affine),
        Err(MotionError::Reflection)
    ));
    assert!(matches!(
        Similarity::from_affine(o.inversion[3].affine),
        Err(MotionError::Singular)
    ));
}
#[test]
fn exact_pair_and_singular_unavailable_semantics_refused() {
    let mut req = oracle().rotations.remove(0).request;
    let s = req.source_id;
    let t = req.target_id;
    assert!(matches!(
        MotionBindings::new(&[s, s], &[t], &[(s, t)]),
        Err(MotionError::DuplicateSourceId)
    ));
    assert!(matches!(
        MotionBindings::new(&[s], &[t, t], &[(s, t)]),
        Err(MotionError::DuplicateTargetId)
    ));
    assert!(matches!(
        MotionBindings::new(&[s], &[t], &[(s, t), (s, t)]),
        Err(MotionError::DuplicateSourceBinding)
    ));
    let b = MotionBindings::new(&[s], &[t], &[(s, t)]).unwrap();
    req.target_id += 1000;
    assert_eq!(retarget_joint(&b, &req), Err(MotionError::UnknownTargetId));
    req.target_id = t;
    req.source_swing = [0., 0., 0.];
    assert_eq!(retarget_joint(&b, &req), Err(MotionError::InvalidAxes));
    let mut shear = [1., 0., 0., 0.25, 1., 0., 0., 0., 1., 0., 0., 0.];
    shear[3] = 0.5;
    shear[4] = (0.75f64).sqrt();
    assert!(matches!(
        Similarity::from_affine(shear),
        Err(MotionError::Sheared)
    ));
    let mut p = oracle().translations.remove(0).request;
    let b = MotionBindings::new(
        &[p.source_id],
        &[p.target_id],
        &[(p.source_id, p.target_id)],
    )
    .unwrap();
    p.source_scalar = 0.;
    assert_eq!(retarget_pelvis(&b, &p), Err(MotionError::InvalidHipHeight));
    p.source_scalar = 1e9;
    assert_eq!(
        retarget_pelvis(&b, &p),
        Err(MotionError::InconsistentRestEvidence)
    );
}
#[test]
fn analytic_single_joint_and_pelvis_under_rotated_uniform_parent() {
    let b = MotionBindings::new(&[1], &[2], &[(1, 2)]).unwrap();
    // Source Z+90, target parent X+90 and uniform scale 2, neutral local Y+90.
    // Exact world frame aligns X/Y axes; target local expected inverse(X90)*Z90.
    let mut r = JointRotationRequest {
        source_id: 1,
        target_id: 2,
        source_world: [0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.],
        target_parent: [2., 0., 0., 0., 0., 2., 0., -2., 0., 3., 1., 0.],
        target_rest: [0., 0., -1., 0., 1., 0., 1., 0., 0., 0., 1., 0.],
        source_swing: [1., 0., 0.],
        source_twist: [0., 1., 0.],
        target_swing: [1., 0., 0.],
        target_twist: [0., 1., 0.],
    };
    let q = retarget_joint(&b, &r).unwrap();
    assert!(q_error(q, [-0.5, 0.5, 0.5, 0.5]) < 1e-12, "{q:?}");
    r.source_world = [-1., 0., 0., 0., -1., 0., 0., 0., 1., 0., 0., 0.];
    r.target_parent = [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];
    r.target_rest = r.target_parent;
    assert_eq!(
        retarget_joint(&b, &r),
        Err(MotionError::AmbiguousAntiparallelSwing)
    );
    let p = PelvisRequest {
        source_id: 1,
        target_id: 2,
        source_animated: [2., 1., 1.],
        source_rest_actual: [1., 0., 0., 0., 1., 0., 0., 0., 1., 1., 1., 1.],
        source_rest: [1., 1., 1.],
        source_scalar: 1.,
        target_scalar: 2.,
        target_rest_local: [1., 2., 3.],
        target_rest_actual: [1., 0., 0., 0., 1., 0., 0., 0., 1., 3., 2., 1.],
        target_rest_parent_actual: [1., 0., 0., 0., 1., 0., 0., 0., 1., 2., 0., -2.],
        target_parent: [0., 2., 0., -2., 0., 0., 0., 0., 2., 3., -2., 1.],
    };
    // World X delta scales by two; inverse parent rotates it to local -Y, scale 1/2.
    let pos = retarget_pelvis(&b, &p).unwrap();
    assert!(max_diff(&pos, &[1., 1., 3.]) < 1e-12, "{pos:?}");
    let mut invalid = p.clone();
    invalid.target_rest_local[0] += 1.;
    assert_eq!(
        retarget_pelvis(&b, &invalid),
        Err(MotionError::InconsistentRestEvidence)
    );
}
