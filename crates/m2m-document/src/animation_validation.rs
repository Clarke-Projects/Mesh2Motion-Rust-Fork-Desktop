//! Pure animation bone-name validation core.
//!
//! Port of the pure logic of
//! `mesh2motion-app/src/lib/processes/animations-listing/CustomAnimationValidation.ts`
//! (migration ledger row `TS_LITERAL_DIALOG_CORRECTED_PORT_OPEN`). The DOM
//! branch (`handle_import_error` -> `ModalDialog`) and the Three types
//! (`AnimationClip` / `SkinnedMesh`) stay host-side: the host supplies the raw
//! skeleton bone names and the `(clip_name, track_name)` track observations, and
//! this kernel owns every extraction / set / ordering / formatting decision.
//!
//! Parity is verified against the frozen oracle captured from the ACTUAL
//! TypeScript in `tests/animation_validation_oracle.rs`
//! (`fixtures/animation-validation-oracle.json`).
//!
//! # Lowercasing boundary
//!
//! This kernel applies Rust [`str::to_lowercase`], which is identical to JS
//! `String.prototype.toLowerCase` for ASCII and for simple-casing BMP
//! characters (accented Latin/Greek/Cyrillic); the frozen oracle verifies those.
//! Exotic Unicode special casing (Turkish/Lithuanian dotless-i, final sigma) and
//! astral surrogate-ordering edges lie outside the verified class. Full Unicode
//! fidelity would require the host to supply the JS lowercased observation the
//! way `animation_utility::ObservedTrackName` does; that is a deliberate,
//! documented boundary, not a silent gap.
//!
//! # Ordering
//!
//! Bone-name set differences are `.sort()`ed exactly as the source does. Rust's
//! `BTreeSet`/`BTreeMap` ordering is UTF-8 byte order, which equals JS UTF-16
//! code-unit ordering for ASCII and BMP; the oracle confirms it on the captured
//! cases. The per-bone clip lists preserve JS `Set` insertion order (first
//! occurrence wins, duplicates dropped) because the mismatch report joins them
//! in that order.

use std::collections::{BTreeMap, BTreeSet};

/// The three track-name properties the source recognises, in source order.
const PROPERTIES: [&str; 3] = ["quaternion", "position", "scale"];

/// Message of the plain `Error` the source throws when there is no skinned mesh
/// to validate against (checked before any bone extraction).
const NO_SKINNED_MESHES: &str = "No skinned meshes available to validate animations.";

/// Message of the `NoAnimationsError` the source throws when no track yields a
/// bone name.
const NO_ANIMATIONS: &str = "We couldn't find any animation tracks in this file.";

/// Prefix of the `IncompatibleSkeletonError` message on a bone-name mismatch.
const MISMATCH_PREFIX: &str = "Bone names don't match the Mesh2Motion rig:\n";

/// Outcome of [`validate_bones_match`], mirroring exactly what the source
/// throws (or does not throw).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationOutcome {
    /// No skinned mesh was supplied: plain `Error`, raised before extraction.
    NoSkinnedMeshes { message: String },
    /// No track produced a bone name: `NoAnimationsError`.
    NoAnimations { message: String },
    /// Bone names differ: `IncompatibleSkeletonError` with the formatted report.
    Mismatch { message: String },
    /// Every target bone is covered and nothing extra appears: no throw.
    Match,
}

/// Mirrors `CustomAnimationValidation.extract_bone_name_from_track`.
///
/// Returns the lowercased bone name, or `None` when the track name does not end
/// in `.quaternion` / `.position` / `.scale`. The bracketed form
/// (`.bones[<name>].<property>`) is tried first, then the simple `Name.<property>`
/// form; the first that matches wins, exactly like the two ordered regexes.
pub fn extract_bone_name_from_track(track_name: &str) -> Option<String> {
    extract_bones_bracket(track_name)
        .or_else(|| extract_simple(track_name))
        .map(str::to_lowercase)
}

/// Mirrors the first regex `/\.bones\[([^\]]+)\]\.(?:quaternion|position|scale)$/`.
///
/// Scans left-to-right for `.bones[`; at each occurrence the capture is the run
/// of characters up to the first `]` (at least one), and the match succeeds only
/// when the remainder after that `]` is exactly `.` plus one property and end of
/// string. This reproduces the regex engine's leftmost-acceptable-match
/// behaviour, including nested `.bones[` and empty-bracket refusals.
fn extract_bones_bracket(track_name: &str) -> Option<&str> {
    const MARKER: &str = ".bones[";
    let mut rest = track_name;
    while let Some(pos) = rest.find(MARKER) {
        let after_marker = &rest[pos + MARKER.len()..];
        if let Some(bracket) = after_marker.find(']') {
            if bracket > 0 {
                let content = &after_marker[..bracket];
                let remainder = &after_marker[bracket + 1..];
                if matches!(remainder, ".quaternion" | ".position" | ".scale") {
                    return Some(content);
                }
            }
        }
        // This occurrence cannot complete the pattern; advance past its first
        // character and try the next `.bones[` occurrence.
        rest = &rest[pos + 1..];
    }
    None
}

