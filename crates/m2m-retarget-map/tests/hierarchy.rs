use m2m_retarget_map::*;
use serde::Deserialize;
use std::collections::BTreeMap;
#[derive(Deserialize)]
struct Expected {
    id: u32,
    name: String,
    side: Side,
    slot: Slot,
    ordinal: u32,
    normalized: String,
    depth: u32,
    is_leaf_name: bool,
    category: Category,
    children: Vec<u32>,
}
#[derive(Deserialize)]
struct Rig {
    graph: Vec<GraphBone>,
    bones: Vec<Expected>,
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
    rigs: BTreeMap<String, Rig>,
    mappings: Vec<MapCase>,
}
fn oracle() -> Corpus {
    serde_json::from_str(include_str!("fixtures/ts-oracle.json")).unwrap()
}
#[test]
fn hierarchy_and_mapping_exact_actual_ts_corpus() {
    let o = oracle();
    let mut count = 0;
    let mut resolved = BTreeMap::new();
    for (name, rig) in &o.rigs {
        let r = resolve_hierarchy(&rig.graph).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
        assert_eq!(r.len(), rig.bones.len());
        for ((g, a), e) in rig.graph.iter().zip(&r).zip(&rig.bones) {
            let at = format!("{name}/{}", a.resolved.name);
            assert_eq!(a.resolved.id, e.id, "{at}");
            assert_eq!(a.resolved.name, e.name, "{at}");
            assert_eq!(a.resolved.side, e.side, "{at}");
            assert_eq!(a.resolved.slot, e.slot, "{at}");
            assert_eq!(a.resolved.ordinal, e.ordinal, "{at}");
            assert_eq!(a.normalized_name, e.normalized, "{at}");
            assert_eq!(a.depth, e.depth, "{at}");
            assert_eq!(a.category, e.category, "{at}");
            assert_eq!(a.is_leaf_name, e.is_leaf_name, "{at}");
            assert_eq!(a.children, e.children, "{at}");
            assert_eq!(a.parent, g.parent, "{at}");
            count += 1
        }
        resolved.insert(name, r.into_iter().map(|b| b.resolved).collect::<Vec<_>>());
    }
    let mut pairs = 0;
    for m in &o.mappings {
        let s = &resolved[&m.source];
        let t = &resolved[&m.target];
        assert_eq!(detect_type(s, t).unwrap(), m.kind);
        let r = map_resolved(s, t, m.kind, &[]).unwrap();
        let actual: Vec<_> = r.pairs.iter().map(|p| [p.target, p.source]).collect();
        assert_eq!(actual, m.pairs, "{} -> {}", m.source, m.target);
        pairs += actual.len();
    }
    println!(
        "{} graphs / {} hierarchy rows / {} ordered maps / {} pairs",
        o.rigs.len(),
        count,
        o.mappings.len(),
        pairs
    );
}
#[test]
fn explicit_multi_root_forests_match_actual_typescript_oracle() {
    let o: Corpus = serde_json::from_str(include_str!("fixtures/ts-forest-oracle.json")).unwrap();
    for (name, rig) in &o.rigs {
        let r = resolve_hierarchy(&rig.graph).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(rig.graph.iter().filter(|b| b.parent.is_none()).count() > 1);
        assert_eq!(r.len(), rig.bones.len());
        for (a, e) in r.iter().zip(&rig.bones) {
            assert_eq!(a.resolved.id, e.id);
            assert_eq!(a.resolved.name, e.name);
            assert_eq!(a.resolved.side, e.side);
            assert_eq!(a.resolved.slot, e.slot);
            assert_eq!(a.resolved.ordinal, e.ordinal);
            assert_eq!(a.normalized_name, e.normalized);
            assert_eq!(a.depth, e.depth);
            assert_eq!(a.is_leaf_name, e.is_leaf_name);
            assert_eq!(a.category, e.category);
            assert_eq!(a.children, e.children);
        }
    }
    for m in &o.mappings {
        let result = auto_map_graphs(&o.rigs[&m.source].graph, &o.rigs[&m.target].graph).unwrap();
        assert_eq!(result.kind, m.kind);
        assert_eq!(
            result
                .report
                .pairs
                .iter()
                .map(|p| [p.target, p.source])
                .collect::<Vec<_>>(),
            m.pairs
        );
    }
    assert_eq!(o.rigs.len(), 4);
    assert_eq!(o.mappings.len(), 2);
}

fn b(id: u32, name: &str, parent: Option<u32>) -> GraphBone {
    GraphBone {
        id,
        name: name.into(),
        parent,
    }
}
#[test]
fn graph_invalidity_is_typed_refusal() {
    assert!(matches!(
        resolve_hierarchy(&[b(1, "root", None), b(2, "arm_l", Some(99))]),
        Err(HierarchyError::MissingParent {
            node: 2,
            parent: 99
        })
    ));
    assert!(matches!(
        resolve_hierarchy(&[b(1, "root", None), b(2, "a", Some(3)), b(3, "b", Some(2))]),
        Err(HierarchyError::Cycle)
    ));
    assert!(matches!(
        resolve_hierarchy(&[b(1, "root", Some(1))]),
        Err(HierarchyError::Cycle)
    ));
    assert!(matches!(
        resolve_hierarchy(&[b(1, "root", None), b(1, "arm_l", Some(1))]),
        Err(HierarchyError::NameOrIdentity(MappingError::DuplicateId(1)))
    ));
    assert!(matches!(
        resolve_hierarchy(&[b(1, "root", None), b(2, "root", Some(1))]),
        Err(HierarchyError::NameOrIdentity(MappingError::DuplicateName(
            _
        )))
    ));
    assert!(matches!(
        resolve_hierarchy(&[
            b(1, "root", None),
            b(2, "leftArm", Some(1)),
            b(3, "rightHand", Some(2))
        ]),
        Err(HierarchyError::ConflictingSide { node: 3, parent: 2 })
    ));
    assert!(matches!(
        resolve_hierarchy(&[b(1, "root", None), b(2, "leftRightArm", Some(1))]),
        Err(HierarchyError::NameOrIdentity(
            MappingError::ContradictorySide(_)
        ))
    ));
}
#[test]
fn no_conflicting_hands_limbs_or_locale_ordinal_guess() {
    assert!(matches!(
        resolve_hierarchy(&[
            b(1, "root", None),
            b(2, "LeftArm", Some(1)),
            b(3, "LeftIK", Some(2)),
            b(4, "Index1", Some(3)),
            b(5, "Middle1", Some(3)),
            b(6, "Ring1", Some(3))
        ]),
        Err(HierarchyError::ConflictingHandInference { node: 3, .. })
    ));
    // Shared arm ancestor gets different correction roles from two branches.
    let bones = [
        b(1, "root", None),
        b(2, "LeftShoulder", Some(1)),
        b(3, "LeftArm", Some(2)),
        b(4, "LeftForeArm", Some(3)),
        b(5, "LeftHand", Some(4)),
        b(6, "LeftWrist", Some(3)),
    ];
    assert!(matches!(
        resolve_hierarchy(&bones),
        Err(HierarchyError::ConflictingLimbAssignment { node: 3, .. })
    ));
    assert!(matches!(
        resolve_hierarchy(&[
            b(1, "root", None),
            b(2, "spine_A", Some(1)),
            b(3, "Spine-B", Some(1))
        ]),
        Err(HierarchyError::AmbiguousOrdinalTie {
            slot: Slot::Spine,
            ..
        })
    ));
}
