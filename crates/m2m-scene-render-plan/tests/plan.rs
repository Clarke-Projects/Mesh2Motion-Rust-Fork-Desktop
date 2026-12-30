#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use m2m_glb::{parse_glb, read_accessor};
use m2m_glb_scene::{decode, ImportLimits};
use m2m_scene::*;
use m2m_scene_render_plan as rp;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

fn worlds(s: &ValidatedScene) -> Vec<Affine64> {
    (0..s.scene().nodes.len())
        .map(|i| s.world(NodeId::new(i as u32)).unwrap())
        .collect()
}
fn default_plan(s: &ValidatedScene) -> rp::DrawPlan<'_> {
    rp::plan(
        s,
        s.scene().default_root_set.unwrap_or(RootSetId::new(0)),
        &rp::Capabilities::default(),
        &rp::Limits::default(),
    )
    .unwrap()
}
fn scene() -> Scene {
    let mesh = Mesh {
        name: "shared".into(),
        primitives: vec![PrimitiveId::new(0), PrimitiveId::new(1)],
        morph_slots: vec![],
        default_morph_weights: None,
    };
    let p = Primitive {
        positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [99., 99., 99.]],
        corner_to_position: vec![0, 1, 2, 0],
        triangles: vec![[0, 1, 2], [3, 2, 1]],
        corner_normals: Some(vec![
            [0., 0., 1.],
            [0., 0., 1.],
            [0., 0., 1.],
            [0., 0., -1.],
        ]),
        corner_tangents: Some(vec![[1., 0., 0., 1.]; 4]),
        uv_sets: vec![UvSet {
            set: 0,
            name: "primary".into(),
            corners: vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
        }],
        color_sets: vec![ColorSet {
            set: 1,
            name: "extra".into(),
            components: ColorComponents::Rgb,
            color_space: ColorSpace::Linear,
            corners: vec![
                [1., 0., 0., 1.],
                [1., 1., 1., 1.],
                [1., 1., 1., 1.],
                [0., 0., 1., 1.],
            ],
        }],
        morph_targets: vec![],
        material: None,
    };
    let node = |t: [f64; 3]| Node {
        name: "duplicate".into(),
        source_id: None,
        parent: None,
        local: Affine64::translation(t),
        instance: Some(MeshInstance {
            mesh: MeshId::new(0),
            geometry_to_node: Affine64::IDENTITY,
            binding: None,
            morph_weights: None,
        }),
    };
    Scene {
        roots: vec![
            RootSet {
                name: "two".into(),
                roots: vec![NodeId::new(1), NodeId::new(0)],
            },
            RootSet {
                name: "one".into(),
                roots: vec![NodeId::new(2)],
            },
        ],
        default_root_set: Some(RootSetId::new(0)),
        nodes: vec![node([1., 0., 0.]), node([0., 2., 0.]), node([0., 0., 3.])],
        meshes: vec![mesh],
        primitives: vec![p.clone(), p],
        ..Scene::default()
    }
}
#[test]
fn seams_source_order_instances_and_roots() {
    let v = scene().validate(&m2m_scene::Limits::default()).unwrap();
    let plan = default_plan(&v);
    assert_eq!(
        plan.batches()
            .iter()
            .map(|b| (b.node.index(), b.primitive.index()))
            .collect::<Vec<_>>(),
        [(0, 0), (0, 1), (1, 0), (1, 1)]
    );
    let b = &plan.batches()[0];
    assert_eq!(b.indices, [0, 1, 2, 3, 4, 5]);
    assert_eq!(
        b.vertices.iter().map(|v| v.point).collect::<Vec<_>>(),
        [0, 1, 2, 0, 2, 1]
    );
    assert_eq!(
        b.vertices.iter().map(|v| v.corner).collect::<Vec<_>>(),
        [0, 1, 2, 3, 2, 1]
    );
    assert_ne!(b.vertices[0].normal, b.vertices[3].normal);
    assert_ne!(b.uv_sets[0].values[0], b.uv_sets[0].values[3]);
    assert_ne!(b.color_sets[0].values[0], b.color_sets[0].values[3]);
    assert!(b.features.contains(&rp::Feature::ExtraColorSet));
    assert_eq!(
        plan.position(0, 0, &worlds(&v), None).unwrap(),
        [1., 0., 0.]
    );
    assert_eq!(
        plan.position(2, 0, &worlds(&v), None).unwrap(),
        [0., 2., 0.]
    );
    let other = rp::plan(
        &v,
        RootSetId::new(1),
        &rp::Capabilities::default(),
        &rp::Limits::default(),
    )
    .unwrap();
    assert_eq!(other.batches().len(), 2);
    assert_eq!(
        other.position(0, 0, &worlds(&v), None).unwrap(),
        [0., 0., 3.]
    );
}
#[test]
fn bounded_capabilities_and_narrowing() {
    let mut s = scene();
    let mut missing = s.clone();
    missing.primitives[0].corner_normals = None;
    let missing = missing.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        rp::plan(
            &missing,
            RootSetId::new(0),
            &rp::Capabilities {
                require_normals: true,
                ..Default::default()
            },
            &rp::Limits::default()
        )
        .unwrap_err()
        .kind,
        rp::ErrorKind::MissingNormal
    );
    let v = s.clone().validate(&m2m_scene::Limits::default()).unwrap();
    let caps = rp::Capabilities {
        admitted: Some(BTreeSet::from([
            rp::Feature::Unskinned,
            rp::Feature::Normal,
            rp::Feature::Tangent,
            rp::Feature::VertexColor,
            rp::Feature::UnassignedMaterial,
            rp::Feature::Uv,
        ])),
        ..Default::default()
    };
    let err = rp::plan(&v, RootSetId::new(0), &caps, &rp::Limits::default()).unwrap_err();
    assert_eq!(
        err.kind,
        rp::ErrorKind::Unsupported(rp::Feature::ExtraColorSet)
    );
    assert_eq!(err.node, Some(NodeId::new(0)));
    for l in [
        rp::Limits {
            vertices: 23,
            ..Default::default()
        },
        rp::Limits {
            indices: 23,
            ..Default::default()
        },
        rp::Limits {
            batches: 3,
            ..Default::default()
        },
        rp::Limits {
            attribute_scalars: 1,
            ..Default::default()
        },
        rp::Limits {
            nodes: 2,
            ..Default::default()
        },
    ] {
        assert_eq!(
            rp::plan(&v, RootSetId::new(0), &rp::Capabilities::default(), &l)
                .unwrap_err()
                .kind,
            rp::ErrorKind::Limit
        );
    }
    assert_eq!(
        rp::plan(
            &v,
            RootSetId::new(2),
            &rp::Capabilities::default(),
            &rp::Limits::default()
        )
        .unwrap_err()
        .kind,
        rp::ErrorKind::InvalidRoot
    );
    s.primitives[0].positions[0][0] = f64::MAX;
    let v = s.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        rp::plan(
            &v,
            RootSetId::new(0),
            &rp::Capabilities::default(),
            &rp::Limits::default()
        )
        .unwrap_err()
        .kind,
        rp::ErrorKind::Narrowing
    );
}
#[test]
fn nine_real_models_correspond_every_indexed_corner_and_palette() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../../wgpu-renderer/tests/fixtures/corrected-rig-projection.tsv");
    let mut total = 0;
    let mut max_error = 0.0_f64;
    let mut names = vec![];
    for line in manifest.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let data = std::fs::read(native_asset_path::resolve(&root, fields[4])).unwrap();
        let v = decode(&data, &ImportLimits::default()).unwrap();
        let plan = default_plan(&v);
        let glb = parse_glb(&data).unwrap();
        let json = glb.json();
        let mut corners = 0;
        let mut pose = worlds(&v);
        // Independently changed actual joint world matrices; no hidden animation sampler.
        for (i, p) in pose.iter_mut().enumerate() {
            p.0[9] += 0.01 * (i as f64).sin();
            p.0[10] += 0.02 * (i as f64).cos();
        }
        for (bi, b) in plan.batches().iter().enumerate() {
            let node = &json["nodes"][b.node.index()];
            let mesh = node["mesh"].as_u64().unwrap() as usize;
            assert_eq!(b.mesh.index(), mesh);
            let ord = v.scene().meshes[mesh]
                .primitives
                .iter()
                .position(|p| *p == b.primitive)
                .unwrap();
            let p = &json["meshes"][mesh]["primitives"][ord];
            assert_eq!(
                b.material.map(|id| id.index()),
                p["material"].as_u64().map(|i| i as usize)
            );
            let accessor = |name: &str| {
                p["attributes"][name]
                    .as_u64()
                    .map(|i| read_accessor(&glb, i as usize).unwrap())
            };
            let indices = read_accessor(&glb, p["indices"].as_u64().unwrap() as usize).unwrap();
            let positions = accessor("POSITION").unwrap();
            let normals = accessor("NORMAL").unwrap();
            let weights = accessor("WEIGHTS_0").unwrap();
            let joints = accessor("JOINTS_0").unwrap();
            let uv = accessor("TEXCOORD_0");
            let colors = accessor("COLOR_0");
            let color_arity = p["attributes"]["COLOR_0"].as_u64().map(|i| {
                if json["accessors"][i as usize]["type"] == "VEC3" {
                    3
                } else {
                    4
                }
            });
            let skin = &json["skins"][node["skin"].as_u64().unwrap() as usize];
            let ib = read_accessor(&glb, skin["inverseBindMatrices"].as_u64().unwrap() as usize)
                .unwrap();
            assert_eq!(b.palette.len(), fields[3].parse::<usize>().unwrap());
            for (j, slot) in b.palette.iter().enumerate() {
                assert_eq!(
                    slot.joint.index(),
                    skin["joints"][j].as_u64().unwrap() as usize
                );
                let m = ib.mat4(j).unwrap();
                assert_eq!(
                    slot.geometry_to_joint.0,
                    [m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13], m[14]]
                        .map(f64::from)
                );
            }
            assert_eq!(b.indices.len(), indices.len());
            for (k, &vid) in b.indices.iter().enumerate() {
                let vertex = &b.vertices[vid as usize];
                let i = indices.index(k).unwrap() as usize;
                assert_eq!(vertex.point as usize, i);
                assert_eq!(vertex.position, positions.float3(i).unwrap());
                assert_eq!(vertex.normal, Some(normals.float3(i).unwrap()));
                if let Some(uv) = &uv {
                    assert_eq!(
                        b.uv_sets.iter().find(|u| u.set == 0).unwrap().values[vid as usize],
                        uv.float2(i).unwrap()
                    );
                }
                if let Some(colors) = &colors {
                    assert_eq!(
                        b.color_sets.iter().find(|u| u.set == 0).unwrap().values[vid as usize],
                        colors.color(i, color_arity.unwrap()).unwrap()
                    );
                }
                let rows = joints
                    .u16_4(i)
                    .unwrap()
                    .into_iter()
                    .zip(weights.float4(i).unwrap())
                    .filter(|(_, w)| *w != 0.)
                    .collect::<Vec<_>>();
                let actual = b.influences[vertex.influences.clone()]
                    .iter()
                    .map(|j| (j.joint_slot as u16, j.weight))
                    .collect::<Vec<_>>();
                assert_eq!(actual, rows);
                let expected = v
                    .deform_point(b.binding.unwrap(), b.primitive, i, &pose)
                    .unwrap();
                let actual = plan.position(bi, vid as usize, &pose, None).unwrap();
                let err = expected
                    .into_iter()
                    .zip(actual)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0., f64::max);
                max_error = max_error.max(err);
                assert!(err <= 1e-6);
                corners += 1;
            }
        }
        assert_eq!(corners, fields[2].parse::<usize>().unwrap());
        names.push(fields[4]);
        total += corners;
    }
    assert_eq!(names.len(), 9);
    eprintln!("9 real model sources; {total} indexed corners; max posed semantic position delta {max_error:.12e}");
}
#[test]
fn actual_dynamic_morph_oracle_and_caps() {
    let bytes = include_bytes!("../../m2m-glb-scene/tests/fixtures/dynamic-morph.glb");
    let oracle: Value = serde_json::from_str(include_str!(
        "../../m2m-glb-scene/tests/fixtures/dynamic-morph-oracle.json"
    ))
    .unwrap();
    let v = decode(bytes, &ImportLimits::default()).unwrap();
    let plan = default_plan(&v);
    let mut posed = v.scene().clone();
    let (sin, cos) = oracle["poseRotationZRadians"].as_f64().unwrap().sin_cos();
    posed.nodes[3].local = posed.nodes[3].local.compose(Affine64([
        cos, sin, 0., -sin, cos, 0., 0., 0., 1., 0., 0., 0.,
    ]));
    let pose = worlds(&posed.validate(&m2m_scene::Limits::default()).unwrap());
    let mut max_error = 0.0_f64;
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 42);
    for sample in samples {
        let node = NodeId::new(sample["node"].as_u64().unwrap() as u32);
        let clip = ClipId::new(sample["clip"].as_u64().unwrap() as u32);
        let time = sample["time"].as_f64().unwrap();
        let (bi, b) = plan
            .batches()
            .iter()
            .enumerate()
            .find(|(_, b)| b.node == node)
            .unwrap();
        let vi = b.vertices.iter().position(|v| v.point == 2).unwrap();
        let actual = plan.position(bi, vi, &pose, Some((clip, time))).unwrap();
        let expected = sample["world"].as_array().unwrap();
        let delta = actual
            .into_iter()
            .zip(expected)
            .map(|(a, b)| (a - b.as_f64().unwrap()).abs())
            .fold(0., f64::max);
        max_error = max_error.max(delta);
        assert!(delta <= 2e-6);
    }
    eprintln!(
        "42 independent Three.js samples; packed f32-derived position max delta {max_error:.12e}"
    );
    for limits in [
        rp::Limits {
            influences_per_vertex: 1,
            ..Default::default()
        },
        rp::Limits {
            joints_per_binding: 1,
            ..Default::default()
        },
        rp::Limits {
            joint_matrices: 3,
            ..Default::default()
        },
        rp::Limits {
            morph_slots_per_mesh: 1,
            ..Default::default()
        },
        rp::Limits {
            influence_lanes: 1,
            ..Default::default()
        },
    ] {
        assert_eq!(
            rp::plan(&v, plan.root(), &rp::Capabilities::default(), &limits)
                .unwrap_err()
                .kind,
            rp::ErrorKind::Limit
        );
    }
    let mut extended = v.scene().clone();
    // Five real unique slots, ordinary normalized LBS. Planner must refuse
    // the 4-lane variant, not prune or renormalize it.
    for i in 0..3 {
        let id = NodeId::new(extended.nodes.len() as u32);
        extended.nodes.push(Node {
            name: format!("extra{i}"),
            source_id: None,
            parent: extended.skins[0].skeleton_root,
            local: Affine64::IDENTITY,
            instance: None,
        });
        extended.skins[0].joints.push(id);
        extended.skins[0]
            .inverse_bind_palette
            .as_mut()
            .unwrap()
            .push(Affine64::IDENTITY);
    }
    extended.bindings[0].influences[0].rows[2] = (0..5)
        .map(|joint_slot| Influence {
            joint_slot,
            weight: 0.2,
        })
        .collect();
    let extended = extended.validate(&m2m_scene::Limits::default()).unwrap();
    let err = rp::plan(
        &extended,
        plan.root(),
        &rp::Capabilities::default(),
        &rp::Limits::default(),
    )
    .unwrap_err();
    assert_eq!(err.kind, rp::ErrorKind::Limit);
    assert_eq!(err.detail, "influences per vertex");
    let wide = rp::plan(
        &extended,
        plan.root(),
        &rp::Capabilities::default(),
        &rp::Limits {
            influences_per_vertex: 5,
            ..Default::default()
        },
    )
    .unwrap();
    let b = &wide.batches()[0];
    let row = b
        .vertices
        .iter()
        .find(|v| v.point == 2)
        .unwrap()
        .influences
        .clone();
    assert_eq!(
        b.influences[row]
            .iter()
            .map(|j| (j.joint_slot, j.weight))
            .collect::<Vec<_>>(),
        (0..5).map(|j| (j, 0.2f32)).collect::<Vec<_>>()
    );
    let l = rp::Limits {
        morph_scalars: 1,
        ..Default::default()
    };
    assert_eq!(
        rp::plan(&v, plan.root(), &rp::Capabilities::default(), &l)
            .unwrap_err()
            .kind,
        rp::ErrorKind::Limit
    );
    assert_eq!(
        plan.position(0, 0, &[], None).unwrap_err().kind,
        rp::ErrorKind::InvalidPose
    );
}

