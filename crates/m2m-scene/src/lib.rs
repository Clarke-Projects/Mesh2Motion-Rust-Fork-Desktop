//! Pure scene data and validation foundation. No importer, renderer, native
//! state/authority, I/O, or transport is implemented here.
//! IDs are typed dense indices, stable within this immutable validated snapshot.
//! Scene-space convention: right-handed Y up, +Z forward, meters, column vectors.

pub mod affine_polar;
pub mod auto_rig_centerline;
pub mod auto_rig_lamina;
pub mod auto_rig_review;
pub mod component_inventory;
mod math;
mod mesh_topology_review;
pub mod reviewed_branch;
mod skeleton_edit;
mod skin_deformation;
mod skin_seam_metrics;
mod skin_seam_review;
pub mod spherical_rotor_review;
mod texture_transform;
mod triangle_bvh;
mod validate;
pub use math::{evaluate_morph_deltas, Affine64};
pub use mesh_topology_review::{
    review_mesh_topology, BoundaryKind, BoundaryReview, EdgeTopologyReview, MeshTopologyReview,
    TopologyReviewError,
};
pub use skeleton_edit::{
    local_trs_for_world, plan_bone_translation, BoneEdit, RepresentableTrs, SkeletonEditError,
    TranslationTarget, TrsPreflightError,
};
pub use skin_deformation::{
    evaluate_blended_dual_quaternion, evaluate_dual_quaternion_influences,
    evaluate_linear_influences, DualQuaternionDeformationError, LinearDeformationError,
    LinearLinkMode, ResolvedLinearInfluence,
};
pub use skin_seam_metrics::{
    compare_seam_frame, plan_seam_metrics, plan_surface_metrics, GapMetric, PairedBoundaryEdge,
    SeamFrameComparison, SeamMetricError, SeamMetricPlan, StretchMetric,
};
pub use skin_seam_review::{
    preview_linear_skin_seams, review_linear_skin_seams, SeamChoice, SeamGroup, SeamReview,
    SeamReviewError,
};
pub use texture_transform::{EffectiveUvTransform, UvTransformError};
pub use validate::{ErrorKind, Limits, SceneError, ValidatedScene};

