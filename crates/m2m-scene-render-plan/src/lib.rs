//! Pure bounded semantic draw planning. This is not a GPU renderer, parser,
//! editable scene authority or a promise of material/shader support.
use m2m_scene::*;
mod direction;
pub mod image;
pub mod legacy_preview;
pub mod material;
pub mod mip;
pub mod sampler;
pub mod skin_glsl;
pub use direction::{DirectionConvention, DirectionFrame};
use std::collections::{BTreeSet, VecDeque};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    Unskinned,
    Skin,
    Normal,
    Tangent,
    VertexColor,
    ExtraColorSet,
    Uv,
    ExtraUvSet,
    MorphPosition,
    MorphNormal,
    MorphTangent,
    Pbr,
    Phong,
    AlphaMask,
    AlphaBlend,
    DoubleSided,
    Ior,
    Specular,
    Clearcoat,
    NonidentityUvTransform,
    ExplicitSampler,
    Texture(TextureRole),
    UnassignedMaterial,
    MetallicRoughness,
    Emissive,
    NormalScale,
    OcclusionStrength,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub nodes: usize,
    pub batches: usize,
    pub vertices: usize,
    pub indices: usize,
    pub joints_per_binding: usize,
    pub influences_per_vertex: usize,
    pub influence_lanes: usize,
    pub attribute_scalars: usize,
    pub morph_slots_per_mesh: usize,
    pub morph_scalars: usize,
    pub joint_matrices: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: 65_536,
            batches: 100_000,
            vertices: 1_000_000,
            indices: 3_000_000,
            joints_per_binding: 256,
            influences_per_vertex: 4,
            influence_lanes: 4_000_000,
            attribute_scalars: 16_000_000,
            morph_slots_per_mesh: 256,
            morph_scalars: 16_000_000,
            joint_matrices: 1_000_000,
        }
    }
}

/// A caller-supplied feature admission contract. No preset claims a current GPU
/// supports these. None = inspect requirements only, not rendering permission.
#[derive(Debug, Clone, Default)]
pub struct Capabilities {
    pub admitted: Option<BTreeSet<Feature>>,
    pub require_normals: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidRoot,
    InvalidPose,
    InvalidReference,
    Limit,
    Narrowing,
    Unsupported(Feature),
    MissingNormal,
    InvalidDirection,
    UnsupportedDirection,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanError {
    pub kind: ErrorKind,
    pub node: Option<NodeId>,
    pub primitive: Option<PrimitiveId>,
    pub detail: &'static str,
}
impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} node {:?} primitive {:?}: {}",
            self.kind, self.node, self.primitive, self.detail
        )
    }
}
impl std::error::Error for PlanError {}
type Result<T> = std::result::Result<T, PlanError>;
#[derive(Clone, Copy, Default)]
struct Location {
    node: Option<NodeId>,
    primitive: Option<PrimitiveId>,
}
impl Location {
    fn err(self, kind: ErrorKind, detail: &'static str) -> PlanError {
        PlanError {
            kind,
            node: self.node,
            primitive: self.primitive,
            detail,
        }
    }
}
fn count(
    total: &mut usize,
    amount: usize,
    cap: usize,
    loc: Location,
    detail: &'static str,
) -> Result<()> {
    *total = total
        .checked_add(amount)
        .filter(|v| *v <= cap)
        .ok_or_else(|| loc.err(ErrorKind::Limit, detail))?;
    Ok(())
}
fn product(a: usize, b: usize, loc: Location) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| loc.err(ErrorKind::Limit, "allocation product overflow"))
}
fn narrow<const N: usize>(value: [f64; N], loc: Location) -> Result<[f32; N]> {
    let v = value.map(|v| v as f32);
    if value
        .iter()
        .zip(v)
        .any(|(source, packed)| !packed.is_finite() || (*source != 0. && packed == 0.))
    {
        return Err(loc.err(
            ErrorKind::Narrowing,
            "nonfinite or underflowing f32 conversion",
        ));
    }
    Ok(v)
}

