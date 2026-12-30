//! Source-only per-fragment layered diffuse sample plan. Do not preflatten
//! textures across UV sets, rotations, wrap or unknown filtering. The
//! already-qualified common decoder proves that the original encoded images
//! are fully opaque. Each child keeps its independent UV affine, image and
//! wrap. This subset has an opaque first layer, mode 0/4 or full-opacity
//! qualified separable modes. Consumers
//! must still qualify GPU/material/texture filtering and export preservation.
//!
//! BOUNDED VARYING-ALPHA SUBSET (FBX-LAYERED-ALPHA-SOURCE-ORACLE, HAL 6886/6930):
//! an image whose decoded alpha varies may qualify for source-over composition
//! ONLY with (a) every layer mode 0/4, (b) a proven fully opaque first-layer
//! image (opaque base), (c) resolved straight-alpha flags on EVERY texture
//! sampling the image: AlphaSource == 2 (source file alpha, independently authored witness), PremultiplyAlpha == 0 EXPLICIT
//! (object-level or template), Texture alpha == 1.0, and (d) coverage recorded
//! per image as exact u8 min/max. PremultiplyAlpha == 1 with varying alpha is
//! NEVER reinterpreted: it stays the typed refusal "varying layered image alpha
//! not yet qualified" (N18). SDK enum labels remain unverified source
//! authority items; ambiguous sources stay refused. The opaque path, its
//! proofs and composite arithmetic are bit-for-bit unchanged: existing callers
//! of composite_resolved_samples delegate with coverage 1.0.

use crate::{
    generic_texture_resources::{
        layered_resources_from_diagnostic, LayeredResourceGraph, SourceFileTexture,
    },
    layered_composite::{composite_over_samples, LayerSample, PremultipliedSample},
    selected_dependencies::SelectedDependencies,
    texture_uv_affine::{planar_texture_affine, PlanarTexturePlacement},
    TransferError,
};
use m2m_scene::{Image, ImageId, ImageMime};
use m2m_scene_render_plan::image::{decode_contained_image, DecodeLimits, ImageErrorKind};
use m2m_scene_render_plan::layered_glsl::{
    opaque_mode_requires_full_opacity, opaque_mode_supported, separable_full_coverage,
};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, Scalar, SourceId,
};
use serde::Serialize;
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, TransferError>;
fn bad<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Invalid(s))
}
fn refuse<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Unsupported(s))
}
fn number(v: &Scalar) -> f64 {
    match v {
        Scalar::I32(x) => f64::from(*x),
        Scalar::I64(x) => *x as f64,
        Scalar::F32(x) => f64::from(f32::from_bits(*x)),
        Scalar::F64(x) => f64::from_bits(*x),
    }
}
#[derive(Debug, Serialize)]
pub struct OpaqueImageProof {
    pub image: usize,
    pub source_id: i64,
    pub dimensions: [u32; 2],
    pub sha256: [u8; 32],
    pub decoded_pixels: usize,
}
/// Bounded coverage proof for a varying-alpha image in the straight-alpha
/// source-over subset. Coverage is the exact decoded u8 alpha range; the
/// attestation records that every texture sampling this image resolved
/// straight-alpha flags (AlphaSource == 2 (source file alpha, independently authored witness), PremultiplyAlpha == 0,
/// Texture alpha == 1.0) with the provenance level that supplied the
/// PremultiplyAlpha value. Images no texture samples carry attested=false.
#[derive(Debug, Serialize)]
pub struct ImageCoverageProof {
    pub image: usize,
    pub source_id: i64,
    pub dimensions: [u32; 2],
    pub sha256: [u8; 32],
    pub decoded_pixels: usize,
    pub min_coverage: u8,
    pub max_coverage: u8,
    pub straight_alpha_attested: bool,
    /// "object" when the object-level properties supplied PremultiplyAlpha,
    /// otherwise "template" (FbxFileTexture). Empty for unsampled images.
    pub flag_provenance: &'static str,
}
#[derive(Debug, Serialize)]
pub struct DiffuseLayerSample {
    pub mode: i32,
    pub opacity: f64,
    pub texture_source_id: i64,
    pub texture_name: String,
    pub image: usize,
    pub uv_index: usize,
    pub uv_name: String,
    pub wrap: [i64; 2],
    /// Column-major Three-compatible normalized UV sampling affine, using
    /// standard SDK texture placement inverse, not raw authored repeat.
    pub uv_matrix: [f64; 9],
    /// Raw UseMipMap=0 is proven; file format does not supply an explicit
    /// min/mag filter for this profile. Do not mark visual parity from this.
    pub min_mag_filter_unspecified: bool,
    /// True when this layer's image carries a varying-alpha coverage proof
    /// (bounded straight-alpha subset); the fragment must then use the
    /// sampled coverage, never the raw unvalidated alpha of other images.
    pub coverage_from_texture: bool,
}
#[derive(Debug, Serialize)]
pub struct LayeredDiffuseDraw {
    pub material_source_id: i64,
    pub mesh_source_id: i64,
    pub composite_source_id: i64,
    pub layers: Vec<DiffuseLayerSample>,
}
#[derive(Debug, Serialize)]
pub struct LayeredSamplePlan {
    pub graph: LayeredResourceGraph,
    pub opaque_images: Vec<OpaqueImageProof>,
    /// Bounded varying-alpha coverage proofs (additive; empty for the
    /// already-qualified fully opaque family).
    pub coverage_images: Vec<ImageCoverageProof>,
    pub diffuse_draws: Vec<LayeredDiffuseDraw>,
}

