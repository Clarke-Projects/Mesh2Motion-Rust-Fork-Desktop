//! WeightSmoother's exact ordered toFixed(6) position groups.
//! Input is the independently read Float64 representation of actual position
//! getters, not a reconstruction from world transforms or a welding distance.
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmootherGroupingError {
    VertexBudget,
    Shape,
    UnsupportedCoordinate { vertex: usize, axis: usize },
    Allocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmootherPositionGroups {
    groups: Vec<Vec<u32>>,
    group_by_vertex: Vec<usize>,
}
impl SmootherPositionGroups {
    pub fn groups(&self) -> &[Vec<u32>] {
        &self.groups
    }
    pub fn shared_vertices(&self, vertex: usize) -> Option<&[u32]> {
        self.group_by_vertex
            .get(vertex)
            .map(|&g| self.groups[g].as_slice())
    }
}

/// Positions must be the actual already-read XYZ values in vertex order.
/// The caller supplies its known geometry count and resource budget; no
/// malformed attribute shape, nonfinite or exponential formatting fallback.
pub fn smoother_position_groups(
    positions: &[[f64; 3]],
    vertex_count: usize,
    max_vertices: usize,
) -> Result<SmootherPositionGroups, SmootherGroupingError> {
    use SmootherGroupingError::*;
    if vertex_count > max_vertices || u32::try_from(vertex_count).is_err() {
        return Err(VertexBudget);
    }
    if positions.len() != vertex_count {
        return Err(Shape);
    }
    let mut group_by_vertex = Vec::new();
    group_by_vertex
        .try_reserve_exact(vertex_count)
        .map_err(|_| Allocation)?;
    let mut groups: Vec<Vec<u32>> = Vec::new();
    let mut keys = HashMap::new();
    for (vertex, position) in positions.iter().enumerate() {
        let mut key = [None; 3];
        for (axis, &coordinate) in position.iter().enumerate() {
            key[axis] = Some(
                m2m_numeric::fixed_six(coordinate).ok_or(UnsupportedCoordinate { vertex, axis })?,
            );
        }
        let group = if let Some(&group) = keys.get(&key) {
            group
        } else {
            keys.try_reserve(1).map_err(|_| Allocation)?;
            groups.try_reserve(1).map_err(|_| Allocation)?;
            let group = groups.len();
            groups.push(Vec::new());
            keys.insert(key, group);
            group
        };
        groups[group].try_reserve(1).map_err(|_| Allocation)?;
        groups[group].push(vertex as u32);
        group_by_vertex.push(group);
    }
    Ok(SmootherPositionGroups {
        groups,
        group_by_vertex,
    })
}
