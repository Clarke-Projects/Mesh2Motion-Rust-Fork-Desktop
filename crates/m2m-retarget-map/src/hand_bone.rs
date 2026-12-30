//! Ordered hand selection for prop mounting and retargeting. Names are taken
//! from the authoritative ordered rig, not guessed from a different catalog.
use super::js_whitespace;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandSide {
    Left,
    Right,
}

const LEFT: &[&str] = &[
    "hand_l",
    "Hand_L",
    "DEF-hand.L",
    "mixamorigLeftHand",
    "LeftHand",
    "Hand.L",
    "hand.L",
];
const RIGHT: &[&str] = &[
    "hand_r",
    "Hand_R",
    "DEF-hand.R",
    "mixamorigRightHand",
    "RightHand",
    "Hand.R",
    "hand.R",
];
const EXCLUDED: &[&str] = &[
    "finger", "thumb", "index", "middle", "ring", "pinky", "twist", "ik", "end",
];

fn delimiter(c: char) -> bool {
    matches!(c, '_' | '.' | '-') || js_whitespace(c)
}

fn has_side_letter(name: &str, letter: char) -> bool {
    let mut previous_is_delimiter = true;
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if previous_is_delimiter
            && c.eq_ignore_ascii_case(&letter)
            && chars.peek().is_none_or(|next| delimiter(*next))
        {
            return true;
        }
        previous_is_delimiter = delimiter(c);
    }
    false
}

/// Preserve both the exact-name priority and first matching original index.
/// Missing bone slots remain in the index domain but cannot be selected.
pub fn resolve_hand_bone(names: &[Option<&str>], side: HandSide) -> Option<usize> {
    let (exact, word, letter) = match side {
        HandSide::Left => (LEFT, "left", 'l'),
        HandSide::Right => (RIGHT, "right", 'r'),
    };
    for candidate in exact {
        if let Some(index) = names.iter().position(|name| *name == Some(candidate)) {
            return Some(index);
        }
    }
    names.iter().position(|name| {
        name.is_some_and(|name| {
            let lower = name.to_lowercase();
            lower.contains("hand")
                && !EXCLUDED.iter().any(|keyword| lower.contains(keyword))
                && (lower.contains(word) || has_side_letter(name, letter))
        })
    })
}
