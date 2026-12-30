//! Presentation of the catalog's known license labels. Unknown, contradictory,
//! or restricted variants never inherit an unrelated permission description.
pub const UNKNOWN_LICENSE: &str =
    "License details are not available yet. Please verify usage terms before redistribution.";

const CC0: &str =
    "Public domain dedication. You can use, modify, and redistribute this asset without attribution.";
const CC_BY: &str =
    "Use is allowed, including commercial use, but attribution to the creator is required.";
const CC_SA: &str =
    "Use and modification are allowed, but derivative works must be shared under the same license.";

fn whitespace(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' |
        '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// Only explicit known labels and supported numeric version suffixes are
/// recognized. The shipped CC-SA abbreviation is retained.
pub fn variation_license_description(name: &str) -> &'static str {
    let normalized = name.trim_matches(whitespace).to_ascii_lowercase();
    let mut parts = normalized
        .split(whitespace)
        .filter(|token| !token.is_empty());
    let Some(mut key) = parts.next() else {
        return UNKNOWN_LICENSE;
    };
    if key == "creative" {
        if parts.next() != Some("commons") {
            return UNKNOWN_LICENSE;
        }
        let Some(next) = parts.next() else {
            return UNKNOWN_LICENSE;
        };
        key = next;
    }
    let version = parts.next();
    if parts.next().is_some() {
        return UNKNOWN_LICENSE;
    }
    match (key, version) {
        ("cc0", None | Some("1.0")) => CC0,
        ("cc-by", None | Some("1.0" | "2.0" | "2.5" | "3.0" | "4.0")) => CC_BY,
        ("cc-sa" | "cc-by-sa", None | Some("1.0" | "2.0" | "2.5" | "3.0" | "4.0")) => CC_SA,
        _ => UNKNOWN_LICENSE,
    }
}