fn sampler(d: &Diagnostic, t: &SourceFileTexture) -> Result<[f64; 9]> {
    let obj = d
        .evidence
        .objects
        .iter()
        .find(|o| o.id == SourceId(t.source_id) && o.kind == b"Texture")
        .ok_or(TransferError::Invalid("layer sample texture identity"))?;
    let template = d
        .evidence
        .file_texture_template
        .as_ref()
        .ok_or(TransferError::Unsupported(
            "missing explicit file texture template",
        ))?;
    let prop = |name: &[u8]| {
        obj.properties
            .iter()
            .find(|p| p.name == name)
            .or_else(|| template.iter().find(|p| p.name == name))
    };
    let flag = |name: &[u8]| -> Result<i64> {
        match prop(name).map(|p| p.values.as_slice()) {
            Some([Scalar::I32(v)]) => Ok(i64::from(*v)),
            Some([Scalar::I64(v)]) => Ok(*v),
            _ => bad("missing or noninteger texture sampler flag"),
        }
    };
    let vector = |name: &[u8]| -> Result<[f64; 3]> {
        match prop(name).map(|p| p.values.as_slice()) {
            Some([a, b, c]) => Ok([number(a), number(b), number(c)]),
            _ => bad("missing or malformed texture placement"),
        }
    };
    let alpha = match prop(b"Texture alpha").map(|p| p.values.as_slice()) {
        Some([v]) => number(v),
        _ => return bad("missing file texture alpha"),
    };
    if flag(b"TextureTypeUse")? != 0
        || flag(b"UseMaterial")? != 1
        || !matches!(flag(b"AlphaSource")?, 0 | 2)
        || !matches!(flag(b"PremultiplyAlpha")?, 0 | 1)
        || flag(b"UseMipMap")? != 0
        || flag(b"UVSwap")? != 0
        || !matches!(flag(b"CurrentMappingType")?, 0 | 6)
        || alpha != 1.
    {
        return refuse("unqualified layered file sampler flags or alpha source");
    }
    if [flag(b"WrapModeU")?, flag(b"WrapModeV")?] != t.wrap
        || t.wrap.iter().any(|v| !matches!(v, 0 | 1))
    {
        return refuse("layered sampler wrap semantics");
    }
    let translation = vector(b"Translation")?;
    let scale = vector(b"Scaling")?;
    let rotation = vector(b"Rotation")?;
    let sp = vector(b"TextureScalingPivot")?;
    let rp = vector(b"TextureRotationPivot")?;
    if translation[2] != 0.
        || scale[2] != 1.
        || rotation[..2] != [0.; 2]
        || sp[2] != 0.
        || rp[2] != 0.
    {
        return refuse("nonplanar layered texture placement");
    }
    let a = planar_texture_affine(PlanarTexturePlacement {
        translation: [translation[0], translation[1]],
        scale: [scale[0], scale[1]],
        rotation_degrees: rotation[2],
        scaling_pivot: [sp[0], sp[1]],
        rotation_pivot: [rp[0], rp[1]],
    })?
    .uv_to_texture
    .0;
    Ok([a[0], a[1], 0., a[3], a[4], 0., a[9], a[10], 1.])
}

