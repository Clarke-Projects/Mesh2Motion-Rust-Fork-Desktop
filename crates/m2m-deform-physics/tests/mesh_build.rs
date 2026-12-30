use m2m_deform_physics::{
    conformance::Pack,
    mesh_build::{build_cloth, build_tets, ClothOptions, MeshData, MeshError, TetOptions},
};
#[test]
fn actual_pinned_arbitrary_mesh_builder_oracle() {
    let p = Pack::decode(include_bytes!(
        "fixtures/tiny_nedo/mesh_builder_oracle.tnpk"
    ))
    .unwrap();
    let mut processed = 0;
    for name in ["cloth", "tet"] {
        let f = |k: &str| p.record(&format!("{name}.{k}")).unwrap().f32s().unwrap();
        let u = |k: &str| p.record(&format!("{name}.{k}")).unwrap().u32s().unwrap();
        let points = f("input_positions");
        let cells = u("input_cells");
        let pins = f("input_pins").iter().map(|&x| x == 1.).collect::<Vec<_>>();
        let p = points.as_chunks::<3>().0;
        let m = if name == "cloth" {
            build_cloth(
                p,
                cells.as_chunks::<3>().0,
                &pins,
                ClothOptions {
                    density: 0.31,
                    bending: 0.00035,
                    layer: 7,
                    cluster_size: 2,
                },
            )
            .unwrap()
        } else {
            build_tets(
                p,
                cells.as_chunks::<4>().0,
                &pins,
                TetOptions {
                    density: 950.,
                    young: 6500.,
                    poisson: 0.32,
                    layer: 11,
                    cluster_size: 2,
                },
            )
            .unwrap()
        };
        // Rust source preserves all table ordering, cell orientations and CSR
        // IDs exactly. Numeric check allows only rounding-scale differences.
        let mut count = 0;
        let mut exact = 0;
        let mut check_float = |k: &str, a: Vec<f32>| {
            let expected = f(k);
            assert_eq!(a.len(), expected.len(), "{name} {k}");
            for (&a, &b) in a.iter().zip(&expected) {
                assert!(
                    (a - b).abs() <= 2e-6 * b.abs().max(1e-8),
                    "{name} {k} {a} versus {b}"
                );
                exact += usize::from(a.to_bits() == b.to_bits());
                count += 1;
            }
        };
        check_float("positions", m.positions.iter().flatten().copied().collect());
        check_float("restPos", m.rest.iter().flatten().copied().collect());
        check_float(
            "pinned",
            m.pinned.iter().map(|&p| if p { 1. } else { 0. }).collect(),
        );
        check_float(
            "faceDmInv",
            m.face_dm_inv.iter().flatten().copied().collect(),
        );
        check_float("faceArea", m.face_area.clone());
        check_float("hingeWeight", m.hinge_weight.clone());
        check_float("clusterInvSize", m.cluster_inv_size.clone());
        check_float("superInvSize", m.super_inv_size.clone());
        check_float("restExclR2", vec![m.rest_excl_r2]);
        if name == "tet" {
            check_float("tetDmInv", m.tet_dm_inv.iter().flatten().copied().collect());
            check_float("tetMat", m.tet_mat.iter().flatten().copied().collect());
        }
        let check_int = |k: &str, a: Vec<u32>| {
            assert_eq!(a, u(k), "{name} {k}");
        };
        check_int("faces", m.faces.iter().flatten().copied().collect());
        check_int("edges", m.edges.iter().flatten().copied().collect());
        check_int("hinges", m.hinges.iter().flatten().copied().collect());
        if name == "tet" {
            check_int("tets", m.tets.iter().flatten().copied().collect());
        }
        check_int("csrRowPtr", m.rows.clone());
        check_int("csrNeighbors", m.neighbors.clone());
        check_int("clusterId", m.cluster_id.clone());
        check_int("coarseRowPtr", m.coarse_rows.clone());
        check_int("coarseNeighbors", m.coarse_neighbors.clone());
        check_int("superId", m.super_id.clone());
        check_int("superRowPtr", m.super_rows.clone());
        check_int("superNeighbors", m.super_neighbors.clone());
        assert!(validate(&m));
        println!("{name}: {exact}/{count} floating values bit exact; all numeric tolerance and integer topology accepted");
        processed += 1;
    }
    assert_eq!(processed, 2);
}
fn validate(m: &MeshData) -> bool {
    m2m_deform_physics::forward::validate(&m.hierarchy()).is_ok()
        && m2m_deform_physics::broadphase::validate(
            &m.broadphase_mesh(),
            m2m_deform_physics::broadphase::Options {
                radius: 0.1,
                exclude_one_ring: true,
                vt_capacity: 64,
                ee_capacity: 64,
            },
        )
        .is_ok()
}
#[test]
fn typed_refusals_for_invalid_meshes() {
    let p = [
        [0., 0., 0.],
        [1., 0., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        [0., 0., -1.],
    ];
    let pins = [false; 5];
    assert_eq!(
        build_cloth(&p, &[[0, 0, 1]], &pins, ClothOptions::default()).unwrap_err(),
        MeshError::Duplicate
    );
    assert_eq!(
        build_cloth(&p, &[[0, 1, 5]], &pins, ClothOptions::default()).unwrap_err(),
        MeshError::Index
    );
    assert_eq!(
        build_cloth(&p, &[[0, 1, 2]], &pins, ClothOptions::default()).unwrap_err(),
        MeshError::Disconnected
    );
    assert_eq!(
        build_cloth(
            &p,
            &[[0, 1, 2], [0, 1, 3], [0, 1, 4]],
            &pins,
            ClothOptions::default()
        )
        .unwrap_err(),
        MeshError::Nonmanifold
    );
    let mut collinear = p;
    collinear[2] = [0.5, 0., 0.];
    assert_eq!(
        build_cloth(&collinear, &[[0, 1, 2]], &pins, ClothOptions::default()).unwrap_err(),
        MeshError::Degenerate
    );
    assert_eq!(
        build_tets(&p, &[[0, 1, 2, 3]], &pins, TetOptions::default()).unwrap_err(),
        MeshError::Disconnected
    );
    assert_eq!(
        build_tets(
            &p,
            &[[0, 1, 2, 3], [0, 1, 3, 2]],
            &pins,
            TetOptions::default()
        )
        .unwrap_err(),
        MeshError::Duplicate
    );
    assert_eq!(
        build_tets(
            &p,
            &[[0, 1, 2, 3]],
            &pins,
            TetOptions {
                poisson: 0.5,
                ..TetOptions::default()
            }
        )
        .unwrap_err(),
        MeshError::Material
    );
    assert_eq!(
        build_tets(&collinear, &[[0, 1, 2, 3]], &pins, TetOptions::default()).unwrap_err(),
        MeshError::Degenerate
    );
}
