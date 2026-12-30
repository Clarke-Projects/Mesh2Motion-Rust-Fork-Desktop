//! Minimal, bounded GLB reader for the vendored Mesh2Motion rigs.
//!
//! It intentionally supports only the subset the shipped assets use: indexed
//! skinned TRIANGLES primitives that share one skin and one material (the
//! vendored Fish rig has two), float positions/normals, float or normalized unsigned weights, unsigned short
//! joints/indices, and LINEAR/STEP glTF animation channels. The bundled clips'
//! meshopt ATTRIBUTES streams are decoded in memory. No external glTF crate or
//! network install is required.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::math::Mat4;
use crate::RendererError;
use m2m_glb::{parse_glb, read_accessor, read_buffer_view_bytes, Accessor, Glb, GlbError};

// Keep the extracted low-level bound tied to the existing renderer policy.
const _: () = assert!(m2m_glb::MAX_ACCESSOR_COUNT == crate::scene::MAX_VERTICES * 4);

impl From<GlbError> for RendererError {
    fn from(error: GlbError) -> Self {
        match error {
            GlbError::InvalidScene(message) => Self::InvalidScene(message),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
    pub tex_coord: [f32; 2],
    pub pbr_uv: [[f32; 2]; 6],
    /// Original tangent xyz and handedness; w=0 means no authored tangent.
    pub tangent: [f32; 4],
    pub color: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureWrap {
    Repeat,
    Clamp,
    Mirror,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureFilter {
    Nearest,
    Linear,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaterialSampler {
    pub wrap_u: TextureWrap,
    pub wrap_v: TextureWrap,
    pub mag: TextureFilter,
    pub min: TextureFilter,
    pub mip: TextureFilter,
    pub use_mips: bool,
}
impl Default for MaterialSampler {
    fn default() -> Self {
        Self {
            wrap_u: TextureWrap::Repeat,
            wrap_v: TextureWrap::Repeat,
            mag: TextureFilter::Linear,
            min: TextureFilter::Linear,
            mip: TextureFilter::Linear,
            use_mips: true,
        }
    }
}
impl MaterialSampler {
    fn from_gltf(v: Option<&Value>) -> Result<Self, RendererError> {
        let read = |key: &str, default: u64| -> Result<u64, RendererError> {
            match v.and_then(|v| v.get(key)) {
                None => Ok(default),
                Some(a) => a
                    .as_u64()
                    .ok_or_else(|| RendererError::InvalidScene(format!("Invalid sampler {key}"))),
            }
        };
        let wrap = |x| match x {
            10497 => Ok(TextureWrap::Repeat),
            33071 => Ok(TextureWrap::Clamp),
            33648 => Ok(TextureWrap::Mirror),
            _ => Err(RendererError::InvalidScene("Invalid sampler wrap".into())),
        };
        let mag = match read("magFilter", 9729)? {
            9728 => TextureFilter::Nearest,
            9729 => TextureFilter::Linear,
            _ => {
                return Err(RendererError::InvalidScene(
                    "Invalid sampler magnification filter".into(),
                ));
            }
        };
        let (min, mip, use_mips) = match read("minFilter", 9987)? {
            9728 => (TextureFilter::Nearest, TextureFilter::Nearest, false),
            9729 => (TextureFilter::Linear, TextureFilter::Nearest, false),
            9984 => (TextureFilter::Nearest, TextureFilter::Nearest, true),
            9985 => (TextureFilter::Linear, TextureFilter::Nearest, true),
            9986 => (TextureFilter::Nearest, TextureFilter::Linear, true),
            9987 => (TextureFilter::Linear, TextureFilter::Linear, true),
            _ => {
                return Err(RendererError::InvalidScene(
                    "Invalid sampler minification filter".into(),
                ));
            }
        };
        Ok(Self {
            wrap_u: wrap(read("wrapS", 10497)?)?,
            wrap_v: wrap(read("wrapT", 10497)?)?,
            mag,
            min,
            mip,
            use_mips,
        })
    }
}
#[derive(Debug, Clone)]
pub struct MaterialTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub sampler: MaterialSampler,
}

impl MaterialTexture {
    /// Build a complete CPU box-filtered mip chain in linear-light RGB.
    pub fn mip_chain(&self) -> Vec<(u32, u32, Vec<u8>)> {
        self.mip_chain_with_color_space(true)
    }
    /// Linear data (normal, roughness, metallic, AO) must not undergo sRGB decoding.
    pub fn mip_chain_with_color_space(&self, srgb: bool) -> Vec<(u32, u32, Vec<u8>)> {
        let mut levels = vec![(self.width, self.height, self.rgba.clone())];
        while levels
            .last()
            .is_some_and(|(width, height, _)| *width > 1 || *height > 1)
        {
            let (source_width, source_height, source) = levels.last().unwrap();
            let width = (*source_width / 2).max(1);
            let height = (*source_height / 2).max(1);
            let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
            for y in 0..height {
                let top = (y as usize * *source_height as usize) / height as usize;
                let bottom = ((y as usize + 1) * *source_height as usize).div_ceil(height as usize);
                for x in 0..width {
                    let left = (x as usize * *source_width as usize) / width as usize;
                    let right =
                        ((x as usize + 1) * *source_width as usize).div_ceil(width as usize);
                    let mut rgb = [0.0_f32; 3];
                    let mut alpha = 0_u32;
                    let mut samples = 0_u32;
                    for source_y in top..bottom.min(*source_height as usize) {
                        for source_x in left..right.min(*source_width as usize) {
                            let at = (source_y * *source_width as usize + source_x) * 4;
                            for channel in 0..3 {
                                rgb[channel] += if srgb {
                                    srgb_to_linear(source[at + channel])
                                } else {
                                    f32::from(source[at + channel]) / 255.
                                };
                            }
                            alpha += u32::from(source[at + 3]);
                            samples += 1;
                        }
                    }
                    for channel in rgb {
                        rgba.push(if srgb {
                            linear_to_srgb_byte(channel / samples as f32)
                        } else {
                            (channel / samples as f32 * 255.).round().clamp(0., 255.) as u8
                        });
                    }
                    rgba.push((alpha / samples).min(255) as u8);
                }
            }
            levels.push((width, height, rgba));
        }
        levels
    }
}

/// Imported high-resolution images keep their original encoded bytes in the
/// scene and export path. The interactive viewport uses a bounded mip base
/// to avoid cloning hundreds of MiB per render/pose snapshot. Small maps
/// retain byte-exact existing display behavior.
const DESKTOP_PREVIEW_TEXTURE_EDGE: u32 = 2048;
fn bounded_display_mip(mut texture: MaterialTexture, srgb: bool, max_edge: u32) -> MaterialTexture {
    let source_size = (texture.width, texture.height);
    let linear = std::array::from_fn::<_, 256, _>(|v| srgb_to_linear(v as u8));
    while texture.width > max_edge || texture.height > max_edge {
        let sw = texture.width as usize;
        let sh = texture.height as usize;
        let w = (sw / 2).max(1);
        let h = (sh / 2).max(1);
        // Row-major downsampling writes behind all unread source samples.
        // This performs the same box filtering as mip_chain with no second
        // full-res allocation, and keeps RGB transfer and alpha independent.
        for y in 0..h {
            let top = y * sh / h;
            let bottom = ((y + 1) * sh).div_ceil(h);
            for x in 0..w {
                let left = x * sw / w;
                let right = ((x + 1) * sw).div_ceil(w);
                let mut rgb = [0.0_f32; 3];
                let mut alpha = 0u32;
                let mut samples = 0u32;
                for sy in top..bottom.min(sh) {
                    for sx in left..right.min(sw) {
                        let at = (sy * sw + sx) * 4;
                        for (c, channel) in rgb.iter_mut().enumerate() {
                            let v = texture.rgba[at + c];
                            *channel += if srgb {
                                linear[v as usize]
                            } else {
                                f32::from(v) / 255.
                            };
                        }
                        alpha += u32::from(texture.rgba[at + 3]);
                        samples += 1;
                    }
                }
                let dest = (y * w + x) * 4;
                for (c, channel) in rgb.into_iter().enumerate() {
                    texture.rgba[dest + c] = if srgb {
                        linear_to_srgb_byte(channel / samples as f32)
                    } else {
                        (channel / samples as f32 * 255.).round().clamp(0., 255.) as u8
                    };
                }
                texture.rgba[dest + 3] = (alpha / samples).min(255) as u8;
            }
        }
        texture.rgba.truncate(w * h * 4);
        texture.width = w as u32;
        texture.height = h as u32;
    }
    if source_size != (texture.width, texture.height) {
        texture.rgba.shrink_to_fit();
        eprintln!(
            "Native viewport image mip: {}x{} → {}x{}; source image retained for export",
            source_size.0, source_size.1, texture.width, texture.height
        );
    }
    texture
}

fn srgb_to_linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_byte(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let encoded = if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Authored glTF scalar material operands. Values are decoded once from the
/// actual mesh material, not guessed from its color or displayed model name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PbrMaterial {
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub alpha: m2m_scene::AlphaMode,
    pub unlit: bool,
    /// Explicit non-exported editor diagnostic, precomposed over black.
    /// Decoders and ordinary authored material adapters always set false.
    pub weight_heat_preview: bool,
    pub weight_index_preview: bool,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    /// Source-derived dielectric Fresnel operands: RGB F0 and scalar F90.
    pub dielectric_specular: [f32; 4],
    /// Unclamped dielectric RGB reflectance * source color factor, and
    /// source intensity. Required for multiplying color maps BEFORE clamp.
    pub dielectric_source: [f32; 4],
    /// Source strength/color map presence; validated against the bound slots.
    pub source_specular_maps: [bool; 2],
    /// Clearcoat intensity and roughness; independent dielectric layer.
    pub clearcoat: [f32; 2],
}
impl PbrMaterial {
    /// Canonical source projection for the qualified scalar clearcoat branch.
    /// Authored texture roles cannot be dropped when coating is active.
    pub fn scalar_clearcoat_from_gltf(
        props: Option<&m2m_scene::GltfMaterialProperties>,
        bindings: &[m2m_scene::TextureBinding],
    ) -> Result<[f32; 2], RendererError> {
        let Some(coat) = props.and_then(|p| p.clearcoat.as_ref()) else {
            return Ok([0.; 2]);
        };
        let factor = coat.factor.unwrap_or(0.);
        let roughness = coat.roughness_factor.unwrap_or(0.);
        if !(0. ..=1.).contains(&factor) || !(0. ..=1.).contains(&roughness) {
            return Err(RendererError::InvalidScene(
                "Invalid glTF clearcoat factors".into(),
            ));
        }
        if factor != 0.
            && bindings.iter().any(|b| {
                matches!(
                    b.role,
                    m2m_scene::TextureRole::Clearcoat
                        | m2m_scene::TextureRole::ClearcoatRoughness
                        | m2m_scene::TextureRole::ClearcoatNormal
                )
            })
        {
            return Err(RendererError::InvalidScene(
                "KHR_materials_clearcoat: active clearcoat texture roles require independent native sampling; refusing to discard them".into(),
            ));
        }
        Ok([factor as f32, roughness as f32])
    }
    /// Match the installed Three r187 GLTFLoader + physical shader scalar
    /// projection; textures (if any) remain separate source operands.
    pub fn dielectric_from_gltf(
        props: Option<&m2m_scene::GltfMaterialProperties>,
    ) -> Result<[f32; 4], RendererError> {
        let (rgb, factor) = Self::dielectric_operands(props)?;
        Ok([
            (rgb[0].min(1.) * factor) as f32,
            (rgb[1].min(1.) * factor) as f32,
            (rgb[2].min(1.) * factor) as f32,
            factor as f32,
        ])
    }

    /// Keep HDR color factors unclamped until the sampled sRGB color has
    /// been linearized and multiplied. Scalar-only paths keep their exact
    /// previous F0/F90 result and never require this extra GPU projection.
    pub fn dielectric_source_from_gltf(
        props: Option<&m2m_scene::GltfMaterialProperties>,
    ) -> Result<[f32; 4], RendererError> {
        let (rgb, factor) = Self::dielectric_operands(props)?;
        let result = [rgb[0] as f32, rgb[1] as f32, rgb[2] as f32, factor as f32];
        if result.iter().any(|v| !v.is_finite()) {
            return Err(RendererError::InvalidScene(
                "Specular texture: unclamped dielectric operands exceed GPU f32 range".into(),
            ));
        }
        Ok(result)
    }

    fn dielectric_operands(
        props: Option<&m2m_scene::GltfMaterialProperties>,
    ) -> Result<([f64; 3], f64), RendererError> {
        let ior = props.and_then(|p| p.ior).unwrap_or(1.5);
        let specular = props.and_then(|p| p.specular.as_ref());
        let factor = specular.and_then(|p| p.factor).unwrap_or(1.);
        let rgb = specular.and_then(|p| p.color_factor).unwrap_or([1.; 3]);
        if !ior.is_finite()
            || !(ior == 0. || ior >= 1.)
            || !factor.is_finite()
            || !(0. ..=1.).contains(&factor)
            || rgb.iter().any(|v| !v.is_finite() || *v < 0.)
        {
            return Err(RendererError::InvalidScene(
                "Invalid glTF dielectric factors".into(),
            ));
        }
        // Three GLTFLoader maps the glTF IOR=0 special case to 1000.
        let ior = if ior == 0. { 1000. } else { ior };
        let reflectance = ((ior - 1.) / (ior + 1.)).powi(2);
        Ok((rgb.map(|c| reflectance * c), factor))
    }
}
/// Additional proven opaque FBX diffuse layer; base_color_texture owns bottom.
/// `coverage` marks a layer whose image carries a proven straight-alpha
/// varying-coverage proof (FBX-LAYERED-ALPHA-SOURCE-ORACLE bounded subset):
/// the renderer then uses sampled coverage * authored opacity in source-over
/// modes {0,4} only. False for the entire opaque family (exact behavior).
#[derive(Debug, Clone)]
pub struct OpaqueLayer {
    pub mode: i32,
    pub opacity: f32,
    pub texture: MaterialTexture,
    pub coverage: bool,
}
/// Qualified legacy MeshPhongMaterial source values and texture roles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhongMaterial {
    /// Lambert uses the shared legacy texture roles but no direct specular BRDF.
    pub lambert: bool,
    pub specular: [f32; 3],
    pub shininess: f32,
    pub emissive: [f32; 3],
    pub bump_scale: f32,
}
#[derive(Debug, Clone)]
pub struct Material {
    pub phong: Option<PhongMaterial>,
    /// Mutually exclusive with glTF PBR. Extra layers use secondary UV slots in
    /// order, with the seventh extra UV using the otherwise unused tangent XY
    /// lane. All samples are decoded sRGB with an opaque coverage proof.
    pub opaque_layers: Vec<OpaqueLayer>,
    pub base_color_factor: [f32; 4],
    pub base_color_texture: Option<MaterialTexture>,
    /// Metallic-roughness, normal, occlusion, emissive, specular strength,
    /// specular color, in this order.
    pub pbr_maps: [Option<MaterialTexture>; 6],
    /// None is an explicitly legacy/non-glTF diffuse material.
    pub pbr: Option<PbrMaterial>,
    /// glTF `material.doubleSided`; back faces use the inverted normal.
    pub double_sided: bool,
}

#[derive(Debug, Clone)]
pub struct GlbNode {
    pub name: String,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub children: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
struct Local {
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Linear,
    Step,
}

#[derive(Debug, Clone)]
pub struct ChannelTrack<T> {
    pub times: Vec<f32>,
    pub values: Vec<T>,
    pub interpolation: Interpolation,
}

#[derive(Debug, Clone)]
pub struct NodeTrack {
    pub rotations: Option<ChannelTrack<[f32; 4]>>,
    pub translations: Option<ChannelTrack<[f32; 3]>>,
    pub scales: Option<ChannelTrack<[f32; 3]>>,
}

#[derive(Debug, Clone)]
pub struct Animation {
    pub tracks: HashMap<String, NodeTrack>,
    pub duration: f32,
}

/// Exact per-primitive material and index interval, retained for multi-draw.
#[derive(Debug, Clone)]
pub struct MaterialPart {
    pub indices: std::ops::Range<usize>,
    pub material: Material,
}
#[derive(Debug, Clone)]
pub struct SkinnedRig {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// Number of source mesh primitives merged into the buffers above.
    pub primitive_count: usize,
    pub mesh_count: usize,
    pub material: Material,
    pub material_parts: Vec<MaterialPart>,
    pub joint_names: Vec<String>,
    pub joint_nodes: Vec<usize>,
    pub inverse_bind: Vec<Mat4>,
    pub nodes: Vec<GlbNode>,
    pub animation: Option<Animation>,
}

/// Bounded desktop-only source texture allowance: one full 8K map plus
/// other maps up to 96 Mi pixels total. Low-level/managed codec defaults
/// remain unchanged. The source bytes and authored dimensions are retained.
pub const DESKTOP_IMAGE_PIXEL_LIMIT: usize = 96 * 1024 * 1024;
const MAX_DESKTOP_RGBA_BYTES: usize = 8192 * 8192 * 4;

fn validate_display_image_budget(glb: &Glb) -> Result<(), RendererError> {
    let Some(images) = glb.json().get("images").and_then(Value::as_array) else {
        return Ok(());
    };
    let mut total = 0usize;
    for (i, image) in images.iter().enumerate() {
        let mime = match image.get("mimeType").and_then(Value::as_str) {
            Some("image/png") => m2m_scene::ImageMime::Png,
            Some("image/jpeg") => m2m_scene::ImageMime::Jpeg,
            _ => {
                return Err(RendererError::InvalidScene(format!(
                    "Image {i}: unsupported embedded MIME"
                )))
            }
        };
        let view = image
            .get("bufferView")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| RendererError::InvalidScene(format!("Image {i}: not embedded")))?;
        let [w, h] =
            m2m_glb_scene::encoded_image_dimensions(read_buffer_view_bytes(glb, view)?, mime)
                .ok_or_else(|| {
                    RendererError::InvalidScene(format!("Image {i}: invalid dimensions"))
                })?;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(RendererError::InvalidScene(format!(
                "Image {i}: {w}×{h} exceeds native 8192 edge limit"
            )));
        }
        total = total
            .checked_add(w as usize * h as usize)
            .filter(|n| *n <= DESKTOP_IMAGE_PIXEL_LIMIT)
            .ok_or_else(|| {
                RendererError::InvalidScene(format!(
                    "Image {i}: aggregate desktop texture pixel budget exceeded"
                ))
            })?;
    }
    Ok(())
}

/// The native display framebuffer and base-color texture are RGBA8. Decode
/// authored 16-bit PNG samples safely and explicitly quantize to nearest
/// display code, rather than silently dropping the low byte. The original
/// encoded image stays untouched in the authoritative source/export scene.
/// The shared exact RGBA8 codec keeps its own strict 16-bit refusal.
fn decode_png16_display(
    bytes: &[u8],
    sampler: MaterialSampler,
) -> Result<MaterialTexture, RendererError> {
    let fail = |s: &str| RendererError::InvalidScene(s.into());
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits {
            bytes: 64 * 1024 * 1024,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder
        .read_info()
        .map_err(|e| RendererError::InvalidScene(format!("16-bit PNG header: {e}")))?;
    let w = reader.info().width;
    let h = reader.info().height;
    if reader.info().bit_depth != png::BitDepth::Sixteen
        || reader.info().animation_control.is_some()
        || w == 0
        || h == 0
        || w > 8192
        || h > 8192
    {
        return Err(fail("Unsupported 16-bit PNG display source"));
    }
    let n = (w as usize)
        .checked_mul(h as usize)
        .and_then(|v| v.checked_mul(4))
        .filter(|n| *n <= 32 * 1024 * 1024)
        .ok_or_else(|| fail("16-bit PNG display extent"))?;
    let size = reader.output_buffer_size();
    if size == 0 || size > 64 * 1024 * 1024 {
        return Err(fail("16-bit PNG decode budget"));
    }
    let mut raw = vec![0; size];
    let frame = reader
        .next_frame(&mut raw)
        .map_err(|e| RendererError::InvalidScene(format!("16-bit PNG decode: {e}")))?;
    let c = frame.color_type.samples();
    if frame.bit_depth != png::BitDepth::Sixteen
        || frame.width != w
        || frame.height != h
        || frame.buffer_size() != n / 4 * c * 2
        || frame.buffer_size() != size
    {
        return Err(fail("16-bit PNG decoded shape mismatch"));
    }
    reader
        .finish()
        .map_err(|e| RendererError::InvalidScene(format!("16-bit PNG finish: {e}")))?;
    if reader.info().animation_control.is_some() || reader.info().frame_control.is_some() {
        return Err(fail("Animated PNG unsupported in native display"));
    }
    let quantize = |b: &[u8]| ((u32::from(u16::from_be_bytes([b[0], b[1]])) + 128) / 257) as u8;
    let mut rgba = Vec::with_capacity(n);
    for p in raw.chunks_exact(c * 2) {
        let px = match frame.color_type {
            png::ColorType::Grayscale => [
                quantize(&p[0..2]),
                quantize(&p[0..2]),
                quantize(&p[0..2]),
                255,
            ],
            png::ColorType::GrayscaleAlpha => [
                quantize(&p[0..2]),
                quantize(&p[0..2]),
                quantize(&p[0..2]),
                quantize(&p[2..4]),
            ],
            png::ColorType::Rgb => [
                quantize(&p[0..2]),
                quantize(&p[2..4]),
                quantize(&p[4..6]),
                255,
            ],
            png::ColorType::Rgba => [
                quantize(&p[0..2]),
                quantize(&p[2..4]),
                quantize(&p[4..6]),
                quantize(&p[6..8]),
            ],
            _ => return Err(fail("Invalid 16-bit PNG color layout")),
        };
        rgba.extend(px);
    }
    Ok(MaterialTexture {
        width: w,
        height: h,
        rgba,
        sampler,
    })
}

pub fn decode_material_image(
    mime: &str,
    bytes: &[u8],
    sampler: MaterialSampler,
) -> Result<MaterialTexture, RendererError> {
    // Use the canonical checked source-image codec; PNG and JPEG have the
    // same bounded RGBA8 contract and no external path lookup.
    let mime = match mime {
        "image/png" => m2m_scene::ImageMime::Png,
        "image/jpeg" => m2m_scene::ImageMime::Jpeg,
        _ => {
            return Err(RendererError::InvalidScene(
                "Unsupported embedded base-color image MIME".into(),
            ));
        }
    };
    let dimensions = m2m_glb_scene::encoded_image_dimensions(bytes, mime)
        .ok_or_else(|| RendererError::InvalidScene("Invalid embedded image dimensions".into()))?;
    if mime == m2m_scene::ImageMime::Png && bytes.get(24) == Some(&16) {
        return decode_png16_display(bytes, sampler);
    }
    let image = m2m_scene::Image {
        name: "base color".into(),
        mime,
        encoded: bytes.to_vec(),
        sha256: None,
        dimensions: Some(dimensions),
    };
    let decoded = m2m_scene_render_plan::image::decode_contained_image(
        m2m_scene::ImageId::new(0),
        &image,
        &m2m_scene_render_plan::image::DecodeLimits {
            per_image_rgba_bytes: MAX_DESKTOP_RGBA_BYTES,
            // The one-image decoder separately enforces this aggregate cap.
            aggregate_rgba_bytes: MAX_DESKTOP_RGBA_BYTES,
            ..Default::default()
        },
    )
    .map_err(|e| RendererError::InvalidScene(format!("Decode base-color image: {e:?}")))?;
    Ok(MaterialTexture {
        width: dimensions[0],
        height: dimensions[1],
        rgba: decoded.into_rgba(),
        sampler,
    })
}

/// Explicit display-only decoder selection. Full source parsing/export remains
/// independent of this provider. Hosts can use a native scaled image decoder
/// for oversized inputs without materializing the full decoded raster.
pub type PreviewTextureDecoder =
    fn(&str, &[u8], MaterialSampler, bool) -> Result<MaterialTexture, RendererError>;
pub fn decode_interactive_texture(
    mime: &str,
    bytes: &[u8],
    sampler: MaterialSampler,
    srgb: bool,
) -> Result<MaterialTexture, RendererError> {
    Ok(bounded_display_mip(
        decode_material_image(mime, bytes, sampler)?,
        srgb,
        DESKTOP_PREVIEW_TEXTURE_EDGE,
    ))
}

fn decode_texture_info(
    glb: &Glb,
    info: Option<&Value>,
    srgb: bool,
    decoder: PreviewTextureDecoder,
) -> Result<Option<MaterialTexture>, RendererError> {
    if info.is_some_and(|v| v.get("index").and_then(Value::as_u64).is_none()) {
        return Err(RendererError::InvalidScene(
            "Invalid material texture index".into(),
        ));
    }
    Ok(
        match info
            .and_then(|value| value.get("index"))
            .and_then(Value::as_u64)
        {
            Some(texture_index) => {
                let texture = glb
                    .json()
                    .get("textures")
                    .and_then(|textures| textures.get(texture_index as usize))
                    .ok_or_else(|| {
                        RendererError::InvalidScene("missing base color texture".to_owned())
                    })?;
                let image_index =
                    texture
                        .get("source")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            RendererError::InvalidScene(
                                "texture has no core image source".to_owned(),
                            )
                        })? as usize;
                let image = glb
                    .json()
                    .get("images")
                    .and_then(|images| images.get(image_index))
                    .ok_or_else(|| {
                        RendererError::InvalidScene("missing base color image".to_owned())
                    })?;
                let mime = image
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        RendererError::InvalidScene("Embedded texture MIME missing".into())
                    })?;
                let view_index =
                    image
                        .get("bufferView")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            RendererError::InvalidScene("Base color image is not embedded".into())
                        })? as usize;
                let sampler = if let Some(index) = texture.get("sampler") {
                    let i = index.as_u64().ok_or_else(|| {
                        RendererError::InvalidScene("Invalid texture sampler index".into())
                    })? as usize;
                    Some(
                        glb.json()
                            .get("samplers")
                            .and_then(|v| v.get(i))
                            .ok_or_else(|| {
                                RendererError::InvalidScene("Missing texture sampler".into())
                            })?,
                    )
                } else {
                    None
                };
                Some(decoder(
                    mime,
                    read_buffer_view_bytes(glb, view_index)?,
                    MaterialSampler::from_gltf(sampler)?,
                    srgb,
                )?)
            }
            None => None,
        },
    )
}

