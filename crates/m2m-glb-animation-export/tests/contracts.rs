use m2m_document::{
    AnimationBone, AnimationChannel, AnimationClip, AnimationDocument, AnimationKeyframe,
    AnimationProperty, AnimationRestTransform, AnimationRig, AnimationValidation, Interpolation,
    ValidationState, ANIMATION_DOCUMENT_SCHEMA,
};
use m2m_glb_animation_export::{
    prepare_document, write_animation_glb, ExportError, PreparedClip, PreparedTrack,
    TrustedSkeleton,
};
use serde_json::Value;

fn transform(position: [f64; 3]) -> AnimationRestTransform {
    AnimationRestTransform {
        position,
        quaternion: [0., 0., 0., 1.],
        scale: [1.; 3],
    }
}
fn skeleton() -> TrustedSkeleton {
    // Catalog need not use hierarchical root-first order; explicit indices and
    // parent IDs, not name search or array position guessing, determine binding.
    let bones = vec![
        AnimationBone {
            id: "test:bone:008".into(),
            display_name: "child".into(),
            index: 8,
            parent_id: Some("test:bone:002".into()),
        },
        AnimationBone {
            id: "test:bone:002".into(),
            display_name: "root".into(),
            index: 2,
            parent_id: None,
        },
        AnimationBone {
            id: "test:bone:010".into(),
            display_name: "second_root".into(),
            index: 10,
            parent_id: None,
        },
    ];
    let rest = vec![
        transform([0., 1., 0.]),
        transform([0.; 3]),
        transform([2., 0., 0.]),
    ];
    let mut posed = rest.clone();
    posed[0].position = [0., 2., 0.];
    TrustedSkeleton {
        rig: AnimationRig {
            identifier: "test".into(),
            fingerprint: "a".repeat(64),
        },
        bones,
        snapshot_local: posed,
        bind_rest: Some(rest),
    }
}
fn frame(t: f64, v: Vec<f64>, mode: Interpolation) -> AnimationKeyframe {
    AnimationKeyframe {
        time_seconds: t,
        values: v,
        interpolation: mode,
    }
}
fn document(rig: &TrustedSkeleton) -> AnimationDocument {
    AnimationDocument {
        schema_version: ANIMATION_DOCUMENT_SCHEMA.into(),
        rig: rig.rig.clone(),
        bones: rig.bones.clone(),
        rest_transforms: rig.bind_rest.clone(),
        clip: AnimationClip {
            name: "Actual motion".into(),
            duration_seconds: 2.,
        },
        revision: 1,
        validation: AnimationValidation {
            state: ValidationState::Valid,
            errors: vec![],
        },
        channels: vec![
            AnimationChannel {
                bone_id: rig.bones[0].id.clone(),
                property: AnimationProperty::Position,
                keyframes: vec![
                    frame(0., vec![-0., 1., 0.], Interpolation::Step),
                    frame(1., vec![1., 2., 3.], Interpolation::Linear),
                ],
            },
            AnimationChannel {
                bone_id: rig.bones[1].id.clone(),
                property: AnimationProperty::Quaternion,
                keyframes: vec![
                    frame(0., vec![0., 0., 0., 1.], Interpolation::Slerp),
                    frame(2., vec![0., 0., 0., -1.], Interpolation::Step),
                ],
            },
        ],
    }
}
fn doc_json(raw: &[u8]) -> (Value, &[u8]) {
    let n = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
    (
        serde_json::from_slice(&raw[20..20 + n]).unwrap(),
        &raw[28 + n..],
    )
}
fn valid(rig: &TrustedSkeleton) -> PreparedClip {
    prepare_document(rig, &document(rig)).unwrap()
}

