use m2m_retarget_map::{
    auto_map_graphs, normalized_key, parse_name, resolve_hierarchy, GraphBone, HierarchyError,
    MappingType, ParsedName,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct NameCase {
    name: String,
    parsed: ParsedName,
    normalized: String,
}
#[derive(Deserialize)]
struct Oracle {
    tokens: Vec<NameCase>,
    source: Vec<GraphBone>,
    target: Vec<GraphBone>,
    kind: MappingType,
    pairs: Vec<[u32; 2]>,
}

#[test]
fn actual_ts_unicode_name_tokens_and_unambiguous_graph_pairs() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/ts-unicode-oracle.json")).unwrap();
    for case in &oracle.tokens {
        assert_eq!(
            parse_name(&case.name).unwrap(),
            case.parsed,
            "{}",
            case.name
        );
        assert_eq!(
            normalized_key(&case.name).unwrap(),
            case.normalized,
            "{}",
            case.name
        );
    }
    assert_eq!(oracle.tokens.len(), 17);
    let result = auto_map_graphs(&oracle.source, &oracle.target).unwrap();
    assert_eq!(result.kind, oracle.kind);
    assert_eq!(
        result
            .report
            .pairs
            .iter()
            .map(|p| [p.target, p.source])
            .collect::<Vec<_>>(),
        oracle.pairs
    );
    assert_eq!(oracle.pairs.len(), 5);
}

#[test]
fn unicode_locale_dependent_ordinal_tie_refuses_rather_than_guesses() {
    let bones = [
        GraphBone {
            id: 0,
            name: "root".into(),
            parent: None,
        },
        GraphBone {
            id: 1,
            name: "tail_α".into(),
            parent: Some(0),
        },
        GraphBone {
            id: 2,
            name: "tail_β".into(),
            parent: Some(0),
        },
    ];
    assert!(matches!(
        resolve_hierarchy(&bones),
        Err(HierarchyError::AmbiguousOrdinalTie { .. })
    ));
}
