use m2m_remix::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    rig: RigBinding,
    upper_root: String,
    fixtures: Vec<Fixture>,
}
#[derive(Deserialize)]
struct Fixture {
    name: String,
    fps: f64,
    upper: SourceClip,
    lower: SourceClip,
    expected: Expected,
}
#[derive(Deserialize)]
struct Expected {
    duration: f64,
    frame_times: Vec<f32>,
    tracks: Vec<Track>,
}

fn oracle() -> Oracle {
    serde_json::from_str(include_str!("fixtures/three-remix.json")).unwrap()
}

fn run(f: &Fixture, o: &Oracle) -> Result<SampledRemix, RemixError> {
    compose(&f.upper, &f.lower, &o.rig, &o.upper_root, f.fps)
}

#[test]
fn actual_three_composer_tracks_and_frame_times_match() {
    let o = oracle();
    for f in &o.fixtures {
        let actual = run(f, &o).unwrap();
        assert_eq!(actual.duration, f.expected.duration, "{}", f.name);
        assert_eq!(actual.frame_times, f.expected.frame_times, "{}", f.name);
        assert_eq!(actual.tracks.len(), f.expected.tracks.len(), "{}", f.name);
        for (a, b) in actual.tracks.iter().zip(&f.expected.tracks) {
            assert_eq!(a.bone_id, b.bone_id);
            assert_eq!(a.property, b.property);
            assert_eq!(a.mode, b.mode);
            assert_eq!(a.times, b.times);
            assert_eq!(a.values.len(), b.values.len());
            for (i, (x, y)) in a.values.iter().zip(&b.values).enumerate() {
                assert!(
                    (x - y).abs() <= 2e-6,
                    "{} {} {:?} value {}: {} != {}",
                    f.name,
                    a.bone_id,
                    a.property,
                    i,
                    x,
                    y
                );
            }
            // First and endpoint match exact stored Float32 bytes, not just tolerance.
            let stride = if a.property == Property::Quaternion {
                4
            } else {
                3
            };
            assert_eq!(&a.values[..stride], &b.values[..stride]);
            assert_eq!(
                &a.values[a.values.len() - stride..],
                &b.values[b.values.len() - stride..]
            );
        }
    }
}

#[test]
fn partition_uses_ids_and_parent_graph_even_when_display_names_duplicate() {
    let mut o = oracle();
    for bone in &mut o.rig.bones {
        bone.display_name = "same".into();
    }
    let actual = upper_partition(&o.rig, &o.upper_root).unwrap();
    assert_eq!(
        actual,
        std::collections::HashSet::from(["human:bone:002", "human:bone:003"])
    );
    assert_eq!(
        upper_partition(&o.rig, "same"),
        Err(RemixError::UnknownUpperRoot)
    );
    assert_eq!(
        upper_partition(&o.rig, "human:bone:000"),
        Err(RemixError::UpperRootIsSkeletonRoot)
    );
    o.rig.bones[0].parent_id = Some(o.rig.bones[2].id.clone());
    assert_eq!(
        upper_partition(&o.rig, &o.upper_root),
        Err(RemixError::InvalidRig)
    );
}

#[test]
fn source_identity_and_rig_rest_must_match_exactly() {
    let mut o = oracle();
    let mut f = o.fixtures.remove(0);
    f.upper.rig.rest[2].position[0] = 0.1;
    assert_eq!(run(&f, &o), Err(RemixError::RigMismatch));
    f.upper.rig = o.rig.clone();
    f.lower.rig.fingerprint = "b".repeat(64);
    assert_eq!(run(&f, &o), Err(RemixError::RigMismatch));
}

#[test]
fn source_track_refusals_include_even_unselected_invalid_tracks() {
    let o = oracle();
    let source = || oracle().fixtures.remove(0);
    let mut f = source();
    f.upper.tracks[0].mode = TrackMode::Mixed;
    assert!(matches!(
        run(&f, &o),
        Err(RemixError::UnsupportedInterpolation(..))
    ));
    let mut f = source();
    f.upper.tracks[2].bone_id = "human:bone:999".into();
    assert!(matches!(run(&f, &o), Err(RemixError::UnknownBone(..))));
    let mut f = source();
    f.upper.tracks.push(f.upper.tracks[0].clone());
    assert!(matches!(run(&f, &o), Err(RemixError::DuplicateTrack(..))));
    let mut f = source();
    f.upper.tracks[0].property = Property::Unsupported;
    assert!(matches!(
        run(&f, &o),
        Err(RemixError::UnsupportedProperty(..))
    ));
    let mut f = source();
    f.upper.tracks[1].values[..4].fill(0.0);
    assert!(matches!(run(&f, &o), Err(RemixError::InvalidTrack(..))));
    let mut f = source();
    f.lower.tracks[0].times[1] = 0.0;
    assert!(matches!(run(&f, &o), Err(RemixError::InvalidTrack(..))));
}

