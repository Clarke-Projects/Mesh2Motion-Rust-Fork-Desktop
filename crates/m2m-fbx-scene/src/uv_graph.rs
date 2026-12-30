//! Exact known-fixture indexed UV/corner-domain and texture→UV binding.
//! Source sampler metadata is retained separately from actual codec getters.
//! No generalized UV mapping, shader, texture sampling or material conversion.
use crate::material_graph::{
    exact_material_profile, project_profile, KnownMaterialFixture, MaterialWitnessGraph,
};
use crate::node_graph::GraphError;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{self as raw, Diagnostic};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownUvFixture {
    Independent,
    Textured,
    Sampling,
    Variants,
    SharedVideo,
    DistinctVideo,
    MultiUv,
}
impl KnownUvFixture {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Independent=>KnownMaterialFixture::Independent.bytes(),
            Self::Textured=>KnownMaterialFixture::Textured.bytes(),
            Self::Sampling=>KnownMaterialFixture::Sampling.bytes(),
            Self::Variants=>KnownMaterialFixture::Variants.bytes(),
            Self::SharedVideo=>KnownMaterialFixture::SharedVideo.bytes(),
            Self::DistinctVideo=>KnownMaterialFixture::DistinctVideo.bytes(),
            Self::MultiUv=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-extended-texture-multi-uv.fbx"),
        }
    }
    pub(crate) const fn filename(self) -> &'static str {
        match self {
            Self::Independent => "fixture-independent-material.fbx",
            Self::Textured => "fixture-textured.fbx",
            Self::Sampling => "fixture-texture-sampling.fbx",
            Self::Variants => "fixture-material-variants.fbx",
            Self::SharedVideo => "fixture-extended-texture-transform-shared.fbx",
            Self::DistinctVideo => "fixture-extended-texture-distinct-video-identity.fbx",
            Self::MultiUv => "fixture-extended-texture-multi-uv.fbx",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawSampler {
    /// Source property record offset/value. None means genuinely absent from
    /// that object; template facts are kept in a different record.
    pub uv_set: Option<(usize, &'static [u8])>,
    pub wrap: [Option<(usize, i32)>; 2],
    pub translation: Option<(usize, [u64; 3])>,
    pub rotation: Option<(usize, [u64; 3])>,
    pub scaling: Option<(usize, [u64; 3])>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawTextureUv {
    pub id: i64,
    pub sampler: RawSampler,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawUvSet {
    pub typed_index: i32,
    pub layer_index: i32,
    pub layer_record: usize,
    pub layer_element_record: usize,
    pub typed_index_record: usize,
    pub record: usize,
    pub name_offset: usize,
    pub name: &'static [u8],
    pub mapping_offset: usize,
    pub mapping: &'static [u8],
    pub reference_offset: usize,
    pub reference: &'static [u8],
    pub value_offset: usize,
    pub index_offset: usize,
    pub uv_bits: &'static [u64],
    pub indices: &'static [i32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawUvProfile {
    pub name: &'static str,
    pub geometry: i64,
    pub position_offset: usize,
    pub point_count: usize,
    pub polygon_offset: usize,
    pub polygon: &'static [i32],
    pub template: RawSampler,
    pub sets: &'static [RawUvSet],
    pub textures: &'static [RawTextureUv],
}
include!("uv_fixture_data.rs");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UvWitness {
    pub raw: RawUvSet,
    pub codec_set_index: usize,
    pub codec_pool_bits: Vec<[u64; 2]>,
    pub codec_corner_indices: Vec<u32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvBindingEvidence {
    ExplicitNamed,
    /// Source object omits UVSet; exact template uses the default sentinel and
    /// codec observes a default sentinel; only one known named UV exists.
    UniqueDefaultSet,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureUvWitness {
    pub raw: RawTextureUv,
    pub codec_texture_index: usize,
    pub codec_uv_name: String,
    pub codec_wrap: [i64; 2],
    pub bound_set_index: usize,
    pub binding: UvBindingEvidence,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriangleCornerWitness {
    /// Actual converter triangles in polygon-corner order, not an authored
    /// triangle for source n-gons and never a control-point index.
    pub polygon: usize,
    pub corners: [u32; 3],
    pub material_source: i64,
}
#[derive(Debug)]
pub struct UvProjection {
    raw: RawUvProfile,
    material: MaterialWitnessGraph,
    corner_to_point: Vec<u32>,
    polygons: Vec<(u32, u32)>,
    triangles: Vec<TriangleCornerWitness>,
    sets: Vec<UvWitness>,
    texture_bindings: Vec<TextureUvWitness>,
}
impl UvProjection {
    pub fn raw(&self) -> &RawUvProfile {
        &self.raw
    }
    pub fn material(&self) -> &MaterialWitnessGraph {
        &self.material
    }
    pub fn corner_to_point(&self) -> &[u32] {
        &self.corner_to_point
    }
    pub fn polygons(&self) -> &[(u32, u32)] {
        &self.polygons
    }
    pub fn triangles(&self) -> &[TriangleCornerWitness] {
        &self.triangles
    }
    pub fn sets(&self) -> &[UvWitness] {
        &self.sets
    }
    pub fn texture_bindings(&self) -> &[TextureUvWitness] {
        &self.texture_bindings
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
    pub const fn generic_uv_supported(&self) -> bool {
        false
    }
    pub const fn mapping_evaluation_supported(&self) -> bool {
        false
    }
}
fn evidence<T>(s: &'static str) -> Result<T, GraphError> {
    Err(GraphError::Evidence(s))
}
pub fn project_known_uv(fixture: KnownUvFixture, bytes: &[u8]) -> Result<UvProjection, GraphError> {
    if fixture.bytes() != bytes {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    project_acquired_uv(fixture, bytes, &d)
}

pub(crate) fn project_acquired_uv(
    fixture: KnownUvFixture,
    bytes: &[u8],
    d: &Diagnostic,
) -> Result<UvProjection, GraphError> {
    if fixture.bytes() != bytes {
        return Err(GraphError::UnapprovedBytes);
    }
    let material = exact_material_profile(fixture.filename()).ok_or(GraphError::Evidence(
        "missing exact UV fixture material profile",
    ))?;
    if <[u8; 32]>::from(Sha256::digest(bytes)) != material.sha256 {
        return evidence("UV fixture SHA differs");
    }
    let material = project_profile(material, d)?;
    let p = RAW_UV_PROFILES
        .iter()
        .find(|p| p.name == fixture.filename())
        .ok_or(GraphError::Evidence("missing exact source UV profile"))?;
    project_uv(p, material, d)
}
fn project_uv(
    p: &RawUvProfile,
    material: MaterialWitnessGraph,
    d: &Diagnostic,
) -> Result<UvProjection, GraphError> {
    let mesh = &d.scene.meshes()[material.effective_geometry_index];
    if mesh.source_id() != Some(p.geometry)
        || material.raw.geometry != p.geometry
        || mesh.num_vertices() != p.point_count
    {
        return evidence("UV geometry/control-point identity differs");
    }
    let (corner_to_point, polygons) = source_polygons(p)?;
    if mesh.positions().indices() != corner_to_point
        || mesh.num_corners() != corner_to_point.len()
        || mesh
            .faces()
            .iter()
            .map(|f| (f.begin, f.count))
            .collect::<Vec<_>>()
            != polygons
    {
        return evidence("actual codec polygon/corner/control-point mapping differs");
    }
    let triangles =
        qualify_triangles(&polygons, mesh.triangles(), &material.face_material_sources)?;
    if mesh.uv_sets().len() != p.sets.len() || p.sets.is_empty() {
        return evidence("source/effective UV set inventory differs");
    }
    let mut names = BTreeSet::new();
    let mut sets = Vec::new();
    for (i, (raw, codec)) in p.sets.iter().zip(mesh.uv_sets()).enumerate() {
        if raw.typed_index != i as i32
            || raw.layer_index != i as i32
            || raw.name.is_empty()
            || !names.insert(raw.name)
            || raw.name != codec.name().as_bytes()
            || raw.mapping != b"ByPolygonVertex"
            || raw.reference != b"IndexToDirect"
        {
            return evidence("UV source layer name/index/order/mapping differs");
        }
        let uv = codec.uv();
        let indices = qualify_uv_set(raw, uv.values(), uv.indices(), corner_to_point.len())?;
        sets.push(UvWitness {
            raw: *raw,
            codec_set_index: i,
            codec_pool_bits: uv.values().iter().map(|v| v.map(f64::to_bits)).collect(),
            codec_corner_indices: indices,
        });
    }
    if p.textures.len() != material.textures.len() {
        return evidence("texture UV attachment inventory differs");
    }
    let mut seen = BTreeSet::new();
    let mut texture_bindings = Vec::new();
    for raw in p.textures {
        let t = material
            .textures
            .iter()
            .find(|t| t.raw.id == raw.id)
            .ok_or(GraphError::Evidence("missing exact texture UV source ID"))?;
        let codec = &d.scene.textures()[t.effective_index];
        if !seen.insert(raw.id) || codec.source_id() != Some(raw.id) {
            return evidence("duplicate texture UV source ID");
        }
        let (bound_set_index, binding) = qualify_binding(
            &raw.sampler,
            &p.template,
            &sets,
            codec.uv_set(),
            codec.wrap(),
        )?;
        texture_bindings.push(TextureUvWitness {
            raw: *raw,
            codec_texture_index: t.effective_index,
            codec_uv_name: codec.uv_set().to_owned(),
            codec_wrap: codec.wrap(),
            bound_set_index,
            binding,
        });
    }
    Ok(UvProjection {
        raw: *p,
        material,
        corner_to_point,
        polygons,
        triangles,
        sets,
        texture_bindings,
    })
}
type SourcePolygons = (Vec<u32>, Vec<(u32, u32)>);
fn source_polygons(p: &RawUvProfile) -> Result<SourcePolygons, GraphError> {
    let mut indices = Vec::new();
    let mut faces = Vec::new();
    let mut begin = 0u32;
    for &raw in p.polygon {
        let end = raw < 0;
        let point = if end {
            raw.checked_neg()
                .and_then(|i| i.checked_sub(1))
                .ok_or(GraphError::Evidence("polygon index overflow"))?
        } else {
            raw
        };
        if point as usize >= p.point_count {
            return evidence("polygon control-point index out of range");
        }
        indices.push(point as u32);
        if end {
            let end = u32::try_from(indices.len())
                .map_err(|_| GraphError::Evidence("polygon count overflow"))?;
            let count = end - begin;
            if count < 3 {
                return evidence("polygon has too few corners");
            }
            faces.push((begin, count));
            begin = end;
        }
    }
    if begin as usize != indices.len() || faces.is_empty() {
        return evidence("unterminated or empty polygon list");
    }
    Ok((indices, faces))
}
fn qualify_triangles(
    polygons: &[(u32, u32)],
    actual: &[u32],
    material: &[i64],
) -> Result<Vec<TriangleCornerWitness>, GraphError> {
    if polygons.len() != material.len() {
        return evidence("triangle material/face cardinality differs");
    }
    let mut triangles = Vec::new();
    let mut start = 0usize;
    for (polygon, (&(begin, count), &material_source)) in polygons.iter().zip(material).enumerate()
    {
        let length = (count as usize)
            .checked_sub(2)
            .and_then(|n| n.checked_mul(3))
            .ok_or(GraphError::Evidence("invalid polygon triangle extent"))?;
        let end = start
            .checked_add(length)
            .ok_or(GraphError::Evidence("triangle corner extent overflow"))?;
        let limit = begin
            .checked_add(count)
            .ok_or(GraphError::Evidence("polygon corner extent overflow"))?;
        let span = actual
            .get(start..end)
            .ok_or(GraphError::Evidence("codec triangle corner extent differs"))?;
        for &corners in span.as_chunks::<3>().0 {
            if corners.iter().any(|&i| i < begin || i >= limit)
                || corners[0] == corners[1]
                || corners[0] == corners[2]
                || corners[1] == corners[2]
            {
                return evidence("codec triangle crosses face or repeats a corner");
            }
            triangles.push(TriangleCornerWitness {
                polygon,
                corners,
                material_source,
            });
        }
        start = end;
    }
    if start != actual.len() {
        return evidence("extra codec triangle corner data");
    }
    Ok(triangles)
}
fn qualify_uv_set(
    raw: &RawUvSet,
    values: &[[f64; 2]],
    actual_indices: &[u32],
    corners: usize,
) -> Result<Vec<u32>, GraphError> {
    if raw.uv_bits.len() != values.len() * 2
        || raw.indices.len() != corners
        || actual_indices.len() != corners
        || !values.iter().flatten().all(|v| v.is_finite())
        || values
            .iter()
            .flat_map(|v| v.iter().map(|x| x.to_bits()))
            .ne(raw.uv_bits.iter().copied())
    {
        return evidence("exact source UV pool/corner extent or bits differ");
    }
    let indices = raw
        .indices
        .iter()
        .map(|&i| {
            u32::try_from(i)
                .ok()
                .filter(|&i| (i as usize) < values.len())
                .ok_or(GraphError::Evidence("UV corner index out of pool"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if indices != actual_indices {
        return evidence("codec UV corner index differs");
    }
    Ok(indices)
}
fn qualify_binding(
    raw: &RawSampler,
    template: &RawSampler,
    sets: &[UvWitness],
    codec_name: &str,
    codec_wrap: [i64; 2],
) -> Result<(usize, UvBindingEvidence), GraphError> {
    // Exact wraps are source explicit where present, otherwise the retained
    // file texture template. Actual getter compared; mapping vectors are raw
    // only because the public codec exposes no transform getter.
    for (i, observed) in codec_wrap.iter().copied().enumerate() {
        let Some((_, wrap)) = raw.wrap[i].or(template.wrap[i]) else {
            return evidence("wrap source/template facts absent");
        };
        if !matches!(wrap, 0 | 1) || observed != i64::from(wrap) {
            return evidence("source/codec wrap mode differs");
        }
    }
    for field in [
        raw.translation,
        raw.rotation,
        raw.scaling,
        template.translation,
        template.rotation,
        template.scaling,
    ]
    .into_iter()
    .flatten()
    {
        if !field.1.into_iter().map(f64::from_bits).all(f64::is_finite) {
            return evidence("nonfinite raw mapping vector");
        }
    }
    if let Some((_, name)) = raw.uv_set {
        if codec_name.as_bytes() != name {
            return evidence("explicit texture UV name differs in codec");
        }
        let matching = sets
            .iter()
            .filter(|s| s.raw.name == name)
            .collect::<Vec<_>>();
        let [set] = matching.as_slice() else {
            return evidence("missing or ambiguous explicit UV binding");
        };
        return Ok((set.codec_set_index, UvBindingEvidence::ExplicitNamed));
    }
    let [set] = sets else {
        return evidence("unnamed texture UV with multiple possible source sets");
    };
    if template.uv_set.map(|(_, v)| v) != Some(b"default".as_slice())
        || !matches!(codec_name, "" | "default")
    {
        return evidence("unqualified default texture UV binding");
    }
    Ok((set.codec_set_index, UvBindingEvidence::UniqueDefaultSet))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutated_uv_index_triangle_and_binding_controls_refuse() {
        let f = KnownUvFixture::MultiUv;
        let p = project_known_uv(f, f.bytes()).unwrap();
        let u = &p.sets()[0];
        let values = u
            .codec_pool_bits
            .iter()
            .map(|v| v.map(f64::from_bits))
            .collect::<Vec<_>>();
        let mut bad = u.codec_corner_indices.clone();
        bad[0] = 999;
        assert!(qualify_uv_set(&u.raw, &values, &bad, p.corner_to_point().len()).is_err());
        let mut bad = p
            .triangles()
            .iter()
            .flat_map(|t| t.corners)
            .collect::<Vec<_>>();
        bad[0] = 3;
        assert!(
            qualify_triangles(p.polygons(), &bad, &p.material().face_material_sources).is_err()
        );
        let t = &p.texture_bindings()[0];
        let mut bad = t.raw.sampler;
        bad.uv_set = Some((1, b"MissingLayer"));
        assert!(qualify_binding(
            &bad,
            &p.raw().template,
            p.sets(),
            "MissingLayer",
            t.codec_wrap
        )
        .is_err());
        bad.uv_set = None;
        assert!(
            qualify_binding(&bad, &p.raw().template, p.sets(), "default", t.codec_wrap).is_err()
        );
        assert!(qualify_binding(
            &t.raw.sampler,
            &p.raw().template,
            p.sets(),
            &t.codec_uv_name,
            [999, 0]
        )
        .is_err());
    }
}
