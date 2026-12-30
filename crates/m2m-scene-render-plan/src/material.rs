//! Material/resource draw planning with source-backed texture role and color
//! interpretation, no image decoder, texture filtering, lighting or GPU claim.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Transfer {
    SrgbRgbLinearAlpha,
    LinearRgba,
}
impl From<ColorSpace> for Transfer {
    fn from(v: ColorSpace) -> Self {
        match v {
            ColorSpace::Srgb => Self::SrgbRgbLinearAlpha,
            ColorSpace::Linear => Self::LinearRgba,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ImageViewKey {
    pub image: ImageId,
    pub transfer: Transfer,
}

/// Exact interpretation for glTF 2.0 slots. Generic dialects retain
/// source binding metadata but their sample channel semantics are unspecified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channels {
    BaseRgba,
    NormalRgb,
    RoughnessGMetallicB,
    OcclusionR,
    EmissiveRgb,
    SpecularStrengthA,
    SpecularColorRgb,
    ClearcoatR,
    ClearcoatRoughnessG,
    ClearcoatNormalRgb,
    Unspecified,
}
fn channels(material: &Material, role: TextureRole) -> Channels {
    if material.gltf.is_none() {
        return Channels::Unspecified;
    }
    match role {
        TextureRole::BaseColor => Channels::BaseRgba,
        TextureRole::Normal => Channels::NormalRgb,
        TextureRole::MetallicRoughness => Channels::RoughnessGMetallicB,
        TextureRole::Occlusion => Channels::OcclusionR,
        TextureRole::Emissive => Channels::EmissiveRgb,
        TextureRole::SpecularStrength => Channels::SpecularStrengthA,
        TextureRole::SpecularColor => Channels::SpecularColorRgb,
        TextureRole::Clearcoat => Channels::ClearcoatR,
        TextureRole::ClearcoatRoughness => Channels::ClearcoatRoughnessG,
        TextureRole::ClearcoatNormal => Channels::ClearcoatNormalRgb,
        TextureRole::Specular => Channels::Unspecified,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialRefusal {
    UnassignedMaterial,
    Role(TextureRole),
    Transfer(Transfer),
    ImageMime(ImageMime),
    AbsentSampler,
    AbsentFilter,
    UnspecifiedChannels,
    UvTransform,
    Feature(Feature),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialErrorKind {
    Unsupported(MaterialRefusal),
    Limit,
    UnknownDimensions,
    InvalidReference,
    Narrowing,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialError {
    pub kind: MaterialErrorKind,
    pub node: Option<NodeId>,
    pub primitive: Option<PrimitiveId>,
    pub material: Option<MaterialId>,
    pub role: Option<TextureRole>,
    pub detail: &'static str,
}
impl fmt::Display for MaterialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} node {:?} primitive {:?} material {:?} role {:?}: {}",
            self.kind, self.node, self.primitive, self.material, self.role, self.detail
        )
    }
}
impl std::error::Error for MaterialError {}
type MResult<T> = std::result::Result<T, MaterialError>;
#[derive(Clone, Copy, Default)]
struct Context {
    node: Option<NodeId>,
    primitive: Option<PrimitiveId>,
    material: Option<MaterialId>,
    role: Option<TextureRole>,
}
impl Context {
    fn err(self, kind: MaterialErrorKind, detail: &'static str) -> MaterialError {
        MaterialError {
            kind,
            node: self.node,
            primitive: self.primitive,
            material: self.material,
            role: self.role,
            detail,
        }
    }
    fn reject(self, reason: MaterialRefusal) -> MaterialError {
        self.err(
            MaterialErrorKind::Unsupported(reason),
            "material capability not admitted",
        )
    }
    fn batch(b: &DrawBatch) -> Self {
        Self {
            node: Some(b.node),
            primitive: Some(b.primitive),
            material: b.material,
            role: None,
        }
    }
}
#[derive(Debug, Clone)]
pub struct MaterialLimits {
    pub materials: usize,
    pub slots: usize,
    pub batch_slots: usize,
    pub textures: usize,
    pub images: usize,
    pub views: usize,
    pub samplers: usize,
    pub image_edge: u32,
    pub encoded_bytes: usize,
    /// Unique source images, hypothetical fully decoded RGBA8.
    pub decoded_base_bytes: usize,
    /// All unique image/transfer views, hypothetical full RGBA8 mip chains.
    pub view_mip_bytes: usize,
}
impl Default for MaterialLimits {
    fn default() -> Self {
        Self {
            materials: 4096,
            slots: 32_768,
            batch_slots: 100_000,
            textures: 8192,
            images: 8192,
            views: 16_384,
            samplers: 8192,
            image_edge: 8192,
            encoded_bytes: 128 * 1024 * 1024,
            decoded_base_bytes: 128 * 1024 * 1024,
            view_mip_bytes: 512 * 1024 * 1024,
        }
    }
}
/// These are caller assertions, not a built-in claim about any GPU backend.
/// Default = inspect all represented material requirements.
#[derive(Debug, Clone, Default)]
pub struct MaterialCapabilities {
    pub features: Option<BTreeSet<Feature>>,
    pub roles: Option<BTreeSet<TextureRole>>,
    pub transfers: Option<BTreeSet<Transfer>>,
    pub png_only: bool,
    pub require_assigned_material: bool,
    pub require_explicit_sampler: bool,
    pub require_explicit_filters: bool,
    pub require_known_channels: bool,
    pub identity_uv_only: bool,
}
#[derive(Debug, Clone, Copy)]
pub struct TextureSlot<'a> {
    pub binding: &'a TextureBinding,
    pub texture: &'a Texture,
    pub image: &'a Image,
    pub sampler: Option<&'a Sampler>,
    pub view: ImageViewKey,
    pub channels: Channels,
}
#[derive(Debug)]
pub struct PlannedMaterial<'a> {
    pub id: MaterialId,
    /// Original source-preserved material state. No synthetic defaults.
    pub source: &'a Material,
    pub slots: Vec<TextureSlot<'a>>,
}
#[derive(Debug, Clone, Copy)]
pub struct PlannedImage<'a> {
    pub id: ImageId,
    pub source: &'a Image,
    pub dimensions: [u32; 2],
    pub decoded_base_bytes: usize,
}
#[derive(Debug, Clone, Copy)]
pub struct PlannedView {
    pub key: ImageViewKey,
    pub full_mip_bytes: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvConvention {
    IdentityOnly,
    /// Explicit caller-evidenced T * R * S; not inferred for generic formats.
    ScaleRotateTranslate,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleUv {
    pub source: [f64; 2],
    pub packed: [f32; 2],
    /// Transform source UV by T * R * S. Leave addressing/filtering to
    /// downstream pixel sampler; pre-wrapping would break edge filtering.
    pub transformed: [f64; 2],
}
#[derive(Debug)]
pub struct MaterialPlan<'p, 's> {
    draw: &'p DrawPlan<'s>,
    materials: BTreeMap<MaterialId, PlannedMaterial<'s>>,
    images: BTreeMap<ImageId, PlannedImage<'s>>,
    views: BTreeMap<ImageViewKey, PlannedView>,
    textures: BTreeSet<TextureId>,
    samplers: BTreeSet<SamplerId>,
    pub encoded_bytes: usize,
    pub decoded_base_bytes: usize,
    pub view_mip_bytes: usize,
    pub batch_slots: usize,
}
impl<'p, 's> MaterialPlan<'p, 's> {
    pub fn materials(&self) -> &BTreeMap<MaterialId, PlannedMaterial<'s>> {
        &self.materials
    }
    pub fn images(&self) -> &BTreeMap<ImageId, PlannedImage<'s>> {
        &self.images
    }
    pub fn views(&self) -> &BTreeMap<ImageViewKey, PlannedView> {
        &self.views
    }
    pub fn textures(&self) -> &BTreeSet<TextureId> {
        &self.textures
    }
    pub fn samplers(&self) -> &BTreeSet<SamplerId> {
        &self.samplers
    }
    /// None means unassigned, not an invented opaque white material.
    pub fn batch_material(&self, batch: usize) -> MResult<Option<&PlannedMaterial<'s>>> {
        let b = self.draw.batches.get(batch).ok_or_else(|| {
            Context::default().err(MaterialErrorKind::InvalidReference, "unknown batch")
        })?;
        Ok(b.material.map(|id| &self.materials[&id]))
    }
    pub fn sample_uv(
        &self,
        batch: usize,
        vertex: usize,
        role: TextureRole,
        convention: UvConvention,
    ) -> MResult<SampleUv> {
        let b = self.draw.batches.get(batch).ok_or_else(|| {
            Context::default().err(MaterialErrorKind::InvalidReference, "unknown batch")
        })?;
        let mut c = Context::batch(b);
        c.role = Some(role);
        let v = b
            .vertices
            .get(vertex)
            .ok_or_else(|| c.err(MaterialErrorKind::InvalidReference, "unknown vertex"))?;
        let m = self
            .batch_material(batch)?
            .ok_or_else(|| c.err(MaterialErrorKind::InvalidReference, "unassigned material"))?;
        let binding = m
            .slots
            .iter()
            .find(|t| t.binding.role == role)
            .ok_or_else(|| c.err(MaterialErrorKind::InvalidReference, "unbound texture role"))?
            .binding;
        let p = &self.draw.source.scene().primitives[b.primitive.index()];
        let uv = p
            .uv_sets
            .iter()
            .find(|u| u.set == binding.uv_set)
            .ok_or_else(|| c.err(MaterialErrorKind::InvalidReference, "missing source UV set"))?;
        let packed = b
            .uv_sets
            .iter()
            .find(|u| u.set == binding.uv_set)
            .ok_or_else(|| c.err(MaterialErrorKind::InvalidReference, "missing packed UV set"))?
            .values[vertex];
        let source = uv.corners[v.corner as usize];
        let transformed = if identity_uv(binding) {
            source
        } else {
            if convention == UvConvention::IdentityOnly {
                return Err(c.reject(MaterialRefusal::UvTransform));
            }
            transform_uv(source, binding, c)?
        };
        Ok(SampleUv {
            source,
            packed,
            transformed,
        })
    }
}
fn checked(
    total: &mut usize,
    value: usize,
    max: usize,
    c: Context,
    label: &'static str,
) -> MResult<()> {
    *total = total
        .checked_add(value)
        .filter(|v| *v <= max)
        .ok_or_else(|| c.err(MaterialErrorKind::Limit, label))?;
    Ok(())
}
fn bytes(w: u32, h: u32, c: Context) -> MResult<usize> {
    (w as usize)
        .checked_mul(h as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| c.err(MaterialErrorKind::Limit, "RGBA8 byte overflow"))
}
fn mip_bytes(base: [u32; 2], c: Context) -> MResult<usize> {
    let mut total = 0;
    for [w, h] in crate::mip::level_dimensions(base) {
        checked(
            &mut total,
            bytes(w, h, c)?,
            usize::MAX,
            c,
            "mip chain bytes",
        )?;
    }
    Ok(total)
}

