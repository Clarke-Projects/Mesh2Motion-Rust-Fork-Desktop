//! Exact known-fixture control point influence proof. Runtime codec sparse and
//! expanded weights are checked against independent pinned raw array evidence.
//! No mode inference, skin evaluator or arbitrary source admission.
use crate::node_graph::{GraphError, KnownGraphFixture};
use crate::skin_graph::{project_acquired_skin_graph, SkinGraphProjection, SkinWitness};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{self as raw, SourceId};

const SOURCE_POINTS: [[f64; 3]; 3] = [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.]];
const SOURCE_POLYGON: [i32; 3] = [0, 1, -3];
const SOURCE_INDICES: [[u32; 2]; 2] = [[0, 2], [1, 2]];
const SOURCE_WEIGHTS: [u64; 2] = [1.0f64.to_bits(), 0.5f64.to_bits()];

/// These offsets and IDs refer only to the independently byte-pinned exact
/// files. The raw editor collector does not currently expose weight arrays;
/// tests reparse them independently instead of trusting a decoder echo.
#[derive(Clone, Copy)]
struct Profile {
    skin: SourceId,
    mesh: SourceId,
    clusters: [SourceId; 2],
    position_offset: usize,
    polygon_offset: usize,
    index_offsets: [usize; 2],
    weight_offsets: [usize; 2],
}
fn profile(f: KnownGraphFixture) -> Option<Profile> {
    match f {
        KnownGraphFixture::Bind => Some(Profile {
            skin: SourceId(219070635),
            mesh: SourceId(374986469),
            clusters: [SourceId(979982577), SourceId(434915850)],
            position_offset: 10081,
            polygon_offset: 10187,
            index_offsets: [14446, 15177],
            weight_offsets: [14487, 15218],
        }),
        KnownGraphFixture::Animated => Some(Profile {
            skin: SourceId(921109595),
            mesh: SourceId(19596060),
            clusters: [SourceId(93114318), SourceId(252525028)],
            position_offset: 11563,
            polygon_offset: 11669,
            index_offsets: [16435, 17166],
            weight_offsets: [16476, 17207],
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseWeightWitness {
    pub cluster_source: SourceId,
    pub cluster_slot: usize,
    pub target_source: SourceId,
    pub source_index_record_offset: usize,
    pub source_weight_record_offset: usize,
    pub source_control_points: Vec<u32>,
    pub source_weight_bits: Vec<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfluenceWitness {
    /// Index in the actual SkinDeformer::clusters, not the global cluster index.
    pub cluster_slot: usize,
    pub cluster_source: SourceId,
    pub target_source: SourceId,
    pub weight_bits: u64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ControlPointWitness {
    pub source_control_point: usize,
    pub source_position_bits: [u64; 3],
    pub codec_effective_position: [f64; 3],
    /// Actual codec SkinDeformer::weights span, checked exactly.
    pub effective_weight_begin: usize,
    pub influences: Vec<InfluenceWitness>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct WeightWitness {
    pub skin_source: SourceId,
    pub geometry_source: SourceId,
    pub source_position_record_offset: usize,
    pub source_polygon_record_offset: usize,
    pub source_polygon_indices: Vec<i32>,
    /// Actual converter corner->control-point map, not triangle corner IDs.
    pub codec_corner_to_control_point: Vec<u32>,
    pub sparse_weights: Vec<SparseWeightWitness>,
    pub control_points: Vec<ControlPointWitness>,
    pub codec_max_influences: usize,
    /// Source contains no authored DQ weight arrays, and the actual dedicated
    /// codec DQ arrays are empty. This does not authenticate a skin algorithm.
    pub dq_arrays_absent: bool,
}
#[derive(Debug)]
pub struct WeightProjection {
    skin_graph: SkinGraphProjection,
    weights: Vec<WeightWitness>,
}
impl WeightProjection {
    pub fn skin_graph(&self) -> &SkinGraphProjection {
        &self.skin_graph
    }
    pub fn weights(&self) -> &[WeightWitness] {
        &self.weights
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
    pub const fn blend_semantics_supported(&self) -> bool {
        false
    }
}
fn evidence<T>(s: &'static str) -> Result<T, GraphError> {
    Err(GraphError::Evidence(s))
}

pub fn project_known_weights(
    fixture: KnownGraphFixture,
    bytes: &[u8],
) -> Result<WeightProjection, GraphError> {
    if fixture.bytes() != bytes {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    let skin_graph = project_acquired_skin_graph(fixture, bytes, &d)?;
    let weights = match (profile(fixture), skin_graph.skins()) {
        (None, []) => vec![],
        (Some(p), [skin]) => vec![qualify_weights(p, skin, &d)?],
        _ => return evidence("weight inventory differs from pinned source"),
    };
    Ok(WeightProjection {
        skin_graph,
        weights,
    })
}
fn qualify_weights(
    p: Profile,
    skin: &SkinWitness,
    d: &raw::Diagnostic,
) -> Result<WeightWitness, GraphError> {
    if skin.source != p.skin
        || skin.geometry_source != p.mesh
        || !skin.authored_skin_types.is_empty()
        || skin.clusters.len() != 2
    {
        return evidence("skin source profile differs");
    }
    let mesh = &d.scene.meshes()[skin.geometry_effective_index];
    let actual = &d.scene.skin_deformers()[skin.effective_index];
    let points = mesh.positions().values();
    let corners = mesh.positions().indices();
    let expected_corners = SOURCE_POLYGON.map(|i| if i < 0 { (-i - 1) as u32 } else { i as u32 });
    if mesh.num_vertices() != SOURCE_POINTS.len()
        || points != SOURCE_POINTS
        || corners != expected_corners
        || mesh.num_corners() != expected_corners.len()
        || mesh.faces().len() != 1
        || mesh.faces()[0].begin != 0
        || mesh.faces()[0].count != 3
    {
        return evidence("source control point/corner identity differs");
    }
    if !actual.dq_vertices.is_empty() || !actual.dq_weights.is_empty() {
        return evidence("unexpected authored codec DQ arrays");
    }
    let mut sparse = Vec::new();
    for (slot, source) in skin.clusters.iter().enumerate() {
        let c = &d.scene.skin_clusters()[source.effective_index];
        if source.source != p.clusters[slot]
            || !source.authored_link_modes.is_empty()
            || actual.clusters.get(slot) != Some(&source.effective_index)
            || c.vertices != SOURCE_INDICES[slot]
            || c.weights.iter().map(|w| w.to_bits()).collect::<Vec<_>>() != SOURCE_WEIGHTS
        {
            return evidence("sparse control point weight bits/order differ");
        }
        sparse.push(SparseWeightWitness {
            cluster_source: source.source,
            cluster_slot: slot,
            target_source: source.target_source,
            source_index_record_offset: p.index_offsets[slot],
            source_weight_record_offset: p.weight_offsets[slot],
            source_control_points: c.vertices.clone(),
            source_weight_bits: c.weights.iter().map(|w| w.to_bits()).collect(),
        });
    }
    let control_points = qualify_rows(actual, &sparse, points)?;
    Ok(WeightWitness {
        skin_source: skin.source,
        geometry_source: skin.geometry_source,
        source_position_record_offset: p.position_offset,
        source_polygon_record_offset: p.polygon_offset,
        source_polygon_indices: SOURCE_POLYGON.to_vec(),
        codec_corner_to_control_point: corners.to_vec(),
        sparse_weights: sparse,
        control_points,
        codec_max_influences: actual.max_weights_per_vertex,
        dq_arrays_absent: true,
    })
}
fn qualify_rows(
    actual: &fbx_rs::SkinDeformer,
    sparse: &[SparseWeightWitness],
    points: &[[f64; 3]],
) -> Result<Vec<ControlPointWitness>, GraphError> {
    if actual.vertices.len() != points.len() {
        return evidence("effective influence row count differs");
    }
    let mut expected = vec![Vec::<(usize, u64)>::new(); points.len()];
    for c in sparse {
        for (&point, &bits) in c.source_control_points.iter().zip(&c.source_weight_bits) {
            let row = expected
                .get_mut(point as usize)
                .ok_or(GraphError::Evidence("sparse point out of range"))?;
            if row.iter().any(|(slot, _)| *slot == c.cluster_slot) {
                return evidence("duplicate cluster control-point influence");
            }
            row.push((c.cluster_slot, bits));
        }
    }
    let mut next = 0usize;
    let mut max = 0usize;
    let mut rows = Vec::new();
    for (i, (row, mut wanted)) in actual.vertices.iter().zip(expected).enumerate() {
        wanted.sort_by(|a, b| f64::from_bits(b.1).total_cmp(&f64::from_bits(a.1)));
        let end = next
            .checked_add(wanted.len())
            .ok_or(GraphError::Evidence("weight row extent overflow"))?;
        if row.weight_begin != next
            || row.num_weights != wanted.len()
            || row.dq_weight.to_bits() != 0.0f64.to_bits()
        {
            return evidence("effective influence row span or codec DQ observation differs");
        }
        let weights = actual
            .weights
            .get(next..end)
            .ok_or(GraphError::Evidence("weight row span out of bounds"))?;
        let mut influences = Vec::new();
        for (w, (slot, bits)) in weights.iter().zip(wanted) {
            if w.cluster_index != slot || w.weight.to_bits() != bits {
                return evidence("mapped weight slot/bits/order differs");
            }
            let c = sparse.get(slot).ok_or(GraphError::Evidence(
                "weight slot missing exact cluster source",
            ))?;
            influences.push(InfluenceWitness {
                cluster_slot: slot,
                cluster_source: c.cluster_source,
                target_source: c.target_source,
                weight_bits: bits,
            });
        }
        rows.push(ControlPointWitness {
            source_control_point: i,
            source_position_bits: SOURCE_POINTS[i].map(f64::to_bits),
            codec_effective_position: points[i],
            effective_weight_begin: next,
            influences,
        });
        max = max.max(weights.len());
        next = end;
    }
    if next != actual.weights.len() || max != actual.max_weights_per_vertex {
        return evidence("effective influence inventory differs");
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupted_codec_rows_cannot_qualify() {
        let f = KnownGraphFixture::Bind;
        let d = raw::acquire(f.bytes()).unwrap();
        let p = project_known_weights(f, f.bytes()).unwrap();
        let witness = &p.weights()[0];
        let source = &d.scene.skin_deformers()[0];
        let points = d.scene.meshes()[0].positions().values();
        let check = |s: &fbx_rs::SkinDeformer| qualify_rows(s, &witness.sparse_weights, points);
        assert!(check(source).is_ok());
        let mut changed = source.clone();
        changed.weights.swap(2, 3);
        assert!(check(&changed).is_err());
        let mut changed = source.clone();
        changed.weights[0].weight = 0.25;
        assert!(check(&changed).is_err());
        let mut changed = source.clone();
        changed.vertices[2].weight_begin = 1;
        assert!(check(&changed).is_err());
        let mut changed = source.clone();
        changed.max_weights_per_vertex = 1;
        assert!(check(&changed).is_err());
    }
}
