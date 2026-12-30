//! Exact source connected-component inventory shared by geometry reviews.
//! Grouping canonicalizes signed zero and otherwise exact numeric equality
//! in ORIGINAL source coordinates, before any f64 world transform. This is
//! diagnostic seam grouping, never mesh welding or semantic inference.
//! Topological closure does not certify geometric separation, absence of
//! self-intersection, an attachment, anatomy, a skeleton or weights.
use crate::{
    auto_rig_centerline::DetachedComponent, Affine64, NodeId, Primitive, PrimitiveId,
    ValidatedScene,
};
use std::collections::{BTreeMap, BTreeSet};

type V = [f64; 3];
const MAX_ROWS: usize = 200_000;
const MAX_TRIANGLES: usize = 200_000;
const MAX_CORNERS: usize = 3 * MAX_TRIANGLES;
const MAX_COMPONENTS: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryError {
    InvalidScope,
    InvalidGeometry,
    Budget,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurfaceTopology {
    ClosedOrientedManifold,
    OpenOrientedManifold,
    Ambiguous,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TopologyCounts {
    pub kind: SurfaceTopology,
    pub boundary_edges: usize,
    pub nonmanifold_edges: usize,
    pub same_winding_edges: usize,
    /// A valid open link is a connected path; a valid closed link is a cycle.
    pub nonmanifold_vertices: usize,
    /// Compatibility with earlier spherical closed-only vertex link review.
    pub closed_link_failures: usize,
    pub degenerate_faces: usize,
    pub duplicate_faces: usize,
    pub euler: i64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct AlignedPoint {
    pub representative_source_row: u32,
    /// Every exact coordinate alias, retained as its original source ID.
    pub source_rows: Vec<u32>,
    pub world_m: V,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentFace {
    pub source_triangle: u32,
    pub source_corners: [u32; 3],
    pub source_points: [u32; 3],
    /// Indices into this component's `aligned_points`, not original IDs.
    pub aligned_indices: [usize; 3],
}
#[derive(Clone, Debug, PartialEq)]
pub struct SourceComponent {
    /// Minimum exact alias source row, stable for this immutable primitive.
    /// Component indices may change under source renumbering; map identities
    /// back through the explicit row permutation before comparing.
    pub identifier: u32,
    pub source_points: Vec<u32>,
    pub referenced_source_points: Vec<u32>,
    pub source_corners: Vec<u32>,
    pub source_triangles: Vec<u32>,
    pub aligned_points: Vec<AlignedPoint>,
    pub faces: Vec<ComponentFace>,
    pub topology: TopologyCounts,
}
impl SourceComponent {
    /// Membership for existing detached candidate verifier ONLY when all
    /// exact alias rows are actually referenced and the surface is closed.
    /// Additional proximity, self-intersection, center and continuous segment
    /// checks remain the caller's independent verifier responsibility.
    pub fn detached_candidate(&self) -> Option<DetachedComponent> {
        (self.topology.kind == SurfaceTopology::ClosedOrientedManifold
            && self.source_points == self.referenced_source_points)
            .then(|| DetachedComponent {
                positions: self.referenced_source_points.clone(),
                corners: self.source_corners.clone(),
            })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PrimitiveInventory {
    pub geometry_to_world: Affine64,
    pub components: Vec<SourceComponent>,
    /// Source row not used by any triangle, even if an exact alias of one.
    pub unreferenced_source_points: Vec<u32>,
    pub unreferenced_source_corners: Vec<u32>,
    aligned_positions: Vec<V>,
    source_corner_to_position: Vec<u32>,
    source_triangle_corners: Vec<[u32; 3]>,
}
impl PrimitiveInventory {
    /// Original row order, transformed in f64 exactly once. The result is a
    /// diagnostic geometry-only primitive for existing candidate/lamina
    /// verifiers in the same aligned metre space; never a render/export asset.
    pub fn aligned_geometry(&self) -> Primitive {
        Primitive {
            positions: self.aligned_positions.clone(),
            corner_to_position: self.source_corner_to_position.clone(),
            triangles: self.source_triangle_corners.clone(),
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SceneInventory {
    pub instance: NodeId,
    pub primitive: PrimitiveId,
    pub source_sha256: Option<[u8; 32]>,
    pub inventory: PrimitiveInventory,
}
fn finite(p: V) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn key(p: V) -> [u64; 3] {
    p.map(|x| if x == 0. { 0 } else { x.to_bits() })
}
fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}
fn union(parent: &mut [usize], i: usize, j: usize) {
    let a = find(parent, i);
    let b = find(parent, j);
    if a != b {
        parent[a.max(b)] = a.min(b);
    }
}
fn triangle_area_twice([a, b, c]: [V; 3]) -> f64 {
    let u: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
    let v: [f64; 3] = std::array::from_fn(|i| c[i] - a[i]);
    let q = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    q[0].hypot(q[1]).hypot(q[2])
}
pub fn inventory(
    scene: &ValidatedScene,
    instance: NodeId,
    primitive: PrimitiveId,
) -> Result<SceneInventory, InventoryError> {
    let sc = scene.scene();
    let i = sc
        .nodes
        .get(instance.index())
        .and_then(|n| n.instance.as_ref())
        .ok_or(InventoryError::InvalidScope)?;
    let m = sc
        .meshes
        .get(i.mesh.index())
        .ok_or(InventoryError::InvalidScope)?;
    if !m.primitives.contains(&primitive) {
        return Err(InventoryError::InvalidScope);
    }
    let p = sc
        .primitives
        .get(primitive.index())
        .ok_or(InventoryError::InvalidScope)?;
    let world = scene
        .geometry_world(instance)
        .ok_or(InventoryError::InvalidScope)?;
    Ok(SceneInventory {
        instance,
        primitive,
        source_sha256: sc.source.content_sha256,
        inventory: inventory_primitive(p, world)?,
    })
}
/// Exact source rows/corners/faces, with no distance threshold. Multiple
/// source primitives/instances require separate inventories. No implicit
/// cross-material welding, near-gap repair or assignment of body components.
pub fn inventory_primitive(
    p: &Primitive,
    world: Affine64,
) -> Result<PrimitiveInventory, InventoryError> {
    use InventoryError::*;
    if p.positions.len() > MAX_ROWS
        || p.triangles.len() > MAX_TRIANGLES
        || p.corner_to_position.len() > MAX_CORNERS
    {
        return Err(Budget);
    }
    if p.positions.is_empty()
        || p.triangles.is_empty()
        || world.inverse().is_none()
        || p.corner_to_position
            .iter()
            .any(|&i| i as usize >= p.positions.len())
    {
        return Err(InvalidGeometry);
    }
    // Same exact source grouping previously embedded in spherical review.
    let mut ids = BTreeMap::new();
    let mut points = Vec::<AlignedPoint>::new();
    let mut map = Vec::with_capacity(p.positions.len());
    let mut aligned_positions = Vec::with_capacity(p.positions.len());
    for (i, &v) in p.positions.iter().enumerate() {
        let w = world.transform_point(v);
        if !finite(v) || !finite(w) {
            return Err(InvalidGeometry);
        }
        aligned_positions.push(w);
        let id = *ids.entry(key(v)).or_insert_with(|| {
            let k = points.len();
            points.push(AlignedPoint {
                representative_source_row: i as u32,
                source_rows: Vec::new(),
                world_m: w,
            });
            k
        });
        points[id].source_rows.push(i as u32);
        map.push(id);
    }
    let mut uf = (0..points.len()).collect::<Vec<_>>();
    let mut faces = Vec::with_capacity(p.triangles.len());
    let mut referenced = vec![false; points.len()];
    let mut used_rows = vec![false; p.positions.len()];
    let mut used_corners = vec![false; p.corner_to_position.len()];
    for (i, t) in p.triangles.iter().enumerate() {
        let mut v = [0; 3];
        let mut raw = [0; 3];
        for k in 0..3 {
            let corner = t[k] as usize;
            let row = *p.corner_to_position.get(corner).ok_or(InvalidGeometry)?;
            raw[k] = row;
            v[k] = map[row as usize];
            referenced[v[k]] = true;
            used_rows[row as usize] = true;
            used_corners[corner] = true;
        }
        union(&mut uf, v[0], v[1]);
        union(&mut uf, v[0], v[2]);
        faces.push(ComponentFace {
            source_triangle: i as u32,
            source_corners: *t,
            source_points: raw,
            aligned_indices: v,
        });
    }
    let mut comps = BTreeMap::<usize, (Vec<usize>, Vec<usize>)>::new();
    for (i, &used) in referenced.iter().enumerate() {
        if used {
            let root = find(&mut uf, i);
            comps.entry(root).or_default().0.push(i);
        }
    }
    if comps.len() > MAX_COMPONENTS {
        return Err(Budget);
    }
    for (i, t) in faces.iter().enumerate() {
        let root = find(&mut uf, t.aligned_indices[0]);
        comps.get_mut(&root).ok_or(InvalidGeometry)?.1.push(i);
    }
    let mut components = Vec::new();
    for (_, (vertices, triangles)) in comps {
        let dense = vertices
            .iter()
            .enumerate()
            .map(|(i, &v)| (v, i))
            .collect::<BTreeMap<_, _>>();
        let aligned_points = vertices
            .iter()
            .map(|&v| points[v].clone())
            .collect::<Vec<_>>();
        let mut source_points = aligned_points
            .iter()
            .flat_map(|p| p.source_rows.iter().copied())
            .collect::<Vec<_>>();
        source_points.sort_unstable();
        let mut source_corners = BTreeSet::new();
        let mut referenced_source_points = BTreeSet::new();
        let mut selected_faces = Vec::with_capacity(triangles.len());
        for i in triangles {
            let mut f = faces[i].clone();
            source_corners.extend(f.source_corners);
            referenced_source_points.extend(f.source_points);
            f.aligned_indices = f.aligned_indices.map(|k| dense[&k]);
            selected_faces.push(f);
        }
        let topology = topology(&aligned_points, &selected_faces)?;
        components.push(SourceComponent {
            identifier: source_points[0],
            source_points,
            referenced_source_points: referenced_source_points.into_iter().collect(),
            source_corners: source_corners.into_iter().collect(),
            source_triangles: selected_faces.iter().map(|f| f.source_triangle).collect(),
            aligned_points,
            faces: selected_faces,
            topology,
        });
    }
    Ok(PrimitiveInventory {
        geometry_to_world: world,
        components,
        unreferenced_source_points: used_rows
            .iter()
            .enumerate()
            .filter_map(|(i, &u)| (!u).then_some(i as u32))
            .collect(),
        unreferenced_source_corners: used_corners
            .iter()
            .enumerate()
            .filter_map(|(i, &u)| (!u).then_some(i as u32))
            .collect(),
        aligned_positions,
        source_corner_to_position: p.corner_to_position.clone(),
        source_triangle_corners: p.triangles.clone(),
    })
}
fn topology(
    points: &[AlignedPoint],
    faces: &[ComponentFace],
) -> Result<TopologyCounts, InventoryError> {
    let mut edges = BTreeMap::<(usize, usize), (usize, i32)>::new();
    let mut links = BTreeMap::<usize, Vec<(usize, usize)>>::new();
    let mut unique = BTreeSet::new();
    let mut degenerate_faces = 0;
    let mut duplicate_faces = 0;
    for f in faces {
        let t = f.aligned_indices;
        let a = triangle_area_twice(t.map(|i| points[i].world_m));
        if !a.is_finite() {
            return Err(InventoryError::InvalidGeometry);
        }
        let mut sorted = t;
        sorted.sort_unstable();
        if !unique.insert(sorted) {
            duplicate_faces += 1;
        }
        if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] || a <= 0. {
            degenerate_faces += 1;
            continue;
        }
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let row = edges.entry((a.min(b), a.max(b))).or_default();
            row.0 += 1;
            row.1 += if a < b { 1 } else { -1 };
            links.entry(a).or_default().push((b, t[(k + 2) % 3]));
        }
    }
    let boundary_edges = edges.values().filter(|e| e.0 == 1).count();
    let nonmanifold_edges = edges.values().filter(|e| e.0 > 2).count();
    let same_winding_edges = edges.values().filter(|e| e.0 == 2 && e.1 != 0).count();
    let mut nonmanifold_vertices = 0;
    let mut closed_link_failures = 0;
    for v in 0..points.len() {
        let Some(link) = links.get(&v) else {
            nonmanifold_vertices += 1;
            closed_link_failures += 1;
            continue;
        };
        let mut graph = BTreeMap::<usize, Vec<usize>>::new();
        let mut unique_link_edges = BTreeSet::new();
        let mut duplicate = false;
        for &(a, b) in link {
            if !unique_link_edges.insert((a.min(b), a.max(b))) {
                duplicate = true;
            }
            graph.entry(a).or_default().push(b);
            graph.entry(b).or_default().push(a);
        }
        let mut seen = BTreeSet::new();
        let mut todo = vec![*graph.keys().next().ok_or(InventoryError::InvalidGeometry)?];
        while let Some(i) = todo.pop() {
            if seen.insert(i) {
                todo.extend(graph[&i].iter().copied());
            }
        }
        let connected = seen.len() == graph.len();
        let cycle = connected && graph.values().all(|n| n.len() == 2);
        if !cycle {
            closed_link_failures += 1;
        }
        let path = connected
            && graph.values().filter(|n| n.len() == 1).count() == 2
            && graph.values().all(|n| (1..=2).contains(&n.len()));
        if duplicate || (!cycle && !path) {
            nonmanifold_vertices += 1;
        }
    }
    let euler = points.len() as i64 - edges.len() as i64 + faces.len() as i64;
    let kind = if nonmanifold_edges
        + same_winding_edges
        + nonmanifold_vertices
        + degenerate_faces
        + duplicate_faces
        > 0
    {
        SurfaceTopology::Ambiguous
    } else if boundary_edges > 0 {
        SurfaceTopology::OpenOrientedManifold
    } else {
        SurfaceTopology::ClosedOrientedManifold
    };
    Ok(TopologyCounts {
        kind,
        boundary_edges,
        nonmanifold_edges,
        same_winding_edges,
        nonmanifold_vertices,
        closed_link_failures,
        degenerate_faces,
        duplicate_faces,
        euler,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Primitive {
        // Two separate tetrahedra, an open triangle and one unreferenced
        // source alias. No geometry-based semantic assignments.
        let mut positions = vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [3., 0., 0.],
            [4., 0., 0.],
            [3., 1., 0.],
            [3., 0., 1.],
            [6., 0., 0.],
            [7., 0., 0.],
            [6., 1., 0.],
            [0., -0., 0.],
            [9., 9., 9.],
        ];
        let mut corner_to_position = (0..positions.len() as u32).collect::<Vec<_>>();
        let mut triangles = vec![
            [0, 2, 1],
            [0, 1, 3],
            [1, 2, 3],
            [2, 11, 3],
            [4, 6, 5],
            [4, 5, 7],
            [5, 6, 7],
            [6, 4, 7],
            [8, 9, 10],
        ];
        // Same geometric point with unreferenced distinct source row: cannot
        // be silently supplied as complete detached membership.
        positions.push([3., 0., 0.]);
        corner_to_position.push(13);
        // Another separate referenced corner of existing source point 5.
        corner_to_position.push(5);
        triangles[5][1] = 14;
        Primitive {
            positions,
            corner_to_position,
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
    fn exact_membership_open_shell_and_unreferenced_alias() {
        let p = fixture();
        let i = inventory_primitive(&p, Affine64::IDENTITY).unwrap();
        assert_eq!(i.components.len(), 3);
        let c = &i.components[0];
        assert_eq!(c.source_points, [0, 1, 2, 3, 11]);
        assert_eq!(c.aligned_points[0].source_rows, [0, 11]);
        assert_eq!(c.source_triangles, [0, 1, 2, 3]);
        assert_eq!(c.topology.kind, SurfaceTopology::ClosedOrientedManifold);
        assert!(c.detached_candidate().is_some());
        assert!(i.components[1].detached_candidate().is_none());
        assert_eq!(
            i.components[2].topology.kind,
            SurfaceTopology::OpenOrientedManifold
        );
        assert_eq!(i.components[2].topology.nonmanifold_vertices, 0);
        assert_eq!(i.components[2].topology.closed_link_failures, 3);
        assert_eq!(i.unreferenced_source_points, [12, 13]);
        assert!(i.unreferenced_source_corners.contains(&12));
        assert_eq!(i.aligned_geometry().triangles, p.triangles);
    }
    #[test]
    fn near_equal_never_grouped_and_duplicate_surface_ambiguous() {
        let mut p = fixture();
        p.positions[11][0] = 1e-12;
        let i = inventory_primitive(&p, Affine64::IDENTITY).unwrap();
        assert_eq!(i.components[0].aligned_points.len(), 5);
        assert!(i.components[0].detached_candidate().is_none());
        p.triangles.push(p.triangles[4]);
        let i = inventory_primitive(&p, Affine64::IDENTITY).unwrap();
        assert_eq!(i.components[1].topology.duplicate_faces, 1);
        assert_eq!(i.components[1].topology.kind, SurfaceTopology::Ambiguous);
    }
    #[test]
    fn exact_transform_and_malformed_source() {
        let p = fixture();
        let world = Affine64([0., 0., -1., 0., 1., 0., 1., 0., 0., 8., -2., 1.]);
        let a = inventory_primitive(&p, Affine64::IDENTITY).unwrap();
        let b = inventory_primitive(&p, world).unwrap();
        for (a, b) in a.components.iter().zip(&b.components) {
            assert_eq!(a.source_points, b.source_points);
            assert_eq!(a.source_triangles, b.source_triangles);
            assert_eq!(a.topology, b.topology);
            for (a, b) in a.aligned_points.iter().zip(&b.aligned_points) {
                assert_eq!(world.transform_point(a.world_m), b.world_m);
            }
        }
        let mut bad = p.clone();
        bad.corner_to_position[12] = 999;
        assert_eq!(
            inventory_primitive(&bad, Affine64::IDENTITY),
            Err(InventoryError::InvalidGeometry)
        );
        let mut bad = p;
        bad.positions[12][0] = f64::NAN;
        assert_eq!(
            inventory_primitive(&bad, Affine64::IDENTITY),
            Err(InventoryError::InvalidGeometry)
        );
    }
}
