//! Detached pure export-bone-naming operations (M2M-035-EXPORT-NAMING).
//!
//! Reuses the EXISTING canonical Mixamo mapping: `data/template-tables.json`'s
//! `mixamo` table was verified byte-identical to `MixamoMapper.ts` BONE_MAP
//! (65/65 pairs, zero diff, 2026-12-27). The naming contract is EXACT and
//! case-sensitive (`BONE_MAP[source_bone_name]`, no normalization) — distinct
//! from this crate's normalized/loose-key graph pairing — and is preserved
//! here. Pure string operations only; no scene mutation. The TS service
//! `ExportBoneNamingService` remains the scene adapter; expected behaviour is
//! frozen in `FROZEN_ORACLE_NAMING_20261227.json` (29 cases captured from the
//! actual service + Three via vitest, 2026-12-27).
use crate::{tables, MappingError};
use regex::Regex;
use std::sync::LazyLock;

/// JS: `(\.bones\["?)([^\]"]+)("?\])` with global flag — group 1 prefix,
/// group 2 bone name, group 3 suffix; mapped names are spliced back with both.
static BRACKET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(\.bones\["?)([^\]"]+)("?\])"#).expect("valid bracket pattern"));

/// Exact (case-sensitive, no normalization) source bone name -> Mixamo name,
/// reusing the canonical 65-pair template table. Unmapped names yield `None`.
pub fn map_source_bone_name_to_mixamo(name: &str) -> Result<Option<&'static str>, MappingError> {
    Ok(tables()?.mixamo.get(name).map(String::as_str))
}

/// TS `rename_node_path_to_mixamo`: map the whole node path directly; otherwise
/// map only the '/'-separated leaf and rejoin. Unmapped leaves keep the path.
pub fn rename_node_path(node_path: &str) -> Result<String, MappingError> {
    if let Some(mapped) = map_source_bone_name_to_mixamo(node_path)? {
        return Ok(mapped.to_owned());
    }
    let mut parts: Vec<String> = node_path.split('/').map(str::to_owned).collect();
    // `split` never yields an empty iterator, so the leaf always exists.
    let last = parts.len() - 1;
    let leaf = parts[last].clone();
    match map_source_bone_name_to_mixamo(&leaf)? {
        Some(mapped) => {
            parts[last] = mapped.to_owned();
            Ok(parts.join("/"))
        }
        None => Ok(node_path.to_owned()),
    }
}