#[test]
fn actual_wolf3d_position_morphs_and_material_requirements() {
    let oracle: Value = serde_json::from_str(include_str!(
        "../../m2m-glb-scene/tests/fixtures/wolf3d-morph-oracle.json"
    ))
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes = std::fs::read(native_asset_path::resolve(&root, oracle["source"].as_str().unwrap())).unwrap();
    let source = decode(&bytes, &ImportLimits::default()).unwrap();
    let plan = default_plan(&source);
    let mut features = BTreeSet::new();
    for b in plan.batches() {
        features.extend(b.features.iter().copied());
    }
    assert!(features.contains(&rp::Feature::MorphPosition));
    assert!(features.contains(&rp::Feature::Ior));
    assert!(features.contains(&rp::Feature::Specular));
    assert!(features.contains(&rp::Feature::Texture(TextureRole::BaseColor)));
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 8);
    let mut max_error = 0.0_f64;
    for sample in samples {
        let node = NodeId::new(sample["node"].as_u64().unwrap() as u32);
        let point = sample["point"].as_u64().unwrap() as u32;
        let mut proposed = source.scene().clone();
        proposed.nodes[node.index()]
            .instance
            .as_mut()
            .unwrap()
            .morph_weights = Some(
            sample["weights"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w.as_f64().unwrap())
                .collect(),
        );
        let v = proposed
            .clone()
            .validate(&m2m_scene::Limits::default())
            .unwrap();
        let plan = default_plan(&v);
        let (bi, b) = plan
            .batches()
            .iter()
            .enumerate()
            .find(|(_, b)| b.node == node)
            .unwrap();
        let vi = b
            .vertices
            .iter()
            .position(|v| v.point == point)
            .expect("oracle point is in referenced triangles");
        let rotate = sample["rotateNode"].as_u64().unwrap() as usize;
        let (sin, cos) = oracle["poseRotationZRadians"].as_f64().unwrap().sin_cos();
        proposed.nodes[rotate].local = proposed.nodes[rotate].local.compose(Affine64([
            cos, sin, 0., -sin, cos, 0., 0., 0., 1., 0., 0., 0.,
        ]));
        let posed = proposed.validate(&m2m_scene::Limits::default()).unwrap();
        for (pose, reference) in [(worlds(&v), "world"), (worlds(&posed), "posed")] {
            let actual = plan.position(bi, vi, &pose, None).unwrap();
            let delta = actual
                .into_iter()
                .zip(sample[reference].as_array().unwrap())
                .map(|(a, b)| (a - b.as_f64().unwrap()).abs())
                .fold(0., f64::max);
            max_error = max_error.max(delta);
            assert!(delta <= 2e-6);
        }
    }
    eprintln!("8 real Wolf3D samples at two poses; packed f32-derived position max delta {max_error:.12e}");
}