#[derive(Debug, Clone, Copy)]
pub struct PackedInfluence {
    pub joint_slot: u32,
    pub weight: f32,
}
#[derive(Debug)]
pub struct Vertex {
    pub corner: u32,
    pub point: u32,
    pub position: [f32; 3],
    pub normal: Option<[f32; 3]>,
    pub tangent: Option<[f32; 4]>,
    /// Range in this batch's sparse packed influence stream.
    pub influences: std::ops::Range<usize>,
}
#[derive(Debug)]
pub struct PackedUv {
    pub set: u16,
    pub values: Vec<[f32; 2]>,
}
#[derive(Debug)]
pub struct PackedColor {
    pub set: u16,
    pub components: ColorComponents,
    pub color_space: ColorSpace,
    pub values: Vec<[f32; 4]>,
}
#[derive(Debug)]
pub struct PaletteSlot {
    pub joint: NodeId,
    pub geometry_to_joint: Affine64,
}
#[derive(Debug)]
pub struct DrawBatch {
    pub node: NodeId,
    pub mesh: MeshId,
    pub primitive: PrimitiveId,
    pub material: Option<MaterialId>,
    pub binding: Option<BindingId>,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub uv_sets: Vec<PackedUv>,
    pub color_sets: Vec<PackedColor>,
    pub influences: Vec<PackedInfluence>,
    pub palette: Vec<PaletteSlot>,
    pub features: BTreeSet<Feature>,
}
#[derive(Debug)]
pub struct DrawPlan<'a> {
    source: &'a ValidatedScene,
    root: RootSetId,
    batches: Vec<DrawBatch>,
}
impl<'a> DrawPlan<'a> {
    pub fn source(&self) -> &'a ValidatedScene {
        self.source
    }
    pub fn root(&self) -> RootSetId {
        self.root
    }
    pub fn batches(&self) -> &[DrawBatch] {
        &self.batches
    }

    /// Position-only independent reference evaluation of the packed topology
    /// and sparse palette. Morph data is read from the immutable source by
    /// point ID. No shader/normal/material implementation or timeline inference.
    pub fn position(
        &self,
        batch_index: usize,
        vertex_index: usize,
        pose: &[Affine64],
        motion: Option<(ClipId, f64)>,
    ) -> Result<[f64; 3]> {
        let loc = Location::default();
        let batch = self
            .batches
            .get(batch_index)
            .ok_or_else(|| loc.err(ErrorKind::InvalidReference, "unknown batch"))?;
        let loc = Location {
            node: Some(batch.node),
            primitive: Some(batch.primitive),
        };
        let vertex = batch
            .vertices
            .get(vertex_index)
            .ok_or_else(|| loc.err(ErrorKind::InvalidReference, "unknown vertex"))?;
        let scene = self.source.scene();
        if pose.len() != scene.nodes.len() {
            return Err(loc.err(ErrorKind::InvalidPose, "pose must cover every scene node"));
        }
        let p = &scene.primitives[batch.primitive.index()];
        let point = vertex.point as usize;
        let mut local = vertex.position.map(f64::from);
        let sampled;
        let weights = match motion {
            Some((clip, time)) => {
                sampled = self
                    .source
                    .sample_morph_weights(clip, batch.node, time)
                    .map_err(|_| loc.err(ErrorKind::InvalidPose, "invalid morph sample"))?;
                Some(sampled.as_slice())
            }
            None => self
                .source
                .morph_weights(batch.node)
                .map_err(|_| loc.err(ErrorKind::InvalidPose, "invalid morph defaults"))?,
        };
        if let Some(weights) = weights {
            for (&w, target) in weights.iter().zip(&p.morph_targets) {
                let w = f64::from(narrow([w], loc)?[0]);
                if let Some(delta) = &target.position_deltas {
                    let delta = narrow(delta[point], loc)?.map(f64::from);
                    for i in 0..3 {
                        local[i] += w * delta[i];
                    }
                }
            }
        }
        narrow(local, loc)?;
        let result = if let Some(binding_id) = batch.binding.filter(|id| {
            !scene.bindings[id.index()]
                .deformation
                .is_linear_normalized()
        }) {
            let binding = &scene.bindings[binding_id.index()];
            let instance = scene.nodes[batch.node.index()]
                .instance
                .as_ref()
                .expect("validated mesh instance");
            let model = pose[batch.node.index()].compose(instance.geometry_to_node);
            let inverse = model
                .inverse()
                .ok_or_else(|| loc.err(ErrorKind::InvalidPose, "nonordinary skin model inverse"))?;
            narrow(model.0, loc)?;
            let raw = &binding
                .influences
                .iter()
                .find(|r| r.primitive == batch.primitive)
                .expect("validated influences")
                .rows[point];
            let mut row = Vec::with_capacity(raw.len());
            for inf in raw {
                let slot = &batch.palette[inf.joint_slot as usize];
                let world = pose[slot.joint.index()];
                narrow(world.0, loc)?;
                let transform = inverse.compose(world.compose(slot.geometry_to_joint));
                narrow(transform.0, loc)?;
                row.push(ResolvedLinearInfluence {
                    transform,
                    weight: inf.weight,
                });
            }
            let evaluated = match &binding.deformation {
                SkinDeformation::LinearTotalOne => {
                    evaluate_linear_influences(LinearLinkMode::TotalOneResidual, local, &row)
                        .map_err(|_| loc.err(ErrorKind::InvalidPose, "total-one deformation"))
                }
                SkinDeformation::LinearAdditiveOrdered => {
                    evaluate_linear_influences(LinearLinkMode::AdditiveOrdered, local, &row)
                        .map_err(|_| {
                            loc.err(ErrorKind::InvalidPose, "ordered additive deformation")
                        })
                }
                SkinDeformation::DualQuaternionNormalized => {
                    evaluate_dual_quaternion_influences(local, &row).map_err(|_| {
                        loc.err(
                            ErrorKind::InvalidPose,
                            "dual-quaternion nonrigid or invalid palette",
                        )
                    })
                }
                SkinDeformation::BlendedLinearDualQuaternion { weights } => {
                    let blend = weights
                        .iter()
                        .find(|w| w.primitive == batch.primitive)
                        .expect("validated DQ blend extent")
                        .weights[point];
                    evaluate_blended_dual_quaternion(local, &row, blend).map_err(|_| {
                        loc.err(
                            ErrorKind::InvalidPose,
                            "blended DQ nonrigid or invalid palette",
                        )
                    })
                }
                SkinDeformation::LinearNormalized => unreachable!("filtered ordinary binding"),
            }?;
            model.transform_point(evaluated)
        } else if batch.binding.is_some() {
            let mut out = [0.; 3];
            for influence in &batch.influences[vertex.influences.clone()] {
                let slot = &batch.palette[influence.joint_slot as usize];
                let world = pose[slot.joint.index()];
                narrow(world.0, loc)?;
                let v = world.compose(slot.geometry_to_joint).transform_point(local);
                for i in 0..3 {
                    out[i] += f64::from(influence.weight) * v[i];
                }
            }
            out
        } else {
            let instance = scene.nodes[batch.node.index()]
                .instance
                .as_ref()
                .expect("validated instance");
            narrow(pose[batch.node.index()].0, loc)?;
            pose[batch.node.index()]
                .compose(instance.geometry_to_node)
                .transform_point(local)
        };
        narrow(result, loc)?;
        Ok(result)
    }
}

