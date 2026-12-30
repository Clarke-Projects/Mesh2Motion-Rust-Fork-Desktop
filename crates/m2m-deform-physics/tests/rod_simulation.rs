use m2m_deform_physics::{
    intrinsic_rod_bend::IntrinsicBendDomain,
    mesh_build::{RodChainInput, RodInitialShape, RodMeshInput, RodPinPolicy},
    simulation::{
        Config, IntrinsicRodMaterial, NativeRodSimulation, ReviewedSubstep, RodStateField,
        SimulationError,
    },
};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
};
struct Tw(thread::Thread);
impl Wake for Tw {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn block_on<F: Future>(f: F) -> F::Output {
    let w = Waker::from(Arc::new(Tw(thread::current())));
    let mut cx = Context::from_waker(&w);
    let mut f = Box::pin(f);
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}
fn read(device: &wgpu::Device, queue: &wgpu::Queue, buf: &wgpu::Buffer) -> Vec<[f32; 4]> {
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("private rod simulation positions witness"),
        size: buf.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_buffer_to_buffer(buf, 0, &stage, 0, buf.size());
    queue.submit(Some(encoder.finish()));
    let sl = stage.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::Maintain::Wait);
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    let mapping = sl.get_mapped_range();
    let out = mapping
        .as_chunks::<16>()
        .0
        .iter()
        .map(|bytes| {
            std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect();
    drop(mapping);
    stage.unmap();
    out
}
fn distance(a: [f32; 3], b: [f32; 3]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(&x, y)| (f64::from(x) - f64::from(y)).powi(2))
        .sum::<f64>()
        .sqrt()
}
fn xyz(p: [f32; 4]) -> [f32; 3] {
    [p[0], p[1], p[2]]
}
const P: [[f32; 3]; 6] = [
    [0., 0., 0.],
    [0.125, 0., 0.],
    [0.25, 0., 0.],
    [0., 1., 0.],
    [0.125, 1., 0.],
    [0.25, 1., 0.],
];
const PINS: [bool; 6] = [true, false, false, true, false, false];
const MASS: [f32; 6] = [1.; 6];
const CHAINS: [RodChainInput<'static>; 2] = [
    RodChainInput {
        chain_id: 41,
        particles: &[0, 1, 2],
        stretch_stiffness: &[100., 100.],
        bend_stiffness: &[0.1],
        layer: 0,
    },
    RodChainInput {
        chain_id: 17,
        particles: &[3, 4, 5],
        stretch_stiffness: &[100., 100.],
        bend_stiffness: &[0.1],
        layer: 1,
    },
];
fn target(y: f32) -> ReviewedSubstep {
    let mut pins = vec![[0.; 4]; 6];
    pins[0] = [0., y, 0., 1.];
    pins[3] = [0., 1., 0., 1.];
    ReviewedSubstep {
        pin_targets: pins,
        capsules: vec![],
    }
}
fn bits(rows: &[[f32; 4]]) -> Vec<[u32; 4]> {
    rows.iter().map(|r| r.map(f32::to_bits)).collect()
}

/// Closed-form zero-load straight rest + synthetic independently moving
/// kinematics. This qualifies integration/replay smoke only, not a pinned
/// upstream rod trajectory golden or curved catfish animation.
#[test]
#[ignore = "Explicit actual Vulkan device only; shared rod timestep candidate smoke and replay"]
fn native_rod_straight_rest_and_independent_anchor_replay() {
    let i = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let a = i
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("actual discrete GPU required");
    println!("Actual adapter: {:?}", a.get_info());
    let (d, q) = block_on(a.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("private integrated rod candidate"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let d = Arc::new(d);
    let q = Arc::new(q);
    let mapped = RodMeshInput {
        positions: &P,
        masses: &MASS,
        pinned: &PINS,
        chains: &CHAINS,
        cluster_size: 2,
        pin_policy: RodPinPolicy::AnchoredDynamic,
        initial_shape: RodInitialShape::StraightWhereBending,
        wind_drag: [0.; 4],
    };
    let config = Config {
        frame_dt: 1. / 60.,
        substeps: 2,
        iterations: 8,
        gravity: 0.,
        damping: 0.3,
        floor: -10.,
        edge_contact: false,
        ..Config::default()
    };
    let mut sim = NativeRodSimulation::from_rods(d.clone(), q.clone(), mapped, config).unwrap();
    assert_eq!(sim.mesh().pinned, PINS);
    assert_eq!(sim.chains()[0].chain_id, 41);
    assert_eq!(sim.chains()[1].chain_id, 17);
    let initial = read(&d, &q, sim.positions().unwrap());
    assert_eq!(bits(&initial), bits(&sim.mesh().positions));
    let mut invalid = target(0.);
    invalid.pin_targets[1] = [0., 0., 0., 1.];
    assert!(matches!(
        sim.advance_reviewed(&[invalid, target(0.)]),
        Err(SimulationError::FrameInput)
    ));
    assert!(!sim.is_poisoned());
    assert_eq!(sim.frame(), 0);
    assert_eq!(
        bits(&read(&d, &q, sim.positions().unwrap())),
        bits(&initial)
    );
    let mut frames = vec![[target(0.), target(0.)]];
    for frame in 0..8 {
        let t = (frame * 2 + 1) as f32 * 0.0025;
        frames.push([target(t), target(t + 0.0025)]);
    }
    let mut snapshots = Vec::new();
    let mut free_displacement = 0f64;
    let mut held_displacement = 0f64;
    for (i, frame) in frames.iter().enumerate() {
        sim.advance_reviewed(frame).unwrap();
        assert_eq!(sim.frame(), i as u32 + 1);
        let rows = read(&d, &q, sim.positions().unwrap());
        for (j, p) in rows.iter().enumerate() {
            assert_eq!(p[3].to_bits(), MASS[j].to_bits());
            assert!(p.iter().all(|v| v.is_finite()));
        }
        assert!(distance(xyz(rows[0]), xyz(frame[1].pin_targets[0])) <= 1e-5);
        assert!(distance(xyz(rows[3]), P[3]) <= 1e-5);
        if i == 0 {
            assert_eq!(
                bits(&rows),
                bits(&initial),
                "strict zero-residual rest must remain bit-exact"
            );

            let displacements = rows
                .iter()
                .zip(P)
                .map(|(&row, p)| distance(xyz(row), p))
                .collect::<Vec<_>>();
            println!("Actual zero-load rest rows {rows:?}, displacements {displacements:?}");
            assert!(
                displacements.iter().all(|&d| d <= 1e-5),
                "Zero-load straight rest moved"
            );
        }
        for j in [1, 2] {
            free_displacement = free_displacement.max(distance(xyz(rows[j]), P[j]));
        }
        for j in [4, 5] {
            held_displacement = held_displacement.max(distance(xyz(rows[j]), P[j]));
        }
        assert_eq!(
            &bits(&rows)[3..],
            &bits(&initial)[3..],
            "held independent chain must remain bit-exact while the other chain moves"
        );

        snapshots.push(bits(&rows));
    }
    assert!(
        free_displacement > 1e-6,
        "gradient must actually drive free branch rows"
    );
    assert!(
        held_displacement <= 1e-5,
        "independent held-out chain unexpectedly moved"
    );
    sim.reset().unwrap();
    assert_eq!(sim.frame(), 0);
    assert_eq!(
        bits(&read(&d, &q, sim.positions().unwrap())),
        bits(&initial)
    );
    for (frame, expected) in frames.iter().zip(snapshots) {
        sim.advance_reviewed(frame).unwrap();
        assert_eq!(bits(&read(&d, &q, sim.positions().unwrap())), expected);
    }
    // Actual pinned fixed-point overflow (finite reviewed coefficients,
    // moved anchor); strict pre-forward gate must refuse before submitting
    // the learner for that invalid gradient. No resulting candidate exposed.
    let extreme = [
        RodChainInput {
            stretch_stiffness: &[1e30, 1e30],
            bend_stiffness: &[1e30],
            ..CHAINS[0]
        },
        CHAINS[1],
    ];
    let mut invalid_state = NativeRodSimulation::from_rods(
        d.clone(),
        q.clone(),
        RodMeshInput {
            chains: &extreme,
            ..mapped
        },
        Config {
            frame_dt: 1. / 60.,
            substeps: 2,
            iterations: 8,
            gravity: 0.,
            damping: 0.3,
            floor: -10.,
            edge_contact: false,
            ..Config::default()
        },
    )
    .unwrap();
    let err = invalid_state
        .advance_reviewed(&[target(0.0025), target(0.0025)])
        .unwrap_err();
    assert!(
        matches!(
            err,
            SimulationError::RodState {
                iteration: Some(1),
                field: RodStateField::Gradient,
                ..
            }
        ),
        "expected actual pre-forward gradient refusal: {err:?}"
    );
    assert!(invalid_state.is_poisoned());
    assert!(matches!(
        invalid_state.positions(),
        Err(SimulationError::RodPoisoned)
    ));
    invalid_state.reset().unwrap();
    assert_eq!(
        bits(&read(&d, &q, invalid_state.positions().unwrap())),
        bits(&initial)
    );
    println!("PASS native straight rod candidate smoke/replay: nonzero free displacement {free_displacement}, held-out {held_displacement}, no source trajectory claim");
}

/// Genuine independently reviewed heldout centers (groups 4/5/7), not a
/// transformed proxy or owner model. B=1 N*m^2 and other synthetic explicit
/// test materials are qualification controls only, not measured catfish
/// tissue, swimming drag or validated real-world trajectory.
#[test]
#[ignore = "Explicit actual Vulkan strict intrinsic rod step and independent heldout TSV"]
fn native_intrinsic_reviewed_curved_rest_and_independent_anchor_replay() {
    let path =
        std::env::var("M2M_HELDOUT_INTRINSIC_CENTERS").expect("independent heldout TSV required");
    let mut groups = std::collections::BTreeMap::<u32, Vec<[f32; 3]>>::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let v = line.split('\t').collect::<Vec<_>>();
        assert_eq!(v.len(), 5);
        let id = v[0].parse().unwrap();
        let points = groups.entry(id).or_default();
        assert_eq!(v[1].parse::<usize>().unwrap(), points.len());
        points.push(std::array::from_fn(|j| {
            f64::from_bits(u64::from_str_radix(v[j + 2], 16).unwrap()) as f32
        }));
    }
    assert_eq!(groups.keys().copied().collect::<Vec<_>>(), vec![4, 5, 7]);
    assert!(groups.values().all(|points| points.len() == 9));
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter = instance
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("actual discrete Vulkan required");
    println!("Actual adapter: {:?}", adapter.get_info());
    let (d, q) = block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("private intrinsic rod timestep"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let d = Arc::new(d);
    let q = Arc::new(q);
    let points = groups.values().flatten().copied().collect::<Vec<_>>();
    let rows = (0..27u32).collect::<Vec<_>>();
    let mass = [1.; 27];
    let mut pins = [false; 27];
    for i in [0, 9, 18] {
        pins[i] = true;
    }
    let stretch = [100.; 8];
    let legacy_bend = [0.; 7];
    let chains = groups
        .keys()
        .enumerate()
        .map(|(i, &id)| RodChainInput {
            chain_id: id,
            particles: &rows[i * 9..(i + 1) * 9],
            stretch_stiffness: &stretch,
            bend_stiffness: &legacy_bend,
            layer: i as u32,
        })
        .collect::<Vec<_>>();
    let input = RodMeshInput {
        positions: &points,
        masses: &mass,
        pinned: &pins,
        chains: &chains,
        cluster_size: 2,
        pin_policy: RodPinPolicy::AnchoredDynamic,
        initial_shape: RodInitialShape::IntrinsicReviewedRest,
        wind_drag: [0.; 4],
    };
    let material = IntrinsicRodMaterial {
        flexural_rigidity_nm2: &[1.; 21],
        domain: IntrinsicBendDomain {
            minimum_segment_m: 1e-5,
            minimum_turn_sine: 1e-4,
        },
    };
    let config = Config {
        frame_dt: 1. / 60.,
        substeps: 2,
        iterations: 8,
        gravity: 0.,
        damping: 0.3,
        floor: -10.,
        edge_contact: false,
        ..Config::default()
    };
    let mut sim =
        NativeRodSimulation::from_intrinsic_rods(d.clone(), q.clone(), input, config, material)
            .unwrap();
    assert_eq!(sim.initial_shape(), RodInitialShape::IntrinsicReviewedRest);
    assert_eq!(
        sim.chains().iter().map(|c| c.chain_id).collect::<Vec<_>>(),
        vec![4, 5, 7]
    );
    let initial = read(&d, &q, sim.positions().unwrap());
    assert_eq!(bits(&initial), bits(&sim.mesh().positions));
    let targets = |offset: f32| {
        let mut t = vec![[0.; 4]; 27];
        for i in [0, 9, 18] {
            let [x, y, z] = points[i];
            t[i] = [x, y + if i == 0 { offset } else { 0. }, z, 1.];
        }
        ReviewedSubstep {
            pin_targets: t,
            capsules: vec![],
        }
    };
    let mut frames = vec![[targets(0.), targets(0.)]];
    for frame in 0..4 {
        let y = (frame * 2 + 1) as f32 * 0.00025;
        frames.push([targets(y), targets(y + 0.00025)]);
    }
    let mut snapshots = Vec::new();
    let mut active = 0f64;
    for (i, frame) in frames.iter().enumerate() {
        sim.advance_reviewed(frame).unwrap();
        assert_eq!(sim.frame(), i as u32 + 1);
        let actual = read(&d, &q, sim.positions().unwrap());
        if i == 0 {
            assert_eq!(
                bits(&actual),
                bits(&initial),
                "device-represented curved rest must remain exactly stationary"
            );
        }
        assert_eq!(
            &bits(&actual)[9..],
            &bits(&initial)[9..],
            "held independent reviewed centerlines must remain exact"
        );
        for j in [0, 9, 18] {
            assert!(distance(xyz(actual[j]), xyz(frame[1].pin_targets[j])) <= 1e-5);
        }
        for (j, p) in actual.iter().enumerate() {
            assert_eq!(p[3].to_bits(), mass[j].to_bits());
            assert!(p.iter().all(|v| v.is_finite()));
            if (1..9).contains(&j) {
                active = active.max(distance(xyz(*p), points[j]));
            }
        }
        snapshots.push(bits(&actual));
    }
    assert!(
        active > 1e-6,
        "moving reviewed anchor must actually drive at least one free particle"
    );
    sim.reset().unwrap();
    assert_eq!(sim.frame(), 0);
    assert_eq!(
        bits(&read(&d, &q, sim.positions().unwrap())),
        bits(&initial)
    );
    for (frame, expected) in frames.iter().zip(snapshots) {
        sim.advance_reviewed(frame).unwrap();
        assert_eq!(bits(&read(&d, &q, sim.positions().unwrap())), expected);
    }
    println!("PASS native explicit intrinsic reviewed curve timestep: 27 actual heldout rows, 21 bends, zero rest/held chain drift, active free displacement {active} m, deterministic replay; physical material not inferred");
}
