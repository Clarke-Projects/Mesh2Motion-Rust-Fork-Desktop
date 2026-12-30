//! Private static FBX editor transfer; only the independently qualified
//! exact-fixture entrypoint can enter this initial route. No filesystem/network,
//! fallback parser, user-scene mutation, fabricated bind/material or animation.
use m2m_fbx_scene::static_editor;
pub mod transfer_morphs;
use m2m_scene::{Primitive, ValidatedScene};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const MAX_INPUT: usize = 16 * 1024 * 1024;
const MAX_CORNERS: usize = 250_000;
const MAX_NODES: usize = 4096;

#[derive(Debug)]
pub enum TransferError {
    ResourceLimit,
    Source(static_editor::ImportError),
    Unsupported(&'static str),
    Invalid(&'static str),
}
impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ResourceLimit => write!(f, "RESOURCE_LIMIT: private FBX transfer"),
            Self::Source(e) => write!(f, "FBX_SOURCE_REFUSED: {e:?}"),
            Self::Unsupported(e) => write!(f, "UNSUPPORTED_FBX_EDITOR_SCOPE: {e}"),
            Self::Invalid(e) => write!(f, "INVALID_FBX_TRANSFER: {e}"),
        }
    }
}
impl std::error::Error for TransferError {}

#[derive(Debug, Serialize)]
pub struct StaticTransfer {
    pub schema_version: u32,
    pub source_sha256: String,
    pub nodes: Vec<TransferNode>,
    pub roots: Vec<usize>,
    pub meshes: Vec<TransferMesh>,
}
#[derive(Debug, Serialize)]
pub struct TransferNode {
    pub name: String,
    pub source_id: Option<String>,
    pub parent: Option<usize>,
    pub local: [f64; 12],
    pub mesh: Option<usize>,
    pub geometry_to_node: Option<[f64; 12]>,
}
#[derive(Debug, Serialize)]
pub struct TransferMesh {
    pub name: String,
    pub primitives: Vec<TransferPrimitive>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub morph_slots: Vec<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_morph_weights: Option<Vec<f64>>,
}
#[derive(Debug, Serialize)]
pub struct TransferPrimitive {
    /// Expanded in source triangle order to preserve seams and winding.
    pub positions: Vec<[f64; 3]>,
    pub normals: Option<Vec<[f64; 3]>>,
    pub uvs: Vec<TransferUv>,
    /// Linear working RGB + authored opaque alpha, expanded with the same
    /// source corner order. Canonical source retains the original sRGB rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<Vec<[f64; 4]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangents: Option<Vec<[f64; 4]>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub morph_targets: Vec<crate::transfer_morphs::TransferMorphTarget>,
}
#[derive(Debug, Serialize)]
pub struct TransferUv {
    pub set: u16,
    pub name: String,
    pub values: Vec<[f64; 2]>,
}

fn primitive(
    p: &Primitive,
    budget: &mut usize,
    allow_material: bool,
    allow_morphs: bool,
    morph_budget: &mut usize,
) -> Result<TransferPrimitive, TransferError> {
    if (!allow_material && p.material.is_some()) || (!allow_morphs && !p.morph_targets.is_empty()) {
        return Err(TransferError::Unsupported(
            "material/morph not yet represented",
        ));
    }
    let count = p
        .triangles
        .len()
        .checked_mul(3)
        .ok_or(TransferError::ResourceLimit)?;
    *budget = budget
        .checked_add(count)
        .filter(|n| *n <= MAX_CORNERS)
        .ok_or(TransferError::ResourceLimit)?;
    if p.uv_sets.len() > 4 {
        return Err(TransferError::Unsupported(
            "too many UV sets for first host transfer",
        ));
    }
    let color_source = match p.color_sets.as_slice() {
        [] => None,
        [c] if c.set == 0
            && c.color_space == m2m_scene::ColorSpace::Srgb
            && c.corners.iter().all(|v| {
                v[3] == 1. && v.iter().all(|n| n.is_finite() && (0. ..=1.).contains(n))
            }) =>
        {
            Some(c)
        }
        _ => {
            return Err(TransferError::Unsupported(
                "source vertex colors require one opaque sRGB set",
            ));
        }
    };
    let mut colors = color_source.map(|_| Vec::with_capacity(count));
    let mut tangents = p
        .corner_tangents
        .as_ref()
        .map(|_| Vec::with_capacity(count));
    let mut positions = Vec::with_capacity(count);
    let mut normals = p.corner_normals.as_ref().map(|_| Vec::with_capacity(count));
    let mut uvs = p
        .uv_sets
        .iter()
        .map(|u| TransferUv {
            set: u.set,
            name: u.name.clone(),
            values: Vec::with_capacity(count),
        })
        .collect::<Vec<_>>();
    for triangle in &p.triangles {
        for &corner in triangle {
            let ci = corner as usize;
            let position_index =
                *p.corner_to_position
                    .get(ci)
                    .ok_or(TransferError::Invalid("triangle corner"))? as usize;
            positions.push(
                *p.positions
                    .get(position_index)
                    .ok_or(TransferError::Invalid("position index"))?,
            );
            if let (Some(dst), Some(src)) = (&mut normals, &p.corner_normals) {
                dst.push(*src.get(ci).ok_or(TransferError::Invalid("normal index"))?);
            }
            if let (Some(dst), Some(src)) = (&mut tangents, &p.corner_tangents) {
                let v = *src.get(ci).ok_or(TransferError::Invalid("tangent index"))?;
                if v.iter().any(|n| !n.is_finite()) || v[3].abs() != 1. {
                    return Err(TransferError::Invalid("invalid source tangent frame"));
                }
                dst.push(v);
            }
            if let (Some(dst), Some(src)) = (&mut colors, color_source) {
                let [r, g, b, a] = *src
                    .corners
                    .get(ci)
                    .ok_or(TransferError::Invalid("color index"))?;
                dst.push([
                    generic_skin_scene::srgb(r),
                    generic_skin_scene::srgb(g),
                    generic_skin_scene::srgb(b),
                    a,
                ]);
            }
            for (dst, src) in uvs.iter_mut().zip(&p.uv_sets) {
                dst.values.push(
                    *src.corners
                        .get(ci)
                        .ok_or(TransferError::Invalid("UV index"))?,
                );
            }
        }
    }
    Ok(TransferPrimitive {
        positions,
        normals,
        uvs,
        colors,
        tangents,
        morph_targets: crate::transfer_morphs::transfer_morphs(p, morph_budget)?,
    })
}

