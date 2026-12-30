//! CPU-only preparation for the existing simplified legacy shader's explicit
//! display-only compatibility diagnostic. Not full glTF PBR, editable scene
//! state, a SkinnedRig reconstruction, or a live renderer path.
use crate::{
    image::{DecodeLimits, DecodedImage},
    material::{MaterialCapabilities, MaterialLimits},
    sampler::{Filter, MipSelection, SamplerCapabilities, SamplerIntent},
    DrawPlan, Feature,
};
use m2m_scene::*;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    LegacyPreviewCompatibility,
    CompleteSourceMaterial,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unshaded {
    PbrRoughness,
    DielectricSpecular,
    Ior,
    ExplicitSpecular,
    Clearcoat,
    InactiveColorSet(u16),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    CompleteMaterialNotImplemented,
    Source,
    Root,
    Empty,
    Unskinned,
    GeometryAttachment,
    Instance,
    Skin,
    Palette,
    Material,
    ActiveMaterialFeature,
    Alpha,
    Texture,
    Sampler,
    Morph,
    Tangent,
    Uv,
    Color,
    Normal,
    Seam,
    UnusedPoint,
    Influence,
    Budget,
    Narrowing,
    Pose,
    PoseIdentity,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareError {
    pub kind: Refusal,
    pub node: Option<NodeId>,
    pub primitive: Option<PrimitiveId>,
    pub material: Option<MaterialId>,
    pub detail: String,
}
impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} node {:?} primitive {:?} material {:?}: {}",
            self.kind, self.node, self.primitive, self.material, self.detail
        )
    }
}
impl std::error::Error for PrepareError {}
type Result<T> = std::result::Result<T, PrepareError>;
#[derive(Clone, Copy, Default)]
struct Context {
    node: Option<NodeId>,
    primitive: Option<PrimitiveId>,
    material: Option<MaterialId>,
}
impl Context {
    fn batch(b: &crate::DrawBatch) -> Self {
        Self {
            node: Some(b.node),
            primitive: Some(b.primitive),
            material: b.material,
        }
    }
    fn err(self, kind: Refusal, detail: impl Into<String>) -> PrepareError {
        PrepareError {
            kind,
            node: self.node,
            primitive: self.primitive,
            material: self.material,
            detail: detail.into(),
        }
    }
}
#[derive(Debug, Clone)]
pub struct PreviewLimits {
    pub vertices: usize,
    pub indices: usize,
    pub joints: usize,
    /// CPU semantic packed draw limits (GPU device limit gate follows).
    pub vertex_bytes: usize,
    pub index_bytes: usize,
    pub worst_wire_index_bytes: usize,
    pub material: MaterialLimits,
    pub decode: DecodeLimits,
}
impl Default for PreviewLimits {
    fn default() -> Self {
        Self {
            vertices: 1_000_000,
            indices: 3_000_000,
            joints: 256,
            vertex_bytes: 72_000_000,
            index_bytes: 12_000_000,
            worst_wire_index_bytes: 24_000_000,
            material: MaterialLimits::default(),
            decode: DecodeLimits::default(),
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct PreparedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}
impl PreparedVertex {
    fn bit_eq(self, other: Self) -> bool {
        self.position.map(f32::to_bits) == other.position.map(f32::to_bits)
            && self.normal.map(f32::to_bits) == other.normal.map(f32::to_bits)
            && self.joints == other.joints
            && self.weights.map(f32::to_bits) == other.weights.map(f32::to_bits)
            && self.uv.map(f32::to_bits) == other.uv.map(f32::to_bits)
            && self.color.map(f32::to_bits) == other.color.map(f32::to_bits)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointSource {
    pub node: NodeId,
    pub mesh: MeshId,
    pub primitive: PrimitiveId,
    pub point: u32,
}
#[derive(Debug)]
pub struct PreparedMaterial {
    pub source: MaterialId,
    pub image: ImageId,
    pub base_color_factor: [f32; 4],
    pub double_sided: bool,
    pub dimensions: [u32; 2],
    rgba: Vec<u8>,
}
impl PreparedMaterial {
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}
#[derive(Debug, Clone)]
pub struct PreparedJoint {
    pub node: NodeId,
    pub source_id: String,
    pub name: String,
    pub inverse_bind: Affine64,
}
#[derive(Debug)]
pub struct PreparedSceneDiagnostic {
    source: Arc<ValidatedScene>,
    root: RootSetId,
    token: Arc<()>,
    vertices: Vec<PreparedVertex>,
    indices: Vec<u32>,
    point_sources: Vec<PointSource>,
    material: PreparedMaterial,
    unshaded: BTreeSet<Unshaded>,
    joints: Vec<PreparedJoint>,
    mesh_paths: BTreeSet<NodeId>,
    primitive_count: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseOrigin {
    SourceNodeWorlds,
    ReferencePaletteComparison,
}
#[derive(Debug)]
pub struct PreparedPose {
    token: Arc<()>,
    origin: PoseOrigin,
    matrices: Vec<[f32; 16]>,
}
impl PreparedPose {
    pub fn origin(&self) -> PoseOrigin {
        self.origin
    }
    pub fn matrices(&self) -> &[[f32; 16]] {
        &self.matrices
    }
}
/// Independent comparison witness, not a way to infer mapping by display
/// names. Source NodeId/numeric ID, exact source IBM and ordered name verified.
#[derive(Debug, Clone, Copy)]
pub struct ReferenceJoint<'a> {
    pub node: NodeId,
    pub source_id: &'a str,
    pub name: &'a str,
    pub inverse_bind: [f32; 16],
}
impl PreparedSceneDiagnostic {
    pub fn source(&self) -> &Arc<ValidatedScene> {
        &self.source
    }
    pub fn root(&self) -> RootSetId {
        self.root
    }
    pub fn vertices(&self) -> &[PreparedVertex] {
        &self.vertices
    }
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }
    pub fn point_sources(&self) -> &[PointSource] {
        &self.point_sources
    }
    pub fn primitive_count(&self) -> usize {
        self.primitive_count
    }
    pub fn material(&self) -> &PreparedMaterial {
        &self.material
    }
    pub fn unshaded(&self) -> &BTreeSet<Unshaded> {
        &self.unshaded
    }
    pub fn joints(&self) -> &[PreparedJoint] {
        &self.joints
    }
    pub fn check_pose(&self, pose: &PreparedPose) -> Result<()> {
        if !Arc::ptr_eq(&self.token, &pose.token) || pose.matrices.len() != self.joints.len() {
            return Err(Context::default().err(
                Refusal::PoseIdentity,
                "pose belongs to different diagnostic preparation",
            ));
        }
        Ok(())
    }
    /// Actual typed source node worlds, no timeline/legacy animation inferred.
    pub fn prepare_pose(&self, world: &[Affine64]) -> Result<PreparedPose> {
        let c = Context::default();
        if world.len() != self.source.scene().nodes.len() {
            return Err(c.err(Refusal::Pose, "pose must cover every source node"));
        }
        for m in world {
            narrow(m.0, c)?;
        }
        for &node in &self.mesh_paths {
            if world[node.index()] != Affine64::IDENTITY {
                return Err(Context {
                    node: Some(node),
                    ..c
                }
                .err(
                    Refusal::GeometryAttachment,
                    "nonidentity posed mesh or ancestor",
                ));
            }
        }
        let matrices = self
            .joints
            .iter()
            .map(|j| {
                let c = Context {
                    node: Some(j.node),
                    ..c
                };
                let m = world[j.node.index()].compose(j.inverse_bind);
                if m.inverse().is_none() {
                    return Err(c.err(Refusal::Pose, "singular posed joint matrix"));
                }
                columns(m, c)
            })
            .collect::<Result<_>>()?;
        Ok(PreparedPose {
            token: self.token.clone(),
            origin: PoseOrigin::SourceNodeWorlds,
            matrices,
        })
    }

    /// Comparison-only externally supplied already-composed f32 palette, for
    /// using identical input on old and candidate GPU paths. Caller must
    /// independently establish reference model-byte identity; Arc equality plus
    /// exact ordered witness verifies local source correspondence, not file SHA.
    pub fn prepare_reference_palette(
        &self,
        source: &Arc<ValidatedScene>,
        witness: &[ReferenceJoint<'_>],
        matrices: &[[f32; 16]],
    ) -> Result<PreparedPose> {
        let c = Context::default();
        if !Arc::ptr_eq(&self.source, source) {
            return Err(c.err(Refusal::PoseIdentity, "reference scene identity mismatch"));
        }
        if witness.len() != self.joints.len() || matrices.len() != self.joints.len() {
            return Err(c.err(Refusal::Palette, "reference palette cardinality"));
        }
        for (reference, expected) in witness.iter().zip(&self.joints) {
            let c = Context {
                node: Some(expected.node),
                ..c
            };
            if reference.node != expected.node
                || reference.source_id != expected.source_id
                || reference.name != expected.name
                || !affine_reference_equal(
                    reference.inverse_bind,
                    columns(expected.inverse_bind, c)?,
                )
            {
                return Err(c.err(
                    Refusal::Palette,
                    "reference joint order/source ID/name/inverse bind mismatch",
                ));
            }
        }
        for matrix in matrices {
            if !matrix.iter().all(|v| v.is_finite())
                || matrix[3] != 0.
                || matrix[7] != 0.
                || matrix[11] != 0.
                || matrix[15] != 1.
            {
                return Err(c.err(
                    Refusal::Pose,
                    "reference palette contains nonfinite or nonaffine matrix",
                ));
            }
            let m = Affine64(
                [
                    matrix[0], matrix[1], matrix[2], matrix[4], matrix[5], matrix[6], matrix[8],
                    matrix[9], matrix[10], matrix[12], matrix[13], matrix[14],
                ]
                .map(f64::from),
            );
            if m.inverse().is_none() {
                return Err(c.err(Refusal::Pose, "singular reference joint matrix"));
            }
        }
        Ok(PreparedPose {
            token: self.token.clone(),
            origin: PoseOrigin::ReferencePaletteComparison,
            matrices: matrices.to_vec(),
        })
    }
}
fn narrow<const N: usize>(values: [f64; N], c: Context) -> Result<[f32; N]> {
    let out = values.map(|v| v as f32);
    if values
        .iter()
        .zip(out)
        .any(|(s, d)| !d.is_finite() || (*s != 0. && d == 0.))
    {
        return Err(c.err(Refusal::Narrowing, "nonfinite or underflowing packed f32"));
    }
    Ok(out)
}
/// Compare the twelve stored affine components exactly. The homogeneous
/// row is mathematical [0,0,0,1] and the source may encode signed zero;
/// Affine64 intentionally does not retain those redundant sign bits.
pub fn affine_reference_equal(a: [f32; 16], b: [f32; 16]) -> bool {
    [3, 7, 11].into_iter().all(|i| a[i] == 0. && b[i] == 0.)
        && a[15] == 1.
        && b[15] == 1.
        && [0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14]
            .into_iter()
            .all(|i| a[i].to_bits() == b[i].to_bits())
}
pub fn affine_columns(matrix: Affine64) -> Result<[f32; 16]> {
    columns(matrix, Context::default())
}
fn columns(matrix: Affine64, c: Context) -> Result<[f32; 16]> {
    let m = narrow(matrix.0, c)?;
    Ok([
        m[0], m[1], m[2], 0., m[3], m[4], m[5], 0., m[6], m[7], m[8], 0., m[9], m[10], m[11], 1.,
    ])
}
fn checked(
    total: &mut usize,
    value: usize,
    max: usize,
    c: Context,
    what: &'static str,
) -> Result<()> {
    *total = total
        .checked_add(value)
        .filter(|n| *n <= max)
        .ok_or_else(|| c.err(Refusal::Budget, what))?;
    Ok(())
}
fn ensure_bytes(
    count: usize,
    stride: usize,
    max: usize,
    c: Context,
    what: &'static str,
) -> Result<()> {
    if count.checked_mul(stride).is_none_or(|n| n > max) {
        return Err(c.err(Refusal::Budget, what));
    }
    Ok(())
}
fn unpack_vertex(b: &crate::DrawBatch, i: usize) -> Result<PreparedVertex> {
    let c = Context::batch(b);
    let v = &b.vertices[i];
    let normal = v
        .normal
        .ok_or_else(|| c.err(Refusal::Normal, "source corner normal required"))?;
    if normal == [0.; 3] {
        return Err(c.err(Refusal::Normal, "zero corner normal"));
    }
    if v.tangent.is_some() {
        return Err(c.err(
            Refusal::Tangent,
            "legacy preview does not qualify tangent stream",
        ));
    }
    let uv = b
        .uv_sets
        .iter()
        .find(|u| u.set == 0)
        .ok_or_else(|| c.err(Refusal::Uv, "UV0 required"))?
        .values[i];
    let color = b
        .color_sets
        .iter()
        .find(|u| u.set == 0)
        .map(|s| s.values[i])
        .unwrap_or([1.; 4]);
    if color[3] != 1. {
        return Err(c.err(Refusal::Alpha, "nonopaque COLOR_0 alpha"));
    }
    let row = &b.influences[v.influences.clone()];
    if row.is_empty() || row.len() > 4 {
        return Err(c.err(
            Refusal::Influence,
            "1..=4 source nonzero influence lanes required",
        ));
    }
    let mut joints = [0u16; 4];
    let mut weights = [0f32; 4];
    for (i, inf) in row.iter().enumerate() {
        if inf.joint_slot as usize >= b.palette.len() {
            return Err(c.err(Refusal::Palette, "influence joint out of palette"));
        }
        joints[i] = u16::try_from(inf.joint_slot)
            .map_err(|_| c.err(Refusal::Palette, "joint slot exceeds u16"))?;
        weights[i] = inf.weight;
    }
    Ok(PreparedVertex {
        position: v.position,
        normal,
        joints,
        weights,
        uv,
        color,
    })
}
fn prepare_material(
    plan: &DrawPlan<'_>,
    id: MaterialId,
    limits: &PreviewLimits,
    unshaded: &mut BTreeSet<Unshaded>,
    c: Context,
) -> Result<PreparedMaterial> {
    let s = plan.source().scene();
    let m = &s.materials[id.index()];
    let MaterialModel::Pbr {
        base,
        metallic,
        emissive,
        ..
    } = m.model
    else {
        return Err(c.err(Refusal::Material, "only legacy glTF PBR preview contract"));
    };
    if metallic != 0. || emissive != [0.; 3] {
        return Err(c.err(
            Refusal::ActiveMaterialFeature,
            "metallic/emissive requires qualified shader",
        ));
    }
    let g = m
        .gltf
        .as_ref()
        .ok_or_else(|| c.err(Refusal::Material, "glTF source properties required"))?;
    unshaded.extend([Unshaded::PbrRoughness, Unshaded::DielectricSpecular]);
    if g.ior.is_some() {
        unshaded.insert(Unshaded::Ior);
    }
    if g.specular.is_some() {
        unshaded.insert(Unshaded::ExplicitSpecular);
    }
    if let Some(cc) = &g.clearcoat {
        if cc.factor.is_some_and(|v| v != 0.) || cc.normal_scale.is_some() {
            return Err(c.err(
                Refusal::ActiveMaterialFeature,
                "active clearcoat requires qualified shader",
            ));
        }
        unshaded.insert(Unshaded::Clearcoat);
    }
    if m.alpha != AlphaMode::Opaque || base[3] != 1. {
        return Err(c.err(Refusal::Alpha, "only opaque legacy preview"));
    }
    if m.textures.len() != 1 || m.textures[0].role != TextureRole::BaseColor {
        return Err(c.err(Refusal::Texture, "only one source base-color texture"));
    }
    let texture = &m.textures[0];
    if texture.uv_set != 0
        || texture.color_space != ColorSpace::Srgb
        || texture.offset != [0.; 2]
        || texture.scale != [1.; 2]
        || texture.rotation != 0.
    {
        return Err(c.err(
            Refusal::Uv,
            "legacy base texture requires identity sRGB / UV0",
        ));
    }
    let material_plan = plan
        .material_plan(
            &MaterialCapabilities {
                roles: Some(BTreeSet::from([TextureRole::BaseColor])),
                png_only: true,
                require_assigned_material: true,
                require_known_channels: true,
                identity_uv_only: true,
                ..Default::default()
            },
            &limits.material,
        )
        .map_err(|e| {
            c.err(
                match e.kind {
                    crate::material::MaterialErrorKind::Limit => Refusal::Budget,
                    crate::material::MaterialErrorKind::Narrowing => Refusal::Narrowing,
                    _ => Refusal::Texture,
                },
                e.to_string(),
            )
        })?;
    let material = &material_plan.materials()[&id];
    let slot = &material.slots[0];
    if slot.binding.uv_set != 0 || slot.binding.color_space != ColorSpace::Srgb {
        return Err(c.err(Refusal::Uv, "legacy base texture requires sRGB / UV0"));
    }
    let samplers = material_plan
        .sampler_plan(&SamplerCapabilities {
            require_exact_intent: true,
            ..Default::default()
        })
        .map_err(|e| c.err(Refusal::Sampler, e.to_string()))?;
    let req = SamplerIntent {
        wrap_u: Wrap::Repeat,
        wrap_v: Wrap::Repeat,
        magnification: Filter::Linear,
        minification: Filter::Linear,
        mip_selection: MipSelection::Linear,
    };
    if samplers[&slot.binding.texture].intent != Some(req) {
        return Err(c.err(
            Refusal::Sampler,
            "sampler differs from existing Repeat/Linear/MipLinear shader",
        ));
    }
    let decoded = material_plan.decode_images(&limits.decode).map_err(|e| {
        c.err(
            if e.kind == crate::image::ImageErrorKind::Limit {
                Refusal::Budget
            } else {
                Refusal::Texture
            },
            e.to_string(),
        )
    })?;
    let image: &DecodedImage = decoded
        .view_pixels(slot.view)
        .ok_or_else(|| c.err(Refusal::Texture, "decoded image view missing"))?;
    if image.rgba().as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
        return Err(c.err(Refusal::Alpha, "nonopaque texture alpha"));
    }
    Ok(PreparedMaterial {
        source: id,
        image: image.id,
        base_color_factor: narrow(base, c)?,
        double_sided: m.double_sided,
        dimensions: image.dimensions,
        rgba: image.rgba().to_vec(),
    })
}

/// Build legacy-preview-compatible semantic source-point geometry from the
/// already validated draw plan. No legacy loader, parser, animation sample or
/// GPU allocation. Source Arc must be the exact source borrowed by the plan.
pub fn prepare(
    source: Arc<ValidatedScene>,
    plan: &DrawPlan<'_>,
    mode: PreviewMode,
    limits: &PreviewLimits,
) -> Result<PreparedSceneDiagnostic> {
    let c = Context::default();
    if mode != PreviewMode::LegacyPreviewCompatibility {
        return Err(c.err(
            Refusal::CompleteMaterialNotImplemented,
            "full source material shader not implemented",
        ));
    }
    if !std::ptr::eq(source.as_ref(), plan.source()) {
        return Err(c.err(
            Refusal::Source,
            "draw plan belongs to different immutable source",
        ));
    }
    let s = source.scene();
    if s.source.format != "glTF" || s.source.version != "2.0" {
        return Err(c.err(Refusal::Source, "qualified glTF 2.0 source required"));
    }
    if plan.batches().is_empty() {
        return Err(c.err(Refusal::Empty, "no mesh draws"));
    }
    let mut mesh_nodes = BTreeSet::new();
    let mut mesh_paths = BTreeSet::new();
    let mut meshes = std::collections::BTreeMap::new();
    let mut skin_id = None;
    let mut material_id = None;
    let mut total_vertices = 0;
    let mut total_indices = 0;
    let mut unshaded = BTreeSet::new();
    let mut ordered = Vec::with_capacity(plan.batches().len());
    for b in plan.batches() {
        let c = Context::batch(b);
        let instance = s.nodes[b.node.index()]
            .instance
            .as_ref()
            .expect("validated instance");
        if instance.geometry_to_node != Affine64::IDENTITY {
            return Err(c.err(Refusal::GeometryAttachment, "nonidentity mesh attachment"));
        }
        let mut path = Some(b.node);
        while let Some(node) = path {
            mesh_paths.insert(node);
            if s.nodes[node.index()].local != Affine64::IDENTITY {
                return Err(c.err(
                    Refusal::GeometryAttachment,
                    "nonidentity source mesh/ancestor transform",
                ));
            }
            path = s.nodes[node.index()].parent;
        }
        mesh_nodes.insert(b.node);
        if meshes.insert(b.mesh, b.node).is_some_and(|n| n != b.node) {
            return Err(c.err(Refusal::Instance, "shared mesh instancing not qualified"));
        }
        let id = b
            .binding
            .ok_or_else(|| c.err(Refusal::Unskinned, "legacy preview uses one skin"))?;
        let binding = &s.bindings[id.index()];
        if !binding.deformation.is_linear_normalized() {
            return Err(c.err(
                Refusal::Influence,
                "legacy GPU only qualifies normalized linear skinning",
            ));
        }
        if !matches!(binding.evidence, BindEvidence::SkinInverseBindPalette) {
            return Err(c.err(Refusal::Skin, "glTF inverse-bind source evidence required"));
        }
        if skin_id
            .replace(binding.skin)
            .is_some_and(|other| other != binding.skin)
        {
            return Err(c.err(Refusal::Skin, "multiple source skins"));
        }
        let mesh = &s.meshes[b.mesh.index()];
        if !mesh.morph_slots.is_empty()
            || b.features.iter().any(|f| {
                matches!(
                    f,
                    Feature::MorphPosition | Feature::MorphNormal | Feature::MorphTangent
                )
            })
        {
            return Err(c.err(Refusal::Morph, "morph mesh not qualified in legacy preview"));
        }
        if b.uv_sets.len() != 1 || b.uv_sets[0].set != 0 {
            return Err(c.err(Refusal::Uv, "legacy preview requires sole UV0"));
        }
        for colors in &b.color_sets {
            if colors.color_space != ColorSpace::Linear || colors.set > 1 {
                return Err(c.err(Refusal::Color, "color set/transfer not qualified"));
            }
            if colors.set == 1 {
                unshaded.insert(Unshaded::InactiveColorSet(1));
            }
        }
        let mid = b
            .material
            .ok_or_else(|| c.err(Refusal::Material, "unassigned material"))?;
        if material_id.replace(mid).is_some_and(|other| other != mid) {
            return Err(c.err(Refusal::Material, "multiple source materials"));
        }
        let primitive = &s.primitives[b.primitive.index()];
        let ordinal = mesh
            .primitives
            .iter()
            .position(|&id| id == b.primitive)
            .expect("validated mesh primitive");
        ordered.push((b.mesh, ordinal, b));
        checked(
            &mut total_vertices,
            primitive.positions.len(),
            limits.vertices,
            c,
            "source points",
        )?;
        checked(
            &mut total_indices,
            b.indices.len(),
            limits.indices,
            c,
            "triangle indices",
        )?;
    }
    if meshes.len() != s.meshes.len()
        || mesh_nodes.len() != s.nodes.iter().filter(|n| n.instance.is_some()).count()
    {
        return Err(c.err(
            Refusal::Root,
            "selected root does not cover all source mesh instances",
        ));
    }
    ensure_bytes(total_vertices, 72, limits.vertex_bytes, c, "vertex bytes")?;
    ensure_bytes(total_indices, 4, limits.index_bytes, c, "index bytes")?;
    ensure_bytes(
        total_indices,
        8,
        limits.worst_wire_index_bytes,
        c,
        "worst wire index bytes",
    )?;
    let skin = &s.skins[skin_id.expect("nonempty batches").index()];
    if skin.joints.is_empty() || skin.joints.len() > limits.joints.min(256) {
        return Err(c.err(Refusal::Budget, "joint count"));
    }
    let palette = skin
        .inverse_bind_palette
        .as_ref()
        .expect("validated palette");
    let mut joint_names = BTreeSet::new();
    let joints = skin
        .joints
        .iter()
        .zip(palette)
        .map(|(&node, &inverse_bind)| {
            let n = &s.nodes[node.index()];
            let c = Context {
                node: Some(node),
                ..c
            };
            let source_id = n
                .source_id
                .as_deref()
                .ok_or_else(|| c.err(Refusal::Palette, "missing source joint ID"))?;
            if source_id != node.index().to_string()
                || n.name.is_empty()
                || !joint_names.insert(n.name.as_str())
            {
                return Err(c.err(
                    Refusal::Palette,
                    "noncanonical source joint ID or ambiguous name",
                ));
            }
            columns(inverse_bind, c)?;
            Ok(PreparedJoint {
                node,
                source_id: source_id.into(),
                name: n.name.clone(),
                inverse_bind,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut vertices = Vec::with_capacity(total_vertices);
    let mut indices = Vec::with_capacity(total_indices);
    let mut point_sources = Vec::with_capacity(total_vertices);
    ordered.sort_by_key(|(mesh, ordinal, _)| (*mesh, *ordinal));
    let primitive_count = ordered.len();
    for (_, _, b) in ordered {
        let c = Context::batch(b);
        if b.palette.len() != joints.len()
            || b.palette
                .iter()
                .zip(&joints)
                .any(|(a, j)| a.joint != j.node || a.geometry_to_joint != j.inverse_bind)
        {
            return Err(c.err(Refusal::Palette, "different per-binding joint palette"));
        }
        let p = &s.primitives[b.primitive.index()];
        let mut points = vec![None; p.positions.len()];
        let base =
            u32::try_from(vertices.len()).map_err(|_| c.err(Refusal::Budget, "vertex base u32"))?;
        for &i in &b.indices {
            let i = i as usize;
            let source = b.vertices[i].point;
            let packed = unpack_vertex(b, i)?;
            let previous = &mut points[source as usize];
            if previous.is_some_and(|v: PreparedVertex| !v.bit_eq(packed)) {
                return Err(c.err(
                    Refusal::Seam,
                    "conflicting corner attributes at source point",
                ));
            }
            *previous = Some(packed);
            indices.push(
                base.checked_add(source)
                    .ok_or_else(|| c.err(Refusal::Budget, "merged source point index"))?,
            );
        }
        for (i, p) in points.into_iter().enumerate() {
            let v = p.ok_or_else(|| {
                c.err(
                    Refusal::UnusedPoint,
                    "unreferenced source point cannot reconstruct corner attributes",
                )
            })?;
            vertices.push(v);
            point_sources.push(PointSource {
                node: b.node,
                mesh: b.mesh,
                primitive: b.primitive,
                point: i as u32,
            });
        }
    }
    let id = material_id.expect("nonempty batches");
    let material = prepare_material(
        plan,
        id,
        limits,
        &mut unshaded,
        Context {
            material: Some(id),
            ..c
        },
    )?;
    Ok(PreparedSceneDiagnostic {
        source,
        root: plan.root(),
        token: Arc::new(()),
        vertices,
        indices,
        point_sources,
        material,
        unshaded,
        joints,
        mesh_paths,
        primitive_count,
    })
}
