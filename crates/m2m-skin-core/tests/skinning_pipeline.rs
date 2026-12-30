use m2m_skin_core::{
    calculate_skinning_pipeline, weight_calculator::MedianRig, AdjacencyBudget,
    ExtremityBoneSnapshot, MedianCacheEntry, SkinningPipelineError, SkinningPipelineInput,
    SmootherBudget, Triangles,
};
fn bone(
    name: &str,
    parent: Option<usize>,
    children: Vec<usize>,
    world_position: [f64; 3],
) -> ExtremityBoneSnapshot {
    ExtremityBoneSnapshot {
        name: name.into(),
        world_position,
        parent_joint: parent,
        has_bone_parent: parent.is_some(),
        child_count: children.len(),
        bone_children: children,
    }
}
#[test]
fn authoritative_detached_phase_chain_and_transactional_refusals() {
    use SkinningPipelineError::*;
    let bones = [
        bone("root", None, vec![1], [0., 0., 0.]),
        bone("pelvis", Some(0), vec![2], [0., 0., 0.]),
        bone("head", Some(1), vec![], [0., 2., 0.]),
    ];
    let cache = [
        MedianCacheEntry {
            median: [0., 0., 0.],
            excluded: true,
        },
        MedianCacheEntry {
            median: [0., 1., 0.],
            excluded: false,
        },
        MedianCacheEntry {
            median: [0., 2., 0.],
            excluded: false,
        },
    ];
    let positions = [[0., 1., 0.], [0., 2., 0.], [1., 1., 0.]];
    let input = SkinningPipelineInput {
        bones: &bones,
        median_cache: &cache,
        positions: &positions,
        triangles: Triangles::Indexed(&[0, 1, 2]),
        rig: MedianRig::Human,
        tracking_distance: 3.,
        head_plane: None,
        budget: SmootherBudget {
            adjacency: AdjacencyBudget {
                max_vertices: 3,
                max_triangles: 1,
                max_directed_edges: 6,
            },
            max_operations: 100,
        },
        max_median_candidates: 9,
    };
    let result = calculate_skinning_pipeline(input).unwrap();
    assert_eq!(
        result.median.segmentation,
        vec![None, Some(vec![0, 2]), Some(vec![1])]
    );
    assert_eq!(result.median.rows, result.extremity.rows);
    assert_eq!(result.smoother.rows, result.normalized);
    assert_eq!(result.normalized, result.rows);
    assert!(result.head.is_none() && result.leftover_incorrect_vertices.is_empty());
    assert_eq!(
        calculate_skinning_pipeline(SkinningPipelineInput {
            median_cache: &cache[..2],
            ..input
        }),
        Err(CacheShape)
    );
    assert_eq!(
        calculate_skinning_pipeline(SkinningPipelineInput {
            max_median_candidates: 8,
            ..input
        }),
        Err(MedianBudget)
    );
    assert_eq!(
        calculate_skinning_pipeline(SkinningPipelineInput {
            positions: &[],
            ..input
        }),
        Err(EmptyGeometry)
    );
    assert!(matches!(
        calculate_skinning_pipeline(SkinningPipelineInput {
            head_plane: Some(f64::NAN),
            ..input
        }),
        Err(Head(_))
    ));
    assert!(matches!(
        calculate_skinning_pipeline(SkinningPipelineInput {
            triangles: Triangles::Indexed(&[0, 1, 99]),
            ..input
        }),
        Err(Smoother(_))
    ));
}
