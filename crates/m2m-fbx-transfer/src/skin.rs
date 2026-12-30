//! Canonical validated scene -> editor skin transfer, independent of FBX source
//! acquisition. No inferred bones, sorting, pruning, normalization or shared
//! mesh mutation. The host can bind with identity bindMatrix and the exact
//! geometry-to-joint palette, using attached mode to cancel current mesh world.
use m2m_scene::{Affine64, BindEvidence, SkinDeformation, ValidatedScene};
use serde::Serialize;

const MAX_BINDINGS: usize = 4096;
const MAX_JOINTS: usize = 4096;
const MAX_PALETTE_ENTRIES: usize = 32_768;
type BindProjection = (Option<[f64; 12]>, Option<Vec<[f64; 12]>>, Vec<[f64; 12]>);
const MAX_RENDER_CORNERS: usize = 250_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinTransferError {
    ResourceLimit,
    InvalidReference,
    /// Three's current skin attributes have exactly four components.
    MoreThanFourInfluences,
    WeightNotRepresentable,
}
#[derive(Debug, Serialize)]
pub struct SkinTransfer {
    /// None means legacy normalized linear semantics (schema 3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deformation: Option<&'static str>,
    pub binding: usize,
    pub node: usize,
    pub mesh: usize,
    pub joints: Vec<usize>,
    pub skeleton_root: Option<usize>,
    pub mesh_bind_world: Option<[f64; 12]>,
    pub bone_bind_world: Option<Vec<[f64; 12]>>,
    /// Exact geometry-to-joint transforms; never synthesize identity from absence.
    pub inverse_bind: Vec<[f64; 12]>,
    pub three_bind_matrix: [f64; 12],
    pub three_bone_inverses: Vec<[f64; 12]>,
    pub primitives: Vec<PrimitiveSkinTransfer>,
}
#[derive(Debug, Serialize)]
pub struct PrimitiveSkinTransfer {
    pub primitive: usize,
    /// Source control point for every expanded render vertex, in triangle order.
    pub control_points: Vec<u32>,
    pub skin_indices: Vec<[u32; 4]>,
    pub skin_weights: Vec<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dq_weights: Option<Vec<f64>>,
}
/// Project each *instance binding*, not the shared geometry: two instances
/// may reference the same mesh with different palettes or influence rows.
pub fn project_skins(scene: &ValidatedScene) -> Result<Vec<SkinTransfer>, SkinTransferError> {
    let source = scene.scene();
    if source.bindings.len() > MAX_BINDINGS {
        return Err(SkinTransferError::ResourceLimit);
    }
    let mut budget = 0usize;
    let mut palette_budget = 0usize;
    let mut out = Vec::with_capacity(source.bindings.len());
    for (node_id, node) in source.nodes.iter().enumerate() {
        let Some(instance) = &node.instance else {
            continue;
        };
        let Some(binding_id) = instance.binding else {
            continue;
        };
        let b = source
            .bindings
            .get(binding_id.index())
            .ok_or(SkinTransferError::InvalidReference)?;
        let skin = source
            .skins
            .get(b.skin.index())
            .ok_or(SkinTransferError::InvalidReference)?;
        if skin.joints.len() > MAX_JOINTS {
            return Err(SkinTransferError::ResourceLimit);
        }
        palette_budget = palette_budget
            .checked_add(skin.joints.len())
            .filter(|n| *n <= MAX_PALETTE_ENTRIES)
            .ok_or(SkinTransferError::ResourceLimit)?;
        let (mesh_bind_world, bone_bind_world, inverse_bind): BindProjection = match &b.evidence {
            BindEvidence::ExplicitWorld {
                mesh_bind_world,
                joints,
            } => (
                Some(mesh_bind_world.0),
                Some(joints.iter().map(|j| j.bone_bind_world.0).collect()),
                joints.iter().map(|j| j.geometry_to_bone.0).collect(),
            ),
            BindEvidence::SkinInverseBindPalette => (
                None,
                None,
                skin.inverse_bind_palette
                    .as_ref()
                    .ok_or(SkinTransferError::InvalidReference)?
                    .iter()
                    .map(|m| m.0)
                    .collect(),
            ),
        };
        let three_bind_matrix = Affine64(mesh_bind_world.unwrap_or(Affine64::IDENTITY.0));
        let inverse_mesh = three_bind_matrix
            .inverse()
            .ok_or(SkinTransferError::InvalidReference)?;
        let three_bone_inverses = inverse_bind
            .iter()
            .map(|&m| {
                let g = Affine64(m);
                let host_inverse = g.compose(inverse_mesh);
                if host_inverse.inverse().is_none()
                    || host_inverse
                        .compose(three_bind_matrix)
                        .max_abs_difference(g)
                        > 1e-8
                {
                    return Err(SkinTransferError::InvalidReference);
                }
                Ok(host_inverse.0)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mesh = source
            .meshes
            .get(instance.mesh.index())
            .ok_or(SkinTransferError::InvalidReference)?;
        let deformation = match &b.deformation {
            SkinDeformation::LinearNormalized => None,
            SkinDeformation::LinearTotalOne => Some("total-one"),
            SkinDeformation::LinearAdditiveOrdered => Some("additive-ordered"),
            SkinDeformation::DualQuaternionNormalized => Some("dual-quaternion"),
            SkinDeformation::BlendedLinearDualQuaternion { .. } => Some("blended-dual-linear"),
        };
        let mut primitives = Vec::with_capacity(mesh.primitives.len());
        // Preserve the actual mesh primitive order rather than the binding row order.
        for id in &mesh.primitives {
            let p = source
                .primitives
                .get(id.index())
                .ok_or(SkinTransferError::InvalidReference)?;
            let infl = b
                .influences
                .iter()
                .find(|row| row.primitive == *id)
                .ok_or(SkinTransferError::InvalidReference)?;
            let count = p
                .triangles
                .len()
                .checked_mul(3)
                .ok_or(SkinTransferError::ResourceLimit)?;
            budget = budget
                .checked_add(count)
                .filter(|n| *n <= MAX_RENDER_CORNERS)
                .ok_or(SkinTransferError::ResourceLimit)?;
            let dq = match &b.deformation {
                SkinDeformation::BlendedLinearDualQuaternion { weights } => Some(
                    &weights
                        .iter()
                        .find(|r| r.primitive == *id)
                        .ok_or(SkinTransferError::InvalidReference)?
                        .weights,
                ),
                _ => None,
            };
            let mut projected = PrimitiveSkinTransfer {
                primitive: id.index(),
                control_points: Vec::with_capacity(count),
                skin_indices: Vec::with_capacity(count),
                skin_weights: Vec::with_capacity(count),
                dq_weights: dq.map(|_| Vec::with_capacity(count)),
            };
            for triangle in &p.triangles {
                for &corner in triangle {
                    let cp = *p
                        .corner_to_position
                        .get(corner as usize)
                        .ok_or(SkinTransferError::InvalidReference)?;
                    let row = infl
                        .rows
                        .get(cp as usize)
                        .ok_or(SkinTransferError::InvalidReference)?;
                    // Reject rather than discard even an authored zero slot.
                    if row.len() > 4 {
                        return Err(SkinTransferError::MoreThanFourInfluences);
                    }
                    let mut indices = [0; 4];
                    let mut weights = [0.; 4];
                    for (i, entry) in row.iter().enumerate() {
                        let f = entry.weight as f32;
                        if !f.is_finite() || (f == 0. && entry.weight != 0.) {
                            return Err(SkinTransferError::WeightNotRepresentable);
                        }
                        indices[i] = entry.joint_slot;
                        weights[i] = entry.weight;
                    }
                    projected.control_points.push(cp);
                    projected.skin_indices.push(indices);
                    projected.skin_weights.push(weights);
                    if let (Some(source), Some(target)) = (dq, &mut projected.dq_weights) {
                        let value = *source
                            .get(cp as usize)
                            .ok_or(SkinTransferError::InvalidReference)?;
                        let f = value as f32;
                        if !f.is_finite() || (f == 0. && value != 0.) {
                            return Err(SkinTransferError::WeightNotRepresentable);
                        }
                        target.push(value);
                    }
                }
            }
            primitives.push(projected);
        }
        out.push(SkinTransfer {
            deformation,
            binding: binding_id.index(),
            node: node_id,
            mesh: instance.mesh.index(),
            joints: skin.joints.iter().map(|id| id.index()).collect(),
            skeleton_root: skin.skeleton_root.map(|id| id.index()),
            mesh_bind_world,
            bone_bind_world,
            inverse_bind,
            three_bind_matrix: three_bind_matrix.0,
            three_bone_inverses,
            primitives,
        });
    }
    if out.len() != source.bindings.len()
        || out
            .iter()
            .map(|b| b.binding)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != source.bindings.len()
    {
        return Err(SkinTransferError::InvalidReference);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use m2m_scene::*;
    fn node(name: &str, parent: Option<NodeId>, t: [f64; 3]) -> Node {
        Node {
            name: name.into(),
            source_id: None,
            parent,
            local: Affine64::translation(t),
            instance: None,
        }
    }
    fn sample() -> Scene {
        let mut s = Scene {
            // Analytic two-bone Blender oracle configuration: translated armature.
            nodes: vec![
                node("Armature", None, [3., 2., 1.]),
                node("Root", Some(NodeId::new(0)), [0., 0., 0.]),
                node("Child", Some(NodeId::new(1)), [0., 1., 0.]),
                node("Mesh", None, [3., 3., 1.]),
            ],
            roots: vec![RootSet {
                name: "main".into(),
                roots: vec![NodeId::new(0), NodeId::new(3)],
            }],
            default_root_set: Some(RootSetId::new(0)),
            meshes: vec![Mesh {
                name: "panel".into(),
                primitives: vec![PrimitiveId::new(0)],
                morph_slots: vec![],
                default_morph_weights: None,
            }],
            primitives: vec![Primitive {
                positions: vec![[0., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
                corner_to_position: vec![0, 1, 2, 2, 1, 0],
                triangles: vec![[0, 1, 2], [3, 4, 5]],
                corner_normals: None,
                corner_tangents: None,
                color_sets: vec![],
                uv_sets: vec![],
                morph_targets: vec![],
                material: None,
            }],
            skins: vec![Skin {
                name: "skin".into(),
                joints: vec![NodeId::new(1), NodeId::new(2)],
                skeleton_root: Some(NodeId::new(0)),
                inverse_bind_palette: None,
            }],
            ..Scene::default()
        };
        s.nodes[3].instance = Some(MeshInstance {
            mesh: MeshId::new(0),
            geometry_to_node: Affine64::IDENTITY,
            binding: Some(BindingId::new(0)),
            morph_weights: None,
        });
        s.bindings.push(SkinBinding {
            deformation: Default::default(),
            mesh: MeshId::new(0),
            skin: SkinId::new(0),
            evidence: BindEvidence::ExplicitWorld {
                mesh_bind_world: Affine64::translation([3., 3., 1.]),
                joints: vec![
                    JointBind {
                        bone_bind_world: Affine64::translation([3., 2., 1.]),
                        geometry_to_bone: Affine64::translation([0., 1., 0.]),
                    },
                    JointBind {
                        bone_bind_world: Affine64::translation([3., 3., 1.]),
                        geometry_to_bone: Affine64::IDENTITY,
                    },
                ],
            },
            influences: vec![PrimitiveInfluences {
                primitive: PrimitiveId::new(0),
                rows: vec![
                    vec![Influence {
                        joint_slot: 0,
                        weight: 1.,
                    }],
                    vec![Influence {
                        joint_slot: 1,
                        weight: 1.,
                    }],
                    vec![
                        Influence {
                            joint_slot: 0,
                            weight: 0.5,
                        },
                        Influence {
                            joint_slot: 1,
                            weight: 0.5,
                        },
                    ],
                ],
            }],
        });
        s
    }
    #[test]
    fn exact_palette_seam_and_blender_pose_witness() {
        let v = sample().validate(&Limits::default()).unwrap();
        let data = project_skins(&v).unwrap();
        let bind = &data[0];
        let p = &bind.primitives[0];
        assert_eq!(bind.node, 3);
        assert_eq!(bind.joints, [1, 2]);
        assert_eq!(p.control_points, [0, 1, 2, 2, 1, 0]);
        assert_eq!(p.skin_indices[2], [0, 1, 0, 0]);
        assert_eq!(p.skin_weights[2], [0.5, 0.5, 0., 0.]);
        assert_eq!(p.skin_weights[2], p.skin_weights[3]);
        let rest = [[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]];
        let mut world: Vec<_> = (0..4).map(|i| v.world(NodeId::new(i)).unwrap()).collect();
        let z = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
        // Use the canonical independent fixture's actual child-only rotation;
        // the analytic result below is evaluated separately for each pose.
        let reference_rest = rest;
        let reference_child = [[3., 3., 1.], [2., 3., 1.], [3., 4., 1.]];
        for (pose, expected) in [(0, reference_rest), (1, reference_child)] {
            if pose == 1 {
                world[2] = world[2].compose(z);
            }
            for (i, cp) in p.control_points.iter().enumerate() {
                let position = v.scene().primitives[0].positions[*cp as usize];
                let mut out = [0.; 3];
                for (j, w) in p.skin_indices[i].iter().zip(p.skin_weights[i]) {
                    let t = world[bind.joints[*j as usize]]
                        .compose(Affine64(bind.inverse_bind[*j as usize]))
                        .transform_point(position);
                    for a in 0..3 {
                        out[a] += w * t[a];
                    }
                }
                let independent = v
                    .deform_point(BindingId::new(0), PrimitiveId::new(0), *cp as usize, &world)
                    .unwrap();
                assert_eq!(out, independent);
                assert_eq!(out, expected[*cp as usize]);
            }
        }
    }
    #[test]
    fn emit_exact_host_oracle_if_requested() {
        // Test driver only. The actual Rust output is the host input, not a
        // hand-transcribed DTO. The peer renderer computes its own weights.
        let v = sample().validate(&Limits::default()).unwrap();
        let wire = project_skins(&v).unwrap();
        let bytes = serde_json::to_vec(&wire).unwrap();
        assert_eq!(
            bytes.as_slice(),
            include_bytes!("../tests/fixtures/skin-transfer.json")
        );
        if let Some(path) = std::env::var_os("M2M_SKIN_TRANSFER_TEST_RECEIPT") {
            std::fs::write(path, bytes).unwrap();
        }
    }

    #[test]
    fn exact_source_palette_does_not_invent_absolute_bind_evidence() {
        let mut s = sample();
        s.skins[0].inverse_bind_palette = Some(vec![
            Affine64::translation([0., 1., 0.]),
            Affine64::IDENTITY,
        ]);
        s.bindings[0].evidence = BindEvidence::SkinInverseBindPalette;
        let v = s.validate(&Limits::default()).unwrap();
        let data = project_skins(&v).unwrap();
        assert_eq!(data[0].mesh_bind_world, None);
        assert_eq!(data[0].bone_bind_world, None);
        assert_eq!(
            data[0].inverse_bind[0],
            Affine64::translation([0., 1., 0.]).0
        );
    }
    #[test]
    fn too_many_influences_refused_before_any_transfer() {
        let mut s = sample();
        for j in 0..3 {
            let id = NodeId::new(s.nodes.len() as u32);
            s.nodes
                .push(node("Extra", Some(NodeId::new(0)), [j as f64, 0., 0.]));
            s.skins[0].joints.push(id);
        }
        let BindEvidence::ExplicitWorld {
            mesh_bind_world,
            joints,
        } = &mut s.bindings[0].evidence
        else {
            panic!()
        };
        for j in 0..3 {
            let m = Affine64::translation([3. + j as f64, 2., 1.]);
            joints.push(JointBind {
                bone_bind_world: m,
                geometry_to_bone: m.inverse().unwrap().compose(*mesh_bind_world),
            });
        }
        s.bindings[0].influences[0].rows[2] = (0..5)
            .map(|joint_slot| Influence {
                joint_slot,
                weight: 0.2,
            })
            .collect();
        let v = s.validate(&Limits::default()).unwrap();
        assert_eq!(
            project_skins(&v).unwrap_err(),
            SkinTransferError::MoreThanFourInfluences
        );
    }
}
