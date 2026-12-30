//! Pure selected-clip import over actual typed Float32 source track arrays.
//! No loading, binding guess, scene mutation, document commit or owner change.
use crate::{
    create::{append_replace_channel, candidate_validation},
    normalize_quaternion, AnimationChannel, AnimationClip, AnimationDocument, AnimationKeyframe,
    AnimationProperty, DocumentCandidateContext, Interpolation, LiveRigCatalog, ValidationState,
    MAX_CHANNELS, MAX_KEYFRAMES,
};

/// Bound the raw candidate work separately from the canonical document limits.
/// Duplicate and clamped keys are reduced only after checking raw shape/finite
/// input, so collapsing a large source cannot bypass the raw work ceiling.
pub const MAX_IMPORT_SOURCE_TRACKS: usize = MAX_CHANNELS * 2;
pub const MAX_IMPORT_SOURCE_KEYS: usize = MAX_KEYFRAMES * 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceTrackKind {
    Vector,
    Quaternion,
    Other,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceTrackInterpolation {
    Discrete,
    Linear,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SourceClipTrack {
    pub name: String,
    /// Independently observed track class and interpolation, not inferred from
    /// the property text. Arrays are the already represented actual source.
    pub kind: SourceTrackKind,
    pub interpolation: SourceTrackInterpolation,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SelectedSourceClip {
    pub name: String,
    pub duration_seconds: f64,
    pub tracks: Vec<SourceClipTrack>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExactSourceBoneBinding {
    /// Entire source binding text preceding the final property suffix,
    /// supplied explicitly by a trusted binding owner.
    pub source_bone_name: String,
    pub bone_id: String,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackImportReport {
    pub imported: usize,
    pub skipped: Vec<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedClipDocument {
    pub document: AnimationDocument,
    pub report: TrackImportReport,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipImportError {
    InvalidClipDuration,
    SourceLimit,
    UntrustedTemplate,
    InvalidDocument(Vec<String>),
    UnqualifiedBinding { track: usize },
    AmbiguousBinding { track: usize },
    BindingMismatch { track: usize },
    InvalidTrackShape { track: usize },
    UnsupportedInterpolation { track: usize },
    NonFiniteTrack { track: usize },
    InvalidQuaternion { track: usize },
}

fn property_of(name: &str) -> Option<(AnimationProperty, &str)> {
    [
        (".quaternion", AnimationProperty::Quaternion),
        (".position", AnimationProperty::Position),
        (".scale", AnimationProperty::Scale),
    ]
    .into_iter()
    .find_map(|(suffix, prop)| name.strip_suffix(suffix).map(|name| (prop, name)))
}

/// Legacy lookup is evaluated only to QUALIFY a supplied exact binding. It
/// must uniquely agree with the explicit stable ID; never use its first match
/// as a resolver. A previously skipped source stays skipped, not newly guessed.
fn qualified_binding<'a>(
    track: usize,
    source_name: &str,
    context: &DocumentCandidateContext<'_>,
    bindings: &'a [ExactSourceBoneBinding],
) -> Result<Option<&'a str>, ClipImportError> {
    let mut legacy = context.live.bones.iter().filter(|bone| {
        let name = bone.display_name.as_str();
        source_name == name
            || source_name.ends_with(name)
            || source_name.contains(&format!("[{name}]"))
    });
    let candidate = legacy.next();
    if legacy.next().is_some() {
        return Err(ClipImportError::AmbiguousBinding { track });
    }
    let mut explicit = bindings
        .iter()
        .filter(|b| b.source_bone_name == source_name);
    let supplied = explicit.next();
    if explicit.next().is_some() {
        return Err(ClipImportError::AmbiguousBinding { track });
    }
    match (candidate, supplied) {
        (None, None) => Ok(None),
        (Some(_), None) => Err(ClipImportError::UnqualifiedBinding { track }),
        (Some(candidate), Some(binding))
            if !source_name.is_empty()
                && !candidate.display_name.is_empty()
                && candidate.id == binding.bone_id =>
        {
            Ok(Some(&binding.bone_id))
        }
        _ => Err(ClipImportError::BindingMismatch { track }),
    }
}

fn keyframes_from_track(
    track_index: usize,
    track: &SourceClipTrack,
    property: AnimationProperty,
    duration: f64,
) -> Result<Vec<AnimationKeyframe>, ClipImportError> {
    let quaternion = property == AnimationProperty::Quaternion;
    let width = if quaternion { 4 } else { 3 };
    let kind = if quaternion {
        SourceTrackKind::Quaternion
    } else {
        SourceTrackKind::Vector
    };
    if track.kind != kind
        || track.times.is_empty()
        || track.times.len().checked_mul(width) != Some(track.values.len())
    {
        return Err(ClipImportError::InvalidTrackShape { track: track_index });
    }
    let mode = match track.interpolation {
        SourceTrackInterpolation::Discrete => Interpolation::Step,
        SourceTrackInterpolation::Linear if quaternion => Interpolation::Slerp,
        SourceTrackInterpolation::Linear => Interpolation::Linear,
        SourceTrackInterpolation::Unsupported => {
            return Err(ClipImportError::UnsupportedInterpolation { track: track_index })
        }
    };
    if track
        .times
        .iter()
        .chain(&track.values)
        .any(|x| !x.is_finite())
    {
        return Err(ClipImportError::NonFiniteTrack { track: track_index });
    }
    // SameValueZero Map in TS canonicalizes -0/+0 and keeps latest at exact
    // clamped duplicate time. Stable sort preserves source order for ties.
    let mut rows: Vec<_> = track
        .times
        .iter()
        .enumerate()
        .map(|(index, time)| {
            let time = f64::from(*time).max(0.0).min(duration);
            (if time == 0.0 { 0.0 } else { time }, index)
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut unique: Vec<(f64, usize)> = Vec::with_capacity(rows.len());
    for (time, index) in rows {
        if let Some(last) = unique.last_mut().filter(|last| last.0 == time) {
            last.1 = index;
        } else {
            unique.push((time, index));
        }
    }
    unique
        .into_iter()
        .map(|(time, index)| {
            let values = track.values[index * width..(index + 1) * width]
                .iter()
                .map(|x| f64::from(*x))
                .collect::<Vec<_>>();
            let values = if quaternion {
                normalize_quaternion(&values)
                    .map_err(|_| ClipImportError::InvalidQuaternion { track: track_index })?
                    .to_vec()
            } else {
                values
            };
            Ok(AnimationKeyframe {
                time_seconds: time,
                values,
                interpolation: mode,
            })
        })
        .collect()
}

/// Build an independent, revalidated document from the selected exact clip.
/// Source replacement order/count, finite time clamp/dedup and fallback clip
/// name match current TS valid import behavior. No suffix/alias guesses, no
/// unsupported interpolation flatten, no malformed-row repair. On error no
/// partially imported candidate is returned.
pub fn import_clip_as_document(
    clip: &SelectedSourceClip,
    template: &AnimationDocument,
    source_name: &str,
    context: DocumentCandidateContext<'_>,
    bindings: &[ExactSourceBoneBinding],
) -> Result<ImportedClipDocument, ClipImportError> {
    if !clip.duration_seconds.is_finite()
        || clip.duration_seconds < 0.0
        || clip.duration_seconds > 3600.0
    {
        return Err(ClipImportError::InvalidClipDuration);
    }
    if clip.tracks.len() > MAX_IMPORT_SOURCE_TRACKS || bindings.len() > MAX_IMPORT_SOURCE_TRACKS {
        return Err(ClipImportError::SourceLimit);
    }
    let raw_count = clip
        .tracks
        .iter()
        .try_fold(0usize, |sum, track| sum.checked_add(track.times.len()))
        .ok_or(ClipImportError::SourceLimit)?;
    if raw_count > MAX_IMPORT_SOURCE_KEYS {
        return Err(ClipImportError::SourceLimit);
    }
    if template.rig.identifier != context.rig_identifier
        || template.rig.fingerprint != context.live.fingerprint
        || template.bones != context.live.bones
    {
        return Err(ClipImportError::UntrustedTemplate);
    }
    let mut document = template.clone();
    document.clip = AnimationClip {
        name: format!(
            "{} (imported)",
            if clip.name.is_empty() {
                source_name
            } else {
                &clip.name
            }
        ),
        duration_seconds: clip.duration_seconds.max(0.001),
    };
    document.channels.clear();
    document.revision = 1;
    let validation = candidate_validation(
        &document,
        DocumentCandidateContext {
            rig_identifier: context.rig_identifier,
            live: LiveRigCatalog {
                fingerprint: context.live.fingerprint,
                bones: context.live.bones,
            },
        },
    );
    if validation.state != ValidationState::Valid {
        return Err(ClipImportError::InvalidDocument(validation.errors));
    }
    let mut report = TrackImportReport {
        imported: 0,
        skipped: Vec::new(),
    };
    for (track_index, track) in clip.tracks.iter().enumerate() {
        let Some((property, bone_name)) = property_of(&track.name) else {
            report.skipped.push(track.name.clone());
            continue;
        };
        let Some(bone_id) = qualified_binding(track_index, bone_name, &context, bindings)? else {
            report.skipped.push(track.name.clone());
            continue;
        };
        let keyframes =
            keyframes_from_track(track_index, track, property, document.clip.duration_seconds)?;
        append_replace_channel(
            &mut document,
            AnimationChannel {
                bone_id: bone_id.into(),
                property,
                keyframes,
            },
        );
        report.imported += 1;
    }
    let validation = candidate_validation(&document, context);
    if validation.state != ValidationState::Valid {
        return Err(ClipImportError::InvalidDocument(validation.errors));
    }
    document.validation = validation;
    Ok(ImportedClipDocument { document, report })
}
