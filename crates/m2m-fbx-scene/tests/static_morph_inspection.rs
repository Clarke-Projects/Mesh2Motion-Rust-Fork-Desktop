//! Independent Blender source-morph projection; the production editor still
//! refuses morphs until rendering and rig/export are qualified end-to-end.
use m2m_fbx_scene::{morph_projection, static_import};
use m2m_scene::{NodeId, PrimitiveId};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
use std::path::Path;

fn near(a: [f64; 3], b: [f64; 3]) {
    assert!(
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-6),
        "{a:?} != {b:?}"
    )
}
#[test]
fn actual_blender_static_and_skinned_morph_slots_match_source_offsets_and_default_evaluation() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = repo.join("crates/m2m-fbx-transfer/tests/fixtures");
    // Source fixture generator's separately authored basis and shape offsets;
    // Blender's actual evaluated readout is persisted in morph-source-oracle.json.
    let base = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
    let shapes = [
        (
            "BendCorner",
            [[0., 0., 0.], [0., 0., 0.], [0., 0., 0.25], [0., 0., 0.125]],
        ),
        (
            "WidenEdge",
            [[0., 0., 0.], [0.125, 0., 0.], [0.125, 0., 0.], [0., 0., 0.]],
        ),
    ];
    // Independent raw Blender FBX Shape.Normals arrays, expanded by
    // authored CP index (verified by source probe after actual import).
    let normal_deltas = [
        [
            [
                -0.06088078022003174,
                -0.18436197936534882,
                -0.019028961658477783,
            ],
            [0., -0.24253560602664948, -0.0298575758934021],
            [
                -0.06207271292805672,
                -0.18320554494857788,
                -0.018887042999267578,
            ],
            [
                -0.12309148907661438,
                -0.12309148907661438,
                -0.015268087387084961,
            ],
        ],
        [[0.; 3], [1.1e-6, 0., 0.], [0.; 3], [0.; 3]],
    ];
    let evaluated = [
        [0., 0., 0.],
        [1.09375, 0., 0.],
        [1.09375, 1., 0.0625],
        [0., 1., 0.03125],
    ];
    for (name, weights) in [
        ("static-morph-zero.fbx", [0., 0.]),
        ("static-morph-nonzero.fbx", [0.25, 0.75]),
        ("skinned-morph-zero.fbx", [0., 0.]),
        ("skinned-morph-nonzero.fbx", [0.25, 0.75]),
    ] {
        let bytes = std::fs::read(fixture.join(name)).unwrap();
        let d = editor_raw::acquire(&bytes).unwrap();
        morph_projection::verify_morph_inventory(&d).unwrap();
        let m = &d.scene.meshes()[0];
        let morph = morph_projection::project_mesh_morphs(&d, m, &mut 0, 1).unwrap();
        let mut matches = Vec::new();
        for (i, slot) in morph.slots.iter().enumerate() {
            let expected = shapes
                .iter()
                .position(|v| Some(v.0) == slot.name.as_deref())
                .unwrap();
            matches.push(expected);
            assert!((morph.defaults[i] - weights[expected]).abs() < 2e-6);
            let delta = shapes[expected].1;
            for (cp, p) in m.positions().values().iter().enumerate() {
                let index = base
                    .iter()
                    .position(|b| p.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-6))
                    .unwrap();
                near(
                    morph.targets[i].position_deltas.as_ref().unwrap()[cp],
                    delta[index],
                );
            }
            let normal = morph.targets[i].corner_normal_deltas.as_ref().unwrap();
            for (corner, &cp) in m.positions().indices().iter().enumerate() {
                let p = m.positions().values()[cp as usize];
                let index = base
                    .iter()
                    .position(|b| p.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-6))
                    .unwrap();
                near(normal[corner], normal_deltas[expected][index]);
            }
        }
        assert_eq!(matches.len(), 2);
        assert_ne!(matches[0], matches[1]);
        if name.starts_with("static") {
            assert!(static_import::import_static_material_geometry(&bytes).is_err());
            let (_, canonical) = static_import::inspect_static_morph_geometry(&bytes).unwrap();
            let valid = canonical.validated();
            let scene = valid.scene();
            let node = NodeId::new(
                scene
                    .nodes
                    .iter()
                    .position(|n| n.instance.is_some())
                    .unwrap() as u32,
            );
            let primitive = PrimitiveId::new(0);
            let points = if weights == [0., 0.] {
                &base
            } else {
                &evaluated
            };
            for (cp, p) in scene.primitives[0].positions.iter().enumerate() {
                let index = base
                    .iter()
                    .position(|b| p.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-6))
                    .unwrap();
                near(
                    valid.morph_point(node, primitive, cp).unwrap(),
                    points[index],
                );
            }
        }
        println!(
            "Actual Blender source morph {name}: canonical ordered slots {:?}, weights {:?}",
            morph.slots, morph.defaults
        );
    }
}
