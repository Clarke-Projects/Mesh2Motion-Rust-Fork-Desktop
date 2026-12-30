use m2m_deform_physics::{
    broadphase::{self, Options},
    forward,
    mesh_build::{
        build_rods, MeshError, RodChainInput, RodInitialShape, RodMeshError, RodMeshInput,
        RodPinPolicy,
    },
    rod,
    step::StepPlan,
};

const P: [[f32; 3]; 6] = [
    [10., 2., 0.],
    [1., 0., 0.],
    [10., 0., 0.],
    [3., 0., 0.],
    [0., 0., 0.],
    [6., 0., 0.],
];
const MASS: [f32; 6] = [0.2, 0.3, 0.7, 0.4, 0.8, 0.6];
const PINS: [bool; 6] = [false, false, true, false, true, false];
const CHAINS: [RodChainInput<'static>; 2] = [
    RodChainInput {
        chain_id: 42,
        particles: &[4, 1, 3, 5],
        stretch_stiffness: &[2., 3., 4.],
        bend_stiffness: &[0.2, 0.3],
        layer: 17,
    },
    RodChainInput {
        chain_id: 8,
        particles: &[2, 0],
        stretch_stiffness: &[5.],
        bend_stiffness: &[],
        layer: 23,
    },
];
fn input() -> RodMeshInput<'static> {
    RodMeshInput {
        positions: &P,
        masses: &MASS,
        pinned: &PINS,
        chains: &CHAINS,
        cluster_size: 2,
        pin_policy: RodPinPolicy::AnchoredDynamic,
        initial_shape: RodInitialShape::StraightWhereBending,
        wind_drag: [0.25, 0.5, 0., 0.1],
    }
}

#[test]
fn explicit_interleaved_chains_preserve_rows_mass_pins_and_order() {
    let r = build_rods(input()).unwrap();
    let m = &r.mesh;
    assert_eq!(r.wind_drag, input().wind_drag);
    assert_eq!(r.initial_shape, RodInitialShape::StraightWhereBending);
    assert_eq!(m.pinned, PINS);
    for (i, row) in m.positions.iter().enumerate() {
        assert_eq!(row[..3], P[i]);
        assert_eq!(row[3].to_bits(), MASS[i].to_bits());
        assert_eq!(m.rest[i][..3], P[i]);
    }
    assert_eq!(
        m.rest.iter().map(|r| r[3]).collect::<Vec<_>>(),
        [23., 17., 23., 17., 17., 17.]
    );
    assert!(m.faces.is_empty() && m.hinges.is_empty() && m.tets.is_empty());
    assert!(m.face_dm_inv.is_empty() && m.face_area.is_empty() && m.hinge_weight.is_empty());
    assert!(m.tet_dm_inv.is_empty() && m.tet_mat.is_empty());
    assert_eq!(m.rest_excl_r2, 0.);
    assert_eq!(m.edges, [[1, 4], [1, 3], [3, 5], [0, 2]]);
    assert_eq!(r.chains[0].chain_id, 42);
    assert_eq!(r.chains[0].particles, [4, 1, 3, 5]);
    assert_eq!(r.chains[0].segment_range, 0..3);
    assert_eq!(r.chains[0].bend_range, 0..2);
    assert_eq!(r.chains[1].chain_id, 8);
    assert_eq!(r.chains[1].particles, [2, 0]);
    assert_eq!(r.chains[1].segment_range, 3..4);
    assert_eq!(r.chains[1].bend_range, 2..2);
    let segments = r
        .segments
        .iter()
        .map(|s| (s.nodes, s.rest_length, s.stiffness))
        .collect::<Vec<_>>();
    assert_eq!(
        segments,
        [
            ([4, 1], 1., 2.),
            ([1, 3], 2., 3.),
            ([3, 5], 3., 4.),
            ([2, 0], 2., 5.)
        ]
    );
    let bends = r
        .bends
        .iter()
        .map(|b| (b.nodes, b.rest_lengths, b.stiffness))
        .collect::<Vec<_>>();
    assert_eq!(
        bends,
        [([4, 1, 3], [1., 2.], 0.2), ([1, 3, 5], [2., 3.], 0.3)]
    );
    // Exact independent direct graph inventory, existing ordered CSR/BFS.
    assert_eq!(m.rows, [0, 2, 5, 7, 10, 12, 14]);
    assert_eq!(m.neighbors, [0, 2, 1, 3, 4, 0, 2, 1, 3, 5, 1, 4, 3, 5]);
    assert_eq!(m.cluster_id, [0, 1, 0, 1, 2, 3]);
    assert_eq!(m.cluster_inv_size, [0.5, 0.5, 1., 1.]);
    assert_eq!(m.coarse_rows, [0, 1, 4, 6, 8]);
    assert_eq!(m.coarse_neighbors, [0, 1, 2, 3, 1, 2, 1, 3]);
    assert_eq!(m.super_id, [0, 1, 1, 2]);
    assert_eq!(m.super_inv_size, [1., 0.5, 1.]);
    assert_eq!(m.super_rows, [0, 1, 3, 5]);
    assert_eq!(m.super_neighbors, [0, 1, 2, 1, 2]);
    forward::validate(&m.hierarchy()).unwrap();
    let velocity = [[0.1, 0.2, 0.3, 0.]; 6];
    rod::validate(&r.rod_input(&velocity)).unwrap();
    assert_eq!(r.rod_input(&velocity).velocities, &velocity);
    // Structural zero-face validation only, not GPU collision qualification.
    for ee_capacity in [0, 64] {
        let i = broadphase::validate(
            &m.broadphase_mesh(),
            Options {
                radius: 0.1,
                exclude_one_ring: false,
                vt_capacity: 64,
                ee_capacity,
            },
        )
        .unwrap();
        assert_eq!((i.vertices, i.faces, i.edges), (6, 0, 4));
        StepPlan {
            verts: i.vertices,
            faces: i.faces,
            hinges: 0,
            edges: i.edges,
            tets: 0,
            clusters: m.cluster_inv_size.len() as u32,
            supers: m.super_inv_size.len() as u32,
            substeps: 1,
            iterations: 3,
            broadphase_every: 4,
            buckets: i.buckets,
            enable_ee: ee_capacity > 0,
        }
        .encode()
        .unwrap();
    }
}

