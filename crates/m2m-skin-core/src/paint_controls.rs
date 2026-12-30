//! Shared deterministic paint control policy; DOM, active rig, real Bone
//! identity, events, UI and gesture lifecycle remain host owned.
#[derive(Debug, Clone, Copy)]
pub struct PaintControlBone<'a> {
    pub original: &'a [u16],
    pub lower: &'a [u16],
    pub child_count: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintControlStage {
    Edit,
    Bound,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintControlError {
    Budget,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaintControlPlan {
    pub leaf: Vec<bool>,
    pub primary_child: Option<usize>,
    /// Actual original catalog indices in exact DOM option order.
    pub options: Vec<usize>,
    /// Actual option index or None for the empty list.
    pub selected_option: Option<usize>,
    /// Active bone name represented by catalog index; edit-stage empty option
    /// strings become null, bound-stage empty strings remain a valid value.
    pub selected_bone: Option<usize>,
}
fn eq_ascii(s: &[u16], pattern: &[u8]) -> bool {
    s.len() == pattern.len() && s.iter().zip(pattern).all(|(&x, &y)| x == u16::from(y))
}
fn includes(s: &[u16], pattern: &[u8]) -> bool {
    s.windows(pattern.len()).any(|x| eq_ascii(x, pattern))
}
pub fn observed_leaf_bone(lower: &[u16], child_count: usize) -> bool {
    child_count == 0 && (includes(lower, b"leaf") || includes(lower, b"tip"))
}
pub fn edit_paintable_bone(bone: PaintControlBone<'_>) -> bool {
    !eq_ascii(bone.original, b"root") && !observed_leaf_bone(bone.lower, bone.child_count)
}
/// Original pre-bind option filtering is intentionally case-sensitive for
/// root; post-bind is case-folded and gives the exact tracking bone exception.
/// Preserve duplicate names, first occurrence, and current selection entirely.
pub fn paint_control_plan(
    bones: &[PaintControlBone<'_>],
    previous: Option<&[u16]>,
    tracking: Option<&[u16]>,
    stage: PaintControlStage,
) -> Result<PaintControlPlan, PaintControlError> {
    if bones.len() > 65_536 {
        return Err(PaintControlError::Budget);
    }
    let mut units = previous
        .map_or(0, <[u16]>::len)
        .saturating_add(tracking.map_or(0, <[u16]>::len));
    for bone in bones {
        units = units
            .saturating_add(bone.original.len())
            .saturating_add(bone.lower.len());
    }
    if units > 256_000 {
        return Err(PaintControlError::Budget);
    }
    let leaf: Vec<bool> = bones
        .iter()
        .map(|b| observed_leaf_bone(b.lower, b.child_count))
        .collect();
    let primary_child = leaf
        .iter()
        .position(|&value| value)
        .or_else(|| (!bones.is_empty()).then_some(0));
    let mut options: Vec<usize> = bones
        .iter()
        .enumerate()
        .filter_map(|(i, &bone)| {
            let eligible = match stage {
                PaintControlStage::Edit => edit_paintable_bone(bone),
                PaintControlStage::Bound => {
                    !eq_ascii(bone.lower, b"root")
                        && (tracking == Some(bone.original)
                            || !observed_leaf_bone(bone.lower, bone.child_count))
                }
            };
            eligible.then_some(i)
        })
        .collect();
    if stage == PaintControlStage::Bound {
        if let Some(tracking) = tracking {
            if !options.iter().any(|&i| bones[i].original == tracking) {
                if let Some(index) = bones.iter().position(|b| b.original == tracking) {
                    options.insert(0, index);
                }
            }
        }
    }
    let find = |name: &[u16]| options.iter().position(|&i| bones[i].original == name);
    let selected_option = previous
        .and_then(find)
        .or_else(|| {
            if stage == PaintControlStage::Bound {
                tracking.and_then(find)
            } else {
                None
            }
        })
        .or_else(|| (!options.is_empty()).then_some(0));
    let selected_bone = selected_option
        .map(|i| options[i])
        .filter(|&i| stage == PaintControlStage::Bound || !bones[i].original.is_empty());
    Ok(PaintControlPlan {
        leaf,
        primary_child,
        options,
        selected_option,
        selected_bone,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintToggle {
    Refused,
    Refresh,
    Changed,
}
/// Project action only; the host remains sole current enable/UI event owner.
pub fn paint_toggle(
    available: bool,
    has_name: bool,
    current: bool,
    requested: bool,
) -> PaintToggle {
    if requested && (!available || !has_name) {
        PaintToggle::Refused
    } else if current == requested {
        PaintToggle::Refresh
    } else {
        PaintToggle::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    #[test]
    fn exact_stage_differences_duplicate_order_and_empty_name() {
        let names = [
            "root",
            "Root",
            "",
            "leg_tip",
            "hips",
            "hips",
            "head_leaf",
            "tip_child",
        ]
        .map(u);
        let lower = [
            "root",
            "root",
            "",
            "leg_tip",
            "hips",
            "hips",
            "head_leaf",
            "tip_child",
        ]
        .map(u);
        let bones: Vec<_> = (0..names.len())
            .map(|i| PaintControlBone {
                original: &names[i],
                lower: &lower[i],
                child_count: if i == 7 { 1 } else { 0 },
            })
            .collect();
        let edit = paint_control_plan(&bones, Some(&[]), None, PaintControlStage::Edit).unwrap();
        assert_eq!(edit.options, vec![1, 2, 4, 5, 7]);
        assert_eq!(edit.selected_option, Some(1));
        assert_eq!(edit.selected_bone, None);
        let bound =
            paint_control_plan(&bones, None, Some(&names[3]), PaintControlStage::Bound).unwrap();
        assert_eq!(bound.options, vec![2, 3, 4, 5, 7]);
        assert_eq!(bound.selected_bone, Some(3));
        let root =
            paint_control_plan(&bones, None, Some(&names[0]), PaintControlStage::Bound).unwrap();
        assert_eq!(root.options, vec![0, 2, 4, 5, 7]);
        assert_eq!(root.selected_bone, Some(0));
        let duplicate =
            paint_control_plan(&bones, Some(&names[5]), None, PaintControlStage::Bound).unwrap();
        assert_eq!(duplicate.selected_bone, Some(4));
    }
    #[test]
    fn toggle_does_not_change_invalid_enable() {
        assert_eq!(paint_toggle(false, true, false, true), PaintToggle::Refused);
        assert_eq!(paint_toggle(true, false, false, true), PaintToggle::Refused);
        assert_eq!(paint_toggle(true, true, false, true), PaintToggle::Changed);
        assert_eq!(
            paint_toggle(false, false, true, false),
            PaintToggle::Changed
        );
        assert_eq!(paint_toggle(true, true, true, true), PaintToggle::Refresh);
    }
}
