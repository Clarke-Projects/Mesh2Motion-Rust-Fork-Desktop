use m2m_fbx_scene::animation_graph::project_known_animation;
use m2m_fbx_scene::node_graph::{GraphError, KnownGraphFixture, ModelKind};
use m2m_fbx_scene::skin_weights::project_known_weights;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{self as raw, SourceId};
use std::collections::BTreeSet;

#[test]
fn exact_all_tracks_including_equal_value_curves_and_explicit_raw_interpolation() {
    let f = KnownGraphFixture::Animated;
    let p = project_known_animation(f, f.bytes()).unwrap();
    assert!(!p.full_scene_supported() && !p.generic_animation_supported());
    let [stack] = p.stacks() else {
        panic!("exact one stack")
    };
    assert_eq!((stack.raw.id, stack.raw.layer), (621861647, 912610708));
    assert_eq!(
        (stack.authored_local_start, stack.authored_reference_start),
        (None, None)
    );
    assert_eq!(stack.raw.local_stop.1, 13_855_847_400);
    assert_eq!(stack.raw.reference_stop.1, 13_855_847_400);
    assert_eq!((stack.codec_time_begin, stack.codec_time_end), (0., 0.3));
    assert_eq!(stack.tracks.len(), 9);
    let mut ids = BTreeSet::new();
    let mut count = 0;
    let mut equal = 0;
    for t in &stack.tracks {
        assert!(ids.insert((t.raw.target, t.raw.property)));
        let node = p
            .graph()
            .nodes()
            .iter()
            .find(|n| n.source == SourceId(t.raw.target))
            .unwrap();
        assert_eq!(node.effective_index, t.target_effective_index);
        assert!(matches!(node.kind, ModelKind::Limb | ModelKind::Null));
        assert_eq!(t.codec_default_bits, t.raw.default_bits);
        assert_eq!(t.curves.len(), 3);
        for c in &t.curves {
            count += c.codec_keys.len();
            assert_eq!(c.raw.flags, [0x6104]);
            assert_eq!(c.raw.refs, [c.codec_keys.len() as u32]);
            assert!(c
                .codec_keys
                .iter()
                .all(|k| k.interpolation == fbx_rs::Interpolation::Linear));
            if c.raw.value_bits.windows(2).all(|p| p[0] == p[1]) {
                equal += 1;
                // Two authored endpoint keys, not a collapsed or inferred STEP channel.
                assert_eq!(c.raw.ticks, [0, 13_855_847_400]);
            } else {
                assert_eq!(c.raw.id, 555709247);
                assert_eq!(t.raw.target, 423223171);
                assert_eq!(t.raw.property, b"Lcl Rotation");
                assert_eq!(c.raw.ticks.len(), 10);
            }
        }
    }
    assert_eq!(count, 62);
    assert_eq!(equal, 26);
    for id in [423223171, 534640731, 280898689] {
        for prop in [
            b"Lcl Translation".as_slice(),
            b"Lcl Rotation",
            b"Lcl Scaling",
        ] {
            assert!(ids.contains(&(id, prop)));
        }
    }
}

#[test]
fn actual_animated_source_pose_at_exact_stack_begin_middle_end_matches_independent_blender_world_points(
) {
    let f = KnownGraphFixture::Animated;
    let p = project_known_animation(f, f.bytes()).unwrap();
    let w = project_known_weights(f, f.bytes()).unwrap();
    let stack = &p.stacks()[0];
    let d = raw::acquire(f.bytes()).unwrap();
    assert_eq!(
        d.scene.animation_stacks()[stack.effective_stack_index].source_id,
        stack.raw.id
    );
    let skin = &w.skin_graph().skins()[0];
    let weights = &w.weights()[0];
    assert_eq!(skin.source, SourceId(921109595));
    for (u, expected) in [
        (0., [[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]]),
        (
            0.5,
            [[3., 3., 1.], [2.292893, 3.707107, 1.], [3.5, 4.207107, 1.]],
        ),
        (1., [[3., 3., 1.], [2., 3., 1.], [3., 4., 1.]]),
    ] {
        let t = stack.codec_time_begin + u * (stack.codec_time_end - stack.codec_time_begin);
        let ev = d
            .scene
            .evaluate(Some(stack.effective_stack_index), t)
            .unwrap();
        for row in &weights.control_points {
            let mut observed = [0.; 3];
            for w in &row.influences {
                let c = &skin.clusters[w.cluster_slot];
                assert_eq!(
                    (c.source, c.target_source),
                    (w.cluster_source, w.target_source)
                );
                let point = ev.skin_matrices[c.effective_index]
                    .transform_point(row.codec_effective_position);
                for k in 0..3 {
                    observed[k] += point[k] * f64::from_bits(w.weight_bits);
                }
            }
            let [x, y, z] = observed;
            let blender = [x, -z, y]; // exact known source fixture basis
            assert!(
                blender
                    .iter()
                    .zip(expected[row.source_control_point])
                    .all(|(a, b)| (a - b).abs() < 1e-4),
                "{blender:?} vs {:?}",
                expected[row.source_control_point]
            );
        }
    }
}

#[test]
fn static_fixtures_have_no_animation_and_modified_or_wrong_source_refuses() {
    for f in [
        KnownGraphFixture::Transformed,
        KnownGraphFixture::Instanced,
        KnownGraphFixture::Bind,
    ] {
        assert!(project_known_animation(f, f.bytes())
            .unwrap()
            .stacks()
            .is_empty());
    }
    let f = KnownGraphFixture::Animated;
    assert!(matches!(
        project_known_animation(f, KnownGraphFixture::Bind.bytes()),
        Err(GraphError::UnapprovedBytes)
    ));
    assert!(matches!(
        project_known_animation(f, &f.bytes()[..f.bytes().len() - 1]),
        Err(GraphError::UnapprovedBytes)
    ));
}