#[derive(Default)]
struct Totals {
    batches: usize,
    vertices: usize,
    indices: usize,
    influences: usize,
    attributes: usize,
    morph: usize,
    matrices: usize,
}

/// Planner consumes one immutable scene and one explicit root selection. Each
/// referenced triangle corner gets a distinct packed vertex, preserving seams,
/// order and winding. No invented unused-vertex attributes or source padding.
pub fn plan<'a>(
    source: &'a ValidatedScene,
    root: RootSetId,
    caps: &Capabilities,
    limits: &Limits,
) -> Result<DrawPlan<'a>> {
    let s = source.scene();
    let loc = Location::default();
    let roots = s
        .roots
        .get(root.index())
        .ok_or_else(|| loc.err(ErrorKind::InvalidRoot, "unknown root set"))?;
    if s.nodes.len() > limits.nodes {
        return Err(loc.err(ErrorKind::Limit, "nodes"));
    }
    let mut children = vec![Vec::new(); s.nodes.len()];
    for (i, n) in s.nodes.iter().enumerate() {
        if let Some(parent) = n.parent {
            children[parent.index()].push(i);
        }
    }
    let mut reachable = vec![false; s.nodes.len()];
    let mut queue: VecDeque<_> = roots.roots.iter().map(|n| n.index()).collect();
    while let Some(i) = queue.pop_front() {
        if reachable[i] {
            continue;
        }
        reachable[i] = true;
        queue.extend(children[i].iter().copied());
    }
    let mut totals = Totals::default();
    // Complete bounded, capability and numeric preflight before packing.
    for (i, n) in s.nodes.iter().enumerate() {
        if !reachable[i] {
            continue;
        }
        if let Some(instance) = &n.instance {
            for &pid in &s.meshes[instance.mesh.index()].primitives {
                let node = NodeId::new(i as u32);
                preflight(source, node, pid, caps, limits, &mut totals)?;
            }
        }
    }
    let mut batches = Vec::with_capacity(totals.batches);
    for (i, n) in s.nodes.iter().enumerate() {
        if !reachable[i] {
            continue;
        }
        if let Some(instance) = &n.instance {
            for &pid in &s.meshes[instance.mesh.index()].primitives {
                batches.push(pack(source, NodeId::new(i as u32), pid)?);
            }
        }
    }
    Ok(DrawPlan {
        source,
        root,
        batches,
    })
}