#[test]
fn pin_flags_are_explicit_and_never_inferred_or_replaced() {
    let no_pins = [false; 6];
    assert_eq!(
        build_rods(RodMeshInput {
            pinned: &no_pins,
            ..input()
        })
        .unwrap_err(),
        RodMeshError::ChainPinPolicy(42)
    );
    let generic = build_rods(RodMeshInput {
        pinned: &no_pins,
        pin_policy: RodPinPolicy::Explicit,
        ..input()
    })
    .unwrap();
    assert_eq!(generic.mesh.pinned, no_pins);
    let all_pins = [true; 6];
    assert_eq!(
        build_rods(RodMeshInput {
            pinned: &all_pins,
            ..input()
        })
        .unwrap_err(),
        RodMeshError::ChainPinPolicy(42)
    );
    assert_eq!(
        build_rods(RodMeshInput {
            pinned: &all_pins,
            pin_policy: RodPinPolicy::Explicit,
            ..input()
        })
        .unwrap()
        .mesh
        .pinned,
        all_pins
    );
    let mut tiny_mass = MASS;
    tiny_mass[3] = f32::from_bits(1);
    let r = build_rods(RodMeshInput {
        masses: &tiny_mass,
        ..input()
    })
    .unwrap();
    assert_eq!(r.mesh.positions[3][3].to_bits(), 1); // no density or mass floor.
}

