//! Pure, opt-in skin-slot validation/normalization and paint adjacency.
//! No scene mutation, rendering, TS replacement or implicit joint reassignment.
use std::collections::HashSet;
pub mod bone_classifier;
pub mod bone_midpoint;
pub mod branch_weights;
pub mod attachment_donor;
pub mod corrective_morph;
mod extremity_weight_corrector;
pub use extremity_weight_corrector::{
    build_extremity_axes, correct_extremity_weights, correct_extremity_weights_flat, ExtremityAxis,
    ExtremityBoneSnapshot, ExtremityCorrection, ExtremityCorrectionError,
};
pub mod head_weight_corrector;
pub mod paint_brush;
pub mod paint_controls;
pub mod paint_influence;
pub mod paint_mirror;
pub mod paint_names;
pub mod paint_slots;
pub mod paint_smooth;
mod skinning_pipeline;
pub use skinning_pipeline::{
    calculate_skinning_pipeline, calculate_skinning_pipeline_rows, MedianCacheEntry,
    SkinningPipelineError, SkinningPipelineInput, SkinningPipelineResult,
};
mod smoother_grouping;
pub use smoother_grouping::{
    smoother_position_groups, SmootherGroupingError, SmootherPositionGroups,
};
mod smoother_adjacency;
mod smoother_kernel;
pub use smoother_kernel::{
    smooth_bone_weight_boundaries, SmootherBone, SmootherBoundaryKind, SmootherBoundaryPair,
    SmootherBudget, SmootherError, SmootherResult,
};
pub mod weight_calculator;
pub mod weight_paint_kernels;
pub use smoother_adjacency::smoother_vertex_adjacency;
mod weight_normalizer;
pub use weight_normalizer::{
    find_solver_vertices_with_incorrect_weight_sum, normalize_paint_flat_weights_with_report,
    normalize_solver_flat_weights, normalize_solver_flat_weights_with_report,
    validate_solver_flat_shape, FlatJointValidation, FlatSkinWeightError,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinVertex {
    pub joints: [u32; 4],
    pub weights: [f64; 4],
}

/// Separate historical caller tolerances; valid rows within the selected
/// tolerance are returned bit-for-bit unchanged. Proportional correction
/// follows existing paint/head normalization semantics, not legacy `/3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalizePolicy {
    AutoSkin,
    Paint,
}

