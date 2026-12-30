//! Pure, standalone retarget hierarchy + mapping and qualified single-joint
//! motion slice. No full clip transform, rig mutation, frontend binding or I/O.
//! Caller supplies stable IDs and explicit parent graph, or resolved metadata.
mod graph_mapping;
pub mod adaptive_chain;
pub mod adaptive_delta;
pub mod reviewed_articulation;
pub mod functional_chains;
pub mod semantic_anchors;
pub mod chain_coverage;
pub mod source_face_region;
pub mod bilateral_anchor;
pub mod chain_refinement;
pub mod adaptive_strain;
pub mod part_surface_contact;
pub mod pose_refinement;
pub mod motion_envelope;
mod hand_bone;
pub use hand_bone::{resolve_hand_bone, HandSide};
mod export_naming;
pub use export_naming::{map_source_bone_name_to_mixamo, rename_node_path, rename_track_name};
mod hierarchy;
pub use graph_mapping::{auto_map_graphs, GraphMapping, GraphMappingError};
pub mod bow_contact_profiles;
pub mod contact_constraint;
pub mod motion;
pub mod retarget_axis_additive;
pub mod retarget_chaintwist;
pub mod retarget_humanchain;
pub mod retarget_joint;
pub mod retarget_math;
pub mod retarget_multiroot;
pub mod retarget_pose;
pub mod retarget_quat;
pub mod retarget_retargeter;
pub mod retarget_rig;
pub mod retarget_rigitem;
pub mod retarget_transform;
pub mod wire;
pub use hierarchy::{resolve_hierarchy, GraphBone, HierarchyBone, HierarchyError};
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Center,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Pelvis,
    Spine,
    Neck,
    Head,
    Clavicle,
    UpperArm,
    LowerArm,
    Hand,
    Thigh,
    Calf,
    Foot,
    Ball,
    #[serde(rename = "finger.thumb")]
    FingerThumb,
    #[serde(rename = "finger.index")]
    FingerIndex,
    #[serde(rename = "finger.middle")]
    FingerMiddle,
    #[serde(rename = "finger.ring")]
    FingerRing,
    #[serde(rename = "finger.pinky")]
    FingerPinky,
    Tail,
    Wing,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Torso,
    Arms,
    Hands,
    Legs,
    Wings,
    Tail,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MappingType {
    Mixamo,
    Rigify,
    Mesh2Motion,
    Custom,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ParsedName {
    pub tokens: Vec<String>,
    pub side: Side,
    pub index: Option<u64>,
    pub is_leaf: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingError {
    UnsupportedName(String),
    NumberOutOfRange(String),
    DuplicateId(u32),
    DuplicateName(String),
    ContradictorySide(String),
    InvalidOrdinal(u32),
    AmbiguousOrdinal(Slot, Side, u32),
    EmptyRig,
    TooManyBones,
    InvalidExistingPair,
    DuplicateExistingTarget,
    DuplicateExistingSource,
    TemplateDataInvalid,
}

const GLUED: &[&str] = &[
    "mixamorig",
    "valvebiped",
    "bip001",
    "bip01",
    "ccbase",
    "cc_base",
];
const SEPARATED: &[&str] = &[
    "def", "org", "mch", "ctrl", "bn", "jnt", "bone", "armature", "b", "j",
];

// JavaScript's non-Unicode /i prefix expressions match ASCII case only;
// Rust's Unicode regex folding would also match e.g. long s. ECMAScript
// whitespace differs from Rust's Unicode White_Space (BOM vs NEL).
fn js_whitespace(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' |
        '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn strip_prefix<'a>(name: &'a str, prefixes: &[&str], glued: bool) -> &'a str {
    for prefix in prefixes {
        let Some(head) = name.get(..prefix.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(prefix) {
            continue;
        }
        let tail = &name[prefix.len()..];
        let separator = tail
            .chars()
            .next()
            .filter(|c| matches!(c, '-' | '_' | '.') || (glued && js_whitespace(*c)));
        if glued || separator.is_some() {
            return &tail[separator.map_or(0, char::len_utf8)..];
        }
    }
    name
}
static CAMEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([a-z])([A-Z])").expect("fixed regex"));
static ACRONYM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Z]+)([A-Z][a-z])").expect("fixed regex"));
static ALPHA_DIGIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z])([0-9])").expect("fixed regex"));
static DIGIT_ALPHA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([0-9])([A-Za-z])").expect("fixed regex"));

fn compound(t: &str) -> Option<&'static [&'static str]> {
    Some(match t {
        "upperarm" => &["upper", "arm"],
        "uparm" => &["up", "arm"],
        "lowerarm" => &["lower", "arm"],
        "loarm" => &["lo", "arm"],
        "forearm" => &["fore", "arm"],
        "upperleg" => &["upper", "leg"],
        "upleg" => &["up", "leg"],
        "lowerleg" => &["lower", "leg"],
        "loleg" => &["lo", "leg"],
        "upperchest" => &["upper", "chest"],
        "toebase" => &["toe", "base"],
        "collarbone" => &["collar", "bone"],
        "headtop" => &["head", "top"],
        "handthumb" => &["hand", "thumb"],
        "handindex" => &["hand", "index"],
        "handmiddle" => &["hand", "middle"],
        "handring" => &["hand", "ring"],
        "handpinky" => &["hand", "pinky"],
        "indexfinger" => &["index", "finger"],
        "middlefinger" => &["middle", "finger"],
        "ringfinger" => &["ring", "finger"],
        "pinkyfinger" => &["pinky", "finger"],
        "thumbfinger" => &["thumb", "finger"],
        _ => return None,
    })
}
fn noise(t: &str) -> bool {
    matches!(
        t,
        "bone"
            | "bones"
            | "jnt"
            | "joint"
            | "joints"
            | "def"
            | "deform"
            | "org"
            | "mch"
            | "f"
            | "skin"
            | "rig"
            | "proximal"
            | "intermediate"
            | "distal"
    )
}
fn left(t: &str) -> bool {
    matches!(t, "l" | "lf" | "lft" | "left")
}
fn right(t: &str) -> bool {
    matches!(t, "r" | "rt" | "rgt" | "right")
}
fn leaf(t: &str) -> bool {
    matches!(t, "end" | "tip" | "leaf" | "nub" | "top")
}
fn digits(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit())
}
fn number(t: &str) -> Result<u64, MappingError> {
    // JS parseInt is an IEEE-754 number; don't guess outside its exact integer range.
    let t = t.trim_start_matches('0');
    if t.is_empty() {
        return Ok(0);
    }
    t.parse::<u64>()
        .ok()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or_else(|| MappingError::NumberOutOfRange(t.to_owned()))
}
fn raw_tokens(name: &str) -> Result<Vec<String>, MappingError> {
    // The existing tokenizer keeps only ASCII alphanumeric tokens after
    // Unicode lowercase conversion. Preserve exact original Unicode names;
    // ambiguous locale-dependent ordinal ties remain a separate refusal.
    if name.trim_matches(js_whitespace).is_empty()
        || name.len() > 4096
        || name
            .bytes()
            .any(|b| b.is_ascii_control() && !b.is_ascii_whitespace())
    {
        return Err(MappingError::UnsupportedName(name.to_owned()));
    }
    let last = name.rsplit(['|', ':']).next().unwrap_or(name);
    let last = if last.is_empty() { name } else { last };
    let glued = strip_prefix(last, GLUED, true);
    let stripped = strip_prefix(glued, SEPARATED, false);
    let use_name = if stripped.trim_matches(js_whitespace).is_empty() {
        last
    } else {
        stripped
    };
    let a = CAMEL.replace_all(use_name, "$1 $2");
    let b = ACRONYM.replace_all(&a, "$1 $2");
    let c = ALPHA_DIGIT.replace_all(&b, "$1 $2");
    let d = DIGIT_ALPHA.replace_all(&c, "$1 $2").to_lowercase();
    let mut result = Vec::new();
    for t in d
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        if let Some(parts) = compound(t) {
            result.extend(parts.iter().map(|s| (*s).to_string()))
        } else {
            result.push(t.to_owned())
        }
    }
    Ok(result)
}
pub fn parse_name(name: &str) -> Result<ParsedName, MappingError> {
    let mut out = ParsedName {
        tokens: vec![],
        side: Side::Unknown,
        index: None,
        is_leaf: false,
    };
    for t in raw_tokens(name)? {
        if left(&t) {
            out.side = Side::Left
        } else if right(&t) {
            out.side = Side::Right
        } else if leaf(&t) {
            out.is_leaf = true
        } else if digits(&t) {
            out.index = Some(number(&t)?)
        } else if !noise(&t) {
            out.tokens.push(t)
        }
    }
    Ok(out)
}
pub fn normalized_key(name: &str) -> Result<String, MappingError> {
    let mut out = String::new();
    for t in raw_tokens(name)? {
        if noise(&t) {
            continue;
        }
        if digits(&t) {
            out.push_str(&number(&t)?.to_string())
        } else {
            out.push_str(&t)
        }
    }
    Ok(out)
}
fn rejects(t: &str) -> bool {
    matches!(
        t,
        "twist"
            | "roll"
            | "helper"
            | "ik"
            | "fk"
            | "pole"
            | "target"
            | "ctrl"
            | "control"
            | "attach"
            | "prop"
            | "weapon"
            | "socket"
            | "camera"
            | "ground"
            | "marker"
            | "tag"
            | "adj"
            | "corrective"
            | "wrinkle"
            | "root"
            | "cog"
            | "reference"
            | "eye"
            | "eyelid"
            | "pupil"
            | "jaw"
            | "tongue"
            | "teeth"
            | "muzzle"
            | "nose"
            | "brow"
            | "cheek"
            | "lip"
            | "chin"
            | "ear"
            | "horn"
            | "breast"
            | "belly"
            | "cloth"
            | "hair"
            | "skirt"
            | "cape"
            | "coat"
            | "tassel"
            | "buckle"
    )
}
/// Exact ordered name rules from BoneSlotVocabulary. Hierarchy-proven effective
/// side is an input, not inferred here. Bare ambiguous slots remain vocabulary
/// classifications, not a proof of anatomical correctness.
pub fn classify(parsed: &ParsedName, effective_side: Side) -> Slot {
    use Slot::*;
    if parsed.tokens.iter().any(|t| rejects(t)) {
        return Unknown;
    }
    let has_side = matches!(effective_side, Side::Left | Side::Right);
    let has = |s: &str| parsed.tokens.iter().any(|t| t == s);
    let any = |a: &[&str]| a.iter().any(|s| has(s));
    let all = |a: &[&str]| a.iter().all(|s| has(s));
    if has_side {
        for (slot, words) in [
            (FingerThumb, &["thumb"][..]),
            (FingerIndex, &["index", "pointer"]),
            (FingerMiddle, &["middle", "mid"]),
            (FingerRing, &["ring"]),
            (FingerPinky, &["pinky", "pink", "little", "small"]),
        ] {
            if any(words) {
                return slot;
            }
        }
    }
    if all(&["fore", "arm"])
        || all(&["lower", "arm"])
        || all(&["lo", "arm"])
        || any(&["elbow", "ulna", "radius"])
    {
        return LowerArm;
    }
    if all(&["upper", "arm"]) || all(&["up", "arm"]) || any(&["humerus", "shldr"]) {
        return UpperArm;
    }
    if all(&["upper", "leg"])
        || all(&["up", "leg"])
        || any(&["thigh", "femur"])
        || (has_side && has("hip"))
    {
        return Thigh;
    }
    if all(&["lower", "leg"])
        || all(&["lo", "leg"])
        || any(&["calf", "shin", "knee", "tibia", "fibula"])
    {
        return Calf;
    }
    if all(&["toe", "base"]) || any(&["ball", "toe", "toes"]) {
        return Ball;
    }
    if any(&["foot", "feet", "ankle"]) {
        return Foot;
    }
    if any(&["hand", "wrist", "palm"]) {
        return Hand;
    }
    if any(&["clavicle", "collar", "scapula", "shoulder"]) {
        return Clavicle;
    }
    if any(&["head", "skull"]) {
        return Head;
    }
    if has("neck") {
        return Neck;
    }
    if all(&["upper", "chest"]) || any(&["spine", "chest", "torso", "abdomen", "ribcage", "waist"])
    {
        return Spine;
    }
    if any(&["pelvis", "hips"]) || (!has_side && has("hip")) {
        return Pelvis;
    }
    if has("tail") {
        return Tail;
    }
    if any(&["wing", "feather", "pinion"]) {
        return Wing;
    }
    if has("arm") {
        return UpperArm;
    }
    if has("leg") {
        return Calf;
    }
    Unknown
}
pub fn category(slot: Slot) -> Category {
    match slot {
        Slot::Pelvis | Slot::Spine | Slot::Neck | Slot::Head => Category::Torso,
        Slot::Clavicle | Slot::UpperArm | Slot::LowerArm | Slot::Hand => Category::Arms,
        Slot::Thigh | Slot::Calf | Slot::Foot | Slot::Ball => Category::Legs,
        Slot::FingerThumb
        | Slot::FingerIndex
        | Slot::FingerMiddle
        | Slot::FingerRing
        | Slot::FingerPinky => Category::Hands,
        Slot::Tail => Category::Tail,
        Slot::Wing => Category::Wings,
        Slot::Unknown => Category::Unknown,
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct ResolvedBone {
    pub id: u32,
    pub name: String,
    pub side: Side,
    pub slot: Slot,
    pub ordinal: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    Existing,
    Exact,
    Canonical,
    Loose,
    Template,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub target: u32,
    pub source: u32,
    pub pass: Pass,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnmappedReason {
    NoMatch,
    AmbiguousNormalizedKey,
    EmptyNormalizedKey,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmapped {
    pub target: u32,
    pub reason: UnmappedReason,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub pairs: Vec<Pair>,
    pub unmapped: Vec<Unmapped>,
}
struct Validated<'a> {
    bones: &'a [ResolvedBone],
    keys: Vec<String>,
}
fn validate(bones: &[ResolvedBone]) -> Result<Validated<'_>, MappingError> {
    // Bound the standalone candidate's name-join work; normal rig corpora are far smaller.
    if bones.len() > 4096 {
        return Err(MappingError::TooManyBones);
    }
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut ord = BTreeSet::new();
    let mut keys = vec![];
    for b in bones {
        if !ids.insert(b.id) {
            return Err(MappingError::DuplicateId(b.id));
        }
        if !names.insert(&b.name) {
            return Err(MappingError::DuplicateName(b.name.clone()));
        }
        let tokens = raw_tokens(&b.name)?;
        if tokens.iter().any(|t| left(t)) && tokens.iter().any(|t| right(t)) {
            return Err(MappingError::ContradictorySide(b.name.clone()));
        }
        let own = parse_name(&b.name)?.side;
        if matches!(own, Side::Left | Side::Right) && own != b.side {
            return Err(MappingError::ContradictorySide(b.name.clone()));
        }
        if b.slot == Slot::Unknown {
            if b.ordinal != 0 {
                return Err(MappingError::InvalidOrdinal(b.id));
            }
        } else {
            if b.ordinal == 0 {
                return Err(MappingError::InvalidOrdinal(b.id));
            }
            if !ord.insert((b.slot, b.side, b.ordinal)) {
                return Err(MappingError::AmbiguousOrdinal(b.slot, b.side, b.ordinal));
            }
        }
        keys.push(normalized_key(&b.name)?);
    }
    Ok(Validated { bones, keys })
}
#[derive(Deserialize)]
struct Tables {
    mixamo: BTreeMap<String, String>,
    rigify: BTreeMap<String, String>,
    core: Vec<String>,
}
static TABLES: LazyLock<Result<Tables, serde_json::Error>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../data/template-tables.json")));
fn tables() -> Result<&'static Tables, MappingError> {
    TABLES
        .as_ref()
        .map_err(|_| MappingError::TemplateDataInvalid)
}
fn detected(source: &Validated<'_>, target: &Validated<'_>) -> Result<MappingType, MappingError> {
    let tables = tables()?;
    let keys: BTreeSet<_> = target.keys.iter().collect();
    if target
        .bones
        .iter()
        .any(|b| b.name.to_ascii_lowercase().contains("mixamorig"))
    {
        return Ok(MappingType::Mixamo);
    }
    let hits = tables
        .core
        .iter()
        .map(|n| normalized_key(n))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .filter(|n| keys.contains(n))
        .count();
    if hits * 5 >= tables.core.len() * 4 {
        return Ok(MappingType::Mixamo);
    }
    if target
        .bones
        .iter()
        .any(|b| b.name.to_ascii_lowercase().starts_with("def-"))
    {
        return Ok(MappingType::Rigify);
    }
    let target_names: BTreeSet<_> = target.bones.iter().map(|b| &b.name).collect();
    Ok(
        if source.bones.iter().all(|b| target_names.contains(&b.name)) {
            MappingType::Mesh2Motion
        } else {
            MappingType::Custom
        },
    )
}
pub fn detect_type(
    source: &[ResolvedBone],
    target: &[ResolvedBone],
) -> Result<MappingType, MappingError> {
    if source.is_empty() || target.is_empty() {
        return Err(MappingError::EmptyRig);
    }
    detected(&validate(source)?, &validate(target)?)
}
fn group_pairs(s: usize, t: usize, slot: Slot) -> Vec<(usize, usize)> {
    let n = s.min(t);
    if n == 0 {
        return vec![];
    }
    if n == 1 {
        return vec![(0, 0)];
    }
    if matches!(slot, Slot::Spine | Slot::Tail | Slot::Wing) {
        (0..n)
            .map(|k| {
                let ratio = k as f64 / (n - 1) as f64;
                (
                    (ratio * (s - 1) as f64).round() as usize,
                    (ratio * (t - 1) as f64).round() as usize,
                )
            })
            .collect()
    } else {
        (0..n).map(|i| (i, i)).collect()
    }
}
fn side_compatible(a: Side, b: Side) -> bool {
    a == b || a == Side::Unknown || b == Side::Unknown
}
type GroupKey = (Slot, Side);
type Groups<'a> = BTreeMap<GroupKey, Vec<&'a ResolvedBone>>;
fn groups<'a>(bones: impl Iterator<Item = &'a ResolvedBone>) -> (Vec<GroupKey>, Groups<'a>) {
    let mut order = vec![];
    let mut m: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for b in bones {
        if b.slot == Slot::Unknown {
            continue;
        }
        let key = (b.slot, b.side);
        if !m.contains_key(&key) {
            order.push(key)
        }
        m.entry(key).or_default().push(b)
    }
    for g in m.values_mut() {
        g.sort_by_key(|b| b.ordinal)
    }
    (order, m)
}
struct Accumulator {
    pairs: Vec<Pair>,
    used_source: BTreeSet<u32>,
    used_target: BTreeSet<u32>,
}
impl Accumulator {
    fn new() -> Self {
        Self {
            pairs: vec![],
            used_source: BTreeSet::new(),
            used_target: BTreeSet::new(),
        }
    }
    fn put(&mut self, t: u32, s: u32, p: Pass) {
        debug_assert!(!self.used_source.contains(&s) && !self.used_target.contains(&t));
        self.used_source.insert(s);
        self.used_target.insert(t);
        self.pairs.push(Pair {
            target: t,
            source: s,
            pass: p,
        })
    }
}
fn counts(keys: &[String]) -> BTreeMap<&str, usize> {
    let mut m = BTreeMap::new();
    for k in keys {
        *m.entry(k.as_str()).or_default() += 1
    }
    m
}
/// Stable-ID candidate preserving TS pass order for valid input. Duplicate raw
/// names/IDs and duplicate ordinals refuse; collisions in loose/template keys
/// leave target(s) unmapped rather than use TS's first-wins behavior. Exact and
/// canonical evidence may still map independently when loose keys collide.
pub fn map_resolved(
    source: &[ResolvedBone],
    target: &[ResolvedBone],
    kind: MappingType,
    existing: &[(u32, u32)],
) -> Result<Report, MappingError> {
    let s = validate(source)?;
    let t = validate(target)?;
    let mut a = Accumulator::new();
    let mut reasons = BTreeMap::new();
    for &(ti, si) in existing {
        if !t.bones.iter().any(|b| b.id == ti) || !s.bones.iter().any(|b| b.id == si) {
            return Err(MappingError::InvalidExistingPair);
        }
        if a.used_source.contains(&si) {
            return Err(MappingError::DuplicateExistingSource);
        }
        if a.used_target.contains(&ti) {
            return Err(MappingError::DuplicateExistingTarget);
        }
        a.put(ti, si, Pass::Existing)
    }
    let sc = counts(&s.keys);
    let tc = counts(&t.keys);
    if matches!(kind, MappingType::Mixamo | MappingType::Rigify) {
        let tables = tables()?;
        let table = if kind == MappingType::Mixamo {
            &tables.mixamo
        } else {
            &tables.rigify
        };
        for sb in s.bones {
            if a.used_source.contains(&sb.id) {
                continue;
            }
            let Some(name) = table.get(&sb.name) else {
                continue;
            };
            let key = normalized_key(name)?;
            if key.is_empty() {
                continue;
            }
            let candidates: Vec<_> = t
                .bones
                .iter()
                .zip(&t.keys)
                .filter(|(_, k)| *k == &key)
                .map(|(b, _)| b)
                .collect();
            if candidates.len() > 1 {
                for b in candidates {
                    reasons.insert(b.id, UnmappedReason::AmbiguousNormalizedKey);
                }
                continue;
            }
            if let Some(tb) = candidates.first() {
                if !a.used_target.contains(&tb.id) && side_compatible(sb.side, tb.side) {
                    a.put(tb.id, sb.id, Pass::Template)
                }
            }
        }
    } else {
        for tb in t.bones {
            if a.used_target.contains(&tb.id) {
                continue;
            }
            if let Some(sb) = s.bones.iter().find(|b| {
                b.name == tb.name
                    && !a.used_source.contains(&b.id)
                    && side_compatible(b.side, tb.side)
            }) {
                a.put(tb.id, sb.id, Pass::Exact)
            }
        }
        let (_, sg) = groups(s.bones.iter().filter(|b| !a.used_source.contains(&b.id)));
        let (order, tg) = groups(t.bones.iter().filter(|b| !a.used_target.contains(&b.id)));
        for key in order {
            let Some(sg) = sg.get(&key) else { continue };
            let tg = &tg[&key];
            for (si, ti) in group_pairs(sg.len(), tg.len(), key.0) {
                a.put(tg[ti].id, sg[si].id, Pass::Canonical)
            }
        }
        for (tb, key) in t.bones.iter().zip(&t.keys) {
            if a.used_target.contains(&tb.id) {
                continue;
            }
            if key.is_empty() {
                reasons.insert(tb.id, UnmappedReason::EmptyNormalizedKey);
                continue;
            }
            if sc.get(key.as_str()).copied().unwrap_or(0) > 1
                || tc.get(key.as_str()).copied().unwrap_or(0) > 1
            {
                reasons.insert(tb.id, UnmappedReason::AmbiguousNormalizedKey);
                continue;
            }
            if let Some(sb) = s
                .bones
                .iter()
                .zip(&s.keys)
                .find(|(b, k)| {
                    *k == key && !a.used_source.contains(&b.id) && side_compatible(b.side, tb.side)
                })
                .map(|(b, _)| b)
            {
                a.put(tb.id, sb.id, Pass::Loose)
            }
        }
    }
    let unmapped = t
        .bones
        .iter()
        .filter(|b| !a.used_target.contains(&b.id))
        .map(|b| Unmapped {
            target: b.id,
            reason: reasons.remove(&b.id).unwrap_or(UnmappedReason::NoMatch),
        })
        .collect();
    Ok(Report {
        pairs: a.pairs,
        unmapped,
    })
}

pub mod retarget_frame;

pub mod retarget_frame_wire;

pub mod rig_assembly_wire;
