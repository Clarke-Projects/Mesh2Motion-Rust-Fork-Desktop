//! Exact private WeightSmoother face-order adjacency, distinct from paint
//! adjacency. No welding, geometry cache, scene or skin-weight mutation.
use crate::{AdjacencyBudget, AdjacencyError, Triangles};
use std::collections::HashSet;

/// Source WeightSmoother visits six directed neighbors per indexed face in
/// order (a,b), (a,c), (b,a), (b,c), (c,a), (c,b). JS Set keeps first order,
/// including a self edge for a repeated vertex. Non-indexed geometry has an
/// empty neighbor list per vertex, not synthesized non-indexed triangles.
/// Refuse incomplete or out-of-range indexed geometry before allocation.
pub fn smoother_vertex_adjacency(
    vertex_count: usize,
    triangles: Triangles<'_>,
    budget: AdjacencyBudget,
) -> Result<Vec<Vec<u32>>, AdjacencyError> {
    if vertex_count > budget.max_vertices || u32::try_from(vertex_count).is_err() {
        return Err(AdjacencyError::VertexBudget);
    }
    let indices = match triangles {
        Triangles::Indexed(indices) => indices,
        Triangles::NonIndexed => &[],
    };
    if indices.len() % 3 != 0 {
        return Err(AdjacencyError::IncompleteTriangle {
            index_count: indices.len(),
        });
    }
    if indices.len() / 3 > budget.max_triangles {
        return Err(AdjacencyError::TriangleBudget);
    }
    for (corner, &index) in indices.iter().enumerate() {
        if index as usize >= vertex_count {
            return Err(AdjacencyError::IndexOutOfRange { corner, index });
        }
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(vertex_count)
        .map_err(|_| AdjacencyError::Allocation)?;
    result.resize_with(vertex_count, Vec::new);
    let mut seen = HashSet::new();
    for &[a, b, c] in indices.as_chunks::<3>().0 {
        for (x, y) in [(a, b), (a, c), (b, a), (b, c), (c, a), (c, b)] {
            if seen.contains(&(x, y)) {
                continue;
            }
            if seen.len() >= budget.max_directed_edges {
                return Err(AdjacencyError::EdgeBudget);
            }
            seen.try_reserve(1)
                .map_err(|_| AdjacencyError::Allocation)?;
            result[x as usize]
                .try_reserve(1)
                .map_err(|_| AdjacencyError::Allocation)?;
            seen.insert((x, y));
            result[x as usize].push(y);
        }
    }
    Ok(result)
}
