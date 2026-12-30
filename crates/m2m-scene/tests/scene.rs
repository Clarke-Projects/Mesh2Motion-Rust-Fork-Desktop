use m2m_scene::*;

const EMBEDDED_PNG: &[u8] = include_bytes!("fixtures/asymmetric-embedded.png");

fn node(name: &str, parent: Option<NodeId>, t: [f64; 3]) -> Node {
    Node {
        name: name.into(),
        source_id: None,
        parent,
        local: Affine64::translation(t),
        instance: None,
    }
}
fn triangle(material: Option<MaterialId>, uv: [[f64; 2]; 3]) -> Primitive {
    Primitive {
        positions: vec![[0., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
        corner_to_position: vec![0, 1, 2],
        triangles: vec![[0, 1, 2]],
        corner_normals: None,
        corner_tangents: None,
        color_sets: vec![],
        uv_sets: vec![UvSet {
            set: 0,
            name: "PanelUV".into(),
            corners: uv.to_vec(),
        }],
        material,
        morph_targets: vec![],
    }
}
fn scene() -> Scene {
    let mut scene = Scene {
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
            name: "triangle".into(),
            primitives: vec![PrimitiveId::new(0)],
            morph_slots: vec![],
            default_morph_weights: None,
        }],
        primitives: vec![triangle(None, [[0., 0.], [0., 1.], [1., 1.]])],
        skins: vec![Skin {
            name: "skin".into(),
            joints: vec![NodeId::new(1), NodeId::new(2)],
            skeleton_root: Some(NodeId::new(0)),
            inverse_bind_palette: None,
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
    scene
}
fn explicit_world_mut(binding: &mut SkinBinding) -> (&mut Affine64, &mut Vec<JointBind>) {
    match &mut binding.evidence {
        BindEvidence::ExplicitWorld {
            mesh_bind_world,
            joints,
        } => (mesh_bind_world, joints),
        BindEvidence::SkinInverseBindPalette => panic!("expected explicit bind-world test fixture"),
    }
}

fn validate_error(scene: Scene, expected: ErrorKind) {
    assert_eq!(
        scene.validate(&Limits::default()).unwrap_err().kind,
        expected
    );
}
fn close(got: [f64; 3], expected: [f64; 3]) {
    for (a, b) in got.iter().zip(expected) {
        assert!((a - b).abs() < 1e-10, "{got:?} != {expected:?}");
    }
}

#[test]
fn exact_mixed_bind_world_and_posed_points() {
    // Analytic world-space equivalent of independently authored two-bone Blender
    // oracle: Root and Child each have an exclusive weight; the third blends both.
    let v = scene().validate(&Limits::default()).unwrap();
    close(
        v.geometry_world(NodeId::new(3))
            .unwrap()
            .transform_point([0., 0., 0.]),
        [3., 3., 1.],
    );
    let mut pose: Vec<_> = (0..4).map(|i| v.world(NodeId::new(i)).unwrap()).collect();
    let rest = [[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]];
    for (i, p) in rest.into_iter().enumerate() {
        close(
            v.deform_point(BindingId::new(0), PrimitiveId::new(0), i, &pose)
                .unwrap(),
            p,
        );
    }
    let rz90 = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
    pose[2] = pose[2].compose(rz90);
    // Mixed vertex is (4,4,1)/2+(2,4,1)/2=(3,4,1).
    let posed = [[3., 3., 1.], [2., 3., 1.], [3., 4., 1.]];
    for (i, p) in posed.into_iter().enumerate() {
        close(
            v.deform_point(BindingId::new(0), PrimitiveId::new(0), i, &pose)
                .unwrap(),
            p,
        );
    }
    // Independent FBX oracle sorted the same three points, not mesh ordering.
}

#[test]
fn affine_column_convention_inverse_and_parent_rotation() {
    let a = Affine64([0., 2., 0., -3., 0., 0., 0., 0., 4., 3., 2., 1.]);
    let b = Affine64::translation([1., 2., 3.]);
    close(a.compose(b).transform_point([0., 0., 0.]), [-3., 4., 13.]);
    close(
        a.inverse()
            .unwrap()
            .transform_point(a.transform_point([1., 2., 3.])),
        [1., 2., 3.],
    );
    assert!(
        a.compose(a.inverse().unwrap())
            .max_abs_difference(Affine64::IDENTITY)
            < 1e-10
    );
    assert!(Affine64([0.; 12]).inverse().is_none());
}

#[test]
fn multiple_roots_and_instances_have_distinct_worlds_and_bindings() {
    let mut s = scene();
    s.nodes.push(node("Mesh", None, [6., 3., 1.])); // duplicate name legal, distinct ID
    s.roots.push(RootSet {
        name: "other".into(),
        roots: vec![NodeId::new(4)],
    });
    let mut second = s.bindings[0].clone();
    let (mesh_bind_world, joints) = explicit_world_mut(&mut second);
    *mesh_bind_world = Affine64::translation([6., 3., 1.]);
    for j in joints {
        j.geometry_to_bone = j
            .bone_bind_world
            .inverse()
            .unwrap()
            .compose(*mesh_bind_world);
    }
    s.bindings.push(second);
    s.nodes[4].instance = Some(MeshInstance {
        mesh: MeshId::new(0),
        geometry_to_node: Affine64::IDENTITY,
        binding: Some(BindingId::new(1)),
        morph_weights: None,
    });
    let validated = s.validate(&Limits::default()).unwrap();
    assert_eq!(
        validated.scene().nodes[3].name,
        validated.scene().nodes[4].name
    );
    close(
        validated
            .geometry_world(NodeId::new(4))
            .unwrap()
            .transform_point([0., 0., 0.]),
        [6., 3., 1.],
    );
    let worlds: Vec<_> = (0..5)
        .map(|i| validated.world(NodeId::new(i)).unwrap())
        .collect();
    close(
        validated
            .deform_point(BindingId::new(1), PrimitiveId::new(0), 2, &worlds)
            .unwrap(),
        [7., 4., 1.],
    );
}

fn material_scene() -> Scene {
    let mut s = scene();
    s.nodes[3].instance.as_mut().unwrap().binding = None;
    s.bindings.clear();
    s.skins.clear();
    // Two primitive material splits preserve position/UV corner semantics.
    s.primitives[0] = triangle(
        Some(MaterialId::new(0)),
        [[0.125, 0.125], [0.125, 0.875], [0.875, 0.125]],
    );
    let mut second = triangle(
        Some(MaterialId::new(1)),
        [[0.25, 0.25], [0.25, 0.75], [0.75, 0.75]],
    );
    s.primitives[0].positions = vec![[0., 0., 0.], [2., 0., 0.], [0., 1., 0.]];
    s.primitives[0].uv_sets[0].corners = vec![[0.125, 0.125], [0.875, 0.125], [0.125, 0.875]];
    second.positions = vec![[2., 0., 0.], [2., 1., 0.], [0., 1., 0.]];
    second.uv_sets[0].corners = vec![[0.25, 0.25], [0.75, 0.75], [0.25, 0.75]];
    let (sx, cx) = 0.25_f64.sin_cos();
    let (sy, cy) = (-0.5_f64).sin_cos();
    let (sz, cz) = 0.7_f64.sin_cos();
    let rx = Affine64([1., 0., 0., 0., cx, sx, 0., -sx, cx, 0., 0., 0.]);
    let ry = Affine64([cy, 0., -sy, 0., 1., 0., sy, 0., cy, 0., 0., 0.]);
    let rz = Affine64([cz, sz, 0., -sz, cz, 0., 0., 0., 1., 0., 0., 0.]);
    let scale = Affine64([1.3, 0., 0., 0., 0.7, 0., 0., 0., 1.1, 0., 0., 0.]);
    s.nodes[3].local = Affine64::translation([3., -2., 1.5])
        .compose(rz)
        .compose(ry)
        .compose(rx)
        .compose(scale);
    s.primitives.push(second);
    s.meshes[0].primitives.push(PrimitiveId::new(1));
    s.materials = vec![
        Material {
            name: "ColorPanel".into(),
            model: MaterialModel::Pbr {
                base: [1.; 4],
                metallic: 0.,
                roughness: 0.5,
                emissive: [0.; 3],
            },
            alpha: AlphaMode::Opaque,
            double_sided: false,
            gltf: None,
            textures: vec![TextureBinding {
                role: TextureRole::BaseColor,
                texture: TextureId::new(0),
                uv_set: 0,
                offset: [0.; 2],
                scale: [1.; 2],
                rotation: 0.,
                color_space: ColorSpace::Srgb,
            }],
        },
        Material {
            name: "PlainBlue".into(),
            model: MaterialModel::Phong {
                diffuse: [0.04, 0.12, 0.64, 1.],
                specular: [0.; 3],
                shininess: 12.,
                emissive: [0.; 3],
            },
            alpha: AlphaMode::Opaque,
            double_sided: true,
            gltf: None,
            textures: vec![],
        },
    ];
    s.textures.push(Texture {
        name: "base_color_texture".into(),
        image: ImageId::new(0),
        sampler: Some(SamplerId::new(0)),
    });
    s.samplers.push(Sampler {
        wrap_u: Wrap::Clamp,
        wrap_v: Wrap::Repeat,
        mag: Some(MagFilter::Nearest),
        min: Some(MinFilter::Nearest),
    });
    // Exact contained PNG extracted by Blender from the independent FBX fixture.
    // Graph validator is not an image decoder; bytes remain opaque here.
    s.images.push(Image {
        name: "AsymmetricPixels".into(),
        mime: ImageMime::Png,
        encoded: EMBEDDED_PNG.to_vec(),
        sha256: None,
        dimensions: Some([2, 2]),
    });
    s
}

#[test]
fn material_graph_preserves_uv_seams_per_primitive_and_image_identity() {
    let validated = material_scene().validate(&Limits::default()).unwrap();
    let world = validated.geometry_world(NodeId::new(3)).unwrap();
    let expected = [
        [3., -2., 1.5],
        [4.7452, -0.5301, 2.7465],
        [2.4996, -1.5347, 1.652],
    ];
    for (p, want) in validated.scene().primitives[0]
        .positions
        .iter()
        .zip(expected)
    {
        let actual = world.transform_point(*p);
        for (a, b) in actual.iter().zip(want) {
            assert!((a - b).abs() < 0.00006, "{actual:?} != {want:?}");
        }
    }
    let s = validated.scene();
    assert_eq!(s.primitives[0].material, Some(MaterialId::new(0)));
    assert_eq!(s.primitives[1].material, Some(MaterialId::new(1)));
    assert_ne!(
        s.primitives[0].uv_sets[0].corners[1],
        s.primitives[1].uv_sets[0].corners[0]
    );
    let texture = s.materials[0].textures[0].texture;
    let image = s.textures[texture.index()].image;
    assert_eq!(s.images[image.index()].encoded, EMBEDDED_PNG);
    assert_eq!(EMBEDDED_PNG.len(), 623);
}

#[test]
fn refuses_invalid_graph_and_references() {
    let mut s = scene();
    s.nodes[1].parent = Some(NodeId::new(999));
    validate_error(s, ErrorKind::InvalidReference);
    let mut s = scene();
    s.nodes[1].parent = Some(NodeId::new(2));
    validate_error(s, ErrorKind::InvalidGraph);
    let mut s = scene();
    s.roots[0].roots.push(NodeId::new(1));
    validate_error(s, ErrorKind::InvalidGraph);
    let mut s = scene();
    s.primitives[0].triangles[0][1] = 100;
    validate_error(s, ErrorKind::InvalidReference);
    let mut s = scene();
    s.skins[0].joints.push(NodeId::new(1));
    validate_error(s, ErrorKind::InvalidGraph);
    let mut s = scene();
    s.nodes[3].instance.as_mut().unwrap().binding = Some(BindingId::new(1));
    validate_error(s, ErrorKind::InvalidReference);
    let mut s = scene();
    s.nodes[3].instance.as_mut().unwrap().binding = None;
    validate_error(s, ErrorKind::InvalidGraph);
}

#[test]
fn refuses_wrong_weights_bind_and_nonfinite_data() {
    let mut s = scene();
    s.bindings[0].influences[0].rows[2][1].weight = -0.5;
    validate_error(s, ErrorKind::InvalidValue);
    let mut s = scene();
    s.bindings[0].influences[0].rows[2][0].weight = f64::NAN;
    validate_error(s, ErrorKind::InvalidValue);
    let mut s = scene();
    s.bindings[0].influences[0].rows[2][0].weight = 0.25;
    validate_error(s, ErrorKind::InvalidValue);
    let mut s = scene();
    s.bindings[0].influences[0].rows[0][0].joint_slot = 99;
    validate_error(s, ErrorKind::InvalidReference);
    let mut s = scene();
    explicit_world_mut(&mut s.bindings[0]).1[1].geometry_to_bone =
        Affine64::translation([1., 0., 0.]);
    validate_error(s, ErrorKind::InconsistentBind);
    let mut s = scene();
    s.nodes[1].local.0[0] = f64::INFINITY;
    validate_error(s, ErrorKind::InvalidValue);
    let mut s = scene();
    s.primitives[0].positions[0][2] = f64::NAN;
    validate_error(s, ErrorKind::InvalidValue);
}

#[test]
fn aggregate_limits_and_material_references() {
    for limits in [
        Limits {
            nodes: 3,
            ..Limits::default()
        },
        Limits {
            node_depth: 2,
            ..Limits::default()
        },
        Limits {
            influences: 3,
            ..Limits::default()
        },
        Limits {
            positions: 2,
            ..Limits::default()
        },
        Limits {
            records: 1,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            scene().validate(&limits).unwrap_err().kind,
            ErrorKind::LimitExceeded
        );
    }
    let mut s = material_scene();
    s.materials[0].textures[0].uv_set = 99;
    validate_error(s, ErrorKind::InvalidReference);
    let mut s = material_scene();
    s.textures[0].image = ImageId::new(3);
    validate_error(s, ErrorKind::InvalidReference);
    assert_eq!(
        material_scene()
            .validate(&Limits {
                encoded_bytes: 2,
                ..Limits::default()
            })
            .unwrap_err()
            .kind,
        ErrorKind::LimitExceeded
    );
    assert_eq!(
        material_scene()
            .validate(&Limits {
                image_pixels: 3,
                ..Limits::default()
            })
            .unwrap_err()
            .kind,
        ErrorKind::LimitExceeded
    );
}

#[test]
fn clips_target_node_ids_validate_cubic_tangents_and_duplicate_times() {
    let mut s = scene();
    let key = Key {
        time: 0.,
        value: [1., 2., 3.],
        in_tangent: Some([0.; 3]),
        out_tangent: Some([1.; 3]),
    };
    let channel = Channel {
        node: NodeId::new(0),
        values: ChannelValue::Translation(Track {
            interpolation: Interpolation::CubicSpline,
            keys: vec![key.clone()],
        }),
    };
    s.clips.push(AnimationClip {
        name: "nonbone actor".into(),
        duration: 1.,
        provenance: ClipProvenance::Authored,
        channels: vec![channel.clone()],
    });
    let v = s.clone().validate(&Limits::default()).unwrap();
    assert_eq!(v.scene().clips[0].channels[0].node, NodeId::new(0));
    let mut invalid = s.clone();
    invalid.clips[0].channels.push(channel);
    validate_error(invalid, ErrorKind::InvalidGraph);
    let mut invalid = s.clone();
    if let ChannelValue::Translation(t) = &mut invalid.clips[0].channels[0].values {
        t.keys.push(key.clone());
    }
    validate_error(invalid, ErrorKind::InvalidValue);
    if let ChannelValue::Translation(t) = &mut s.clips[0].channels[0].values {
        t.keys[0].out_tangent = None;
    }
    validate_error(s, ErrorKind::InvalidValue);
}

#[test]
fn pose_input_rejects_bad_reference_or_nonfinite() {
    let v = scene().validate(&Limits::default()).unwrap();
    assert_eq!(
        v.deform_point(BindingId::new(0), PrimitiveId::new(0), 0, &[])
            .unwrap_err()
            .kind,
        ErrorKind::InvalidValue
    );
    let mut p: Vec<_> = (0..4).map(|i| v.world(NodeId::new(i)).unwrap()).collect();
    p[1].0[0] = f64::NAN;
    assert_eq!(
        v.deform_point(BindingId::new(0), PrimitiveId::new(0), 0, &p)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidValue
    );
}

#[test]
fn sparse_influences_preserve_more_than_four_without_normalizing() {
    let mut s = scene();
    for i in 4..7 {
        s.nodes
            .push(node("joint", Some(NodeId::new(0)), [0., 0., 0.]));
        s.skins[0].joints.push(NodeId::new(i));
        let joints = explicit_world_mut(&mut s.bindings[0]).1;
        let bind = joints[0];
        joints.push(bind);
    }
    let authored = [0.1, 0.15, 0.2, 0.25, 0.3];
    s.bindings[0].influences[0].rows[0] = authored
        .into_iter()
        .enumerate()
        .map(|(i, weight)| Influence {
            joint_slot: i as u32,
            weight,
        })
        .collect();
    let v = s.validate(&Limits::default()).unwrap();
    let actual = &v.scene().bindings[0].influences[0].rows[0];
    assert_eq!(
        actual.iter().map(|v| v.weight).collect::<Vec<_>>(),
        authored
    );
    let worlds: Vec<_> = (0..7).map(|i| v.world(NodeId::new(i)).unwrap()).collect();
    close(
        v.deform_point(BindingId::new(0), PrimitiveId::new(0), 0, &worlds)
            .unwrap(),
        [3., 3., 1.],
    );
}

#[test]
fn detached_skin_retains_real_source_palette_without_fabricated_binding() {
    let source_palette = vec![
        Affine64::translation([0.25, 2., -1.]),
        Affine64::translation([-1., 0.5, 0.]),
    ];
    let mut s = scene();
    s.nodes.pop();
    s.roots[0].roots.pop();
    s.meshes.clear();
    s.primitives.clear();
    s.bindings.clear();
    s.skins[0].inverse_bind_palette = Some(source_palette.clone());
    let v = s.clone().validate(&Limits::default()).unwrap();
    assert!(v.scene().bindings.is_empty());
    assert!(v.scene().meshes.is_empty());
    assert_eq!(
        v.scene().skins[0].inverse_bind_palette.as_ref().unwrap(),
        &source_palette
    );
    let mut invalid = s.clone();
    invalid.skins[0]
        .inverse_bind_palette
        .as_mut()
        .unwrap()
        .pop();
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s;
    invalid.skins[0].inverse_bind_palette.as_mut().unwrap()[0] = Affine64([0.; 12]);
    validate_error(invalid, ErrorKind::InvalidValue);
}

#[test]
fn source_palette_lbs_is_exact_without_default_pose_or_mesh_world_as_bind_evidence() {
    let mut s = scene();
    let palette = vec![
        Affine64::translation([1., 0., 0.]),
        Affine64::translation([0., -2., 0.]),
    ];
    s.skins[0].inverse_bind_palette = Some(palette.clone());
    s.bindings[0].evidence = BindEvidence::SkinInverseBindPalette;
    // The source doesn't claim default node worlds are bind worlds. Two
    // instances share exactly the same skin palette despite different nodes.
    s.nodes.push(node("Second Mesh", None, [99., 10., 4.]));
    s.roots[0].roots.push(NodeId::new(4));
    let second = s.bindings[0].clone();
    s.bindings.push(second);
    s.nodes[4].instance = Some(MeshInstance {
        mesh: MeshId::new(0),
        geometry_to_node: Affine64::IDENTITY,
        binding: Some(BindingId::new(1)),
        morph_weights: None,
    });
    let v = s.clone().validate(&Limits::default()).unwrap();
    let mut pose: Vec<_> = (0..5).map(|i| v.world(NodeId::new(i)).unwrap()).collect();
    // point [1,1,0]; j0 default world [3,2,1] + IBM [1,0,0]
    // gives [5,3,1]; j1 [3,3,1]+IBM [0,-2,0] -> [4,2,1].
    // Both instances yield [4.5,2.5,1] by world-space LBS, not mesh-local.
    for id in [BindingId::new(0), BindingId::new(1)] {
        close(
            v.deform_point(id, PrimitiveId::new(0), 2, &pose).unwrap(),
            [4.5, 2.5, 1.],
        );
    }
    pose[2] = Affine64::translation([8., 3., 1.]);
    close(
        v.deform_point(BindingId::new(1), PrimitiveId::new(0), 2, &pose)
            .unwrap(),
        [7., 2.5, 1.],
    );
    s.skins[0].inverse_bind_palette = None;
    validate_error(s, ErrorKind::InconsistentBind);
}

#[test]
fn explicit_world_and_source_skin_palette_cannot_disagree() {
    let mut s = scene();
    let palette = explicit_world_mut(&mut s.bindings[0])
        .1
        .iter()
        .map(|j| j.geometry_to_bone)
        .collect::<Vec<_>>();
    s.skins[0].inverse_bind_palette = Some(palette);
    assert!(s.clone().validate(&Limits::default()).is_ok());
    s.skins[0].inverse_bind_palette.as_mut().unwrap()[0] = Affine64::IDENTITY;
    validate_error(s, ErrorKind::InconsistentBind);
}

#[test]
fn multiple_color_sets_preserve_order_arity_and_color_space() {
    let mut s = scene();
    s.primitives[0].color_sets = vec![
        ColorSet {
            set: 2,
            name: "COLOR_2".into(),
            components: ColorComponents::Rgba,
            color_space: ColorSpace::Srgb,
            corners: vec![[0.2, 0.3, 0.4, 0.5]; 3],
        },
        ColorSet {
            set: 0,
            name: "COLOR_0".into(),
            components: ColorComponents::Rgb,
            color_space: ColorSpace::Linear,
            corners: vec![[0.1, 0.8, 0.2, 1.]; 3],
        },
    ];
    let v = s.clone().validate(&Limits::default()).unwrap();
    let colors = &v.scene().primitives[0].color_sets;
    assert_eq!(
        (colors[0].set, colors[0].components, colors[0].color_space),
        (2, ColorComponents::Rgba, ColorSpace::Srgb)
    );
    assert_eq!(colors[0].corners[1], [0.2, 0.3, 0.4, 0.5]);
    assert_eq!(
        (colors[1].set, colors[1].components, colors[1].color_space),
        (0, ColorComponents::Rgb, ColorSpace::Linear)
    );
    let mut invalid = s.clone();
    invalid.primitives[0].color_sets[0].set = 0;
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s.clone();
    invalid.primitives[0].color_sets[1].corners[1][3] = 0.2;
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s.clone();
    invalid.primitives[0].color_sets[0].corners.pop();
    validate_error(invalid, ErrorKind::InvalidValue);
    let limits = Limits {
        attribute_values: 8,
        ..Limits::default()
    }; // UV=3 + both colors=6
    assert_eq!(
        s.validate(&limits).unwrap_err().kind,
        ErrorKind::LimitExceeded
    );
}

#[test]
fn gltf_ior_specular_clearcoat_and_color_channels_are_exact_and_checked() {
    let mut s = material_scene();
    s.materials[0].gltf = Some(GltfMaterialProperties {
        ior: Some(1.4500000476837158),
        specular: Some(GltfSpecular {
            factor: Some(0.9512194991111755),
            color_factor: Some([0.3, 0.7, 0.1]),
        }),
        clearcoat: Some(GltfClearcoat {
            factor: Some(0.),
            roughness_factor: Some(0.),
            normal_scale: Some(-0.2),
        }),
        normal_scale: Some(0.3),
        occlusion_strength: Some(0.6),
    });
    for (role, color_space) in [
        (TextureRole::SpecularStrength, ColorSpace::Linear),
        (TextureRole::SpecularColor, ColorSpace::Srgb),
        (TextureRole::Clearcoat, ColorSpace::Linear),
        (TextureRole::ClearcoatRoughness, ColorSpace::Linear),
        (TextureRole::ClearcoatNormal, ColorSpace::Linear),
        (TextureRole::Normal, ColorSpace::Linear),
        (TextureRole::Occlusion, ColorSpace::Linear),
    ] {
        s.materials[0].textures.push(TextureBinding {
            role,
            texture: TextureId::new(0),
            uv_set: 0,
            offset: [0.; 2],
            scale: [1.; 2],
            rotation: 0.,
            color_space,
        });
    }
    let v = s.clone().validate(&Limits::default()).unwrap();
    let m = &v.scene().materials[0];
    let props = m.gltf.as_ref().unwrap();
    assert_eq!(props.ior, Some(1.4500000476837158));
    assert_eq!(
        props.specular.as_ref().unwrap().factor,
        Some(0.9512194991111755)
    );
    assert_eq!(props.clearcoat.as_ref().unwrap().factor, Some(0.));
    assert_eq!(props.clearcoat.as_ref().unwrap().normal_scale, Some(-0.2));
    assert_eq!(m.textures[1].role, TextureRole::SpecularStrength);
    assert_eq!(m.textures[2].role, TextureRole::SpecularColor);

    let mut invalid = s.clone();
    invalid.materials[0].gltf.as_mut().unwrap().ior = Some(0.5);
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s.clone();
    invalid.materials[0].gltf.as_mut().unwrap().specular = None;
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s.clone();
    invalid.materials[0].textures[2].color_space = ColorSpace::Linear;
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s.clone();
    invalid.materials[0]
        .textures
        .retain(|b| b.role != TextureRole::ClearcoatNormal);
    validate_error(invalid, ErrorKind::InvalidValue);
    let mut invalid = s.clone();
    invalid.materials[0]
        .gltf
        .as_mut()
        .unwrap()
        .occlusion_strength = Some(1.1);
    validate_error(invalid, ErrorKind::InvalidValue);
    s.materials[0].gltf = None;
    validate_error(s, ErrorKind::InvalidValue);
}

#[test]
fn gltf_ior_special_zero_and_hdr_specular_factor_follow_khr_schema() {
    // Official schema permits IOR zero (special defined mode) or >=1, and
    // linear specularColorFactor nonnegative with no upper bound. This exact
    // HDR specular color comes from the actual Wolf3D interleaved fixture.
    let mut s = material_scene();
    s.materials[0].gltf = Some(GltfMaterialProperties {
        ior: Some(0.0),
        specular: Some(GltfSpecular {
            factor: Some(1.),
            color_factor: Some([2.3713576793670654; 3]),
        }),
        ..GltfMaterialProperties::default()
    });
    let accepted = s.clone().validate(&Limits::default()).unwrap();
    let props = accepted.scene().materials[0].gltf.as_ref().unwrap();
    assert_eq!(props.ior, Some(0.));
    assert_eq!(
        props.specular.as_ref().unwrap().color_factor,
        Some([2.3713576793670654; 3])
    );
    for invalid in [-1., 0.5, f64::INFINITY] {
        let mut bad = s.clone();
        bad.materials[0].gltf.as_mut().unwrap().ior = Some(invalid);
        validate_error(bad, ErrorKind::InvalidValue);
    }
    for invalid in [-0.5, f64::NAN] {
        let mut bad = s.clone();
        bad.materials[0]
            .gltf
            .as_mut()
            .unwrap()
            .specular
            .as_mut()
            .unwrap()
            .color_factor = Some([invalid, 1., 1.]);
        validate_error(bad, ErrorKind::InvalidValue);
    }
    s.materials[0]
        .gltf
        .as_mut()
        .unwrap()
        .specular
        .as_mut()
        .unwrap()
        .factor = Some(1.1);
    validate_error(s, ErrorKind::InvalidValue);
}

fn morph_scene() -> Scene {
    let mut s = scene();
    s.meshes[0].morph_slots = vec![
        MorphSlot {
            name: Some("same".into()),
        },
        MorphSlot {
            name: Some("same".into()),
        },
    ];
    s.meshes[0].default_morph_weights = Some(vec![0.5, -0.25]);
    s.primitives[0].morph_targets = vec![
        MorphTarget {
            position_deltas: Some(vec![[2., 0., 0.]; 3]),
            corner_normal_deltas: None,
            corner_tangent_deltas: None,
        },
        MorphTarget {
            position_deltas: Some(vec![[0., 4., 0.]; 3]),
            corner_normal_deltas: None,
            corner_tangent_deltas: None,
        },
    ];
    let palette = explicit_world_mut(&mut s.bindings[0])
        .1
        .iter()
        .map(|j| j.geometry_to_bone)
        .collect::<Vec<_>>();
    s.skins[0].inverse_bind_palette = Some(palette);
    s.bindings[0].evidence = BindEvidence::SkinInverseBindPalette;
    s.nodes
        .push(node("Other morph instance", None, [99., 7., -4.]));
    s.roots[0].roots.push(NodeId::new(4));
    let second = s.bindings[0].clone();
    s.bindings.push(second);
    s.nodes[4].instance = Some(MeshInstance {
        mesh: MeshId::new(0),
        geometry_to_node: Affine64::IDENTITY,
        binding: Some(BindingId::new(1)),
        morph_weights: Some(vec![0., 1.]),
    });
    s
}
#[test]
fn signed_morph_weights_are_instance_scoped_and_apply_before_skin_lbs() {
    let v = morph_scene().validate(&Limits::default()).unwrap();
    // Two duplicate labels do not merge source target slots.
    assert_eq!(v.scene().meshes[0].morph_slots.len(), 2);
    assert_eq!(
        v.morph_weights(NodeId::new(3)).unwrap(),
        Some(&[0.5, -0.25][..])
    );
    assert_eq!(
        v.morph_weights(NodeId::new(4)).unwrap(),
        Some(&[0., 1.][..])
    );
    close(
        v.morph_point(NodeId::new(3), PrimitiveId::new(0), 2)
            .unwrap(),
        [2., 0., 0.],
    );
    close(
        v.morph_point(NodeId::new(4), PrimitiveId::new(0), 2)
            .unwrap(),
        [1., 5., 0.],
    );
    let mut pose = (0..5)
        .map(|i| v.world(NodeId::new(i)).unwrap())
        .collect::<Vec<_>>();
    close(
        v.deform_point(BindingId::new(0), PrimitiveId::new(0), 2, &pose)
            .unwrap(),
        [5., 3., 1.],
    );
    close(
        v.deform_point(BindingId::new(1), PrimitiveId::new(0), 2, &pose)
            .unwrap(),
        [4., 8., 1.],
    );
    // Analytic independent 90° Z rotation of child half-weight contribution.
    pose[2] = pose[2].compose(Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]));
    close(
        v.deform_point(BindingId::new(0), PrimitiveId::new(0), 2, &pose)
            .unwrap(),
        [4., 4., 1.],
    );
    close(
        v.deform_point(BindingId::new(1), PrimitiveId::new(0), 2, &pose)
            .unwrap(),
        [1., 6., 1.],
    );
}
#[test]
fn morph_validation_refuses_wrong_counts_nonfinite_and_absent_base_direction() {
    let s = morph_scene();
    let mut bad = s.clone();
    bad.meshes[0].default_morph_weights = Some(vec![1.]);
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    bad.nodes[4].instance.as_mut().unwrap().morph_weights = Some(vec![f64::NAN, 0.]);
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    bad.primitives[0].morph_targets.pop();
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    bad.primitives[0].morph_targets[0]
        .position_deltas
        .as_mut()
        .unwrap()
        .pop();
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    bad.primitives[0].morph_targets[0].corner_normal_deltas = Some(vec![[0., 0., 0.]; 3]);
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    bad.primitives[0].morph_targets[0]
        .position_deltas
        .as_mut()
        .unwrap()[0][0] = f64::INFINITY;
    validate_error(bad, ErrorKind::InvalidValue);
    assert_eq!(
        s.clone()
            .validate(&Limits {
                morph_targets: 3,
                ..Limits::default()
            })
            .unwrap_err()
            .kind,
        ErrorKind::LimitExceeded
    );
    assert_eq!(
        s.clone()
            .validate(&Limits {
                morph_values: 5,
                ..Limits::default()
            })
            .unwrap_err()
            .kind,
        ErrorKind::LimitExceeded
    );
    let mut omitted = s;
    omitted.meshes[0].default_morph_weights = None;
    omitted.nodes[4].instance.as_mut().unwrap().morph_weights = None;
    let v = omitted.validate(&Limits::default()).unwrap();
    assert_eq!(v.morph_weights(NodeId::new(4)).unwrap(), None);
    close(
        v.morph_point(NodeId::new(4), PrimitiveId::new(0), 2)
            .unwrap(),
        [1., 1., 0.],
    );
}

fn animated_morph_scene(mode: Interpolation) -> Scene {
    let mut s = morph_scene();
    let cubic = mode == Interpolation::CubicSpline;
    s.clips.push(AnimationClip {
        name: "dynamic weights".into(),
        duration: 3.,
        provenance: ClipProvenance::Authored,
        channels: vec![Channel {
            node: NodeId::new(3),
            values: ChannelValue::MorphWeights(MorphTrack {
                interpolation: mode,
                keys: vec![
                    MorphKey {
                        time: 0.5,
                        weights: vec![0., 1.],
                        in_tangent: cubic.then(|| vec![0., 0.]),
                        out_tangent: cubic.then(|| vec![2., 0.]),
                    },
                    MorphKey {
                        time: 2.5,
                        weights: vec![2., -1.],
                        in_tangent: cubic.then(|| vec![0., -2.]),
                        out_tangent: cubic.then(|| vec![0., 0.]),
                    },
                ],
            }),
        }],
    });
    s
}
#[test]
fn dynamic_morph_interpolation_exact_endpoints_cubic_derivatives_and_static_other_instance() {
    for (mode, mid) in [
        (Interpolation::Step, [0., 1.]),
        (Interpolation::Linear, [1., 0.]),
        // Hermite at u=.5, dt=2: (v0+v1)/2 + dt*(m0-m1)/8
        (Interpolation::CubicSpline, [1.5, 0.5]),
    ] {
        let v = animated_morph_scene(mode)
            .validate(&Limits::default())
            .unwrap();
        let clip = ClipId::new(0);
        let node = NodeId::new(3);
        assert_eq!(v.sample_morph_weights(clip, node, 0.).unwrap(), [0., 1.]);
        assert_eq!(v.sample_morph_weights(clip, node, 0.5).unwrap(), [0., 1.]);
        assert_eq!(v.sample_morph_weights(clip, node, 1.5).unwrap(), mid);
        assert_eq!(v.sample_morph_weights(clip, node, 2.5).unwrap(), [2., -1.]);
        assert_eq!(v.sample_morph_weights(clip, node, 3.).unwrap(), [2., -1.]);
        assert_eq!(
            v.sample_morph_weights(clip, NodeId::new(4), 1.5).unwrap(),
            [0., 1.]
        );
        assert!(v.sample_morph_weights(clip, node, -0.5).is_err());
        assert!(v.sample_morph_weights(clip, node, 3.5).is_err());
        assert!(v.sample_morph_weights(clip, node, f64::NAN).is_err());
        assert!(v.sample_morph_weights(clip, NodeId::new(0), 1.5).is_err());
        // Actual static source defaults remain unchanged after sampling.
        assert_eq!(v.morph_weights(node).unwrap(), Some(&[0.5, -0.25][..]));
        if mode == Interpolation::CubicSpline {
            let worlds = (0..v.scene().nodes.len())
                .map(|i| v.world(NodeId::new(i as u32)).unwrap())
                .collect::<Vec<_>>();
            close(
                v.morph_point_at(clip, node, PrimitiveId::new(0), 2, 1.5)
                    .unwrap(),
                [4., 3., 0.],
            );
            close(
                v.deform_point_at(
                    clip,
                    BindingId::new(0),
                    PrimitiveId::new(0),
                    2,
                    1.5,
                    &worlds,
                )
                .unwrap(),
                [7., 6., 1.],
            );
        }
    }
}
#[test]
fn dynamic_morph_track_validation_rejects_nonfinite_width_target_duplicate_and_budget() {
    let s = animated_morph_scene(Interpolation::CubicSpline);
    let morph = |s: &mut Scene| {
        let ChannelValue::MorphWeights(track) = &mut s.clips[0].channels[0].values else {
            panic!("expected morph fixture")
        };
        track.keys[0].weights.clear();
    };
    let mut bad = s.clone();
    morph(&mut bad);
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    if let ChannelValue::MorphWeights(track) = &mut bad.clips[0].channels[0].values {
        track.keys[0].in_tangent = None;
    }
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    if let ChannelValue::MorphWeights(track) = &mut bad.clips[0].channels[0].values {
        track.keys[1].out_tangent = Some(vec![f64::INFINITY, 0.]);
    }
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    if let ChannelValue::MorphWeights(track) = &mut bad.clips[0].channels[0].values {
        track.keys[1].time = track.keys[0].time;
    }
    validate_error(bad, ErrorKind::InvalidValue);
    let mut bad = s.clone();
    bad.clips[0].channels[0].node = NodeId::new(0);
    validate_error(bad, ErrorKind::InvalidReference);
    let mut bad = s.clone();
    let duplicate = bad.clips[0].channels[0].clone();
    bad.clips[0].channels.push(duplicate);
    validate_error(bad, ErrorKind::InvalidGraph);
    // Static source uses 10 scalar/vector entries, dynamic cubic requires 12 more.
    assert_eq!(
        s.clone()
            .validate(&Limits {
                morph_values: 15,
                ..Limits::default()
            })
            .unwrap_err()
            .kind,
        ErrorKind::LimitExceeded
    );
    assert_eq!(
        s.validate(&Limits {
            animation_keys: 1,
            ..Limits::default()
        })
        .unwrap_err()
        .kind,
        ErrorKind::LimitExceeded
    );
}
