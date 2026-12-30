use m2m_scene::{reviewed_branch::*, *};
fn id(i: u32) -> NodeId {
    NodeId::new(i)
}
fn node(name: &str, parent: Option<NodeId>, local: Affine64) -> Node {
    Node {
        name: name.into(),
        source_id: Some(format!("original-{name}")),
        parent,
        local,
        instance: None,
    }
}
fn source() -> Scene {
    let donor = Affine64([0., 2., 0., -3., 0., 0., 0., 0., 4., 3., 2., 1.]);
    let child_local = Affine64::translation([0., 1., 0.]);
    let child_world = donor.compose(child_local);
    let mut scene = Scene {
        source: SourceIdentity {
            format: "fixture".into(),
            content_sha256: Some([7; 32]),
            ..SourceIdentity::default()
        },
        nodes: vec![
            node("armature", None, Affine64::IDENTITY),
            node("torso", Some(id(0)), donor),
            node("original-arm", Some(id(1)), child_local),
            node("mesh", None, Affine64::IDENTITY),
        ],
        roots: vec![RootSet {
            name: "root".into(),
            roots: vec![id(0), id(3)],
        }],
        default_root_set: Some(RootSetId::new(0)),
        meshes: vec![Mesh {
            name: "source mesh".into(),
            primitives: vec![PrimitiveId::new(0)],
            morph_slots: vec![],
            default_morph_weights: None,
        }],
        primitives: vec![Primitive {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            corner_to_position: vec![0, 1, 2],
            triangles: vec![[0, 1, 2]],
            corner_normals: Some(vec![[0., 0., 1.]; 3]),
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![UvSet {
                set: 0,
                name: "Source UV".into(),
                corners: vec![[0., 0.], [1., 0.], [0., 1.]],
            }],
            material: Some(MaterialId::new(0)),
            morph_targets: vec![],
        }],
        materials: vec![Material {
            name: "source mat".into(),
            model: MaterialModel::Pbr {
                base: [0.5, 0.2, 0.7, 1.],
                metallic: 0.3,
                roughness: 0.6,
                emissive: [0., 0., 0.],
            },
            alpha: AlphaMode::Opaque,
            double_sided: false,
            gltf: None,
            textures: vec![],
        }],
        // Deliberate existing non-parent-first palette: never reorder it.
        skins: vec![Skin {
            name: "source skin".into(),
            joints: vec![id(2), id(1)],
            skeleton_root: Some(id(1)),
            inverse_bind_palette: Some(vec![
                child_world.inverse().unwrap(),
                donor.inverse().unwrap(),
            ]),
        }],
        clips: vec![AnimationClip {
            name: "existing arm animation".into(),
            duration: 1.,
            provenance: ClipProvenance::Authored,
            channels: vec![Channel {
                node: id(2),
                values: ChannelValue::Translation(Track {
                    interpolation: Interpolation::Linear,
                    keys: vec![
                        Key {
                            time: 0.,
                            value: [0., 1., 0.],
                            in_tangent: None,
                            out_tangent: None,
                        },
                        Key {
                            time: 1.,
                            value: [0., 2., 0.],
                            in_tangent: None,
                            out_tangent: None,
                        },
                    ],
                }),
            }],
        }],
        ..Scene::default()
    };
    scene.nodes[3].instance = Some(MeshInstance {
        mesh: MeshId::new(0),
        geometry_to_node: Affine64::IDENTITY,
        binding: Some(BindingId::new(0)),
        morph_weights: None,
    });
    scene.bindings.push(SkinBinding {
        deformation: SkinDeformation::LinearNormalized,
        mesh: MeshId::new(0),
        skin: SkinId::new(0),
        evidence: BindEvidence::SkinInverseBindPalette,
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
                        weight: 0.25,
                    },
                    Influence {
                        joint_slot: 1,
                        weight: 0.75,
                    },
                ],
            ],
        }],
    });
    scene
}
fn review(scene: &ValidatedScene) -> ReviewedBranchRequest {
    let s = scene.scene();
    let parent_world = scene.world(id(1)).unwrap();
    ReviewedBranchRequest {
        expected_revision: 41,
        expected_source_sha256: s.source.content_sha256,
        expected_node_count: s.nodes.len(),
        expected_skin_count: s.skins.len(),
        expected_binding_count: s.bindings.len(),
        target: ReviewedBranchTarget::ExistingSkin {
            skin: SkinId::new(0),
            expected_joints: vec![id(2), id(1)],
        },
        parent: id(1),
        expected_parent_slot: 1,
        expected_parent_name: s.nodes[1].name.clone(),
        expected_parent_world: parent_world,
        minimum_segment_length: 0.,
        chain: vec![
            ReviewedBranchPoint {
                name: "new-branch-a".into(),
                world_position: parent_world.transform_point([1., 0., 0.]),
            },
            ReviewedBranchPoint {
                name: "new-branch-b".into(),
                world_position: parent_world.transform_point([1., 2., 0.]),
            },
            ReviewedBranchPoint {
                name: "new-branch-c".into(),
                world_position: parent_world.transform_point([1., 2., 1.]),
            },
        ],
    }
}
#[test]
fn arbitrary_internal_parent_append_preserves_old_graph_and_world_skin() {
    let original = source().validate(&Limits::default()).unwrap();
    let request = review(&original);
    let preview = preview_reviewed_branch(&original, 41, &request, &Limits::default()).unwrap();
    let new = preview.scene.scene();
    let old = original.scene();
    assert_eq!(preview.source_revision, 41);
    assert_eq!(preview.prior_joint_count, 2);
    assert_eq!(preview.preexisting_binding_count, 1);
    assert_eq!(new.nodes.len(), 7);
    assert_eq!(new.skins[0].joints, vec![id(2), id(1), id(4), id(5), id(6)]);
    assert_eq!(new.skins[0].skeleton_root, old.skins[0].skeleton_root);
    assert_eq!(
        &new.skins[0].inverse_bind_palette.as_ref().unwrap()[..2],
        old.skins[0].inverse_bind_palette.as_ref().unwrap()
    );
    assert_eq!(new.nodes[2].parent, Some(id(1))); // original child remains.
    for (i, p) in preview.appended.iter().enumerate() {
        assert_eq!(p.node, id(4 + i as u32));
        assert_eq!(p.joint_slot, 2 + i);
        assert_eq!(p.parent, if i == 0 { id(1) } else { id(3 + i as u32) });
        assert_eq!(p.world_position, request.chain[i].world_position);
        assert_eq!(
            p.inverse_bind,
            Some(new.skins[0].inverse_bind_palette.as_ref().unwrap()[2 + i])
        );
        assert!(new.nodes[p.node.index()].source_id.is_none());
        assert!(new.nodes[p.node.index()].instance.is_none());
    }
    assert_eq!(format!("{:?}", &new.nodes[..4]), format!("{:?}", old.nodes));
    // Entire original source geometry, UV/material/texture/animation and
    // old influence arrays clone unchanged. Do not compare only counts.
    assert_eq!(format!("{:?}", new.source), format!("{:?}", old.source));
    assert_eq!(format!("{:?}", new.roots), format!("{:?}", old.roots));
    assert_eq!(format!("{:?}", new.meshes), format!("{:?}", old.meshes));
    assert_eq!(
        format!("{:?}", new.primitives),
        format!("{:?}", old.primitives)
    );
    assert_eq!(
        format!("{:?}", new.materials),
        format!("{:?}", old.materials)
    );
    assert_eq!(format!("{:?}", new.textures), format!("{:?}", old.textures));
    assert_eq!(format!("{:?}", new.images), format!("{:?}", old.images));
    assert_eq!(format!("{:?}", new.bindings), format!("{:?}", old.bindings));
    assert_eq!(format!("{:?}", new.clips), format!("{:?}", old.clips));
    // All stored source skin rows retain only their old slots.
    assert!(new.bindings[0].influences[0]
        .rows
        .iter()
        .flatten()
        .all(|i| i.joint_slot < 2));
    // Independent posed donor nonuniform/skew linear block. Actual existing
    // deformed vertices remain exactly unchanged; hypothetical new palette
    // lanes equal donor transformation without assigning them to any vertex.
    let mut old_pose: Vec<_> = (0..4).map(|i| original.world(id(i)).unwrap()).collect();
    old_pose[1] = Affine64([2., 0.5, 0., 0., 1.25, 0., 0., 0., 3., -4., 5., 8.]);
    old_pose[2] = old_pose[1].compose(old.nodes[2].local);
    let mut pose = old_pose.clone();
    let mut cumulative = [0.; 3];
    for joint in &preview.appended {
        for (total, offset) in cumulative.iter_mut().zip(joint.local_translation) {
            *total += offset;
        }
        pose.push(old_pose[1].compose(Affine64::translation(cumulative)));
        let donor = old_pose[1].compose(old.skins[0].inverse_bind_palette.as_ref().unwrap()[1]);
        assert!(
            pose[joint.node.index()]
                .compose(joint.inverse_bind.unwrap())
                .max_abs_difference(donor)
                < 1e-10
        );
    }
    for i in 0..3 {
        let expected = original
            .deform_point(BindingId::new(0), PrimitiveId::new(0), i, &old_pose)
            .unwrap();
        let actual = preview
            .scene
            .deform_point(BindingId::new(0), PrimitiveId::new(0), i, &pose)
            .unwrap();
        assert_eq!(actual.map(f64::to_bits), expected.map(f64::to_bits));
    }
}
#[test]
fn unbound_seed_and_existing_unbound_palette_never_invent_binding() {
    let mut raw = source();
    raw.skins.clear();
    raw.bindings.clear();
    raw.nodes[3].instance.as_mut().unwrap().binding = None;
    let original = raw.validate(&Limits::default()).unwrap();
    let mut request = review(&original);
    request.target = ReviewedBranchTarget::UnboundSeed {
        name: "reviewed-seed".into(),
        root: id(1),
        reviewed_joints: vec![id(2), id(1)],
    };
    let staged = preview_reviewed_branch(&original, 41, &request, &Limits::default()).unwrap();
    assert_eq!(staged.preexisting_binding_count, 0);
    assert!(staged.scene.scene().bindings.is_empty());
    assert_eq!(
        staged.scene.scene().nodes[3]
            .instance
            .as_ref()
            .unwrap()
            .binding,
        None
    );
    assert!(staged.scene.scene().skins[0].inverse_bind_palette.is_none());
    assert!(staged.appended.iter().all(|j| j.inverse_bind.is_none()));
    assert_eq!(
        staged.scene.scene().skins[0].joints,
        vec![id(2), id(1), id(4), id(5), id(6)]
    );
    // Later append under an actual newly defined branch endpoint, still no
    // weighting or fake binding and all prior palette slots remain in place.
    let mut follow = review(&staged.scene);
    follow.expected_revision = 42;
    follow.parent = id(6);
    follow.expected_parent_slot = 4;
    follow.expected_parent_name = "new-branch-c".into();
    follow.expected_parent_world = staged.scene.world(id(6)).unwrap();
    follow.target = ReviewedBranchTarget::ExistingSkin {
        skin: SkinId::new(0),
        expected_joints: vec![id(2), id(1), id(4), id(5), id(6)],
    };
    follow.chain = vec![ReviewedBranchPoint {
        name: "next-segment".into(),
        world_position: follow.expected_parent_world.transform_point([0., 1., 0.]),
    }];
    let again = preview_reviewed_branch(&staged.scene, 42, &follow, &Limits::default()).unwrap();
    assert_eq!(again.appended[0].joint_slot, 5);
    assert_eq!(again.appended[0].node, id(7));
    assert!(
        again.scene.scene().skins[0].inverse_bind_palette.is_none()
            && again.scene.scene().bindings.is_empty()
    );
}
#[test]
fn invalid_review_and_geometry_refuse_without_source_mutation() {
    use ReviewedBranchError::*;
    let scene = source().validate(&Limits::default()).unwrap();
    let initial = format!("{:?}", scene.scene());
    let original = review(&scene);
    let run = |r: &ReviewedBranchRequest| {
        preview_reviewed_branch(&scene, 41, r, &Limits::default()).unwrap_err()
    };
    let mut r = original.clone();
    r.expected_revision = 42;
    assert_eq!(run(&r), StaleReview);
    r = original.clone();
    r.expected_source_sha256 = Some([8; 32]);
    assert_eq!(run(&r), StaleReview);
    r = original.clone();
    r.expected_parent_slot = 0;
    assert_eq!(run(&r), StaleReview);
    r = original.clone();
    r.parent = id(99);
    assert_eq!(run(&r), UnknownParent);
    r = original.clone();
    r.parent = id(0);
    r.expected_parent_name = "armature".into();
    r.expected_parent_world = scene.world(id(0)).unwrap();
    assert_eq!(run(&r), ParentNotInPalette);
    r = original.clone();
    r.minimum_segment_length = f64::NAN;
    assert_eq!(run(&r), InvalidMinimumSegment);
    r = original.clone();
    r.chain[0].world_position = [f64::INFINITY, 0., 0.];
    assert_eq!(run(&r), NonFinitePoint { chain_index: 0 });
    r = original.clone();
    r.chain[0].world_position = [3., 2., 1.];
    assert_eq!(run(&r), ZeroOrShortSegment { chain_index: 0 });
    r = original.clone();
    r.chain[1].world_position = r.chain[0].world_position;
    assert_eq!(run(&r), ZeroOrShortSegment { chain_index: 1 });
    r = original.clone();
    r.chain[0].name = "original-arm".into();
    assert_eq!(run(&r), InvalidName { chain_index: 0 });
    r = original.clone();
    r.chain[1].name = r.chain[0].name.clone();
    assert_eq!(run(&r), InvalidName { chain_index: 1 });
    r = original.clone();
    r.chain.clear();
    assert_eq!(run(&r), ResourceLimit);
    r = original.clone();
    r.target = ReviewedBranchTarget::ExistingSkin {
        skin: SkinId::new(9),
        expected_joints: vec![id(2), id(1)],
    };
    assert_eq!(run(&r), UnknownSkin);
    assert_eq!(format!("{:?}", scene.scene()), initial);
    let limits = Limits {
        nodes: 6,
        ..Limits::default()
    };
    assert_eq!(
        preview_reviewed_branch(&scene, 41, &original, &limits).unwrap_err(),
        ResourceLimit
    );
}
#[test]
fn ambiguous_parent_and_unsupported_binding_refuse_typed() {
    use ReviewedBranchError::*;
    let mut raw = source();
    let donor = raw.nodes[1].local;
    let child = donor.compose(raw.nodes[2].local);
    raw.bindings[0].evidence = BindEvidence::ExplicitWorld {
        mesh_bind_world: Affine64::IDENTITY,
        joints: vec![
            JointBind {
                bone_bind_world: child,
                geometry_to_bone: child.inverse().unwrap(),
            },
            JointBind {
                bone_bind_world: donor,
                geometry_to_bone: donor.inverse().unwrap(),
            },
        ],
    };
    let v = raw.validate(&Limits::default()).unwrap();
    assert_eq!(
        preview_reviewed_branch(&v, 41, &review(&v), &Limits::default()).unwrap_err(),
        UnsupportedBinding
    );
    let mut raw = source();
    raw.skins.push(raw.skins[0].clone());
    let v = raw.validate(&Limits::default()).unwrap();
    assert_eq!(
        preview_reviewed_branch(&v, 41, &review(&v), &Limits::default()).unwrap_err(),
        AmbiguousParent
    );
    let mut raw = source();
    raw.nodes[2].name = "torso".into();
    let v = raw.validate(&Limits::default()).unwrap();
    assert_eq!(
        preview_reviewed_branch(&v, 41, &review(&v), &Limits::default()).unwrap_err(),
        AmbiguousParent
    );
}