fn pbr_texture_infos(material: Option<&Value>) -> [Option<&Value>; 6] {
    let specular = material
        .and_then(|m| m.get("extensions"))
        .and_then(|e| e.get("KHR_materials_specular"));
    [
        material
            .and_then(|m| m.get("pbrMetallicRoughness"))
            .and_then(|v| v.get("metallicRoughnessTexture")),
        material.and_then(|m| m.get("normalTexture")),
        material.and_then(|m| m.get("occlusionTexture")),
        material.and_then(|m| m.get("emissiveTexture")),
        specular.and_then(|m| m.get("specularTexture")),
        specular.and_then(|m| m.get("specularColorTexture")),
    ]
}

fn parse_material(
    glb: &Glb,
    primitive: &Value,
    decoder: PreviewTextureDecoder,
) -> Result<Material, RendererError> {
    let material = primitive
        .get("material")
        .and_then(Value::as_u64)
        .and_then(|index| glb.json().get("materials")?.get(index as usize));
    let pbr = material.and_then(|value| value.get("pbrMetallicRoughness"));
    let base_color_factor = pbr
        .and_then(|value| value.get("baseColorFactor"))
        .and_then(Value::as_array)
        .map(|values| array_f32_4(values))
        .transpose()?
        .unwrap_or([1.0; 4]);
    let double_sided = material
        .and_then(|value| value.get("doubleSided"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let base_color_texture = decode_texture_info(
        glb,
        pbr.and_then(|m| m.get("baseColorTexture")),
        true,
        decoder,
    )?;
    let mut pbr_maps = [None, None, None, None, None, None];
    for (slot, info) in pbr_texture_infos(material).into_iter().enumerate() {
        pbr_maps[slot] = decode_texture_info(glb, info, slot == 3 || slot == 5, decoder)?;
    }
    let unit = |v: Option<&Value>, default: f64, field: &str| -> Result<f32, RendererError> {
        let v = match v {
            None => default,
            Some(v) => v
                .as_f64()
                .ok_or_else(|| RendererError::InvalidScene(format!("Invalid {field}")))?,
        };
        if !v.is_finite() || !(0. ..=1.).contains(&v) {
            return Err(RendererError::InvalidScene(format!("Invalid {field}")));
        }
        Ok(v as f32)
    };
    let metallic = unit(
        pbr.and_then(|m| m.get("metallicFactor")),
        1.,
        "metallicFactor",
    )?;
    let roughness = unit(
        pbr.and_then(|m| m.get("roughnessFactor")),
        1.,
        "roughnessFactor",
    )?;
    let emissive = match material.and_then(|m| m.get("emissiveFactor")) {
        None => [0.; 3],
        Some(v) => {
            let a = v
                .as_array()
                .filter(|a| a.len() == 3)
                .ok_or_else(|| RendererError::InvalidScene("Invalid emissiveFactor".into()))?;
            [
                unit(a.first(), 0., "emissiveFactor")?,
                unit(a.get(1), 0., "emissiveFactor")?,
                unit(a.get(2), 0., "emissiveFactor")?,
            ]
        }
    };
    let alpha = match material
        .and_then(|m| m.get("alphaMode"))
        .and_then(Value::as_str)
        .unwrap_or("OPAQUE")
    {
        "OPAQUE" => m2m_scene::AlphaMode::Opaque,
        "MASK" => m2m_scene::AlphaMode::Mask {
            cutoff: f64::from(unit(
                material.and_then(|m| m.get("alphaCutoff")),
                0.5,
                "alphaCutoff",
            )?),
        },
        "BLEND" => m2m_scene::AlphaMode::Blend,
        _ => return Err(RendererError::InvalidScene("Invalid alphaMode".into())),
    };
    let unlit = material
        .and_then(|m| m.get("extensions"))
        .and_then(|e| e.get("KHR_materials_unlit"))
        .is_some();
    let texture_count = glb
        .json()
        .get("textures")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let (dielectric, bindings) = m2m_glb_scene::project_gltf_dielectric(material, texture_count)
        .map_err(|e| RendererError::InvalidScene(e.to_string()))?;
    let source_specular_maps = [
        bindings
            .iter()
            .any(|b| b.role == m2m_scene::TextureRole::SpecularStrength),
        bindings
            .iter()
            .any(|b| b.role == m2m_scene::TextureRole::SpecularColor),
    ];
    if source_specular_maps != [pbr_maps[4].is_some(), pbr_maps[5].is_some()] {
        return Err(RendererError::InvalidScene(
            "Source specular binding inventory mismatch".into(),
        ));
    }
    let dielectric_source = if source_specular_maps.iter().any(|v| *v) {
        PbrMaterial::dielectric_source_from_gltf(Some(&dielectric))?
    } else {
        [0.; 4]
    };
    Ok(Material {
        opaque_layers: vec![],
        phong: None,
        base_color_factor,
        base_color_texture,
        pbr_maps,
        pbr: Some(PbrMaterial {
            dielectric_specular: PbrMaterial::dielectric_from_gltf(Some(&dielectric))?,
            dielectric_source,
            source_specular_maps,
            clearcoat: PbrMaterial::scalar_clearcoat_from_gltf(Some(&dielectric), &bindings)?,
            metallic,
            roughness,
            emissive,
            alpha,
            unlit,
            weight_heat_preview: false,
            weight_index_preview: false,
            normal_scale: material
                .and_then(|m| m.get("normalTexture"))
                .and_then(|v| v.get("scale"))
                .map_or(Ok(1.), |v| {
                    v.as_f64()
                        .filter(|v| v.is_finite() && (*v as f32).is_finite())
                        .map(|v| v as f32)
                        .ok_or_else(|| RendererError::InvalidScene("Invalid normal scale".into()))
                })?,
            occlusion_strength: unit(
                material
                    .and_then(|m| m.get("occlusionTexture"))
                    .and_then(|v| v.get("strength")),
                1.,
                "occlusion strength",
            )?,
        }),
        double_sided,
    })
}

fn parse_nodes(glb: &Glb) -> Result<Vec<GlbNode>, RendererError> {
    let values = glb
        .json()
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| RendererError::InvalidScene("GLB has no nodes".to_owned()))?;
    let mut nodes = Vec::with_capacity(values.len());
    for value in values {
        let translation = value
            .get("translation")
            .and_then(Value::as_array)
            .map(|array| array_f32(array, 3))
            .transpose()?
            .unwrap_or([0.0, 0.0, 0.0]);
        let rotation = value
            .get("rotation")
            .and_then(Value::as_array)
            .map(|array| array_f32_4(array))
            .transpose()?
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let scale = value
            .get("scale")
            .and_then(Value::as_array)
            .map(|array| array_f32(array, 3))
            .transpose()?
            .unwrap_or([1.0, 1.0, 1.0]);
        let children = value
            .get("children")
            .and_then(Value::as_array)
            .map(|array| {
                array
                    .iter()
                    .filter_map(Value::as_u64)
                    .map(|v| v as usize)
                    .collect()
            })
            .unwrap_or_default();
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        nodes.push(GlbNode {
            name,
            translation,
            rotation,
            scale,
            children,
        });
    }
    Ok(nodes)
}

fn array_f32(array: &[Value], expected: usize) -> Result<[f32; 3], RendererError> {
    if array.len() != expected {
        return Err(RendererError::InvalidScene(
            "unexpected vector length".to_owned(),
        ));
    }
    let mut out = [0.0; 3];
    for (index, value) in array.iter().enumerate() {
        out[index] = value
            .as_f64()
            .ok_or_else(|| RendererError::InvalidScene("non-numeric vector".to_owned()))?
            as f32;
    }
    Ok(out)
}

fn array_f32_4(array: &[Value]) -> Result<[f32; 4], RendererError> {
    if array.len() != 4 {
        return Err(RendererError::InvalidScene(
            "unexpected quaternion length".to_owned(),
        ));
    }
    let mut out = [0.0; 4];
    for (index, value) in array.iter().enumerate() {
        out[index] = value
            .as_f64()
            .ok_or_else(|| RendererError::InvalidScene("non-numeric quaternion".to_owned()))?
            as f32;
    }
    Ok(out)
}

fn parse_animation(glb: &Glb) -> Result<Option<Animation>, RendererError> {
    let animations = match glb.json().get("animations").and_then(Value::as_array) {
        Some(animations) if !animations.is_empty() => animations,
        _ => return Ok(None),
    };
    let nodes = parse_nodes(glb)?;
    let animation = &animations[0];
    let channels = animation
        .get("channels")
        .and_then(Value::as_array)
        .ok_or_else(|| RendererError::InvalidScene("animation has no channels".to_owned()))?;
    let samplers = animation
        .get("samplers")
        .and_then(Value::as_array)
        .ok_or_else(|| RendererError::InvalidScene("animation has no samplers".to_owned()))?;

    let mut tracks: HashMap<String, NodeTrack> = HashMap::new();
    let mut duration = 0.0_f32;
    for channel in channels {
        let node_index = channel
            .get("target")
            .and_then(|target| target.get("node"))
            .and_then(Value::as_u64)
            .ok_or_else(|| RendererError::InvalidScene("channel without node".to_owned()))?
            as usize;
        let path = channel
            .get("target")
            .and_then(|target| target.get("path"))
            .and_then(Value::as_str)
            .ok_or_else(|| RendererError::InvalidScene("channel without path".to_owned()))?;
        let sampler_index = channel
            .get("sampler")
            .and_then(Value::as_u64)
            .ok_or_else(|| RendererError::InvalidScene("channel without sampler".to_owned()))?
            as usize;
        let sampler = samplers.get(sampler_index).ok_or_else(|| {
            RendererError::InvalidScene("animation sampler out of range".to_owned())
        })?;
        let interpolation = sampler
            .get("interpolation")
            .and_then(Value::as_str)
            .unwrap_or("LINEAR");
        let interpolation = match interpolation {
            "LINEAR" => Interpolation::Linear,
            "STEP" => Interpolation::Step,
            "CUBICSPLINE" => {
                return Err(RendererError::InvalidScene(
                    "CUBICSPLINE animation interpolation is unsupported".to_owned(),
                ));
            }
            other => {
                return Err(RendererError::InvalidScene(format!(
                    "unsupported interpolation {other}"
                )));
            }
        };
        let input_index = sampler
            .get("input")
            .and_then(Value::as_u64)
            .ok_or_else(|| RendererError::InvalidScene("sampler without input".to_owned()))?
            as usize;
        let output_index = sampler
            .get("output")
            .and_then(Value::as_u64)
            .ok_or_else(|| RendererError::InvalidScene("sampler without output".to_owned()))?
            as usize;
        let times_accessor = read_accessor(glb, input_index)?;
        let times: Vec<f32> = match &times_accessor {
            Accessor::Float(values) => values.clone(),
            _ => {
                return Err(RendererError::InvalidScene(
                    "animation times not float".to_owned(),
                ));
            }
        };
        if times.is_empty() || times.len() > crate::scene::MAX_VERTICES {
            return Err(RendererError::InvalidScene(
                "invalid animation times".to_owned(),
            ));
        }
        duration = duration.max(times[times.len() - 1]);
        let output = read_accessor(glb, output_index)?;
        let name = nodes
            .get(node_index)
            .map(|node| node.name.clone())
            .unwrap_or_default();
        let track = tracks.entry(name).or_insert(NodeTrack {
            rotations: None,
            translations: None,
            scales: None,
        });
        match path {
            "rotation" => {
                let values = (0..times.len())
                    .map(|index| output.float4(index))
                    .collect::<Result<Vec<_>, _>>()?;
                track.rotations = Some(ChannelTrack {
                    times,
                    values,
                    interpolation,
                });
            }
            "translation" => {
                let values = (0..times.len())
                    .map(|index| output.float3(index))
                    .collect::<Result<Vec<_>, _>>()?;
                track.translations = Some(ChannelTrack {
                    times,
                    values,
                    interpolation,
                });
            }
            "scale" => {
                let values = (0..times.len())
                    .map(|index| output.float3(index))
                    .collect::<Result<Vec<_>, _>>()?;
                track.scales = Some(ChannelTrack {
                    times,
                    values,
                    interpolation,
                });
            }
            _ => {
                return Err(RendererError::InvalidScene(
                    "unsupported animation path".to_owned(),
                ));
            }
        }
    }
    Ok(Some(Animation { tracks, duration }))
}

fn source_indexed_pose_tracks(
    clip: &m2m_scene::AnimationClip,
) -> Result<HashMap<usize, NodeTrack>, RendererError> {
    fn convert<const N: usize>(
        t: &m2m_scene::Track<N>,
    ) -> Result<ChannelTrack<[f32; N]>, RendererError> {
        let interpolation = match t.interpolation {
            m2m_scene::Interpolation::Linear => Interpolation::Linear,
            m2m_scene::Interpolation::Step => Interpolation::Step,
            m2m_scene::Interpolation::CubicSpline => {
                return Err(RendererError::InvalidScene(
                    "Cubic source bone channel is not qualified for indexed GPU playback".into(),
                ))
            }
        };
        let times = t.keys.iter().map(|k| k.time as f32).collect::<Vec<_>>();
        let values = t
            .keys
            .iter()
            .map(|k| k.value.map(|v| v as f32))
            .collect::<Vec<_>>();
        if times.is_empty()
            || times.iter().any(|v| !v.is_finite())
            || times.windows(2).any(|p| p[0] >= p[1])
            || values.iter().flatten().any(|v| !v.is_finite())
        {
            return Err(RendererError::InvalidScene(
                "Animated source pose key Float32 extent/collision".into(),
            ));
        }
        Ok(ChannelTrack {
            times,
            values,
            interpolation,
        })
    }
    let mut tracks = HashMap::new();
    for ch in &clip.channels {
        if matches!(ch.values, m2m_scene::ChannelValue::MorphWeights(_)) {
            continue;
        }
        let n = tracks.entry(ch.node.index()).or_insert(NodeTrack {
            rotations: None,
            translations: None,
            scales: None,
        });
        match &ch.values {
            m2m_scene::ChannelValue::Rotation(t) => n.rotations = Some(convert(t)?),
            m2m_scene::ChannelValue::Translation(t) => n.translations = Some(convert(t)?),
            m2m_scene::ChannelValue::Scale(t) => n.scales = Some(convert(t)?),
            m2m_scene::ChannelValue::MorphWeights(_) => unreachable!(),
        }
    }
    Ok(tracks)
}

fn sample_channel<T>(
    channel: &ChannelTrack<T>,
    time: f32,
    interpolate: impl Fn(T, T, f32) -> T,
) -> T
where
    T: Copy,
{
    let (index, factor) = match channel.interpolation {
        Interpolation::Linear => track_index(&channel.times, time),
        Interpolation::Step => (step_index(&channel.times, time), 0.0),
    };
    if factor == 0.0 {
        return channel.values[index];
    }
    interpolate(
        channel.values[index],
        channel.values[(index + 1).min(channel.values.len() - 1)],
        factor,
    )
}

fn step_index(times: &[f32], time: f32) -> usize {
    if time <= times[0] {
        return 0;
    }
    times
        .iter()
        .rposition(|key_time| *key_time <= time)
        .unwrap_or(0)
        .min(times.len() - 1)
}

/*
 * CUBICSPLINE is rejected above until glTF Hermite tangents are represented in
 * ChannelTrack; silently linearly interpolating its middle key values is not
 * an acceptable approximation for native playback.
 */

fn normalized_quaternion(value: [f32; 4]) -> [f32; 4] {
    let length =
        (value[0] * value[0] + value[1] * value[1] + value[2] * value[2] + value[3] * value[3])
            .sqrt();
    if length <= f32::EPSILON {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [
        value[0] / length,
        value[1] / length,
        value[2] / length,
        value[3] / length,
    ]
}

fn slerp(a: [f32; 4], b: [f32; 4], factor: f32) -> [f32; 4] {
    let a = normalized_quaternion(a);
    let b = normalized_quaternion(b);
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let b = if dot < 0.0 {
        dot = -dot;
        [-b[0], -b[1], -b[2], -b[3]]
    } else {
        b
    };
    if dot > 0.9995 {
        let out = [
            a[0] + (b[0] - a[0]) * factor,
            a[1] + (b[1] - a[1]) * factor,
            a[2] + (b[2] - a[2]) * factor,
            a[3] + (b[3] - a[3]) * factor,
        ];
        return normalized_quaternion(out);
    }
    let theta = dot.acos();
    let sin_theta = theta.sin();
    let left = ((1.0 - factor) * theta).sin() / sin_theta;
    let right = (factor * theta).sin() / sin_theta;
    let mut out = [
        a[0] * left + b[0] * right,
        a[1] * left + b[1] * right,
        a[2] * left + b[2] * right,
        a[3] * left + b[3] * right,
    ];
    out = normalized_quaternion(out);
    out
}

fn lerp3(a: [f32; 3], b: [f32; 3], factor: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * factor,
        a[1] + (b[1] - a[1]) * factor,
        a[2] + (b[2] - a[2]) * factor,
    ]
}

fn track_index(times: &[f32], time: f32) -> (usize, f32) {
    if times.len() <= 1 {
        return (0, 0.0);
    }
    if time <= times[0] {
        return (0, 0.0);
    }
    let last = times.len() - 1;
    if time >= times[last] {
        return (last - 1, 1.0);
    }
    let mut low = 0;
    let mut high = last;
    while low + 1 < high {
        let middle = (low + high) / 2;
        if times[middle] <= time {
            low = middle;
        } else {
            high = middle;
        }
    }
    let span = (times[high] - times[low]).max(f32::EPSILON);
    (low, ((time - times[low]) / span).clamp(0.0, 1.0))
}

fn local_at(node: &GlbNode, track: Option<&NodeTrack>, time: f32) -> Local {
    let Some(track) = track else {
        return Local {
            translation: node.translation,
            rotation: node.rotation,
            scale: node.scale,
        };
    };
    let translation = match &track.translations {
        Some(channel) => sample_channel(channel, time, lerp3),
        None => node.translation,
    };
    let rotation = match &track.rotations {
        Some(channel) => sample_channel(channel, time, slerp),
        None => node.rotation,
    };
    let scale = match &track.scales {
        Some(channel) => sample_channel(channel, time, lerp3),
        None => node.scale,
    };
    Local {
        translation,
        rotation,
        scale,
    }
}

fn global_matrices(nodes: &[GlbNode], overrides: &HashMap<usize, Local>) -> Vec<Mat4> {
    let mut out = vec![Mat4::identity(); nodes.len()];
    let mut is_child = vec![false; nodes.len()];
    for node in nodes {
        for &child in &node.children {
            if child < is_child.len() {
                is_child[child] = true;
            }
        }
    }
    fn visit(
        index: usize,
        parent: Mat4,
        nodes: &[GlbNode],
        overrides: &HashMap<usize, Local>,
        out: &mut [Mat4],
        visiting: &mut [bool],
    ) {
        if visiting[index] {
            return;
        }
        visiting[index] = true;
        let local = overrides.get(&index).copied().unwrap_or(Local {
            translation: nodes[index].translation,
            rotation: nodes[index].rotation,
            scale: nodes[index].scale,
        });
        let global = parent.multiply(Mat4::from_trs(
            local.translation,
            local.rotation,
            local.scale,
        ));
        out[index] = global;
        for &child in &nodes[index].children {
            if child < nodes.len() {
                visit(child, global, nodes, overrides, out, visiting);
            }
        }
        visiting[index] = false;
    }
    let mut visiting = vec![false; nodes.len()];
    for (index, child) in is_child.iter().enumerate() {
        if !*child {
            visit(
                index,
                Mat4::identity(),
                nodes,
                overrides,
                &mut out,
                &mut visiting,
            );
        }
    }
    out
}

fn read_texture_uvs(
    glb: &Glb,
    attributes: &Value,
    info: Option<&Value>,
    vertex_count: usize,
) -> Result<Vec<[f32; 2]>, RendererError> {
    let mut uv_set = 0u64;
    let mut offset = [0f64; 2];
    let mut scale = [1f64; 2];
    let mut rotation = 0f64;
    if let Some(tex) = info {
        if let Some(v) = tex.get("texCoord") {
            uv_set = v
                .as_u64()
                .ok_or_else(|| RendererError::InvalidScene("Invalid texture coord set".into()))?;
        }
        if let Some(ext) = tex
            .get("extensions")
            .and_then(|v| v.get("KHR_texture_transform"))
        {
            if let Some(v) = ext.get("texCoord") {
                uv_set = v.as_u64().ok_or_else(|| {
                    RendererError::InvalidScene("Invalid texture transform coord set".into())
                })?;
            }
            if let Some(v) = ext.get("offset") {
                offset = serde_json::from_value(v.clone())
                    .map_err(|_| RendererError::InvalidScene("Invalid texture offset".into()))?;
            }
            if let Some(v) = ext.get("scale") {
                scale = serde_json::from_value(v.clone())
                    .map_err(|_| RendererError::InvalidScene("Invalid texture scale".into()))?;
            }
            if let Some(v) = ext.get("rotation") {
                rotation = v.as_f64().ok_or_else(|| {
                    RendererError::InvalidScene("Invalid texture rotation".into())
                })?;
            }
        }
    }
    if uv_set > u16::MAX as u64
        || offset
            .iter()
            .chain(scale.iter())
            .chain([&rotation])
            .any(|v| !v.is_finite())
    {
        return Err(RendererError::InvalidScene(
            "Unsupported base texture UV transform".into(),
        ));
    }
    let semantic = format!("TEXCOORD_{uv_set}");
    let mut tex_coords = match attributes.get(&semantic) {
        Some(value) => {
            let index = value
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(|| {
                    RendererError::InvalidScene(format!("Invalid {semantic} accessor reference"))
                })?;
            read_core_texture_uv_accessor(glb, index, vertex_count, &semantic)?
        }
        None if info.is_some() => {
            return Err(RendererError::InvalidScene(format!(
                "Texture requires {semantic}"
            )))
        }
        None => vec![[0.; 2]; vertex_count],
    };
    let (sin, cos) = rotation.sin_cos();
    let transform_uv = |uv: [f32; 2]| -> Result<[f32; 2], RendererError> {
        let x = f64::from(uv[0]) * scale[0];
        let y = f64::from(uv[1]) * scale[1];
        let result = [
            (offset[0] + cos * x - sin * y) as f32,
            (offset[1] + sin * x + cos * y) as f32,
        ];
        if result.iter().any(|v| !v.is_finite()) {
            return Err(RendererError::InvalidScene(
                "Nonfinite base texture UV".into(),
            ));
        }
        Ok(result)
    };
    for uv in &mut tex_coords {
        *uv = transform_uv(*uv)?;
    }
    Ok(tex_coords)
}

/// Core glTF TEXCOORD_n accepts FLOAT or normalized unsigned BYTE/SHORT.
/// Validate semantic shape/count before conversion; integer values are source
/// UVs, not raw floats. Keep transform and sampler selection outside this helper.
fn read_core_texture_uv_accessor(
    glb: &Glb,
    index: usize,
    vertex_count: usize,
    semantic: &str,
) -> Result<Vec<[f32; 2]>, RendererError> {
    let invalid = |reason: &str| RendererError::InvalidScene(format!("{semantic}: {reason}"));
    let a = glb
        .json()
        .get("accessors")
        .and_then(|v| v.get(index))
        .ok_or_else(|| invalid("missing accessor"))?;
    if a.get("type").and_then(Value::as_str) != Some("VEC2") {
        return Err(invalid("requires VEC2 accessor"));
    }
    let count = a
        .get("count")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok());
    if count != Some(vertex_count) {
        return Err(invalid("accessor count differs from POSITION"));
    }
    let normalized = match a.get("normalized") {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| invalid("invalid normalized flag"))?,
    };
    let component = a.get("componentType").and_then(Value::as_u64);
    if !matches!(
        (component, normalized),
        (Some(5126), false) | (Some(5121 | 5123), true)
    ) {
        return Err(invalid("requires FLOAT or normalized unsigned BYTE/SHORT"));
    }
    let accessor = read_accessor(glb, index)?;
    if vertex_count.checked_mul(2) != Some(accessor.len()) {
        return Err(invalid("decoded row count differs from POSITION"));
    }
    match (component, accessor) {
        (Some(5126), Accessor::Float(values)) => Ok(values.as_chunks::<2>().0.to_vec()),
        (Some(5121), Accessor::U8(values)) => Ok(values
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[u, v]| [f32::from(*u) / 255., f32::from(*v) / 255.])
            .collect()),
        (Some(5123), Accessor::U16(values)) => Ok(values
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[u, v]| [f32::from(*u) / 65535., f32::from(*v) / 65535.])
            .collect()),
        _ => Err(invalid(
            "decoded component representation differs from metadata",
        )),
    }
}

