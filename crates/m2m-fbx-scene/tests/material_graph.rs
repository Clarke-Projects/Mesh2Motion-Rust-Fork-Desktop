use m2m_fbx_scene::material_graph::{project_known_materials, KnownMaterialFixture as F};
use m2m_fbx_scene::node_graph::{GraphError, KnownGraphFixture};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw as raw;

#[test]
fn exact_all_six_raw_material_texture_video_profiles_and_actual_slot_assignments() {
    let cases = [
        (F::Independent, 2, 1, 1),
        (F::Textured, 1, 1, 1),
        (F::Sampling, 2, 1, 1),
        (F::Variants, 2, 3, 3),
        (F::SharedVideo, 2, 2, 1),
        (F::DistinctVideo, 2, 2, 2),
    ];
    for (f, nm, nt, nv) in cases {
        let p = project_known_materials(f, f.bytes()).unwrap();
        assert!(!p.full_scene_supported() && !p.generic_material_supported());
        let g = p.graph().unwrap();
        assert_eq!(
            (g.materials.len(), g.textures.len(), g.videos.len()),
            (nm, nt, nv)
        );
        for (i, m) in g.materials.iter().enumerate() {
            assert_eq!(m.model_slot, i);
            assert_eq!(m.raw, g.raw.materials[i]);
        }
        for (slot, source) in g.codec_face_slots.iter().zip(&g.face_material_sources) {
            assert_eq!(g.materials[*slot as usize].raw.id, *source);
        }
        for t in &g.textures {
            let video = g.videos.iter().find(|v| v.raw.id == t.raw.video).unwrap();
            assert!(video.texture_sources.contains(&t.raw.id));
            assert_eq!(t.codec_embedded_payload_sha256, video.raw.content.sha256);
            assert_eq!(t.codec_embedded_payload_length, video.raw.content.length);
            assert_eq!(t.codec_material_property, t.raw.property);
        }
        if f == F::Textured {
            assert_eq!(g.raw.mapping, b"AllSame");
            assert_eq!(g.raw.slots, [0]);
            assert!(g.codec_face_slots.iter().all(|i| *i == 0));
        } else {
            assert_eq!(g.raw.mapping, b"ByPolygon");
            assert_eq!(g.raw.slots, [0, 1]);
            assert_eq!(g.codec_face_slots, [0, 1]);
        }
        if f == F::Variants {
            assert_eq!(
                g.textures
                    .iter()
                    .map(|t| (t.raw.material, t.raw.property))
                    .collect::<Vec<_>>(),
                [
                    (630136205, b"DiffuseColor".as_slice()),
                    (630136205, b"NormalMap"),
                    (868114140, b"TransparencyFactor")
                ]
            );
        }
    }
}

#[test]
fn shared_and_distinct_raw_video_partitions_do_not_deduplicate_equal_content() {
    let shared = project_known_materials(F::SharedVideo, F::SharedVideo.bytes()).unwrap();
    let distinct = project_known_materials(F::DistinctVideo, F::DistinctVideo.bytes()).unwrap();
    let a = shared.graph().unwrap();
    let b = distinct.graph().unwrap();
    assert_eq!(a.videos[0].raw.id, 297873410);
    assert_eq!(a.videos[0].texture_sources, [339800721, 155769979]);
    assert_eq!(b.videos[0].raw.id, 297873410);
    assert_eq!(b.videos[0].texture_sources, [339800721]);
    assert_eq!(b.videos[1].raw.id, 941232337);
    assert_eq!(b.videos[1].texture_sources, [155769979]);
    assert_eq!(
        b.videos[0].raw.content.sha256,
        b.videos[1].raw.content.sha256
    );
    assert_eq!(
        b.videos[0].raw.filename.sha256,
        b.videos[1].raw.filename.sha256
    );
    assert_eq!(
        b.videos[0].raw.relative_filename.sha256,
        b.videos[1].raw.relative_filename.sha256
    );
    assert_eq!(
        a.videos[0].raw.content.sha256,
        b.videos[0].raw.content.sha256
    );
}

#[test]
fn prior_independent_blender_world_face_material_source_identity() {
    let f = F::Independent;
    let p = project_known_materials(f, f.bytes()).unwrap();
    let g = p.graph().unwrap();
    let d = raw::acquire(f.bytes()).unwrap();
    let mesh = &d.scene.meshes()[g.effective_geometry_index];
    let world = d.scene.nodes()[g.effective_node_index].geometry_to_world();
    // Original independent Blender log material-fixed-oracle.log; source face
    // corners sorted by actual position. Source material IDs joined by raw OO,
    // not by display name. No shader/texture appearance inference here.
    let expected = [
        (
            758014747,
            [
                [2.4996, -1.5347, 1.652],
                [3., -2., 1.5],
                [4.7452, -0.5301, 2.7465],
            ],
        ),
        (
            593787144,
            [
                [2.4996, -1.5347, 1.652],
                [4.2447, -0.0648, 2.8985],
                [4.7452, -0.5301, 2.7465],
            ],
        ),
    ];
    for (i, face) in mesh.faces().iter().enumerate() {
        let (source, points) = expected[i];
        assert_eq!(g.face_material_sources[i], source);
        let mut actual = (face.begin..face.begin + face.count)
            .map(|corner| {
                let [x, y, z] =
                    world.transform_point(mesh.positions().get(corner as usize).unwrap());
                [x, -z, y]
            })
            .collect::<Vec<_>>();
        actual.sort_by(|a, b| {
            a[0].total_cmp(&b[0])
                .then(a[1].total_cmp(&b[1]))
                .then(a[2].total_cmp(&b[2]))
        });
        assert_eq!(actual.len(), points.len());
        for (got, wanted) in actual.iter().zip(points) {
            assert!(
                got.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-4),
                "{got:?} vs {wanted:?}"
            );
        }
    }
}
#[test]
fn no_surface_static_cases_and_modified_wrong_or_malformed_video_refuse() {
    for graph in [
        KnownGraphFixture::Transformed,
        KnownGraphFixture::Instanced,
        KnownGraphFixture::Bind,
        KnownGraphFixture::Animated,
    ] {
        let f = F::Empty(graph);
        assert!(project_known_materials(f, f.bytes())
            .unwrap()
            .graph()
            .is_none());
    }
    let f = F::SharedVideo;
    for bytes in [
        F::DistinctVideo.bytes(),
        &f.bytes()[..f.bytes().len() - 1],
        include_bytes!(
            "../../fbx-loader/tests/fixtures/fixture-video-missing-link.fbx"
        ),
        include_bytes!(
            "../../fbx-loader/tests/fixtures/fixture-video-ambiguous-link.fbx"
        ),
        include_bytes!(
            "../../fbx-loader/tests/fixtures/fixture-video-nonvideo-link.fbx"
        ),
    ] {
        assert!(matches!(
            project_known_materials(f, bytes),
            Err(GraphError::UnapprovedBytes)
        ));
    }
}
