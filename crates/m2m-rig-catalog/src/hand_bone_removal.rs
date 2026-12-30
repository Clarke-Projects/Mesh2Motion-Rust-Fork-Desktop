//! Load-time hand-bone simplification kernel, ported from
//! `mesh2motion-app/src/lib/processes/load-skeleton/HandHelper.ts`
//! (`modify_hand_skeleton`). Pure string-classification decision: given a bone
//! name and a UI hand-skeleton type, decide whether that bone is stripped from
//! the loaded armature before skinning. The Three.js shell (armature traverse +
//! `bone.parent.remove`) stays in TypeScript and calls this per bone.
//!
//! # Frozen oracle
//! `tests/fixtures/hand_helper_oracle_frozen.json` — captured by running the
//! ACTUAL TypeScript `modify_hand_skeleton` against a synthetic Three `Bone`
//! armature for every (hand_type, bone_name) pair: 4 hand types x 44 adversarial
//! names = 176 entries. Parity is enforced bit-exactly by `tests/hand_helper_oracle.rs`.
//!
//! # Frozen quirks (preserved from the TS source — parity is the contract, these
//! are NOT bugs to fix here)
//! * `is_end_tip_bone` matches the substring **`"leaf"`**, even though its comment
//!   claims `'tip'`/`'end'`/`'3'`. Bones named `*_tip` are therefore NOT tips and
//!   survive SimplifiedHand.
//! * The `ThumbAndIndex` comment says "keep thumb and index", but the code keeps
//!   **thumb and middle** (`!is_thumb && !is_middle`): `finger_index` is REMOVED,
//!   `finger_middle` is kept. The oracle froze the code, not the comment.
//! * `AllFingers` has no switch case in the TS source -> removes nothing.
//! * `SingleBone` additionally removes middle-finger bones whose lowercased name
//!   contains `02`, `03`, or `04` (but not `01`/`05`).
//! * Foot bones (`foot`/`toe`/`ball`) are NOT in the hand pattern list -> always
//!   kept. This differs from [`crate`]'s sibling `m2m_skin_core::bone_classifier`,
//!   whose `Extremity` category DOES include foot/toe/ball.
//! * A palm bone (`*hand*`) is always kept, even when it also contains thumb/leaf
//!   substrings (e.g. `hand_thumb_leaf`).
//! * Bone names are lowercased once (ECMAScript `toLowerCase`). ASCII bone names —
//!   the Mixamo/rig reality — make this identical for ASCII; the browser path
//!   consumes its exact ECMAScript lowercase UTF-16 observation.
//!
//! # Distinct lanes (do not conflate)
//! * [`m2m_skin_core::bone_classifier`] — broad skinning categories
//!   (Torso/Limb/Extremity/Root/Other); a different substring set and purpose.
//! * `m2m_retarget_map`'s HandBoneResolver — retarget bone mapping.
//!
//! This module is load-time skeleton *simplification* by UI hand type.

use crate::HandSkeletonType;

/// Maximum observed graph extent and total original + lowercase name units.
pub const MAX_HAND_BONES: usize = 65_536;
pub const MAX_HAND_NAME_UNITS: usize = 256_000;

/// The browser supplies its actual ECMAScript lowercase UTF-16 observation.
/// ASCII substring rules work on exact units, including isolated surrogates.
const HAND_PATTERNS: [&[u8]; 7] = [
    b"hand", b"finger", b"thumb", b"index", b"middle", b"ring", b"pinky",
];
fn contains_ascii(lower: &[u16], pattern: &[u8]) -> bool {
    lower.windows(pattern.len()).any(|window| {
        window
            .iter()
            .zip(pattern)
            .all(|(&unit, &byte)| unit == u16::from(byte))
    })
}

/// Native caller convenience; the browser path supplies the already-observed
/// lowercase units instead of assuming Rust and ECMAScript casing coincide.
pub fn should_remove_hand_bone(bone_name: &str, hand_type: HandSkeletonType) -> bool {
    should_remove_observed_hand_bone(
        &bone_name.to_lowercase().encode_utf16().collect::<Vec<_>>(),
        hand_type,
    )
}