/// The legacy vertex/shader interface has exactly four influence lanes.
/// Do not silently drop any source JOINTS_n/WEIGHTS_n beyond set zero, even
/// when the extra sets happen to contain only zero-valued weights.
fn validate_fixed_skin_influences(attributes: &Value) -> Result<(), RendererError> {
    let rows = attributes.as_object().ok_or_else(|| {
        RendererError::InvalidScene("primitive attributes must be an object".into())
    })?;
    if let Some(name) = rows.keys().find(|name| {
        (name.starts_with("JOINTS_") && name.as_str() != "JOINTS_0")
            || (name.starts_with("WEIGHTS_") && name.as_str() != "WEIGHTS_0")
    }) {
        return Err(RendererError::InvalidScene(format!("Unsupported skin influence set {name}: native renderer supports only JOINTS_0/WEIGHTS_0 (four influences); additional sets cannot be truncated")));
    }
    Ok(())
}

/// Validate the WEIGHTS_0 storage domain before reading rows. Preserve float
/// values and normalize permitted unsigned components exactly once, without
/// renormalizing the four influences or changing downstream validation.
fn read_skin_weights(
    glb: &Glb,
    index: usize,
    vertex_count: usize,
) -> Result<Accessor, RendererError> {
    let bad = |message: &str| RendererError::InvalidScene(format!("WEIGHTS_0: {message}"));
    let meta = glb
        .json()
        .get("accessors")
        .and_then(|rows| rows.get(index))
        .ok_or_else(|| bad("missing accessor"))?;
    if meta.get("type").and_then(Value::as_str) != Some("VEC4")
        || meta.get("count").and_then(Value::as_u64) != Some(vertex_count as u64)
    {
        return Err(bad("expected VEC4 with POSITION vertex count"));
    }
    let normalized = match meta.get("normalized") {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| bad("normalized must be boolean"))?,
    };
    let component = meta.get("componentType").and_then(Value::as_u64);
    if !matches!(
        (component, normalized),
        (Some(5126), false) | (Some(5121 | 5123), true)
    ) {
        return Err(bad(
            "expected FLOAT or normalized UNSIGNED_BYTE/UNSIGNED_SHORT",
        ));
    }
    let weights = read_accessor(glb, index)?;
    if !matches!(
        (component, &weights),
        (Some(5126), Accessor::Float(_))
            | (Some(5121), Accessor::U8(_))
            | (Some(5123), Accessor::U16(_))
    ) || vertex_count.checked_mul(4) != Some(weights.len())
    {
        return Err(bad("decoded component or row extent mismatch"));
    }
    Ok(weights)
}