#[test]
fn singular_parent_and_invalid_unbound_seed_refuse() {
    use ReviewedBranchError::*;
    let mut raw = source();
    raw.nodes[1].local = Affine64([0., 0., 0., 0., 0., 0., 0., 0., 0., 3., 2., 1.]);
    let v = raw.validate(&Limits::default()).unwrap();
    let mut r = review(&v);
    r.chain[0].world_position = [4., 2., 1.];
    assert_eq!(
        preview_reviewed_branch(&v, 41, &r, &Limits::default()).unwrap_err(),
        SingularParent { chain_index: 0 }
    );

    let mut raw = source();
    raw.skins.clear();
    raw.bindings.clear();
    raw.nodes[3].instance.as_mut().unwrap().binding = None;
    let v = raw.validate(&Limits::default()).unwrap();
    let mut r = review(&v);
    r.target = ReviewedBranchTarget::UnboundSeed {
        name: "seed".into(),
        root: id(2),
        reviewed_joints: vec![id(2), id(1)],
    };
    assert_eq!(
        preview_reviewed_branch(&v, 41, &r, &Limits::default()).unwrap_err(),
        InvalidSeed
    );
    r.target = ReviewedBranchTarget::UnboundSeed {
        name: "seed".into(),
        root: id(1),
        reviewed_joints: vec![id(1), id(3)],
    };
    assert_eq!(
        preview_reviewed_branch(&v, 41, &r, &Limits::default()).unwrap_err(),
        InvalidSeed
    );
}