#[test]
fn actual_three_direction_reference_nonuniform_owner_and_joint_morphs() {
    let source = include_bytes!("fixtures/direction.glb");
    let oracle: Value =
        serde_json::from_str(include_str!("fixtures/direction-oracle.json")).unwrap();
    let v = decode(source, &ImportLimits::default()).unwrap();
    let plan = default_plan(&v);
    let mut posed = v.scene().clone();
    let (sin, cos) = oracle["poseRotationZRadians"].as_f64().unwrap().sin_cos();
    let sx = oracle["childScale"][0].as_f64().unwrap();
    let sy = oracle["childScale"][1].as_f64().unwrap();
    let sz = oracle["childScale"][2].as_f64().unwrap();
    posed.nodes[3].local = posed.nodes[3].local.compose(Affine64([
        cos * sx,
        sin * sx,
        0.,
        -sin * sy,
        cos * sy,
        0.,
        0.,
        0.,
        sz,
        0.,
        0.,
        0.,
    ]));
    let pose = worlds(&posed.validate(&m2m_scene::Limits::default()).unwrap());
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 42);
    let mut max_error = 0.0_f64;
    for sample in samples {
        let node = NodeId::new(sample["node"].as_u64().unwrap() as u32);
        let clip = ClipId::new(sample["clip"].as_u64().unwrap() as u32);
        let time = sample["time"].as_f64().unwrap();
        let (bi, b) = plan
            .batches()
            .iter()
            .enumerate()
            .find(|(_, b)| b.node == node)
            .unwrap();
        let vi = b.vertices.iter().position(|v| v.point == 2).unwrap();
        let d = plan
            .direction(
                bi,
                vi,
                &pose,
                Some((clip, time)),
                rp::DirectionConvention::ThreeGltfAttached,
            )
            .unwrap();
        for (actual, key) in [
            (d.normal, "normal"),
            (d.tangent.unwrap(), "tangent"),
            (d.bitangent.unwrap(), "bitangent"),
        ] {
            let error = actual
                .into_iter()
                .zip(sample[key].as_array().unwrap())
                .map(|(a, b)| (a - b.as_f64().unwrap()).abs())
                .fold(0., f64::max);
            max_error = max_error.max(error);
            assert!(error <= 2e-6, "{key} {actual:?} {}", sample[key]);
        }
        assert_eq!(
            d.source_handedness,
            Some(sample["handedness"].as_f64().unwrap())
        );
    }
    eprintln!("42 actual Three.js loader/mixer normal/tangent/bitangent samples; max delta {max_error:.12e}");
    assert_eq!(
        plan.direction(0, 0, &pose, None, rp::DirectionConvention::GeometricAffine)
            .unwrap_err()
            .kind,
        rp::ErrorKind::UnsupportedDirection
    );
    let mut no_evidence = v.scene().clone();
    no_evidence.source.format = "FBX".into();
    let no_evidence = no_evidence.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        default_plan(&no_evidence)
            .direction(
                0,
                0,
                &pose,
                None,
                rp::DirectionConvention::ThreeGltfAttached
            )
            .unwrap_err()
            .kind,
        rp::ErrorKind::UnsupportedDirection
    );
    let mut no_norm = v.scene().clone();
    no_norm.primitives[0].morph_targets[1].corner_normal_deltas = None;
    let no_norm = no_norm.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        default_plan(&no_norm)
            .direction(
                0,
                0,
                &pose,
                None,
                rp::DirectionConvention::ThreeGltfAttached
            )
            .unwrap_err()
            .kind,
        rp::ErrorKind::UnsupportedDirection
    );
    let mut tangent_morph = v.scene().clone();
    tangent_morph.primitives[0].morph_targets[0].corner_tangent_deltas =
        Some(vec![[0., 0., 1.]; 3]);
    let tangent_morph = tangent_morph
        .validate(&m2m_scene::Limits::default())
        .unwrap();
    assert_eq!(
        default_plan(&tangent_morph)
            .direction(
                0,
                0,
                &pose,
                None,
                rp::DirectionConvention::ThreeGltfAttached
            )
            .unwrap_err()
            .kind,
        rp::ErrorKind::UnsupportedDirection
    );
}
#[test]
fn geometric_affine_direction_morph_reflection_and_degenerate_refusal() {
    let mut s = scene();
    s.meshes[0].morph_slots = vec![MorphSlot {
        name: Some("twist".into()),
    }];
    s.meshes[0].default_morph_weights = Some(vec![0.5]);
    for p in &mut s.primitives {
        p.corner_normals = Some(vec![[0., 0., 1.]; 4]);
        p.corner_tangents = Some(vec![[1., 0., 0., -1.]; 4]);
        p.morph_targets = vec![MorphTarget {
            position_deltas: None,
            corner_normal_deltas: Some(vec![[1., 0., 0.]; 4]),
            corner_tangent_deltas: Some(vec![[0., 0., -1.]; 4]),
        }];
    }
    let v = s.clone().validate(&m2m_scene::Limits::default()).unwrap();
    let plan = default_plan(&v);
    let mut pose = worlds(&v);
    pose[0] = Affine64([-2., 0., 0., 0., 3., 0., 0., 0., 4., 100., 200., 300.]);
    let d = plan
        .direction(0, 0, &pose, None, rp::DirectionConvention::GeometricAffine)
        .unwrap();
    let q = 1. / 2.0_f64.sqrt();
    for (a, e) in [
        (d.normal, [-q, 0., q]),
        (d.tangent.unwrap(), [-q, 0., -q]),
        (d.bitangent.unwrap(), [0., -1., 0.]),
    ] {
        for (a, e) in a.into_iter().zip(e) {
            assert!((a - e).abs() < 1e-14);
        }
    }
    assert_eq!(d.source_handedness, Some(-1.));
    pose[0].0[0] = 0.;
    assert_eq!(
        plan.direction(0, 0, &pose, None, rp::DirectionConvention::GeometricAffine)
            .unwrap_err()
            .kind,
        rp::ErrorKind::InvalidDirection
    );
    let mut bad = s.clone();
    bad.primitives[0].corner_tangents.as_mut().unwrap()[0][3] = 0.;
    let bad = bad.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        default_plan(&bad)
            .direction(
                0,
                0,
                &worlds(&bad),
                None,
                rp::DirectionConvention::GeometricAffine
            )
            .unwrap_err()
            .kind,
        rp::ErrorKind::InvalidDirection
    );
    s.primitives[0].morph_targets[0]
        .corner_normal_deltas
        .as_mut()
        .unwrap()[0] = [0., 0., -2.];
    let zero = s.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        default_plan(&zero)
            .direction(
                0,
                0,
                &worlds(&zero),
                None,
                rp::DirectionConvention::GeometricAffine
            )
            .unwrap_err()
            .kind,
        rp::ErrorKind::InvalidDirection
    );
}

#[test]
fn material_projection_all_22_real_sources_and_exact_resource_evidence() {
    use rp::material::*;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../../m2m-glb/tests/fixtures/legacy-decoder.tsv");
    let owned = include_str!("../../m2m-glb/tests/fixtures/owned-decoder.tsv");
    let mut totals = [0usize; 7]; // files, empty, draws, materials, slots, images, views
    let mut role_counts = std::collections::BTreeMap::new();
    for row in manifest.lines().chain(owned.lines()) {
        let path = row.splitn(5, '\t').nth(4).unwrap();
        let data = std::fs::read(native_asset_path::resolve(&root, path)).unwrap();
        let v = decode(&data, &ImportLimits::default()).unwrap();
        let plan = default_plan(&v);
        let m = plan
            .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap();
        let raw = parse_glb(&data).unwrap();
        let j = raw.json();
        if path.contains("/animations/") {
            assert!(plan.batches().is_empty() && m.materials().is_empty() && m.images().is_empty());
            totals[1] += 1;
        }
        totals[0] += 1;
        totals[2] += plan.batches().len();
        totals[3] += m.materials().len();
        totals[5] += m.images().len();
        totals[6] += m.views().len();
        for (&id, material) in m.materials() {
            let src = &j["materials"][id.index()];
            let pbr = &src["pbrMetallicRoughness"];
            let MaterialModel::Pbr {
                base,
                metallic,
                roughness,
                emissive,
            } = material.source.model
            else {
                panic!("actual glTF PBR")
            };
            let vec3 = |v: &Value, d: [f64; 3]| {
                v.as_array()
                    .map(|a| std::array::from_fn(|i| a[i].as_f64().unwrap()))
                    .unwrap_or(d)
            };
            let vec4 = |v: &Value, d: [f64; 4]| {
                v.as_array()
                    .map(|a| std::array::from_fn(|i| a[i].as_f64().unwrap()))
                    .unwrap_or(d)
            };
            assert_eq!(base, vec4(&pbr["baseColorFactor"], [1.; 4]));
            assert_eq!(metallic, pbr["metallicFactor"].as_f64().unwrap_or(1.));
            assert_eq!(roughness, pbr["roughnessFactor"].as_f64().unwrap_or(1.));
            assert_eq!(emissive, vec3(&src["emissiveFactor"], [0.; 3]));
            assert_eq!(
                material.source.double_sided,
                src["doubleSided"].as_bool().unwrap_or(false)
            );
            assert_eq!(
                material.source.alpha,
                match src["alphaMode"].as_str().unwrap_or("OPAQUE") {
                    "OPAQUE" => AlphaMode::Opaque,
                    "BLEND" => AlphaMode::Blend,
                    "MASK" => AlphaMode::Mask {
                        cutoff: src["alphaCutoff"].as_f64().unwrap_or(0.5)
                    },
                    _ => panic!("invalid alpha"),
                }
            );
            let g = material.source.gltf.as_ref().unwrap();
            let ext = &src["extensions"];
            let sp = &ext["KHR_materials_specular"];
            let cc = &ext["KHR_materials_clearcoat"];
            assert_eq!(g.ior, ext["KHR_materials_ior"]["ior"].as_f64());
            assert_eq!(g.normal_scale, src["normalTexture"]["scale"].as_f64());
            assert_eq!(
                g.occlusion_strength,
                src["occlusionTexture"]["strength"].as_f64()
            );
            assert_eq!(g.specular.is_some(), sp.is_object());
            if let Some(s) = &g.specular {
                assert_eq!(s.factor, sp["specularFactor"].as_f64());
                assert_eq!(
                    s.color_factor,
                    sp["specularColorFactor"]
                        .as_array()
                        .map(|a| std::array::from_fn(|i| a[i].as_f64().unwrap()))
                );
            }
            assert_eq!(g.clearcoat.is_some(), cc.is_object());
            if let Some(c) = &g.clearcoat {
                assert_eq!(c.factor, cc["clearcoatFactor"].as_f64());
                assert_eq!(c.roughness_factor, cc["clearcoatRoughnessFactor"].as_f64());
                assert_eq!(
                    c.normal_scale,
                    cc["clearcoatNormalTexture"]["scale"].as_f64()
                );
            }
            let slots = [
                (
                    TextureRole::BaseColor,
                    &pbr["baseColorTexture"],
                    Transfer::SrgbRgbLinearAlpha,
                    Channels::BaseRgba,
                ),
                (
                    TextureRole::MetallicRoughness,
                    &pbr["metallicRoughnessTexture"],
                    Transfer::LinearRgba,
                    Channels::RoughnessGMetallicB,
                ),
                (
                    TextureRole::Normal,
                    &src["normalTexture"],
                    Transfer::LinearRgba,
                    Channels::NormalRgb,
                ),
                (
                    TextureRole::Occlusion,
                    &src["occlusionTexture"],
                    Transfer::LinearRgba,
                    Channels::OcclusionR,
                ),
                (
                    TextureRole::Emissive,
                    &src["emissiveTexture"],
                    Transfer::SrgbRgbLinearAlpha,
                    Channels::EmissiveRgb,
                ),
                (
                    TextureRole::SpecularStrength,
                    &sp["specularTexture"],
                    Transfer::LinearRgba,
                    Channels::SpecularStrengthA,
                ),
                (
                    TextureRole::SpecularColor,
                    &sp["specularColorTexture"],
                    Transfer::SrgbRgbLinearAlpha,
                    Channels::SpecularColorRgb,
                ),
                (
                    TextureRole::Clearcoat,
                    &cc["clearcoatTexture"],
                    Transfer::LinearRgba,
                    Channels::ClearcoatR,
                ),
                (
                    TextureRole::ClearcoatRoughness,
                    &cc["clearcoatRoughnessTexture"],
                    Transfer::LinearRgba,
                    Channels::ClearcoatRoughnessG,
                ),
                (
                    TextureRole::ClearcoatNormal,
                    &cc["clearcoatNormalTexture"],
                    Transfer::LinearRgba,
                    Channels::ClearcoatNormalRgb,
                ),
            ];
            assert_eq!(
                material.slots.len(),
                slots
                    .iter()
                    .filter(|(_, info, _, _)| info.is_object())
                    .count()
            );
            totals[4] += material.slots.len();
            for (role, info, transfer, channels) in
                slots.into_iter().filter(|(_, info, _, _)| info.is_object())
            {
                *role_counts.entry(role).or_insert(0) += 1;
                let slot = material
                    .slots
                    .iter()
                    .find(|t| t.binding.role == role)
                    .unwrap();
                assert_eq!(
                    slot.binding.texture.index(),
                    info["index"].as_u64().unwrap() as usize
                );
                assert_eq!(
                    slot.binding.uv_set,
                    info["texCoord"].as_u64().unwrap_or(0) as u16
                );
                assert_eq!(slot.view.transfer, transfer);
                assert_eq!(slot.channels, channels);
                let texture = &j["textures"][slot.binding.texture.index()];
                assert_eq!(
                    slot.texture.image.index(),
                    texture["source"].as_u64().unwrap() as usize
                );
                assert_eq!(
                    slot.texture.sampler.map(|id| id.index()),
                    texture["sampler"].as_u64().map(|i| i as usize)
                );
                assert_eq!(slot.view.image, slot.texture.image);
                assert_eq!(
                    slot.image.encoded,
                    m2m_glb::read_buffer_view_bytes(
                        &raw,
                        j["images"][slot.view.image.index()]["bufferView"]
                            .as_u64()
                            .unwrap() as usize
                    )
                    .unwrap()
                );
                assert_eq!(
                    slot.image.mime,
                    match j["images"][slot.view.image.index()]["mimeType"]
                        .as_str()
                        .unwrap()
                    {
                        "image/png" => ImageMime::Png,
                        "image/jpeg" => ImageMime::Jpeg,
                        _ => panic!("unknown MIME"),
                    }
                );
                if let Some(s) = slot.sampler {
                    let val = &j["samplers"][slot.texture.sampler.unwrap().index()];
                    let wrap = |v: &Value| match v.as_u64().unwrap_or(10497) {
                        10497 => Wrap::Repeat,
                        33071 => Wrap::Clamp,
                        33648 => Wrap::Mirror,
                        _ => panic!("wrap"),
                    };
                    let mag = match val["magFilter"].as_u64() {
                        None => None,
                        Some(9728) => Some(MagFilter::Nearest),
                        Some(9729) => Some(MagFilter::Linear),
                        _ => panic!("mag"),
                    };
                    let min = match val["minFilter"].as_u64() {
                        None => None,
                        Some(9728) => Some(MinFilter::Nearest),
                        Some(9729) => Some(MinFilter::Linear),
                        Some(9984) => Some(MinFilter::NearestMipmapNearest),
                        Some(9985) => Some(MinFilter::LinearMipmapNearest),
                        Some(9986) => Some(MinFilter::NearestMipmapLinear),
                        Some(9987) => Some(MinFilter::LinearMipmapLinear),
                        _ => panic!("min"),
                    };
                    assert_eq!(
                        (s.wrap_u, s.wrap_v, s.mag, s.min),
                        (wrap(&val["wrapS"]), wrap(&val["wrapT"]), mag, min)
                    );
                }
            }
        }
        for (bi, b) in plan.batches().iter().enumerate() {
            let mat = m.batch_material(bi).unwrap();
            assert_eq!(mat.map(|m| m.id), b.material);
            if let Some(mat) = mat {
                for slot in &mat.slots {
                    let uv = m
                        .sample_uv(bi, 0, slot.binding.role, UvConvention::IdentityOnly)
                        .unwrap();
                    let p = &v.scene().primitives[b.primitive.index()];
                    let c = b.vertices[0].corner as usize;
                    assert_eq!(
                        uv.source,
                        p.uv_sets
                            .iter()
                            .find(|u| u.set == slot.binding.uv_set)
                            .unwrap()
                            .corners[c]
                    );
                    assert_eq!(uv.transformed, uv.source);
                    assert_eq!(uv.packed, uv.source.map(|x| x as f32));
                }
            }
        }
        assert_eq!(
            m.encoded_bytes,
            m.images()
                .values()
                .map(|i| i.source.encoded.len())
                .sum::<usize>()
        );
        assert_eq!(
            m.decoded_base_bytes,
            m.images()
                .values()
                .map(|i| i.decoded_base_bytes)
                .sum::<usize>()
        );
        assert_eq!(
            m.view_mip_bytes,
            m.views().values().map(|v| v.full_mip_bytes).sum::<usize>()
        );
    }
    assert_eq!(totals[0], 22);
    assert_eq!(totals[1], 9);
    eprintln!("22 material projection corpus: files/empty clips/draws/materials/slots/images/views {totals:?}; roles {role_counts:?}");
}