/// Read one skinned triangle-list, strip or fan into local vertex/index buffers.
fn parse_primitive(
    glb: &Glb,
    primitive: &Value,
    require_tex_coords: bool,
) -> Result<(Vec<Vertex>, Vec<u32>), RendererError> {
    let topology = validate_triangle_mode(primitive)?;
    let attributes = primitive
        .get("attributes")
        .ok_or_else(|| RendererError::InvalidScene("primitive has no attributes".to_owned()))?;
    validate_fixed_skin_influences(attributes)?;
    let accessor_index = |name: &str| -> Result<usize, RendererError> {
        attributes
            .get(name)
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .ok_or_else(|| RendererError::InvalidScene(format!("missing {name}")))
    };
    let positions = read_accessor(glb, accessor_index("POSITION")?)?;
    let normals = read_accessor(glb, accessor_index("NORMAL")?)?;
    let joints = read_accessor(glb, accessor_index("JOINTS_0")?)?;
    let tangents = attributes
        .get("TANGENT")
        .and_then(Value::as_u64)
        .map(|i| read_accessor(glb, i as usize))
        .transpose()?;
    let colors = attributes
        .get("COLOR_0")
        .and_then(Value::as_u64)
        .map(|index| read_accessor(glb, index as usize))
        .transpose()?;
    let color_components = attributes
        .get("COLOR_0")
        .and_then(Value::as_u64)
        .map(|index| {
            glb.json()
                .get("accessors")
                .and_then(|accessors| accessors.get(index as usize))
                .and_then(|accessor| accessor.get("type"))
                .and_then(Value::as_str)
                .map(|kind| match kind {
                    "VEC3" => Ok(3),
                    "VEC4" => Ok(4),
                    _ => Err(RendererError::InvalidScene(
                        "COLOR_0 must be VEC3 or VEC4".to_owned(),
                    )),
                })
                .unwrap_or_else(|| {
                    Err(RendererError::InvalidScene(
                        "COLOR_0 accessor has no type".to_owned(),
                    ))
                })
        })
        .transpose()?
        .unwrap_or(4);
    let indices_accessor = primitive
        .get("indices")
        .map(|v| {
            let index = v
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(|| RendererError::InvalidScene("invalid indices accessor".into()))?;
            Ok::<_, RendererError>(read_accessor(glb, index)?)
        })
        .transpose()?;
    let vertex_count = match &positions {
        Accessor::Float(values) => values.len() / 3,
        _ => {
            return Err(RendererError::InvalidScene(
                "positions not float".to_owned(),
            ));
        }
    };
    if vertex_count == 0 || vertex_count > crate::scene::MAX_VERTICES {
        return Err(RendererError::InvalidScene(
            "invalid vertex count".to_owned(),
        ));
    }
    let weights = read_skin_weights(glb, accessor_index("WEIGHTS_0")?, vertex_count)?;
    let material = primitive
        .get("material")
        .and_then(Value::as_u64)
        .and_then(|i| glb.json().get("materials")?.get(i as usize));
    let base_info = material
        .and_then(|m| m.get("pbrMetallicRoughness"))
        .and_then(|m| m.get("baseColorTexture"));
    if require_tex_coords && base_info.is_none() {
        return Err(RendererError::InvalidScene(
            "Missing base texture coordinates".into(),
        ));
    }
    let base_uv = read_texture_uvs(glb, attributes, base_info, vertex_count)?;
    let mut map_uv = std::array::from_fn::<_, 6, _>(|_| Vec::new());
    for (slot, info) in pbr_texture_infos(material).into_iter().enumerate() {
        map_uv[slot] = if info.is_some() {
            read_texture_uvs(glb, attributes, info, vertex_count)?
        } else {
            vec![[0.; 2]; vertex_count]
        };
    }
    let mut vertices = Vec::with_capacity(vertex_count);
    for index in 0..vertex_count {
        vertices.push(Vertex {
            position: positions.float3(index)?,
            normal: normals.float3(index)?,
            joints: joints.u16_4(index)?,
            // Domain/arity/count checked above; the shared accessor converts
            // normalized unsigned integers and leaves float values intact.
            weights: weights.color(index, 4)?,
            tex_coord: base_uv[index],
            pbr_uv: std::array::from_fn(|slot| map_uv[slot][index]),
            tangent: match &tangents {
                None => [0.; 4],
                Some(a) => {
                    let t = a.float4(index)?;
                    if !t.iter().all(|v| v.is_finite())
                        || (t[3] != 1. && t[3] != -1.)
                        || t[..3].iter().map(|x| x * x).sum::<f32>() < 1e-12
                    {
                        return Err(RendererError::InvalidScene(
                            "Invalid authored tangent or handedness".into(),
                        ));
                    }
                    t
                }
            },

            color: colors.as_ref().map_or(Ok([1.0; 4]), |accessor| {
                accessor.color(index, color_components)
            })?,
        });
    }
    let count = indices_accessor
        .as_ref()
        .map_or(vertex_count, Accessor::len);
    topology
        .expanded_len(count, crate::scene::MAX_INDICES)
        .map_err(|e| RendererError::InvalidScene(e.to_string()))?;
    let mut indices = Vec::with_capacity(count);
    for index in 0..count {
        indices.push(match &indices_accessor {
            Some(a) => a.index(index)?,
            None => u32::try_from(index)
                .map_err(|_| RendererError::InvalidScene("vertex index overflow".into()))?,
        });
    }
    if indices.iter().any(|index| *index as usize >= vertex_count) {
        return Err(RendererError::InvalidScene(
            "primitive index out of vertex range".to_owned(),
        ));
    }
    let indices = topology
        .expand(indices, crate::scene::MAX_INDICES)
        .map_err(|e| RendererError::InvalidScene(e.to_string()))?;
    Ok((vertices, indices))
}

fn validate_triangle_mode(
    primitive: &Value,
) -> Result<m2m_glb_scene::TriangleTopology, RendererError> {
    let mode = match primitive.get("mode") {
        None => 4,
        Some(v) => v
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| RendererError::InvalidScene("invalid primitive mode".into()))?,
    };
    m2m_glb_scene::TriangleTopology::try_from(mode)
        .map_err(|e| RendererError::InvalidScene(e.to_string()))
}