/// TS `rename_track_name_to_mixamo`: a mapped dot-prefix node path replaces the
/// prefix and RETURNS EARLY (inner `.bones[...]` segments are not renamed);
/// otherwise (no dot, leading dot, or unmapped node path) the global bracketed
/// `.bones["?name"?]` replacement runs over the whole track name. Unmapped
/// bracket names are kept verbatim.
pub fn rename_track_name(track_name: &str) -> Result<String, MappingError> {
    if let Some(first_dot) = track_name.find('.') {
        if first_dot > 0 {
            let (node_path, rest) = track_name.split_at(first_dot);
            let mapped = rename_node_path(node_path)?;
            if mapped != node_path {
                return Ok(format!("{mapped}{rest}"));
            }
        }
    }
    let table = tables()?;
    Ok(BRACKET_RE
        .replace_all(track_name, |caps: &regex::Captures| -> String {
            let name: &str = &caps[2];
            match table.mixamo.get(name) {
                Some(mapped) => {
                    let prefix: &str = &caps[1];
                    let suffix: &str = &caps[3];
                    format!("{prefix}{mapped}{suffix}")
                }
                None => caps[0].to_owned(),
            }
        })
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full canonical-table identity: every template-table pair must resolve
    /// through the exact-lookup API (no duplicated fixture data).
    #[test]
    fn every_canonical_pair_maps_exactly() {
        let table = tables().expect("template tables load");
        assert_eq!(table.mixamo.len(), 65, "canonical table must stay 65 pairs");
        for (source, mixamo) in &table.mixamo {
            assert_eq!(
                map_source_bone_name_to_mixamo(source).expect("table ok"),
                Some(mixamo.as_str()),
                "pair {source} -> {mixamo}"
            );
        }
    }

    /// Frozen-oracle replay: track-name cases captured from the ACTUAL service
    /// (FROZEN_ORACLE_NAMING_20261227.json). Expected strings are the frozen
    /// TS outputs; the lookup contract is exact and case-sensitive.
    const FROZEN_TRACK_CASES: &[(&str, &str)] = &[
        ("pelvis.position", "mixamorigHips.position"),
        ("unknown_bone.position", "unknown_bone.position"),
        ("Pelvis.position", "Pelvis.position"),
        ("pelvis .position", "pelvis .position"),
        ("mixamorigHips.position", "mixamorigHips.position"),
        (
            "Armature/pelvis.position",
            "Armature/mixamorigHips.position",
        ),
        (
            "Armature/Spine/pelvis.position",
            "Armature/Spine/mixamorigHips.position",
        ),
        ("/pelvis.position", "/mixamorigHips.position"),
        ("pelvis/.position", "pelvis/.position"),
        ("Armature/unknown.position", "Armature/unknown.position"),
        (
            ".bones[\"pelvis\"].position",
            ".bones[\"mixamorigHips\"].position",
        ),
        (
            ".bones[pelvis].quaternion",
            ".bones[mixamorigHips].quaternion",
        ),
        (
            ".bones[\"pelvis\"].a.bones[\"spine_01\"].b",
            ".bones[\"mixamorigHips\"].a.bones[\"mixamorigSpine\"].b",
        ),
        (
            ".bones[\"pelvis\"].a.bones[spine_01].b",
            ".bones[\"mixamorigHips\"].a.bones[mixamorigSpine].b",
        ),
        (
            ".bones[\"pelvis].position",
            ".bones[\"mixamorigHips].position",
        ),
        (".bones[].position", ".bones[].position"),
        (
            ".bones[\"unknown\"].position",
            ".bones[\"unknown\"].position",
        ),
        (
            "pelvis.bones[\"spine_01\"].position",
            "mixamorigHips.bones[\"spine_01\"].position",
        ),
        (
            "unknown.bones[\"pelvis\"].position",
            "unknown.bones[\"mixamorigHips\"].position",
        ),
        ("pelvis.", "mixamorigHips."),
        ("position", "position"),
        (".position", ".position"),
        ("", ""),
    ];

    #[test]
    fn frozen_track_corpus_replays_exactly() {
        for (input, expected) in FROZEN_TRACK_CASES {
            assert_eq!(
                rename_track_name(input).expect("table ok"),
                *expected,
                "frozen case {input:?}"
            );
        }
    }

    #[test]
    fn exact_lookup_contract() {
        assert_eq!(
            map_source_bone_name_to_mixamo("pelvis").unwrap(),
            Some("mixamorigHips")
        );
        assert_eq!(
            map_source_bone_name_to_mixamo("head_leaf").unwrap(),
            Some("mixamorigHeadTop_End")
        );
        assert_eq!(
            map_source_bone_name_to_mixamo("pinky_04_leaf_r").unwrap(),
            Some("mixamorigRightHandPinky4")
        );
        // Case sensitivity, trailing space, already-Mixamo names, unknown names:
        assert_eq!(map_source_bone_name_to_mixamo("Pelvis").unwrap(), None);
        assert_eq!(map_source_bone_name_to_mixamo("pelvis ").unwrap(), None);
        assert_eq!(
            map_source_bone_name_to_mixamo("mixamorigHips").unwrap(),
            None
        );
        assert_eq!(
            map_source_bone_name_to_mixamo("unknown_bone").unwrap(),
            None
        );
        assert_eq!(map_source_bone_name_to_mixamo("").unwrap(), None);
    }

    #[test]
    fn node_path_contract() {
        assert_eq!(rename_node_path("pelvis").unwrap(), "mixamorigHips");
        assert_eq!(
            rename_node_path("Armature/pelvis").unwrap(),
            "Armature/mixamorigHips"
        );
        assert_eq!(
            rename_node_path("Armature/Spine/pelvis").unwrap(),
            "Armature/Spine/mixamorigHips"
        );
        assert_eq!(rename_node_path("/pelvis").unwrap(), "/mixamorigHips");
        assert_eq!(rename_node_path("pelvis/").unwrap(), "pelvis/");
        assert_eq!(
            rename_node_path("Armature/unknown").unwrap(),
            "Armature/unknown"
        );
        assert_eq!(rename_node_path("").unwrap(), "");
        assert_eq!(
            rename_node_path("pelvis/spine_01").unwrap(),
            "pelvis/mixamorigSpine"
        );
    }

    /// Early-return asymmetry: a mapped dot prefix short-circuits the bracket
    /// pass, so inner segments keep their source names (frozen TS behaviour).
    #[test]
    fn dot_prefix_early_return_leaves_inner_brackets() {
        let renamed = rename_track_name("pelvis.bones[\"spine_01\"].position").unwrap();
        assert_eq!(renamed, "mixamorigHips.bones[\"spine_01\"].position");
        assert!(
            renamed.contains("spine_01"),
            "inner bracket must NOT be renamed after early return"
        );
    }

    /// Unmapped dot path falls through to the global bracket replacement.
    #[test]
    fn unmapped_dot_path_falls_through_to_brackets() {
        assert_eq!(
            rename_track_name("unknown.bones[\"pelvis\"].position").unwrap(),
            "unknown.bones[\"mixamorigHips\"].position"
        );
    }

    /// Unterminated bracket quote still matches (frozen JS regex behaviour).
    #[test]
    fn unterminated_bracket_quote_maps() {
        assert_eq!(
            rename_track_name(".bones[\"pelvis].position").unwrap(),
            ".bones[\"mixamorigHips].position"
        );
    }

    /// Unicode names pass through untouched (delimiters are ASCII; no
    /// position arithmetic depends on code-unit encoding).
    #[test]
    fn unicode_passthrough() {
        assert_eq!(
            rename_track_name("Knochen.position").unwrap(),
            "Knochen.position"
        );
        assert_eq!(
            rename_track_name(".bones[\"Hips—x\"].position").unwrap(),
            ".bones[\"Hips—x\"].position"
        );
        assert_eq!(
            rename_track_name("Armature/pelvis.position").unwrap(),
            "Armature/mixamorigHips.position"
        );
    }
}
