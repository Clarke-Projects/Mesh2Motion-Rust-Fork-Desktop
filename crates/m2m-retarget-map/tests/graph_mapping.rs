use m2m_retarget_map::{auto_map_graphs, GraphBone, GraphMappingError, MappingType};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Rig {
    graph: Vec<GraphBone>,
}
#[derive(Deserialize)]
struct Mapping {
    source: String,
    target: String,
    #[serde(rename = "type")]
    kind: MappingType,
    pairs: Vec<[u32; 2]>,
}
#[derive(Deserialize)]
struct Corpus {
    rigs: BTreeMap<String, Rig>,
    mappings: Vec<Mapping>,
}

#[test]
fn one_native_operation_matches_every_ordered_actual_ts_graph_mapping() {
    let corpus: Corpus = serde_json::from_str(include_str!("fixtures/ts-oracle.json")).unwrap();
    let mut count = 0;
    for mapping in &corpus.mappings {
        let source = &corpus.rigs[&mapping.source].graph;
        let target = &corpus.rigs[&mapping.target].graph;
        let result = auto_map_graphs(source, target).unwrap();
        assert_eq!(result.kind, mapping.kind);
        let pairs = result
            .report
            .pairs
            .iter()
            .map(|pair| [pair.target, pair.source])
            .collect::<Vec<_>>();
        assert_eq!(
            pairs, mapping.pairs,
            "{} -> {}",
            mapping.source, mapping.target
        );
        count += pairs.len();
    }
    assert_eq!(corpus.mappings.len(), 23);
    assert_eq!(count, 944);
}

#[test]
fn invalid_source_and_target_are_separate_fail_closed_refusals() {
    let root = [GraphBone {
        id: 1,
        name: "root".into(),
        parent: None,
    }];
    let invalid = [GraphBone {
        id: 17,
        name: "root".into(),
        parent: Some(999),
    }];
    assert!(matches!(
        auto_map_graphs(&invalid, &root),
        Err(GraphMappingError::Source(_))
    ));
    assert!(matches!(
        auto_map_graphs(&root, &invalid),
        Err(GraphMappingError::Target(_))
    ));
}
