use m2m_scene::*;

fn id(i: u32) -> NodeId {
    NodeId::new(i)
}
fn tree(locals: [Affine64; 3]) -> Scene {
    Scene {
        roots: vec![RootSet {
            name: "root".into(),
            roots: vec![id(0)],
        }],
        nodes: locals
            .into_iter()
            .enumerate()
            .map(|(i, local)| Node {
                name: "Duplicate display name".into(),
                source_id: None,
                parent: i.checked_sub(1).map(|p| id(p as u32)),
                local,
                instance: None,
            })
            .collect(),
        ..Scene::default()
    }
}
fn validate(scene: Scene) -> ValidatedScene {
    scene.validate(&Limits::default()).unwrap()
}
fn assert_close(a: Affine64, b: Affine64) {
    assert!(a.max_abs_difference(b) < 1e-8, "{a:?} != {b:?}");
}
#[test]
fn actual_three_oracle_uniform_nonuniform_and_nine_rigs() {
    let source = include_str!("fixtures/skeleton-translation-oracle.txt");
    let mut count = 0;
    for line in source.lines() {
        let mut fields = line.split_whitespace();
        let rig = fields.next().unwrap();
        let mut nums = fields.map(|s| s.parse::<f64>().unwrap());
        fn matrix(it: &mut impl Iterator<Item = f64>) -> Affine64 {
            Affine64(std::array::from_fn(|_| it.next().unwrap()))
        }
        let parent = matrix(&mut nums);
        let selected = matrix(&mut nums);
        let child = matrix(&mut nums);
        let target = std::array::from_fn(|_| nums.next().unwrap());
        let expected_selected = matrix(&mut nums);
        let expected_child = matrix(&mut nums);
        let expected_child_world = matrix(&mut nums);
        assert_eq!(nums.next(), None);
        let mut input = tree([parent, selected, child]);
        input.nodes.push(Node {
            name: "descendant".into(),
            source_id: None,
            parent: Some(id(2)),
            local: Affine64::translation([0.1, 0.2, 0.3]),
            instance: None,
        });
        let original = validate(input.clone());
        let planned = plan_bone_translation(
            &original,
            &[id(1), id(2), id(3)],
            id(1),
            TranslationTarget::World(target),
            true,
        )
        .unwrap_or_else(|e| panic!("{rig}: {e:?}"));
        assert_eq!(planned.len(), 2, "{rig}");
        assert_eq!(planned[0].before, selected);
        assert_eq!(planned[1].before, child);
        assert_eq!(original.scene().nodes[1].local, selected);
        assert_eq!(original.scene().nodes[2].local, child);
        assert_close(planned[0].after, expected_selected);
        assert_close(planned[1].after, expected_child);
        for e in planned {
            input.nodes[e.id.index()].local = e.after;
        }
        let updated = validate(input);
        assert_close(updated.world(id(2)).unwrap(), expected_child_world);
        assert_close(
            updated.world(id(3)).unwrap(),
            original.world(id(3)).unwrap(),
        );
        count += 1;
    }
    assert_eq!(count, 11);
}
#[test]
fn dependent_and_nonbone_children_follow_but_independent_pins_direct_bones() {
    let mut input = tree([Affine64::IDENTITY; 3]);
    input.nodes.push(Node {
        name: "nonbone".into(),
        source_id: None,
        parent: Some(id(1)),
        local: Affine64::IDENTITY,
        instance: None,
    });
    let original = validate(input.clone());
    for independent in [false, true] {
        let plan = plan_bone_translation(
            &original,
            &[id(1), id(2)],
            id(1),
            TranslationTarget::Local([2., 3., 4.]),
            independent,
        )
        .unwrap();
        assert_eq!(plan.len(), if independent { 2 } else { 1 });
        let mut next = input.clone();
        for e in plan {
            next.nodes[e.id.index()].local = e.after;
        }
        let next = validate(next);
        assert_eq!(
            next.world(id(3)).unwrap(),
            Affine64::translation([2., 3., 4.])
        );
        assert_eq!(
            next.world(id(2)).unwrap(),
            if independent {
                Affine64::IDENTITY
            } else {
                Affine64::translation([2., 3., 4.])
            }
        );
    }
}
#[test]
fn refuses_invalid_identity_nonfinite_and_singular_without_mutation() {
    use SkeletonEditError::*;
    let scene = validate(tree([Affine64::IDENTITY; 3]));
    let valid = TranslationTarget::World([1., 2., 3.]);
    assert_eq!(
        plan_bone_translation(&scene, &[id(1), id(1)], id(1), valid, true),
        Err(DuplicateBone(id(1)))
    );
    assert_eq!(
        plan_bone_translation(&scene, &[id(1), id(9)], id(1), valid, true),
        Err(UnknownBone(id(9)))
    );
    assert_eq!(
        plan_bone_translation(&scene, &[id(1)], id(2), valid, true),
        Err(NotEditableBone(id(2)))
    );
    assert_eq!(
        plan_bone_translation(
            &scene,
            &[id(1)],
            id(1),
            TranslationTarget::Local([f64::NAN, 0., 0.]),
            true
        ),
        Err(NonFiniteTransform(id(1)))
    );
    let mut singular = Affine64::IDENTITY;
    singular.0[0] = 0.;
    for index in [0, 1] {
        let mut locals = [Affine64::IDENTITY; 3];
        locals[index] = singular;
        let scene = validate(tree(locals));
        assert_eq!(
            plan_bone_translation(&scene, &[id(1), id(2)], id(1), valid, true),
            Err(SingularTransform(id(index as u32)))
        );
        assert_eq!(scene.scene().nodes[index].local, singular);
    }
    assert_eq!(scene.scene().nodes[1].local, Affine64::IDENTITY);
}