#[test]
fn schedule_refuses_invalid_or_unrepresentable_and_dedups_fractional_end() {
    assert_eq!(frame_times(0.0, 10.0).unwrap(), vec![0.0]);
    assert_eq!(frame_times(1.0 + f64::EPSILON, 10.0).unwrap().len(), 11);
    assert_eq!(frame_times(0.04, 10.0).unwrap(), vec![0.0, 0.04]);
    assert_eq!(
        frame_times(1e-50, 10.0),
        Err(RemixError::UnrepresentableDuration)
    );
    assert_eq!(frame_times(-1.0, 10.0), Err(RemixError::InvalidDuration));
    assert_eq!(
        frame_times(f64::NAN, 10.0),
        Err(RemixError::InvalidDuration)
    );
    assert_eq!(frame_times(1.0, 0.0), Err(RemixError::InvalidFrameRate));
    assert_eq!(
        frame_times(1.0, f64::INFINITY),
        Err(RemixError::InvalidFrameRate)
    );
    assert_eq!(frame_times(1e8, 24.0), Err(RemixError::FrameLimit));
}

#[test]
fn output_allocation_budget_checked_before_any_track_samples() {
    let mut o = oracle();
    let f = o.fixtures.first_mut().unwrap();
    f.upper.duration = 1_000_000.0;
    f.lower.duration = 1_000_000.0;
    // 4 selected tracks with 3-4 values per frame plus duplicated times > 16M.
    assert_eq!(
        compose(&f.upper, &f.lower, &o.rig, &o.upper_root, 1.0),
        Err(RemixError::SampleLimit)
    );
}

#[derive(Deserialize)]
struct UprightOracle {
    upright_fixtures: Vec<UprightFixture>,
}
#[derive(Deserialize)]
struct UprightFixture {
    name: String,
    fps: f64,
    upper_root: String,
    chain: Vec<String>,
    upper: SourceClip,
    lower: SourceClip,
    expected: Expected,
}
fn upright_oracle() -> UprightOracle {
    serde_json::from_str(include_str!("fixtures/three-remix.json")).unwrap()
}

#[test]
fn actual_three_upright_parent_compensation_matches_with_missing_rest_and_root_exclusion() {
    for f in upright_oracle().upright_fixtures {
        let rig = &f.upper.rig;
        assert_eq!(upright_parent_chain(rig, &f.upper_root).unwrap(), f.chain);
        let actual = compose_upright(&f.upper, &f.lower, rig, &f.upper_root, f.fps).unwrap();
        assert_eq!(actual.duration, f.expected.duration, "{}", f.name);
        assert_eq!(actual.frame_times, f.expected.frame_times, "{}", f.name);
        assert_eq!(actual.tracks.len(), f.expected.tracks.len(), "{}", f.name);
        for (a, b) in actual.tracks.iter().zip(&f.expected.tracks) {
            assert_eq!(a.bone_id, b.bone_id);
            assert_eq!(a.property, b.property);
            assert_eq!(a.mode, b.mode);
            assert_eq!(a.times, b.times);
            assert_eq!(a.values.len(), b.values.len());
            for (i, (x, y)) in a.values.iter().zip(&b.values).enumerate() {
                assert!(
                    (x - y).abs() <= 2e-6,
                    "{} {} {:?} key {}: {} != {}",
                    f.name,
                    a.bone_id,
                    a.property,
                    i,
                    x,
                    y
                );
            }
            let stride = if a.property == Property::Quaternion {
                4
            } else {
                3
            };
            assert_eq!(&a.values[..stride], &b.values[..stride]);
            assert_eq!(
                &a.values[a.values.len() - stride..],
                &b.values[b.values.len() - stride..]
            );
        }
        let root = actual
            .tracks
            .iter()
            .find(|t| t.bone_id == f.upper_root && t.property == Property::Quaternion)
            .unwrap();
        for pair in root.values.as_chunks::<4>().0.windows(2) {
            let dot = pair[0]
                .iter()
                .zip(pair[1])
                .map(|(x, y)| f64::from(*x) * f64::from(y))
                .sum::<f64>();
            assert!(dot >= -1e-7, "{} unexpected sign flip", f.name);
        }
        for q in root.values.as_chunks::<4>().0 {
            let norm = q.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
            assert!((norm - 1.).abs() < 1e-6);
        }
    }
}