pub fn project_static(
    scene: &ValidatedScene,
    source_sha256: String,
) -> Result<StaticTransfer, TransferError> {
    project_geometry(scene, source_sha256, false, false)
}
fn project_geometry(
    scene: &ValidatedScene,
    source_sha256: String,
    allow_material: bool,
    allow_skin: bool,
) -> Result<StaticTransfer, TransferError> {
    project_geometry_with_morphs(scene, source_sha256, allow_material, allow_skin, false)
}
fn project_geometry_with_morphs(
    scene: &ValidatedScene,
    source_sha256: String,
    allow_material: bool,
    allow_skin: bool,
    allow_morphs: bool,
) -> Result<StaticTransfer, TransferError> {
    let s = scene.scene();
    if s.nodes.len() > MAX_NODES || s.meshes.len() > MAX_NODES || s.primitives.len() > MAX_NODES {
        return Err(TransferError::ResourceLimit);
    }
    if (!allow_skin && (!s.skins.is_empty() || !s.bindings.is_empty()))
        || (!allow_skin && !s.clips.is_empty())
        || (!allow_material
            && (!s.materials.is_empty()
                || !s.textures.is_empty()
                || !s.images.is_empty()
                || !s.samplers.is_empty()))
        || s.roots.len() != 1
    {
        return Err(TransferError::Unsupported(
            "static unmaterialed single-scene support only",
        ));
    }
    let mut nodes = Vec::with_capacity(s.nodes.len());
    for n in &s.nodes {
        if n.instance
            .as_ref()
            .is_some_and(|i| (!allow_skin && i.binding.is_some()) || i.morph_weights.is_some())
        {
            return Err(TransferError::Unsupported("skin or morph instance"));
        }
        nodes.push(TransferNode {
            name: n.name.clone(),
            source_id: n.source_id.clone(),
            parent: n.parent.map(|p| p.index()),
            local: n.local.0,
            mesh: n.instance.as_ref().map(|i| i.mesh.index()),
            geometry_to_node: n.instance.as_ref().map(|i| i.geometry_to_node.0),
        });
    }
    let mut budget = 0;
    let mut morph_budget = 0;
    let mut meshes = Vec::with_capacity(s.meshes.len());
    for m in &s.meshes {
        if !allow_morphs && (!m.morph_slots.is_empty() || m.default_morph_weights.is_some()) {
            return Err(TransferError::Unsupported("morph mesh"));
        }
        let primitives = m
            .primitives
            .iter()
            .map(|id| {
                primitive(
                    s.primitives
                        .get(id.index())
                        .ok_or(TransferError::Invalid("primitive ID"))?,
                    &mut budget,
                    allow_material,
                    allow_morphs,
                    &mut morph_budget,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        meshes.push(TransferMesh {
            name: m.name.clone(),
            primitives,
            morph_slots: m.morph_slots.iter().map(|s| s.name.clone()).collect(),
            default_morph_weights: m.default_morph_weights.clone(),
        });
    }
    let roots = s.roots[0].roots.iter().map(|id| id.index()).collect();
    Ok(StaticTransfer {
        schema_version: 1,
        source_sha256,
        nodes,
        roots,
        meshes,
    })
}

/// Exact fixture-only admission. No user source is silently accepted as
/// equivalent; generic admission is independently qualified in the scene lane.
pub fn decode_static_fixture(bytes: &[u8]) -> Result<StaticTransfer, TransferError> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let source = static_editor::import_fixture(bytes).map_err(TransferError::Source)?;
    let digest = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    project_static(source.validated(), digest)
}

/// Bounded actual static admission; independent source oracle required
/// before the private desktop route can be enabled.
pub fn decode_static_scene(bytes: &[u8]) -> Result<StaticTransfer, TransferError> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let source =
        m2m_fbx_scene::static_import::import_static_scene(bytes).map_err(TransferError::Source)?;
    let digest = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    project_static(source.validated(), digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic_source_admits_three_independent_parented_instance_profiles() {
        let bytes = include_bytes!(
            "../../fbx-loader/tests/fixtures/generic-unit-axis/metre-y.fbx"
        );
        let actual = decode_static_scene(bytes).unwrap();
        let captured = include_str!(
            "../../fbx-loader/tests/fixtures/generic-unit-axis/metre-y.json"
        );
        // Compare emitted source bytes, not a second lossy JSON number parse.
        assert_eq!(serde_json::to_string(&actual).unwrap(), captured);
        assert!(decode_static_fixture(bytes).is_err());
        for bytes in [
            include_bytes!("../../fbx-loader/tests/fixtures/generic-unit-axis/centimetre-y.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/generic-unit-axis/decimetre-z.fbx").as_slice(),
        ] {
            assert!(decode_static_scene(bytes).is_ok());
        }
    }

    const TRANSFORMED: &[u8] =
        include_bytes!("../../fbx-loader/tests/fixtures/fixture-transformed.fbx");
    const INSTANCED: &[u8] =
        include_bytes!("../../fbx-loader/tests/fixtures/fixture-instanced.fbx");
    const SKINNED: &[u8] =
        include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");
    #[test]
    fn exact_private_transfer_preserves_points_and_instances() {
        for bytes in [TRANSFORMED, INSTANCED] {
            let r = decode_static_fixture(bytes).unwrap();
            let original = static_editor::import_fixture(bytes).unwrap();
            let source = original.validated().scene();
            assert_eq!(r.nodes.len(), source.nodes.len());
            assert_eq!(r.meshes.len(), source.meshes.len());
            for (node, n) in r.nodes.iter().zip(&source.nodes) {
                assert_eq!(node.local, n.local.0);
                assert_eq!(node.parent, n.parent.map(|p| p.index()));
            }
            for (mesh, m) in r.meshes.iter().zip(&source.meshes) {
                for (p, id) in mesh.primitives.iter().zip(&m.primitives) {
                    let source = &source.primitives[id.index()];
                    let corners = source
                        .triangles
                        .iter()
                        .flatten()
                        .map(|&i| i as usize)
                        .collect::<Vec<_>>();
                    assert_eq!(
                        p.positions,
                        corners
                            .iter()
                            .map(|&c| source.positions[source.corner_to_position[c] as usize])
                            .collect::<Vec<_>>()
                    );
                    if let Some(normals) = &source.corner_normals {
                        assert_eq!(
                            p.normals.as_ref().unwrap(),
                            &corners.iter().map(|&c| normals[c]).collect::<Vec<_>>()
                        );
                    }
                    for (dst, src) in p.uvs.iter().zip(&source.uv_sets) {
                        assert_eq!(
                            dst.values,
                            corners.iter().map(|&c| src.corners[c]).collect::<Vec<_>>()
                        );
                    }
                }
            }
        }
        let r = decode_static_fixture(INSTANCED).unwrap();
        assert_eq!(r.nodes.iter().filter(|n| n.mesh.is_some()).count(), 2);
    }
    #[test]
    fn refuses_unknown_and_out_of_scope_without_partial_transfer() {
        assert!(decode_static_fixture(b"not an fbx").is_err());
        assert!(decode_static_fixture(SKINNED).is_err());
        assert!(matches!(
            decode_static_fixture(&[]),
            Err(TransferError::ResourceLimit)
        ));
    }
}

pub mod skin;

pub mod animation;

pub mod material;

pub mod flat_export;

pub mod phong_scene_transfer;

pub mod known_skin_scene;

pub mod skin_scene_transfer;

pub mod known_animation_scene;
pub mod skin_export;

pub mod editor_route;

pub mod legacy_preset;

pub mod editor_snapshot;

pub mod animated_skin_export;

pub mod phong_export;

pub mod legacy_animation;
pub mod legacy_material;

pub mod legacy_writer;

pub mod normal_export_observation;

pub mod generic_skin_scene;

pub mod generic_texture_resources;

pub mod generic_static_scene;

pub mod selected_dependencies;
pub mod selected_dependency_bundle;

pub mod step_animation_source;

pub mod ordinary_animation_source;

pub mod layered_texture_source;

pub mod layered_composite;

pub mod texture_uv_affine;

pub mod layered_sample_plan;

pub mod layered_editor_transfer;
