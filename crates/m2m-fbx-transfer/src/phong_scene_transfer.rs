//! Private known ordinary-Phong source-to-editor transfer. Source admission is
//! still exact fixture only; geometry and resource identity are separately
//! qualified. This is not arbitrary material/alpha/layered texture support.
use crate::{material, project_geometry, StaticTransfer, TransferError, MAX_INPUT};
use m2m_fbx_scene::{phong_scene, uv_graph::KnownUvFixture};
use m2m_scene::ValidatedScene;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Serialize)]
pub struct PhongSceneTransfer {
    pub schema_version: u32,
    pub geometry: StaticTransfer,
    pub material: material::PhongTransfer,
    /// Exact material ID for each primitive in each mesh's authored order.
    pub mesh_materials: Vec<Vec<Option<usize>>>,
}

pub fn project_phong_scene(
    scene: &ValidatedScene,
    digest: String,
) -> Result<PhongSceneTransfer, TransferError> {
    let s = scene.scene();
    let material = material::project_phong(scene).map_err(|e| match e {
        material::MaterialTransferError::ResourceLimit => TransferError::ResourceLimit,
        _ => TransferError::Unsupported("ordinary Phong material or texture binding"),
    })?;
    if material.materials.is_empty() {
        return Err(TransferError::Unsupported("no authored Phong material"));
    }
    let geometry = project_geometry(scene, digest, true, false)?;
    let mesh_materials = s
        .meshes
        .iter()
        .map(|m| {
            m.primitives
                .iter()
                .map(|p| s.primitives[p.index()].material.map(|id| id.index()))
                .collect()
        })
        .collect();
    Ok(PhongSceneTransfer {
        schema_version: 2,
        geometry,
        material,
        mesh_materials,
    })
}
pub fn decode_known_phong(bytes: &[u8]) -> Result<PhongSceneTransfer, TransferError> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let fixture = [KnownUvFixture::Independent, KnownUvFixture::Sampling]
        .into_iter()
        .find(|f| f.bytes() == bytes)
        .ok_or(TransferError::Unsupported(
            "unapproved ordinary Phong source",
        ))?;
    let scene = phong_scene::project_known_phong(fixture, bytes, &m2m_scene::Limits::default())
        .map_err(|_| TransferError::Unsupported("ordinary Phong source evidence"))?;
    let digest = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    project_phong_scene(scene.validated(), digest)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_source_material_primitive_binding_and_resource_inventory() {
        for fixture in [KnownUvFixture::Independent, KnownUvFixture::Sampling] {
            let transfer = decode_known_phong(fixture.bytes()).unwrap();
            let original = phong_scene::project_known_phong(
                fixture,
                fixture.bytes(),
                &m2m_scene::Limits::default(),
            )
            .unwrap();
            let s = original.validated().scene();
            assert_eq!(transfer.geometry.nodes.len(), s.nodes.len());
            assert_eq!(transfer.mesh_materials.len(), s.meshes.len());
            assert_eq!(transfer.material.images.len(), s.images.len());
            for (mi, m) in s.meshes.iter().enumerate() {
                for (pi, id) in m.primitives.iter().enumerate() {
                    assert_eq!(
                        transfer.mesh_materials[mi][pi],
                        s.primitives[id.index()].material.map(|m| m.index())
                    );
                    assert_eq!(
                        transfer.geometry.meshes[mi].primitives[pi].positions.len(),
                        s.primitives[id.index()].triangles.len() * 3
                    );
                }
            }
        }
        assert!(decode_known_phong(b"error").is_err());
    }
}
