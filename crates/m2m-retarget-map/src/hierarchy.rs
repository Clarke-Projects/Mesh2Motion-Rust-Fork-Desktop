//! Stable-ID, bounded port of the current TS BoneChainResolver. No matrices,
//! rig mutation or transform retargeting. Parent None means an explicit root of
//! the supplied skeleton forest; no absent parent is treated as root.
use super::{
    category, classify, left, normalized_key, parse_name, raw_tokens, rejects, right, Category,
    MappingError, ParsedName, ResolvedBone, Side, Slot,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GraphBone {
    pub id: u32,
    pub name: String,
    pub parent: Option<u32>,
}
#[derive(Debug, Clone)]
pub struct HierarchyBone {
    pub resolved: ResolvedBone,
    pub parent: Option<u32>,
    pub children: Vec<u32>,
    pub depth: u32,
    pub normalized_name: String,
    pub category: Category,
    pub is_leaf_name: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HierarchyError {
    NameOrIdentity(MappingError),
    MissingParent {
        node: u32,
        parent: u32,
    },
    Cycle,
    ConflictingSide {
        node: u32,
        parent: u32,
    },
    ConflictingHandInference {
        node: u32,
        previous: Slot,
    },
    ConflictingLimbAssignment {
        node: u32,
        first: Slot,
        second: Slot,
    },
    AmbiguousOrdinalTie {
        slot: Slot,
        side: Side,
        nodes: Vec<u32>,
    },
}
impl From<MappingError> for HierarchyError {
    fn from(value: MappingError) -> Self {
        Self::NameOrIdentity(value)
    }
}
fn lateral(side: Side) -> bool {
    matches!(side, Side::Left | Side::Right)
}
fn finger(slot: Slot) -> bool {
    matches!(
        slot,
        Slot::FingerThumb
            | Slot::FingerIndex
            | Slot::FingerMiddle
            | Slot::FingerRing
            | Slot::FingerPinky
    )
}
fn arm_ambiguous(slot: Slot) -> bool {
    matches!(
        slot,
        Slot::Unknown | Slot::Clavicle | Slot::UpperArm | Slot::LowerArm
    )
}
fn leg_ambiguous(slot: Slot) -> bool {
    matches!(slot, Slot::Unknown | Slot::Thigh | Slot::Calf)
}

/// The JS final tie-break is localeCompare, not byte order. The real Spider
/// rig ties on depth/leaf/index for leg_a/b/c/d names. Same-layout lowercase
/// ASCII letters/digits give an unambiguous ordinal order for this corpus.
/// Other punctuation/case/layout ties are refused, not guessed using a host
/// locale (which can vary per renderer/process). This includes e.g. A vs a.
fn safe_tie(a: &str, b: &str) -> bool {
    a.is_ascii()
        && b.is_ascii()
        && a.len() == b.len()
        && a.bytes().zip(b.bytes()).all(|(a, b)| {
            a == b
                || (a.is_ascii_lowercase() && b.is_ascii_lowercase())
                || (a.is_ascii_digit() && b.is_ascii_digit())
        })
}

/// Port graph-only correction rules in the existing deterministic order:
/// parent/depth, side inheritance, named vocabulary, missing-hand inference,
/// anchored limb correction, then per-(slot,side) ordinals. Reject invalid
/// parent graph, mixed/conflicting direction, uncertain ties and conflicting
/// corrections. No first/last-wins graph lookup or cycle workaround.
pub fn resolve_hierarchy(bones: &[GraphBone]) -> Result<Vec<HierarchyBone>, HierarchyError> {
    if bones.is_empty() {
        return Err(MappingError::EmptyRig.into());
    }
    if bones.len() > 4096 {
        return Err(MappingError::TooManyBones.into());
    }
    let mut ids = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut parsed = Vec::new();
    let mut keys = Vec::new();
    for (i, b) in bones.iter().enumerate() {
        if ids.insert(b.id, i).is_some() {
            return Err(MappingError::DuplicateId(b.id).into());
        }
        if !names.insert(&b.name) {
            return Err(MappingError::DuplicateName(b.name.clone()).into());
        }
        let tokens = raw_tokens(&b.name)?;
        if tokens.iter().any(|t| left(t)) && tokens.iter().any(|t| right(t)) {
            return Err(MappingError::ContradictorySide(b.name.clone()).into());
        }
        parsed.push(parse_name(&b.name)?);
        keys.push(normalized_key(&b.name)?);
    }
    let mut children = vec![vec![]; bones.len()];
    let mut parents = vec![None; bones.len()];
    let mut roots = vec![];
    for (i, b) in bones.iter().enumerate() {
        if let Some(p) = b.parent {
            let parent = ids.get(&p).copied().ok_or(HierarchyError::MissingParent {
                node: b.id,
                parent: p,
            })?;
            parents[i] = Some(parent);
            children[parent].push(i);
        } else {
            roots.push(i);
        }
    }
    // Kahn traversal detects every cycle, including detached cycle components.
    let mut queue: VecDeque<_> = roots.iter().copied().collect();
    let mut depth = vec![0u32; bones.len()];
    let mut visits = 0;
    while let Some(i) = queue.pop_front() {
        visits += 1;
        for &child in &children[i] {
            depth[child] = depth[i] + 1;
            queue.push_back(child)
        }
    }
    if visits != bones.len() {
        return Err(HierarchyError::Cycle);
    }
    // Explicit, disconnected trees are legal. The full graph is still checked
    // for missing parents, cycles, and ambiguous semantic slots/ordinals.
    // TS uses stable depth-sort (caller order at equal depth) before side resolution.
    let mut order: Vec<_> = (0..bones.len()).collect();
    order.sort_by_key(|&i| depth[i]);
    let mut sides = vec![Side::Center; bones.len()];
    for i in order {
        let own = parsed[i].side;
        let inherited = parents[i].map(|p| sides[p]).unwrap_or(Side::Center);
        if lateral(own) && lateral(inherited) && own != inherited {
            return Err(HierarchyError::ConflictingSide {
                node: bones[i].id,
                parent: bones[parents[i].expect("lateral inheritance has parent")].id,
            });
        }
        sides[i] = if lateral(own) {
            own
        } else if lateral(inherited) {
            inherited
        } else {
            Side::Center
        };
    }
    let mut slots: Vec<_> = parsed
        .iter()
        .zip(&sides)
        .map(|(p, s)| classify(p, *s))
        .collect();
    let rejected: Vec<_> = slots.iter().map(|s| *s == Slot::Unknown).collect();
    // Same TS caller order: three finger children identify missing hand. An
    // explicitly rejected helper or a confidently named non-hand is refused
    // rather than being promoted. Unknown anatomical synonym with actual
    // ≥3 finger children is the tested existing hierarchy inference.
    for i in 0..bones.len() {
        if slots[i] == Slot::Hand {
            continue;
        }
        if children[i].iter().filter(|&&c| finger(slots[c])).count() >= 3 {
            if slots[i] != Slot::Unknown
                || parsed[i].tokens.iter().any(|t| rejects(t))
                || !lateral(sides[i])
            {
                return Err(HierarchyError::ConflictingHandInference {
                    node: bones[i].id,
                    previous: slots[i],
                });
            }
            slots[i] = Slot::Hand;
        }
    }
    let mut assignments = vec![None; bones.len()];
    let limb = |terminal: usize,
                slots: &mut [Slot],
                assigned: &mut [Option<Slot>],
                targets: &[Slot],
                passthrough: &[Slot],
                ambiguous: fn(Slot) -> bool|
     -> Result<(), HierarchyError> {
        let mut target = 0;
        let mut current = parents[terminal];
        while let Some(i) = current {
            if target >= targets.len() || sides[i] != sides[terminal] {
                break;
            }
            if rejected[i] || passthrough.contains(&slots[i]) {
                current = parents[i];
                continue;
            }
            if !ambiguous(slots[i]) {
                break;
            }
            let wanted = targets[target];
            if let Some(prior) = assigned[i] {
                if prior != wanted {
                    return Err(HierarchyError::ConflictingLimbAssignment {
                        node: bones[i].id,
                        first: prior,
                        second: wanted,
                    });
                }
            }
            slots[i] = wanted;
            assigned[i] = Some(wanted);
            target += 1;
            current = parents[i];
        }
        Ok(())
    };
    for i in 0..bones.len() {
        if slots[i] == Slot::Hand {
            limb(
                i,
                &mut slots,
                &mut assignments,
                &[Slot::LowerArm, Slot::UpperArm, Slot::Clavicle],
                &[Slot::Hand],
                arm_ambiguous,
            )?
        }
        if slots[i] == Slot::Foot {
            limb(
                i,
                &mut slots,
                &mut assignments,
                &[Slot::Calf, Slot::Thigh],
                &[Slot::Foot, Slot::Ball],
                leg_ambiguous,
            )?
        }
    }
    let mut groups: BTreeMap<(Slot, Side), Vec<usize>> = BTreeMap::new();
    for i in 0..bones.len() {
        if slots[i] != Slot::Unknown {
            groups.entry((slots[i], sides[i])).or_default().push(i)
        }
    }
    let ordinal_key =
        |i: usize, p: &[ParsedName]| (depth[i], p[i].is_leaf, p[i].index.unwrap_or(0));
    let mut ordinals = vec![0u32; bones.len()];
    for ((slot, side), group) in &mut groups {
        group.sort_by_key(|&i| ordinal_key(i, &parsed));
        let mut start = 0;
        while start < group.len() {
            let key = ordinal_key(group[start], &parsed);
            let end = (start + 1..group.len())
                .find(|&j| ordinal_key(group[j], &parsed) != key)
                .unwrap_or(group.len());
            // Names tied on numeric evidence must be explicitly safe to order.
            if end - start > 1 {
                let a = &bones[group[start]].name;
                if group[start + 1..end]
                    .iter()
                    .any(|&i| !safe_tie(a, &bones[i].name))
                {
                    return Err(HierarchyError::AmbiguousOrdinalTie {
                        slot: *slot,
                        side: *side,
                        nodes: group[start..end].iter().map(|&i| bones[i].id).collect(),
                    });
                }
                group[start..end].sort_by(|&a, &b| bones[a].name.cmp(&bones[b].name));
            }
            start = end;
        }
        for (ordinal, &i) in group.iter().enumerate() {
            ordinals[i] = (ordinal + 1) as u32
        }
    }
    Ok(bones
        .iter()
        .enumerate()
        .map(|(i, b)| HierarchyBone {
            resolved: ResolvedBone {
                id: b.id,
                name: b.name.clone(),
                side: sides[i],
                slot: slots[i],
                ordinal: ordinals[i],
            },
            parent: b.parent,
            children: children[i].iter().map(|&j| bones[j].id).collect(),
            depth: depth[i],
            normalized_name: keys[i].clone(),
            category: category(slots[i]),
            is_leaf_name: parsed[i].is_leaf,
        })
        .collect())
}