fn features(s: &Scene, instance: &MeshInstance, p: &Primitive) -> BTreeSet<Feature> {
    use Feature::*;
    let mut list = BTreeSet::new();
    list.insert(if instance.binding.is_some() {
        Skin
    } else {
        Unskinned
    });
    for (present, feature) in [
        (p.corner_normals.is_some(), Normal),
        (p.corner_tangents.is_some(), Tangent),
        (!p.color_sets.is_empty(), VertexColor),
        (p.color_sets.iter().any(|c| c.set != 0), ExtraColorSet),
        (!p.uv_sets.is_empty(), Uv),
        (p.uv_sets.iter().any(|u| u.set != 0), ExtraUvSet),
        (
            p.morph_targets.iter().any(|m| m.position_deltas.is_some()),
            MorphPosition,
        ),
        (
            p.morph_targets
                .iter()
                .any(|m| m.corner_normal_deltas.is_some()),
            MorphNormal,
        ),
        (
            p.morph_targets
                .iter()
                .any(|m| m.corner_tangent_deltas.is_some()),
            MorphTangent,
        ),
    ] {
        if present {
            list.insert(feature);
        }
    }
    if let Some(mid) = p.material {
        let m = &s.materials[mid.index()];
        list.insert(match m.model {
            MaterialModel::Pbr { .. } => Pbr,
            MaterialModel::Phong { .. } => Phong,
        });
        match m.alpha {
            AlphaMode::Opaque => {}
            AlphaMode::Mask { .. } => {
                list.insert(AlphaMask);
            }
            AlphaMode::Blend => {
                list.insert(AlphaBlend);
            }
        }
        if m.double_sided {
            list.insert(DoubleSided);
        }
        if let MaterialModel::Pbr {
            metallic,
            roughness,
            emissive,
            ..
        } = m.model
        {
            if metallic != 0. || roughness != 1. {
                list.insert(MetallicRoughness);
            }
            if emissive != [0.; 3] {
                list.insert(Emissive);
            }
        }
        if let Some(g) = &m.gltf {
            if g.normal_scale.is_some() {
                list.insert(NormalScale);
            }
            if g.occlusion_strength.is_some() {
                list.insert(OcclusionStrength);
            }
            if g.ior.is_some() {
                list.insert(Ior);
            }
            if g.specular.is_some() {
                list.insert(Specular);
            }
            if g.clearcoat.is_some() {
                list.insert(Clearcoat);
            }
        }
        for t in &m.textures {
            list.insert(Texture(t.role));
            if t.offset != [0.; 2] || t.scale != [1.; 2] || t.rotation != 0. {
                list.insert(NonidentityUvTransform);
            }
            if s.textures[t.texture.index()].sampler.is_some() {
                list.insert(ExplicitSampler);
            }
        }
    } else {
        list.insert(UnassignedMaterial);
    }
    list
}

