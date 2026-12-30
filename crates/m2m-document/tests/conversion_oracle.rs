use m2m_document::{
    assert_keyframe_time_precision, document_has_mixed_interpolation, document_to_clip_plan,
    evaluate_document_at_time, rig_identity_v1, uniform_channel_samples, AnimationDocument,
    AnimationProperty, AnimationRestTransform, AnimationRig, ChannelTarget, ConversionError,
    DocumentCandidateContext, Interpolation, LiveRigCatalog, RigRestBone,
};
use serde::Deserialize;
use std::collections::HashMap;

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
    document: AnimationDocument,
    duration_bits: String,
    source_bits: Vec<Vec<KeyBits>>,
    bindings: HashMap<String, String>,
    prefix: String,
    require_valid: bool,
    expected: Expected,
    resolved: Vec<String>,
    resolver_sequence: Option<Vec<String>>,
    mixed: bool,
    precision: Vec<Option<ExpectedError>>,
    native_error: Option<String>,
    samples: Option<Vec<Sample>>,
}
#[derive(Deserialize)]
struct KeyBits {
    time: String,
    values: Vec<String>,
}
#[derive(Deserialize)]
struct Expected {
    name: Option<String>,
    duration_bits: Option<String>,
    tracks: Option<Vec<Track>>,
    error: Option<ExpectedError>,
}
#[derive(Deserialize)]
struct ExpectedError {
    code: String,
    channel: Option<ExpectedTarget>,
    message: String,
}
#[derive(Deserialize)]
struct ExpectedTarget {
    bone_id: String,
    property: AnimationProperty,
}
#[derive(Deserialize)]
struct Track {
    binding_name: String,
    kind: String,
    interpolation: Interpolation,
    times_bits: Vec<u32>,
    values_bits: Vec<u32>,
}
#[derive(Deserialize)]
struct Sample {
    time: String,
    values: Vec<ExpectedSample>,
}
#[derive(Deserialize)]
struct ExpectedSample {
    bone_id: String,
    index: u16,
    property: AnimationProperty,
    values: Vec<f64>,
}
fn bits(input: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(input, 16).unwrap())
}
fn error_code(error: &ConversionError) -> &'static str {
    match error {
        ConversionError::InvalidDocument(_) => "INVALID_DOCUMENT",
        ConversionError::EmptyClip => "EMPTY_CLIP",
        ConversionError::InvalidChannel(_) => "INVALID_CHANNEL",
        ConversionError::UnresolvedBinding(_) => "UNRESOLVED_BINDING",
        ConversionError::InvalidBindingName(_) => "INVALID_BINDING_NAME",
        ConversionError::AmbiguousBinding(_) => "AMBIGUOUS_BINDING",
        ConversionError::UnsupportedMixedInterpolation(_) => "UNSUPPORTED_MIXED_INTERPOLATION",
        ConversionError::UnrepresentableKeyframeTimes { .. } => "UNREPRESENTABLE_KEYFRAME_TIMES",
        ConversionError::UnrepresentableTrackValue { .. } => "UNREPRESENTABLE_TRACK_VALUE",
    }
}
fn target(error: &ConversionError) -> Option<&ChannelTarget> {
    match error {
        ConversionError::InvalidDocument(_) | ConversionError::EmptyClip => None,
        ConversionError::InvalidChannel(target)
        | ConversionError::UnresolvedBinding(target)
        | ConversionError::InvalidBindingName(target)
        | ConversionError::AmbiguousBinding(target)
        | ConversionError::UnsupportedMixedInterpolation(target)
        | ConversionError::UnrepresentableKeyframeTimes { target, .. }
        | ConversionError::UnrepresentableTrackValue { target, .. } => Some(target),
    }
}
fn check_expected_error(error: &ConversionError, expected: &ExpectedError, name: &str) {
    assert_eq!(error_code(error), expected.code, "{name}");
    if let Some(expected_target) = &expected.channel {
        let target = target(error).unwrap();
        assert_eq!(target.bone_id, expected_target.bone_id, "{name}");
        assert_eq!(target.property, expected_target.property, "{name}");
    }
    if let ConversionError::UnrepresentableKeyframeTimes { previous, next, .. } = error {
        assert!(
            expected
                .message
                .contains(&format!("keyframes {previous} and {next} ")),
            "{name}"
        );
    }
}
#[test]
fn actual_three_uniform_track_oracle_and_native_safe_refusals() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/conversion-oracle.json")).unwrap();
    assert_eq!(oracle.schema, "m2m-conversion-oracle/v1");
    assert_eq!(oracle.cases.len(), 44);
    let rest = oracle
        .rest
        .into_iter()
        .map(|b| RigRestBone {
            name: b.name,
            parent: b.parent,
            rest: b.rest,
        })
        .collect::<Vec<_>>();
    let qualified = rig_identity_v1(&oracle.trusted_rig.identifier, &rest).unwrap();
    assert_eq!(qualified.fingerprint, oracle.trusted_rig.fingerprint);
    let mut accepted = 0;
    for case in oracle.cases {
        let mut document = case.document;
        document.clip.duration_seconds = bits(&case.duration_bits);
        assert_eq!(
            document.channels.len(),
            case.source_bits.len(),
            "{}",
            case.name
        );
        // Oracle's binary64 values reconstruct the exact JS source irrespective
        // of decimal JSON float parsing, including signed zero and tiny keys.
        for (c, rows) in document.channels.iter_mut().zip(case.source_bits) {
            assert_eq!(c.keyframes.len(), rows.len(), "{}", case.name);
            for (key, row) in c.keyframes.iter_mut().zip(rows) {
                key.time_seconds = bits(&row.time);
                key.values = row.values.iter().map(|s| bits(s)).collect();
            }
        }
        let before = document.clone();
        assert_eq!(
            document_has_mixed_interpolation(&document),
            case.mixed,
            "{}",
            case.name
        );
        assert_eq!(case.precision.len(), document.channels.len());
        for (channel, expected) in document.channels.iter().zip(&case.precision) {
            let got = assert_keyframe_time_precision(channel);
            if let Some(expected) = expected {
                check_expected_error(&got.unwrap_err(), expected, &case.name);
            } else if case.name == "invalid-source-time" || case.name == "invalid-empty-keyframes" {
                assert!(
                    matches!(got, Err(ConversionError::InvalidChannel(_))),
                    "{}",
                    case.name
                );
            } else {
                assert!(got.is_ok(), "{}", case.name);
            }
        }
        let mut resolved = Vec::new();
        let context = DocumentCandidateContext {
            rig_identifier: &oracle.trusted_rig.identifier,
            live: LiveRigCatalog {
                fingerprint: &qualified.fingerprint,
                bones: &qualified.bones,
            },
        };
        let plan = document_to_clip_plan(
            &document,
            context,
            |id| {
                resolved.push(id.to_owned());
                if let Some(sequence) = &case.resolver_sequence {
                    sequence.get(resolved.len() - 1).cloned()
                } else {
                    case.bindings.get(id).cloned()
                }
            },
            &case.prefix,
        );
        assert_eq!(document, before, "{} source mutated", case.name);
        if let Some(native_error) = case.native_error {
            assert!(case.expected.error.is_none(), "{}", case.name);
            let error = plan.unwrap_err();
            assert_eq!(error_code(&error), native_error, "{}", case.name);
            if let ConversionError::UnrepresentableTrackValue {
                keyframe,
                component,
                ..
            } = error
            {
                assert_eq!((keyframe, component), (0, 0));
                let bits = case.expected.tracks.as_ref().unwrap()[0].values_bits[0];
                assert!(!f32::from_bits(bits).is_finite());
            }
            if native_error == "INVALID_DOCUMENT" {
                assert!(resolved.is_empty());
            }
            if !case.require_valid {
                assert_eq!(native_error, "INVALID_DOCUMENT");
            }
        } else if let Some(expected) = case.expected.error {
            check_expected_error(&plan.unwrap_err(), &expected, &case.name);
            assert_eq!(resolved, case.resolved, "{}", case.name);
        } else {
            accepted += 1;
            let plan = plan.unwrap();
            assert_eq!(
                Some(&plan.name),
                case.expected.name.as_ref(),
                "{}",
                case.name
            );
            assert_eq!(
                plan.duration_seconds.to_bits(),
                bits(case.expected.duration_bits.as_deref().unwrap()).to_bits(),
                "{}",
                case.name
            );
            let expected = case.expected.tracks.unwrap();
            assert_eq!(plan.tracks.len(), expected.len(), "{}", case.name);
            assert_eq!(resolved, case.resolved, "{}", case.name);
            for ((track, expected), source) in
                plan.tracks.iter().zip(expected).zip(&document.channels)
            {
                assert_eq!(track.binding_name, expected.binding_name, "{}", case.name);
                assert_eq!(track.samples.target.bone_id, source.bone_id);
                assert_eq!(track.samples.target.property, source.property);
                assert_eq!(
                    expected.kind,
                    if source.property == AnimationProperty::Quaternion {
                        "QuaternionKeyframeTrack"
                    } else {
                        "VectorKeyframeTrack"
                    }
                );
                assert_eq!(track.samples.mode, expected.interpolation, "{}", case.name);
                assert_eq!(
                    track
                        .samples
                        .times
                        .iter()
                        .map(|x| x.to_bits())
                        .collect::<Vec<_>>(),
                    expected.times_bits,
                    "{}",
                    case.name
                );
                assert_eq!(
                    track
                        .samples
                        .values
                        .iter()
                        .map(|x| x.to_bits())
                        .collect::<Vec<_>>(),
                    expected.values_bits,
                    "{}",
                    case.name
                );
                assert_eq!(
                    track.samples,
                    uniform_channel_samples(source, document.clip.duration_seconds).unwrap()
                );
            }
        }
        if let Some(samples) = case.samples {
            for sample in samples {
                let evaluated = evaluate_document_at_time(
                    &document,
                    &qualified.fingerprint,
                    &qualified.bones,
                    bits(&sample.time),
                )
                .unwrap();
                assert_eq!(evaluated.len(), sample.values.len());
                for (got, expected) in evaluated.iter().zip(sample.values) {
                    assert_eq!(got.bone_id, expected.bone_id);
                    assert_eq!(got.index, expected.index);
                    assert_eq!(got.property, expected.property);
                    assert_eq!(got.values, expected.values);
                }
            }
        }
    }
    assert_eq!(accepted, 20);
}