fn textured_material_scene() -> Scene {
    let mut s = scene();
    for p in &mut s.primitives {
        p.material = Some(MaterialId::new(0));
        p.uv_sets.push(UvSet {
            set: 1,
            name: "second".into(),
            corners: vec![[0.25, 0.75]; 4],
        });
    }
    let png = include_bytes!("../../m2m-scene/tests/fixtures/asymmetric-embedded.png");
    s.images = vec![Image {
        name: "shared".into(),
        mime: ImageMime::Png,
        encoded: png.to_vec(),
        sha256: None,
        dimensions: Some([2, 2]),
    }];
    s.samplers = vec![Sampler {
        wrap_u: Wrap::Mirror,
        wrap_v: Wrap::Clamp,
        mag: Some(MagFilter::Nearest),
        min: None,
    }];
    s.textures = vec![
        Texture {
            name: "color".into(),
            image: ImageId::new(0),
            sampler: Some(SamplerId::new(0)),
        },
        Texture {
            name: "data".into(),
            image: ImageId::new(0),
            sampler: None,
        },
    ];
    let bindings = [
        (TextureRole::BaseColor, ColorSpace::Srgb),
        (TextureRole::Normal, ColorSpace::Linear),
        (TextureRole::MetallicRoughness, ColorSpace::Linear),
        (TextureRole::Occlusion, ColorSpace::Linear),
        (TextureRole::Emissive, ColorSpace::Srgb),
        (TextureRole::SpecularStrength, ColorSpace::Linear),
        (TextureRole::SpecularColor, ColorSpace::Srgb),
        (TextureRole::Clearcoat, ColorSpace::Linear),
        (TextureRole::ClearcoatRoughness, ColorSpace::Linear),
        (TextureRole::ClearcoatNormal, ColorSpace::Linear),
    ];
    let textures = bindings
        .into_iter()
        .map(|(role, color_space)| {
            let transformed = role == TextureRole::Normal;
            TextureBinding {
                role,
                color_space,
                texture: TextureId::new(u32::from(color_space == ColorSpace::Linear)),
                uv_set: u16::from(transformed),
                offset: if transformed { [1., 2.] } else { [0.; 2] },
                scale: if transformed { [2., 3.] } else { [1.; 2] },
                rotation: if transformed {
                    std::f64::consts::FRAC_PI_2
                } else {
                    0.
                },
            }
        })
        .collect();
    s.materials = vec![Material {
        name: "full".into(),
        model: MaterialModel::Pbr {
            base: [0.3, 0.4, 0.5, 0.6],
            metallic: 0.7,
            roughness: 0.8,
            emissive: [0.1, 0.2, 0.3],
        },
        alpha: AlphaMode::Mask { cutoff: 0.3 },
        double_sided: true,
        gltf: Some(GltfMaterialProperties {
            ior: Some(0.),
            specular: Some(GltfSpecular {
                factor: Some(0.7),
                color_factor: Some([2.3713576793670654, 3., 4.]),
            }),
            clearcoat: Some(GltfClearcoat {
                factor: Some(0.5),
                roughness_factor: Some(0.6),
                normal_scale: Some(-0.2),
            }),
            normal_scale: Some(-0.5),
            occlusion_strength: Some(0.4),
        }),
        textures,
    }];
    s
}
#[test]
fn material_shared_views_channel_transfer_uv_and_fail_closed() {
    use rp::material::*;
    let scene = textured_material_scene();
    let v = scene
        .clone()
        .validate(&m2m_scene::Limits::default())
        .unwrap();
    let plan = default_plan(&v);
    let caps = MaterialCapabilities::default();
    let limits = MaterialLimits::default();
    let p = plan.material_plan(&caps, &limits).unwrap();
    assert_eq!(
        (
            p.materials().len(),
            p.images().len(),
            p.views().len(),
            p.textures().len(),
            p.samplers().len()
        ),
        (1, 1, 2, 2, 1)
    );
    assert_eq!(
        (
            p.encoded_bytes,
            p.decoded_base_bytes,
            p.view_mip_bytes,
            p.batch_slots
        ),
        (scene.images[0].encoded.len(), 16, 40, 40)
    );
    let m = p.batch_material(0).unwrap().unwrap();
    assert!(std::ptr::eq(m.source, &v.scene().materials[0]));
    let g = m.source.gltf.as_ref().unwrap();
    assert_eq!(g.ior, Some(0.));
    assert_eq!(g.normal_scale, Some(-0.5));
    assert_eq!(g.occlusion_strength, Some(0.4));
    assert_eq!(
        g.specular.as_ref().unwrap().color_factor,
        Some([2.3713576793670654, 3., 4.])
    );
    assert_eq!(g.clearcoat.as_ref().unwrap().normal_scale, Some(-0.2));
    assert_eq!(m.source.alpha, AlphaMode::Mask { cutoff: 0.3 });
    assert!(m.source.double_sided);
    let role = |r| *m.slots.iter().find(|t| t.binding.role == r).unwrap();
    let code = [128, 64, 255, 32];
    let r = 128. / 255.;
    let g = 64. / 255.;
    let b = 1.;
    let a = 32. / 255.;
    let sr = 0.21586050011389926;
    let sg = 0.05126945837404324;
    let rgb = decode_texel(code, Transfer::SrgbRgbLinearAlpha);
    assert!((rgb[0] - sr).abs() < 1e-14 && (rgb[1] - sg).abs() < 1e-14);
    assert_eq!((rgb[2], rgb[3]), (1., a));
    assert_eq!(
        role(TextureRole::BaseColor).channel_sample(code).unwrap(),
        ChannelSample::BaseRgba(rgb)
    );
    assert_eq!(
        role(TextureRole::Normal).channel_sample(code).unwrap(),
        ChannelSample::NormalEncodedRgb([r, g, b])
    );
    assert_eq!(
        role(TextureRole::MetallicRoughness)
            .channel_sample(code)
            .unwrap(),
        ChannelSample::RoughnessMetallic {
            roughness: g,
            metallic: b
        }
    );
    assert_eq!(
        role(TextureRole::Occlusion).channel_sample(code).unwrap(),
        ChannelSample::Occlusion(r)
    );
    assert_eq!(
        role(TextureRole::Emissive).channel_sample(code).unwrap(),
        ChannelSample::Emissive([rgb[0], rgb[1], rgb[2]])
    );
    assert_eq!(
        role(TextureRole::SpecularStrength)
            .channel_sample(code)
            .unwrap(),
        ChannelSample::SpecularStrength(a)
    );
    assert_eq!(
        role(TextureRole::SpecularColor)
            .channel_sample(code)
            .unwrap(),
        ChannelSample::SpecularColor([rgb[0], rgb[1], rgb[2]])
    );
    assert_eq!(
        role(TextureRole::Clearcoat).channel_sample(code).unwrap(),
        ChannelSample::Clearcoat(r)
    );
    assert_eq!(
        role(TextureRole::ClearcoatRoughness)
            .channel_sample(code)
            .unwrap(),
        ChannelSample::ClearcoatRoughness(g)
    );
    assert_eq!(
        role(TextureRole::ClearcoatNormal)
            .channel_sample(code)
            .unwrap(),
        ChannelSample::ClearcoatNormalEncodedRgb([r, g, b])
    );
    let sampler = role(TextureRole::BaseColor).sampler.unwrap();
    assert_eq!(
        (sampler.wrap_u, sampler.wrap_v, sampler.mag, sampler.min),
        (Wrap::Mirror, Wrap::Clamp, Some(MagFilter::Nearest), None)
    );
    assert!(role(TextureRole::Normal).sampler.is_none());
    assert_eq!(
        p.sample_uv(0, 0, TextureRole::Normal, UvConvention::IdentityOnly)
            .unwrap_err()
            .kind,
        MaterialErrorKind::Unsupported(MaterialRefusal::UvTransform)
    );
    let uv = p
        .sample_uv(
            0,
            0,
            TextureRole::Normal,
            UvConvention::ScaleRotateTranslate,
        )
        .unwrap();
    assert_eq!(uv.source, [0.25, 0.75]);
    assert_eq!(uv.packed, [0.25, 0.75]);
    assert!((uv.transformed[0] + 1.25).abs() < 1e-14 && (uv.transformed[1] - 2.5).abs() < 1e-14);
    for l in [
        MaterialLimits {
            materials: 0,
            ..Default::default()
        },
        MaterialLimits {
            slots: 9,
            ..Default::default()
        },
        MaterialLimits {
            batch_slots: 39,
            ..Default::default()
        },
        MaterialLimits {
            textures: 1,
            ..Default::default()
        },
        MaterialLimits {
            images: 0,
            ..Default::default()
        },
        MaterialLimits {
            views: 1,
            ..Default::default()
        },
        MaterialLimits {
            samplers: 0,
            ..Default::default()
        },
        MaterialLimits {
            image_edge: 1,
            ..Default::default()
        },
        MaterialLimits {
            encoded_bytes: 1,
            ..Default::default()
        },
        MaterialLimits {
            decoded_base_bytes: 15,
            ..Default::default()
        },
        MaterialLimits {
            view_mip_bytes: 39,
            ..Default::default()
        },
    ] {
        assert_eq!(
            plan.material_plan(&caps, &l).unwrap_err().kind,
            MaterialErrorKind::Limit
        );
    }
    for (caps, reason) in [
        (
            MaterialCapabilities {
                identity_uv_only: true,
                ..Default::default()
            },
            MaterialRefusal::UvTransform,
        ),
        (
            MaterialCapabilities {
                roles: Some(BTreeSet::from([TextureRole::BaseColor])),
                ..Default::default()
            },
            MaterialRefusal::Role(TextureRole::Normal),
        ),
        (
            MaterialCapabilities {
                transfers: Some(BTreeSet::from([Transfer::SrgbRgbLinearAlpha])),
                ..Default::default()
            },
            MaterialRefusal::Transfer(Transfer::LinearRgba),
        ),
        (
            MaterialCapabilities {
                require_explicit_sampler: true,
                ..Default::default()
            },
            MaterialRefusal::AbsentSampler,
        ),
        (
            MaterialCapabilities {
                require_explicit_filters: true,
                ..Default::default()
            },
            MaterialRefusal::AbsentFilter,
        ),
    ] {
        let e = plan.material_plan(&caps, &limits).unwrap_err();
        assert_eq!(e.kind, MaterialErrorKind::Unsupported(reason));
        assert_eq!(e.material, Some(MaterialId::new(0)));
    }
    let mut unknown = scene.clone();
    unknown.images[0].dimensions = None;
    let unknown = unknown.validate(&m2m_scene::Limits::default()).unwrap();
    assert_eq!(
        default_plan(&unknown)
            .material_plan(&caps, &limits)
            .unwrap_err()
            .kind,
        MaterialErrorKind::UnknownDimensions
    );
    let mut generic = scene;
    generic.materials[0].model = MaterialModel::Phong {
        diffuse: [1.; 4],
        specular: [1.; 3],
        shininess: 10.,
        emissive: [0.; 3],
    };
    generic.materials[0].gltf = None;
    generic.materials[0]
        .textures
        .retain(|t| t.role == TextureRole::BaseColor);
    let generic = generic.validate(&m2m_scene::Limits::default()).unwrap();
    let gp = default_plan(&generic);
    let gm = gp.material_plan(&caps, &limits).unwrap();
    assert_eq!(
        gm.batch_material(0).unwrap().unwrap().slots[0]
            .channel_sample(code)
            .unwrap_err()
            .kind,
        MaterialErrorKind::Unsupported(MaterialRefusal::UnspecifiedChannels)
    );
    assert_eq!(
        gp.material_plan(
            &MaterialCapabilities {
                require_known_channels: true,
                ..Default::default()
            },
            &limits
        )
        .unwrap_err()
        .kind,
        MaterialErrorKind::Unsupported(MaterialRefusal::UnspecifiedChannels)
    );
}