/// The sole pure decision, shared by native and live WASM callers.
pub fn should_remove_observed_hand_bone(lower: &[u16], hand_type: HandSkeletonType) -> bool {
    let has = |pattern: &[u8]| contains_ascii(lower, pattern);
    if !HAND_PATTERNS.iter().any(|pattern| has(pattern)) || has(b"hand") {
        return false;
    }
    match hand_type {
        HandSkeletonType::AllFingers => false,
        // Existing code keeps thumb + middle, not the comment's thumb + index.
        HandSkeletonType::ThumbAndIndex => (!has(b"thumb") && !has(b"middle")) || has(b"leaf"),
        HandSkeletonType::SimplifiedHand => has(b"leaf"),
        HandSkeletonType::SingleBone => {
            !has(b"middle") || has(b"leaf") || has(b"02") || has(b"03") || has(b"04")
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandRemovalBudget;

/// Observe all names first. Return strictly ordered unique traversal indices.
/// No host scene mutation occurs if the receipt cannot be produced.
pub fn observed_hand_removal_plan(
    names: &[(&[u16], &[u16])],
    hand_type: HandSkeletonType,
) -> Result<Vec<usize>, HandRemovalBudget> {
    if names.len() > MAX_HAND_BONES
        || names
            .iter()
            .try_fold(0usize, |total, (original, lower)| {
                total.checked_add(original.len())?.checked_add(lower.len())
            })
            .is_none_or(|n| n > MAX_HAND_NAME_UNITS)
    {
        return Err(HandRemovalBudget);
    }
    Ok(names
        .iter()
        .enumerate()
        .filter_map(|(index, (_, lower))| {
            should_remove_observed_hand_bone(lower, hand_type).then_some(index)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_observed_units_and_ordered_unique_plan() {
        let index = [
            0xd800,
            b'i' as u16,
            b'n' as u16,
            b'd' as u16,
            b'e' as u16,
            b'x' as u16,
        ];
        let leaf: Vec<u16> = "finger_ring_leaf".encode_utf16().collect();
        let palm: Vec<u16> = "hand_thumb_leaf".encode_utf16().collect();
        let names = [
            (index.as_slice(), index.as_slice()),
            (&leaf[..], &leaf[..]),
            (&palm[..], &palm[..]),
            (&leaf[..], &leaf[..]),
        ];
        assert_eq!(
            observed_hand_removal_plan(&names, HandSkeletonType::ThumbAndIndex),
            Ok(vec![0, 1, 3])
        );
        assert_eq!(
            observed_hand_removal_plan(&names, HandSkeletonType::SimplifiedHand),
            Ok(vec![1, 3])
        );
        assert_eq!(
            observed_hand_removal_plan(&names, HandSkeletonType::AllFingers),
            Ok(vec![])
        );
        let oversized = vec![0u16; MAX_HAND_NAME_UNITS / 2 + 1];
        assert_eq!(
            observed_hand_removal_plan(&[(&oversized, &oversized)], HandSkeletonType::AllFingers),
            Err(HandRemovalBudget)
        );
    }

    #[test]
    fn all_fingers_never_removes() {
        for name in [
            "finger_ring",
            "index_leaf",
            "middle_03",
            "thumb",
            "pinky",
            "hand",
        ] {
            assert!(
                !should_remove_hand_bone(name, HandSkeletonType::AllFingers),
                "AllFingers must keep {name}"
            );
        }
    }

    #[test]
    fn tip_keyword_is_leaf_not_tip() {
        assert!(should_remove_hand_bone(
            "index_leaf",
            HandSkeletonType::SimplifiedHand
        ));
        assert!(!should_remove_hand_bone(
            "index_tip",
            HandSkeletonType::SimplifiedHand
        ));
    }

    #[test]
    fn thumb_and_index_keeps_thumb_and_middle_per_code_not_comment() {
        let ht = HandSkeletonType::ThumbAndIndex;
        assert!(!should_remove_hand_bone("finger_thumb", ht));
        assert!(!should_remove_hand_bone("finger_middle", ht));
        assert!(should_remove_hand_bone("finger_index", ht));
        assert!(should_remove_hand_bone("finger_ring", ht));
        assert!(should_remove_hand_bone("finger_pinky", ht));
        // a thumb that is also a leaf tip is removed
        assert!(should_remove_hand_bone("thumb_leaf", ht));
    }

    #[test]
    fn single_bone_numeric_suffixes() {
        let ht = HandSkeletonType::SingleBone;
        assert!(!should_remove_hand_bone("middle", ht));
        assert!(!should_remove_hand_bone("middle_01", ht));
        assert!(should_remove_hand_bone("middle_02", ht));
        assert!(should_remove_hand_bone("middle_03", ht));
        assert!(should_remove_hand_bone("middle_04", ht));
        assert!(!should_remove_hand_bone("middle_05", ht));
        // non-middle hand bones are removed outright
        assert!(should_remove_hand_bone("thumb", ht));
        assert!(should_remove_hand_bone("ring", ht));
    }

    #[test]
    fn palm_guard_and_foot_exclusion() {
        let ht = HandSkeletonType::SingleBone;
        assert!(!should_remove_hand_bone("hand", ht));
        assert!(!should_remove_hand_bone("palm", ht));
        assert!(!should_remove_hand_bone("hand_thumb_leaf", ht));
        // foot bones are not hand bones
        for name in ["foot", "toe", "toe_01", "ball"] {
            assert!(!should_remove_hand_bone(name, ht), "{name} must be kept");
        }
    }

    #[test]
    fn case_insensitive() {
        assert!(should_remove_hand_bone(
            "Middle_03",
            HandSkeletonType::SingleBone
        ));
        assert!(!should_remove_hand_bone(
            "HAND",
            HandSkeletonType::SingleBone
        ));
    }
}
