use m2m_retarget_map::*;
use serde::Deserialize;
use std::collections::BTreeMap;
#[derive(Deserialize)]
struct Classification {
    side: Side,
    slot: Slot,
    category: Category,
}
#[derive(Deserialize)]
struct NameCase {
    name: String,
    parsed: ParsedName,
    normalized: String,
    classified: Vec<Classification>,
}
#[derive(Deserialize)]
struct Rig {
    bones: Vec<ResolvedBone>,
}
#[derive(Deserialize)]
struct MapCase {
    source: String,
    target: String,
    #[serde(rename = "type")]
    kind: MappingType,
    pairs: Vec<[u32; 2]>,
}
#[derive(Deserialize)]
struct Corpus {
    names: Vec<NameCase>,
    rigs: BTreeMap<String, Rig>,
    mappings: Vec<MapCase>,
}
fn oracle() -> Corpus {
    serde_json::from_str(include_str!("fixtures/ts-oracle.json")).unwrap()
}
#[test]
fn exact_tokenizer_and_rules_match_actual_ts_oracle() {
    let o = oracle();
    let mut classifications = 0;
    for n in &o.names {
        let parsed = parse_name(&n.name).unwrap();
        assert_eq!(parsed, n.parsed, "{}", n.name);
        assert_eq!(normalized_key(&n.name).unwrap(), n.normalized, "{}", n.name);
        for c in &n.classified {
            let slot = classify(&parsed, c.side);
            assert_eq!(slot, c.slot, "{} {:?}", n.name, c.side);
            assert_eq!(category(slot), c.category);
            classifications += 1
        }
    }
    println!(
        "{} names, {} classifications",
        o.names.len(),
        classifications
    )
}
#[test]
fn resolved_stable_id_mappings_match_ts_order() {
    let o = oracle();
    let mut total = 0;
    for m in &o.mappings {
        let s = &o.rigs[&m.source].bones;
        let t = &o.rigs[&m.target].bones;
        assert_eq!(
            detect_type(s, t).unwrap(),
            m.kind,
            "{} -> {}",
            m.source,
            m.target
        );
        let r = map_resolved(s, t, m.kind, &[])
            .unwrap_or_else(|e| panic!("{} -> {}: {e:?}", m.source, m.target));
        let actual: Vec<_> = r.pairs.iter().map(|p| [p.target, p.source]).collect();
        assert_eq!(actual, m.pairs, "{} -> {}", m.source, m.target);
        total += actual.len()
    }
    println!(
        "{} ordered maps, {} stable ID pairs",
        o.mappings.len(),
        total
    )
}
fn bone(id: u32, name: &str, side: Side, slot: Slot, ordinal: u32) -> ResolvedBone {
    ResolvedBone {
        id,
        name: name.into(),
        side,
        slot,
        ordinal,
    }
}
#[test]
fn refuses_ambiguity_and_preserves_existing_pairs() {
    let s = vec![
        bone(1, "tail_01", Side::Center, Slot::Tail, 1),
        bone(2, "tail_02", Side::Center, Slot::Tail, 2),
    ];
    let t = vec![
        bone(10, "Tail.001", Side::Center, Slot::Tail, 1),
        bone(11, "Tail.002", Side::Center, Slot::Tail, 2),
    ];
    let r = map_resolved(&s, &t, MappingType::Custom, &[(11, 1)]).unwrap();
    assert_eq!(
        r.pairs[0],
        Pair {
            source: 1,
            target: 11,
            pass: Pass::Existing
        }
    );
    assert_eq!(
        r.pairs[1],
        Pair {
            source: 2,
            target: 10,
            pass: Pass::Canonical
        }
    );
    assert_eq!(
        map_resolved(&s, &t, MappingType::Custom, &[(10, 1), (11, 1)]),
        Err(MappingError::DuplicateExistingSource)
    );
    let dup = vec![
        bone(1, "same", Side::Center, Slot::Unknown, 0),
        bone(2, "same", Side::Center, Slot::Unknown, 0),
    ];
    assert!(matches!(
        map_resolved(&dup, &t, MappingType::Custom, &[]),
        Err(MappingError::DuplicateName(_))
    ));
    let dup_ord = vec![
        bone(1, "tail_01", Side::Center, Slot::Tail, 1),
        bone(2, "tail_02", Side::Center, Slot::Tail, 1),
    ];
    assert!(matches!(
        map_resolved(&dup_ord, &t, MappingType::Custom, &[]),
        Err(MappingError::AmbiguousOrdinal(..))
    ));
    let dup_id = vec![
        bone(1, "same1", Side::Center, Slot::Unknown, 0),
        bone(1, "same2", Side::Center, Slot::Unknown, 0),
    ];
    assert!(matches!(
        map_resolved(&dup_id, &t, MappingType::Custom, &[]),
        Err(MappingError::DuplicateId(1))
    ));
}
#[test]
fn collision_is_not_guessed_and_opposite_side_not_bound() {
    let src = [
        bone(1, "custom.01", Side::Left, Slot::Unknown, 0),
        bone(2, "custom_1", Side::Left, Slot::Unknown, 0),
    ];
    let dst = [bone(10, "CUSTOM1", Side::Left, Slot::Unknown, 0)];
    let r = map_resolved(&src, &dst, MappingType::Custom, &[]).unwrap();
    assert!(r.pairs.is_empty());
    assert_eq!(r.unmapped[0].reason, UnmappedReason::AmbiguousNormalizedKey);
    let ts = [bone(1, "upperarm_l", Side::Left, Slot::UpperArm, 1)];
    let tt = [
        bone(10, "DEF-upper_arm.L", Side::Left, Slot::UpperArm, 1),
        bone(11, "DEF-upper_armL", Side::Left, Slot::UpperArm, 2),
    ];
    let r = map_resolved(&ts, &tt, MappingType::Rigify, &[]).unwrap();
    assert!(r.pairs.is_empty());
    assert!(r
        .unmapped
        .iter()
        .all(|u| u.reason == UnmappedReason::AmbiguousNormalizedKey));
    let src = [bone(1, "custom.01", Side::Left, Slot::Unknown, 0)];
    let dst = [bone(10, "CUSTOM1", Side::Right, Slot::Unknown, 0)];
    assert!(map_resolved(&src, &dst, MappingType::Custom, &[])
        .unwrap()
        .pairs
        .is_empty());
    // Same literal name can inherit opposite sides from different source graphs.
    let source = [bone(1, "Finger", Side::Left, Slot::Unknown, 0)];
    let target = [bone(10, "Finger", Side::Right, Slot::Unknown, 0)];
    assert!(map_resolved(&source, &target, MappingType::Custom, &[])
        .unwrap()
        .pairs
        .is_empty());
}
#[test]
fn unsupported_names_and_numeric_overflow_refused() {
    assert!(parse_name("").is_err());
    // Explicit control characters and oversized names are still refused.
    assert!(parse_name("bone\0name").is_err());
    assert!(parse_name(&"a".repeat(4097)).is_err());
    // Pure Unicode names now have independently qualified TS semantics.
    assert!(parse_name("蹄").unwrap().tokens.is_empty());
    assert_eq!(normalized_key("蹄").unwrap(), "");
    assert!(parse_name("bone9999999999999999999999999").is_err());
    let src = [bone(1, "leftRightArm", Side::Right, Slot::UpperArm, 1)];
    assert!(matches!(
        map_resolved(&src, &src, MappingType::Custom, &[]),
        Err(MappingError::ContradictorySide(_))
    ));
    assert_eq!(parse_name("shoulder").unwrap().side, Side::Unknown);
    assert_eq!(normalized_key("DEF-thumb.01.L").unwrap(), "thumb1l");
}