/// Straight-alpha attestation for the bounded varying-alpha subset, using the
/// SAME object-first/template-fallback resolution as `sampler()`. Ok(Some(prov))
/// when AlphaSource == 2 (source file alpha, independently authored witness), PremultiplyAlpha == 0 (explicit) and
/// Texture alpha == 1.0; prov is "object" when the object properties supplied
/// PremultiplyAlpha, else "template". Ok(None) when the flags resolve but are
/// not straight (PremultiplyAlpha == 1, ambiguous AlphaSource or non-neutral
/// Texture alpha) — the caller keeps the typed varying-alpha refusal and never
/// reinterprets premultiplied data. Err when flags are missing/malformed.
fn straight_alpha_attestation(
    d: &Diagnostic,
    t: &SourceFileTexture,
) -> Result<Option<&'static str>> {
    let obj = d
        .evidence
        .objects
        .iter()
        .find(|o| o.id == SourceId(t.source_id) && o.kind == b"Texture")
        .ok_or(TransferError::Invalid("layer sample texture identity"))?;
    let template = d
        .evidence
        .file_texture_template
        .as_ref()
        .ok_or(TransferError::Unsupported(
            "missing explicit file texture template",
        ))?;
    let prop = |name: &[u8]| {
        obj.properties
            .iter()
            .find(|p| p.name == name)
            .or_else(|| template.iter().find(|p| p.name == name))
    };
    let flag = |name: &[u8]| -> Result<i64> {
        match prop(name).map(|p| p.values.as_slice()) {
            Some([Scalar::I32(v)]) => Ok(i64::from(*v)),
            Some([Scalar::I64(v)]) => Ok(*v),
            _ => bad("missing or noninteger texture sampler flag"),
        }
    };
    let alpha = match prop(b"Texture alpha").map(|p| p.values.as_slice()) {
        Some([v]) => number(v),
        _ => return bad("missing file texture alpha"),
    };
    let premultiply = flag(b"PremultiplyAlpha")?;
    let alpha_source = flag(b"AlphaSource")?;
    if premultiply != 0 || alpha_source != 2 || alpha != 1. {
        return Ok(None);
    }
    let object_supplied = obj.properties.iter().any(|p| p.name == b"PremultiplyAlpha");
    Ok(Some(if object_supplied {
        "object"
    } else {
        "template"
    }))
}

