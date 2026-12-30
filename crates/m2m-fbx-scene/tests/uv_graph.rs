use m2m_fbx_scene::material_graph::{project_known_materials, KnownMaterialFixture};
use m2m_fbx_scene::node_graph::GraphError;
use m2m_fbx_scene::uv_graph::{project_known_uv, KnownUvFixture as F, UvBindingEvidence};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw as raw;

#[test]
fn exact_all_seven_known_uv_profiles_and_corner_domain() {
    for f in [
        F::Independent,
        F::Textured,
        F::Sampling,
        F::Variants,
        F::SharedVideo,
        F::DistinctVideo,
        F::MultiUv,
    ] {
        let p = project_known_uv(f, f.bytes()).unwrap();
        assert!(
            !p.full_scene_supported()
                && !p.generic_uv_supported()
                && !p.mapping_evaluation_supported()
        );
        assert_eq!(p.sets().len(), if f == F::MultiUv { 2 } else { 1 });
        assert_eq!(p.texture_bindings().len(), p.material().textures.len());
        assert_eq!(p.raw().polygon.len(), p.corner_to_point().len());
        assert_eq!(p.polygons().len(), p.material().face_material_sources.len());
        for tri in p.triangles() {
            let (begin, count) = p.polygons()[tri.polygon];
            assert_eq!(
                tri.material_source,
                p.material().face_material_sources[tri.polygon]
            );
            assert!(tri.corners.iter().all(|&i| i >= begin && i < begin + count));
        }
        for u in p.sets() {
            assert_eq!(
                u.raw.indices.iter().map(|&i| i as u32).collect::<Vec<_>>(),
                u.codec_corner_indices
            );
            assert_eq!(
                u.raw.uv_bits,
                u.codec_pool_bits
                    .iter()
                    .flatten()
                    .copied()
                    .collect::<Vec<_>>()
            );
            assert_eq!(u.codec_corner_indices.len(), p.corner_to_point().len());
        }
        for t in p.texture_bindings() {
            if t.raw.sampler.uv_set.is_none() {
                assert_eq!(t.binding, UvBindingEvidence::UniqueDefaultSet);
                assert_eq!(t.bound_set_index, 0);
                assert_eq!(
                    p.raw().template.uv_set.map(|(_, v)| v),
                    Some(b"default".as_slice())
                );
            } else {
                assert_eq!(t.binding, UvBindingEvidence::ExplicitNamed);
                assert_eq!(
                    Some(p.sets()[t.bound_set_index].raw.name),
                    t.raw.sampler.uv_set.map(|(_, v)| v)
                );
            }
        }
        if f == F::Sampling {
            let t = &p.texture_bindings()[0];
            assert_eq!(t.codec_wrap, [1, 0]);
            assert_eq!(t.raw.sampler.wrap, [Some((18517, 1)), Some((18569, 0))]);
            assert!(t.raw.sampler.translation.is_none());
        }
    }
}

#[test]
fn exact_two_named_uvs_and_two_distinct_texture_targets_without_mapping_inference() {
    let p = project_known_uv(F::MultiUv, F::MultiUv.bytes()).unwrap();
    let sets = p.sets();
    assert_eq!(sets[0].raw.name, b"PanelUV");
    assert_eq!(sets[1].raw.name, b"DetailUV");
    assert_eq!(sets[0].codec_corner_indices, [0, 1, 5, 2, 4, 3]);
    assert_eq!(sets[1].codec_corner_indices, [2, 1, 4, 0, 5, 3]);
    let first = &p.texture_bindings()[0];
    let second = &p.texture_bindings()[1];
    assert_eq!((first.raw.id, first.bound_set_index), (339800721, 1));
    assert_eq!((second.raw.id, second.bound_set_index), (155769979, 0));
    assert_eq!(first.codec_wrap, [1, 1]);
    assert_eq!(second.raw.sampler.wrap, [None, None]);
    let (_, rot) = first.raw.sampler.rotation.unwrap();
    assert_eq!(rot.map(f64::from_bits), [-0., -0., -0.25]);
    assert_eq!(rot[0], (-0.0f64).to_bits());
    let (_, scale) = first.raw.sampler.scaling.unwrap();
    assert_eq!(scale.map(f64::from_bits), [0.5, 2., 1.]);
    let sample_zero = |slot: usize| {
        sets[slot].codec_pool_bits[sets[slot].codec_corner_indices[0] as usize].map(f64::from_bits)
    };
    assert_ne!(sample_zero(0), sample_zero(1));
    // Prior material byte gate remains six ordinary; seventh is separate UV scope.
    assert!(matches!(
        project_known_materials(KnownMaterialFixture::SharedVideo, F::MultiUv.bytes()),
        Err(GraphError::UnapprovedBytes)
    ));
}

#[test]
fn prior_blender_corner_world_uv_material_identity_for_real_seam() {
    let f = F::Independent;
    let p = project_known_uv(f, f.bytes()).unwrap();
    let d = raw::acquire(f.bytes()).unwrap();
    let mesh = &d.scene.meshes()[p.material().effective_geometry_index];
    let world = d.scene.nodes()[p.material().effective_node_index].geometry_to_world();
    let expected = [
        (
            758014747,
            [
                ([2.4996, -1.5347, 1.652], [0.125, 0.875]),
                ([3., -2., 1.5], [0.125, 0.125]),
                ([4.7452, -0.5301, 2.7465], [0.875, 0.125]),
            ],
        ),
        (
            593787144,
            [
                ([2.4996, -1.5347, 1.652], [0.25, 0.75]),
                ([4.2447, -0.0648, 2.8985], [0.75, 0.75]),
                ([4.7452, -0.5301, 2.7465], [0.25, 0.25]),
            ],
        ),
    ];
    let uv = &p.sets()[0];
    for (face, &(begin, count)) in p.polygons().iter().enumerate() {
        let (mat, wanted) = expected[face];
        assert_eq!(p.material().face_material_sources[face], mat);
        let mut actual = (begin..begin + count)
            .map(|corner| {
                let [x, y, z] =
                    world.transform_point(mesh.positions().get(corner as usize).unwrap());
                let coord = uv.codec_pool_bits[uv.codec_corner_indices[corner as usize] as usize]
                    .map(f64::from_bits);
                ([x, -z, y], coord)
            })
            .collect::<Vec<_>>();
        actual.sort_by(|a, b| {
            a.0[0]
                .total_cmp(&b.0[0])
                .then(a.0[1].total_cmp(&b.0[1]))
                .then(a.0[2].total_cmp(&b.0[2]))
        });
        for ((pos, uv), (ep, eu)) in actual.iter().zip(wanted) {
            assert!(pos.iter().zip(ep).all(|(a, b)| (a - b).abs() < 1e-4));
            assert_eq!(*uv, eu);
        }
    }
}
#[test]
fn modified_wrong_and_layered_negative_sources_never_admit() {
    let f = F::MultiUv;
    for bytes in [
        F::SharedVideo.bytes(),
        &f.bytes()[..f.bytes().len() - 1],
        include_bytes!(
            "../../fbx-loader/tests/fixtures/fixture-layered-combined-multi-uv.fbx"
        ),
        include_bytes!(
            "../../fbx-loader/tests/fixtures/fixture-layered-missing-child-uv.fbx"
        ),
    ] {
        assert!(matches!(
            project_known_uv(f, bytes),
            Err(GraphError::UnapprovedBytes)
        ));
    }
}