impl NormalizePolicy {
    fn epsilon(self) -> f64 {
        match self {
            Self::AutoSkin => 1e-4,
            Self::Paint => 1e-6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeightError {
    JointOutOfRange {
        vertex: usize,
        slot: usize,
        joint: u32,
    },
    NonFinite {
        vertex: usize,
        slot: usize,
    },
    WeightOutOfRange {
        vertex: usize,
        slot: usize,
    },
    NoInfluence {
        vertex: usize,
    },
}

/// Validate every slot, including stored zero-weight indices. Never change
/// joint IDs/order, choose a fallback joint, merge duplicates or create a
/// nonzero influence from a zero input. Invalid rows refuse transactionally.
pub fn normalize_weights(
    vertices: &[SkinVertex],
    joint_count: usize,
    policy: NormalizePolicy,
) -> Result<Vec<SkinVertex>, WeightError> {
    vertices
        .iter()
        .enumerate()
        .map(|(vertex, row)| {
            for (slot, (&joint, &weight)) in row.joints.iter().zip(row.weights.iter()).enumerate() {
                if joint as usize >= joint_count {
                    return Err(WeightError::JointOutOfRange {
                        vertex,
                        slot,
                        joint,
                    });
                }
                if !weight.is_finite() {
                    return Err(WeightError::NonFinite { vertex, slot });
                }
                if !(0.0..=1.0).contains(&weight) {
                    return Err(WeightError::WeightOutOfRange { vertex, slot });
                }
            }
            let total: f64 = row.weights.iter().sum();
            if total <= 0.0 {
                return Err(WeightError::NoInfluence { vertex });
            }
            if (total - 1.0).abs() <= policy.epsilon() {
                return Ok(*row);
            }
            Ok(SkinVertex {
                joints: row.joints,
                weights: row.weights.map(|w| w / total),
            })
        })
        .collect()
}

/// Explicit resource policy imposed by caller before allocation. No magical
/// mesh-size defaults or topology welding. Edges count directed neighbor slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdjacencyBudget {
    pub max_vertices: usize,
    pub max_triangles: usize,
    pub max_directed_edges: usize,
}

#[derive(Debug, Clone, Copy)]
pub enum Triangles<'a> {
    Indexed(&'a [u32]),
    NonIndexed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdjacencyError {
    VertexBudget,
    TriangleBudget,
    EdgeBudget,
    IncompleteTriangle { index_count: usize },
    IndexOutOfRange { corner: usize, index: u32 },
    Allocation,
}

/// Geometry adjacency matching the active shared paint `vertex_adjacency`
/// first-seen neighbor order: triangle edges (a,b), (b,c), (c,a). Reverse
/// neighbor added simultaneously; repeated and self edges ignored. Unlike
/// the legacy function, malformed indices/trailing corners refuse instead of
/// silently dropping edges. Does not emulate WeightSmoother's private order
/// or its index-only adjacency: that solver is a separate migration gate.
pub fn vertex_adjacency(
    vertex_count: usize,
    triangles: Triangles<'_>,
    budget: AdjacencyBudget,
) -> Result<Vec<Vec<u32>>, AdjacencyError> {
    if vertex_count > budget.max_vertices || u32::try_from(vertex_count).is_err() {
        return Err(AdjacencyError::VertexBudget);
    }
    let index_count = match triangles {
        Triangles::Indexed(indices) => indices.len(),
        Triangles::NonIndexed => vertex_count,
    };
    if index_count % 3 != 0 {
        return Err(AdjacencyError::IncompleteTriangle { index_count });
    }
    if index_count / 3 > budget.max_triangles {
        return Err(AdjacencyError::TriangleBudget);
    }
    if let Triangles::Indexed(indices) = triangles {
        for (corner, &index) in indices.iter().enumerate() {
            if index as usize >= vertex_count {
                return Err(AdjacencyError::IndexOutOfRange { corner, index });
            }
        }
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(vertex_count)
        .map_err(|_| AdjacencyError::Allocation)?;
    result.resize_with(vertex_count, Vec::new);
    let mut seen = HashSet::new();
    let mut directed_edges = 0usize;
    for i in (0..index_count).step_by(3) {
        let [a, b, c] = match triangles {
            Triangles::Indexed(indices) => [indices[i], indices[i + 1], indices[i + 2]],
            Triangles::NonIndexed => [i as u32, (i + 1) as u32, (i + 2) as u32],
        };
        for (x, y) in [(a, b), (b, c), (c, a)] {
            let key = (x.min(y), x.max(y));
            if x == y || seen.contains(&key) {
                continue;
            }
            directed_edges = directed_edges
                .checked_add(2)
                .ok_or(AdjacencyError::EdgeBudget)?;
            if directed_edges > budget.max_directed_edges {
                return Err(AdjacencyError::EdgeBudget);
            }
            seen.try_reserve(1)
                .map_err(|_| AdjacencyError::Allocation)?;
            result[x as usize]
                .try_reserve(1)
                .map_err(|_| AdjacencyError::Allocation)?;
            result[y as usize]
                .try_reserve(1)
                .map_err(|_| AdjacencyError::Allocation)?;
            seen.insert(key);
            result[x as usize].push(y);
            result[y as usize].push(x);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    const BUDGET: AdjacencyBudget = AdjacencyBudget {
        max_vertices: 9,
        max_triangles: 5,
        max_directed_edges: 30,
    };
    fn row(weights: [f64; 4]) -> SkinVertex {
        SkinVertex {
            joints: [3, 5, 1, 0],
            weights,
        }
    }
    #[test]
    fn valid_rows_are_exactly_unchanged_under_both_policies() {
        let rows = [
            row([1., 0., 0., 0.]),
            row([0.75, 0.25, 0., 0.]),
            row([0.4, 0.3, 0.2, 0.1]),
            row([0.6, 0.4000001, 0., -0.]),
        ];
        for mode in [NormalizePolicy::AutoSkin, NormalizePolicy::Paint] {
            let out = normalize_weights(&rows, 6, mode).unwrap();
            for (a, b) in out.iter().zip(rows) {
                assert_eq!(a.joints, b.joints);
                assert_eq!(a.weights.map(f64::to_bits), b.weights.map(f64::to_bits));
            }
        }
    }
    #[test]
    fn correction_preserves_ratios_joint_order_and_zero_slots() {
        for input in [
            [0.5, 0., 0., 0.],
            [0.2, 0.2, 0., 0.],
            [0.1, 0.2, 0.3, 0.],
            [0.1, 0.1, 0.1, 0.1],
            [0.9, 0.2, 0.001, 0.001],
        ] {
            let out = normalize_weights(&[row(input)], 6, NormalizePolicy::AutoSkin).unwrap()[0];
            let sum: f64 = input.iter().sum();
            assert_eq!(out.joints, row(input).joints);
            assert!((out.weights.iter().sum::<f64>() - 1.).abs() < 1e-12);
            for (actual, original) in out.weights.iter().zip(input) {
                assert!((*actual - original / sum).abs() < 1e-12);
                if original == 0. {
                    assert_eq!(*actual, 0.);
                } else {
                    assert!(*actual > 0.);
                }
            }
        }
    }
    #[test]
    fn tolerance_is_deliberately_caller_specific() {
        let input = [row([0.5, 0.49995, 0., 0.])];
        assert_eq!(
            normalize_weights(&input, 6, NormalizePolicy::AutoSkin).unwrap(),
            input
        );
        let out = normalize_weights(&input, 6, NormalizePolicy::Paint).unwrap();
        assert_ne!(out, input);
        assert!((out[0].weights.iter().sum::<f64>() - 1.).abs() < 1e-12);
    }
    #[test]
    fn invalid_inputs_never_gain_fallback_influence() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                normalize_weights(&[row([bad, 0., 0., 0.])], 6, NormalizePolicy::Paint),
                Err(WeightError::NonFinite { .. })
            ));
        }
        for bad in [-0.1, 1.1] {
            assert!(matches!(
                normalize_weights(&[row([bad, 0., 0., 0.])], 6, NormalizePolicy::Paint),
                Err(WeightError::WeightOutOfRange { .. })
            ));
        }
        assert_eq!(
            normalize_weights(&[row([0.; 4])], 6, NormalizePolicy::Paint),
            Err(WeightError::NoInfluence { vertex: 0 })
        );
        let bad = SkinVertex {
            joints: [3, 100, 1, 0],
            weights: [1., 0., 0., 0.],
        };
        assert_eq!(
            normalize_weights(&[row([1., 0., 0., 0.]), bad], 6, NormalizePolicy::Paint),
            Err(WeightError::JointOutOfRange {
                vertex: 1,
                slot: 1,
                joint: 100
            })
        );
    }
    #[test]
    fn paint_adjacency_order_self_edges_and_duplicates() {
        assert_eq!(
            vertex_adjacency(5, Triangles::Indexed(&[0, 1, 2, 2, 1, 3, 2, 2, 0]), BUDGET).unwrap(),
            vec![vec![1, 2], vec![0, 2, 3], vec![1, 0, 3], vec![1, 2], vec![]]
        );
        assert_eq!(
            vertex_adjacency(6, Triangles::NonIndexed, BUDGET).unwrap(),
            vec![
                vec![1, 2],
                vec![0, 2],
                vec![1, 0],
                vec![4, 5],
                vec![3, 5],
                vec![4, 3]
            ]
        );
    }
    #[test]
    fn malformed_topology_and_budget_refuse() {
        assert_eq!(
            vertex_adjacency(4, Triangles::Indexed(&[0, 1, 7, 2, 2, 3]), BUDGET),
            Err(AdjacencyError::IndexOutOfRange {
                corner: 2,
                index: 7
            })
        );
        assert_eq!(
            vertex_adjacency(4, Triangles::Indexed(&[0, 1, 2, 3]), BUDGET),
            Err(AdjacencyError::IncompleteTriangle { index_count: 4 })
        );
        assert_eq!(
            vertex_adjacency(4, Triangles::NonIndexed, BUDGET),
            Err(AdjacencyError::IncompleteTriangle { index_count: 4 })
        );
        assert_eq!(
            vertex_adjacency(10, Triangles::Indexed(&[]), BUDGET),
            Err(AdjacencyError::VertexBudget)
        );
        assert_eq!(
            vertex_adjacency(3, Triangles::Indexed(&[0; 18]), BUDGET),
            Err(AdjacencyError::TriangleBudget)
        );
        let budget = AdjacencyBudget {
            max_directed_edges: 5,
            ..BUDGET
        };
        assert_eq!(
            vertex_adjacency(3, Triangles::Indexed(&[0, 1, 2]), budget),
            Err(AdjacencyError::EdgeBudget)
        );
    }
}

pub mod seam_reconcile;