/// This source-byte proof deliberately makes no editor state changes. The
/// two acquisitions borrow identical bounded bytes. Live wiring should
/// reuse one diagnostic rather than make this verification double parse a
/// per-frame operation.
pub fn project_layered_sample_plan(
    bytes: &[u8],
    dependencies: Option<&SelectedDependencies>,
) -> Result<LayeredSamplePlan> {
    let d = raw::acquire_texture_sampler_evidence(bytes).map_err(|e| {
        TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Acquisition(e))
    })?;
    sample_plan_from_diagnostic(bytes, &d, dependencies)
}
pub(crate) fn sample_plan_from_diagnostic(
    bytes: &[u8],
    d: &Diagnostic,
    dependencies: Option<&SelectedDependencies>,
) -> Result<LayeredSamplePlan> {
    let graph = layered_resources_from_diagnostic(bytes, d, dependencies)?;
    let limits = DecodeLimits {
        encoded_bytes: 8 * 1024 * 1024,
        aggregate_rgba_bytes: 64 * 1024 * 1024,
        ..Default::default()
    };
    let mut total = 0usize;
    let mut opaque_images = Vec::new();
    let mut coverage_images = Vec::new();
    for (i, image) in graph.files.images.iter().enumerate() {
        let id = ImageId::new(u32::try_from(i).map_err(|_| TransferError::ResourceLimit)?);
        let source = Image {
            name: format!("source-image-{i}"),
            mime: match image.mime {
                "image/png" => ImageMime::Png,
                "image/jpeg" => ImageMime::Jpeg,
                _ => return refuse("unqualified layered image encoding"),
            },
            encoded: image.bytes.clone(),
            sha256: Some(image.sha256),
            dimensions: Some(image.dimensions),
        };
        let decoded = decode_contained_image(id, &source, &limits).map_err(|e| match e.kind {
            ImageErrorKind::Limit => TransferError::ResourceLimit,
            ImageErrorKind::UnsupportedFormat => {
                TransferError::Unsupported("unqualified layered image pixel format")
            }
            _ => TransferError::Invalid("layered image decode or source dimensions"),
        })?;
        total = total
            .checked_add(decoded.rgba().len())
            .filter(|n| *n <= limits.aggregate_rgba_bytes)
            .ok_or(TransferError::ResourceLimit)?;
        let (rgba, remainder) = decoded.rgba().as_chunks::<4>();
        if !remainder.is_empty() {
            return bad("layered image RGBA extent");
        }
        let mut min_coverage = 255u8;
        let mut max_coverage = 0u8;
        for p in rgba {
            min_coverage = min_coverage.min(p[3]);
            max_coverage = max_coverage.max(p[3]);
        }
        if min_coverage == 255 {
            // Fully opaque image: the existing qualified family, bit-for-bit.
            opaque_images.push(OpaqueImageProof {
                image: i,
                source_id: image.video_source_id,
                dimensions: decoded.dimensions,
                sha256: image.sha256,
                decoded_pixels: decoded.rgba().len() / 4,
            });
            continue;
        }
        // Bounded varying-alpha subset: EVERY texture sampling this image must
        // resolve straight-alpha flags. PremultiplyAlpha == 1 (or ambiguous
        // AlphaSource / non-neutral Texture alpha) keeps the typed refusal;
        // premultiplied data is never silently reinterpreted (N18).
        let samplers: Vec<&SourceFileTexture> = graph
            .files
            .textures
            .iter()
            .filter(|t| t.image == i)
            .collect();
        let mut provenance = "";
        let mut attested = true;
        for t in &samplers {
            match straight_alpha_attestation(d, t)? {
                Some(p) => {
                    if provenance.is_empty() {
                        provenance = p;
                    }
                }
                None => attested = false,
            }
        }
        if !attested {
            return refuse("varying layered image alpha not yet qualified");
        }
        coverage_images.push(ImageCoverageProof {
            image: i,
            source_id: image.video_source_id,
            dimensions: decoded.dimensions,
            sha256: image.sha256,
            decoded_pixels: decoded.rgba().len() / 4,
            min_coverage,
            max_coverage,
            straight_alpha_attested: !samplers.is_empty(),
            flag_provenance: if samplers.is_empty() { "" } else { provenance },
        });
    }
    let opaque_set: BTreeSet<usize> = opaque_images.iter().map(|p| p.image).collect();
    let coverage_set: BTreeSet<usize> = coverage_images.iter().map(|p| p.image).collect();
    let mut diffuse_draws = Vec::new();
    for binding in &graph.material_bindings {
        let Some(comp) = graph
            .composites
            .iter()
            .find(|c| c.source_id == binding.texture_source_id)
        else {
            continue;
        };
        if binding.property != b"DiffuseColor" {
            return refuse("layered non-diffuse material binding");
        }
        if comp
            .layers
            .first()
            .is_none_or(|l| l.alpha != 1. || !matches!(l.mode, 0 | 4))
        {
            return refuse("layered first opacity must be opaque");
        }
        if comp.layers.iter().any(|l| {
            !opaque_mode_supported(l.mode)
                || !(0. ..=1.).contains(&l.alpha)
                || (opaque_mode_requires_full_opacity(l.mode) && l.alpha != 1.)
        }) {
            return refuse("unqualified layered blend mode or opacity");
        }
        // Bounded varying-alpha subset gates: any layer sampling a
        // non-opaque image forces source-over-only modes and a proven fully
        // opaque first-layer image (opaque base, destination stays opaque).
        let layer_image = |l: &crate::layered_texture_source::LayerSource| {
            graph
                .files
                .textures
                .iter()
                .find(|t| t.source_index == l.texture && t.source_id == l.source_id)
                .map(|t| t.image)
        };
        if comp
            .layers
            .iter()
            .filter_map(layer_image)
            .any(|img| !opaque_set.contains(&img))
        {
            if comp.layers.iter().any(|l| !matches!(l.mode, 0 | 4)) {
                return refuse("varying layered alpha requires source-over modes");
            }
            let base_opaque = layer_image(
                comp.layers
                    .first()
                    .ok_or_else(|| TransferError::Invalid("empty layered composite"))?,
            )
            .is_some_and(|img| opaque_set.contains(&img));
            if !base_opaque {
                return refuse("varying layered base image must be opaque");
            }
        }
        let meshes = graph
            .uv_bindings
            .iter()
            .filter(|v| v.material_source_id == binding.material_source_id)
            .map(|v| v.mesh_source_id)
            .collect::<BTreeSet<_>>();
        if meshes.is_empty() {
            return refuse("layered material has no validated mesh UV binding");
        }
        for mesh in meshes {
            let mut layers = Vec::new();
            for l in &comp.layers {
                let t = graph
                    .files
                    .textures
                    .iter()
                    .find(|t| t.source_index == l.texture && t.source_id == l.source_id)
                    .ok_or(TransferError::Invalid("layered sample file identity"))?;
                let views = graph
                    .uv_bindings
                    .iter()
                    .filter(|v| {
                        v.mesh_source_id == mesh
                            && v.material_source_id == binding.material_source_id
                            && v.texture_source_id == t.source_id
                    })
                    .map(|v| (v.uv_index, v.uv_name.as_str()))
                    .collect::<BTreeSet<_>>();
                if views.len() != 1 {
                    return bad("ambiguous layer sample UV");
                }
                let (uv_index, uv_name) = views
                    .into_iter()
                    .next()
                    .ok_or(TransferError::Invalid("no layer sample UV"))?;
                if uv_index > 3 {
                    return refuse("layered sample UV channel extent");
                }
                if !opaque_set.contains(&t.image) && !coverage_set.contains(&t.image) {
                    return bad("layered sample image proof missing");
                }
                layers.push(DiffuseLayerSample {
                    mode: l.mode,
                    opacity: l.alpha,
                    texture_source_id: l.source_id,
                    texture_name: t.name.clone(),
                    image: t.image,
                    uv_index,
                    uv_name: uv_name.into(),
                    wrap: t.wrap,
                    uv_matrix: sampler(d, t)?,
                    min_mag_filter_unspecified: true,
                    coverage_from_texture: coverage_set.contains(&t.image),
                });
            }
            diffuse_draws.push(LayeredDiffuseDraw {
                material_source_id: binding.material_source_id,
                mesh_source_id: mesh,
                composite_source_id: comp.source_id,
                layers,
            });
        }
    }
    if diffuse_draws.is_empty() {
        return refuse("no qualified layered diffuse draw");
    }
    Ok(LayeredSamplePlan {
        graph,
        opaque_images,
        coverage_images,
        diffuse_draws,
    })
}

