//! Exact fixture-only source-ID graph and mesh-attachment evidence.
//! Actual converter scene-local matrices are retained separately from raw
//! authored properties and skin/bind matrices. No canonical scene admission,
//! generated-helper mapping, source transform evaluator or editor activation.
use crate::source_space::{qualify_known_space, SourceSpaceWitness};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, EdgeKind, Property, Scalar, SourceId,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownGraphFixture {
    Transformed,
    Instanced,
    Bind,
    Animated,
}
impl KnownGraphFixture {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Transformed => {
                include_bytes!("../../fbx-loader/tests/fixtures/fixture-transformed.fbx")
            }
            Self::Instanced => {
                include_bytes!("../../fbx-loader/tests/fixtures/fixture-instanced.fbx")
            }
            Self::Bind => include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx"),
            Self::Animated => {
                include_bytes!("../../fbx-loader/tests/fixtures/fixture-armature-anim.fbx")
            }
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Transformed => "fixture-transformed.fbx",
            Self::Instanced => "fixture-instanced.fbx",
            Self::Bind => "fixture-oracle-bind.fbx",
            Self::Animated => "fixture-armature-anim.fbx",
        }
    }
    const fn time_profile(self) -> (i64, u32) {
        match self {
            Self::Instanced => (11, 24),
            _ => (6, 30),
        }
    }
}