#[test]
fn exact_trs_accepts_uniform_and_representable_nonuniform_with_signed_scale() {
    let theta: f64 = 0.63;
    for rotation in [
        [0., 0., (theta / 2.).sin(), (theta / 2.).cos()],
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
    ] {
        let local = RepresentableTrs {
            translation: [1., 2., 3.],
            rotation,
            scale: [-2., 3., 1.],
        };
        for parent in [
            Affine64::IDENTITY,
            RepresentableTrs {
                translation: [2., 4., 6.],
                rotation: [0., 0., 0., 1.],
                scale: [2., 1., 3.],
            }
            .affine(),
        ] {
            let requested = parent.compose(local.affine());
            let accepted = local_trs_for_world(parent, requested, local.scale).unwrap();
            assert_eq!(accepted.scale, local.scale);
            assert_close(accepted.affine(), local.affine());
            assert_close(parent.compose(accepted.affine()), requested);
        }
    }
}
#[test]
fn exact_trs_gate_refuses_nonuniform_reaim_shear_scale_changes_and_ambiguous_sign() {
    use TrsPreflightError::*;
    let nonuniform = RepresentableTrs {
        translation: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [2., 1., 3.],
    }
    .affine();
    let theta: f64 = 0.4;
    let desired = RepresentableTrs {
        translation: [1., 2., 3.],
        rotation: [0., 0., (theta / 2.).sin(), (theta / 2.).cos()],
        scale: [2., 1., 3.],
    }
    .affine();
    assert_eq!(
        local_trs_for_world(nonuniform, desired, [1.; 3]),
        Err(Unrepresentable)
    );
    assert_eq!(
        local_trs_for_world(Affine64::IDENTITY, Affine64::IDENTITY, [2., 1., 1.]),
        Err(Unrepresentable)
    );
    assert_eq!(
        local_trs_for_world(Affine64::IDENTITY, Affine64::IDENTITY, [-1., 1., 1.]),
        Err(Unrepresentable)
    );
    let mut shear = Affine64::IDENTITY;
    shear.0[3] = 1e-10;
    assert_eq!(
        local_trs_for_world(Affine64::IDENTITY, shear, [1.; 3]),
        Err(Unrepresentable)
    );
    let tiny = RepresentableTrs {
        translation: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [1e-20; 3],
    }
    .affine();
    let mut tiny_shear = tiny;
    tiny_shear.0[3] = 1e-30;
    assert_eq!(
        local_trs_for_world(Affine64::IDENTITY, tiny_shear, [1e-20; 3]),
        Err(Unrepresentable)
    );
    let mut singular = Affine64::IDENTITY;
    singular.0[0] = 0.;
    assert_eq!(
        local_trs_for_world(singular, Affine64::IDENTITY, [1.; 3]),
        Err(Singular)
    );
    assert_eq!(
        local_trs_for_world(Affine64::IDENTITY, Affine64::IDENTITY, [0., 1., 1.]),
        Err(Singular)
    );
    assert_eq!(
        local_trs_for_world(Affine64::IDENTITY, Affine64([f64::NAN; 12]), [1.; 3]),
        Err(NonFinite)
    );
}

#[test]
fn actual_three_finalization_trs_gate_agrees_on_every_intermediate_attempt() {
    let source = include_str!("fixtures/skeleton-finalization-trs.txt");
    let mut count = 0;
    let mut refused = 0;
    for line in source.lines() {
        let mut fields = line.split_whitespace();
        let id = fields.next().unwrap();
        let accepted = fields.next().unwrap() == "1";
        let mut nums = fields.map(|s| s.parse::<f64>().unwrap());
        let parent = Affine64(std::array::from_fn(|_| nums.next().unwrap()));
        let requested = Affine64(std::array::from_fn(|_| nums.next().unwrap()));
        let scale = std::array::from_fn(|_| nums.next().unwrap());
        assert_eq!(nums.next(), None);
        let result = local_trs_for_world(parent, requested, scale);
        assert_eq!(result.is_ok(), accepted, "{id}: {result:?}");
        if let Ok(trs) = result {
            assert_close(parent.compose(trs.affine()), requested);
        } else {
            refused += 1;
        }
        count += 1;
    }
    assert_eq!(count, 61);
    assert_eq!(refused, 11);
}