#[test]
fn exact_step_tail_final_mode_ignored_distinct_snapshot_and_stable_nodes() {
    let rig = skeleton();
    let clip = valid(&rig);
    assert_eq!(clip.tracks[0].times, vec![0., 1., 2.]);
    assert_eq!(
        clip.tracks[0].values,
        vec![-0., 1., 0., 1., 2., 3., 1., 2., 3.]
    );
    assert_eq!(clip.tracks[0].mode, Interpolation::Step);
    assert_eq!(clip.tracks[1].mode, Interpolation::Slerp);
    assert_eq!(clip.tracks[1].times, vec![0., 2.]);
    assert_eq!(clip.tracks[1].values[7], -1.);
    let bytes = write_animation_glb(&rig, &[clip]).unwrap();
    let (doc, bin) = doc_json(&bytes);
    assert_eq!(doc["scenes"][0]["nodes"], serde_json::json!([1, 2]));
    assert_eq!(doc["nodes"][1]["children"], serde_json::json!([0]));
    assert_eq!(
        doc["nodes"][0]["translation"],
        serde_json::json!([0., 2., 0.])
    );
    assert_eq!(doc["animations"][0]["name"], "Actual_motion");
    assert_eq!(doc["animations"][0]["channels"][0]["target"]["node"], 0);
    assert_eq!(doc["animations"][0]["samplers"][0]["interpolation"], "STEP");
    assert_eq!(
        doc["animations"][0]["samplers"][1]["interpolation"],
        "LINEAR"
    );
    assert_eq!(doc["accessors"][0]["min"], serde_json::json!([0.]));
    assert_eq!(doc["accessors"][0]["max"], serde_json::json!([2.]));
    // Exact Float32 negative zero and duplicate held values are not normalized.
    assert_eq!(&bin[12..16], &(-0f32).to_le_bytes());
}
#[test]
fn rejects_mixed_outgoing_modes_time_collision_unrepresented_duration_and_empty_document() {
    let rig = skeleton();
    let mut doc = document(&rig);
    doc.channels[0]
        .keyframes
        .push(frame(2., vec![1., 2., 3.], Interpolation::Step));
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::MixedInterpolation)
    );
    let mut doc = document(&rig);
    doc.channels[0].keyframes[0].time_seconds = 1. - 1e-12;
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::TimePrecision)
    );
    let mut doc = document(&rig);
    doc.channels.remove(0);
    doc.channels[0].keyframes[1].time_seconds = 1.;
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::DurationUnrepresentable)
    );
    let mut doc = document(&rig);
    doc.channels.clear();
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::InvalidDocument)
    );
}
#[test]
fn refuses_untrusted_bind_and_rig_identity_and_invalid_transforms() {
    let mut rig = skeleton();
    let doc = document(&rig);
    rig.bind_rest = None;
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::MissingBindRest)
    );
    let rig = skeleton();
    let mut doc = document(&rig);
    doc.rest_transforms = None;
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::MissingBindRest)
    );
    let mut doc = document(&rig);
    doc.rest_transforms.as_mut().unwrap()[0].position[0] = 0.1;
    assert_eq!(
        prepare_document(&rig, &doc),
        Err(ExportError::BindRestMismatch)
    );
    let mut doc = document(&rig);
    doc.rig.fingerprint = "b".repeat(64);
    assert_eq!(prepare_document(&rig, &doc), Err(ExportError::RigMismatch));
    let mut rig = skeleton();
    let clip = valid(&rig);
    rig.snapshot_local[0].scale[1] = 0.;
    assert_eq!(
        write_animation_glb(&rig, &[clip]),
        Err(ExportError::InvalidSnapshot)
    );
    let mut rig = skeleton();
    let clip = valid(&rig);
    rig.snapshot_local[0].quaternion = [0.; 4];
    assert_eq!(
        write_animation_glb(&rig, &[clip]),
        Err(ExportError::InvalidSnapshot)
    );
}
#[test]
fn prepared_exact_track_refusals_unknown_duplicate_mode_nonfinite_bad_quaternion_and_duration() {
    let rig = skeleton();
    let clip = valid(&rig);
    let mut bad = clip.clone();
    bad.tracks[0].bone_id = "unknown".into();
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::UnknownBone)
    );
    let mut bad = clip.clone();
    bad.tracks.push(bad.tracks[0].clone());
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::DuplicateTrack)
    );
    let mut bad = clip.clone();
    bad.tracks[0].mode = Interpolation::Slerp;
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::InvalidTrack)
    );
    let mut bad = clip.clone();
    bad.tracks[0].values[0] = f32::INFINITY;
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::InvalidTrack)
    );
    let mut bad = clip.clone();
    bad.tracks[1].values[3] = 0.;
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::InvalidTrack)
    );
    let mut bad = clip.clone();
    bad.tracks[0].times[1] = 0.;
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::TimePrecision)
    );
    let mut bad = clip.clone();
    bad.duration_seconds = 3.;
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::DurationUnrepresentable)
    );
    let mut bad = clip.clone();
    bad.rig.identifier = "other".into();
    assert_eq!(
        write_animation_glb(&rig, &[bad]),
        Err(ExportError::RigMismatch)
    );
}
#[test]
fn hierarchy_ambiguity_and_duplicate_clip_name_refuse_before_output() {
    let mut rig = skeleton();
    let clip = valid(&rig);
    rig.bones[1].parent_id = Some(rig.bones[0].id.clone());
    assert_eq!(
        write_animation_glb(&rig, &[clip]),
        Err(ExportError::InvalidHierarchy)
    );
    let mut rig = skeleton();
    let clip = valid(&rig);
    rig.bones[0].parent_id = Some("missing".into());
    assert_eq!(
        write_animation_glb(&rig, &[clip]),
        Err(ExportError::InvalidHierarchy)
    );
    let mut rig = skeleton();
    let clip = valid(&rig);
    rig.bones[0].display_name = rig.bones[1].display_name.clone();
    assert_eq!(
        write_animation_glb(&rig, &[clip]),
        Err(ExportError::AmbiguousName)
    );
    let mut rig = skeleton();
    let clip = valid(&rig);
    rig.bones[0].display_name = "root.name".into();
    assert_eq!(
        write_animation_glb(&rig, &[clip]),
        Err(ExportError::AmbiguousName)
    );
    let rig = skeleton();
    let clip = valid(&rig);
    let mut duplicate = clip.clone();
    duplicate.name = "Actual_motion".into();
    assert_eq!(
        write_animation_glb(&rig, &[clip, duplicate]),
        Err(ExportError::AmbiguousName)
    );
}
#[test]
fn explicit_single_static_pose_and_multi_clip_no_guessed_extra_samples() {
    let rig = skeleton();
    let static_clip = PreparedClip {
        rig: rig.rig.clone(),
        name: "Pose".into(),
        duration_seconds: 0.,
        tracks: vec![PreparedTrack {
            bone_id: rig.bones[0].id.clone(),
            property: AnimationProperty::Position,
            mode: Interpolation::Step,
            times: vec![0.],
            values: vec![1., 2., 3.],
        }],
    };
    let bytes = write_animation_glb(&rig, &[static_clip.clone(), valid(&rig)]).unwrap();
    let (doc, _) = doc_json(&bytes);
    assert_eq!(doc["animations"].as_array().unwrap().len(), 2);
    assert_eq!(doc["accessors"][0]["count"], 1);
    let mut tiny = static_clip;
    tiny.duration_seconds = f64::MIN_POSITIVE;
    assert_eq!(
        write_animation_glb(&rig, &[tiny]),
        Err(ExportError::DurationUnrepresentable)
    );
}
