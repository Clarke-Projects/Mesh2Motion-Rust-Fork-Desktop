use m2m_document::{
    import_clip_as_document, rig_identity_v1, AnimationDocument, AnimationRestTransform,
    AnimationRig, AnimationValidation, ClipImportError, DocumentCandidateContext,
    ExactSourceBoneBinding, LiveRigCatalog, RigRestBone, SelectedSourceClip, SourceClipTrack,
    SourceTrackInterpolation, SourceTrackKind, ValidationState, MAX_IMPORT_SOURCE_KEYS,
    MAX_IMPORT_SOURCE_TRACKS,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Oracle {
    schema: String,
    rest: Vec<Bone>,
    trusted_rig: AnimationRig,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Bone {
    name: String,
    parent: Option<usize>,
    rest: AnimationRestTransform,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    clip_name: String,
    duration_bits: String,
    tracks: Vec<Track>,
    template: AnimationDocument,
    bindings: Vec<Binding>,
    source_name: String,
    expected: Expected,
    native_error: Option<String>,
    error_track: Option<usize>,
    native_validation: Option<String>,
}
#[derive(Deserialize)]
struct Track {
    name: String,
    kind: String,
    interpolation: String,
    times: Vec<u32>,
    values: Vec<u32>,
}
#[derive(Deserialize)]
struct Binding {
    source_bone_name: String,
    bone_id: String,
}
#[derive(Deserialize)]
struct Expected {
    document: Option<Value>,
    report: Option<Report>,
    clip_duration_bits: Option<String>,
    key_bits: Option<Vec<Vec<Key>>>,
    error: Option<String>,
}
#[derive(Deserialize)]
struct Report {
    imported: usize,
    skipped: Vec<String>,
}
#[derive(Deserialize)]
struct Key {
    time: String,
    values: Vec<String>,
}
fn bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}
fn error_info(error: &ClipImportError) -> (&'static str, Option<usize>) {
    match error {
        ClipImportError::InvalidClipDuration => ("InvalidClipDuration", None),
        ClipImportError::SourceLimit => ("SourceLimit", None),
        ClipImportError::UntrustedTemplate => ("UntrustedTemplate", None),
        ClipImportError::InvalidDocument(_) => ("InvalidDocument", None),
        ClipImportError::UnqualifiedBinding { track } => ("UnqualifiedBinding", Some(*track)),
        ClipImportError::AmbiguousBinding { track } => ("AmbiguousBinding", Some(*track)),
        ClipImportError::BindingMismatch { track } => ("BindingMismatch", Some(*track)),
        ClipImportError::InvalidTrackShape { track } => ("InvalidTrackShape", Some(*track)),
        ClipImportError::UnsupportedInterpolation { track } => {
            ("UnsupportedInterpolation", Some(*track))
        }
        ClipImportError::NonFiniteTrack { track } => ("NonFiniteTrack", Some(*track)),
        ClipImportError::InvalidQuaternion { track } => ("InvalidQuaternion", Some(*track)),
    }
}
fn oracle() -> Oracle {
    serde_json::from_str(include_str!("fixtures/clip-import-oracle.json")).unwrap()
}
fn rest(bones: Vec<Bone>) -> Vec<RigRestBone> {
    bones
        .into_iter()
        .map(|b| RigRestBone {
            name: b.name,
            parent: b.parent,
            rest: b.rest,
        })
        .collect()
}
#[test]
fn actual_three_selected_clip_import_oracle() {
    let oracle = oracle();
    assert_eq!(oracle.schema, "m2m-clip-import-oracle/v1");
    assert_eq!(oracle.cases.len(), 44);
    let qualified = rig_identity_v1(&oracle.trusted_rig.identifier, &rest(oracle.rest)).unwrap();
    assert_eq!(qualified.fingerprint, oracle.trusted_rig.fingerprint);
    let mut accepted = 0;
    for case in oracle.cases {
        let clip = SelectedSourceClip {
            name: case.clip_name,
            duration_seconds: bits(&case.duration_bits),
            tracks: case
                .tracks
                .into_iter()
                .map(|t| SourceClipTrack {
                    name: t.name,
                    kind: match t.kind.as_str() {
                        "vector" => SourceTrackKind::Vector,
                        "quaternion" => SourceTrackKind::Quaternion,
                        "other" => SourceTrackKind::Other,
                        _ => panic!("unknown track kind"),
                    },
                    interpolation: match t.interpolation.as_str() {
                        "discrete" => SourceTrackInterpolation::Discrete,
                        "linear" => SourceTrackInterpolation::Linear,
                        "unsupported" => SourceTrackInterpolation::Unsupported,
                        _ => panic!("unknown track interpolation"),
                    },
                    times: t.times.into_iter().map(f32::from_bits).collect(),
                    values: t.values.into_iter().map(f32::from_bits).collect(),
                })
                .collect(),
        };
        let bindings = case
            .bindings
            .into_iter()
            .map(|b| ExactSourceBoneBinding {
                source_bone_name: b.source_bone_name,
                bone_id: b.bone_id,
            })
            .collect::<Vec<_>>();
        let before = case.template.clone();
        let got = import_clip_as_document(
            &clip,
            &case.template,
            &case.source_name,
            DocumentCandidateContext {
                rig_identifier: &oracle.trusted_rig.identifier,
                live: LiveRigCatalog {
                    fingerprint: &qualified.fingerprint,
                    bones: &qualified.bones,
                },
            },
            &bindings,
        );
        assert_eq!(case.template, before, "{} template mutated", case.name);
        if let Some(expected) = case.native_error {
            let error = got.unwrap_err();
            assert_eq!(
                error_info(&error),
                (expected.as_str(), case.error_track),
                "{}",
                case.name
            );
            if let Some(ts_error) = case.expected.error {
                assert!(
                    ts_error.contains("cannot normalize a zero-length or non-finite quaternion"),
                    "{}",
                    case.name
                );
            }
            if case.name == "ambiguous-exact-vs-earlier-suffix" {
                assert_eq!(
                    case.expected.document.unwrap()["channels"][0]["bone_id"],
                    "human:bone:003"
                );
            }
            continue;
        }
        accepted += 1;
        let got = got.unwrap();
        assert!(case.expected.error.is_none(), "{}", case.name);
        let mut expected: AnimationDocument =
            serde_json::from_value(case.expected.document.unwrap()).unwrap();
        expected.clip.duration_seconds = bits(case.expected.clip_duration_bits.as_deref().unwrap());
        let keys = case.expected.key_bits.unwrap();
        assert_eq!(got.document.channels.len(), keys.len(), "{}", case.name);
        assert_eq!(expected.channels.len(), keys.len(), "{}", case.name);
        for ((got_channel, expected_channel), keys) in got
            .document
            .channels
            .iter()
            .zip(&mut expected.channels)
            .zip(keys)
        {
            assert_eq!(got_channel.keyframes.len(), keys.len(), "{}", case.name);
            assert_eq!(
                expected_channel.keyframes.len(),
                keys.len(),
                "{}",
                case.name
            );
            for ((got_key, expected_key), key) in got_channel
                .keyframes
                .iter()
                .zip(&mut expected_channel.keyframes)
                .zip(keys)
            {
                expected_key.time_seconds = bits(&key.time);
                expected_key.values = key.values.iter().map(|s| bits(s)).collect();
                assert_eq!(
                    got_key.time_seconds.to_bits(),
                    expected_key.time_seconds.to_bits(),
                    "{}",
                    case.name
                );
                assert_eq!(
                    got_key
                        .values
                        .iter()
                        .map(|x| x.to_bits())
                        .collect::<Vec<_>>(),
                    expected_key
                        .values
                        .iter()
                        .map(|x| x.to_bits())
                        .collect::<Vec<_>>(),
                    "{}",
                    case.name
                );
            }
        }
        if let Some(native_validation) = case.native_validation {
            assert_eq!(native_validation, "valid");
            assert_eq!(expected.validation.state, ValidationState::Invalid);
            expected.validation = AnimationValidation {
                state: ValidationState::Valid,
                errors: Vec::new(),
            };
        }
        assert_eq!(
            got.document.clip.duration_seconds.to_bits(),
            expected.clip.duration_seconds.to_bits(),
            "{}",
            case.name
        );
        assert_eq!(got.document, expected, "{}", case.name);
        let report = case.expected.report.unwrap();
        assert_eq!(got.report.imported, report.imported, "{}", case.name);
        assert_eq!(got.report.skipped, report.skipped, "{}", case.name);
        assert_eq!(got.document.revision, 1, "{}", case.name);
    }
    assert_eq!(accepted, 19);
}
#[test]
fn raw_limits_precede_any_clamp_or_skip() {
    let oracle = oracle();
    let qualified = rig_identity_v1(&oracle.trusted_rig.identifier, &rest(oracle.rest)).unwrap();
    let template = &oracle.cases[0].template;
    let tiny = SourceClipTrack {
        name: "unknown.position".into(),
        kind: SourceTrackKind::Vector,
        interpolation: SourceTrackInterpolation::Linear,
        times: vec![0.],
        values: vec![0.; 3],
    };
    for tracks in [
        vec![tiny; MAX_IMPORT_SOURCE_TRACKS + 1],
        vec![SourceClipTrack {
            name: "unknown.position".into(),
            kind: SourceTrackKind::Vector,
            interpolation: SourceTrackInterpolation::Linear,
            times: vec![0.; MAX_IMPORT_SOURCE_KEYS + 1],
            values: Vec::new(),
        }],
    ] {
        let source = SelectedSourceClip {
            name: "limits".into(),
            duration_seconds: 1.,
            tracks,
        };
        let result = import_clip_as_document(
            &source,
            template,
            "limits",
            DocumentCandidateContext {
                rig_identifier: &oracle.trusted_rig.identifier,
                live: LiveRigCatalog {
                    fingerprint: &qualified.fingerprint,
                    bones: &qualified.bones,
                },
            },
            &[],
        );
        assert_eq!(result, Err(ClipImportError::SourceLimit));
    }
}