fn identity_uv(t: &TextureBinding) -> bool {
    t.offset == [0.; 2] && t.scale == [1.; 2] && t.rotation == 0.
}
fn transform_uv(uv: [f64; 2], binding: &TextureBinding, c: Context) -> MResult<[f64; 2]> {
    let [x, y] = [uv[0] * binding.scale[0], uv[1] * binding.scale[1]];
    let (sin, cos) = binding.rotation.sin_cos();
    let result = [
        binding.offset[0] + cos * x - sin * y,
        binding.offset[1] + sin * x + cos * y,
    ];
    validate_narrow(result, c)?;
    Ok(result)
}
fn validate_narrow<const N: usize>(v: [f64; N], c: Context) -> MResult<()> {
    if v.iter().any(|&v| {
        let f = v as f32;
        !f.is_finite() || (v != 0. && f == 0.)
    }) {
        return Err(c.err(
            MaterialErrorKind::Narrowing,
            "material or UV f32 conversion",
        ));
    }
    Ok(())
}

/// Apply only the source-declared transfer to supplied RGBA8 codes. RGB sRGB
/// uses IEC 61966-2-1 decoding; alpha always linear. This does not sample an
/// image, perform interpolation/mipmaps or compose PBR factors.
pub fn decode_texel(code: [u8; 4], transfer: Transfer) -> [f64; 4] {
    let mut out = code.map(|v| f64::from(v) / 255.);
    if transfer == Transfer::SrgbRgbLinearAlpha {
        for v in &mut out[..3] {
            *v = if *v <= 0.04045 {
                *v / 12.92
            } else {
                ((*v + 0.055) / 1.055).powf(2.4)
            };
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChannelSample {
    BaseRgba([f64; 4]),
    NormalEncodedRgb([f64; 3]),
    RoughnessMetallic { roughness: f64, metallic: f64 },
    Occlusion(f64),
    Emissive([f64; 3]),
    SpecularStrength(f64),
    SpecularColor([f64; 3]),
    Clearcoat(f64),
    ClearcoatRoughness(f64),
    ClearcoatNormalEncodedRgb([f64; 3]),
}
impl TextureSlot<'_> {
    /// Interpret only source role channels and transfer. Normal maps return
    /// linear encoded RGB, not a reconstructed or normalized tangent normal.
    /// No material factor or shader combination is inferred.
    pub fn channel_sample(self, code: [u8; 4]) -> MResult<ChannelSample> {
        let c = Context {
            role: Some(self.binding.role),
            ..Default::default()
        };
        let [r, g, b, a] = decode_texel(code, self.view.transfer);
        Ok(match self.channels {
            Channels::BaseRgba => ChannelSample::BaseRgba([r, g, b, a]),
            Channels::NormalRgb => ChannelSample::NormalEncodedRgb([r, g, b]),
            Channels::RoughnessGMetallicB => ChannelSample::RoughnessMetallic {
                roughness: g,
                metallic: b,
            },
            Channels::OcclusionR => ChannelSample::Occlusion(r),
            Channels::EmissiveRgb => ChannelSample::Emissive([r, g, b]),
            Channels::SpecularStrengthA => ChannelSample::SpecularStrength(a),
            Channels::SpecularColorRgb => ChannelSample::SpecularColor([r, g, b]),
            Channels::ClearcoatR => ChannelSample::Clearcoat(r),
            Channels::ClearcoatRoughnessG => ChannelSample::ClearcoatRoughness(g),
            Channels::ClearcoatNormalRgb => ChannelSample::ClearcoatNormalEncodedRgb([r, g, b]),
            Channels::Unspecified => return Err(c.reject(MaterialRefusal::UnspecifiedChannels)),
        })
    }
}
fn material_feature(f: Feature) -> bool {
    matches!(
        f,
        Feature::Pbr
            | Feature::Phong
            | Feature::AlphaMask
            | Feature::AlphaBlend
            | Feature::DoubleSided
            | Feature::Ior
            | Feature::Specular
            | Feature::Clearcoat
            | Feature::NonidentityUvTransform
            | Feature::ExplicitSampler
            | Feature::Texture(_)
            | Feature::UnassignedMaterial
            | Feature::MetallicRoughness
            | Feature::Emissive
            | Feature::NormalScale
            | Feature::OcclusionStrength
    )
}
fn numeric_material(m: &Material, c: Context) -> MResult<()> {
    match m.model {
        MaterialModel::Pbr {
            base,
            metallic,
            roughness,
            emissive,
        } => {
            validate_narrow(base, c)?;
            validate_narrow([metallic, roughness], c)?;
            validate_narrow(emissive, c)?;
        }
        MaterialModel::Phong {
            diffuse,
            specular,
            shininess,
            emissive,
        } => {
            validate_narrow(diffuse, c)?;
            validate_narrow(specular, c)?;
            validate_narrow([shininess], c)?;
            validate_narrow(emissive, c)?;
        }
    }
    if let AlphaMode::Mask { cutoff } = m.alpha {
        validate_narrow([cutoff], c)?;
    }
    if let Some(g) = &m.gltf {
        for v in [g.ior, g.normal_scale, g.occlusion_strength]
            .into_iter()
            .flatten()
        {
            validate_narrow([v], c)?;
        }
        if let Some(s) = &g.specular {
            if let Some(v) = s.factor {
                validate_narrow([v], c)?;
            }
            if let Some(v) = s.color_factor {
                validate_narrow(v, c)?;
            }
        }
        if let Some(s) = &g.clearcoat {
            for v in [s.factor, s.roughness_factor, s.normal_scale]
                .into_iter()
                .flatten()
            {
                validate_narrow([v], c)?;
            }
        }
    }
    Ok(())
}
impl<'s> DrawPlan<'s> {
    /// Derive only reachable draw bindings. Shared resources retain stable
    /// source IDs and exact borrowed image bytes; detached clip-only scenes
    /// legitimately have no material plan entries. Caps do not modify source.
    pub fn material_plan<'p>(
        &'p self,
        caps: &MaterialCapabilities,
        limits: &MaterialLimits,
    ) -> MResult<MaterialPlan<'p, 's>> {
        let scene = self.source.scene();
        let mut out = MaterialPlan {
            draw: self,
            materials: BTreeMap::new(),
            images: BTreeMap::new(),
            views: BTreeMap::new(),
            textures: BTreeSet::new(),
            samplers: BTreeSet::new(),
            encoded_bytes: 0,
            decoded_base_bytes: 0,
            view_mip_bytes: 0,
            batch_slots: 0,
        };
        let mut slot_total = 0;
        for batch in &self.batches {
            let c = Context::batch(batch);
            if caps.require_assigned_material && batch.material.is_none() {
                return Err(c.reject(MaterialRefusal::UnassignedMaterial));
            }
            if let Some(allowed) = &caps.features {
                if let Some(f) = batch
                    .features
                    .iter()
                    .copied()
                    .find(|f| material_feature(*f) && !allowed.contains(f))
                {
                    return Err(c.reject(MaterialRefusal::Feature(f)));
                }
            }
            let Some(id) = batch.material else { continue };
            let m = &scene.materials[id.index()];
            checked(
                &mut out.batch_slots,
                m.textures.len(),
                limits.batch_slots,
                c,
                "batch texture slots",
            )?;
            if out.materials.contains_key(&id) {
                continue;
            }
            if out.materials.len() >= limits.materials {
                return Err(c.err(MaterialErrorKind::Limit, "materials"));
            }
            checked(
                &mut slot_total,
                m.textures.len(),
                limits.slots,
                c,
                "material texture slots",
            )?;
            numeric_material(m, c)?;
            let mut slots = Vec::with_capacity(m.textures.len());
            for binding in &m.textures {
                let c = Context {
                    role: Some(binding.role),
                    ..c
                };
                if caps
                    .roles
                    .as_ref()
                    .is_some_and(|roles| !roles.contains(&binding.role))
                {
                    return Err(c.reject(MaterialRefusal::Role(binding.role)));
                }
                let transfer = Transfer::from(binding.color_space);
                if caps
                    .transfers
                    .as_ref()
                    .is_some_and(|transfers| !transfers.contains(&transfer))
                {
                    return Err(c.reject(MaterialRefusal::Transfer(transfer)));
                }
                if caps.identity_uv_only && !identity_uv(binding) {
                    return Err(c.reject(MaterialRefusal::UvTransform));
                }
                validate_narrow(binding.offset, c)?;
                validate_narrow(binding.scale, c)?;
                validate_narrow([binding.rotation], c)?;
                let channels = channels(m, binding.role);
                if caps.require_known_channels && channels == Channels::Unspecified {
                    return Err(c.reject(MaterialRefusal::UnspecifiedChannels));
                }
                let texture = &scene.textures[binding.texture.index()];
                if !out.textures.contains(&binding.texture) {
                    if out.textures.len() >= limits.textures {
                        return Err(c.err(MaterialErrorKind::Limit, "textures"));
                    }
                    out.textures.insert(binding.texture);
                }
                let sampler = texture.sampler.map(|id| &scene.samplers[id.index()]);
                if (caps.require_explicit_sampler || caps.require_explicit_filters)
                    && sampler.is_none()
                {
                    return Err(c.reject(MaterialRefusal::AbsentSampler));
                }
                if caps.require_explicit_filters
                    && sampler.is_some_and(|s| s.mag.is_none() || s.min.is_none())
                {
                    return Err(c.reject(MaterialRefusal::AbsentFilter));
                }
                if let Some(id) = texture.sampler {
                    if !out.samplers.contains(&id) {
                        if out.samplers.len() >= limits.samplers {
                            return Err(c.err(MaterialErrorKind::Limit, "samplers"));
                        }
                        out.samplers.insert(id);
                    }
                }
                let image = &scene.images[texture.image.index()];
                if caps.png_only && image.mime != ImageMime::Png {
                    return Err(c.reject(MaterialRefusal::ImageMime(image.mime)));
                }
                let dimensions = image.dimensions.ok_or_else(|| {
                    c.err(
                        MaterialErrorKind::UnknownDimensions,
                        "referenced image has no dimension evidence",
                    )
                })?;
                if dimensions
                    .into_iter()
                    .any(|v| v == 0 || v > limits.image_edge)
                {
                    return Err(c.err(MaterialErrorKind::Limit, "image edge"));
                }
                if !out.images.contains_key(&texture.image) && out.images.len() >= limits.images {
                    return Err(c.err(MaterialErrorKind::Limit, "images"));
                }
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    out.images.entry(texture.image)
                {
                    // Count before insertion; no image bytes allocated by this planner.
                    let decoded = bytes(dimensions[0], dimensions[1], c)?;
                    checked(
                        &mut out.encoded_bytes,
                        image.encoded.len(),
                        limits.encoded_bytes,
                        c,
                        "encoded image bytes",
                    )?;
                    checked(
                        &mut out.decoded_base_bytes,
                        decoded,
                        limits.decoded_base_bytes,
                        c,
                        "decoded base image bytes",
                    )?;
                    entry.insert(PlannedImage {
                        id: texture.image,
                        source: image,
                        dimensions,
                        decoded_base_bytes: decoded,
                    });
                }
                let view = ImageViewKey {
                    image: texture.image,
                    transfer,
                };
                if !out.views.contains_key(&view) && out.views.len() >= limits.views {
                    return Err(c.err(MaterialErrorKind::Limit, "image views"));
                }
                if let std::collections::btree_map::Entry::Vacant(entry) = out.views.entry(view) {
                    let full_mip_bytes = mip_bytes(dimensions, c)?;
                    checked(
                        &mut out.view_mip_bytes,
                        full_mip_bytes,
                        limits.view_mip_bytes,
                        c,
                        "image/transfer mip bytes",
                    )?;
                    entry.insert(PlannedView {
                        key: view,
                        full_mip_bytes,
                    });
                }
                slots.push(TextureSlot {
                    binding,
                    texture,
                    image,
                    sampler,
                    view,
                    channels,
                });
            }
            out.materials.insert(
                id,
                PlannedMaterial {
                    id,
                    source: m,
                    slots,
                },
            );
        }
        Ok(out)
    }
}