macro_rules! id {
    ($($name:ident),+ $(,)?) => {$ (
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u32);
        impl $name {
            pub const fn new(index: u32) -> Self { Self(index) }
            pub const fn index(self) -> usize { self.0 as usize }
        }
    )+};
}
id!(
    RootSetId,
    NodeId,
    MeshId,
    PrimitiveId,
    SkinId,
    BindingId,
    MaterialId,
    TextureId,
    ImageId,
    SamplerId,
    ClipId
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    PosX,
    NegX,
    PosY,
    NegY,
    PosZ,
    NegZ,
}
impl Axis {
    fn dimension(self) -> u8 {
        match self {
            Self::PosX | Self::NegX => 0,
            Self::PosY | Self::NegY => 1,
            Self::PosZ | Self::NegZ => 2,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}
#[derive(Debug, Clone)]
pub struct SourceSpace {
    pub right: Axis,
    pub up: Axis,
    pub forward: Axis,
    pub unit_meters: f64,
    pub frame_rate: Option<FrameRate>,
}
#[derive(Debug, Clone, Default)]
pub struct SourceIdentity {
    pub format: String,
    pub version: String,
    pub content_sha256: Option<[u8; 32]>,
    /// Original source metadata, not the current canonical space.
    pub space: Option<SourceSpace>,
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub source: SourceIdentity,
    pub roots: Vec<RootSet>,
    pub default_root_set: Option<RootSetId>,
    pub nodes: Vec<Node>,
    pub meshes: Vec<Mesh>,
    pub primitives: Vec<Primitive>,
    pub skins: Vec<Skin>,
    pub bindings: Vec<SkinBinding>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    pub images: Vec<Image>,
    pub samplers: Vec<Sampler>,
    pub clips: Vec<AnimationClip>,
}

#[derive(Debug, Clone)]
pub struct RootSet {
    pub name: String,
    pub roots: Vec<NodeId>,
}
#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    /// Original format-specific numeric/string identity, never a lookup key.
    pub source_id: Option<String>,
    pub parent: Option<NodeId>,
    pub local: Affine64,
    pub instance: Option<MeshInstance>,
}
#[derive(Debug, Clone)]
pub struct MeshInstance {
    pub mesh: MeshId,
    /// Instance-specific attachment transform (e.g. FBX geometric transform).
    pub geometry_to_node: Affine64,
    pub binding: Option<BindingId>,
    /// Explicit instance override; absence uses the shared mesh default.
    pub morph_weights: Option<Vec<f64>>,
}
#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: String,
    pub primitives: Vec<PrimitiveId>,
    /// Ordered mesh-local morph slots. Labels are source metadata, not IDs.
    pub morph_slots: Vec<MorphSlot>,
    /// Authored mesh defaults, or absent (implicit zero weights in glTF).
    pub default_morph_weights: Option<Vec<f64>>,
}
#[derive(Debug, Clone)]
pub struct MorphSlot {
    pub name: Option<String>,
}
/// Exact additive source deltas. Position data follows the point pool;
/// direction attributes follow the corner domain. Tangent delta is XYZ only.
#[derive(Debug, Clone)]
pub struct MorphTarget {
    pub position_deltas: Option<Vec<[f64; 3]>>,
    pub corner_normal_deltas: Option<Vec<[f64; 3]>>,
    pub corner_tangent_deltas: Option<Vec<[f64; 3]>>,
}
#[derive(Debug, Clone)]
pub struct UvSet {
    pub set: u16,
    pub name: String,
    pub corners: Vec<[f64; 2]>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorComponents {
    Rgb,
    Rgba,
}
#[derive(Debug, Clone)]
pub struct ColorSet {
    pub set: u16,
    pub name: String,
    pub components: ColorComponents,
    pub color_space: ColorSpace,
    /// RGB sources have implicit alpha 1; retain original component arity.
    pub corners: Vec<[f64; 4]>,
}

#[derive(Debug, Clone)]
pub struct Primitive {
    /// Position/control-point pool; corner attribute rows are independent.
    /// A glTF source's unused positions may have unreferenced corner rows to
    /// retain all authored attributes without inventing triangles.
    pub positions: Vec<[f64; 3]>,
    pub corner_to_position: Vec<u32>,
    pub triangles: Vec<[u32; 3]>,
    pub corner_normals: Option<Vec<[f64; 3]>>,
    pub corner_tangents: Option<Vec<[f64; 4]>>,
    /// Ordered, distinct source color sets; never select only COLOR_0.
    pub color_sets: Vec<ColorSet>,
    pub uv_sets: Vec<UvSet>,
    /// Per-slot targets in the owning mesh morph slot order.
    pub morph_targets: Vec<MorphTarget>,
    /// One exact assignment per ordered triangle primitive. Split source faces
    /// by material into stable primitives; do not flatten material slots.
    pub material: Option<MaterialId>,
}

impl Primitive {
    /// Unreferenced corner attribute rows, in source row order. For a
    /// validated scene this never changes triangle topology or draw counts.
    pub fn unreferenced_corners(&self) -> impl Iterator<Item = usize> {
        let mut used = vec![false; self.corner_to_position.len()];
        for &c in self.triangles.iter().flatten() {
            if let Some(v) = used.get_mut(c as usize) {
                *v = true;
            }
        }
        used.into_iter()
            .enumerate()
            .filter_map(|(i, used)| (!used).then_some(i))
    }
}

#[derive(Debug, Clone)]
pub struct Skin {
    pub name: String,
    pub joints: Vec<NodeId>,
    pub skeleton_root: Option<NodeId>,
    /// Actual geometry-to-joint inverse-bind matrices, in source joint slot
    /// order, when supplied at skin scope (e.g. glTF). Retained even if no
    /// mesh in this scene references the skin. None is not identity evidence.
    pub inverse_bind_palette: Option<Vec<Affine64>>,
}
#[derive(Debug, Clone, Copy)]
pub struct JointBind {
    pub bone_bind_world: Affine64,
    /// Geometry-to-bone affine for ordinary normalized linear blend skinning.
    pub geometry_to_bone: Affine64,
}
#[derive(Debug, Clone, Copy)]
pub struct Influence {
    pub joint_slot: u32,
    pub weight: f64,
}
#[derive(Debug, Clone)]
pub struct PrimitiveInfluences {
    pub primitive: PrimitiveId,
    /// One sparse row per *position* (not polygon corner). Preserve authored
    /// order, cardinality and weights; no pruning or normalization.
    pub rows: Vec<Vec<Influence>>,
}
/// Bind-world evidence differs across formats. A source inverse-bind palette
/// suffices for exact LBS without independently known absolute bind worlds.
/// Explicit world binding retains the source-proven matrices (e.g. FBX).
#[derive(Debug, Clone)]
pub enum BindEvidence {
    ExplicitWorld {
        mesh_bind_world: Affine64,
        joints: Vec<JointBind>,
    },
    SkinInverseBindPalette,
}

/// Per-primitive authored DQ interpolation factor: 0 = linear, 1 = DQ.
/// Rows are indexed by source control point, not expanded render corner.
#[derive(Debug, Clone)]
pub struct PrimitiveDualWeights {
    pub primitive: PrimitiveId,
    pub weights: Vec<f64>,
}

/// Explicit deformation semantics. The normalized default matches glTF
/// and ordinary FBX. Nonordinary bindings must not be silently passed to a
/// consumer that only knows normalized linear skinning. Additive uses ordered
/// unassociated cluster transforms; a separate associate reference is not
/// inferred from these matrices.
#[derive(Debug, Clone, Default)]
pub enum SkinDeformation {
    #[default]
    LinearNormalized,
    LinearTotalOne,
    LinearAdditiveOrdered,
    DualQuaternionNormalized,
    BlendedLinearDualQuaternion {
        weights: Vec<PrimitiveDualWeights>,
    },
}
impl SkinDeformation {
    pub fn is_linear_normalized(&self) -> bool {
        matches!(self, Self::LinearNormalized)
    }
}

#[derive(Debug, Clone)]
pub struct SkinBinding {
    pub deformation: SkinDeformation,
    pub mesh: MeshId,
    pub skin: SkinId,
    pub evidence: BindEvidence,
    pub influences: Vec<PrimitiveInfluences>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TextureRole {
    BaseColor,
    Normal,
    MetallicRoughness,
    Occlusion,
    Emissive,
    /// Generic Phong specular color binding.
    Specular,
    /// glTF KHR_materials_specular scalar strength (alpha channel).
    SpecularStrength,
    SpecularColor,
    /// glTF KHR_materials_clearcoat factor (R), roughness (G) and normal.
    Clearcoat,
    ClearcoatRoughness,
    ClearcoatNormal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpace {
    Srgb,
    Linear,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlphaMode {
    Opaque,
    Mask { cutoff: f64 },
    Blend,
}
#[derive(Debug, Clone)]
pub enum MaterialModel {
    Pbr {
        base: [f64; 4],
        metallic: f64,
        roughness: f64,
        emissive: [f64; 3],
    },
    Phong {
        diffuse: [f64; 4],
        specular: [f64; 3],
        shininess: f64,
        emissive: [f64; 3],
    },
}
/// Exact optional glTF properties. None means omitted in the source;
/// consumers apply format defaults, not importer guesses.
#[derive(Debug, Clone, Default)]
pub struct GltfMaterialProperties {
    pub ior: Option<f64>,
    pub specular: Option<GltfSpecular>,
    pub clearcoat: Option<GltfClearcoat>,
    pub normal_scale: Option<f64>,
    pub occlusion_strength: Option<f64>,
}
#[derive(Debug, Clone, Default)]
pub struct GltfSpecular {
    pub factor: Option<f64>,
    pub color_factor: Option<[f64; 3]>,
}
#[derive(Debug, Clone, Default)]
pub struct GltfClearcoat {
    pub factor: Option<f64>,
    pub roughness_factor: Option<f64>,
    pub normal_scale: Option<f64>,
}
#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub model: MaterialModel,
    pub alpha: AlphaMode,
    pub double_sided: bool,
    /// glTF-specific properties are not synthesized for other material dialects.
    pub gltf: Option<GltfMaterialProperties>,
    pub textures: Vec<TextureBinding>,
}
#[derive(Debug, Clone)]
pub struct TextureBinding {
    pub role: TextureRole,
    pub texture: TextureId,
    pub uv_set: u16,
    pub offset: [f64; 2],
    pub scale: [f64; 2],
    pub rotation: f64,
    pub color_space: ColorSpace,
}
#[derive(Debug, Clone)]
pub struct Texture {
    pub name: String,
    pub image: ImageId,
    pub sampler: Option<SamplerId>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    Clamp,
    Repeat,
    Mirror,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MagFilter {
    Nearest,
    Linear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinFilter {
    Nearest,
    Linear,
    NearestMipmapNearest,
    LinearMipmapNearest,
    NearestMipmapLinear,
    LinearMipmapLinear,
}
#[derive(Debug, Clone)]
pub struct Sampler {
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    pub mag: Option<MagFilter>,
    pub min: Option<MinFilter>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMime {
    Png,
    Jpeg,
}
#[derive(Debug, Clone)]
pub struct Image {
    pub name: String,
    pub mime: ImageMime,
    /// Original encoded contained bytes. Actual image decoding and SHA occur in
    /// the authorized codec/resource layer, not this graph validator.
    pub encoded: Vec<u8>,
    pub sha256: Option<[u8; 32]>,
    pub dimensions: Option<[u32; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Step,
    Linear,
    CubicSpline,
}
#[derive(Debug, Clone)]
pub struct Key<const N: usize> {
    pub time: f64,
    pub value: [f64; N],
    pub in_tangent: Option<[f64; N]>,
    pub out_tangent: Option<[f64; N]>,
}
#[derive(Debug, Clone)]
pub struct Track<const N: usize> {
    pub interpolation: Interpolation,
    pub keys: Vec<Key<N>>,
}
/// Ordered scalar value/tangent vectors for the exact morph slot count of
/// the targeted mesh instance. Values can be signed; no weight normalization.
#[derive(Debug, Clone)]
pub struct MorphKey {
    pub time: f64,
    pub weights: Vec<f64>,
    pub in_tangent: Option<Vec<f64>>,
    pub out_tangent: Option<Vec<f64>>,
}
#[derive(Debug, Clone)]
pub struct MorphTrack {
    pub interpolation: Interpolation,
    pub keys: Vec<MorphKey>,
}
#[derive(Debug, Clone)]
pub enum ChannelValue {
    Translation(Track<3>),
    Rotation(Track<4>),
    Scale(Track<3>),
    MorphWeights(MorphTrack),
}
impl ChannelValue {
    fn kind(&self) -> u8 {
        match self {
            Self::Translation(_) => 0,
            Self::Rotation(_) => 1,
            Self::Scale(_) => 2,
            Self::MorphWeights(_) => 3,
        }
    }
}
#[derive(Debug, Clone)]
pub struct Channel {
    pub node: NodeId,
    pub values: ChannelValue,
}
#[derive(Debug, Clone)]
pub enum ClipProvenance {
    Authored,
    Baked {
        source_take: String,
        sample_rate: Option<FrameRate>,
    },
}
#[derive(Debug, Clone)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f64,
    pub provenance: ClipProvenance,
    pub channels: Vec<Channel>,
}