#[derive(Debug)]
pub enum GraphError {
    UnapprovedBytes,
    Acquisition(raw::Error),
    Unsupported(&'static str),
    Evidence(&'static str),
}

/// This capability distinguishes source graph identity and actual effective
/// transforms from editor-domain scene completeness and qualification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphAdmission {
    ExactKnownGraphOnly,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    Mesh,
    Null,
    Limb,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    pub source: SourceId,
    /// Existing public converter index, not a canonical editor NodeId.
    pub effective_index: usize,
    pub source_record_offset: usize,
    pub raw_label: Vec<u8>,
    pub raw_subtype: Vec<u8>,
    pub kind: ModelKind,
    pub effective_name: String,
    /// Root association is the authored reserved source ID zero. It is not
    /// itself a Model node or a generated editor root.
    pub authored_parent: SourceId,
    pub parent_edge_offset: usize,
    /// Actual converter parent index (synthetic root is zero).
    pub effective_parent_index: usize,
    pub effective_parent: Option<SourceId>,
    /// Original OO source edge order, not silently reordered to public order.
    pub authored_children: Vec<SourceId>,
    pub effective_children: Vec<SourceId>,
    pub authored_properties: Vec<Property>,
    /// Actual effective converter scene matrices, in that converter's
    /// already observed fixture domain. Not bind locals or inferred TRS.
    pub effective_local: Affine64,
    pub effective_world: Affine64,
    pub geometry_to_node: Affine64,
    pub geometry_world: Affine64,
    pub mesh: Option<SourceId>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeshAttachment {
    pub source_node: SourceId,
    pub effective_node_index: usize,
    pub source_edge_offset: usize,
    pub geometry_to_node: Affine64,
    pub geometry_world: Affine64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct GraphMesh {
    pub source: SourceId,
    pub effective_index: usize,
    pub source_record_offset: usize,
    pub raw_label: Vec<u8>,
    pub instances: Vec<MeshAttachment>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SourceProfile {
    /// Exact selected original GlobalSettings (raw scalar bits/descriptors).
    pub authored_settings: Vec<Property>,
    /// Retained raw template values, NOT associated/applied to arbitrary
    /// models. Raw object property absence remains explicit.
    pub unassociated_template_properties: Vec<Property>,
    /// Pinned converter settings getter records the source unit, not target.
    pub codec_reported_source_unit_meters: f64,
    /// Explicit separately verified target profile and total world map.
    pub source_space: SourceSpaceWitness,
    pub effective_frames_per_second: f64,
}

#[derive(Debug)]
pub struct GraphProjection {
    fixture: KnownGraphFixture,
    source_sha256: [u8; 32],
    source_version: u32,
    profile: SourceProfile,
    nodes: Vec<GraphNode>,
    authored_model_order: Vec<SourceId>,
    authored_roots: Vec<SourceId>,
    effective_roots: Vec<SourceId>,
    meshes: Vec<GraphMesh>,
}
impl GraphProjection {
    pub const fn admission(&self) -> GraphAdmission {
        GraphAdmission::ExactKnownGraphOnly
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
    pub const fn fixture(&self) -> KnownGraphFixture {
        self.fixture
    }
    pub const fn source_sha256(&self) -> &[u8; 32] {
        &self.source_sha256
    }
    pub const fn source_version(&self) -> u32 {
        self.source_version
    }
    pub fn source_profile(&self) -> &SourceProfile {
        &self.profile
    }
    pub fn nodes(&self) -> &[GraphNode] {
        &self.nodes
    }
    pub fn authored_model_order(&self) -> &[SourceId] {
        &self.authored_model_order
    }
    pub fn authored_roots(&self) -> &[SourceId] {
        &self.authored_roots
    }
    pub fn effective_roots(&self) -> &[SourceId] {
        &self.effective_roots
    }
    pub fn meshes(&self) -> &[GraphMesh] {
        &self.meshes
    }
}

fn evidence<T>(s: &'static str) -> Result<T, GraphError> {
    Err(GraphError::Evidence(s))
}
fn unique<T: Ord + Copy>(items: &[T]) -> bool {
    items.iter().copied().collect::<BTreeSet<_>>().len() == items.len()
}
fn same_set<T: Ord + Copy>(a: &[T], b: &[T]) -> bool {
    a.len() == b.len()
        && unique(a)
        && unique(b)
        && a.iter().copied().collect::<BTreeSet<_>>() == b.iter().copied().collect::<BTreeSet<_>>()
}
fn usable(m: Affine64) -> bool {
    m.finite() && m.inverse().is_some()
}
fn near(a: Affine64, b: Affine64) -> bool {
    a.0.iter().zip(b.0).all(|(a, b)| {
        a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
    })
}
fn int(v: &Scalar) -> Option<i64> {
    match v {
        Scalar::I32(v) => Some(i64::from(*v)),
        Scalar::I64(v) => Some(*v),
        _ => None,
    }
}
fn number(v: &Scalar) -> f64 {
    match v {
        Scalar::I32(v) => f64::from(*v),
        Scalar::I64(v) => *v as f64,
        Scalar::F32(v) => f64::from(f32::from_bits(*v)),
        Scalar::F64(v) => f64::from_bits(*v),
    }
}
fn setting<'a>(d: &'a Diagnostic, name: &[u8]) -> Option<&'a Scalar> {
    let p = d.evidence.settings.iter().find(|p| p.name == name)?;
    match p.values.as_slice() {
        [v] => Some(v),
        _ => None,
    }
}

fn project_profile(
    d: &Diagnostic,
    fixture: KnownGraphFixture,
) -> Result<SourceProfile, GraphError> {
    // Exact externally qualified fixture profile only, never generic unit
    // conversion or unverified interpretation of signed FBX axis conventions.
    let source_space =
        qualify_known_space(d).map_err(|_| GraphError::Unsupported("source coordinate profile"))?;
    let (mode, rate) = fixture.time_profile();
    let codec_reported_source_unit = d.scene.settings().unit_meters();
    let effective_fps = d.scene.settings().frames_per_second();
    if d.evidence.version != 7400
        || setting(d, b"TimeMode").and_then(int) != Some(mode)
        || setting(d, b"CustomFrameRate").map(number) != Some(f64::from(rate))
        || effective_fps != f64::from(rate)
    {
        return Err(GraphError::Unsupported("source coordinate/time profile"));
    }
    Ok(SourceProfile {
        authored_settings: d.evidence.settings.clone(),
        unassociated_template_properties: d.evidence.authored_template_settings.clone(),
        codec_reported_source_unit_meters: codec_reported_source_unit,
        source_space,
        effective_frames_per_second: effective_fps,
    })
}

/// The byte gate precedes raw/codec parsing. Known fixture graph facts do
/// not confer qualification for a modified or arbitrary FBX source.
pub fn project_known_graph(
    fixture: KnownGraphFixture,
    bytes: &[u8],
) -> Result<GraphProjection, GraphError> {
    if bytes != fixture.bytes() {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    project_acquired_graph(fixture, bytes, &d)
}

pub(crate) fn project_acquired_graph(
    fixture: KnownGraphFixture,
    bytes: &[u8],
    d: &Diagnostic,
) -> Result<GraphProjection, GraphError> {
    let profile = project_profile(d, fixture)?;
    let s = &d.scene;
    if !s.warnings().is_empty() || !s.unsupported().is_empty() {
        return Err(GraphError::Unsupported(
            "converter warnings or unsupported objects",
        ));
    }
    if d.nodes.len() != s.nodes().len() || d.meshes.len() != s.meshes().len() {
        return evidence("raw and effective inventory differs");
    }
    let raw_nodes = d
        .evidence
        .objects
        .iter()
        .filter(|o| o.kind == b"Model")
        .collect::<Vec<_>>();
    let raw_meshes = d
        .evidence
        .objects
        .iter()
        .filter(|o| o.kind == b"Geometry" && o.subtype == b"Mesh")
        .collect::<Vec<_>>();
    let model_order = raw_nodes.iter().map(|o| o.id).collect::<Vec<_>>();
    let model_map = raw_nodes
        .iter()
        .map(|o| (o.id, *o))
        .collect::<BTreeMap<_, _>>();
    let mesh_map = raw_meshes
        .iter()
        .map(|o| (o.id, *o))
        .collect::<BTreeMap<_, _>>();
    if raw_nodes.len() != model_map.len() || raw_meshes.len() != mesh_map.len() {
        return evidence("duplicate source object identity");
    }
    let root = s
        .nodes()
        .first()
        .ok_or(GraphError::Evidence("missing effective root"))?;
    if root.source_id().is_some()
        || root.parent().is_some()
        || root.mesh().is_some()
        || root.bone().is_some()
        || root.camera().is_some()
        || root.light().is_some()
        || !root.materials().is_empty()
        || !near(Affine64(root.node_to_parent().0), Affine64::IDENTITY)
        || !near(Affine64(root.node_to_world().0), Affine64::IDENTITY)
        || !near(Affine64(root.geometry_to_node().0), Affine64::IDENTITY)
        || !near(Affine64(root.geometry_to_world().0), Affine64::IDENTITY)
    {
        return Err(GraphError::Unsupported("nontrivial synthetic root"));
    }
    let mut index_by_source = BTreeMap::new();
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        let Some(id) = n.source_id().map(SourceId) else {
            return Err(GraphError::Unsupported(
                "generated or unnumbered effective node",
            ));
        };
        let identity = &d.nodes[i];
        if identity.index != i
            || identity.source != Some(id)
            || identity.effective_parent != n.parent()
            || !model_map.contains_key(&id)
            || index_by_source.insert(id, i).is_some()
        {
            return evidence("effective/source model identity mismatch");
        }
    }
    if index_by_source.len() != raw_nodes.len() {
        return evidence("source models omitted");
    }
    let source_for_index = |index: usize| -> Result<SourceId, GraphError> {
        d.nodes
            .get(index)
            .and_then(|n| n.source)
            .ok_or(GraphError::Evidence(
                "missing exact effective node source identity",
            ))
    };
    let authored_children = |id: SourceId| -> Vec<SourceId> {
        d.evidence
            .edges
            .iter()
            .filter(|edge| {
                edge.kind == EdgeKind::Object && edge.to == id && model_map.contains_key(&edge.from)
            })
            .map(|edge| edge.from)
            .collect()
    };
    let root_sources = authored_children(SourceId(0));
    let actual_roots = root
        .children()
        .iter()
        .map(|&i| source_for_index(i))
        .collect::<Result<Vec<_>, _>>()?;
    if root_sources.is_empty() || !same_set(&root_sources, &actual_roots) {
        return evidence("source/effective root inventory differs");
    }
    let mut nodes = Vec::new();
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        let id = source_for_index(i)?;
        let object = model_map[&id];
        let kind = match object.subtype.as_slice() {
            b"Mesh" if n.mesh().is_some() && n.bone().is_none() => ModelKind::Mesh,
            b"Null" if n.mesh().is_none() && n.bone().is_none() => ModelKind::Null,
            b"LimbNode" if n.mesh().is_none() && n.bone().is_some() => ModelKind::Limb,
            _ => {
                return Err(GraphError::Unsupported(
                    "unqualified model subtype/attribute",
                ))
            }
        };
        if !n.visible() || n.camera().is_some() || n.light().is_some() {
            return Err(GraphError::Unsupported(
                "hidden or unsupported effective node attribute",
            ));
        }
        let parent_edges = d
            .evidence
            .edges
            .iter()
            .filter(|edge| {
                edge.kind == EdgeKind::Object
                    && edge.from == id
                    && (edge.to.0 == 0 || model_map.contains_key(&edge.to))
            })
            .collect::<Vec<_>>();
        let [authored] = parent_edges.as_slice() else {
            return evidence("missing or ambiguous authored model parent");
        };
        if d.nodes[i].authored_parent != Some(authored.to) {
            return evidence("raw authored parent differs");
        }
        let parent = n
            .parent()
            .ok_or(GraphError::Evidence("effective parent absent"))?;
        if parent >= i
            || s.nodes()
                .get(parent)
                .is_none_or(|p| !p.children().contains(&i))
        {
            return evidence("nonreciprocal effective parent");
        }
        let actual_parent = if parent == 0 {
            None
        } else {
            Some(source_for_index(parent)?)
        };
        if actual_parent.unwrap_or(SourceId(0)) != authored.to {
            return evidence("authored vs effective direct parent differs");
        }
        let actual_children = n
            .children()
            .iter()
            .map(|&child| {
                if child <= i || s.nodes().get(child).and_then(|c| c.parent()) != Some(i) {
                    return evidence("nonreciprocal effective child");
                }
                source_for_index(child)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let source_children = authored_children(id);
        if !same_set(&source_children, &actual_children) {
            return evidence("source/effective children differ");
        }
        let local = Affine64(n.node_to_parent().0);
        let world = Affine64(n.node_to_world().0);
        let geometry = Affine64(n.geometry_to_node().0);
        let geometry_world = Affine64(n.geometry_to_world().0);
        if ![local, world, geometry, geometry_world]
            .into_iter()
            .all(usable)
            || !near(
                Affine64(s.nodes()[parent].node_to_world().0).compose(local),
                world,
            )
            || !near(world.compose(geometry), geometry_world)
        {
            return evidence("actual effective matrix composition or finite affine differs");
        }
        let mesh = n
            .mesh()
            .map(|idx| {
                d.meshes
                    .get(idx)
                    .map(|m| m.source)
                    .ok_or(GraphError::Evidence(
                        "effective mesh missing source identity",
                    ))
            })
            .transpose()?;
        nodes.push(GraphNode {
            source: id,
            effective_index: i,
            source_record_offset: object.record_offset,
            raw_label: object.label.clone(),
            raw_subtype: object.subtype.clone(),
            kind,
            effective_name: n.name().to_owned(),
            authored_parent: authored.to,
            parent_edge_offset: authored.record_offset,
            effective_parent_index: parent,
            effective_parent: actual_parent,
            authored_children: source_children,
            effective_children: actual_children,
            authored_properties: object.properties.clone(),
            effective_local: local,
            effective_world: world,
            geometry_to_node: geometry,
            geometry_world,
            mesh,
        });
    }
    let mut meshes = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, m) in s.meshes().iter().enumerate() {
        let identity = &d.meshes[i];
        let id = SourceId(
            m.source_id()
                .ok_or(GraphError::Evidence("effective mesh lacks source ID"))?,
        );
        if identity.index != i
            || identity.source != id
            || !seen.insert(id)
            || m.instances() != identity.instances
            || m.instances().is_empty()
            || !unique(m.instances())
        {
            return evidence("mesh identity or effective instances differ");
        }
        let object = mesh_map
            .get(&id)
            .ok_or(GraphError::Evidence("raw mesh identity absent"))?;
        let edges = d
            .evidence
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Object && e.from == id && model_map.contains_key(&e.to))
            .collect::<Vec<_>>();
        let targets = m
            .instances()
            .iter()
            .map(|&i| source_for_index(i))
            .collect::<Result<Vec<_>, _>>()?;
        if edges.iter().map(|e| e.to).collect::<Vec<_>>() != targets || !unique(&targets) {
            return evidence("raw/effective exact mesh attachment order differs");
        }
        let instances = edges
            .iter()
            .zip(m.instances())
            .map(|(edge, &index)| {
                let n = nodes
                    .get(
                        index
                            .checked_sub(1)
                            .ok_or(GraphError::Evidence("synthetic root mesh attachment"))?,
                    )
                    .ok_or(GraphError::Evidence("mesh instance node absent"))?;
                if n.source != edge.to || n.mesh != Some(id) || s.nodes()[index].mesh() != Some(i) {
                    return evidence("nonreciprocal mesh attachment");
                }
                Ok(MeshAttachment {
                    source_node: n.source,
                    effective_node_index: index,
                    source_edge_offset: edge.record_offset,
                    geometry_to_node: n.geometry_to_node,
                    geometry_world: n.geometry_world,
                })
            })
            .collect::<Result<Vec<_>, GraphError>>()?;
        meshes.push(GraphMesh {
            source: id,
            effective_index: i,
            source_record_offset: object.record_offset,
            raw_label: object.label.clone(),
            instances,
        });
    }
    if seen.len() != raw_meshes.len() {
        return evidence("source mesh inventory omitted");
    }
    if nodes.iter().filter(|n| n.mesh.is_some()).count()
        != meshes.iter().map(|m| m.instances.len()).sum::<usize>()
    {
        return evidence("unexpected or repeated mesh instance node");
    }
    Ok(GraphProjection {
        fixture,
        source_sha256: Sha256::digest(bytes).into(),
        source_version: d.evidence.version,
        profile,
        nodes,
        authored_model_order: model_order,
        authored_roots: root_sources,
        effective_roots: actual_roots,
        meshes,
    })
}
