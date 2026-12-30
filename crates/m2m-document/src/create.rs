//! Pure candidate construction matching the browser's append-replace semantics.
//! This is not a live rig authorization, revision commit, or transport gate.
use crate::{
    rig_identity_v1, AnimationChannel, AnimationClip, AnimationDocument, AnimationKeyframe,
    AnimationProperty, AnimationRig, AnimationValidation, LiveRigCatalog, RigIdentityError,
    RigRestBone, ValidationState, ANIMATION_DOCUMENT_SCHEMA,
};

/// Independent trusted rig context for a local candidate. Includes the
/// identifier not carried by the pre-existing LiveRigCatalog fingerprint/bones
/// pair, preventing an unrelated nonempty identifier from passing as this rig.
pub struct DocumentCandidateContext<'a> {
    pub rig_identifier: &'a str,
    pub live: LiveRigCatalog<'a>,
}

/// ECMAScript String.trim whitespace/line terminator set. Rust trim is not
/// identical: BOM U+FEFF is JS whitespace, NEL U+0085 is Rust whitespace.
fn js_trim_empty(name: &str) -> bool {
    name.chars().all(|c| {
        matches!(c,
            '\u{0009}'..='\u{000D}' | '\u{0020}' | '\u{00A0}' | '\u{1680}' |
            '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' |
            '\u{205F}' | '\u{3000}' | '\u{FEFF}'
        )
    })
}

/// Recompute native validation against an independently supplied authoritative
/// identity context. This is pure validation, not live attachment or commit
/// authorization. Native diagnostics are not identical to the TS contract.
pub(crate) fn candidate_validation(
    document: &AnimationDocument,
    context: DocumentCandidateContext<'_>,
) -> AnimationValidation {
    let mut errors = document
        .validate(context.live.fingerprint, context.live.bones)
        .err()
        .unwrap_or_default();
    if document.rig.identifier != context.rig_identifier {
        errors.push("candidate rig identifier differs from trusted rig".into());
    }
    // Preserve native strict validation while refusing a name the TS
    // constructor explicitly considers empty (e.g. BOM alone).
    if js_trim_empty(&document.clip.name) && !document.clip.name.trim().is_empty() {
        errors.push("invalid clip name (ECMAScript trim)".into());
    }
    AnimationValidation {
        state: if errors.is_empty() {
            ValidationState::Valid
        } else {
            ValidationState::Invalid
        },
        errors,
    }
}

fn revalidate_candidate(
    mut document: AnimationDocument,
    context: DocumentCandidateContext<'_>,
) -> AnimationDocument {
    document.validation = candidate_validation(&document, context);
    document
}

/// Construct revision one from the authoritative ordered rest input using the
/// exact v1 identity owner. Like TS create_empty_document, this constructor
/// deliberately omits optional rest_transforms in the DTO; live attachment is
/// a separate caller responsibility. Identity-domain refusal is typed, while
/// invalid clip/document state returns a candidate with Invalid validation.
pub fn create_empty_document(
    rig_identifier: &str,
    ordered_rest: &[RigRestBone],
    clip_name: &str,
    duration_seconds: f64,
) -> Result<AnimationDocument, RigIdentityError> {
    let identity = rig_identity_v1(rig_identifier, ordered_rest)?;
    let context = DocumentCandidateContext {
        rig_identifier,
        live: LiveRigCatalog {
            fingerprint: &identity.fingerprint,
            bones: &identity.bones,
        },
    };
    Ok(revalidate_candidate(
        AnimationDocument {
            schema_version: ANIMATION_DOCUMENT_SCHEMA.into(),
            rig: AnimationRig {
                identifier: rig_identifier.into(),
                fingerprint: identity.fingerprint.clone(),
            },
            bones: identity.bones.clone(),
            rest_transforms: None,
            clip: AnimationClip {
                name: clip_name.into(),
                duration_seconds,
            },
            channels: Vec::new(),
            revision: 1,
            validation: AnimationValidation {
                state: ValidationState::Draft,
                errors: Vec::new(),
            },
        },
        context,
    ))
}

/// Shared pure append-replace operation on a caller-owned candidate. Validation
/// remains the calling constructor/edit/import boundary's responsibility.
pub(crate) fn append_replace_channel(document: &mut AnimationDocument, channel: AnimationChannel) {
    document.channels.retain(|existing| {
        existing.bone_id != channel.bone_id || existing.property != channel.property
    });
    document.channels.push(channel);
}

/// Return a revalidated independent candidate; remove *every* matching
/// (bone_id,property), retain all others in source order, append replacement.
/// Do not change the revision, commit, repair unrelated channels, or drop
/// optional rest metadata. Invalid candidate state is returned for inspection.
pub fn with_animation_channel(
    document: &AnimationDocument,
    channel: AnimationChannel,
    context: DocumentCandidateContext<'_>,
) -> AnimationDocument {
    let mut next = document.clone();
    append_replace_channel(&mut next, channel);
    revalidate_candidate(next, context)
}

/// Convenience entry point equivalent to a prebuilt replacement channel.
pub fn with_channel(
    document: &AnimationDocument,
    bone_id: &str,
    property: AnimationProperty,
    keyframes: Vec<AnimationKeyframe>,
    context: DocumentCandidateContext<'_>,
) -> AnimationDocument {
    with_animation_channel(
        document,
        AnimationChannel {
            bone_id: bone_id.into(),
            property,
            keyframes,
        },
        context,
    )
}