fn preflight(
    source: &ValidatedScene,
    node: NodeId,
    pid: PrimitiveId,
    caps: &Capabilities,
    limits: &Limits,
    totals: &mut Totals,
) -> Result<()> {
    let loc = Location {
        node: Some(node),
        primitive: Some(pid),
    };
    let s = source.scene();
    let instance = s.nodes[node.index()]
        .instance
        .as_ref()
        .expect("validated instance");
    let mesh = &s.meshes[instance.mesh.index()];
    let p = &s.primitives[pid.index()];
    let required = features(s, instance, p);
    if let Some(admitted) = &caps.admitted {
        if let Some(&unsupported) = required.difference(admitted).next() {
            return Err(loc.err(
                ErrorKind::Unsupported(unsupported),
                "feature not admitted by caller",
            ));
        }
    }
    if caps.require_normals && p.corner_normals.is_none() {
        return Err(loc.err(ErrorKind::MissingNormal, "normals required by caller"));
    }
    let corners = product(p.triangles.len(), 3, loc)?;
    if corners > u32::MAX as usize {
        return Err(loc.err(ErrorKind::Limit, "u32 vertex indices"));
    }
    count(&mut totals.batches, 1, limits.batches, loc, "batches")?;
    count(
        &mut totals.vertices,
        corners,
        limits.vertices,
        loc,
        "vertices",
    )?;
    count(&mut totals.indices, corners, limits.indices, loc, "indices")?;
    let scalars = 3
        + usize::from(p.corner_normals.is_some()) * 3
        + usize::from(p.corner_tangents.is_some()) * 4;
    let mut width = scalars;
    count(
        &mut width,
        product(p.uv_sets.len(), 2, loc)?,
        usize::MAX,
        loc,
        "UV width",
    )?;
    count(
        &mut width,
        product(p.color_sets.len(), 4, loc)?,
        usize::MAX,
        loc,
        "color width",
    )?;
    count(
        &mut totals.attributes,
        product(corners, width, loc)?,
        limits.attribute_scalars,
        loc,
        "attribute scalars",
    )?;
    if mesh.morph_slots.len() > limits.morph_slots_per_mesh {
        return Err(loc.err(ErrorKind::Limit, "morph slots per mesh"));
    }
    let mut morph_width = 0;
    for t in &p.morph_targets {
        count(
            &mut morph_width,
            3 * (usize::from(t.position_deltas.is_some())
                + usize::from(t.corner_normal_deltas.is_some())
                + usize::from(t.corner_tangent_deltas.is_some())),
            usize::MAX,
            loc,
            "morph width",
        )?;
    }
    count(
        &mut totals.morph,
        product(corners, morph_width, loc)?,
        limits.morph_scalars,
        loc,
        "morph scalars",
    )?;
    narrow(instance.geometry_to_node.0, loc)?;
    let pose = source
        .world(node)
        .ok_or_else(|| loc.err(ErrorKind::InvalidReference, "node world missing"))?;
    narrow(pose.0, loc)?;
    if let Some(weights) = source
        .morph_weights(node)
        .map_err(|_| loc.err(ErrorKind::InvalidReference, "weights"))?
    {
        for &w in weights {
            narrow([w], loc)?;
        }
    }
    let rows = if let Some(bid) = instance.binding {
        let b = &s.bindings[bid.index()];
        let skin = &s.skins[b.skin.index()];
        if skin.joints.len() > limits.joints_per_binding {
            return Err(loc.err(ErrorKind::Limit, "joints per binding"));
        }
        count(
            &mut totals.matrices,
            skin.joints.len(),
            limits.joint_matrices,
            loc,
            "joint matrices",
        )?;
        for (j, &id) in skin.joints.iter().enumerate() {
            narrow(
                source
                    .world(id)
                    .ok_or_else(|| loc.err(ErrorKind::InvalidReference, "joint world missing"))?
                    .0,
                loc,
            )?;
            narrow(inverse_bind(b, skin, j).0, loc)?;
        }
        Some(
            &b.influences
                .iter()
                .find(|r| r.primitive == pid)
                .expect("validated influence rows")
                .rows,
        )
    } else {
        None
    };
    for &corner in p.triangles.iter().flatten() {
        let c = corner as usize;
        let i = p.corner_to_position[c] as usize;
        narrow(p.positions[i], loc)?;
        if let Some(n) = &p.corner_normals {
            narrow(n[c], loc)?;
        }
        if let Some(t) = &p.corner_tangents {
            narrow(t[c], loc)?;
        }
        for u in &p.uv_sets {
            narrow(u.corners[c], loc)?;
        }
        for v in &p.color_sets {
            narrow(v.corners[c], loc)?;
        }
        for t in &p.morph_targets {
            if let Some(d) = &t.position_deltas {
                narrow(d[i], loc)?;
            }
            if let Some(d) = &t.corner_normal_deltas {
                narrow(d[c], loc)?;
            }
            if let Some(d) = &t.corner_tangent_deltas {
                narrow(d[c], loc)?;
            }
        }
        if let Some(rows) = rows {
            let row = &rows[i];
            if row.len() > limits.influences_per_vertex {
                return Err(loc.err(ErrorKind::Limit, "influences per vertex"));
            }
            count(
                &mut totals.influences,
                row.len(),
                limits.influence_lanes,
                loc,
                "influence lanes",
            )?;
            for inf in row {
                narrow([inf.weight], loc)?;
            }
        }
    }
    Ok(())
}

