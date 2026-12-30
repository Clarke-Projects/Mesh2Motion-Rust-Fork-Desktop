//! Shared exact original paint name matching and fallback rules. The host
//! observes browser lowercase UTF-16 and actual Three bone parent identity.
//! Rust owns every pattern, first-match and exact original-case decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintSide {
    Left,
    Right,
}
#[derive(Debug, Clone, Copy)]
pub struct PaintName<'a> {
    pub original: &'a [u16],
    pub lower: &'a [u16],
    pub parent: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintNameError {
    Budget,
    InvalidParent,
}
fn eq_ascii(s: &[u16], pattern: &[u8]) -> bool {
    s.len() == pattern.len() && s.iter().zip(pattern).all(|(&x, &y)| x == u16::from(y))
}
fn starts(s: &[u16], pattern: &[u8]) -> bool {
    s.get(..pattern.len()).is_some_and(|x| eq_ascii(x, pattern))
}
fn ends(s: &[u16], pattern: &[u8]) -> bool {
    s.len()
        .checked_sub(pattern.len())
        .is_some_and(|i| eq_ascii(&s[i..], pattern))
}
fn includes(s: &[u16], pattern: &[u8]) -> bool {
    s.windows(pattern.len()).any(|x| eq_ascii(x, pattern))
}
fn separator(x: u16) -> bool {
    matches!(x, 95 | 46 | 45) // underscore, dot, hyphen
}
fn short_side(s: &[u16], ch: u16) -> bool {
    s == [ch]
        || (s.len() >= 2
            && ((s[0] == ch && separator(s[1]))
                || (s[s.len() - 1] == ch && separator(s[s.len() - 2]))))
}
pub fn paint_bone_side(lower: &[u16]) -> Option<PaintSide> {
    // Preserve original precedence: left/right substring before short forms.
    if includes(lower, b"left") {
        Some(PaintSide::Left)
    } else if includes(lower, b"right") {
        Some(PaintSide::Right)
    } else if short_side(lower, u16::from(b'l')) {
        Some(PaintSide::Left)
    } else if short_side(lower, u16::from(b'r')) {
        Some(PaintSide::Right)
    } else {
        None
    }
}
/// Same shared Utility.calculate_bone_base_name: strip one underscore suffix,
/// then one underscore prefix. Dot/hyphen are intentionally only side tests.
pub fn paint_bone_base_name(mut lower: &[u16]) -> &[u16] {
    for suffix in [b"_r".as_slice(), b"_l", b"_right", b"_left"] {
        if ends(lower, suffix) {
            lower = &lower[..lower.len() - suffix.len()];
            break;
        }
    }
    for prefix in [b"r_".as_slice(), b"l_", b"right_", b"left_"] {
        if starts(lower, prefix) {
            lower = &lower[prefix.len()..];
            break;
        }
    }
    lower
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintNamePlan {
    pub target: Option<usize>,
    pub side: Option<PaintSide>,
    pub mirror: Option<usize>,
    pub fallback: Option<usize>,
    pub mirror_fallback: Option<usize>,
    pub edit_base_match: Option<usize>,
}
fn head(lower: &[u16]) -> bool {
    eq_ascii(lower, b"head")
        || [b"def-head".as_slice(), b"def_head", b"def.head"]
            .iter()
            .any(|x| eq_ascii(lower, x))
}
pub fn paint_name_plan(
    source: PaintName<'_>,
    bones: &[PaintName<'_>],
) -> Result<PaintNamePlan, PaintNameError> {
    const MAX_NAMES: usize = 65_536;
    const MAX_UNITS: usize = 256_000;
    if bones.len() > MAX_NAMES {
        return Err(PaintNameError::Budget);
    }
    let mut units = source.original.len().saturating_add(source.lower.len());
    for name in bones {
        units = units
            .saturating_add(name.original.len())
            .saturating_add(name.lower.len());
        if name.parent.is_some_and(|i| i >= bones.len()) {
            return Err(PaintNameError::InvalidParent);
        }
    }
    if units > MAX_UNITS {
        return Err(PaintNameError::Budget);
    }
    let target = bones
        .iter()
        .position(|name| name.original == source.original);
    let side = paint_bone_side(source.lower);
    let base = paint_bone_base_name(source.lower);
    let opposite = side.map(|s| match s {
        PaintSide::Left => PaintSide::Right,
        PaintSide::Right => PaintSide::Left,
    });
    let mirror = opposite.and_then(|wanted| {
        bones.iter().position(|name| {
            name.original != source.original
                && paint_bone_base_name(name.lower) == base
                && paint_bone_side(name.lower) == Some(wanted)
        })
    });
    // Skeleton editing has a deliberately different original policy: first
    // different name with the same base, regardless of side category.
    let edit_base_match = bones.iter().position(|name| {
        name.original != source.original && paint_bone_base_name(name.lower) == base
    });
    let fallback = paint_fallback(source.original, bones);
    let mirror_fallback = mirror.map_or(fallback, |i| paint_fallback(bones[i].original, bones));
    Ok(PaintNamePlan {
        target,
        side,
        mirror,
        fallback,
        mirror_fallback,
        edit_base_match,
    })
}

fn paint_fallback(original: &[u16], bones: &[PaintName<'_>]) -> Option<usize> {
    let parent = bones
        .iter()
        .find(|name| name.original == original)
        .and_then(|name| name.parent)
        .filter(|&i| !eq_ascii(bones[i].original, b"root"));
    parent
        .or_else(|| {
            // Original uses the first head only; if it is the target, fall
            // through to the first non-root, different original name.
            bones
                .iter()
                .position(|name| head(name.lower))
                .filter(|&i| bones[i].original != original)
        })
        .or_else(|| {
            bones
                .iter()
                .position(|name| !eq_ascii(name.original, b"root") && name.original != original)
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    #[test]
    fn exact_patterns_and_odd_precedence() {
        assert_eq!(paint_bone_side(&u("r_left_arm")), Some(PaintSide::Left));
        assert_eq!(paint_bone_side(&u("arm.r")), Some(PaintSide::Right));
        assert_eq!(paint_bone_side(&u("arm_l\n")), None);
        assert!(paint_bone_base_name(&u("arm.r")) == u("arm.r"));
        assert!(paint_bone_base_name(&u("right_arm_l")) == u("arm"));
        assert!(paint_bone_base_name(&[0xD800, 95, 108]) == [0xD800]);
    }
    #[test]
    fn first_duplicate_parent_and_distinct_edit_matching() {
        let originals = ["root", "arm_l", "Arm_l", "arm_r", "head", "head"].map(u);
        let lowers = ["root", "arm_l", "arm_l", "arm_r", "head", "head"].map(u);
        let bones: Vec<_> = (0..originals.len())
            .map(|i| PaintName {
                original: &originals[i],
                lower: &lowers[i],
                parent: match i {
                    1 => Some(0),
                    2 => Some(4),
                    _ => None,
                },
            })
            .collect();
        let out = paint_name_plan(bones[1], &bones).unwrap();
        assert_eq!(out.mirror, Some(3));
        assert_eq!(out.edit_base_match, Some(2));
        assert_eq!(out.fallback, Some(4));
        assert_eq!(paint_name_plan(bones[2], &bones).unwrap().fallback, Some(4));
    }
}