fn validate_identity_mesh_transform(value: &Value, node: &GlbNode) -> Result<(), RendererError> {
    let translation_is_identity = node.translation.iter().all(|value| value.abs() <= 1e-6);
    let rotation_is_identity = node.rotation[..3].iter().all(|value| value.abs() <= 1e-6)
        && (node.rotation[3].abs() - 1.0).abs() <= 1e-6;
    let scale_is_identity = node.scale.iter().all(|value| (*value - 1.0).abs() <= 1e-6);
    if !translation_is_identity || !rotation_is_identity || !scale_is_identity {
        return Err(RendererError::InvalidScene(format!(
            "mesh node '{}' has a non-identity transform",
            node.name
        )));
    }

    if let Some(matrix) = value.get("matrix") {
        let values = matrix.as_array().ok_or_else(|| {
            RendererError::InvalidScene("mesh node matrix must be an array".to_owned())
        })?;
        if values.len() != 16 {
            return Err(RendererError::InvalidScene(
                "mesh node matrix must contain 16 values".to_owned(),
            ));
        }
        for (index, value) in values.iter().enumerate() {
            let actual = value.as_f64().ok_or_else(|| {
                RendererError::InvalidScene("mesh node matrix must be numeric".to_owned())
            })? as f32;
            let expected = if matches!(index, 0 | 5 | 10 | 15) {
                1.0
            } else {
                0.0
            };
            if !actual.is_finite() || (actual - expected).abs() > 1e-6 {
                return Err(RendererError::InvalidScene(format!(
                    "mesh node '{}' has a non-identity transform matrix",
                    node.name
                )));
            }
        }
    }
    Ok(())
}

fn node_parent_map(node_values: &[Value]) -> Result<Vec<Option<usize>>, RendererError> {
    let mut parents = vec![None; node_values.len()];
    for (parent, value) in node_values.iter().enumerate() {
        let Some(children) = value.get("children") else {
            continue;
        };
        let children = children.as_array().ok_or_else(|| {
            RendererError::InvalidScene("node children must be an array".to_owned())
        })?;
        for child in children {
            let child = child
                .as_u64()
                .ok_or_else(|| RendererError::InvalidScene("invalid child node".to_owned()))?
                as usize;
            let parent_slot = parents.get_mut(child).ok_or_else(|| {
                RendererError::InvalidScene("child node index out of range".to_owned())
            })?;
            if parent_slot.replace(parent).is_some() {
                return Err(RendererError::InvalidScene(
                    "node has multiple parents".to_owned(),
                ));
            }
        }
    }
    Ok(parents)
}

fn validate_mesh_transform_path(
    node_index: usize,
    node_values: &[Value],
    nodes: &[GlbNode],
    parents: &[Option<usize>],
) -> Result<(), RendererError> {
    let mut cursor = Some(node_index);
    let mut visited = HashSet::new();
    while let Some(index) = cursor {
        if !visited.insert(index) {
            return Err(RendererError::InvalidScene(
                "mesh node hierarchy contains a cycle".to_owned(),
            ));
        }
        let value = node_values.get(index).ok_or_else(|| {
            RendererError::InvalidScene("mesh node index out of range".to_owned())
        })?;
        let node = nodes.get(index).ok_or_else(|| {
            RendererError::InvalidScene("mesh node index out of range".to_owned())
        })?;
        validate_identity_mesh_transform(value, node)?;
        cursor = *parents.get(index).ok_or_else(|| {
            RendererError::InvalidScene("mesh node index out of range".to_owned())
        })?;
    }
    Ok(())
}

// A strictly shared positive uniform armature scale is already represented in
// each joint's world matrix. glTF's mesh-world * inverse(mesh-world) cancels
// in the skin equation; the native shader directly evaluates world joint *
// inverse bind. Do not apply the root scale again. Other transformed mesh
// paths still fail closed.
fn validate_uniform_skin_ancestor(
    mesh: usize,
    skin: usize,
    glb: &Glb,
    values: &[Value],
    nodes: &[GlbNode],
    parents: &[Option<usize>],
) -> Result<(), RendererError> {
    let joints = glb
        .json()
        .get("skins")
        .and_then(|v| v.get(skin))
        .and_then(|v| v.get("joints"))
        .and_then(Value::as_array)
        .ok_or_else(|| RendererError::InvalidScene("missing scaled skin joints".into()))?;
    let mut at = Some(mesh);
    let mut visited = HashSet::new();
    while let Some(i) = at {
        if !visited.insert(i) {
            return Err(RendererError::InvalidScene(
                "scaled mesh hierarchy cycle".into(),
            ));
        }
        let node = nodes
            .get(i)
            .ok_or_else(|| RendererError::InvalidScene("scaled node index".into()))?;
        let value = &values[i];
        if validate_identity_mesh_transform(value, node).is_err() {
            let k = node.scale[0];
            let allowed = i != mesh
                && value.get("matrix").is_none()
                && k.is_finite()
                && k > 0.0
                && node.scale.iter().all(|v| (*v - k).abs() <= 1e-6)
                && node.translation.iter().all(|v| v.abs() <= 1e-6)
                && node.rotation[..3].iter().all(|v| v.abs() <= 1e-6)
                && (node.rotation[3].abs() - 1.).abs() <= 1e-6;
            if !allowed
                || joints.is_empty()
                || !joints.iter().all(|joint| {
                    let mut ancestor = joint.as_u64().and_then(|v| usize::try_from(v).ok());
                    let mut seen = HashSet::new();
                    while let Some(n) = ancestor {
                        if n == i {
                            return true;
                        }
                        if !seen.insert(n) {
                            return false;
                        }
                        ancestor = parents.get(n).copied().flatten();
                    }
                    false
                })
            {
                return Err(RendererError::InvalidScene(
                    "unsupported transformed mesh/skin ancestry".into(),
                ));
            }
        }
        at = parents.get(i).copied().flatten();
    }
    Ok(())
}

#[cfg(test)]
fn validate_shared_skin_material(primitives: &[(&Value, usize)]) -> Result<usize, RendererError> {
    let (first_primitive, expected_skin) = primitives
        .first()
        .copied()
        .ok_or_else(|| RendererError::InvalidScene("rig has no mesh primitive".to_owned()))?;
    let material_index = |primitive: &Value| {
        primitive
            .get("material")
            .and_then(Value::as_u64)
            .map(|index| index as usize)
    };
    let expected_material = material_index(first_primitive);
    if primitives.iter().any(|(primitive, skin)| {
        material_index(primitive) != expected_material || *skin != expected_skin
    }) {
        return Err(RendererError::InvalidScene(
            "rig primitives must share one skin and material".to_owned(),
        ));
    }
    Ok(expected_skin)
}