#[test]
fn upright_requires_real_complete_nonsingular_rest_and_unique_known_parent_chain() {
    let o = upright_oracle();
    let f = &o.upright_fixtures[0];
    let mut rig = f.upper.rig.clone();
    rig.rest.pop();
    assert_eq!(
        upright_parent_chain(&rig, &f.upper_root),
        Err(RemixError::InvalidRig)
    );
    rig = f.upper.rig.clone();
    rig.rest[1].quaternion = [0.; 4];
    assert_eq!(
        upright_parent_chain(&rig, &f.upper_root),
        Err(RemixError::InvalidRig)
    );
    rig = f.upper.rig.clone();
    rig.rest[2].scale[0] = 0.;
    assert_eq!(
        upright_parent_chain(&rig, &f.upper_root),
        Err(RemixError::InvalidRig)
    );
    rig = f.upper.rig.clone();
    rig.bones[2].parent_id = Some("human:bone:999".into());
    assert_eq!(
        upright_parent_chain(&rig, &f.upper_root),
        Err(RemixError::InvalidRig)
    );
    rig = f.upper.rig.clone();
    rig.bones[1].parent_id = Some(rig.bones[2].id.clone());
    assert_eq!(
        upright_parent_chain(&rig, &f.upper_root),
        Err(RemixError::InvalidRig)
    );
    rig = f.upper.rig.clone();
    rig.bones[2].id = rig.bones[1].id.clone();
    assert_eq!(
        upright_parent_chain(&rig, &f.upper_root),
        Err(RemixError::InvalidRig)
    );
    rig = f.upper.rig.clone();
    let mut upper = f.upper.clone();
    upper.tracks.push(upper.tracks[0].clone());
    assert!(matches!(
        compose_upright(&upper, &f.lower, &rig, &f.upper_root, f.fps),
        Err(RemixError::DuplicateTrack(..))
    ));
    assert_eq!(
        upright_parent_chain(&rig, "human:bone:999"),
        Err(RemixError::UnknownUpperRoot)
    );
    assert_eq!(
        upright_parent_chain(&rig, "human:bone:000"),
        Err(RemixError::UpperRootIsSkeletonRoot)
    );
}

#[test]
fn upright_root_motion_is_excluded_from_compensation_but_lower_root_track_is_preserved() {
    let o = upright_oracle();
    let f = &o.upright_fixtures[0];
    let expected = compose_upright(&f.upper, &f.lower, &f.upper.rig, &f.upper_root, f.fps).unwrap();
    let mut upper = f.upper.clone();
    let mut lower = f.lower.clone();
    for t in upper
        .tracks
        .iter_mut()
        .chain(&mut lower.tracks)
        .filter(|t| t.bone_id == "human:bone:000" && t.property == Property::Quaternion)
    {
        for key in t.values.as_chunks_mut::<4>().0 {
            *key = [0., 0., 1., 0.];
        }
    }
    let changed = compose_upright(&upper, &lower, &upper.rig, &f.upper_root, f.fps).unwrap();
    let track = |result: &SampledRemix, id: &str| {
        result
            .tracks
            .iter()
            .find(|t| t.bone_id == id && t.property == Property::Quaternion)
            .unwrap()
            .values
            .clone()
    };
    assert_eq!(
        track(&changed, &f.upper_root),
        track(&expected, &f.upper_root)
    );
    assert_ne!(
        track(&changed, "human:bone:000"),
        track(&expected, "human:bone:000")
    );
}

#[test]
fn upright_rejects_unbounded_ancestor_sample_work_before_output() {
    let o = upright_oracle();
    let mut rig = o.upright_fixtures[0].upper.rig.clone();
    let rest = rig.rest[0].clone();
    let first = rig.bones[0].clone();
    rig.bones.clear();
    rig.rest.clear();
    for i in 0..64 {
        let mut b = first.clone();
        b.index = i as u16;
        b.id = format!("human:bone:{i:03}");
        b.parent_id = if i > 0 {
            Some(format!("human:bone:{:03}", i - 1))
        } else {
            None
        };
        rig.bones.push(b);
        rig.rest.push(rest.clone());
    }
    let clip = SourceClip {
        rig: rig.clone(),
        duration: 1_000_000.,
        tracks: vec![],
    };
    assert_eq!(
        compose_upright(&clip, &clip, &rig, "human:bone:063", 1.),
        Err(RemixError::SampleLimit)
    );
}