#[test]
fn explicit_curved_initial_shape_is_not_a_rest_curvature_claim() {
    let mut curved = P;
    curved[3][1] = 1.;
    let err = build_rods(RodMeshInput {
        positions: &curved,
        ..input()
    })
    .unwrap_err();
    assert_eq!(err, RodMeshError::CurvedInitialShape { chain: 42, bend: 0 });
    let r = build_rods(RodMeshInput {
        positions: &curved,
        initial_shape: RodInitialShape::ReviewedInitiallyStressed,
        ..input()
    })
    .unwrap();
    assert_eq!(r.initial_shape, RodInitialShape::ReviewedInitiallyStressed);
    assert_eq!(r.mesh.positions[3][..3], curved[3]); // never flatten to fit shader.
    assert_eq!(r.segments[1].rest_length, 5f64.sqrt() as f32);
    assert_eq!(
        r.bends[0].rest_lengths,
        [r.segments[0].rest_length, r.segments[1].rest_length]
    );
    let mut free_bend = CHAINS;
    free_bend[0].bend_stiffness = &[0., 0.];
    // No bend force at all for explicitly zero stiffness; no invented rest law.
    let r = build_rods(RodMeshInput {
        positions: &curved,
        chains: &free_bend,
        ..input()
    })
    .unwrap();
    assert!(r.bends.iter().all(|b| b.stiffness == 0.));
}

#[test]
fn malformed_graph_material_and_fp32_lengths_refuse_transactionally() {
    use RodMeshError::*;
    let before = P;
    let err = |x: RodMeshInput<'_>| build_rods(x).unwrap_err();
    let mut chains = CHAINS;
    chains[1].chain_id = 42;
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        DuplicateChain(42)
    );
    chains = CHAINS;
    chains[1].particles = &[2, 1];
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        DuplicateParticle(1)
    );
    chains = CHAINS;
    chains[1].particles = &[2, 2];
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        DuplicateParticle(2)
    );
    chains = CHAINS;
    chains[1].particles = &[2, 9];
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        Mesh(MeshError::Index)
    );
    chains = CHAINS;
    chains[0].stretch_stiffness = &[2., 3.];
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        ChainShape(42)
    );
    chains = CHAINS;
    chains[0].bend_stiffness = &[0.2, f32::NAN];
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        InvalidStiffness(42)
    );
    chains = CHAINS;
    chains[0].layer = 16_777_217;
    assert_eq!(
        err(RodMeshInput {
            chains: &chains,
            ..input()
        }),
        ChainLayer(42)
    );
    assert_eq!(
        err(RodMeshInput {
            chains: &CHAINS[..1],
            ..input()
        }),
        MissingParticle(0)
    );
    assert_eq!(
        err(RodMeshInput {
            masses: &MASS[..5],
            ..input()
        }),
        Mesh(MeshError::Inventory)
    );
    assert_eq!(
        err(RodMeshInput {
            cluster_size: 0,
            ..input()
        }),
        Mesh(MeshError::Material)
    );
    let mut m = MASS;
    m[1] = 0.;
    assert_eq!(
        err(RodMeshInput {
            masses: &m,
            ..input()
        }),
        InvalidMass(1)
    );
    m[1] = f32::NAN;
    assert_eq!(
        err(RodMeshInput {
            masses: &m,
            ..input()
        }),
        InvalidMass(1)
    );
    let mut p = P;
    p[1] = p[4];
    assert_eq!(
        err(RodMeshInput {
            positions: &p,
            ..input()
        }),
        DegenerateSegment {
            chain: 42,
            segment: 0
        }
    );
    p[1] = [1e-6, 0., 0.];
    assert_eq!(
        err(RodMeshInput {
            positions: &p,
            ..input()
        }),
        DegenerateSegment {
            chain: 42,
            segment: 0
        }
    );
    p[1] = [f32::NAN, 0., 0.];
    assert_eq!(
        err(RodMeshInput {
            positions: &p,
            ..input()
        }),
        Mesh(MeshError::Nonfinite)
    );
    assert_eq!(
        err(RodMeshInput {
            wind_drag: [0., 0., 0., -1.],
            ..input()
        }),
        Rod(rod::RodError::BadMaterial)
    );
    assert_eq!(
        err(RodMeshInput {
            wind_drag: [0., 0., f32::INFINITY, 0.],
            ..input()
        }),
        Rod(rod::RodError::NonfiniteState)
    );
    assert_eq!(P, before);
}