fn inverse_bind(b: &SkinBinding, skin: &m2m_scene::Skin, j: usize) -> Affine64 {
    match &b.evidence {
        BindEvidence::ExplicitWorld { joints, .. } => joints[j].geometry_to_bone,
        BindEvidence::SkinInverseBindPalette => skin
            .inverse_bind_palette
            .as_ref()
            .expect("validated palette")[j],
    }
}
fn pack(source: &ValidatedScene, node: NodeId, pid: PrimitiveId) -> Result<DrawBatch> {
    let loc = Location {
        node: Some(node),
        primitive: Some(pid),
    };
    let s = source.scene();
    let instance = s.nodes[node.index()]
        .instance
        .as_ref()
        .expect("validated instance");
    let p = &s.primitives[pid.index()];
    let count = p.triangles.len() * 3;
    let mut batch = DrawBatch {
        node,
        mesh: instance.mesh,
        primitive: pid,
        material: p.material,
        binding: instance.binding,
        vertices: Vec::with_capacity(count),
        indices: Vec::with_capacity(count),
        uv_sets: p
            .uv_sets
            .iter()
            .map(|u| PackedUv {
                set: u.set,
                values: Vec::with_capacity(count),
            })
            .collect(),
        color_sets: p
            .color_sets
            .iter()
            .map(|c| PackedColor {
                set: c.set,
                components: c.components,
                color_space: c.color_space,
                values: Vec::with_capacity(count),
            })
            .collect(),
        influences: Vec::new(),
        palette: Vec::new(),
        features: features(s, instance, p),
    };
    let rows = if let Some(id) = instance.binding {
        let b = &s.bindings[id.index()];
        let skin = &s.skins[b.skin.index()];
        batch.palette = skin
            .joints
            .iter()
            .enumerate()
            .map(|(j, &joint)| PaletteSlot {
                joint,
                geometry_to_joint: inverse_bind(b, skin, j),
            })
            .collect();
        Some(
            &b.influences
                .iter()
                .find(|r| r.primitive == pid)
                .expect("validated influence rows")
                .rows,
        )
    } else {
        None
    };
    for &corner in p.triangles.iter().flatten() {
        let c = corner as usize;
        let point = p.corner_to_position[c];
        let i = point as usize;
        let start = batch.influences.len();
        if let Some(rows) = rows {
            for inf in &rows[i] {
                batch.influences.push(PackedInfluence {
                    joint_slot: inf.joint_slot,
                    weight: narrow([inf.weight], loc)?[0],
                });
            }
        }
        batch.indices.push(batch.vertices.len() as u32);
        batch.vertices.push(Vertex {
            corner,
            point,
            position: narrow(p.positions[i], loc)?,
            normal: p
                .corner_normals
                .as_ref()
                .map(|v| narrow(v[c], loc))
                .transpose()?,
            tangent: p
                .corner_tangents
                .as_ref()
                .map(|v| narrow(v[c], loc))
                .transpose()?,
            influences: start..batch.influences.len(),
        });
        for (s, o) in p.uv_sets.iter().zip(&mut batch.uv_sets) {
            o.values.push(narrow(s.corners[c], loc)?);
        }
        for (s, o) in p.color_sets.iter().zip(&mut batch.color_sets) {
            o.values.push(narrow(s.corners[c], loc)?);
        }
    }
    Ok(batch)
}

pub mod layered_glsl;
