//! Detached per-geometry orchestration of the already-qualified solver leaves.
//! No world/raycast inference, owner publication, GPU or scene state.
use crate::{
    correct_extremity_weights, find_solver_vertices_with_incorrect_weight_sum,
    head_weight_corrector::{correct_head_weights, HeadCorrection, HeadCorrectionError},
    normalize_solver_flat_weights, smooth_bone_weight_boundaries,
    weight_calculator::{
        calculate_median_weights, MedianAssignment, MedianBone, MedianError, MedianRig,
    },
    ExtremityBoneSnapshot, ExtremityCorrection, ExtremityCorrectionError, FlatJointValidation,
    FlatSkinWeightError, SkinVertex, SmootherBone, SmootherBudget, SmootherError, SmootherResult,
    Triangles,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MedianCacheEntry {
    /// Actual initialized Three midpoint in world space.
    pub median: [f64; 3],
    pub excluded: bool,
}
#[derive(Debug, Clone, Copy)]
pub struct SkinningPipelineInput<'a> {
    /// One authoritative ordered bone catalog and actual world/child data.
    pub bones: &'a [ExtremityBoneSnapshot],
    /// Exactly the same ordered catalog after actual WeightCalculator cache preparation.
    pub median_cache: &'a [MedianCacheEntry],
    /// Actual BufferAttribute getter XYZ values in vertex order.
    pub positions: &'a [[f64; 3]],
    pub triangles: Triangles<'a>,
    pub rig: MedianRig,
    /// Actual ray-derived initialized tracking distance; never inferred here.
    pub tracking_distance: f64,
    /// None means disabled, Some is explicit finite preview plane.
    pub head_plane: Option<f64>,
    pub budget: SmootherBudget,
    /// Explicit upper bound for vertex×bone distance candidate visits.
    pub max_median_candidates: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkinningPipelineError {
    EmptyGeometry,
    CacheShape,
    MedianBudget,
    VertexBudget,
    Allocation,
    Median(MedianError),
    Extremity(ExtremityCorrectionError),
    Smoother(SmootherError),
    Normalize(FlatSkinWeightError),
    Head(HeadCorrectionError),
    Postcondition,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SkinningPipelineResult {
    pub median: MedianAssignment,
    pub extremity: ExtremityCorrection,
    pub smoother: SmootherResult,
    pub normalized: Vec<SkinVertex>,
    pub head: Option<HeadCorrection>,
    /// Exact final output; if head disabled, matches normalized rows.
    pub rows: Vec<SkinVertex>,
    pub leftover_incorrect_vertices: Vec<usize>,
}
fn normalize_rows(
    rows: &[SkinVertex],
    bone_count: usize,
) -> Result<(Vec<SkinVertex>, Vec<usize>), SkinningPipelineError> {
    use SkinningPipelineError::*;
    let count = rows.len().checked_mul(4).ok_or(Allocation)?;
    let mut joints = Vec::new();
    let mut weights = Vec::new();
    joints.try_reserve_exact(count).map_err(|_| Allocation)?;
    weights.try_reserve_exact(count).map_err(|_| Allocation)?;
    for row in rows {
        joints.extend(row.joints.map(f64::from));
        weights.extend(row.weights);
    }
    let joint_validation = Some(FlatJointValidation {
        indices: &joints,
        count: bone_count as f64,
    });
    normalize_solver_flat_weights(Some(rows.len() as f64), &mut weights, joint_validation)
        .map_err(Normalize)?;
    let leftover = find_solver_vertices_with_incorrect_weight_sum(
        Some(rows.len() as f64),
        &weights,
        joint_validation,
    )
    .map_err(Normalize)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(rows.len())
        .map_err(|_| Allocation)?;
    for (row, w) in rows.iter().zip(weights.as_chunks::<4>().0) {
        result.push(SkinVertex {
            joints: row.joints,
            weights: *w,
        });
    }
    Ok((result, leftover))
}

/// Only returns after all enabled phases and final validation succeed.
/// Intermediate rows are retained as independent qualification evidence;
/// caller must not publish until this entire candidate succeeds.
pub fn calculate_skinning_pipeline(
    input: SkinningPipelineInput<'_>,
) -> Result<SkinningPipelineResult, SkinningPipelineError> {
    let run = run_pipeline(input, None, true)?;
    Ok(SkinningPipelineResult {
        median: run.median.ok_or(SkinningPipelineError::Postcondition)?,
        extremity: run.extremity.ok_or(SkinningPipelineError::Postcondition)?,
        smoother: run.smoother.ok_or(SkinningPipelineError::Postcondition)?,
        normalized: run.normalized.ok_or(SkinningPipelineError::Postcondition)?,
        head: run.head,
        rows: run.rows,
        leftover_incorrect_vertices: run.leftover_incorrect_vertices,
    })
}

/// Production route: same phase authority, never retain intermediate rows
/// once the next phase succeeds. Hosts may supply exact ECMAScript lowercase
/// observations for the non-median anatomical decisions. The median always
/// uses the original case-sensitive names.
pub fn calculate_skinning_pipeline_rows(
    input: SkinningPipelineInput<'_>,
    observed_lowercase: Option<&[String]>,
) -> Result<Vec<SkinVertex>, SkinningPipelineError> {
    Ok(run_pipeline(input, observed_lowercase, false)?.rows)
}

struct PipelineRun {
    median: Option<MedianAssignment>,
    extremity: Option<ExtremityCorrection>,
    smoother: Option<SmootherResult>,
    normalized: Option<Vec<SkinVertex>>,
    head: Option<HeadCorrection>,
    rows: Vec<SkinVertex>,
    leftover_incorrect_vertices: Vec<usize>,
}

fn run_pipeline(
    input: SkinningPipelineInput<'_>,
    observed_lowercase: Option<&[String]>,
    retain: bool,
) -> Result<PipelineRun, SkinningPipelineError> {
    use SkinningPipelineError::*;
    if input.positions.is_empty() {
        return Err(EmptyGeometry);
    }
    if input.positions.len() > input.budget.adjacency.max_vertices
        || u32::try_from(input.positions.len()).is_err()
    {
        return Err(VertexBudget);
    }
    if input.bones.len() != input.median_cache.len() {
        return Err(CacheShape);
    }
    if input
        .positions
        .len()
        .checked_mul(input.bones.len())
        .is_none_or(|n| n > input.max_median_candidates)
    {
        return Err(MedianBudget);
    }
    let mut medians = Vec::new();
    medians
        .try_reserve_exact(input.bones.len())
        .map_err(|_| Allocation)?;
    for (bone, cache) in input.bones.iter().zip(input.median_cache) {
        medians.push(MedianBone {
            name: &bone.name,
            median: cache.median,
            parent: bone.parent_joint,
            child_count: bone.child_count,
            excluded: cache.excluded,
        });
    }
    let median = calculate_median_weights(
        &medians,
        input.positions,
        input.rig,
        input.tracking_distance,
    )
    .map_err(Median)?;
    let anatomical_bones = if let Some(names) = observed_lowercase {
        if names.len() != input.bones.len() {
            return Err(CacheShape);
        }
        let mut bones = Vec::new();
        bones
            .try_reserve_exact(names.len())
            .map_err(|_| Allocation)?;
        for (bone, name) in input.bones.iter().zip(names) {
            let mut observed = bone.clone();
            observed.name = name.clone();
            bones.push(observed);
        }
        Some(bones)
    } else {
        None
    };
    let anatomy = anatomical_bones.as_deref().unwrap_or(input.bones);
    let extremity =
        correct_extremity_weights(anatomy, input.positions, &median.rows).map_err(Extremity)?;
    let median = retain.then_some(median);
    let mut smoother_bones = Vec::new();
    smoother_bones
        .try_reserve_exact(anatomy.len())
        .map_err(|_| Allocation)?;
    for bone in anatomy {
        smoother_bones.push(SmootherBone {
            name: &bone.name,
            parent: bone.parent_joint,
            has_bone_parent: bone.has_bone_parent,
        });
    }
    let smoother = smooth_bone_weight_boundaries(
        input.positions,
        input.triangles,
        &smoother_bones,
        &extremity.rows,
        input.budget,
    )
    .map_err(Smoother)?;
    let extremity = retain.then_some(extremity);
    let (normalized, leftover) = normalize_rows(&smoother.rows, input.bones.len())?;
    let smoother = retain.then_some(smoother);
    if !leftover.is_empty() {
        return Err(Postcondition);
    }
    let (head, rows, normalized, leftover_incorrect_vertices) =
        if let Some(plane) = input.head_plane {
            let mut names = Vec::new();
            names
                .try_reserve_exact(input.bones.len())
                .map_err(|_| Allocation)?;
            names.extend(anatomy.iter().map(|b| b.name.as_str()));
            let corrected =
                correct_head_weights(&names, input.positions, &normalized, plane).map_err(Head)?;
            let (final_rows, leftover) = normalize_rows(&corrected.rows, input.bones.len())?;
            (
                retain.then_some(corrected),
                final_rows,
                retain.then_some(normalized),
                leftover,
            )
        } else if retain {
            let mut final_rows = Vec::new();
            final_rows
                .try_reserve_exact(normalized.len())
                .map_err(|_| Allocation)?;
            final_rows.extend_from_slice(&normalized);
            (None, final_rows, Some(normalized), leftover)
        } else {
            (None, normalized, None, leftover)
        };
    if !leftover_incorrect_vertices.is_empty() {
        return Err(Postcondition);
    }
    Ok(PipelineRun {
        median,
        extremity,
        smoother,
        normalized,
        head,
        rows,
        leftover_incorrect_vertices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn final_normalization_refuses_nonfinite_after_enabled_head_phase() {
        // This is the same final gate invoked on corrected.rows in both
        // evidence and compact production paths. Inject invalid output here,
        // not an obsolete browser-side inter-phase mock.
        let bad = SkinVertex {
            joints: [0; 4],
            weights: [f64::NAN, 0., 0., 0.],
        };
        assert!(matches!(
            normalize_rows(&[bad], 1),
            Err(SkinningPipelineError::Normalize(_))
        ));
    }
}
