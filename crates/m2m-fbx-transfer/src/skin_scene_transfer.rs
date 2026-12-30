//! Private known bind FBX -> actual skinned editor transport. The exact source
//! graph and bind evidence are required before the renderer receives data.
//! No generalized skin mode/animation/skeleton-template inference.
use crate::{known_skin_scene, skin, StaticTransfer, TransferError};
use m2m_scene::{Affine64, ValidatedScene};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Trs {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}
#[derive(Debug, Serialize)]
pub struct SkinSceneTransfer {
    pub schema_version: u32,
    pub geometry: StaticTransfer,
    pub bindings: Vec<skin::SkinTransfer>,
    pub mesh_primitive_ids: Vec<Vec<usize>>,
    pub node_trs: Vec<Trs>,
    pub clips: Vec<crate::animation::ClipTransfer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_materials: Option<crate::generic_skin_scene::LegacySkinMaterials>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authored_bone_nodes: Option<Vec<usize>>,
}
pub(crate) fn trs(m: Affine64) -> Result<Trs, TransferError> {
    let mut scale = std::array::from_fn(|i| {
        m.0[i * 3..i * 3 + 3]
            .iter()
            .map(|x| x * x)
            .sum::<f64>()
            .sqrt()
    });
    let [a, d, g, b, e, h, c, f, i, ..] = m.0;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det < 0. {
        scale[0] = -scale[0];
    }
    let v = m2m_scene::local_trs_for_world(Affine64::IDENTITY, m, scale).map_err(|_| {
        TransferError::Unsupported("source affine not representable in editable TRS")
    })?;
    Ok(Trs {
        translation: v.translation,
        rotation: v.rotation,
        scale: v.scale,
    })
}
pub fn project_skin_scene(
    scene: &ValidatedScene,
    digest: String,
) -> Result<SkinSceneTransfer, TransferError> {
    project_skin_scene_with_morphs(scene, digest, false, false)
}
pub(crate) fn project_skin_scene_with_morphs(
    scene: &ValidatedScene,
    digest: String,
    allow_morphs: bool,
    dynamic: bool,
) -> Result<SkinSceneTransfer, TransferError> {
    let s = scene.scene();
    if s.bindings.is_empty() {
        return Err(TransferError::Unsupported(
            "known static skin bindings only",
        ));
    }
    let geometry = crate::project_geometry_with_morphs(scene, digest, false, true, allow_morphs)?;
    let bindings = skin::project_skins(scene).map_err(|e| match e {
        skin::SkinTransferError::ResourceLimit => TransferError::ResourceLimit,
        _ => TransferError::Unsupported("unrepresented source skin binding"),
    })?;
    if bindings
        .iter()
        .any(|b| b.bone_bind_world.is_none() || b.mesh_bind_world.is_none())
    {
        return Err(TransferError::Unsupported(
            "explicit authored world bind required",
        ));
    }
    let mesh_primitive_ids = s
        .meshes
        .iter()
        .map(|m| m.primitives.iter().map(|id| id.index()).collect())
        .collect();
    let node_trs = s
        .nodes
        .iter()
        .map(|n| trs(n.local))
        .collect::<Result<Vec<_>, _>>()?;
    let clips = crate::animation::project_animations(scene)
        .map_err(|_| TransferError::Unsupported("source animation channel transfer"))?;
    if clips.iter().any(|clip| {
        clip.channels.iter().any(|c| {
            (!matches!(c.property, "translation" | "rotation" | "scale")
                && !(dynamic && c.property == "morph_weights"))
                || !matches!(c.interpolation, "linear" | "step")
        })
    }) {
        return Err(TransferError::Unsupported(
            "unrepresented host animation channel",
        ));
    }
    Ok(SkinSceneTransfer {
        // An unchanged schema-3 host must NOT accept this DTO accidentally.
        schema_version: if dynamic {
            6
        } else if allow_morphs {
            // Native-only constant morph transfer must never be accepted by
            // a legacy schema-3/4 host that ignores its target rows.
            5
        } else if bindings.iter().any(|b| b.deformation.is_some()) {
            4
        } else {
            3
        },
        geometry,
        bindings,
        mesh_primitive_ids,
        node_trs,
        clips,
        legacy_materials: None,
        authored_bone_nodes: None,
    })
}
pub fn decode_known_bind(bytes: &[u8]) -> Result<SkinSceneTransfer, TransferError> {
    let scene = known_skin_scene::decode_known_bind_scene(bytes)
        .map_err(|_| TransferError::Unsupported("unapproved or unqualified exact bind source"))?;
    let hash = scene
        .scene()
        .source
        .content_sha256
        .ok_or(TransferError::Invalid("source SHA absent"))?;
    let digest = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    project_skin_scene(&scene, digest)
}

pub fn decode_known_animated(bytes: &[u8]) -> Result<SkinSceneTransfer, TransferError> {
    let scene = crate::known_animation_scene::decode_known_animated_scene(bytes)
        .map_err(|_| TransferError::Unsupported("unapproved or unqualified animated source"))?;
    let hash = scene
        .scene()
        .source
        .content_sha256
        .ok_or(TransferError::Invalid("source SHA absent"))?;
    let digest = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    project_skin_scene(&scene, digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use m2m_fbx_scene::node_graph::KnownGraphFixture;
    #[test]
    fn actual_exact_bind_structure_editable_trs_and_source_identity() {
        let transfer = decode_known_bind(KnownGraphFixture::Bind.bytes()).unwrap();
        assert_eq!(transfer.bindings.len(), 1);
        assert_eq!(transfer.bindings[0].joints.len(), 2);
        assert_eq!(transfer.mesh_primitive_ids, vec![vec![0]]);
        for (n, t) in transfer.geometry.nodes.iter().zip(&transfer.node_trs) {
            let t = m2m_scene::RepresentableTrs {
                translation: t.translation,
                rotation: t.rotation,
                scale: t.scale,
            };
            assert!(Affine64(n.local).max_abs_difference(t.affine()) < 1e-8);
        }
        assert!(decode_known_bind(KnownGraphFixture::Animated.bytes()).is_err());
    }
}