fn independent_image_pixels(bytes: &[u8]) -> (Value, Vec<u8>) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/decode-image-oracle.py");
    let mut child = Command::new("python")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Pillow test-only oracle");
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "independent decoder failed");
    let split = result.stdout.iter().position(|v| *v == b'\n').unwrap();
    let header = serde_json::from_slice(&result.stdout[..split]).unwrap();
    (header, result.stdout[split + 1..].to_vec())
}

#[test]
fn actual_22_source_images_independent_full_pixel_oracle() {
    use rp::{image::*, material::*};
    // Predeclared gate: lossless PNG exact; JPEG independent integer IDCT and
    // chroma conversion can differ up to four 8-bit codes, mean <= 0.5.
    // No blanket visual or GPU parity if this bound fails.
    const JPEG_MAX: u8 = 4;
    const JPEG_MEAN: f64 = 0.5;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../../m2m-glb/tests/fixtures/legacy-decoder.tsv");
    let owned = include_str!("../../m2m-glb/tests/fixtures/owned-decoder.tsv");
    let mut counts = [0usize; 5]; // files, empty clips, PNG, JPEG, pixels
    let mut wolf = 0;
    let wolf_source: Value = serde_json::from_str(include_str!(
        "../../m2m-glb-scene/tests/fixtures/wolf3d-morph-oracle.json"
    ))
    .unwrap();
    let mut empty_sources = vec![];
    let mut max_jpeg = 0;
    let mut max_mean = 0.0_f64;
    let mut failures = vec![];
    for row in manifest.lines().chain(owned.lines()) {
        let path = row.splitn(5, '\t').nth(4).unwrap();
        let data = std::fs::read(native_asset_path::resolve(&root, path)).unwrap();
        let v = decode(&data, &ImportLimits::default()).unwrap();
        let plan = default_plan(&v);
        let material = plan
            .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap();
        let images = material
            .decode_images(&DecodeLimits::default())
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        counts[0] += 1;
        if images.images().is_empty() {
            counts[1] += 1;
            empty_sources.push(path);
        }
        assert_eq!(images.allocated_rgba_bytes, material.decoded_base_bytes);
        assert_eq!(images.reserved_mip_bytes, material.view_mip_bytes);
        for (&id, image) in images.images() {
            let src = material.images()[&id].source;
            let (header, expected) = independent_image_pixels(&src.encoded);
            assert_eq!(header["pillow"], "13.0.0");
            assert_eq!(header["libjpeg_turbo"], "3.2.0");
            assert_eq!(
                image.dimensions,
                [
                    header["size"][0].as_u64().unwrap() as u32,
                    header["size"][1].as_u64().unwrap() as u32
                ]
            );
            assert_eq!(expected.len(), image.rgba().len());
            counts[4] += expected.len() / 4;
            match src.mime {
                ImageMime::Png => {
                    counts[2] += 1;
                    assert_eq!(header["format"], "PNG");
                    assert_eq!(image.rgba(), expected, "PNG {path} image {id:?}");
                }
                ImageMime::Jpeg => {
                    counts[3] += 1;
                    assert_eq!(header["format"], "JPEG");
                    if Some(path) == wolf_source["source"].as_str() {
                        wolf += 1;
                    }
                    assert!(image.rgba().as_chunks::<4>().0.iter().all(|p| p[3] == 255));
                    assert_eq!(image.source.bits_per_component, 8);
                    let mut sum = 0u64;
                    let mut max = 0;
                    for (a, b) in image
                        .rgba()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(expected.as_chunks::<4>().0.iter())
                    {
                        for (&a, &b) in a[..3].iter().zip(&b[..3]) {
                            let d = a.abs_diff(b);
                            sum += u64::from(d);
                            max = max.max(d);
                        }
                        assert_eq!(a[3], b[3]);
                    }
                    let mean = sum as f64 / (expected.len() / 4 * 3) as f64;
                    max_jpeg = max_jpeg.max(max);
                    max_mean = max_mean.max(mean);
                    eprintln!(
                        "JPEG {path} image {}: {:?} {:?} max {max}, mean {mean:.8}",
                        id.index(),
                        image.dimensions,
                        image.source.channels
                    );
                    if max > JPEG_MAX || mean > JPEG_MEAN {
                        failures.push(format!("{path} image {} max {max} mean {mean}", id.index()));
                    }
                }
            }
        }
        for &key in images.views().keys() {
            assert!(std::ptr::eq(
                images.view_pixels(key).unwrap(),
                &images.images()[&key.image]
            ));
        }
    }
    assert_eq!(counts[0], 22);
    assert_eq!(
        empty_sources
            .iter()
            .filter(|p| p.contains("/animations/"))
            .count(),
        9
    );
    eprintln!("no image sources: {empty_sources:?}");
    assert_eq!(counts[1], 10);
    assert_eq!(wolf, 15);
    eprintln!("actual source files/empty/png/jpeg/pixels {counts:?}; Wolf3D {wolf}; JPEG max {max_jpeg}, worst mean {max_mean:.8}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn image_source_formats_and_decoder_refusal_budgets() {
    use rp::{image::*, material::*};
    type SourceCase = (&'static [u8], ImageMime, SourceChannels, u8, u8, bool, bool);
    let cases: [SourceCase; 7] = [
        (
            include_bytes!("fixtures/gray.png"),
            ImageMime::Png,
            SourceChannels::Gray,
            1,
            8,
            false,
            false,
        ),
        (
            include_bytes!("fixtures/gray-alpha.png"),
            ImageMime::Png,
            SourceChannels::GrayAlpha,
            2,
            8,
            true,
            false,
        ),
        (
            include_bytes!("fixtures/rgb.png"),
            ImageMime::Png,
            SourceChannels::Rgb,
            3,
            8,
            false,
            false,
        ),
        (
            include_bytes!("fixtures/rgba.png"),
            ImageMime::Png,
            SourceChannels::Rgba,
            4,
            8,
            true,
            false,
        ),
        (
            include_bytes!("fixtures/one-bit.png"),
            ImageMime::Png,
            SourceChannels::Gray,
            1,
            1,
            false,
            false,
        ),
        (
            include_bytes!("fixtures/palette-alpha.png"),
            ImageMime::Png,
            SourceChannels::Indexed,
            1,
            2,
            true,
            true,
        ),
        (
            include_bytes!("fixtures/gray.jpg"),
            ImageMime::Jpeg,
            SourceChannels::Gray,
            1,
            8,
            false,
            false,
        ),
    ];
    let make = |bytes: &[u8], mime, dimensions| {
        let mut s = textured_material_scene();
        s.images[0].encoded = bytes.to_vec();
        s.images[0].mime = mime;
        s.images[0].dimensions = Some(dimensions);
        s.validate(&m2m_scene::Limits::default()).unwrap()
    };
    for (bytes, mime, channels, components, bits, alpha, palette) in cases {
        let v = make(bytes, mime, [2, 2]);
        let plan = default_plan(&v);
        let mat = plan
            .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap();
        let r = mat.decode_images(&DecodeLimits::default()).unwrap();
        let i = &r.images()[&ImageId::new(0)];
        assert_eq!(
            i.source,
            SourcePixelFormat {
                mime,
                channels,
                components,
                bits_per_component: bits,
                has_alpha: alpha,
                palette_transparency: palette
            }
        );
        let (_, expect) = independent_image_pixels(bytes);
        assert_eq!(i.rgba(), expect);
        assert_eq!(i.pixel(1, 1), Some(expect[12..16].try_into().unwrap()));
        assert!(i.pixel(2, 0).is_none());
        let keys: Vec<_> = r.views().keys().copied().collect();
        assert_eq!(keys.len(), 2);
        assert!(std::ptr::eq(
            r.view_pixels(keys[0]).unwrap(),
            r.view_pixels(keys[1]).unwrap()
        ));
        assert_eq!((r.allocated_rgba_bytes, r.reserved_mip_bytes), (16, 40));
    }
    for (bytes, mime) in [
        (
            include_bytes!("fixtures/16bit.png").as_slice(),
            ImageMime::Png,
        ),
        (
            include_bytes!("fixtures/animated.png").as_slice(),
            ImageMime::Png,
        ),
        (
            include_bytes!("fixtures/cmyk.jpg").as_slice(),
            ImageMime::Jpeg,
        ),
    ] {
        let v = make(bytes, mime, [2, 2]);
        let plan = default_plan(&v);
        let mat = plan
            .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap();
        assert_eq!(
            mat.decode_images(&DecodeLimits::default())
                .unwrap_err()
                .kind,
            ImageErrorKind::UnsupportedFormat
        );
    }
    let bytes = include_bytes!("fixtures/rgba.png");
    let v = make(bytes, ImageMime::Png, [2, 2]);
    let plan = default_plan(&v);
    let mat = plan
        .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
        .unwrap();
    for lim in [
        DecodeLimits {
            encoded_bytes: 1,
            ..Default::default()
        },
        DecodeLimits {
            image_edge: 1,
            ..Default::default()
        },
        DecodeLimits {
            per_image_rgba_bytes: 15,
            ..Default::default()
        },
        DecodeLimits {
            aggregate_rgba_bytes: 15,
            ..Default::default()
        },
        DecodeLimits {
            aggregate_reserved_mip_bytes: 39,
            ..Default::default()
        },
        DecodeLimits {
            png_decoder_bytes: 0,
            ..Default::default()
        },
    ] {
        assert_eq!(
            mat.decode_images(&lim).unwrap_err().kind,
            ImageErrorKind::Limit
        );
    }
    let mismatch = make(bytes, ImageMime::Png, [1, 2]);
    let mp = default_plan(&mismatch);
    assert_eq!(
        mp.material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap()
            .decode_images(&DecodeLimits::default())
            .unwrap_err()
            .kind,
        ImageErrorKind::DimensionMismatch
    );
    let mut broken = bytes.to_vec();
    let offset = broken.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
    broken[offset + 2] ^= 0x10;
    let v = make(&broken, ImageMime::Png, [2, 2]);
    let plan = default_plan(&v);
    assert_eq!(
        plan.material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap()
            .decode_images(&DecodeLimits::default())
            .unwrap_err()
            .kind,
        ImageErrorKind::Malformed
    );
}

fn independent_mips(data: &[u8], [w, h]: [u32; 2], transfer: rp::material::Transfer) -> Vec<u8> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mip-oracle.py");
    let transfer = if transfer == rp::material::Transfer::LinearRgba {
        "linear"
    } else {
        "srgb"
    };
    let mut child = Command::new("python")
        .args([
            script.to_str().unwrap(),
            &w.to_string(),
            &h.to_string(),
            transfer,
        ])
        .env("OPENBLAS_NUM_THREADS", "1")
        .env("OMP_NUM_THREADS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("NumPy test-only oracle");
    child.stdin.take().unwrap().write_all(data).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "independent mip oracle failed");
    result.stdout
}
#[test]
fn actual_22_source_generated_mips_compare_independent_area_integral() {
    use rp::{image::*, material::*, mip::*, sampler::*};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../../m2m-glb/tests/fixtures/legacy-decoder.tsv");
    let owned = include_str!("../../m2m-glb/tests/fixtures/owned-decoder.tsv");
    let mut counts = [0usize; 6]; // files,views,srgb,linear,levels,pixels
    let mut max_delta = 0u8;
    let mut differences = 0;
    for row in manifest.lines().chain(owned.lines()) {
        let path = row.splitn(5, '\t').nth(4).unwrap();
        let data = std::fs::read(native_asset_path::resolve(&root, path)).unwrap();
        let v = decode(&data, &ImportLimits::default()).unwrap();
        let plan = default_plan(&v);
        let material = plan
            .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap();
        let pixels = material.decode_images(&DecodeLimits::default()).unwrap();
        let mips = pixels
            .generate_mips(MipKernel::AreaBoxRgba8, &MipLimits::default())
            .unwrap();
        let samplers = material
            .sampler_plan(&SamplerCapabilities::default())
            .unwrap();
        assert_eq!(samplers.len(), material.textures().len());
        for (&id, s) in &samplers {
            let original = &v.scene().textures[id.index()];
            match s.source {
                SourceSampler::Absent => {
                    assert!(original.sampler.is_none());
                    assert!(s.intent.is_none());
                }
                SourceSampler::Explicit {
                    id,
                    wrap_u,
                    wrap_v,
                    mag,
                    min,
                } => {
                    assert_eq!(original.sampler, Some(id));
                    let orig = &v.scene().samplers[id.index()];
                    assert_eq!(
                        (wrap_u, wrap_v, mag, min),
                        (orig.wrap_u, orig.wrap_v, orig.mag, orig.min)
                    );
                    assert_eq!(s.intent.is_some(), mag.is_some() && min.is_some());
                }
            }
        }
        counts[0] += 1;
        assert_eq!(mips.full_view_bytes, material.view_mip_bytes);
        let mut bytes = 0;
        for (&key, view) in mips.views() {
            counts[1] += 1;
            counts[if key.source.transfer == Transfer::LinearRgba {
                3
            } else {
                2
            }] += 1;
            let source = pixels.view_pixels(key.source).unwrap();
            let base = mips.level(key, 0).unwrap();
            assert!(!base.generated);
            assert!(std::ptr::eq(base.rgba, source.rgba()));
            let reference = independent_mips(source.rgba(), source.dimensions, key.source.transfer);
            let mut offset = 0;
            let mut dims = source.dimensions;
            for (i, level) in view.levels.iter().enumerate() {
                counts[4] += 1;
                dims = dims.map(|n| (n / 2).max(1));
                assert_eq!(level.dimensions, dims);
                assert!(mips.level(key, i + 1).unwrap().generated);
                let actual = level.rgba();
                let expected = &reference[offset..offset + actual.len()];
                assert_eq!(actual.len(), dims[0] as usize * dims[1] as usize * 4);
                for (j, (&a, &b)) in actual.iter().zip(expected).enumerate() {
                    let delta = a.abs_diff(b);
                    max_delta = max_delta.max(delta);
                    differences += usize::from(delta > 0);
                    // Predeclared: exact integer linear and alpha, at most
                    // one RGB code for independent f64 sRGB rounding ties.
                    assert!(
                        delta == 0
                            || (key.source.transfer == Transfer::SrgbRgbLinearAlpha
                                && j % 4 != 3
                                && delta <= 1),
                        "{path} {key:?} level {} channel {j}: {a}/{b}",
                        i + 1
                    );
                }
                counts[5] += actual.len() / 4;
                offset += actual.len();
                bytes += actual.len();
            }
            assert_eq!(dims, [1, 1]);
            assert_eq!(offset, reference.len());
            assert!(mips.level(key, view.levels.len() + 1).is_none());
        }
        assert_eq!(bytes, mips.generated_bytes);
    }
    assert_eq!(counts[0], 22);
    eprintln!("actual mip sources/views/srgb/linear/levels/generated pixels {counts:?}; max delta {max_delta}, differing channels {differences}");
}
#[test]
fn npot_area_mip_analytic_and_budget_refusals() {
    use rp::{image::*, material::*, mip::*};
    let mut s = textured_material_scene();
    s.images[0].encoded = include_bytes!("fixtures/npot-mip.png").to_vec();
    s.images[0].dimensions = Some([5, 3]);
    let v = s.validate(&m2m_scene::Limits::default()).unwrap();
    let plan = default_plan(&v);
    let mat = plan
        .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
        .unwrap();
    let pixels = mat.decode_images(&DecodeLimits::default()).unwrap();
    let mips = pixels
        .generate_mips(MipKernel::AreaBoxRgba8, &MipLimits::default())
        .unwrap();
    let key = |transfer| GeneratedViewKey {
        source: ImageViewKey {
            image: ImageId::new(0),
            transfer,
        },
        kernel: MipKernel::AreaBoxRgba8,
    };
    for (transfer, r) in [
        (Transfer::LinearRgba, 51),
        (Transfer::SrgbRgbLinearAlpha, 124),
    ] {
        let k = key(transfer);
        let v1 = mips.level(k, 1).unwrap();
        assert_eq!(v1.dimensions, [2, 1]);
        assert_eq!(v1.rgba, [r, 0, 255, 51, r, 0, 255, 51]);
        let v2 = mips.level(k, 2).unwrap();
        assert_eq!(v2.dimensions, [1, 1]);
        assert_eq!(v2.rgba, [r, 0, 255, 51]);
    }
    assert_eq!(mips.generated_bytes, 24);
    assert_eq!(mips.full_view_bytes, 144);
    for lim in [
        MipLimits {
            views: 1,
            ..Default::default()
        },
        MipLimits {
            levels_per_view: 2,
            ..Default::default()
        },
        MipLimits {
            generated_bytes: 23,
            ..Default::default()
        },
        MipLimits {
            full_view_bytes: 143,
            ..Default::default()
        },
    ] {
        assert_eq!(
            pixels
                .generate_mips(MipKernel::AreaBoxRgba8, &lim)
                .unwrap_err()
                .kind,
            MipErrorKind::Limit
        );
    }
}
#[test]
fn all_sampler_intents_and_typed_absent_or_unsupported_choices() {
    use rp::{material::*, sampler::*};
    for (min, filter, mip) in [
        (
            MinFilter::Nearest,
            Filter::Nearest,
            MipSelection::LevelZeroOnly,
        ),
        (
            MinFilter::Linear,
            Filter::Linear,
            MipSelection::LevelZeroOnly,
        ),
        (
            MinFilter::NearestMipmapNearest,
            Filter::Nearest,
            MipSelection::Nearest,
        ),
        (
            MinFilter::LinearMipmapNearest,
            Filter::Linear,
            MipSelection::Nearest,
        ),
        (
            MinFilter::NearestMipmapLinear,
            Filter::Nearest,
            MipSelection::Linear,
        ),
        (
            MinFilter::LinearMipmapLinear,
            Filter::Linear,
            MipSelection::Linear,
        ),
    ] {
        let mut s = textured_material_scene();
        s.samplers[0].min = Some(min);
        s.textures[1].sampler = Some(SamplerId::new(0));
        let v = s.validate(&m2m_scene::Limits::default()).unwrap();
        let p = default_plan(&v);
        let m = p
            .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
            .unwrap();
        let caps = SamplerCapabilities {
            require_exact_intent: true,
            ..Default::default()
        };
        let result = m.sampler_plan(&caps).unwrap();
        assert_eq!(result.len(), 2);
        for s in result.values() {
            assert_eq!(
                s.intent,
                Some(SamplerIntent {
                    wrap_u: Wrap::Mirror,
                    wrap_v: Wrap::Clamp,
                    magnification: Filter::Nearest,
                    minification: filter,
                    mip_selection: mip
                })
            );
        }
        assert_eq!(
            m.sampler_plan(&SamplerCapabilities {
                min: Some(vec![]),
                ..caps.clone()
            })
            .unwrap_err()
            .kind,
            SamplerErrorKind::Minification(min)
        );
        assert_eq!(
            m.sampler_plan(&SamplerCapabilities {
                wraps: Some(vec![Wrap::Clamp]),
                ..caps.clone()
            })
            .unwrap_err()
            .kind,
            SamplerErrorKind::Wrap(Wrap::Mirror)
        );
        assert_eq!(
            m.sampler_plan(&SamplerCapabilities {
                mag: Some(vec![MagFilter::Linear]),
                ..caps.clone()
            })
            .unwrap_err()
            .kind,
            SamplerErrorKind::Magnification(MagFilter::Nearest)
        );
        assert_eq!(
            m.sampler_plan(&SamplerCapabilities {
                max_textures: Some(1),
                ..caps
            })
            .unwrap_err()
            .kind,
            SamplerErrorKind::Limit
        );
    }
    let mut s = textured_material_scene();
    let v = s.clone().validate(&m2m_scene::Limits::default()).unwrap();
    let p = default_plan(&v);
    let m = p
        .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
        .unwrap();
    let result = m.sampler_plan(&SamplerCapabilities::default()).unwrap();
    assert!(result[&TextureId::new(0)].intent.is_none());
    assert_eq!(result[&TextureId::new(1)].source, SourceSampler::Absent);
    let strict = SamplerCapabilities {
        require_exact_intent: true,
        ..Default::default()
    };
    assert_eq!(
        m.sampler_plan(&strict).unwrap_err().kind,
        SamplerErrorKind::AbsentMinification
    );
    s.samplers[0].mag = None;
    let v = s.clone().validate(&m2m_scene::Limits::default()).unwrap();
    let p = default_plan(&v);
    let m = p
        .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
        .unwrap();
    assert_eq!(
        m.sampler_plan(&strict).unwrap_err().kind,
        SamplerErrorKind::AbsentMagnification
    );
    s.samplers[0].mag = Some(MagFilter::Linear);
    s.samplers[0].min = Some(MinFilter::Linear);
    let v = s.validate(&m2m_scene::Limits::default()).unwrap();
    let p = default_plan(&v);
    let m = p
        .material_plan(&MaterialCapabilities::default(), &MaterialLimits::default())
        .unwrap();
    let error = m.sampler_plan(&strict).unwrap_err();
    assert_eq!(error.kind, SamplerErrorKind::AbsentSampler);
    assert_eq!(error.texture, TextureId::new(1));
}

#[test]
fn legacy_preview_prepares_nine_pinned_sources_exact_semantic_geometry_and_pose() {
    use rp::legacy_preview::*;
    use std::{process::Command, sync::Arc};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("fixtures/legacy-preview-sources.tsv");
    let old_manifest =
        include_str!("../../wgpu-renderer/tests/fixtures/corrected-rig-projection.tsv");
    let digest = |p: &Path| {
        let result = Command::new("sha256sum").arg(p).output().unwrap();
        assert!(result.status.success());
        String::from_utf8(result.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string()
    };
    let mut total = [0usize; 3];
    let mut max_pose_delta = 0.0_f64;
    for (row, old) in manifest.lines().zip(old_manifest.lines()) {
        let f: Vec<_> = row.split('\t').collect();
        assert_eq!(f[2..].join("\t"), old);
        assert_eq!(digest(&native_asset_path::resolve(&root, f[6])), f[0]);
        assert_eq!(digest(&native_asset_path::resolve(&root, f[7])), f[1]);
        let bytes = std::fs::read(native_asset_path::resolve(&root, f[6])).unwrap();
        let source = Arc::new(decode(&bytes, &ImportLimits::default()).unwrap());
        let plan = default_plan(&source);
        let prepared = prepare(
            source.clone(),
            &plan,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default(),
        )
        .unwrap_or_else(|e| panic!("{}: {e}", f[6]));
        assert!(Arc::ptr_eq(prepared.source(), &source));
        assert_eq!(
            (
                prepared.vertices().len(),
                prepared.indices().len(),
                prepared.joints().len()
            ),
            (
                f[3].parse().unwrap(),
                f[4].parse().unwrap(),
                f[5].parse().unwrap()
            )
        );
        assert!(prepared.unshaded().contains(&Unshaded::PbrRoughness));
        assert!(prepared.unshaded().contains(&Unshaded::DielectricSpecular));
        assert_eq!(
            prepare(
                source.clone(),
                &plan,
                PreviewMode::CompleteSourceMaterial,
                &PreviewLimits::default()
            )
            .unwrap_err()
            .kind,
            Refusal::CompleteMaterialNotImplemented
        );
        let raw = parse_glb(&bytes).unwrap();
        let j = raw.json();
        let mut offset = 0usize;
        let mut index_offset = 0usize;
        for (mesh_i, mesh) in j["meshes"].as_array().unwrap().iter().enumerate() {
            let (node, node_json) = j["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .find(|(_, n)| n["mesh"].as_u64() == Some(mesh_i as u64))
                .unwrap();
            let skin = &j["skins"][node_json["skin"].as_u64().unwrap() as usize];
            let ib = read_accessor(&raw, skin["inverseBindMatrices"].as_u64().unwrap() as usize)
                .unwrap();
            let witnesses = prepared
                .joints()
                .iter()
                .enumerate()
                .map(|(i, joint)| {
                    assert_eq!(
                        joint.node.index(),
                        skin["joints"][i].as_u64().unwrap() as usize
                    );
                    assert_eq!(
                        joint.name,
                        j["nodes"][joint.node.index()]["name"].as_str().unwrap()
                    );
                    assert_eq!(joint.source_id, joint.node.index().to_string());
                    let inverse_bind = ib.mat4(i).unwrap();
                    assert!(affine_reference_equal(
                        affine_columns(joint.inverse_bind).unwrap(),
                        inverse_bind
                    ));
                    ReferenceJoint {
                        node: joint.node,
                        source_id: joint.source_id.as_str(),
                        name: joint.name.as_str(),
                        inverse_bind,
                    }
                })
                .collect::<Vec<_>>();
            let rest = worlds(&source);
            let pose = prepared.prepare_pose(&rest).unwrap();
            assert_eq!(pose.origin(), PoseOrigin::SourceNodeWorlds);
            prepared.check_pose(&pose).unwrap();
            let compare = prepared
                .prepare_reference_palette(&source, &witnesses, pose.matrices())
                .unwrap();
            assert_eq!(compare.origin(), PoseOrigin::ReferencePaletteComparison);
            assert_eq!(compare.matrices(), pose.matrices());
            let mut changed = rest;
            for (i, joint) in prepared.joints().iter().enumerate() {
                changed[joint.node.index()].0[9] += 0.01 * (i as f64).sin();
            }
            let changed_pose = prepared.prepare_pose(&changed).unwrap();
            assert_ne!(changed_pose.matrices(), pose.matrices());
            let mut wrong = witnesses.clone();
            wrong[0].inverse_bind[12] += 1.;
            assert_eq!(
                prepared
                    .prepare_reference_palette(&source, &wrong, pose.matrices())
                    .unwrap_err()
                    .kind,
                Refusal::Palette
            );
            for (ordinal, p) in mesh["primitives"].as_array().unwrap().iter().enumerate() {
                let pid = source.scene().meshes[mesh_i].primitives[ordinal];
                let idx = read_accessor(&raw, p["indices"].as_u64().unwrap() as usize).unwrap();
                let attr = |name: &str| {
                    p["attributes"][name]
                        .as_u64()
                        .map(|i| read_accessor(&raw, i as usize).unwrap())
                };
                let position = attr("POSITION").unwrap();
                let normal = attr("NORMAL").unwrap();
                let joint = attr("JOINTS_0").unwrap();
                let weights = attr("WEIGHTS_0").unwrap();
                let uv = attr("TEXCOORD_0").unwrap();
                let color = attr("COLOR_0");
                let color_components = p["attributes"]["COLOR_0"]
                    .as_u64()
                    .map(|i| {
                        if j["accessors"][i as usize]["type"] == "VEC3" {
                            3
                        } else {
                            4
                        }
                    })
                    .unwrap_or(4);
                let vertices = position.len() / 3;
                for i in 0..vertices {
                    let pv = &prepared.vertices()[offset + i];
                    let src = prepared.point_sources()[offset + i];
                    assert_eq!(
                        (
                            src.node.index(),
                            src.mesh.index(),
                            src.primitive,
                            src.point as usize
                        ),
                        (node, mesh_i, pid, i)
                    );
                    assert_eq!(
                        pv.position.map(f32::to_bits),
                        position.float3(i).unwrap().map(f32::to_bits)
                    );
                    assert_eq!(
                        pv.normal.map(f32::to_bits),
                        normal.float3(i).unwrap().map(f32::to_bits)
                    );
                    assert_eq!(
                        pv.uv.map(f32::to_bits),
                        uv.float2(i).unwrap().map(f32::to_bits)
                    );
                    let expected_color = color
                        .as_ref()
                        .map(|c| c.color(i, color_components).unwrap())
                        .unwrap_or([1.; 4]);
                    assert_eq!(pv.color.map(f32::to_bits), expected_color.map(f32::to_bits));
                    let expected = joint
                        .u16_4(i)
                        .unwrap()
                        .into_iter()
                        .zip(weights.float4(i).unwrap())
                        .filter(|(_, w)| *w != 0.)
                        .collect::<Vec<_>>();
                    let mut padded = [(0, 0.); 4];
                    for (dst, val) in padded.iter_mut().zip(expected) {
                        *dst = val;
                    }
                    assert_eq!(
                        pv.joints.into_iter().zip(pv.weights).collect::<Vec<_>>(),
                        padded
                    );
                    let actual_pose = changed_pose.matrices();
                    let mut actual = [0.; 3];
                    for (joint, weight) in pv.joints.into_iter().zip(pv.weights) {
                        let m = actual_pose[joint as usize];
                        for k in 0..3 {
                            actual[k] += f64::from(weight)
                                * (f64::from(m[k]) * f64::from(pv.position[0])
                                    + f64::from(m[4 + k]) * f64::from(pv.position[1])
                                    + f64::from(m[8 + k]) * f64::from(pv.position[2])
                                    + f64::from(m[12 + k]));
                        }
                    }
                    let b = source.scene().nodes[node]
                        .instance
                        .as_ref()
                        .unwrap()
                        .binding
                        .unwrap();
                    let expected = source.deform_point(b, pid, i, &changed).unwrap();
                    for (a, e) in actual.into_iter().zip(expected) {
                        max_pose_delta = max_pose_delta.max((a - e).abs());
                        assert!((a - e).abs() <= 1e-5);
                    }
                }
                for i in 0..idx.len() {
                    assert_eq!(
                        prepared.indices()[index_offset + i],
                        offset as u32 + idx.index(i).unwrap()
                    );
                }
                offset += vertices;
                index_offset += idx.len();
            }
        }
        assert_eq!(offset, prepared.vertices().len());
        assert_eq!(index_offset, prepared.indices().len());
        let m = prepared.material();
        let raw_material = &j["materials"][m.source.index()];
        let pbr = &raw_material["pbrMetallicRoughness"];
        let base = pbr["baseColorFactor"]
            .as_array()
            .map(|a| std::array::from_fn(|i| a[i].as_f64().unwrap() as f32))
            .unwrap_or([1.; 4]);
        assert_eq!(
            m.base_color_factor.map(f32::to_bits),
            base.map(f32::to_bits)
        );
        assert_eq!(
            m.double_sided,
            raw_material["doubleSided"].as_bool().unwrap_or(false)
        );
        let image_view = j["images"][m.image.index()]["bufferView"].as_u64().unwrap() as usize;
        let (header, expected) =
            independent_image_pixels(m2m_glb::read_buffer_view_bytes(&raw, image_view).unwrap());
        assert_eq!(m.rgba(), expected);
        assert_eq!(
            m.dimensions,
            [
                header["size"][0].as_u64().unwrap() as u32,
                header["size"][1].as_u64().unwrap() as u32
            ]
        );
        let other = prepare(
            source.clone(),
            &plan,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default(),
        )
        .unwrap();
        let pose = prepared.prepare_pose(&worlds(&source)).unwrap();
        assert_eq!(
            other.check_pose(&pose).unwrap_err().kind,
            Refusal::PoseIdentity
        );
        total[0] += 1;
        total[1] += offset;
        total[2] += index_offset;
        eprintln!(
            "{} source validated: {} vertices, {} indices, {} joints, unshaded {:?}",
            f[6],
            offset,
            index_offset,
            prepared.joints().len(),
            prepared.unshaded()
        );
    }
    assert_eq!(total[0], 9);
    assert_eq!(total[2], 108339);
    eprintln!("9 pinned model+clip source pairs, total prepared source points/indices {total:?}; max packed posed position delta {max_pose_delta:.12e}");
}

#[test]
fn legacy_preview_explicit_refusals_and_source_pose_identity() {
    use rp::legacy_preview::*;
    use std::sync::Arc;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let load = |name: &str| {
        decode(
            &std::fs::read(root.join(format!("native-assets/assets/{name}/model.glb")))
                .unwrap(),
            &ImportLimits::default(),
        )
        .unwrap()
        .scene()
        .clone()
    };
    let human = load("human");
    let reject = |s: Scene, expected: Refusal| {
        let v = Arc::new(s.validate(&m2m_scene::Limits::default()).unwrap());
        let plan = default_plan(&v);
        let err = prepare(
            v.clone(),
            &plan,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default(),
        )
        .unwrap_err();
        assert_eq!(err.kind, expected, "{err}");
    };
    let mut s = human.clone();
    s.source.format = "FBX".into();
    reject(s, Refusal::Source);
    let mut s = human.clone();
    s.materials[0].alpha = AlphaMode::Blend;
    reject(s, Refusal::Alpha);
    let mut s = human.clone();
    s.materials[0].textures[0].offset = [0.1, 0.2];
    reject(s, Refusal::Uv);
    let mut s = human.clone();
    s.samplers[0].mag = None;
    reject(s, Refusal::Sampler);
    let mut s = human.clone();
    s.samplers[0].wrap_u = Wrap::Mirror;
    reject(s, Refusal::Sampler);
    let mut s = human.clone();
    let original = s.materials[0].textures[0].clone();
    s.materials[0].textures.push(TextureBinding {
        role: TextureRole::Normal,
        color_space: ColorSpace::Linear,
        ..original
    });
    reject(s, Refusal::Texture);
    let mut s = human.clone();
    if let MaterialModel::Pbr { metallic, .. } = &mut s.materials[0].model {
        *metallic = 0.5;
    }
    reject(s, Refusal::ActiveMaterialFeature);
    let mut s = human.clone();
    s.materials[0].gltf.as_mut().unwrap().clearcoat = Some(GltfClearcoat {
        factor: Some(0.5),
        ..Default::default()
    });
    reject(s, Refusal::ActiveMaterialFeature);
    let mut s = human.clone();
    s.primitives[0].material = None;
    reject(s, Refusal::Material);
    let mut s = human.clone();
    let node = s.nodes.iter().position(|n| n.instance.is_some()).unwrap();
    s.nodes[node].local = Affine64::translation([1., 0., 0.]);
    reject(s, Refusal::GeometryAttachment);
    let mut s = human.clone();
    s.nodes[node].instance.as_mut().unwrap().binding = None;
    s.bindings.clear();
    reject(s, Refusal::Unskinned);
    let mut s = human.clone();
    s.meshes[0].morph_slots.push(MorphSlot {
        name: Some("morph".into()),
    });
    let points = s.primitives[0].positions.len();
    s.primitives[0].morph_targets.push(MorphTarget {
        position_deltas: Some(vec![[0.; 3]; points]),
        corner_normal_deltas: None,
        corner_tangent_deltas: None,
    });
    reject(s, Refusal::Morph);
    let mut s = human.clone();
    let corners = s.primitives[0].corner_to_position.len();
    s.primitives[0].corner_tangents = Some(vec![[1., 0., 0., 1.]; corners]);
    reject(s, Refusal::Tangent);
    let mut s = human.clone();
    let p = &mut s.primitives[0];
    let mut first = std::collections::BTreeMap::new();
    let c = p
        .corner_to_position
        .iter()
        .enumerate()
        .find_map(|(i, &point)| first.insert(point, i).map(|_| i))
        .unwrap();
    p.uv_sets[0].corners[c][0] += 0.125;
    reject(s, Refusal::Seam);
    let mut s = human.clone();
    s.primitives[0].positions.push([0., 0., 0.]);
    s.bindings[0].influences[0].rows.push(vec![Influence {
        joint_slot: 0,
        weight: 1.,
    }]);
    reject(s, Refusal::UnusedPoint);
    let mut s = human.clone();
    s.bindings[0].influences[0].rows[0] = (0..5)
        .map(|joint_slot| Influence {
            joint_slot,
            weight: 0.2,
        })
        .collect();
    let v = Arc::new(s.validate(&m2m_scene::Limits::default()).unwrap());
    let p = rp::plan(
        &v,
        RootSetId::new(0),
        &rp::Capabilities::default(),
        &rp::Limits {
            influences_per_vertex: 5,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        prepare(
            v.clone(),
            &p,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default()
        )
        .unwrap_err()
        .kind,
        Refusal::Influence
    );
    let mut shark = load("shark");
    shark.materials.push(shark.materials[0].clone());
    shark.primitives[1].material = Some(MaterialId::new(1));
    reject(shark, Refusal::Material);
    let mut shark = load("shark");
    shark.skins.push(shark.skins[0].clone());
    shark.bindings[1].skin = SkinId::new(1);
    reject(shark, Refusal::Skin);
    let mut s = human.clone();
    let mut instance = s.nodes[node].clone();
    instance.instance.as_mut().unwrap().binding = Some(BindingId::new(1));
    s.bindings.push(s.bindings[0].clone());
    s.nodes.push(instance);
    reject(s, Refusal::Instance);
    let v = Arc::new(
        human
            .clone()
            .validate(&m2m_scene::Limits::default())
            .unwrap(),
    );
    let p = default_plan(&v);
    for lim in [
        PreviewLimits {
            vertices: 1,
            ..Default::default()
        },
        PreviewLimits {
            indices: 1,
            ..Default::default()
        },
        PreviewLimits {
            joints: 1,
            ..Default::default()
        },
        PreviewLimits {
            vertex_bytes: 1,
            ..Default::default()
        },
        PreviewLimits {
            index_bytes: 1,
            ..Default::default()
        },
        PreviewLimits {
            worst_wire_index_bytes: 1,
            ..Default::default()
        },
        PreviewLimits {
            decode: rp::image::DecodeLimits {
                aggregate_rgba_bytes: 1,
                ..Default::default()
            },
            ..Default::default()
        },
    ] {
        assert_eq!(
            prepare(v.clone(), &p, PreviewMode::LegacyPreviewCompatibility, &lim)
                .unwrap_err()
                .kind,
            Refusal::Budget
        );
    }
    let other = Arc::new(human.validate(&m2m_scene::Limits::default()).unwrap());
    assert_eq!(
        prepare(
            other.clone(),
            &p,
            PreviewMode::LegacyPreviewCompatibility,
            &PreviewLimits::default()
        )
        .unwrap_err()
        .kind,
        Refusal::Source
    );
    let prepared = prepare(
        v.clone(),
        &p,
        PreviewMode::LegacyPreviewCompatibility,
        &PreviewLimits::default(),
    )
    .unwrap();
    assert_eq!(prepared.prepare_pose(&[]).unwrap_err().kind, Refusal::Pose);
    let mut posed = worlds(&v);
    posed[node] = Affine64::translation([1., 0., 0.]);
    assert_eq!(
        prepared.prepare_pose(&posed).unwrap_err().kind,
        Refusal::GeometryAttachment
    );
    let mut posed = worlds(&v);
    posed[prepared.joints()[0].node.index()] = Affine64([0.; 12]);
    assert_eq!(
        prepared.prepare_pose(&posed).unwrap_err().kind,
        Refusal::Pose
    );
    let pose = prepared.prepare_pose(&worlds(&v)).unwrap();
    assert_eq!(
        prepared
            .prepare_reference_palette(&other, &[], pose.matrices())
            .unwrap_err()
            .kind,
        Refusal::PoseIdentity
    );
}
