//! Exact independently qualified two-bone bind fixture admission. This is
//! not generalized interpretation of absent blend/link modes or associate
//! transforms. The original source SHA, source graph, cluster/point identity
//! and evaluated Blender rest/posed witnesses are all pinned. No fabricated
//! default skinning model is applied to an unrecognized source.
use m2m_fbx_scene::{node_graph::KnownGraphFixture, skin_weights::project_known_weights};
use m2m_scene::*;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub enum KnownSkinError {
    Unapproved,
    Evidence(&'static str),
    Validation(SceneError),
}
fn evidence<T>(s: &'static str) -> Result<T, KnownSkinError> {
    Err(KnownSkinError::Evidence(s))
}
fn expanded<const N: usize>(
    values: &[[f64; N]],
    indices: &[u32],
) -> Result<Vec<[f64; N]>, KnownSkinError> {
    indices
        .iter()
        .map(|&i| {
            values
                .get(i as usize)
                .copied()
                .ok_or(KnownSkinError::Evidence("corner attribute reference"))
        })
        .collect()
}
/// Accept the one actual Blender bind fixture only, using the existing raw
/// identity and weight witnesses rather than matching by bone name.
pub fn decode_known_bind_scene(bytes: &[u8]) -> Result<ValidatedScene, KnownSkinError> {
    decode_known_rest_scene(KnownGraphFixture::Bind, bytes)
}
pub(crate) fn decode_known_rest_scene(
    fixture: KnownGraphFixture,
    bytes: &[u8],
) -> Result<ValidatedScene, KnownSkinError> {
    if !matches!(
        fixture,
        KnownGraphFixture::Bind | KnownGraphFixture::Animated
    ) {
        return Err(KnownSkinError::Unapproved);
    }
    if bytes != fixture.bytes() {
        return Err(KnownSkinError::Unapproved);
    }
    let weight = project_known_weights(fixture, bytes)
        .map_err(|_| KnownSkinError::Evidence("exact source graph/weights"))?;
    let graph = weight.skin_graph().graph();
    let [skin] = weight.skin_graph().skins() else {
        return evidence("exact skin count");
    };
    let [w] = weight.weights() else {
        return evidence("exact influence witness count");
    };
    let [mesh] = graph.meshes() else {
        return evidence("exact geometry count");
    };
    let [attachment] = mesh.instances.as_slice() else {
        return evidence("exact mesh attachment count");
    };
    let raw = editor_raw::acquire(bytes)
        .map_err(|_| KnownSkinError::Evidence("bounded raw acquisition"))?;
    let actual = &raw.scene;
    if !actual.warnings().is_empty()
        || !actual.unsupported().is_empty()
        || !actual.materials().is_empty()
        || !actual.textures().is_empty()
        || (fixture == KnownGraphFixture::Bind && !actual.animation_stacks().is_empty())
        || (fixture == KnownGraphFixture::Animated && actual.animation_stacks().len() != 1)
        || !actual.blend_deformers().is_empty()
        || !actual.cameras().is_empty()
        || !actual.lights().is_empty()
    {
        return evidence("unqualified source content in bind fixture");
    }
    let ids: BTreeMap<_, _> = graph
        .nodes()
        .iter()
        .enumerate()
        .map(|(i, n)| (n.source, NodeId::new(i as u32)))
        .collect();
    if ids.len() != graph.nodes().len() {
        return evidence("duplicate node identity");
    }
    let mut scene = Scene {
        source: SourceIdentity {
            format: "FBX".into(),
            version: graph.source_version().to_string(),
            content_sha256: Some(*graph.source_sha256()),
            space: Some(SourceSpace {
                right: Axis::PosX,
                up: Axis::PosY,
                forward: Axis::PosZ,
                unit_meters: 1.,
                frame_rate: Some(FrameRate {
                    numerator: 30,
                    denominator: 1,
                }),
            }),
        },
        ..Scene::default()
    };
    let mut roots = Vec::new();
    for g in graph.nodes() {
        let id = ids[&g.source];
        let parent = match g.effective_parent {
            Some(p) => Some(
                *ids.get(&p)
                    .ok_or(KnownSkinError::Evidence("unknown parent"))?,
            ),
            None => {
                roots.push(id);
                None
            }
        };
        let instance = match g.mesh {
            Some(m) if m == mesh.source && g.source == attachment.source_node => {
                Some(MeshInstance {
                    mesh: MeshId::new(0),
                    geometry_to_node: g.geometry_to_node,
                    binding: Some(BindingId::new(0)),
                    morph_weights: None,
                })
            }
            Some(_) => return evidence("unexpected mesh attachment"),
            None => None,
        };
        scene.nodes.push(Node {
            name: g.effective_name.clone(),
            source_id: Some(g.source.0.to_string()),
            parent,
            local: g.effective_local,
            instance,
        });
    }
    let effective_roots = graph
        .effective_roots()
        .iter()
        .map(|r| ids[r])
        .collect::<Vec<_>>();
    if roots != effective_roots {
        return evidence("root order descends differently");
    }
    scene.roots.push(RootSet {
        name: "FBX root".into(),
        roots,
    });
    scene.default_root_set = Some(RootSetId::new(0));
    let m = &actual.meshes()[mesh.effective_index];
    if m.reversed_winding()
        || !m.materials().is_empty()
        || !m.color_sets().is_empty()
        || !m.blend_deformers().is_empty()
        || m.triangles().len() % 3 != 0
    {
        return evidence("unqualified geometry layout");
    }
    let corner_normals = m
        .normals()
        .map(|v| expanded(v.values(), v.indices()))
        .transpose()?;
    let mut uv_sets = Vec::new();
    for (i, u) in m.uv_sets().iter().enumerate() {
        if u.tangent().is_some() || u.bitangent().is_some() {
            return evidence("unqualified tangent");
        }
        uv_sets.push(UvSet {
            set: u16::try_from(i).map_err(|_| KnownSkinError::Evidence("UV extent"))?,
            name: u.name().to_owned(),
            corners: expanded(u.uv().values(), u.uv().indices())?,
        });
    }
    scene.primitives.push(Primitive {
        positions: m.positions().values().to_vec(),
        corner_to_position: m.positions().indices().to_vec(),
        triangles: m.triangles().as_chunks::<3>().0.to_vec(),
        corner_normals,
        corner_tangents: None,
        color_sets: vec![],
        uv_sets,
        morph_targets: vec![],
        material: None,
    });
    scene.meshes.push(Mesh {
        name: m.name().to_owned(),
        primitives: vec![PrimitiveId::new(0)],
        morph_slots: vec![],
        default_morph_weights: None,
    });

    let mut joints = Vec::new();
    let mut palette = Vec::new();
    for c in &skin.clusters {
        let id = *ids
            .get(&c.target_source)
            .ok_or(KnownSkinError::Evidence("cluster node identity"))?;
        let source = &actual.skin_clusters()[c.effective_index];
        if source.bone_node != Some(c.target_effective_index)
            || source.source_id != Some(c.source.0)
        {
            return evidence("cluster identity mismatch");
        }
        let bone_bind_world = Affine64(source.bind_to_world.0);
        let geometry_to_bone = Affine64(source.geometry_to_bone.0);
        if bone_bind_world != c.codec_bind_to_world {
            return evidence("cluster world witness differs");
        }
        let n = graph
            .nodes()
            .iter()
            .find(|n| n.source == c.target_source)
            .ok_or(KnownSkinError::Evidence("missing bone node"))?;
        // This fixture was independently evaluated at the authored rest pose.
        if n.effective_world.max_abs_difference(bone_bind_world) > 1e-6 {
            return evidence("source pose is not witnessed bind rest");
        }
        if bone_bind_world
            .compose(geometry_to_bone)
            .max_abs_difference(attachment.geometry_world)
            > 1e-6
        {
            return evidence("source bind relation differs");
        }
        joints.push(id);
        palette.push(JointBind {
            bone_bind_world,
            geometry_to_bone,
        });
    }
    let unique: BTreeSet<_> = joints.iter().copied().collect();
    if unique.len() != joints.len() {
        return evidence("duplicate joint");
    }
    let skeleton_roots = joints
        .iter()
        .copied()
        .filter(|j| {
            scene.nodes[j.index()]
                .parent
                .is_none_or(|p| !unique.contains(&p))
        })
        .collect::<Vec<_>>();
    let [skeleton_root] = skeleton_roots.as_slice() else {
        return evidence("multiple source skin roots not qualified");
    };
    scene.skins.push(Skin {
        name: "FBX source skin".into(),
        joints: joints.clone(),
        skeleton_root: Some(*skeleton_root),
        inverse_bind_palette: None,
    });
    let rows = w
        .control_points
        .iter()
        .enumerate()
        .map(|(i, cp)| {
            if cp.source_control_point != i
                || cp.codec_effective_position != scene.primitives[0].positions[i]
            {
                return evidence("point witness differs");
            }
            cp.influences
                .iter()
                .map(|v| {
                    let slot = v.cluster_slot;
                    if slot >= joints.len() || ids.get(&v.target_source) != Some(&joints[slot]) {
                        return evidence("influence identity differs");
                    }
                    Ok(Influence {
                        joint_slot: slot as u32,
                        weight: f64::from_bits(v.weight_bits),
                    })
                })
                .collect::<Result<Vec<_>, KnownSkinError>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    scene.bindings.push(SkinBinding {
        deformation: Default::default(),
        mesh: MeshId::new(0),
        skin: SkinId::new(0),
        evidence: BindEvidence::ExplicitWorld {
            mesh_bind_world: attachment.geometry_world,
            joints: palette,
        },
        influences: vec![PrimitiveInfluences {
            primitive: PrimitiveId::new(0),
            rows,
        }],
    });
    let v = scene
        .validate(&Limits::default())
        .map_err(KnownSkinError::Validation)?;
    for g in graph.nodes() {
        if v.world(ids[&g.source])
            .is_none_or(|m| m.max_abs_difference(g.effective_world) > 1e-7)
        {
            return evidence("canonical source world differs");
        }
    }
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn blender(v: [f64; 3]) -> [f64; 3] {
        [v[0], -v[2], v[1]]
    }
    fn cmp_unordered(got: Vec<[f64; 3]>, expected: &[[f64; 3]]) {
        let mut left = expected.to_vec();
        for row in got {
            let i = left
                .iter()
                .position(|v| v.iter().zip(row).all(|(a, b)| (a - b).abs() < 2e-6))
                .unwrap_or_else(|| panic!("unexpected Blender point {row:?} vs {left:?}"));
            left.remove(i);
        }
        assert!(left.is_empty());
    }
    #[test]
    fn actual_source_scene_bind_and_independent_blender_pose() {
        let v = decode_known_bind_scene(KnownGraphFixture::Bind.bytes()).unwrap();
        let s = v.scene();
        assert_eq!(s.bindings.len(), 1);
        assert_eq!(s.skins[0].joints.len(), 2);
        let mut world = (0..s.nodes.len())
            .map(|i| v.world(NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        let rest = (0..3)
            .map(|p| {
                blender(
                    v.deform_point(BindingId::new(0), PrimitiveId::new(0), p, &world)
                        .unwrap(),
                )
            })
            .collect();
        cmp_unordered(rest, &[[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]]);
        let child = *s.skins[0]
            .joints
            .iter()
            .find(|j| s.nodes[j.index()].name == "Child")
            .unwrap();
        let child_world = world[child.index()];
        let pivot: [f64; 3] = child_world.0[9..].try_into().unwrap();
        let rotation = Affine64([0., 0., -1., 0., 1., 0., 1., 0., 0., 0., 0., 0.]);
        world[child.index()] = Affine64::translation(pivot)
            .compose(rotation)
            .compose(Affine64::translation(pivot.map(|v| -v)))
            .compose(child_world);
        let posed = (0..3)
            .map(|p| {
                blender(
                    v.deform_point(BindingId::new(0), PrimitiveId::new(0), p, &world)
                        .unwrap(),
                )
            })
            .collect();
        cmp_unordered(posed, &[[2., 3., 1.], [3., 3., 1.], [3., 4., 1.]]);
        let transfer = crate::skin::project_skins(&v).unwrap();
        assert_eq!(transfer.len(), 1);
        assert_eq!(
            transfer[0].primitives[0].skin_weights[2],
            [0.5, 0.5, 0., 0.]
        );
        assert!(decode_known_bind_scene(KnownGraphFixture::Animated.bytes()).is_err());
    }
}
