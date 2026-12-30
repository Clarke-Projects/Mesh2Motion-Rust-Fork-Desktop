//! Exact fixture-only material/texture attachment identity, not a shader,
//! texture sampler, external resource resolver or full editor scene.
use crate::node_graph::{GraphError, KnownGraphFixture};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, EdgeKind,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownMaterialFixture {
    Empty(KnownGraphFixture),
    Independent,
    Textured,
    Sampling,
    Variants,
    SharedVideo,
    DistinctVideo,
}
impl KnownMaterialFixture {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Empty(f)=>f.bytes(),
            Self::Independent=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-independent-material.fbx"),
            Self::Textured=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-textured.fbx"),
            Self::Sampling=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-texture-sampling.fbx"),
            Self::Variants=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-material-variants.fbx"),
            Self::SharedVideo=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-extended-texture-transform-shared.fbx"),
            Self::DistinctVideo=>include_bytes!("../../fbx-loader/tests/fixtures/fixture-extended-texture-distinct-video-identity.fbx"),
        }
    }
    fn profile(self) -> Option<&'static RawProfile> {
        let name = match self {
            Self::Empty(_) => return None,
            Self::Independent => "fixture-independent-material.fbx",
            Self::Textured => "fixture-textured.fbx",
            Self::Sampling => "fixture-texture-sampling.fbx",
            Self::Variants => "fixture-material-variants.fbx",
            Self::SharedVideo => "fixture-extended-texture-transform-shared.fbx",
            Self::DistinctVideo => "fixture-extended-texture-distinct-video-identity.fbx",
        };
        exact_material_profile(name)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawBlob {
    pub offset: usize,
    pub length: usize,
    pub sha256: [u8; 32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawMaterial {
    pub id: i64,
    pub record: usize,
    pub model_edge: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawTexture {
    pub id: i64,
    pub record: usize,
    pub material: i64,
    pub property: &'static [u8],
    pub material_edge: usize,
    pub video: i64,
    pub video_edge: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawVideo {
    pub id: i64,
    pub record: usize,
    /// Own raw Video metadata, not the Texture alias or an I/O instruction.
    /// Paths intentionally represented by exact byte lengths and SHA-256.
    pub filename: RawBlob,
    pub relative_filename: RawBlob,
    pub content: RawBlob,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawProfile {
    pub name: &'static str,
    pub sha256: [u8; 32],
    pub model: i64,
    pub model_record: usize,
    pub geometry: i64,
    pub geometry_record: usize,
    pub geometry_edge: usize,
    pub material_layer: usize,
    pub mapping_offset: usize,
    pub mapping: &'static [u8],
    pub reference_offset: usize,
    pub reference: &'static [u8],
    pub face_offset: usize,
    /// Original source mapping index array, not expanded/fabricated face values.
    pub slots: &'static [i32],
    pub materials: &'static [RawMaterial],
    pub textures: &'static [RawTexture],
    pub videos: &'static [RawVideo],
}
include!("material_fixture_data.rs");
pub(crate) fn exact_material_profile(name: &str) -> Option<&'static RawProfile> {
    RAW_MATERIAL_PROFILES.iter().find(|p| p.name == name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialWitness {
    pub raw: RawMaterial,
    pub raw_label: Vec<u8>,
    pub effective_index: usize,
    pub model_slot: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureWitness {
    pub raw: RawTexture,
    pub raw_label: Vec<u8>,
    pub effective_index: usize,
    pub codec_material_index: usize,
    pub codec_material_property: Vec<u8>,
    pub codec_shader_property: Vec<u8>,
    pub codec_embedded_payload_sha256: [u8; 32],
    pub codec_embedded_payload_length: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoWitness {
    pub raw: RawVideo,
    pub raw_label: Vec<u8>,
    /// Raw source Video relation only; the public codec supplies no Video ID.
    pub texture_sources: Vec<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialWitnessGraph {
    pub raw: RawProfile,
    pub effective_node_index: usize,
    pub effective_geometry_index: usize,
    pub materials: Vec<MaterialWitness>,
    pub textures: Vec<TextureWitness>,
    pub videos: Vec<VideoWitness>,
    pub codec_face_slots: Vec<u32>,
    pub face_material_sources: Vec<i64>,
}
#[derive(Debug)]
pub struct MaterialProjection {
    graph: Option<MaterialWitnessGraph>,
}
impl MaterialProjection {
    pub fn graph(&self) -> Option<&MaterialWitnessGraph> {
        self.graph.as_ref()
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
    pub const fn generic_material_supported(&self) -> bool {
        false
    }
}
fn evidence<T>(s: &'static str) -> Result<T, GraphError> {
    Err(GraphError::Evidence(s))
}
fn surface_kind(kind: &[u8]) -> bool {
    matches!(
        kind,
        b"Material" | b"Texture" | b"Video" | b"LayeredTexture"
    )
}

pub fn project_known_materials(
    fixture: KnownMaterialFixture,
    bytes: &[u8],
) -> Result<MaterialProjection, GraphError> {
    if fixture.bytes() != bytes {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    let graph = match fixture.profile() {
        Some(p) => {
            if <[u8; 32]>::from(Sha256::digest(bytes)) != p.sha256 {
                return evidence("material fixture manifest SHA differs");
            }
            Some(project_profile(p, &d)?)
        }
        None if matches!(fixture, KnownMaterialFixture::Empty(_)) => {
            if d.evidence.objects.iter().any(|o| surface_kind(&o.kind))
                || !d.scene.materials().is_empty()
                || !d.scene.textures().is_empty()
                || d.scene.nodes().iter().any(|n| !n.materials().is_empty())
                || d.scene.meshes().iter().any(|m| !m.materials().is_empty())
            {
                return evidence("unexpected material inventory on exact empty fixture");
            }
            None
        }
        None => return evidence("missing positive material fixture profile"),
    };
    Ok(MaterialProjection { graph })
}
pub(crate) fn project_profile(
    p: &RawProfile,
    d: &Diagnostic,
) -> Result<MaterialWitnessGraph, GraphError> {
    let s = &d.scene;
    let all_objects = d
        .evidence
        .objects
        .iter()
        .map(|o| (o.id.0, o))
        .collect::<BTreeMap<_, _>>();
    if all_objects.len() != d.evidence.objects.len()
        || s.materials().len() != p.materials.len()
        || s.textures().len() != p.textures.len()
        || s.meshes().len() != 1
        || d.meshes.len() != 1
        || s.nodes().len() != 2
        || d.nodes.len() != 2
    {
        return evidence("material fixture source/effective inventory differs");
    }
    if !s.warnings().is_empty() || !s.unsupported().is_empty() {
        return Err(GraphError::Unsupported(
            "material fixture converter warning/unsupported object",
        ));
    }
    let object = |id: i64, kind: &[u8], offset: usize| -> Result<&raw::Object, GraphError> {
        all_objects
            .get(&id)
            .copied()
            .filter(|o| o.kind == kind && o.record_offset == offset)
            .ok_or(GraphError::Evidence(
                "missing exact raw material geometry/object identity",
            ))
    };
    let model = object(p.model, b"Model", p.model_record)?;
    let geometry = object(p.geometry, b"Geometry", p.geometry_record)?;
    if model.subtype != b"Mesh" || geometry.subtype != b"Mesh" {
        return evidence("unqualified model or geometry type");
    }
    let node = &s.nodes()[1];
    let mesh = &s.meshes()[0];
    if node.source_id() != Some(p.model)
        || d.nodes[1].source.map(|x| x.0) != Some(p.model)
        || node.mesh() != Some(0)
        || mesh.source_id() != Some(p.geometry)
        || d.meshes[0].source.0 != p.geometry
        || mesh.instances() != [1]
        || d.meshes[0].instances != [1]
    {
        return evidence("material exact geometry/model attachment differs");
    }
    let mut consumed = BTreeSet::new();
    let mut edge = |from: i64, to: i64, kind: EdgeKind, offset: usize| -> Result<(), GraphError> {
        if d.evidence
            .edges
            .iter()
            .filter(|e| {
                e.from.0 == from && e.to.0 == to && e.kind == kind && e.record_offset == offset
            })
            .count()
            != 1
            || !consumed.insert(offset)
        {
            return evidence("missing/ambiguous expected raw material edge");
        }
        Ok(())
    };
    edge(p.geometry, p.model, EdgeKind::Object, p.geometry_edge)?;
    let mut materials = Vec::new();
    let slots = node.materials();
    if slots != mesh.materials() || slots.len() != p.materials.len() {
        return evidence("node and mesh material slot orders differ");
    }
    let mut seen = BTreeSet::new();
    for (slot, (&mi, m)) in slots.iter().zip(p.materials).enumerate() {
        let actual = s
            .materials()
            .get(mi)
            .ok_or(GraphError::Evidence("missing actual material"))?;
        let source = object(m.id, b"Material", m.record)?;
        edge(m.id, p.model, EdgeKind::Object, m.model_edge)?;
        if actual.source_id() != Some(m.id) || !seen.insert(mi) {
            return evidence("source material slot identity differs");
        }
        materials.push(MaterialWitness {
            raw: *m,
            raw_label: source.label.clone(),
            effective_index: mi,
            model_slot: slot,
        });
    }
    let faces = qualify_face_slots(
        p,
        mesh.num_vertices(),
        mesh.faces().len(),
        mesh.face_material(),
    )?;
    let face_material_sources = faces
        .iter()
        .map(|&slot| materials[slot as usize].raw.id)
        .collect();
    let mut textures = Vec::new();
    let mut seen_tex = BTreeSet::new();
    for t in p.textures {
        let source = object(t.id, b"Texture", t.record)?;
        edge(
            t.id,
            t.material,
            EdgeKind::Property(t.property.to_vec()),
            t.material_edge,
        )?;
        edge(t.video, t.id, EdgeKind::Object, t.video_edge)?;
        let material =
            materials
                .iter()
                .find(|m| m.raw.id == t.material)
                .ok_or(GraphError::Evidence(
                    "texture target source material absent",
                ))?;
        let matching = s
            .textures()
            .iter()
            .enumerate()
            .filter(|(_, t2)| t2.source_id() == Some(t.id))
            .collect::<Vec<_>>();
        let [(ti, actual)] = matching.as_slice() else {
            return evidence("missing/ambiguous actual texture source identity");
        };
        if actual.is_layered() || !actual.layers().is_empty() || !seen_tex.insert(*ti) {
            return evidence("unqualified or ambiguous file texture");
        }
        let attached = s.materials()[material.effective_index]
            .textures()
            .iter()
            .filter(|a| a.texture == *ti && a.material_prop == t.property)
            .collect::<Vec<_>>();
        let [attachment] = attached.as_slice() else {
            return evidence("actual texture attachment property differs");
        };
        let raw_video = p
            .videos
            .iter()
            .find(|v| v.id == t.video)
            .ok_or(GraphError::Evidence("raw Video object absent"))?;
        object(raw_video.id, b"Video", raw_video.record)?;
        let digest = qualify_payload(raw_video, actual.content())?;
        textures.push(TextureWitness {
            raw: *t,
            raw_label: source.label.clone(),
            effective_index: *ti,
            codec_material_index: material.effective_index,
            codec_material_property: attachment.material_prop.clone(),
            codec_shader_property: attachment.shader_prop.clone(),
            codec_embedded_payload_sha256: digest,
            codec_embedded_payload_length: actual.content().len(),
        });
    }
    for m in &materials {
        let mut expected = textures
            .iter()
            .filter(|t| t.raw.material == m.raw.id)
            .collect::<Vec<_>>();
        expected.sort_by_key(|t| t.raw.material_edge);
        let bindings = s.materials()[m.effective_index].textures();
        if bindings.len() != expected.len()
            || bindings
                .iter()
                .zip(expected)
                .any(|(a, t)| a.texture != t.effective_index || a.material_prop != t.raw.property)
        {
            return evidence("actual material attachment order/inventory differs");
        }
    }
    let mut videos = Vec::new();
    for v in p.videos {
        let source = object(v.id, b"Video", v.record)?;
        let mut linked = textures
            .iter()
            .filter(|t| t.raw.video == v.id)
            .collect::<Vec<_>>();
        linked.sort_by_key(|t| t.raw.video_edge);
        if linked.is_empty() {
            return evidence("unassociated Video object");
        }
        videos.push(VideoWitness {
            raw: *v,
            raw_label: source.label.clone(),
            texture_sources: linked.iter().map(|t| t.raw.id).collect(),
        });
    }
    let ids = materials
        .iter()
        .map(|m| m.raw.id)
        .chain(textures.iter().map(|t| t.raw.id))
        .chain(videos.iter().map(|v| v.raw.id))
        .collect::<BTreeSet<_>>();
    let actual_ids = d
        .evidence
        .objects
        .iter()
        .filter(|o| surface_kind(&o.kind))
        .map(|o| o.id.0)
        .collect::<BTreeSet<_>>();
    if ids != actual_ids
        || ids.len() != materials.len() + textures.len() + videos.len()
        || d.evidence.edges.iter().any(|e| {
            (ids.contains(&e.from.0) || ids.contains(&e.to.0))
                && !consumed.contains(&e.record_offset)
        })
    {
        return evidence("extra/unassociated/ambiguous source surface object or edge");
    }
    Ok(MaterialWitnessGraph {
        raw: *p,
        effective_node_index: 1,
        effective_geometry_index: 0,
        materials,
        textures,
        videos,
        codec_face_slots: faces,
        face_material_sources,
    })
}

fn qualify_payload(v: &RawVideo, payload: &[u8]) -> Result<[u8; 32], GraphError> {
    let digest = Sha256::digest(payload).into();
    if payload.is_empty() || payload.len() != v.content.length || digest != v.content.sha256 {
        return evidence("embedded linked Video payload differs or external");
    }
    Ok(digest)
}
fn qualify_face_slots(
    p: &RawProfile,
    points: usize,
    face_count: usize,
    actual: &[u32],
) -> Result<Vec<u32>, GraphError> {
    if points == 0 || face_count == 0 || p.reference != b"IndexToDirect" {
        return evidence("unqualified raw material face mapping");
    }
    let wanted = match p.mapping {
        b"ByPolygon" if p.slots.len() == face_count => p.slots.to_vec(),
        b"AllSame" if p.slots.len() == 1 => vec![p.slots[0]; face_count],
        _ => return evidence("unqualified material face mapping cardinality"),
    };
    let wanted = wanted
        .into_iter()
        .map(|i| {
            u32::try_from(i)
                .ok()
                .filter(|i| (*i as usize) < p.materials.len())
                .ok_or(GraphError::Evidence(
                    "source material face slot out of range",
                ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if wanted != actual {
        return evidence("actual polygon/material slot mapping differs");
    }
    Ok(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn internal_mutated_edge_payload_and_face_controls_fail_closed() {
        let f = KnownMaterialFixture::Independent;
        let p = f.profile().unwrap();
        let mut d = raw::acquire(f.bytes()).unwrap();
        assert!(project_profile(p, &d).is_ok());
        let at = d
            .evidence
            .edges
            .iter()
            .position(|e| e.record_offset == p.textures[0].video_edge)
            .unwrap();
        d.evidence.edges.push(d.evidence.edges[at].clone());
        assert!(project_profile(p, &d).is_err());
        d.evidence.edges.pop();
        d.evidence.edges[at].from.0 = p.materials[0].id;
        assert!(project_profile(p, &d).is_err());
        assert!(qualify_payload(&p.videos[0], &[]).is_err());
        assert!(qualify_payload(&p.videos[0], &vec![0; p.videos[0].content.length]).is_err());
        assert!(qualify_face_slots(p, 4, 2, &[1, 0]).is_err());
        let mut changed = *p;
        changed.slots = &[0, 2];
        assert!(qualify_face_slots(&changed, 4, 2, &[0, 2]).is_err());
    }
}