/// Mirrors the second regex `/^([^.]+)\.(?:quaternion|position|scale)$/`.
///
/// The whole string must be `Name.property` where `Name` is one or more
/// non-dot characters (up to the first dot) and `property` is exactly one of the
/// three properties with nothing after it.
fn extract_simple(track_name: &str) -> Option<&str> {
    let dot = track_name.find('.')?;
    let name = &track_name[..dot];
    if name.is_empty() {
        return None;
    }
    let remainder = &track_name[dot + 1..];
    if matches!(remainder, "quaternion" | "position" | "scale") {
        Some(name)
    } else {
        None
    }
}

/// Mirrors `get_animation_bones_by_clip`: bone name -> clip names in first-seen
/// order with duplicates dropped (the JS `Set` semantics the report relies on).
pub fn animation_bone_map(tracks: &[(String, String)]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (clip_name, track_name) in tracks {
        if let Some(bone) = extract_bone_name_from_track(track_name) {
            let clips = map.entry(bone).or_default();
            if !clips.iter().any(|seen| seen == clip_name) {
                clips.push(clip_name.clone());
            }
        }
    }
    map
}

/// Mirrors `format_bone_mismatch_details` byte for byte, including the `•`
/// bullet, the `', '` joins and the `'unknown'` fallback for a bone absent from
/// the map.
pub fn format_bone_mismatch_details(
    missing_from_animation: &[String],
    extra_in_animation: &[String],
    animation_bone_map: &BTreeMap<String, Vec<String>>,
) -> String {
    let mut details = String::new();

    if !missing_from_animation.is_empty() {
        details.push_str("Missing from animation (in Mesh2Motion but not animation):\n");
        details.push_str(&missing_from_animation.join(", "));
    }

    if !extra_in_animation.is_empty() {
        if !details.is_empty() {
            details.push_str("\n\n");
        }
        details.push_str("Extra in animation (in animation but not in Mesh2Motion):\n");
        for bone in extra_in_animation {
            let clip_names = animation_bone_map
                .get(bone)
                .map(|clips| clips.join(", "))
                .unwrap_or_else(|| "unknown".to_string());
            details.push_str("\n  \u{2022} ");
            details.push_str(bone);
            details.push_str(" (in: ");
            details.push_str(&clip_names);
            details.push(')');
        }
    }

    details
}

/// Core of `validate_animation_bones_match`.
///
/// `skinned_mesh_bone_names` holds one bone-name list per skinned mesh (an empty
/// outer slice means "no skinned mesh", the source's first guard). `tracks` are
/// `(clip_name, track_name)` pairs in clip-then-track iteration order. Lowercases
/// target bones, extracts animation bones, computes the sorted missing/extra
/// difference, and returns exactly the outcome the source would throw.
pub fn validate_bones_match(
    skinned_mesh_bone_names: &[Vec<String>],
    tracks: &[(String, String)],
) -> ValidationOutcome {
    if skinned_mesh_bone_names.is_empty() {
        return ValidationOutcome::NoSkinnedMeshes {
            message: NO_SKINNED_MESHES.to_string(),
        };
    }

    let target: BTreeSet<String> = skinned_mesh_bone_names
        .iter()
        .flatten()
        .map(|name| name.to_lowercase())
        .collect();

    let bone_to_clips = animation_bone_map(tracks);
    if bone_to_clips.is_empty() {
        return ValidationOutcome::NoAnimations {
            message: NO_ANIMATIONS.to_string(),
        };
    }

    // BTreeSet/BTreeMap iterate in sorted order, matching the source's `.sort()`.
    let missing: Vec<String> = target
        .iter()
        .filter(|bone| !bone_to_clips.contains_key(*bone))
        .cloned()
        .collect();
    let extra: Vec<String> = bone_to_clips
        .keys()
        .filter(|bone| !target.contains(*bone))
        .cloned()
        .collect();

    if !missing.is_empty() || !extra.is_empty() {
        let details = format_bone_mismatch_details(&missing, &extra, &bone_to_clips);
        return ValidationOutcome::Mismatch {
            message: format!("{MISMATCH_PREFIX}{details}"),
        };
    }

    ValidationOutcome::Match
}

/// Exposes the property list for tests/consumers without leaking internals.
pub const fn recognized_properties() -> [&'static str; 3] {
    PROPERTIES
}
