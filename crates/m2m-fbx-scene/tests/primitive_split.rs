use m2m_fbx_scene::geometry_graph::project_known_geometry;
use m2m_fbx_scene::node_graph::GraphError;
use m2m_fbx_scene::primitive_split::{split_known_geometry, SplitError};
use m2m_fbx_scene::uv_graph::KnownUvFixture as F;
use m2m_scene::Limits;

#[test]
fn exact_all_seven_source_geometry_and_primitive_provenance_roundtrip() {
    for f in [
        F::Independent,
        F::Textured,
        F::Sampling,
        F::Variants,
        F::SharedVideo,
        F::DistinctVideo,
        F::MultiUv,
    ] {
        let p = split_known_geometry(f, f.bytes(), &Limits::default()).unwrap();
        let geometry = p.geometry();
        assert!(!p.full_scene_supported() && !geometry.full_scene_supported());
        let factor = if f == F::Variants { 0.01 } else { 1. };
        assert_eq!(geometry.source_space().source_meters_per_unit(), factor);
        assert_eq!(geometry.source_space().target_meters_per_unit(), 1.);
        assert_eq!(
            geometry.raw().position_bits.len(),
            geometry.positions().len() * 3
        );
        assert_eq!(
            geometry.raw().normal_bits,
            geometry
                .normal_pool()
                .iter()
                .flatten()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            geometry.normal_indices(),
            geometry
                .raw()
                .normal_indices
                .iter()
                .map(|&i| i as u32)
                .collect::<Vec<_>>()
        );
        let uv = geometry.uv();
        assert_eq!(p.primitives().len(), uv.material().materials.len());
        let mut reconstructed = vec![None; uv.triangles().len()];
        for (slot, prim) in p.primitives().iter().enumerate() {
            assert_eq!(prim.source_material.0, uv.material().materials[slot].raw.id);
            assert_eq!(prim.source_geometry.0, geometry.raw().geometry);
            assert_eq!(prim.source_material_slot, slot);
            assert_eq!(prim.source_points.len(), prim.positions.len());
            assert_eq!(prim.source_corners.len(), prim.corner_to_position.len());
            assert_eq!(prim.uv_sets.len(), uv.sets().len());
            for (i, &point) in prim.source_points.iter().enumerate() {
                assert_eq!(prim.positions[i], geometry.positions()[point as usize]);
            }
            for (local, &corner) in prim.source_corners.iter().enumerate() {
                assert_eq!(
                    prim.source_points[prim.corner_to_position[local] as usize],
                    uv.corner_to_point()[corner as usize]
                );
                assert_eq!(
                    prim.corner_normals[local],
                    geometry.corner_normals()[corner as usize]
                );
                for (u, s) in prim.uv_sets.iter().zip(uv.sets()) {
                    assert_eq!(u.set as usize, s.codec_set_index);
                    assert_eq!(u.name.as_bytes(), s.raw.name);
                    assert_eq!(
                        u.corners[local].map(f64::to_bits),
                        s.codec_pool_bits[s.codec_corner_indices[corner as usize] as usize]
                    );
                }
            }
            for (coords, &(ordinal, polygon)) in prim.triangles.iter().zip(&prim.source_triangles) {
                let source = coords.map(|i| prim.source_corners[i as usize]);
                assert!(reconstructed[ordinal]
                    .replace((polygon, source, prim.source_material.0))
                    .is_none());
            }
        }
        assert_eq!(
            reconstructed
                .into_iter()
                .map(Option::unwrap)
                .collect::<Vec<_>>(),
            uv.triangles()
                .iter()
                .map(|t| (t.polygon, t.corners, t.material_source))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn centimetre_variant_converted_once_matches_independent_authored_blender_trs() {
    let f = F::Variants;
    let p = split_known_geometry(f, f.bytes(), &Limits::default()).unwrap();
    let g = p.geometry();
    assert_eq!(g.source_space().source_meters_per_unit(), 0.01);
    assert_eq!(
        g.source_space().codec_reported_source_meters_per_unit(),
        0.01
    );
    assert_eq!(g.positions()[1], [0.01, 0., 0.]);
    // Independent existing Blender fixture generator make-material-variants.py
    // authors location [2,-1,.5], XYZ Euler [.25,-.5,.7], scale [1.3,.7,1.1]
    // before export. Analytic world check, not another Blender import or an
    // interpretation of the codec's local transform representation.
    let xyz = [0.25f64, -0.5, 0.7];
    let (sx, cx) = xyz[0].sin_cos();
    let (sy, cy) = xyz[1].sin_cos();
    let (sz, cz) = xyz[2].sin_cos();
    for (i, raw) in g.raw().position_bits.as_chunks::<3>().0.iter().enumerate() {
        let [x, y, z] = raw.map(f64::from_bits);
        let [x, y, z] = [x * 1.3, y * 0.7, z * 1.1];
        let [x, y, z] = [x, cx * y - sx * z, sx * y + cx * z];
        let [x, y, z] = [cy * x + sy * z, y, -sy * x + cy * z];
        let expected = [cz * x - sz * y + 2., sz * x + cz * y - 1., z + 0.5];
        let [x, y, z] = g.geometry_world().transform_point(g.positions()[i]);
        let actual = [x, -z, y];
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 2e-6),
            "{actual:?} vs {expected:?}"
        );
    }
}
#[test]
fn wrong_source_and_material_split_duplication_limit_refuse() {
    let f = F::Independent;
    assert!(matches!(
        project_known_geometry(f, F::Variants.bytes()),
        Err(GraphError::UnapprovedBytes)
    ));
    // Four original points, six material-local positions, so source count
    // alone is insufficient to pass this limit.
    let limits = Limits {
        positions: 4,
        ..Limits::default()
    };
    assert!(matches!(
        split_known_geometry(f, f.bytes(), &limits),
        Err(SplitError::Limit(_))
    ));
}
