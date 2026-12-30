//! Read-only diagnostic topology: true source-position boundaries versus
//! render-vertex splits. Never changes positions, faces, UVs or weights.
//! Ported concepts from Clarke-Projects FAR-Mesh-Quad bb52e3e17daf882067c49f18dcf29da0c8c0e7d8
//! far_mesh/core/selection_topology.py (find_boundary_edges, extract_boundary_loops,
//! measure_boundary_loop, classify_boundary_loops), MIT. Adapted to bounded Rust
//! and typed geometry-domain data; radius grouping is new, diagnostic only.
//!
//! Copyright (c) 2026 Clarke-Projects
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.
use crate::Primitive;
use std::collections::{BTreeMap, BTreeSet};

const MAX_POSITIONS: usize = 200_000;
const MAX_TRIANGLES: usize = 200_000;
const MAX_COMPARISONS: usize = 8_000_000;
const MAX_GROUP: usize = 64;
type Cell = [i64; 3];
type Edge = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyReviewError {
    ResourceLimit,
    InvalidGeometry,
    InvalidTolerance,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryKind {
    /// Real geometric open boundary after diagnostic grouping. It may be
    /// designed (e.g. mouth, open garment, sheet perimeter); intent is unknown.
    ClosedOpeningCandidate,
    /// Degree-two closed graph but projected area too small to infer an opening.
    TinyCrackOrDegenerateLoop,
    OpenChain,
    /// Branching or otherwise non-simple boundary, no automatic fill candidate.
    AmbiguousBoundary,
}
#[derive(Clone, Debug, PartialEq)]
pub struct BoundaryReview {
    pub kind: BoundaryKind,
    /// Source representative IDs; ordered for simple loop/chain.
    pub positions: Vec<u32>,
    pub edge_count: usize,
    pub perimeter: f64,
    pub projected_area: Option<f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeTopologyReview {
    pub positions: usize,
    pub triangles: usize,
    pub boundary_edges: usize,
    pub nonmanifold_edges: usize,
    pub inconsistent_winding_edges: usize,
    pub degenerate_faces: usize,
    pub boundaries: Vec<BoundaryReview>,
}
impl EdgeTopologyReview {
    /// Topological edge-manifold closure only; does not establish absence of
    /// self-intersection, disconnected components or nonmanifold vertices.
    pub fn closed_edge_manifold(&self) -> bool {
        self.triangles > 0
            && self.boundary_edges == 0
            && self.nonmanifold_edges == 0
            && self.inconsistent_winding_edges == 0
            && self.degenerate_faces == 0
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct MeshTopologyReview {
    pub raw: EdgeTopologyReview,
    pub distance_grouped: EdgeTopologyReview,
    pub distance_pairs: usize,
    /// A transitive proximity chain did not form an all-pairs close group.
    /// Its vertices were left *separate*; never claim resolved closure.
    pub ambiguous_distance_groups: usize,
}
impl MeshTopologyReview {
    /// Suppress closure assertion if any transitive-only distance group is ambiguous.
    pub fn resolved_closed_edge_manifold(&self) -> bool {
        self.ambiguous_distance_groups == 0 && self.distance_grouped.closed_edge_manifold()
    }
}
pub(crate) struct DistanceGroups {
    pub(crate) representatives: Vec<u32>,
    count: usize,
    pairs: usize,
    pub(crate) ambiguous: usize,
}
fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}
fn union(parent: &mut [usize], a: usize, b: usize) {
    let a = find(parent, a);
    let b = find(parent, b);
    if a != b {
        parent[a.max(b)] = a.min(b);
    }
}
fn cell(p: [f64; 3], tol: f64) -> Result<Cell, TopologyReviewError> {
    let mut out = [0; 3];
    for (i, v) in p.into_iter().enumerate() {
        let v = (v / tol).floor();
        // Keep exact integer representation and +/-1 neighbor arithmetic.
        if !v.is_finite() || v.abs() > (1_u64 << 52) as f64 {
            return Err(TopologyReviewError::InvalidGeometry);
        }
        out[i] = v as i64;
    }
    Ok(out)
}
pub(crate) fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f64>()
        .sqrt()
}
/// Diagnostic representatives only. Radius check spans all 27 adjacent floor
/// buckets, including points crossing a grid boundary. Reject oversized
/// neighbor work; transitive-only proximity chains are not collapsed.
pub(crate) fn distance_groups(
    positions: &[[f64; 3]],
    tol: f64,
) -> Result<DistanceGroups, TopologyReviewError> {
    if !tol.is_finite() || !(1e-12..=1e-2).contains(&tol) {
        return Err(TopologyReviewError::InvalidTolerance);
    }
    if positions.len() > MAX_POSITIONS {
        return Err(TopologyReviewError::ResourceLimit);
    }
    let mut cells = BTreeMap::<Cell, Vec<usize>>::new();
    let mut parent = (0..positions.len()).collect::<Vec<_>>();
    let mut comparisons = 0usize;
    let mut pairs = 0usize;
    for (i, &p) in positions.iter().enumerate() {
        let key = cell(p, tol)?;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let neighbor = [key[0] + dx, key[1] + dy, key[2] + dz];
                    if let Some(rows) = cells.get(&neighbor) {
                        for &j in rows {
                            comparisons += 1;
                            if comparisons > MAX_COMPARISONS {
                                return Err(TopologyReviewError::ResourceLimit);
                            }
                            if distance(p, positions[j]) <= tol {
                                union(&mut parent, i, j);
                                pairs += 1;
                            }
                        }
                    }
                }
            }
        }
        cells.entry(key).or_default().push(i);
    }
    drop(cells);
    let mut grouped = BTreeMap::<usize, Vec<usize>>::new();
    for i in 0..positions.len() {
        grouped.entry(find(&mut parent, i)).or_default().push(i);
    }
    let mut representatives = (0..positions.len() as u32).collect::<Vec<_>>();
    let mut count = 0;
    let mut ambiguous = 0;
    for (root, rows) in grouped {
        if rows.len() > MAX_GROUP {
            return Err(TopologyReviewError::ResourceLimit);
        }
        let clique = rows.iter().enumerate().all(|(i, &a)| {
            rows[i + 1..]
                .iter()
                .all(|&b| distance(positions[a], positions[b]) <= tol)
        });
        if !clique {
            ambiguous += 1;
            count += rows.len();
            continue;
        }
        count += 1;
        for i in rows {
            representatives[i] = root as u32;
        }
    }
    Ok(DistanceGroups {
        representatives,
        count,
        pairs,
        ambiguous,
    })
}
#[derive(Clone, Copy, Default)]
struct Incidence {
    uses: usize,
    forward: usize,
}
fn area_hint(positions: &[[f64; 3]], ids: &[u32]) -> f64 {
    // Translation-stable shoelace projections; use largest absolute projected
    // area as FAR does in a dominant-axis view, not a 3D fill surface measure.
    let origin = positions[ids[0] as usize];
    let mut area = [0.; 3];
    for i in 0..ids.len() {
        let a = positions[ids[i] as usize];
        let b = positions[ids[(i + 1) % ids.len()] as usize];
        let a = std::array::from_fn::<_, 3, _>(|k| a[k] - origin[k]);
        let b = std::array::from_fn::<_, 3, _>(|k| b[k] - origin[k]);
        area[0] += a[1] * b[2] - a[2] * b[1];
        area[1] += a[2] * b[0] - a[0] * b[2];
        area[2] += a[0] * b[1] - a[1] * b[0];
    }
    area.into_iter().map(f64::abs).fold(0., f64::max) * 0.5
}
fn boundaries(
    positions: &[[f64; 3]],
    edges: impl Iterator<Item = Edge>,
    tol: f64,
) -> Vec<BoundaryReview> {
    let mut graph = BTreeMap::<u32, Vec<u32>>::new();
    for (a, b) in edges {
        graph.entry(a).or_default().push(b);
        graph.entry(b).or_default().push(a);
    }
    let mut visited = BTreeSet::new();
    let mut result = Vec::new();
    for &start in graph.keys() {
        if !visited.insert(start) {
            continue;
        }
        let mut stack = vec![start];
        let mut component = Vec::new();
        while let Some(v) = stack.pop() {
            component.push(v);
            for &n in &graph[&v] {
                if visited.insert(n) {
                    stack.push(n);
                }
            }
        }
        component.sort_unstable();
        let endpoints = component
            .iter()
            .filter(|&&v| graph[&v].len() == 1)
            .copied()
            .collect::<Vec<_>>();
        let degree2 = component.iter().all(|v| graph[v].len() == 2);
        let simple_chain =
            endpoints.len() == 2 && component.iter().all(|v| matches!(graph[v].len(), 1 | 2));
        let edge_count = component.iter().map(|v| graph[v].len()).sum::<usize>() / 2;
        let perimeter = component
            .iter()
            .flat_map(|&v| {
                graph[&v]
                    .iter()
                    .filter(move |&&n| v < n)
                    .map(move |&n| (v, n))
            })
            .map(|(a, b)| distance(positions[a as usize], positions[b as usize]))
            .sum();
        let (kind, ids, projected_area) = if degree2 || simple_chain {
            let first = if degree2 { component[0] } else { endpoints[0] };
            let mut ids = Vec::with_capacity(component.len());
            let mut current = first;
            let mut previous = None;
            loop {
                ids.push(current);
                let next = graph[&current]
                    .iter()
                    .copied()
                    .filter(|n| Some(*n) != previous)
                    .min();
                let Some(next) = next else {
                    break;
                };
                if next == first || ids.len() >= component.len() {
                    break;
                }
                previous = Some(current);
                current = next;
            }
            if degree2 && ids.len() >= 3 {
                let area = area_hint(positions, &ids);
                let kind = if area > tol * tol {
                    BoundaryKind::ClosedOpeningCandidate
                } else {
                    BoundaryKind::TinyCrackOrDegenerateLoop
                };
                (kind, ids, Some(area))
            } else if simple_chain {
                (BoundaryKind::OpenChain, ids, None)
            } else {
                (BoundaryKind::AmbiguousBoundary, component, None)
            }
        } else {
            (BoundaryKind::AmbiguousBoundary, component, None)
        };
        result.push(BoundaryReview {
            kind,
            positions: ids,
            edge_count,
            perimeter,
            projected_area,
        });
    }
    result
}
fn edge_review(
    primitive: &Primitive,
    reps: &[u32],
    count: usize,
    tol: f64,
) -> Result<EdgeTopologyReview, TopologyReviewError> {
    let mut edges = BTreeMap::<Edge, Incidence>::new();
    let mut degenerate_faces = 0;
    for tri in &primitive.triangles {
        let mut row = [0; 3];
        for (i, &corner) in tri.iter().enumerate() {
            let id = *primitive
                .corner_to_position
                .get(corner as usize)
                .ok_or(TopologyReviewError::InvalidGeometry)?;
            row[i] = *reps
                .get(id as usize)
                .ok_or(TopologyReviewError::InvalidGeometry)?;
        }
        if row[0] == row[1] || row[1] == row[2] || row[2] == row[0] {
            degenerate_faces += 1;
            continue;
        }
        for (a, b) in [(row[0], row[1]), (row[1], row[2]), (row[2], row[0])] {
            let item = edges.entry((a.min(b), a.max(b))).or_default();
            item.uses += 1;
            item.forward += usize::from(a < b);
        }
    }
    let boundary_edges = edges.values().filter(|x| x.uses == 1).count();
    let nonmanifold_edges = edges.values().filter(|x| x.uses > 2).count();
    let inconsistent_winding_edges = edges
        .values()
        .filter(|x| x.uses == 2 && x.forward != 1)
        .count();
    let boundaries = boundaries(
        &primitive.positions,
        edges
            .into_iter()
            .filter(|(_, x)| x.uses == 1)
            .map(|(e, _)| e),
        tol,
    );
    Ok(EdgeTopologyReview {
        positions: count,
        triangles: primitive.triangles.len(),
        boundary_edges,
        nonmanifold_edges,
        inconsistent_winding_edges,
        degenerate_faces,
        boundaries,
    })
}
/// Single primitive geometry, no topology edit. Closed boundary candidates
/// after grouping are actual openings at chosen tolerance, but user intent
/// remains unknown. Multi-primitive cross-material seams are out of scope.
pub fn review_mesh_topology(
    primitive: &Primitive,
    tolerance: f64,
) -> Result<MeshTopologyReview, TopologyReviewError> {
    if primitive.triangles.len() > MAX_TRIANGLES {
        return Err(TopologyReviewError::ResourceLimit);
    }
    let grouped = distance_groups(&primitive.positions, tolerance)?;
    let raw = (0..primitive.positions.len() as u32).collect::<Vec<_>>();
    Ok(MeshTopologyReview {
        raw: edge_review(primitive, &raw, raw.len(), tolerance)?,
        distance_grouped: edge_review(
            primitive,
            &grouped.representatives,
            grouped.count,
            tolerance,
        )?,
        distance_pairs: grouped.pairs,
        ambiguous_distance_groups: grouped.ambiguous,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn mesh(positions: Vec<[f64; 3]>, triangles: Vec<[u32; 3]>) -> Primitive {
        Primitive {
            corner_to_position: (0..positions.len() as u32).collect(),
            positions,
            triangles,
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        }
    }
    #[test]
    fn split_tetrahedron_radius_crosses_grid_boundaries_without_an_edit() {
        let original = [
            [0.9999999e-6, 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
        ];
        let faces = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for (i, f) in faces.iter().enumerate() {
            let base = pos.len() as u32;
            for &v in f {
                let mut p = original[v];
                if i == 1 && v == 0 {
                    p[0] += 0.2e-6;
                }
                pos.push(p);
            }
            tris.push([base, base + 1, base + 2]);
        }
        let p = mesh(pos, tris);
        let r = review_mesh_topology(&p, 1e-6).unwrap();
        assert_eq!(r.raw.boundary_edges, 12);
        assert_eq!(r.distance_grouped.positions, 4);
        assert!(r.distance_grouped.closed_edge_manifold());
        assert_eq!(p.positions.len(), 12);
        assert_eq!(p.triangles.len(), 4);
    }
    #[test]
    fn intentional_sheet_perimeter_is_an_opening_not_authorized_patch() {
        let p = mesh(
            vec![[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]],
            vec![[0, 1, 2], [0, 2, 3]],
        );
        let r = review_mesh_topology(&p, 1e-6).unwrap();
        assert_eq!(r.distance_grouped.boundary_edges, 4);
        assert_eq!(r.distance_grouped.boundaries.len(), 1);
        let b = &r.distance_grouped.boundaries[0];
        assert_eq!(b.kind, BoundaryKind::ClosedOpeningCandidate);
        assert_eq!(b.projected_area, Some(1.));
        assert_eq!(b.perimeter, 4.);
        assert!(!r.distance_grouped.closed_edge_manifold());
    }
    #[test]
    fn transitive_chain_is_ambiguous_and_nonmanifold_is_distinct() {
        let g = distance_groups(&[[0., 0., 0.], [0.8e-6, 0., 0.], [1.6e-6, 0., 0.]], 1e-6).unwrap();
        assert_eq!(g.ambiguous, 1);
        assert_eq!(g.representatives, vec![0, 1, 2]);
        let p = mesh(
            vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [0., 1., 0.],
                [0., -1., 0.],
                [0., 0., 1.],
            ],
            vec![[0, 1, 2], [1, 0, 3], [0, 1, 4]],
        );
        let r = review_mesh_topology(&p, 1e-6).unwrap();
        assert_eq!(r.distance_grouped.nonmanifold_edges, 1);
        assert!(!r.distance_grouped.closed_edge_manifold());
    }
}