impl LayeredDiffuseDraw {
    /// Compose resolved common-linear color samples at one fragment. The
    /// caller still supplies separately sampled colors; no preflattener.
    /// Coverage-agnostic entry: every layer's effective image coverage is
    /// 1.0 (the fully opaque qualified family, bit-for-bit unchanged).
    pub fn composite_resolved_samples(&self, colors: &[[f64; 3]]) -> Result<PremultipliedSample> {
        if self.layers.iter().any(|layer| layer.coverage_from_texture) {
            return refuse("varying layered alpha requires explicit image coverage");
        }
        let coverage = vec![1.0; colors.len()];
        self.composite_resolved_samples_with_coverage(colors, &coverage)
    }
    /// Coverage-aware composition for the bounded varying-alpha subset.
    /// `coverage[i]` is layer i's effective image coverage at the fragment
    /// (decoded alpha / 255, already proven straight-alpha upstream). The
    /// effective factor stays `coverage * authored opacity` inside
    /// `composite_over_samples` (a = rgba[3] * opacity), algebraically
    /// identical to the fragment program's `coverage * opacity`. The
    /// full-coverage (separable) path keeps its exact opaque gates and
    /// refuses any partial coverage; the source-over path accumulates
    /// back-to-front with the W3C recurrence, destination alpha unchanged
    /// for the opaque-base subset.
    pub fn composite_resolved_samples_with_coverage(
        &self,
        colors: &[[f64; 3]],
        coverage: &[f64],
    ) -> Result<PremultipliedSample> {
        if self.layers.len() != colors.len() {
            return bad("layered fragment sample count");
        }
        if coverage.len() != colors.len() {
            return bad("layered fragment coverage count");
        }
        if self
            .layers
            .iter()
            .any(|l| opaque_mode_requires_full_opacity(l.mode))
        {
            if self
                .layers
                .first()
                .is_none_or(|l| !matches!(l.mode, 0 | 4) || l.opacity != 1.)
                || colors.iter().flatten().any(|v| !(0. ..=1.).contains(v))
                || coverage.iter().any(|v| *v != 1.)
            {
                return bad("layered opaque sample domain");
            }
            let mut rgb = [0.; 3];
            for (layer, color) in self.layers.iter().zip(colors) {
                if matches!(layer.mode, 0 | 4) && (0. ..=1.).contains(&layer.opacity) {
                    rgb = std::array::from_fn(|k| {
                        rgb[k] * (1. - layer.opacity) + color[k] * layer.opacity
                    });
                } else if layer.opacity == 1. {
                    rgb = separable_full_coverage(layer.mode, rgb, *color).ok_or(
                        TransferError::Unsupported("unqualified full coverage blend"),
                    )?;
                } else {
                    return refuse("unqualified layer opacity");
                }
            }
            return Ok(PremultipliedSample { rgb, alpha: 1. });
        }
        for v in coverage {
            if !(0. ..=1.).contains(v) {
                return bad("layered fragment coverage domain");
            }
        }
        if self
            .layers
            .iter()
            .zip(coverage)
            .any(|(l, cov)| !l.coverage_from_texture && *cov != 1.)
        {
            return bad("layered opaque image coverage");
        }
        let samples = self
            .layers
            .iter()
            .zip(colors)
            .zip(coverage)
            .map(|((l, c), cov)| LayerSample {
                mode: l.mode,
                opacity: l.opacity,
                rgba: [c[0], c[1], c[2], *cov],
            })
            .collect::<Vec<_>>();
        composite_over_samples(&samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_six_separable_skin_source_plans_match_independent_fixture_oracle() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/generic-layered-separable.json"
        ))
        .unwrap();
        let inputs = [
            (
                2,
                include_bytes!("../tests/fixtures/generic-layered-mode-2.fbx").as_slice(),
            ),
            (
                7,
                include_bytes!("../tests/fixtures/generic-layered-mode-7.fbx").as_slice(),
            ),
            (
                11,
                include_bytes!("../tests/fixtures/generic-layered-mode-11.fbx").as_slice(),
            ),
            (
                12,
                include_bytes!("../tests/fixtures/generic-layered-mode-12.fbx").as_slice(),
            ),
            (
                22,
                include_bytes!("../tests/fixtures/generic-layered-mode-22.fbx").as_slice(),
            ),
            (
                23,
                include_bytes!("../tests/fixtures/generic-layered-mode-23.fbx").as_slice(),
            ),
        ];
        for (mode, bytes) in inputs {
            let row = manifest["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["mode"] == mode)
                .unwrap();
            let triplet =
                |key: &str| -> [f64; 3] { std::array::from_fn(|k| row[key][k].as_f64().unwrap()) };
            let p = project_layered_sample_plan(bytes, None).unwrap();
            let [draw] = p.diffuse_draws.as_slice() else {
                panic!("one draw")
            };
            let [a, b] = draw.layers.as_slice() else {
                panic!("two layers")
            };
            assert_eq!([a.mode, b.mode], [0, mode]);
            assert_eq!([a.opacity, b.opacity], [1., 1.]);
            assert_eq!(
                [a.uv_name.as_str(), b.uv_name.as_str()],
                ["TextureUV", "DetailUV"]
            );
            let predicted = draw
                .composite_resolved_samples(&[triplet("linear_base"), triplet("linear_top")])
                .unwrap();
            for (got, expected) in predicted
                .rgb
                .into_iter()
                .zip(triplet("expected_linear_rgb"))
            {
                assert!((got - expected).abs() < 1e-14);
            }
            assert_eq!(predicted.alpha, 1.);
        }
    }
    #[test]
    fn actual_shared_video_two_independent_uv_layer_plan() {
        for (bytes,expected_first) in [
            (include_bytes!("../../fbx-loader/tests/fixtures/fixture-extended-texture-layered.fbx").as_slice(),0),
            (include_bytes!("../../fbx-loader/tests/fixtures/fixture-layered-combined-multi-uv.fbx").as_slice(),1),
        ]{
            let p=project_layered_sample_plan(bytes,None).unwrap();
            assert_eq!(p.opaque_images.len(),1);
            assert_eq!(p.opaque_images[0].decoded_pixels,4);
            let [draw]=p.diffuse_draws.as_slice() else{panic!("one actual composite draw")};
            let [a,b]=draw.layers.as_slice() else{panic!("two ordered samples")};
            assert_eq!([a.uv_index,b.uv_index],[expected_first,0]);
            assert_eq!([a.mode,b.mode],[0,4]);
            assert_eq!([a.opacity,b.opacity],[1.,0.35]);
            assert_eq!(a.image,b.image);
            assert_ne!(a.uv_matrix,b.uv_matrix);
            assert_eq!([a.wrap,b.wrap],[[1,1],[0,0]]);
            // Same two asymmetric image texels independently selected; the
            // sampling plan retains both UV matrices, does not flatten.
            let sampled=draw.composite_resolved_samples(&[[1.,0.,0.],[0.,1.,0.]]).unwrap();
            assert_eq!(sampled.straight_rgba(),[0.65,0.35,0.,1.]);
            assert!(a.min_mag_filter_unspecified&&b.min_mag_filter_unspecified);
            assert!(p.graph.material_bindings.iter().any(|b|b.property==b"SpecularFactor"));
        }
    }
    #[test]
    fn source_unqualified_overlay_or_missing_uv_refused_not_coerced() {
        for bytes in [
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layer-structure-mode-30-invalid.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layered-missing-child-uv.fbx").as_slice(),
        ]{assert!(project_layered_sample_plan(bytes,None).is_err());}
    }
}
