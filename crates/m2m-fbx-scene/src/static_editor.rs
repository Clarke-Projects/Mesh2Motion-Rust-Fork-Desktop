//! Private static FBX editor-domain candidate. Only exact independently
//! qualified fixture bytes may yield a ValidatedScene. No host/UI, file
//! access, arbitrary source admission, skin evaluator or edited export.
use m2m_scene as scene;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, Scalar, SourceId,
};
use sha2::{Digest, Sha256};

const TRANSFORMED: &[u8] =
    include_bytes!("../../fbx-loader/tests/fixtures/fixture-transformed.fbx");
const INSTANCED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-instanced.fbx");
const SKINNED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");
const ANIMATED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-armature-anim.fbx");
const TEXTURED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-textured.fbx");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    SkinAndAssociateSemantics,
    Animation,
    MaterialOrTexture,
    MorphOrColor,
    MorphSource(&'static str),
    MultipleVertexColorSets,
    NonopaqueOrOutOfRangeVertexColor,
    LayeredVertexColor,
    TangentFrame,
    UnlinkedTangentFrame,
    IncompleteTangentFrame,
    UnrepresentedTangentSampling,
    NonorthogonalTangentFrame,
    UnlinkedVertexColor,
    NodeAttribute,
    UnknownSourceObject,
    GeneratedOrHiddenNode,
    SourceCoordinateProfile,
    AuthoredGeometryAttachment,
    SourceWarning,
}
#[derive(Debug)]
pub enum ImportError {
    UnapprovedSource,
    Acquisition(raw::Error),
    Unsupported(Vec<Unsupported>),
    Evidence(&'static str),
    SourceTime(crate::source_time::FrameRateError),
    Validation(scene::SceneError),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeProvenance {
    pub id: scene::NodeId,
    pub source: SourceId,
    pub public_index: usize,
    /// 0 is the authored FBX root association, not a source Model.
    pub authored_parent: SourceId,
}
#[derive(Debug, Clone, PartialEq)]
pub struct IndexedAttribute<const N: usize> {
    pub values: Vec<[f64; N]>,
    pub corner_indices: Vec<u32>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct NamedUvProvenance {
    pub set: u16,
    pub name: String,
    pub indexed: IndexedAttribute<2>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeshProvenance {
    pub mesh: scene::MeshId,
    pub primitive: scene::PrimitiveId,
    pub source: SourceId,
    pub source_instances: Vec<scene::NodeId>,
    /// Effective source polygon ranges and original indexed attribute pools,
    /// separate from triangulated canonical corner domain.
    pub polygon_ranges: Vec<(u32, u32)>,
    pub normals: Option<IndexedAttribute<3>>,
    pub normals_generated: bool,
    pub uvs: Vec<NamedUvProvenance>,
    pub reversed_winding: bool,
    pub material: MaterialEvidence,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterialEvidence {
    NoAuthoredMaterial,
    /// Exact material index per emitted primitive. The material-aware transfer
    /// must qualify this inventory before exposing any geometry to the host.
    SeparatedMaterialBindings(Vec<Option<usize>>),
}

#[derive(Debug)]
pub struct StaticEditorScene {
    scene: scene::ValidatedScene,
    nodes: Vec<NodeProvenance>,
    meshes: Vec<MeshProvenance>,
}
impl StaticEditorScene {
    pub fn validated(&self) -> &scene::ValidatedScene {
        &self.scene
    }
    pub fn node_provenance(&self) -> &[NodeProvenance] {
        &self.nodes
    }
    pub fn mesh_provenance(&self) -> &[MeshProvenance] {
        &self.meshes
    }
    /// Crate-internal construction for the separate generic static importer
    /// (H1). Does NOT alter the fixture-only `import_fixture` admission or its
    /// evidence; the generic path builds the same canonical scene type.
    pub(crate) fn from_parts(
        scene: scene::ValidatedScene,
        nodes: Vec<NodeProvenance>,
        meshes: Vec<MeshProvenance>,
    ) -> Self {
        Self {
            scene,
            nodes,
            meshes,
        }
    }
}

fn reject<T>(reason: &'static str) -> Result<T, ImportError> {
    Err(ImportError::Evidence(reason))
}
fn node_id(i: usize) -> Result<scene::NodeId, ImportError> {
    i.checked_sub(1)
        .and_then(|i| u32::try_from(i).ok())
        .map(scene::NodeId::new)
        .ok_or(ImportError::Evidence("invalid public source node index"))
}
fn scalar_int(v: &Scalar) -> Option<i64> {
    match *v {
        Scalar::I32(x) => Some(i64::from(x)),
        Scalar::I64(x) => Some(x),
        _ => None,
    }
}
fn scalar_value(v: &Scalar) -> f64 {
    match *v {
        Scalar::I32(x) => f64::from(x),
        Scalar::I64(x) => x as f64,
        Scalar::F32(v) => f64::from(f32::from_bits(v)),
        Scalar::F64(v) => f64::from_bits(v),
    }
}
fn setting<'a>(d: &'a Diagnostic, name: &[u8]) -> Option<&'a Scalar> {
    d.evidence
        .settings
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| match p.values.as_slice() {
            [v] => Some(v),
            _ => None,
        })
}
fn indexed<const N: usize>(
    values: &[[f64; N]],
    indices: &[u32],
    corners: usize,
) -> Result<(IndexedAttribute<N>, Vec<[f64; N]>), ImportError> {
    if indices.len() != corners || values.iter().flatten().any(|v| !v.is_finite()) {
        return reject("invalid source corner attribute extent/value");
    }
    let expanded = indices
        .iter()
        .map(|&i| {
            values.get(i as usize).copied().ok_or(ImportError::Evidence(
                "source corner attribute index outside pool",
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        IndexedAttribute {
            values: values.to_vec(),
            corner_indices: indices.to_vec(),
        },
        expanded,
    ))
}
fn near(a: scene::Affine64, b: scene::Affine64) -> bool {
    a.max_abs_difference(b) < 1e-7
}

/// This is a private exact fixture admission API, not the user FBX importer.
/// Known negatives are allowed to reach the same bounded acquisition only to
/// establish a meaningful capability refusal. Unknown bytes never parse.
pub fn import_fixture(bytes: &[u8]) -> Result<StaticEditorScene, ImportError> {
    if ![TRANSFORMED, INSTANCED, SKINNED, ANIMATED, TEXTURED].contains(&bytes) {
        return Err(ImportError::UnapprovedSource);
    }
    let d = raw::acquire(bytes).map_err(ImportError::Acquisition)?;
    // Explicit capability refusals are computed on the actual source and
    // public inventories, not guessed from filenames.
    let s = &d.scene;
    let mut unsupported = Vec::new();
    if !s.skin_clusters().is_empty()
        || !s.skin_deformers().is_empty()
        || !s.bones().is_empty()
        || !s.poses().is_empty()
        || !d.clusters.is_empty()
        || !d.skins.is_empty()
    {
        unsupported.push(Unsupported::SkinAndAssociateSemantics);
    }
    if !s.animation_stacks().is_empty()
        || !s.animation_layers().is_empty()
        || !s.animation_values().is_empty()
        || !s.animation_curves().is_empty()
        || !d.tracks.is_empty()
    {
        unsupported.push(Unsupported::Animation);
    }
    if !s.materials().is_empty()
        || !s.textures().is_empty()
        || s.meshes().iter().any(|m| !m.materials().is_empty())
        || s.nodes().iter().any(|n| !n.materials().is_empty())
    {
        unsupported.push(Unsupported::MaterialOrTexture);
    }
    if !s.blend_deformers().is_empty()
        || !s.blend_channels().is_empty()
        || !s.blend_shapes().is_empty()
        || s.meshes()
            .iter()
            .any(|m| !m.color_sets().is_empty() || !m.blend_deformers().is_empty())
    {
        unsupported.push(Unsupported::MorphOrColor);
    }
    if s.meshes().iter().any(|m| {
        m.uv_sets()
            .iter()
            .any(|u| u.tangent().is_some() || u.bitangent().is_some())
    }) {
        unsupported.push(Unsupported::TangentFrame);
    }
    if !s.cameras().is_empty() || !s.lights().is_empty() {
        unsupported.push(Unsupported::NodeAttribute);
    }
    if !s.warnings().is_empty() || !s.unsupported().is_empty() {
        unsupported.push(Unsupported::SourceWarning);
    }
    if !unsupported.is_empty() {
        return Err(ImportError::Unsupported(unsupported));
    }
    if bytes != TRANSFORMED && bytes != INSTANCED {
        return Err(ImportError::UnapprovedSource);
    }
    // This scope owns exactly Mesh Geometry and Model objects, so unmodeled
    // attributes/materials cannot silently disappear from the domain scene.
    if d.evidence.objects.iter().any(|o| {
        !matches!(
            (o.kind.as_slice(), o.subtype.as_slice()),
            (b"Geometry", b"Mesh") | (b"Model", b"Mesh")
        )
    }) {
        return Err(ImportError::Unsupported(vec![
            Unsupported::UnknownSourceObject,
        ]));
    }
    if d.nodes.len() != s.nodes().len() || d.meshes.len() != s.meshes().len() {
        return reject("public/source inventory mismatch");
    }
    let axis_names = [
        b"CoordAxis".as_slice(),
        b"CoordAxisSign",
        b"UpAxis",
        b"UpAxisSign",
        b"FrontAxis",
        b"FrontAxisSign",
    ];
    let source_axes = axis_names.map(|name| setting(&d, name).and_then(scalar_int));
    let source_units = setting(&d, b"UnitScaleFactor").map(scalar_value);
    let time_mode = setting(&d, b"TimeMode").and_then(scalar_int);
    let expected_rate = if bytes == TRANSFORMED { 30 } else { 24 };
    let expected_mode = if bytes == TRANSFORMED { 6 } else { 11 };
    if source_axes != [Some(0), Some(1), Some(1), Some(1), Some(2), Some(1)]
        || source_units != Some(100.)
        || time_mode != Some(expected_mode)
        || setting(&d, b"CustomFrameRate").map(scalar_value) != Some(f64::from(expected_rate))
    {
        return Err(ImportError::Unsupported(vec![
            Unsupported::SourceCoordinateProfile,
        ]));
    }
    // The pinned public converter's target is RH Y-up/metres. On these exact
    // raw metre/Y-up fixtures no extra unit/axis conversion is performed by
    // this adapter; independently measured Blender world geometry verifies it.
    if s.settings().frames_per_second() != f64::from(expected_rate)
        || s.settings().unit_meters() != 1.0
    {
        return Err(ImportError::Unsupported(vec![
            Unsupported::SourceCoordinateProfile,
        ]));
    }
    let root = s
        .nodes()
        .first()
        .ok_or(ImportError::Evidence("missing actual converter root"))?;
    if root.source_id().is_some()
        || root.parent().is_some()
        || root.mesh().is_some()
        || root.bone().is_some()
        || root.camera().is_some()
        || root.light().is_some()
        || !root.materials().is_empty()
        || !near(
            scene::Affine64(root.node_to_parent().0),
            scene::Affine64::IDENTITY,
        )
        || !near(
            scene::Affine64(root.node_to_world().0),
            scene::Affine64::IDENTITY,
        )
        || !near(
            scene::Affine64(root.geometry_to_node().0),
            scene::Affine64::IDENTITY,
        )
    {
        return reject("unqualified converter synthetic root");
    }
    let mut out = scene::Scene {
        source: scene::SourceIdentity {
            format: "FBX".into(),
            version: d.evidence.version.to_string(),
            content_sha256: Some(Sha256::digest(bytes).into()),
            space: Some(scene::SourceSpace {
                right: scene::Axis::PosX,
                up: scene::Axis::PosY,
                forward: scene::Axis::PosZ,
                unit_meters: 1.0,
                frame_rate: Some(scene::FrameRate {
                    numerator: expected_rate,
                    denominator: 1,
                }),
            }),
        },
        ..scene::Scene::default()
    };
    let mut roots = Vec::new();
    let mut node_provenance = Vec::new();
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        let identity = &d.nodes[i];
        let source = identity.source.ok_or(ImportError::Unsupported(vec![
            Unsupported::GeneratedOrHiddenNode,
        ]))?;
        if !n.visible()
            || n.source_id() != Some(source.0)
            || identity.index != i
            || n.bone().is_some()
            || n.camera().is_some()
            || n.light().is_some()
        {
            return Err(ImportError::Unsupported(vec![
                Unsupported::GeneratedOrHiddenNode,
            ]));
        }
        let raw_parent = identity
            .authored_parent
            .ok_or(ImportError::Evidence("source parent absent"))?;
        let pub_parent = n
            .parent()
            .ok_or(ImportError::Evidence("effective parent absent"))?;
        let id = node_id(i)?;
        let parent = if pub_parent == 0 {
            if raw_parent != SourceId(0) {
                return reject("actual source root mismatch");
            }
            roots.push(id);
            None
        } else {
            if d.nodes.get(pub_parent).and_then(|p| p.source) != Some(raw_parent) {
                return reject("actual source/effective parent identity differs");
            }
            Some(node_id(pub_parent)?)
        };
        let local = scene::Affine64(n.node_to_parent().0);
        if local.inverse().is_none() {
            return reject("nonfinite/singular local");
        }
        let actual_world = scene::Affine64(n.node_to_world().0);
        let geometry = scene::Affine64(n.geometry_to_node().0);
        // Current exact fixtures have effective identity attachment; authored
        // geometry transform behavior outside this is explicitly unqualified.
        if !near(geometry, scene::Affine64::IDENTITY)
            || !near(
                actual_world.compose(geometry),
                scene::Affine64(n.geometry_to_world().0),
            )
        {
            return Err(ImportError::Unsupported(vec![
                Unsupported::AuthoredGeometryAttachment,
            ]));
        }
        let instance = n
            .mesh()
            .map(|mesh| {
                u32::try_from(mesh)
                    .map(|id| scene::MeshInstance {
                        mesh: scene::MeshId::new(id),
                        geometry_to_node: geometry,
                        binding: None,
                        morph_weights: None,
                    })
                    .map_err(|_| ImportError::Evidence("mesh index exceeds supported range"))
            })
            .transpose()?;
        out.nodes.push(scene::Node {
            name: n.name().to_owned(),
            source_id: Some(source.0.to_string()),
            parent,
            local,
            instance,
        });
        node_provenance.push(NodeProvenance {
            id,
            source,
            public_index: i,
            authored_parent: raw_parent,
        });
    }
    if roots.is_empty() {
        return reject("no source roots");
    }
    out.roots.push(scene::RootSet {
        name: "FBX source roots".into(),
        roots,
    });
    out.default_root_set = Some(scene::RootSetId::new(0));
    let mut mesh_provenance = Vec::new();
    for (i, m) in s.meshes().iter().enumerate() {
        let identity = &d.meshes[i];
        if identity.index != i
            || m.source_id() != Some(identity.source.0)
            || m.instances() != identity.instances
            || m.instances().is_empty()
        {
            return reject("mesh identity or attachment mismatch");
        }
        if m.num_vertices() != m.positions().values().len()
            || m.num_corners() != m.positions().indices().len()
            || m.num_vertices() == 0
            || m.num_corners() == 0
        {
            return reject("source mesh position/corner inventory");
        }
        let count = m.num_corners();
        let mut polygon_ranges = Vec::new();
        let mut cursor = 0usize;
        for face in m.faces() {
            if face.begin as usize != cursor || face.count < 3 {
                return reject("source polygons not contiguous");
            }
            cursor = cursor
                .checked_add(face.count as usize)
                .ok_or(ImportError::Evidence("polygon count overflow"))?;
            polygon_ranges.push((face.begin, face.count));
        }
        if cursor != count || m.triangles().len() % 3 != 0 {
            return reject("source polygon/triangle extent mismatch");
        }
        let triangles = m.triangles().as_chunks::<3>().0.to_vec();
        let (normal_evidence, corner_normals) = if let Some(n) = m.normals() {
            let (provenance, values) = indexed(n.values(), n.indices(), count)?;
            (Some(provenance), Some(values))
        } else {
            (None, None)
        };
        let mut uv_sets = Vec::new();
        let mut uv_provenance = Vec::new();
        for (u, uv) in m.uv_sets().iter().enumerate() {
            let set = u16::try_from(u)
                .map_err(|_| ImportError::Evidence("UV set index exceeds supported range"))?;
            let (provenance, corners) = indexed(uv.uv().values(), uv.uv().indices(), count)?;
            uv_sets.push(scene::UvSet {
                set,
                name: uv.name().to_owned(),
                corners,
            });
            uv_provenance.push(NamedUvProvenance {
                set,
                name: uv.name().to_owned(),
                indexed: provenance,
            });
        }
        if m.normals().is_none()
            || m.generated_normals()
            || uv_sets.len() != 1
            || uv_sets[0].name != "UVMap"
        {
            return reject("known hard-normal/named UV source evidence differs");
        }
        let mesh = scene::MeshId::new(
            u32::try_from(i).map_err(|_| ImportError::Evidence("mesh index overflow"))?,
        );
        let primitive = scene::PrimitiveId::new(
            u32::try_from(out.primitives.len())
                .map_err(|_| ImportError::Evidence("primitive index overflow"))?,
        );
        out.primitives.push(scene::Primitive {
            positions: m.positions().values().to_vec(),
            corner_to_position: m.positions().indices().to_vec(),
            triangles,
            corner_normals,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets,
            morph_targets: vec![],
            material: None,
        });
        out.meshes.push(scene::Mesh {
            name: m.name().to_owned(),
            primitives: vec![primitive],
            morph_slots: vec![],
            default_morph_weights: None,
        });
        mesh_provenance.push(MeshProvenance {
            mesh,
            primitive,
            source: identity.source,
            source_instances: m
                .instances()
                .iter()
                .copied()
                .map(node_id)
                .collect::<Result<Vec<_>, _>>()?,
            polygon_ranges,
            normals: normal_evidence,
            normals_generated: m.generated_normals(),
            uvs: uv_provenance,
            reversed_winding: m.reversed_winding(),
            material: MaterialEvidence::NoAuthoredMaterial,
        });
    }
    let validated = out
        .validate(&scene::Limits::default())
        .map_err(ImportError::Validation)?;
    for p in &node_provenance {
        let n = &s.nodes()[p.public_index];
        if validated
            .world(p.id)
            .is_none_or(|w| !near(w, scene::Affine64(n.node_to_world().0)))
        {
            return reject("validated/public world transform mismatch");
        }
        if n.mesh().is_some()
            && validated
                .geometry_world(p.id)
                .is_none_or(|w| !near(w, scene::Affine64(n.geometry_to_world().0)))
        {
            return reject("validated/public geometry world mismatch");
        }
    }
    Ok(StaticEditorScene {
        scene: validated,
        nodes: node_provenance,
        meshes: mesh_provenance,
    })
}