/// A distinct rigid mesh attachment is already encoded in every inverse-bind
/// matrix, so joint-world * inverse-bind places the vertex in world space.
/// Admit only an independently validated actual bind relationship, not an
/// arbitrary matrix path. Joint and ancestor TRS must remain representable by
/// the existing pose engine; matrices confined to the mesh path cancel.
fn validate_rigid_mesh_bind(
    model_bytes: &[u8],
    mesh_node: usize,
    values: &[Value],
    parents: &[Option<usize>],
) -> Result<(), RendererError> {
    use m2m_scene::{Affine64, BindEvidence, NodeId};
    let bad = || RendererError::InvalidScene("unsupported transformed mesh/skin ancestry".into());
    let scene = m2m_glb_scene::decode(model_bytes, &Default::default()).map_err(|_| bad())?;
    let id = NodeId::new(u32::try_from(mesh_node).map_err(|_| bad())?);
    let source = scene.scene();
    let instance = source
        .nodes
        .get(mesh_node)
        .and_then(|n| n.instance.as_ref())
        .ok_or_else(bad)?;
    let binding = source
        .bindings
        .get(instance.binding.ok_or_else(bad)?.index())
        .ok_or_else(bad)?;
    let skin = source.skins.get(binding.skin.index()).ok_or_else(bad)?;
    if !matches!(binding.evidence, BindEvidence::SkinInverseBindPalette) {
        return Err(bad());
    }
    let palette = skin.inverse_bind_palette.as_ref().ok_or_else(bad)?;
    let mesh_world = scene.geometry_world(id).ok_or_else(bad)?;
    let rigid = |a: Affine64| {
        let v = [&a.0[0..3], &a.0[3..6], &a.0[6..9]];
        for i in 0..3 {
            for j in 0..3 {
                let d = v[i].iter().zip(v[j]).map(|(x, y)| x * y).sum::<f64>();
                if (d - if i == j { 1. } else { 0. }).abs() > 2e-6 {
                    return false;
                }
            }
        }
        let m = a.0;
        let det = m[0] * (m[4] * m[8] - m[7] * m[5]) - m[3] * (m[1] * m[8] - m[7] * m[2])
            + m[6] * (m[1] * m[5] - m[4] * m[2]);
        (det - 1.).abs() < 2e-6
    };
    if !rigid(mesh_world) || palette.len() != skin.joints.len() || skin.joints.is_empty() {
        return Err(bad());
    }
    for (&joint, &inverse) in skin.joints.iter().zip(palette) {
        let world = scene.world(joint).ok_or_else(bad)?;
        if !rigid(world) || world.compose(inverse).max_abs_difference(mesh_world) > 2e-5 {
            return Err(bad());
        }
        let mut cursor = Some(joint.index());
        let mut seen = HashSet::new();
        while let Some(i) = cursor {
            if !seen.insert(i) || values.get(i).ok_or_else(bad)?.get("matrix").is_some() {
                return Err(bad());
            }
            cursor = *parents.get(i).ok_or_else(bad)?;
        }
    }
    Ok(())
}
/// Constant authored morph defaults in a skinned GLB are evaluated on the
/// immutable model load, before skinning. The source GLB remains the export
/// authority; GPU main/shadow see the same pre-skin vertices. Dynamic morph
/// animation remains refused rather than silently ignored.
fn apply_constant_morphs(
    scene: &m2m_scene::ValidatedScene,
    node: m2m_scene::NodeId,
    primitive: m2m_scene::PrimitiveId,
    vertices: &mut [Vertex],
) -> Result<(), RendererError> {
    let bad = |s: &str| RendererError::InvalidScene(s.into());
    let p = &scene.scene().primitives[primitive.index()];
    let weights = scene.morph_weights(node).map_err(|e| bad(&e.to_string()))?;
    if p.positions.len() != vertices.len() {
        return Err(bad("Native morph source vertex extent"));
    }
    let Some(weights) = weights else {
        return Ok(());
    };
    if weights.len() != p.morph_targets.len() {
        return Err(bad("Native morph slot extent"));
    }
    if !weights.iter().any(|w| *w != 0.) {
        return Ok(());
    }
    let mut corner_for_point = vec![None; vertices.len()];
    for (corner, &cp) in p.corner_to_position.iter().enumerate() {
        let v = corner_for_point
            .get_mut(cp as usize)
            .ok_or_else(|| bad("Native morph point index"))?;
        if v.is_none() {
            *v = Some(corner);
        }
    }
    let checked = |v: [f64; 3]| {
        let v = v.map(|v| v as f32);
        if v.iter().all(|v| v.is_finite()) {
            Ok(v)
        } else {
            Err(bad("Native morph Float32 overflow"))
        }
    };
    for (i, v) in vertices.iter_mut().enumerate() {
        if v.position.map(f64::from) != p.positions[i] {
            return Err(bad("Native morph source vertex identity"));
        }
        let c =
            corner_for_point[i].ok_or_else(|| bad("Native morph vertex lacks source corner"))?;
        let source = m2m_scene::evaluate_morph_deltas(
            p.positions[i],
            weights
                .iter()
                .zip(&p.morph_targets)
                .map(|(&w, t)| (w, t.position_deltas.as_ref().map(|d| d[i]))),
        )
        .ok_or_else(|| bad("Nonfinite native morph position"))?;
        v.position = checked(source)?;
        let direction = |base: [f32; 3], tangent: bool| -> Result<[f32; 3], RendererError> {
            let rows = |t: &m2m_scene::MorphTarget| {
                if tangent {
                    t.corner_tangent_deltas.as_ref().map(|d| d[c])
                } else {
                    t.corner_normal_deltas.as_ref().map(|d| d[c])
                }
            };
            if !weights
                .iter()
                .zip(&p.morph_targets)
                .any(|(&w, t)| w != 0. && rows(t).is_some_and(|r| r != [0.; 3]))
            {
                return Ok(base);
            }
            let v = m2m_scene::evaluate_morph_deltas(
                base.map(f64::from),
                weights
                    .iter()
                    .zip(&p.morph_targets)
                    .map(|(&w, t)| (w, rows(t))),
            )
            .ok_or_else(|| bad("Nonfinite native morph direction"))?;
            let l = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            if !l.is_finite() || l < 1e-14 {
                return Err(bad("Degenerate native morph direction"));
            }
            checked(v.map(|v| v / l))
        };
        v.normal = direction(v.normal, false)?;
        if v.tangent[3] != 0. {
            let [x, y, z, w] = v.tangent;
            let [x, y, z] = direction([x, y, z], true)?;
            v.tangent = [x, y, z, w];
        }
    }
    Ok(())
}
impl SkinnedRig {
    /// Load a rig mesh and, optionally, a separate animation GLB.
    pub fn load(model_path: &Path, animation_path: Option<&Path>) -> Result<Self, RendererError> {
        let model_bytes = std::fs::read(model_path)
            .map_err(|error| RendererError::InvalidScene(format!("read rig: {error}")))?;
        let animation_bytes = animation_path
            .map(|path| {
                std::fs::read(path).map_err(|error| {
                    RendererError::InvalidScene(format!("read animation: {error}"))
                })
            })
            .transpose()?;
        Self::load_bytes(&model_bytes, animation_bytes.as_deref())
    }
    /// In-memory source identity: caller may hash these exact bytes before
    /// selecting a qualified display correction. Never reopen paths.
    pub fn load_bytes(
        model_bytes: &[u8],
        animation_bytes: Option<&[u8]>,
    ) -> Result<Self, RendererError> {
        Self::load_bytes_impl(
            model_bytes,
            animation_bytes,
            None,
            decode_interactive_texture,
        )
    }
    pub fn load_bytes_with_preview_decoder(
        model_bytes: &[u8],
        decoder: PreviewTextureDecoder,
    ) -> Result<Self, RendererError> {
        Self::load_bytes_impl(model_bytes, None, None, decoder)
    }
    pub fn load_animated_morph_bytes(
        model_bytes: &[u8],
    ) -> Result<crate::morph_gpu::AnimatedMorphRig, RendererError> {
        let source = m2m_glb_scene::decode(model_bytes, &Default::default()).map_err(|e| {
            RendererError::InvalidScene(format!("Native animated morph source: {e}"))
        })?;
        let [clip] = source.scene().clips.as_slice() else {
            return Err(RendererError::InvalidScene(
                "Dynamic morph renderer requires one selected source clip".into(),
            ));
        };
        let channels = clip
            .channels
            .iter()
            .filter(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
            .collect::<Vec<_>>();
        let [channel] = channels.as_slice() else {
            return Err(RendererError::InvalidScene(
                "Dynamic renderer requires one animated source mesh channel".into(),
            ));
        };
        let pose_tracks = source_indexed_pose_tracks(clip)?;
        let node = channel.node;
        let instance = source.scene().nodes[node.index()]
            .instance
            .as_ref()
            .ok_or_else(|| {
                RendererError::InvalidScene("Missing animated morph mesh attachment".into())
            })?;
        if instance.binding.is_none() || source.scene().meshes.len() != 1 {
            return Err(RendererError::InvalidScene(
                "Dynamic morph renderer requires one ordinary skinned source mesh".into(),
            ));
        }
        let slots = source.scene().meshes[instance.mesh.index()]
            .morph_slots
            .len();
        if slots == 0 || slots > crate::morph_gpu::MAX_SLOTS {
            return Err(RendererError::InvalidScene(
                "Animated morph slot budget".into(),
            ));
        }
        let mut rows = Vec::new();
        let rig = Self::load_bytes_impl(
            model_bytes,
            None,
            Some((&source, node, &mut rows)),
            decode_interactive_texture,
        )?;
        let rows = crate::morph_gpu::MorphRows::new(slots, rows, rig.vertices.len())?;
        Ok(crate::morph_gpu::AnimatedMorphRig {
            rig,
            rows,
            source,
            node,
            pose_tracks,
        })
    }
    fn load_bytes_impl(
        model_bytes: &[u8],
        animation_bytes: Option<&[u8]>,
        mut dynamic: Option<(
            &m2m_scene::ValidatedScene,
            m2m_scene::NodeId,
            &mut Vec<crate::morph_gpu::Delta>,
        )>,
        decoder: PreviewTextureDecoder,
    ) -> Result<Self, RendererError> {
        let model = parse_glb(model_bytes)?;
        validate_display_image_budget(&model)?;
        let nodes = parse_nodes(&model)?;
        // All skinned primitives are merged into one vertex/index buffer so
        // the existing single-draw GPU pipeline renders the whole rig. The
        // vendored Fish rig (asset `shark`) is the only multi-primitive case.
        let meshes = model
            .json()
            .get("meshes")
            .and_then(Value::as_array)
            .ok_or_else(|| RendererError::InvalidScene("rig has no meshes".to_owned()))?;
        let node_values = model
            .json()
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| RendererError::InvalidScene("rig has no nodes".to_owned()))?;
        let parents = node_parent_map(node_values)?;
        let mut mesh_skins: HashMap<usize, usize> = HashMap::new();
        let mut mesh_nodes: HashMap<usize, usize> = HashMap::new();
        for (node_index, value) in node_values.iter().enumerate() {
            let Some(mesh_value) = value.get("mesh") else {
                continue;
            };
            let mesh_index = mesh_value.as_u64().ok_or_else(|| {
                RendererError::InvalidScene("mesh node has an invalid mesh index".to_owned())
            })? as usize;
            if mesh_index >= meshes.len() {
                return Err(RendererError::InvalidScene(
                    "mesh node index out of range".to_owned(),
                ));
            }
            let skin_index =
                value.get("skin").and_then(Value::as_u64).ok_or_else(|| {
                    RendererError::InvalidScene("mesh node has no skin".to_owned())
                })? as usize;
            if validate_mesh_transform_path(node_index, node_values, &nodes, &parents).is_err()
                && validate_uniform_skin_ancestor(
                    node_index,
                    skin_index,
                    &model,
                    node_values,
                    &nodes,
                    &parents,
                )
                .is_err()
            {
                validate_rigid_mesh_bind(model_bytes, node_index, node_values, &parents)?;
            }
            mesh_nodes.insert(mesh_index, node_index);
            if mesh_skins.insert(mesh_index, skin_index).is_some() {
                return Err(RendererError::InvalidScene(
                    "instanced mesh nodes are not supported".to_owned(),
                ));
            }
        }
        // A genuine all-zero default is exactly the existing base mesh path;
        // don't revalidate unrelated legacy material extensions just to add
        // zero. The first nonzero/default malformed row enters the strict
        // canonical decoder. Animated morphs are never silently dropped.
        let active = |v: &Value| {
            v.get("weights").is_some_and(|w| {
                w.as_array()
                    .is_none_or(|rows| rows.iter().any(|v| v.as_f64() != Some(0.)))
            })
        };
        let has_active_morph = meshes.iter().any(active) || node_values.iter().any(active);
        let has_animated_morph = model.json()["animations"].as_array().is_some_and(|clips| {
            clips.iter().any(|clip| {
                clip["channels"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|ch| ch["target"]["path"] == "weights"))
            })
        });
        if has_animated_morph && dynamic.is_none() {
            return Err(RendererError::InvalidScene(
                "Animated morph weights need the dynamic native morph renderer".into(),
            ));
        }
        let canonical_morph = if has_active_morph && dynamic.is_none() {
            Some(
                m2m_glb_scene::decode(model_bytes, &Default::default()).map_err(|e| {
                    RendererError::InvalidScene(format!("Native morph source: {e}"))
                })?,
            )
        } else {
            None
        };
        let mut primitives: Vec<(&Value, usize, usize, usize)> = Vec::new();
        for (mesh_index, mesh) in meshes.iter().enumerate() {
            let Some(skin_index) = mesh_skins.get(&mesh_index).copied() else {
                continue;
            };
            let primitive_values = mesh
                .get("primitives")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    RendererError::InvalidScene(format!("mesh {mesh_index} has no primitives"))
                })?;
            for (p_index, primitive) in primitive_values.iter().enumerate() {
                validate_triangle_mode(primitive)?;
                primitives.push((primitive, skin_index, mesh_index, p_index));
            }
        }
        let (first_primitive, expected_skin, _, _) = primitives
            .first()
            .copied()
            .ok_or_else(|| RendererError::InvalidScene("rig has no mesh primitive".into()))?;
        if primitives
            .iter()
            .any(|(_, skin, _, _)| *skin != expected_skin)
        {
            return Err(RendererError::InvalidScene(
                "rig primitives must share one skin".into(),
            ));
        }
        let material = parse_material(&model, first_primitive, decoder)?;
        let material_id = |p: &Value| p.get("material").and_then(Value::as_u64);
        let multi_material = primitives
            .iter()
            .any(|(p, _, _, _)| material_id(p) != material_id(first_primitive));
        // Retain distinct actual material resources; do not flatten texture or
        // vertex color into an approximation. Single-material assets retain
        // the original fast path and exact vertex order.
        let mut material_parts: Vec<MaterialPart> = Vec::new();
        if multi_material && primitives.len() > 256 {
            return Err(RendererError::InvalidScene(
                "too many material primitives".into(),
            ));
        }
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for (primitive, _, mesh_index, p_index) in &primitives {
            let part_material = if multi_material {
                parse_material(&model, primitive, decoder)?
            } else {
                material.clone()
            };
            let (mut part_vertices, mut part_indices) = parse_primitive(
                &model,
                primitive,
                part_material.base_color_texture.is_some(),
            )?;
            if let Some((source, node, rows)) = dynamic.as_mut() {
                if mesh_nodes[mesh_index] != node.index() {
                    return Err(RendererError::InvalidScene(
                        "Animated morph mesh identity mismatch".into(),
                    ));
                }
                let mesh = &source.scene().meshes[*mesh_index];
                let p = &source.scene().primitives[mesh.primitives[*p_index].index()];
                if p.positions.len() != part_vertices.len() {
                    return Err(RendererError::InvalidScene(
                        "Animated morph vertex identity".into(),
                    ));
                }
                let mut corners = vec![None; part_vertices.len()];
                for (corner, &cp) in p.corner_to_position.iter().enumerate() {
                    let v = corners.get_mut(cp as usize).ok_or_else(|| {
                        RendererError::InvalidScene("Animated morph corner source".into())
                    })?;
                    if v.is_none() {
                        *v = Some(corner);
                    }
                }
                let extra = part_vertices
                    .len()
                    .checked_mul(p.morph_targets.len())
                    .and_then(|n| n.checked_add(rows.len()))
                    .filter(|n| *n <= 4_000_000)
                    .ok_or_else(|| {
                        RendererError::InvalidScene("Animated morph source row budget".into())
                    })?;
                rows.reserve(extra - rows.len());
                for (i, v) in part_vertices.iter().enumerate() {
                    if v.position.map(f64::from) != p.positions[i] {
                        return Err(RendererError::InvalidScene(
                            "Animated morph vertex order".into(),
                        ));
                    }
                    let c = corners[i].ok_or_else(|| {
                        RendererError::InvalidScene("Animated morph orphan source vertex".into())
                    })?;
                    for target in &p.morph_targets {
                        let position = target
                            .position_deltas
                            .as_ref()
                            .map_or([0.; 3], |d| d[i])
                            .map(|v| v as f32);
                        let normal = target
                            .corner_normal_deltas
                            .as_ref()
                            .map_or([0.; 3], |d| d[c])
                            .map(|v| v as f32);
                        let tangent = target
                            .corner_tangent_deltas
                            .as_ref()
                            .map_or([0.; 3], |d| d[c])
                            .map(|v| v as f32);
                        rows.push(crate::morph_gpu::Delta {
                            position,
                            normal,
                            tangent,
                        });
                    }
                }
            }
            if let Some(canonical) = &canonical_morph {
                let mesh = canonical.scene().meshes.get(*mesh_index).ok_or_else(|| {
                    RendererError::InvalidScene("Native morph mesh identity".into())
                })?;
                if !mesh.morph_slots.is_empty() {
                    let p = *mesh.primitives.get(*p_index).ok_or_else(|| {
                        RendererError::InvalidScene("Native morph primitive identity".into())
                    })?;
                    let node = m2m_scene::NodeId::new(mesh_nodes[mesh_index] as u32);
                    apply_constant_morphs(canonical, node, p, &mut part_vertices)?;
                }
            }
            if multi_material {
                let start = indices.len();
                let end = start.checked_add(part_indices.len()).ok_or_else(|| {
                    RendererError::InvalidScene("material index range overflow".into())
                })?;
                material_parts.push(MaterialPart {
                    indices: start..end,
                    material: part_material,
                });
            }
            let base = u32::try_from(vertices.len()).map_err(|_| {
                RendererError::InvalidScene("vertex index exceeds u32 range".to_owned())
            })?;
            for index in &mut part_indices {
                *index = index.checked_add(base).ok_or_else(|| {
                    RendererError::InvalidScene("merged index overflow".to_owned())
                })?;
            }
            let vertex_total = vertices.len().checked_add(part_vertices.len());
            let index_total = indices.len().checked_add(part_indices.len());
            match (vertex_total, index_total) {
                (Some(vertex_total), Some(index_total))
                    if vertex_total <= crate::scene::MAX_VERTICES
                        && index_total <= crate::scene::MAX_INDICES =>
                {
                    vertices.extend(part_vertices);
                    indices.extend(part_indices);
                }
                _ => {
                    return Err(RendererError::InvalidScene(
                        "merged rig geometry exceeds bounds".to_owned(),
                    ));
                }
            }
        }
        if vertices.is_empty() || indices.is_empty() {
            return Err(RendererError::InvalidScene(
                "rig has no usable geometry".to_owned(),
            ));
        }

        let skin = model
            .json()
            .get("skins")
            .and_then(Value::as_array)
            .and_then(|skins| skins.get(expected_skin))
            .ok_or_else(|| {
                RendererError::InvalidScene("rig references a missing skin".to_owned())
            })?;
        let joint_nodes: Vec<usize> = skin
            .get("joints")
            .and_then(Value::as_array)
            .map(|array| {
                array
                    .iter()
                    .filter_map(Value::as_u64)
                    .map(|value| value as usize)
                    .collect()
            })
            .ok_or_else(|| RendererError::InvalidScene("skin has no joints".to_owned()))?;
        if joint_nodes.is_empty() || joint_nodes.len() > crate::scene::MAX_BONES {
            return Err(RendererError::InvalidScene(
                "invalid joint count".to_owned(),
            ));
        }
        let inverse_bind_accessor = read_accessor(
            &model,
            skin.get("inverseBindMatrices")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    RendererError::InvalidScene("missing inverseBindMatrices".to_owned())
                })? as usize,
        )?;
        let mut inverse_bind = Vec::with_capacity(joint_nodes.len());
        for index in 0..joint_nodes.len() {
            inverse_bind.push(Mat4::from_array(inverse_bind_accessor.mat4(index)?));
        }
        let joint_names: Vec<String> = joint_nodes
            .iter()
            .map(|index| {
                nodes
                    .get(*index)
                    .map(|node| node.name.clone())
                    .unwrap_or_default()
            })
            .collect();

        let animation = match animation_bytes {
            Some(bytes) => parse_animation(&parse_glb(bytes)?)?,
            None => None,
        };

        Ok(Self {
            vertices,
            indices,
            primitive_count: primitives.len(),
            mesh_count: mesh_skins.len(),
            material,
            material_parts,
            joint_names,
            joint_nodes,
            inverse_bind,
            nodes,
            animation,
        })
    }

    /// Decode only immutable clip channels; the native viewport retains the
    /// loaded model, material resources and fitted camera during clip changes.
    pub fn animation_from_bytes(bytes: &[u8]) -> Result<Option<Animation>, RendererError> {
        parse_animation(&parse_glb(bytes)?)
    }

    pub fn joint_count(&self) -> usize {
        self.joint_names.len()
    }

    pub fn duration(&self) -> f32 {
        self.animation
            .as_ref()
            .map(|animation| animation.duration)
            .unwrap_or(0.0)
    }

    /// Sample every authored TRS by exact source node index, including helper
    /// ancestors; duplicate display names have no effect on pose identity.
    pub(crate) fn indexed_skin_matrices(
        &self,
        tracks: &HashMap<usize, NodeTrack>,
        time: f32,
    ) -> Result<Vec<[f32; 16]>, RendererError> {
        let mut overrides = HashMap::with_capacity(tracks.len());
        for (&node, track) in tracks {
            let original = self.nodes.get(node).ok_or_else(|| {
                RendererError::InvalidScene("Animated source node identity".into())
            })?;
            overrides.insert(node, local_at(original, Some(track), time));
        }
        let globals = global_matrices(&self.nodes, &overrides);
        self.joint_nodes
            .iter()
            .zip(&self.inverse_bind)
            .map(|(&id, bind)| {
                let global = globals.get(id).ok_or_else(|| {
                    RendererError::InvalidScene("Animated source joint identity".into())
                })?;
                let result = global.multiply(*bind).to_array();
                if result.iter().any(|v| !v.is_finite()) {
                    return Err(RendererError::InvalidScene(
                        "Animated source pose Float32 overflow".into(),
                    ));
                }
                Ok(result)
            })
            .collect()
    }
    /// Skinning matrices in the order expected by `JOINTS_0`.
    pub fn skin_matrices(&self, time_seconds: f32) -> Vec<[f32; 16]> {
        let mut overrides = HashMap::new();
        if let Some(animation) = &self.animation {
            for (index, name) in self.joint_names.iter().enumerate() {
                if name.is_empty() {
                    continue;
                }
                if let Some(track) = animation.tracks.get(name) {
                    if let Some(node_index) = self.nodes.iter().position(|node| &node.name == name)
                    {
                        overrides.insert(
                            node_index,
                            local_at(&self.nodes[node_index], Some(track), time_seconds),
                        );
                    }
                }
                let _ = index;
            }
        }
        let globals = global_matrices(&self.nodes, &overrides);
        let mut out = Vec::with_capacity(self.joint_names.len());
        for (joint, &node_index) in self.joint_nodes.iter().enumerate() {
            if node_index >= globals.len() || joint >= self.inverse_bind.len() {
                return vec![Mat4::identity().to_array(); self.joint_names.len()];
            }
            let global = globals[node_index];
            out.push(global.multiply(self.inverse_bind[joint]).to_array());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bounded_interactive_mips_match_full_chain_for_odd_and_even_maps() {
        for (width, height) in [(8, 8), (9, 5), (1, 9), (7, 1), (2, 2)] {
            let rgba = (0..width * height * 4)
                .map(|i| (i * 37 + 13) as u8)
                .collect();
            let texture = MaterialTexture {
                width,
                height,
                rgba,
                sampler: MaterialSampler::default(),
            };
            for srgb in [true, false] {
                let chain = texture.mip_chain_with_color_space(srgb);
                let expected = chain.iter().find(|(w, h, _)| *w <= 2 && *h <= 2).unwrap();
                let actual = bounded_display_mip(texture.clone(), srgb, 2);
                assert_eq!((actual.width, actual.height), (expected.0, expected.1));
                assert_eq!(actual.rgba, expected.2);
            }
        }
    }

    // Actual in-memory GLB envelope with one accessor; no external assets.
    fn weights_glb(meta: Value, mut binary: Vec<u8>) -> Glb {
        let length = binary.len();
        binary.resize(length.next_multiple_of(4), 0);
        let doc = serde_json::json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":length}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":length}],"accessors":[meta]});
        let mut json = serde_json::to_vec(&doc).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = Vec::new();
        for value in [
            0x46546c67u32,
            2,
            (12 + 8 + json.len() + 8 + binary.len()) as u32,
            json.len() as u32,
            0x4e4f534a,
        ] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(json);
        bytes.extend((binary.len() as u32).to_le_bytes());
        bytes.extend(0x004e4942u32.to_le_bytes());
        bytes.extend(binary);
        parse_glb(&bytes).unwrap()
    }

    fn weights_meta(component: u32, normalized: Value, kind: &str, count: usize) -> Value {
        serde_json::json!({"bufferView":0,"count":count,"type":kind,"componentType":component,"normalized":normalized})
    }

    #[test]
    fn weights_0_valid_float_and_normalized_unsigned_rows() {
        let floats = [0.125f32, 0.25, 0.5, -0.0];
        let mut explicit = weights_meta(5126, Value::Bool(false), "VEC4", 1);
        for _ in 0..2 {
            let glb = weights_glb(
                explicit.clone(),
                floats.into_iter().flat_map(f32::to_le_bytes).collect(),
            );
            let row = read_skin_weights(&glb, 0, 1).unwrap().color(0, 4).unwrap();
            assert_eq!(row.map(f32::to_bits), floats.map(f32::to_bits));
            explicit.as_object_mut().unwrap().remove("normalized");
        }
        // Non-complementary totals verify no additional influence normalization.
        let u8s = [128u8, 63, 0, 1];
        let glb = weights_glb(
            weights_meta(5121, Value::Bool(true), "VEC4", 1),
            u8s.to_vec(),
        );
        assert_eq!(
            read_skin_weights(&glb, 0, 1).unwrap().color(0, 4).unwrap(),
            u8s.map(|v| f32::from(v) / 255.)
        );
        let u16s = [32768u16, 32767, 0, 0];
        let glb = weights_glb(
            weights_meta(5123, Value::Bool(true), "VEC4", 1),
            u16s.into_iter().flat_map(u16::to_le_bytes).collect(),
        );
        assert_eq!(
            read_skin_weights(&glb, 0, 1).unwrap().color(0, 4).unwrap(),
            u16s.map(|v| f32::from(v) / 65535.)
        );
    }

    #[test]
    fn weights_0_refuses_invalid_component_normalization_shape_and_extent() {
        let cases = [
            weights_meta(5121, Value::Bool(false), "VEC4", 1),
            weights_meta(5123, Value::Bool(false), "VEC4", 1),
            weights_meta(5122, Value::Bool(true), "VEC4", 1),
            weights_meta(5125, Value::Bool(true), "VEC4", 1),
            weights_meta(5126, Value::Bool(true), "VEC4", 1),
            weights_meta(5121, serde_json::json!("true"), "VEC4", 1),
            weights_meta(5126, Value::Null, "VEC4", 1),
            weights_meta(5126, Value::Bool(false), "VEC3", 1),
            weights_meta(5126, Value::Bool(false), "VEC4", 2),
        ];
        for meta in cases {
            let glb = weights_glb(meta.clone(), vec![0; 32]);
            assert!(
                matches!(read_skin_weights(&glb,0,1),Err(RendererError::InvalidScene(message)) if message.starts_with("WEIGHTS_0:")),
                "accepted invalid metadata {meta:?}"
            );
        }
        let mut missing = weights_meta(5121, Value::Bool(false), "VEC4", 1);
        missing.as_object_mut().unwrap().remove("normalized");
        assert!(read_skin_weights(&weights_glb(missing, vec![0; 4]), 0, 1).is_err());
        assert!(read_skin_weights(
            &weights_glb(
                weights_meta(5126, Value::Bool(false), "VEC4", 1),
                vec![0; 12]
            ),
            0,
            1
        )
        .is_err());
    }

    #[test]
    fn native_skin_influence_sets_refuse_additional_pairs_or_unpaired_attributes() {
        let base = serde_json::json!({"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"COLOR_1":3});
        assert!(validate_fixed_skin_influences(&base).is_ok());
        for names in [
            vec!["JOINTS_1", "WEIGHTS_1"],
            vec!["JOINTS_1"],
            vec!["WEIGHTS_1"],
            vec!["JOINTS_2", "WEIGHTS_2"],
            vec!["JOINTS_00"],
            vec!["WEIGHTS_bad"],
        ] {
            let mut attributes = base.clone();
            for name in &names {
                attributes[*name] = serde_json::json!(4);
            }
            let error = validate_fixed_skin_influences(&attributes).unwrap_err();
            assert!(
                matches!(error,RendererError::InvalidScene(message) if message.contains("four influences") && names.iter().any(|name|message.contains(*name)))
            );
        }
        assert!(validate_fixed_skin_influences(&Value::Null).is_err());
    }

    #[test]
    fn actual_skinned_strip_and_fan_decode_indexed_and_nonindexed_source() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/human/model.glb");
        let bytes = std::fs::read(path).unwrap();
        let data = m2m_glb::parse_glb(&bytes).unwrap();
        let primitive = &data.json()["meshes"][0]["primitives"][0];
        let (vertices, source_indices) = parse_primitive(&data, primitive, false).unwrap();
        for mode in [5, 6] {
            for indexed in [true, false] {
                let mut src = primitive.clone();
                src["mode"] = serde_json::json!(mode);
                if !indexed {
                    src.as_object_mut().unwrap().remove("indices");
                }
                let (decoded, actual) = parse_primitive(&data, &src, false).unwrap();
                assert_eq!(decoded.len(), vertices.len());
                for (a, b) in decoded.iter().zip(&vertices) {
                    assert_eq!(a.position, b.position);
                    assert_eq!(a.normal, b.normal);
                    assert_eq!(a.joints, b.joints);
                    assert_eq!(a.weights, b.weights);
                    assert_eq!(a.tex_coord, b.tex_coord);
                }
                let raw: Vec<u32> = if indexed {
                    source_indices.clone()
                } else {
                    (0..vertices.len() as u32).collect()
                };
                assert_eq!(actual.len(), 3 * (raw.len() - 2));
                for (i, t) in actual.as_chunks::<3>().0.iter().enumerate() {
                    let expected = if mode == 6 {
                        [raw[0], raw[i + 1], raw[i + 2]]
                    } else if i.is_multiple_of(2) {
                        [raw[i], raw[i + 1], raw[i + 2]]
                    } else {
                        [raw[i + 2], raw[i + 1], raw[i]]
                    };
                    assert_eq!(*t, expected);
                }
            }
        }
    }

    #[test]
    fn scalar_clearcoat_projects_actual_source_and_refuses_active_texture_roles() {
        use m2m_scene::{GltfClearcoat, GltfMaterialProperties};
        assert_eq!(
            PbrMaterial::scalar_clearcoat_from_gltf(None, &[]).unwrap(),
            [0.; 2]
        );
        let mut props = GltfMaterialProperties {
            clearcoat: Some(GltfClearcoat {
                factor: Some(0.14098361134529114),
                roughness_factor: Some(0.44999998807907104),
                normal_scale: None,
            }),
            ..Default::default()
        };
        assert_eq!(
            PbrMaterial::scalar_clearcoat_from_gltf(Some(&props), &[]).unwrap(),
            [0.14098361, 0.45]
        );
        for role in [
            "clearcoatTexture",
            "clearcoatRoughnessTexture",
            "clearcoatNormalTexture",
        ] {
            let raw = serde_json::json!({"extensions":{"KHR_materials_clearcoat":{
                "clearcoatFactor":0.6, (role):{"index":0}}}});
            let (mut material, bindings) =
                m2m_glb_scene::project_gltf_dielectric(Some(&raw), 1).unwrap();
            let refused =
                PbrMaterial::scalar_clearcoat_from_gltf(Some(&material), &bindings).unwrap_err();
            assert!(refused.to_string().contains("clearcoat texture roles"));
            material.clearcoat.as_mut().unwrap().factor = Some(0.);
            assert_eq!(
                PbrMaterial::scalar_clearcoat_from_gltf(Some(&material), &bindings).unwrap(),
                [0.; 2]
            );
        }
        props.clearcoat.as_mut().unwrap().factor = Some(f64::NAN);
        assert!(PbrMaterial::scalar_clearcoat_from_gltf(Some(&props), &[]).is_err());
    }

    #[test]
    fn installed_dielectric_scalar_projection_preserves_authored_f0_f90() {
        use m2m_scene::{GltfMaterialProperties, GltfSpecular};
        assert_eq!(
            PbrMaterial::dielectric_from_gltf(None).unwrap(),
            [0.04, 0.04, 0.04, 1.]
        );
        let mut props = GltfMaterialProperties {
            ior: Some(1.45),
            specular: Some(GltfSpecular {
                factor: Some(0.),
                color_factor: None,
            }),
            ..Default::default()
        };
        // Eagle authored specularFactor=0: no invented dielectric highlight.
        assert_eq!(
            PbrMaterial::dielectric_from_gltf(Some(&props)).unwrap(),
            [0.; 4]
        );
        // Jay shoes: authored IOR and intensity; preserve HDR color semantics.
        props.specular = Some(GltfSpecular {
            factor: Some(0.4),
            color_factor: Some([1., 2., 100.]),
        });
        let f = PbrMaterial::dielectric_from_gltf(Some(&props)).unwrap();
        let r = ((1.45_f64 - 1.) / (1.45_f64 + 1.)).powi(2);
        assert_eq!(f, [(r * 0.4) as f32, (r * 0.8) as f32, 0.4, 0.4]);
        props.ior = Some(0.);
        props.specular = None;
        let f = PbrMaterial::dielectric_from_gltf(Some(&props)).unwrap();
        let r = (999_f64 / 1001.).powi(2) as f32;
        assert_eq!(f, [r, r, r, 1.]);
        props.ior = Some(1.5);
        props.specular = Some(GltfSpecular {
            factor: Some(0.5),
            color_factor: Some([100., 2., 1.]),
        });
        let source = PbrMaterial::dielectric_source_from_gltf(Some(&props)).unwrap();
        assert_eq!(source, [4., 0.08, 0.04, 0.5]);
        // Multiplication must be before clipping: HDR4*linear map .1=.4;
        // clipping source F0 first would yield .1 rather than .4.
        assert!(((source[0] * 0.1).min(1.) * source[3] - 0.2).abs() < 1e-6);
        props.ior = Some(0.5);
        assert!(PbrMaterial::dielectric_from_gltf(Some(&props)).is_err());
    }

    #[test]
    fn bundled_eagle_decodes_exact_source_specular_maps() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets");
        exact_specular_source_cases(
            &assets,
            &[("bird/variations/eagle.glb", "Material", false, false)],
        );
    }

    #[test]
    #[ignore = "requires explicitly supplied private Jay model, not distributed"]
    fn private_jay_decodes_exact_source_specular_maps() {
        let assets = std::path::PathBuf::from(
            std::env::var_os("M2M_PRIVATE_MODEL_STATIC_ROOT")
                .expect("authorized private static root"),
        )
        .join("assets");
        exact_specular_source_cases(
            &assets,
            &[
                ("human/variations/jay.glb", "jay.shoes_laces", false, true),
                ("human/variations/jay.glb", "jay.shoes_black", true, false),
                ("human/variations/jay.glb", "jay.head", true, true),
                ("human/variations/jay.glb", "jay.jacket_black", true, false),
                ("human/variations/jay.glb", "jay.shorts_white", true, false),
            ],
        );
    }

    fn exact_specular_source_cases(assets: &std::path::Path, cases: &[(&str, &str, bool, bool)]) {
        for &(file, name, strength, color) in cases {
            let bytes = std::fs::read(assets.join(file)).unwrap();
            let glb = m2m_glb::parse_glb(&bytes).unwrap();
            let materials = glb.json()["materials"].as_array().unwrap();
            let index = materials.iter().position(|m| m["name"] == name).unwrap();
            let material = parse_material(
                &glb,
                &serde_json::json!({"material":index}),
                decode_interactive_texture,
            )
            .unwrap();
            let p = material.pbr.unwrap();
            assert_eq!(p.source_specular_maps, [strength, color]);
            assert_eq!(
                [
                    material.pbr_maps[4].is_some(),
                    material.pbr_maps[5].is_some()
                ],
                [strength, color]
            );
            if file.starts_with("bird") {
                assert_eq!(p.dielectric_specular, [0.; 4]);
            }
            if name == "jay.head" {
                let intensity = material.pbr_maps[4].as_ref().unwrap();
                let color = material.pbr_maps[5].as_ref().unwrap();
                assert_eq!([intensity.width, intensity.height], [1024, 1024]);
                assert_eq!([color.width, color.height], [512, 512]);
                assert_eq!(&intensity.rgba[..4], &[255, 255, 255, 0]);
                assert_eq!(&color.rgba[..4], &[0, 0, 0, 255]);
            }
            if file.starts_with("human") {
                let primitive = glb.json()["meshes"][0]["primitives"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|q| q["material"].as_u64() == Some(index as u64))
                    .unwrap();
                let (vertices, _) =
                    parse_primitive(&glb, primitive, material.base_color_texture.is_some())
                        .unwrap();
                // Independent Three r187 geometry-only decode of the actual
                // source TEXCOORD_n first row (asset SHA is pinned by QA).
                let expected = match name {
                    "jay.shoes_laces" => [f32::from_bits(0x3f183941), f32::from_bits(0x3f17fc74)],
                    "jay.shoes_black" => [f32::from_bits(0x3f7c084a), f32::from_bits(0x3f2acc64)],
                    "jay.head" => [f32::from_bits(0x3eb9492f), f32::from_bits(0x3f11f15f)],
                    "jay.jacket_black" => [f32::from_bits(0x3f779a86), f32::from_bits(0x3f028a6e)],
                    "jay.shorts_white" => [f32::from_bits(0x3effeb9e), f32::from_bits(0x3f3e3c94)],
                    _ => unreachable!(),
                };
                for (slot, present) in [(4, strength), (5, color)] {
                    if present {
                        for (axis, expected_value) in expected.iter().enumerate() {
                            assert!((vertices[0].pbr_uv[slot][axis] - expected_value).abs() < 1e-6);
                        }
                        let map = material.pbr_maps[slot].as_ref().unwrap();
                        assert_eq!(map.sampler.wrap_u, TextureWrap::Repeat);
                        assert_eq!(map.sampler.wrap_v, TextureWrap::Repeat);
                        assert_eq!(map.sampler.mag, TextureFilter::Linear);
                        assert_eq!(map.sampler.min, TextureFilter::Linear);
                        assert_eq!(map.sampler.mip, TextureFilter::Linear);
                        assert!(map.sampler.use_mips);
                    }
                }
                if name == "jay.shoes_laces" {
                    // KHR_texture_transform's own texCoord overrides the
                    // outer one; same existing source UV reader as all maps.
                    let transformed = read_texture_uvs(
                        &glb,
                        &primitive["attributes"],
                        Some(&serde_json::json!({"index":1,"texCoord":0,
                            "extensions":{"KHR_texture_transform":{"texCoord":3,
                            "offset":[0.1,-0.2],"scale":[2.0,0.5],
                            "rotation":std::f64::consts::FRAC_PI_2}}})),
                        vertices.len(),
                    )
                    .unwrap();
                    let expected = [0.1 - 0.5 * expected[1], -0.2 + 2.0 * expected[0]];
                    for axis in 0..2 {
                        assert!((transformed[0][axis] - expected[axis]).abs() < 1e-6);
                    }
                }
            }
        }
    }

    use super::*;

    fn uv_fixture(
        component: u32,
        normalized: Value,
        shape: &str,
        count: usize,
        binary: &[u8],
        stride: usize,
    ) -> Glb {
        let meta = serde_json::json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":binary.len()}],"bufferViews":[{"buffer":0,"byteLength":binary.len(),"byteStride":stride,"target":34962}],"accessors":[{"bufferView":0,"componentType":component,"normalized":normalized,"type":shape,"count":count}]});
        let mut metadata = meta.to_string().into_bytes();
        while !metadata.len().is_multiple_of(4) {
            metadata.push(b' ');
        }
        let mut payload = binary.to_vec();
        while !payload.len().is_multiple_of(4) {
            payload.push(0);
        }
        let length = 12 + 8 + metadata.len() + 8 + payload.len();
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2u32.to_le_bytes());
        bytes.extend((length as u32).to_le_bytes());
        bytes.extend((metadata.len() as u32).to_le_bytes());
        bytes.extend(0x4e4f534au32.to_le_bytes());
        bytes.extend(metadata);
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(0x004e4942u32.to_le_bytes());
        bytes.extend(payload);
        parse_glb(&bytes).unwrap()
    }

    #[test]
    fn native_texture_uvs_support_core_normalized_integers_and_source_transforms() {
        let u8_rows = [0, 255, 0, 0, 128, 64, 0, 0];
        let u16_rows = [0u16, 65535, 32768, 16384]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let f32_rows = [0f32, 1., 2., -3.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let attrs = serde_json::json!({"TEXCOORD_3":0});
        for (component, normalized, data, stride, expected) in [
            (
                5121,
                true,
                &u8_rows[..],
                4,
                [[0., 1.], [128. / 255., 64. / 255.]],
            ),
            (
                5123,
                true,
                &u16_rows[..],
                4,
                [[0., 1.], [32768. / 65535., 16384. / 65535.]],
            ),
            (5126, false, &f32_rows[..], 8, [[0., 1.], [2., -3.]]),
        ] {
            let glb = uv_fixture(component, Value::Bool(normalized), "VEC2", 2, data, stride);
            let plain = read_texture_uvs(
                &glb,
                &attrs,
                Some(&serde_json::json!({"index":0,"texCoord":3})),
                2,
            )
            .unwrap();
            assert_eq!(plain, expected);
            let transform = serde_json::json!({"index":0,"texCoord":0,"extensions":{"KHR_texture_transform":{"texCoord":3,"offset":[0.1,-0.2],"scale":[2.,0.5],"rotation":std::f64::consts::FRAC_PI_2}}});
            let transformed = read_texture_uvs(&glb, &attrs, Some(&transform), 2).unwrap();
            for (row, want) in transformed.iter().zip(expected) {
                assert!((row[0] - (0.1 - 0.5 * want[1])).abs() < 1e-6);
                assert!((row[1] - (-0.2 + 2. * want[0])).abs() < 1e-6);
            }
        }
        let glb = uv_fixture(5121, Value::Bool(true), "VEC2", 2, &u8_rows, 4);
        assert_eq!(
            read_texture_uvs(&glb, &serde_json::json!({}), None, 2).unwrap(),
            [[0.; 2]; 2]
        );
        assert!(read_texture_uvs(&glb, &attrs, Some(&serde_json::json!({"index":0})), 2).is_err());
        assert!(
            read_texture_uvs(&glb, &serde_json::json!({"TEXCOORD_0":"broken"}), None, 2).is_err()
        );
    }

    #[test]
    fn native_texture_uvs_refuse_wrong_semantic_metadata_and_nonfinite_values() {
        let bytes = [0u8; 32];
        let attrs = serde_json::json!({"TEXCOORD_0":0});
        for (component, normalized, shape, count, stride, reason) in [
            (5121, Value::Bool(false), "VEC2", 2, 4, "requires FLOAT"),
            (5123, Value::Bool(false), "VEC2", 2, 4, "requires FLOAT"),
            (5122, Value::Bool(true), "VEC2", 2, 4, "requires FLOAT"),
            (5125, Value::Bool(false), "VEC2", 2, 8, "requires FLOAT"),
            (5126, Value::Bool(true), "VEC2", 2, 8, "requires FLOAT"),
            (
                5121,
                Value::String("true".into()),
                "VEC2",
                2,
                4,
                "invalid normalized",
            ),
            (5121, Value::Bool(true), "VEC4", 2, 4, "requires VEC2"),
            (5121, Value::Bool(true), "VEC2", 1, 4, "count differs"),
        ] {
            let glb = uv_fixture(component, normalized, shape, count, &bytes, stride);
            let err = read_texture_uvs(&glb, &attrs, None, 2).unwrap_err();
            assert!(matches!(err, RendererError::InvalidScene(_)));
            assert!(err.to_string().contains(reason));
        }
        let floats = [f32::NAN, 0., 0., 1.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let glb = uv_fixture(5126, Value::Bool(false), "VEC2", 2, &floats, 8);
        assert!(read_texture_uvs(&glb, &attrs, None, 2)
            .unwrap_err()
            .to_string()
            .contains("Nonfinite"));
    }

    #[test]
    fn multi_mesh_merge_accepts_only_shared_skin_and_material() {
        let body = serde_json::json!({"material": 0});
        let accessory = serde_json::json!({"material": 0});
        assert_eq!(
            validate_shared_skin_material(&[(&body, 0), (&accessory, 0)]),
            Ok(0)
        );

        let other_material = serde_json::json!({"material": 1});
        assert!(validate_shared_skin_material(&[(&body, 0), (&other_material, 0)]).is_err());
        assert!(validate_shared_skin_material(&[(&body, 0), (&accessory, 1)]).is_err());

        let default_material = serde_json::json!({});
        assert!(validate_shared_skin_material(&[(&body, 0), (&default_material, 0)]).is_err());
    }

    #[test]
    fn multi_mesh_merge_rejects_non_triangle_or_malformed_modes() {
        assert!(validate_triangle_mode(&serde_json::json!({})).is_ok());
        assert!(validate_triangle_mode(&serde_json::json!({"mode": 4})).is_ok());
        assert!(validate_triangle_mode(&serde_json::json!({"mode": 5})).is_ok());
        assert!(validate_triangle_mode(&serde_json::json!({"mode": 6})).is_ok());
        assert!(validate_triangle_mode(&serde_json::json!({"mode": 1})).is_err());
        assert!(validate_triangle_mode(&serde_json::json!({"mode": "4"})).is_err());
    }

    #[test]
    fn mesh_node_transform_validation_rejects_trs_and_matrix_transforms() {
        let identity = GlbNode {
            name: "FishMesh".to_owned(),
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            children: Vec::new(),
        };
        assert!(validate_identity_mesh_transform(&serde_json::json!({}), &identity).is_ok());
        let identity_matrix = serde_json::json!({"matrix": [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0
        ]});
        assert!(validate_identity_mesh_transform(&identity_matrix, &identity).is_ok());
        let translated_matrix = serde_json::json!({"matrix": [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 1.0, 1.0
        ]});
        assert!(validate_identity_mesh_transform(&translated_matrix, &identity).is_err());
        let parented_nodes = vec![
            serde_json::json!({"children": [1], "translation": [0.0, 1.0, 0.0]}),
            serde_json::json!({"mesh": 0, "skin": 0}),
        ];
        let parsed_nodes = vec![
            GlbNode {
                translation: [0.0, 1.0, 0.0],
                ..identity.clone()
            },
            identity.clone(),
        ];
        let parents = node_parent_map(&parented_nodes).unwrap();
        assert!(validate_mesh_transform_path(1, &parented_nodes, &parsed_nodes, &parents).is_err());
        let translated_trs = GlbNode {
            translation: [0.0, 1.0, 0.0],
            ..identity
        };
        assert!(validate_identity_mesh_transform(&serde_json::json!({}), &translated_trs).is_err());
    }

    #[test]
    fn slerp_handles_identity_and_opposite_hemispheres() {
        let identity = [0.0, 0.0, 0.0, 1.0];
        assert_eq!(slerp(identity, identity, 0.5), identity);
        let half = slerp(identity, [0.0, 0.0, 1.0, 0.0], 0.5);
        assert!((half[2] - half[3]).abs() < 1e-5, "{half:?}");
    }

    #[test]
    fn loads_vendored_human_rig_with_animation() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/human");
        // Bundled clips use meshopt ATTRIBUTES streams with quaternion and
        // exponential filters; exercise decoding through the actual loader.
        let rig = SkinnedRig::load(
            &assets.join("model.glb"),
            Some(&assets.join("animations/attack-ground-pound.glb")),
        )
        .unwrap();
        assert_eq!(rig.joint_count(), 66);
        assert!(rig.vertices.len() > 1000, "vertices {}", rig.vertices.len());
        assert!(!rig.indices.is_empty());
        assert!(rig.duration() > 0.0);
        assert!(rig.material.base_color_texture.is_some());
        let matrices = rig.skin_matrices(rig.duration() * 0.5);
        assert_eq!(matrices.len(), 66);
        assert!(matrices
            .iter()
            .all(|matrix| matrix.iter().all(|value| value.is_finite())));
    }

    #[test]
    fn loads_vendored_fish_rig_with_both_skinned_meshes() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/shark");
        let rig = SkinnedRig::load(
            &assets.join("model.glb"),
            Some(&assets.join("animations/bite.glb")),
        )
        .unwrap();
        // The vendored Fish rig has two skinned primitives sharing one skin:
        // `Shark` (1,936 vertices) and `Shark pieces` (1,578 vertices).
        assert_eq!(rig.primitive_count, 2);
        assert_eq!(rig.vertices.len(), 3_514);
        assert_eq!(rig.indices.len(), 19_728);
        assert!(
            rig.indices.iter().any(|index| *index as usize >= 1_936),
            "second mesh indices were not rebased into the merged buffer"
        );
        assert_eq!(rig.joint_count(), 33);
        assert!(rig.material.base_color_texture.is_some());
        assert!(rig.duration() > 0.0);
        let bind_pose = rig.skin_matrices(0.0);
        let animated_pose = rig.skin_matrices(rig.duration() * 0.5);
        assert_eq!(bind_pose.len(), 33);
        assert!(bind_pose
            .iter()
            .chain(animated_pose.iter())
            .all(|matrix| matrix.iter().all(|value| value.is_finite())));
        assert_ne!(bind_pose, animated_pose);
    }

    #[test]
    fn track_index_clamps_and_interpolates() {
        let times = [0.0, 1.0, 2.0];
        assert_eq!(track_index(&times, -1.0), (0, 0.0));
        assert_eq!(track_index(&times, 3.0), (1, 1.0));
        let (index, factor) = track_index(&times, 0.5);
        assert_eq!(index, 0);
        assert!((factor - 0.5).abs() < 1e-6);
    }

    #[test]
    fn step_channels_hold_the_previous_key_and_single_key_is_safe() {
        let channel = ChannelTrack {
            times: vec![0.0, 1.0, 2.0],
            values: vec![[0.0, 0.0, 0.0], [1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
            interpolation: Interpolation::Step,
        };
        assert_eq!(sample_channel(&channel, 0.999, lerp3), [0.0, 0.0, 0.0]);
        assert_eq!(sample_channel(&channel, 1.0, lerp3), [1.0, 2.0, 3.0]);
        assert_eq!(sample_channel(&channel, 3.0, lerp3), [4.0, 5.0, 6.0]);
        let singleton = ChannelTrack {
            times: vec![0.0],
            values: vec![[7.0, 8.0, 9.0]],
            interpolation: Interpolation::Linear,
        };
        assert_eq!(sample_channel(&singleton, 2.0, lerp3), [7.0, 8.0, 9.0]);
    }

    #[test]
    fn base_color_mips_cover_odd_edges_and_average_srgb_in_linear_light() {
        let texture = MaterialTexture {
            sampler: MaterialSampler::default(),
            width: 3,
            height: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255],
        };
        let levels = texture.mip_chain();
        assert_eq!(
            levels
                .iter()
                .map(|(width, height, _)| (*width, *height))
                .collect::<Vec<_>>(),
            vec![(3, 1), (1, 1)]
        );
        assert_eq!(levels[1].2.len(), 4);
        assert!(
            (levels[1].2[0] as i16 - 156).abs() <= 1,
            "mip={:?}",
            levels[1].2
        );
        assert_eq!(levels[1].2[3], 255);
    }
}

#[cfg(test)]
#[path = "gltf_projection_tests.rs"]
mod projection_tests;
