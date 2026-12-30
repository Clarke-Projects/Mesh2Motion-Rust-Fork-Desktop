//! Immutable observation of a private Three export snapshot. Explicitly
//! geometry-only, ordinary attached LBS. Material/animation are separate
//! capabilities, never implicitly discarded by this source gate.
use m2m_scene::*;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditorSnapshot {
    schema: u32,
    geometry_only: bool,
    nodes: Vec<ObservedNode>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservedNode {
    name: String,
    parent: Option<u32>,
    local: [f64; 16],
    world: [f64; 16],
    bone: bool,
    mesh: Option<ObservedMesh>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservedMesh {
    positions: Vec<[f64; 3]>,
    triangles: Vec<u32>,
    normals: Option<Vec<[f64; 3]>>,
    uvs: Vec<ObservedUv>,
    joint_nodes: Vec<u32>,
    bind_matrix: [f64; 16],
    bone_inverses: Vec<[f64; 16]>,
    skin_indices: Vec<[u32; 4]>,
    skin_weights: Vec<[f64; 4]>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservedUv {
    name: String,
    values: Vec<[f64; 2]>,
}
#[derive(Debug)]
pub enum SnapshotError {
    ResourceLimit,
    Unsupported(&'static str),
    Json(serde_json::Error),
    Validation(SceneError),
}
fn fail<T>(why: &'static str) -> Result<T, SnapshotError> {
    Err(SnapshotError::Unsupported(why))
}
fn affine(m: [f64; 16]) -> Result<Affine64, SnapshotError> {
    if !m.iter().all(|v| v.is_finite()) || [m[3], m[7], m[11], m[15]] != [0., 0., 0., 1.] {
        return fail("non-affine host matrix");
    }
    let a = Affine64([
        m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13], m[14],
    ]);
    if a.inverse().is_none() {
        return fail("singular host matrix");
    }
    Ok(a)
}
fn corners<const N: usize>(
    values: &[[f64; N]],
    indices: &[u32],
    count: usize,
) -> Result<Vec<[f64; N]>, SnapshotError> {
    if values.len() != count {
        return fail("attribute count");
    }
    indices
        .iter()
        .map(|&i| {
            values
                .get(i as usize)
                .copied()
                .ok_or(SnapshotError::Unsupported("corner reference"))
        })
        .collect()
}
pub fn decode_editor_snapshot(bytes: &[u8]) -> Result<ValidatedScene, SnapshotError> {
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(SnapshotError::ResourceLimit);
    }
    let input: EditorSnapshot = serde_json::from_slice(bytes).map_err(SnapshotError::Json)?;
    if input.schema != 1
        || !input.geometry_only
        || input.nodes.is_empty()
        || input.nodes.len() > 4096
    {
        return fail("unqualified snapshot scope");
    }
    let mut scene = Scene {
        source: SourceIdentity {
            format: "Three editor snapshot".into(),
            version: "1".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut roots = Vec::new();
    let mut budget = 0usize;
    let mut worlds = Vec::new();
    for n in &input.nodes {
        worlds.push(affine(n.world)?);
    }
    for (i, n) in input.nodes.iter().enumerate() {
        let node = NodeId::new(i as u32);
        if n.parent.is_none() {
            roots.push(node)
        }
        let mut instance = None;
        if let Some(m) = &n.mesh {
            if n.bone
                || m.positions.is_empty()
                || m.triangles.is_empty()
                || m.triangles.len() % 3 != 0
                || m.joint_nodes.is_empty()
                || m.joint_nodes.len() > 4096
                || m.bone_inverses.len() != m.joint_nodes.len()
                || m.skin_indices.len() != m.positions.len()
                || m.skin_weights.len() != m.positions.len()
            {
                return fail("incomplete host skin/geometry inventory");
            }
            budget = budget
                .checked_add(m.positions.len())
                .and_then(|v| v.checked_add(m.triangles.len()))
                .filter(|v| *v <= 250_000)
                .ok_or(SnapshotError::ResourceLimit)?;
            if m.triangles.iter().any(|&v| v as usize >= m.positions.len()) {
                return fail("triangle index");
            }
            let mut rows = Vec::with_capacity(m.positions.len());
            for (inds, weights) in m.skin_indices.iter().zip(&m.skin_weights) {
                let mut row = Vec::new();
                for (&slot, &weight) in inds.iter().zip(weights) {
                    if slot as usize >= m.joint_nodes.len() || !weight.is_finite() || weight < 0. {
                        return fail("invalid host skin slot");
                    }
                    if weight > 0. {
                        row.push(Influence {
                            joint_slot: slot,
                            weight,
                        });
                    }
                }
                rows.push(row);
            }
            let mesh_bind = affine(m.bind_matrix)?;
            if mesh_bind.max_abs_difference(worlds[i]) > 1e-6 {
                return fail("mesh not in observed bind pose");
            }
            let mut joints = Vec::new();
            let mut binds = Vec::new();
            for (&slot, &matrix) in m.joint_nodes.iter().zip(&m.bone_inverses) {
                if !input.nodes.get(slot as usize).is_some_and(|n| n.bone) {
                    return fail("joint not in observed bone inventory");
                }
                let inv = affine(matrix)?;
                let world = inv
                    .inverse()
                    .ok_or(SnapshotError::Unsupported("singular bone inverse"))?;
                if world.max_abs_difference(worlds[slot as usize]) > 1e-6 {
                    return fail("bone not in observed bind pose");
                }
                joints.push(NodeId::new(slot));
                binds.push(JointBind {
                    bone_bind_world: world,
                    geometry_to_bone: inv.compose(mesh_bind),
                });
            }
            let pid = PrimitiveId::new(scene.primitives.len() as u32);
            let mid = MeshId::new(scene.meshes.len() as u32);
            let sid = SkinId::new(scene.skins.len() as u32);
            let bid = BindingId::new(scene.bindings.len() as u32);
            let normals = m
                .normals
                .as_ref()
                .map(|v| corners(v, &m.triangles, m.positions.len()))
                .transpose()?;
            let uv_sets = m
                .uvs
                .iter()
                .enumerate()
                .map(|(i, u)| {
                    Ok(UvSet {
                        set: u16::try_from(i).map_err(|_| SnapshotError::ResourceLimit)?,
                        name: u.name.clone(),
                        corners: corners(&u.values, &m.triangles, m.positions.len())?,
                    })
                })
                .collect::<Result<Vec<_>, SnapshotError>>()?;
            scene.primitives.push(Primitive {
                positions: m.positions.clone(),
                corner_to_position: m.triangles.clone(),
                triangles: (0..m.triangles.len() as u32)
                    .step_by(3)
                    .map(|i| [i, i + 1, i + 2])
                    .collect(),
                corner_normals: normals,
                corner_tangents: None,
                color_sets: vec![],
                uv_sets,
                morph_targets: vec![],
                material: None,
            });
            scene.meshes.push(Mesh {
                name: n.name.clone(),
                primitives: vec![pid],
                morph_slots: vec![],
                default_morph_weights: None,
            });
            scene.skins.push(Skin {
                name: n.name.clone(),
                joints,
                skeleton_root: None,
                inverse_bind_palette: None,
            });
            scene.bindings.push(SkinBinding {
                deformation: Default::default(),
                mesh: mid,
                skin: sid,
                evidence: BindEvidence::ExplicitWorld {
                    mesh_bind_world: mesh_bind,
                    joints: binds,
                },
                influences: vec![PrimitiveInfluences {
                    primitive: pid,
                    rows,
                }],
            });
            instance = Some(MeshInstance {
                mesh: mid,
                geometry_to_node: Affine64::IDENTITY,
                binding: Some(bid),
                morph_weights: None,
            });
        }
        scene.nodes.push(Node {
            name: n.name.clone(),
            source_id: None,
            parent: n.parent.map(NodeId::new),
            local: affine(n.local)?,
            instance,
        });
    }
    if scene.bindings.is_empty() {
        return fail("no observed skin");
    }
    scene.roots.push(RootSet {
        name: "editor snapshot".into(),
        roots,
    });
    scene.default_root_set = Some(RootSetId::new(0));
    let v = scene
        .validate(&Limits::default())
        .map_err(SnapshotError::Validation)?;
    for (i, w) in worlds.iter().enumerate() {
        if v.world(NodeId::new(i as u32))
            .is_none_or(|a| a.max_abs_difference(*w) > 1e-6)
        {
            return fail("host world disagrees with hierarchy");
        }
    }
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{flat_export::CanonicalFbxPreset, skin_export::encode_skin_export};
    #[test]
    fn actual_three_edited_snapshot_and_refusals() {
        let Some(dir) = std::env::var_os("M2M_FBX_EDITOR_SNAPSHOT_ORACLE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let source = std::fs::read(dir.join("edited.json")).unwrap();
        let v = decode_editor_snapshot(&source).unwrap();
        assert_eq!(v.scene().bindings.len(), 1);
        assert_eq!(v.scene().skins[0].joints.len(), 2);
        let bytes = encode_skin_export(&v, CanonicalFbxPreset::MetresYUp24DefaultMaterial).unwrap();
        std::fs::write(dir.join("edited.fbx"), bytes).unwrap();
        for name in [
            "posed",
            "bad-index",
            "bad-world",
            "no-contract",
            "bad-weight",
        ] {
            let bytes = std::fs::read(dir.join(format!("{name}.json"))).unwrap();
            assert!(decode_editor_snapshot(&bytes).is_err(), "{name}");
        }
    }
}
