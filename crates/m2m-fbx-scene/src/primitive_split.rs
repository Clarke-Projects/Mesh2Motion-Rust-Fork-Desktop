//! Reusable bounded canonical geometry partition. Material identity stays
//! source-authenticated and pending: no fake MaterialId, no material=None
//! primitive for an authored material, no shader or full scene claim.
use crate::geometry_graph::{project_known_geometry, GeometryProjection};
use crate::node_graph::GraphError;
use crate::uv_graph::{KnownUvFixture, TriangleCornerWitness};
use m2m_scene::{Limits, UvSet};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::SourceId;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub enum SplitError {
    Source(GraphError),
    Invalid(&'static str),
    Limit(&'static str),
}
type SplitResult<T> = Result<T, SplitError>;
fn invalid<T>(msg: &'static str) -> SplitResult<T> {
    Err(SplitError::Invalid(msg))
}
fn limit<T>(msg: &'static str) -> SplitResult<T> {
    Err(SplitError::Limit(msg))
}
fn add(a: usize, b: usize) -> SplitResult<usize> {
    a.checked_add(b)
        .ok_or(SplitError::Limit("split count overflow"))
}
fn mul(a: usize, b: usize) -> SplitResult<usize> {
    a.checked_mul(b)
        .ok_or(SplitError::Limit("split count overflow"))
}

/// Typed geometry pending a semantically qualified actual material binding.
/// All dense indices are primitive-local. Original provenance indices are
/// separate; equal float values never merge source point or corner identity.
#[derive(Debug, Clone)]
pub struct StagedPrimitive {
    pub source_geometry: SourceId,
    pub source_material: SourceId,
    pub source_material_slot: usize,
    pub positions: Vec<[f64; 3]>,
    pub corner_to_position: Vec<u32>,
    pub triangles: Vec<[u32; 3]>,
    pub corner_normals: Vec<[f64; 3]>,
    pub uv_sets: Vec<UvSet>,
    /// local position -> original source control point, ascending source order.
    pub source_points: Vec<u32>,
    /// local corner -> original polygon corner, ascending source order.
    pub source_corners: Vec<u32>,
    /// local triangle -> actual source codec triangle ordinal and polygon ID.
    pub source_triangles: Vec<(usize, usize)>,
}
#[derive(Debug)]
pub struct SplitProjection {
    geometry: GeometryProjection,
    primitives: Vec<StagedPrimitive>,
}
impl SplitProjection {
    pub fn geometry(&self) -> &GeometryProjection {
        &self.geometry
    }
    pub fn primitives(&self) -> &[StagedPrimitive] {
        &self.primitives
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
}
/// Generic pure input boundary for future authenticated adapters. No fixture
/// identity logic inside the splitting algorithm. Current public FBX caller
/// admits only the seven known geometry profiles.
pub(crate) struct SplitInput<'a> {
    pub source_geometry: SourceId,
    pub positions: &'a [[f64; 3]],
    pub corner_to_point: &'a [u32],
    pub polygons: &'a [(u32, u32)],
    pub triangles: &'a [TriangleCornerWitness],
    pub face_materials: &'a [i64],
    pub material_order: &'a [i64],
    pub corner_normals: &'a [[f64; 3]],
    pub uv_sets: &'a [UvSet],
}
pub fn split_known_geometry(
    fixture: KnownUvFixture,
    bytes: &[u8],
    limits: &Limits,
) -> SplitResult<SplitProjection> {
    let geometry = project_known_geometry(fixture, bytes).map_err(SplitError::Source)?;
    split_acquired_geometry(geometry, limits)
}

pub(crate) fn split_acquired_geometry(
    geometry: GeometryProjection,
    limits: &Limits,
) -> SplitResult<SplitProjection> {
    let uv = geometry.uv();
    let material_order = uv
        .material()
        .materials
        .iter()
        .map(|m| m.raw.id)
        .collect::<Vec<_>>();
    // Exact authenticated named UV sets expanded to original polygon corners;
    // original indexed raw receipts remain available on GeometryProjection.
    let mut uv_sets = Vec::new();
    for set in uv.sets() {
        let name = std::str::from_utf8(set.raw.name)
            .map_err(|_| SplitError::Invalid("UV set name is not UTF-8"))?;
        let i = u16::try_from(set.codec_set_index)
            .map_err(|_| SplitError::Limit("UV set ID exceeds canonical range"))?;
        let corners = set
            .codec_corner_indices
            .iter()
            .map(|&i| set.codec_pool_bits[i as usize].map(f64::from_bits))
            .collect();
        uv_sets.push(UvSet {
            set: i,
            name: name.to_owned(),
            corners,
        });
    }
    let input = SplitInput {
        source_geometry: SourceId(geometry.raw().geometry),
        positions: geometry.positions(),
        corner_to_point: uv.corner_to_point(),
        polygons: uv.polygons(),
        triangles: uv.triangles(),
        face_materials: &uv.material().face_material_sources,
        material_order: &material_order,
        corner_normals: geometry.corner_normals(),
        uv_sets: &uv_sets,
    };
    let primitives = split_geometry(&input, limits)?;
    Ok(SplitProjection {
        geometry,
        primitives,
    })
}
#[derive(Default)]
struct Bucket {
    triangle_indexes: Vec<usize>,
    corners: BTreeSet<u32>,
    points: BTreeSet<u32>,
}
pub(crate) fn split_geometry(
    input: &SplitInput<'_>,
    limits: &Limits,
) -> SplitResult<Vec<StagedPrimitive>> {
    let points = input.positions.len();
    let corners = input.corner_to_point.len();
    let tris = input.triangles.len();
    let mats = input.material_order.len();
    if points == 0
        || corners == 0
        || tris == 0
        || mats == 0
        || input.polygons.is_empty()
        || input.uv_sets.is_empty()
    {
        return invalid("empty source geometry/material/UV inventory");
    }
    if points > limits.positions
        || corners > limits.corners
        || tris > limits.triangles
        || mats > limits.records
        || points > u32::MAX as usize
        || corners > u32::MAX as usize
        || input.polygons.len() > limits.references
    {
        return limit("source split inventory exceeds limits");
    }
    let attributes = mul(corners, add(input.uv_sets.len(), 1)?)?;
    let reference_budget = add(
        add(mul(tris, 3)?, mul(corners, 2)?)?,
        add(points, add(input.polygons.len(), mats)?)?,
    )?;
    if attributes > limits.attribute_values
        || reference_budget > limits.references
        || input.uv_sets.len() > limits.references
    {
        return limit("source split attribute/reference limits");
    }
    let mut text = 0usize;
    for u in input.uv_sets {
        text = add(text, u.name.len())?;
    }
    if mul(text, mats)? > limits.text_bytes {
        return limit("source split UV text limits");
    }
    if input.positions.iter().flatten().any(|v| !v.is_finite())
        || input.corner_to_point.iter().any(|&i| i as usize >= points)
        || input.corner_normals.len() != corners
        || input
            .corner_normals
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
        || input.face_materials.len() != input.polygons.len()
    {
        return invalid("source position/corner/normal/material evidence differs");
    }
    let mut uv_ids = BTreeSet::new();
    let mut uv_names = BTreeSet::new();
    for u in input.uv_sets {
        if u.name.is_empty()
            || !uv_ids.insert(u.set)
            || !uv_names.insert(u.name.as_str())
            || u.corners.len() != corners
            || u.corners.iter().flatten().any(|v| !v.is_finite())
        {
            return invalid("duplicate/malformed source UV set");
        }
    }
    let slots = input
        .material_order
        .iter()
        .enumerate()
        .map(|(i, &source)| (source, i))
        .collect::<BTreeMap<_, _>>();
    if slots.len() != mats || slots.contains_key(&0) || input.source_geometry.0 == 0 {
        return invalid("duplicate/reserved source identity");
    }
    let mut cursor = 0usize;
    let mut expected_triangles = 0usize;
    for &(begin, count) in input.polygons {
        if begin as usize != cursor || count < 3 {
            return invalid("source polygon ranges not contiguous");
        }
        cursor = add(cursor, count as usize)?;
        expected_triangles = add(expected_triangles, count as usize - 2)?;
    }
    if cursor != corners || expected_triangles != tris {
        return invalid("source face/triangle inventory differs");
    }
    for &m in input.face_materials {
        if !slots.contains_key(&m) {
            return invalid("source face has unknown material ID");
        }
    }
    let mut buckets = (0..mats).map(|_| Bucket::default()).collect::<Vec<_>>();
    let mut used_corners = BTreeSet::new();
    let mut used_points = BTreeSet::new();
    let mut seen_triangles = BTreeSet::new();
    let mut counts = vec![0usize; input.polygons.len()];
    for (i, t) in input.triangles.iter().enumerate() {
        let &(begin, count) = input
            .polygons
            .get(t.polygon)
            .ok_or(SplitError::Invalid("triangle has unknown polygon"))?;
        let end = begin
            .checked_add(count)
            .ok_or(SplitError::Limit("source polygon extent overflow"))?;
        let mut canonical = t.corners;
        canonical.sort_unstable();
        if canonical[0] == canonical[1]
            || canonical[1] == canonical[2]
            || canonical[0] < begin
            || canonical[2] >= end
            || !seen_triangles.insert((t.polygon, canonical))
            || input.face_materials[t.polygon] != t.material_source
        {
            return invalid("triangle repeated, crosses polygon or material differs");
        }
        let slot = slots[&t.material_source];
        let b = &mut buckets[slot];
        b.triangle_indexes.push(i);
        counts[t.polygon] += 1;
        for c in t.corners {
            let point = input.corner_to_point[c as usize];
            b.corners.insert(c);
            b.points.insert(point);
            used_corners.insert(c);
            used_points.insert(point);
        }
    }
    if counts
        .iter()
        .zip(input.polygons)
        .any(|(&n, &(_, c))| n != c as usize - 2)
        || used_corners.len() != corners
        || used_points.len() != points
        || buckets.iter().any(|b| b.triangle_indexes.is_empty())
    {
        return invalid("split would drop an authored polygon/corner/point/material slot");
    }
    // A control point shared by different materials appears in each compact
    // local pool. Count this before allocating final dense geometry.
    let duplicated_points = buckets
        .iter()
        .try_fold(0usize, |n, b| add(n, b.points.len()))?;
    if duplicated_points > limits.positions {
        return limit("split duplicated point pools exceed limit");
    }
    let mut result = Vec::new();
    for (slot, b) in buckets.into_iter().enumerate() {
        let source_points = b.points.into_iter().collect::<Vec<_>>();
        let source_corners = b.corners.into_iter().collect::<Vec<_>>();
        let local_positions = source_points
            .iter()
            .map(|&i| input.positions[i as usize])
            .collect();
        let local_corner_indices = source_corners
            .iter()
            .map(|&c| {
                let p = input.corner_to_point[c as usize];
                source_points
                    .binary_search(&p)
                    .ok()
                    .and_then(|i| u32::try_from(i).ok())
                    .ok_or(SplitError::Invalid("point provenance remap failed"))
            })
            .collect::<SplitResult<Vec<_>>>()?;
        let corner_normals = source_corners
            .iter()
            .map(|&c| input.corner_normals[c as usize])
            .collect();
        let uv_sets = input
            .uv_sets
            .iter()
            .map(|u| UvSet {
                set: u.set,
                name: u.name.clone(),
                corners: source_corners
                    .iter()
                    .map(|&c| u.corners[c as usize])
                    .collect(),
            })
            .collect();
        let mut triangles = Vec::new();
        let mut source_triangles = Vec::new();
        for i in b.triangle_indexes {
            let t = input.triangles[i];
            let mut corners = [0; 3];
            for (dst, src) in corners.iter_mut().zip(t.corners) {
                *dst = source_corners
                    .binary_search(&src)
                    .ok()
                    .and_then(|i| u32::try_from(i).ok())
                    .ok_or(SplitError::Invalid("corner provenance remap failed"))?;
            }
            triangles.push(corners);
            source_triangles.push((i, t.polygon));
        }
        result.push(StagedPrimitive {
            source_geometry: input.source_geometry,
            source_material: SourceId(input.material_order[slot]),
            source_material_slot: slot,
            positions: local_positions,
            corner_to_position: local_corner_indices,
            triangles,
            corner_normals,
            uv_sets,
            source_points,
            source_corners,
            source_triangles,
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reusable_synthetic_split_preserves_equal_value_distinct_ids_and_material_order() {
        let positions = [
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [2., 1., 0.],
        ];
        // Distinct control points 1 and 4 have equal values. Source IDs must
        // never merge. Point 2 is shared by two polygons/materials.
        let corner_to_point = [0, 1, 2, 3, 4, 5, 2];
        let polygons = [(0, 4), (4, 3)];
        let triangles = [
            TriangleCornerWitness {
                polygon: 0,
                corners: [0, 1, 2],
                material_source: 11,
            },
            TriangleCornerWitness {
                polygon: 0,
                corners: [0, 2, 3],
                material_source: 11,
            },
            TriangleCornerWitness {
                polygon: 1,
                corners: [4, 5, 6],
                material_source: 22,
            },
        ];
        let uv_sets = [
            UvSet {
                set: 0,
                name: "a".into(),
                corners: (0..7).map(|i| [i as f64, 0.]).collect(),
            },
            UvSet {
                set: 1,
                name: "b".into(),
                corners: (0..7).map(|i| [0., i as f64]).collect(),
            },
        ];
        let normals = [[0., 0., 1.]; 7];
        let material_order = [22, 11];
        let mut input = SplitInput {
            source_geometry: SourceId(100),
            positions: &positions,
            corner_to_point: &corner_to_point,
            polygons: &polygons,
            triangles: &triangles,
            face_materials: &[11, 22],
            material_order: &material_order,
            corner_normals: &normals,
            uv_sets: &uv_sets,
        };
        let result = split_geometry(&input, &Limits::default()).unwrap();
        assert_eq!(result[0].source_material, SourceId(22));
        assert_eq!(result[0].source_points, [2, 4, 5]);
        assert_eq!(result[0].source_corners, [4, 5, 6]);
        assert_eq!(result[1].source_material, SourceId(11));
        assert_eq!(result[1].source_points, [0, 1, 2, 3]);
        assert_eq!(result[1].triangles, [[0, 1, 2], [0, 2, 3]]);
        assert_eq!(result[0].triangles, [[0, 1, 2]]);
        assert_eq!(result[0].corner_to_position, [1, 2, 0]);
        assert_eq!(result[0].uv_sets[0].corners, [[4., 0.], [5., 0.], [6., 0.]]);
        let mut bad = triangles;
        bad[2].corners = [3, 5, 6];
        input.triangles = &bad;
        assert!(split_geometry(&input, &Limits::default()).is_err());
        input.triangles = &triangles;
        let mut bad = triangles;
        bad[1].corners = [0, 1, 2];
        input.triangles = &bad;
        assert!(split_geometry(&input, &Limits::default()).is_err());
        input.triangles = &triangles;
        input.material_order = &[11, 11];
        assert!(split_geometry(&input, &Limits::default()).is_err());
        input.material_order = &material_order;
        assert!(split_geometry(
            &input,
            &Limits {
                positions: 6,
                ..Limits::default()
            }
        )
        .is_err());
        assert!(split_geometry(
            &input,
            &Limits {
                attribute_values: 20,
                ..Limits::default()
            }
        )
        .is_err());
    }
}
