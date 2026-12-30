//! Exact fixture-only skin attachment/cluster target identity. Raw matrix
//! records are evidence only, not evaluated bind, blend or associate semantics.
use crate::node_graph::{
    project_acquired_graph, GraphError, GraphProjection, KnownGraphFixture, ModelKind,
};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, Edge, EdgeKind, Matrix, SourceId,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct ClusterWitness {
    pub source: SourceId,
    pub source_record_offset: usize,
    pub raw_label: Vec<u8>,
    pub effective_index: usize,
    pub skin_edge_offset: usize,
    pub target_source: SourceId,
    pub target_effective_index: usize,
    pub target_edge_offset: usize,
    pub authored_matrices: Vec<Matrix>,
    /// Empty is absence, not an asserted default blend mode.
    pub authored_link_modes: Vec<Vec<u8>>,
    /// The actual converted matrix, not a reconstruction from raw matrices.
    pub codec_bind_to_world: Affine64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkinWitness {
    pub source: SourceId,
    pub source_record_offset: usize,
    pub raw_label: Vec<u8>,
    pub effective_index: usize,
    pub geometry_source: SourceId,
    pub geometry_effective_index: usize,
    pub geometry_edge_offset: usize,
    /// Empty is absence, not an asserted default skinning algorithm.
    pub authored_skin_types: Vec<Vec<u8>>,
    /// Exact source connection order, checked against effective skin order.
    pub clusters: Vec<ClusterWitness>,
}

#[derive(Debug)]
pub struct SkinGraphProjection {
    graph: GraphProjection,
    skins: Vec<SkinWitness>,
}
impl SkinGraphProjection {
    pub fn graph(&self) -> &GraphProjection {
        &self.graph
    }
    pub fn skins(&self) -> &[SkinWitness] {
        &self.skins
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
fn unique_edge<'a>(edges: &'a [&Edge]) -> Result<&'a Edge, GraphError> {
    match edges {
        [edge] if edge.kind == EdgeKind::Object => Ok(edge),
        _ => evidence("missing or ambiguous OO deformer edge"),
    }
}

/// The byte gate precedes acquisition; one acquisition drives both existing
/// exact source graph and skin graph. No arbitrary/modified-file admission.
pub fn project_known_skin_graph(
    fixture: KnownGraphFixture,
    bytes: &[u8],
) -> Result<SkinGraphProjection, GraphError> {
    if bytes != fixture.bytes() {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    project_acquired_skin_graph(fixture, bytes, &d)
}

pub(crate) fn project_acquired_skin_graph(
    fixture: KnownGraphFixture,
    bytes: &[u8],
    d: &Diagnostic,
) -> Result<SkinGraphProjection, GraphError> {
    let graph = project_acquired_graph(fixture, bytes, d)?;
    let skins = project_skin_identities(&graph, d)?;
    Ok(SkinGraphProjection { graph, skins })
}

fn project_skin_identities(
    graph: &GraphProjection,
    d: &Diagnostic,
) -> Result<Vec<SkinWitness>, GraphError> {
    let s = &d.scene;
    let objects: BTreeMap<_, _> = d.evidence.objects.iter().map(|o| (o.id, o)).collect();
    if objects.len() != d.evidence.objects.len() {
        return evidence("duplicate raw object");
    }
    let mut raw_skins = BTreeSet::new();
    let mut raw_clusters = BTreeSet::new();
    for o in &d.evidence.objects {
        if o.kind != b"Deformer" {
            continue;
        }
        match o.subtype.as_slice() {
            b"Skin" => {
                raw_skins.insert(o.id);
            }
            b"Cluster" => {
                raw_clusters.insert(o.id);
            }
            _ => return Err(GraphError::Unsupported("unqualified deformer kind")),
        }
    }
    if d.skins.len() != raw_skins.len()
        || d.clusters.len() != raw_clusters.len()
        || d.skins.len() != s.skin_deformers().len()
        || d.clusters.len() != s.skin_clusters().len()
    {
        return evidence("incomplete raw/effective deformer inventory");
    }
    let mut seen_skins = BTreeSet::new();
    let mut seen_clusters = BTreeSet::new();
    let mut consumed_edges = BTreeSet::new();
    let incident = |id: SourceId| {
        d.evidence
            .edges
            .iter()
            .filter(move |e| e.from == id || e.to == id)
    };
    let mut skins = Vec::new();
    for (index, identity) in d.skins.iter().enumerate() {
        let skin = &s.skin_deformers()[index];
        let id = identity.source;
        if identity.index != index
            || skin.source_id != Some(id.0)
            || !raw_skins.contains(&id)
            || !seen_skins.insert(id)
            || skin.clusters != identity.clusters
            || skin.clusters.is_empty()
        {
            return evidence("skin source/effective identity differs");
        }
        let object = objects[&id];
        if !object.skin_types.is_empty() {
            return Err(GraphError::Unsupported("explicit skin algorithm"));
        }
        let outgoing = incident(id).filter(|e| e.from == id).collect::<Vec<_>>();
        let geo_edge = unique_edge(&outgoing)?;
        let geo = graph
            .meshes()
            .iter()
            .find(|m| m.source == geo_edge.to)
            .ok_or(GraphError::Evidence(
                "skin geometry is not an exact known mesh",
            ))?;
        if s.meshes()[geo.effective_index].skin_deformers() != [index] {
            return evidence("skin geometry reciprocal attachment differs or multiple skins");
        }
        consumed_edges.insert(geo_edge.record_offset);
        let incoming = incident(id).filter(|e| e.to == id).collect::<Vec<_>>();
        let mut clusters = Vec::new();
        if incoming.len() != skin.clusters.len() {
            return evidence("skin incoming cluster inventory differs");
        }
        let mut seen_targets = BTreeSet::new();
        for (edge, &ci) in incoming.iter().zip(&skin.clusters) {
            let identity = d
                .clusters
                .get(ci)
                .ok_or(GraphError::Evidence("missing cluster identity"))?;
            let cluster = s
                .skin_clusters()
                .get(ci)
                .ok_or(GraphError::Evidence("missing effective cluster"))?;
            let cid = identity.source;
            if edge.kind != EdgeKind::Object
                || edge.from != cid
                || identity.index != ci
                || cluster.source_id != Some(cid.0)
                || !raw_clusters.contains(&cid)
                || !seen_clusters.insert(cid)
            {
                return evidence("cluster identity/order mismatch");
            }
            let raw = objects[&cid];
            if !raw.link_modes.is_empty() {
                return Err(GraphError::Unsupported("explicit cluster mode"));
            }
            let incoming = incident(cid).filter(|e| e.to == cid).collect::<Vec<_>>();
            let outgoing = incident(cid).filter(|e| e.from == cid).collect::<Vec<_>>();
            let target_edge = unique_edge(&incoming)?;
            if unique_edge(&outgoing)? != *edge {
                return evidence("cluster reciprocal skin edge differs");
            }
            let target = graph
                .nodes()
                .iter()
                .find(|n| n.source == target_edge.from)
                .ok_or(GraphError::Evidence(
                    "cluster target has no exact model identity",
                ))?;
            if target.kind != ModelKind::Limb
                || !seen_targets.insert(target.source)
                || identity.target != target.effective_index
                || cluster.bone_node != Some(target.effective_index)
            {
                return evidence("cluster target is ambiguous or not exact effective limb");
            }
            if !identity.transform_authored
                || !identity.transform_link_authored
                || raw
                    .matrices
                    .iter()
                    .map(|m| m.name.as_slice())
                    .collect::<BTreeSet<_>>()
                    != BTreeSet::from([
                        b"Transform".as_slice(),
                        b"TransformLink",
                        b"TransformAssociateModel",
                    ])
                || raw.matrices.len() != 3
            {
                return evidence("exact known authored matrix inventory differs");
            }
            let bind = Affine64(cluster.bind_to_world.0);
            if !bind.finite() || bind.inverse().is_none() {
                return evidence("invalid effective bind observation");
            }
            consumed_edges.insert(edge.record_offset);
            consumed_edges.insert(target_edge.record_offset);
            clusters.push(ClusterWitness {
                source: cid,
                source_record_offset: raw.record_offset,
                raw_label: raw.label.clone(),
                effective_index: ci,
                skin_edge_offset: edge.record_offset,
                target_source: target.source,
                target_effective_index: target.effective_index,
                target_edge_offset: target_edge.record_offset,
                authored_matrices: raw.matrices.clone(),
                authored_link_modes: raw.link_modes.clone(),
                codec_bind_to_world: bind,
            });
        }
        skins.push(SkinWitness {
            source: id,
            source_record_offset: object.record_offset,
            raw_label: object.label.clone(),
            effective_index: index,
            geometry_source: geo.source,
            geometry_effective_index: geo.effective_index,
            geometry_edge_offset: geo_edge.record_offset,
            authored_skin_types: object.skin_types.clone(),
            clusters,
        });
    }
    for geo in graph.meshes() {
        let expected = skins
            .iter()
            .filter(|s| s.geometry_source == geo.source)
            .map(|s| s.effective_index)
            .collect::<Vec<_>>();
        if s.meshes()[geo.effective_index].skin_deformers() != expected {
            return evidence("unassociated effective mesh skin");
        }
    }
    if seen_skins != raw_skins
        || seen_clusters != raw_clusters
        || d.evidence.edges.iter().any(|e| {
            (raw_skins.contains(&e.from)
                || raw_skins.contains(&e.to)
                || raw_clusters.contains(&e.from)
                || raw_clusters.contains(&e.to))
                && !consumed_edges.contains(&e.record_offset)
        })
    {
        return evidence("unconsumed raw deformer or connection");
    }
    Ok(skins)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inconsistent_duplicate_unassociated_and_non_object_edges_refuse_even_inside_qualified_graph()
    {
        let fixture = KnownGraphFixture::Bind;
        let mut d = raw::acquire(fixture.bytes()).unwrap();
        let graph = project_acquired_graph(fixture, fixture.bytes(), &d).unwrap();
        let source = d.clusters[0].source;
        let incoming = d
            .evidence
            .edges
            .iter()
            .find(|e| e.to == source)
            .unwrap()
            .clone();
        d.evidence.edges.push(incoming.clone());
        assert!(project_skin_identities(&graph, &d).is_err());
        d.evidence.edges.pop();
        let at = d
            .evidence
            .edges
            .iter()
            .position(|e| e == &incoming)
            .unwrap();
        let removed = d.evidence.edges.remove(at);
        assert!(project_skin_identities(&graph, &d).is_err());
        d.evidence.edges.insert(at, removed);
        d.evidence.edges[at].kind = EdgeKind::Property(b"wrong".to_vec());
        assert!(project_skin_identities(&graph, &d).is_err());
        d.evidence.edges[at].kind = EdgeKind::Object;
        let saved = d.clusters[0].target;
        d.clusters[0].target = d.clusters[1].target;
        assert!(project_skin_identities(&graph, &d).is_err());
        d.clusters[0].target = saved;
        assert!(project_skin_identities(&graph, &d).is_ok());
    }
}
