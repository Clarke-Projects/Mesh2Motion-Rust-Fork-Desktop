use m2m_deform_physics::{
    broadphase::{Mesh, Options},
    dat::{Capsule, Dat, DatError, Settings},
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
fn read(device: &wgpu::Device, queue: &wgpu::Queue, buf: &wgpu::Buffer) -> Vec<u32> {
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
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
    rx.recv().unwrap().unwrap();
    let m = sl.get_mapped_range();
    let result = m
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from_le_bytes(*p))
        .collect();
    drop(m);
    stage.unmap();
    result
}
fn floats(d: &wgpu::Device, q: &wgpu::Queue, b: &wgpu::Buffer) -> Vec<[f32; 4]> {
    read(d, q, b)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|r| r.map(f32::from_bits))
        .collect()
}
const REST: [[f32; 4]; 6] = [
    [0., 0., 0., 1.],
    [1., 0., 0., 1.],
    [0., 1., 0., 1.],
    [0., 0., 0.05, 0.],
    [1., 0., 0.05, 0.],
    [0., 1., 0.05, 0.],
];
const FACES: [[u32; 4]; 2] = [[0, 1, 2, 0], [3, 4, 5, 0]];
const EDGES: [[u32; 2]; 6] = [[0, 1], [0, 2], [1, 2], [3, 4], [3, 5], [4, 5]];
const ROWS: [u32; 7] = [0, 2, 4, 6, 8, 10, 12];
const NEIGHBORS: [u32; 12] = [1, 2, 0, 2, 0, 1, 4, 5, 3, 5, 3, 4];
fn mesh() -> Mesh<'static> {
    Mesh {
        rest: &REST,
        faces: &FACES,
        edges: &EDGES,
        rows: &ROWS,
        neighbors: &NEIGHBORS,
    }
}
fn opt() -> Options {
    Options {
        radius: 0.2,
        exclude_one_ring: true,
        vt_capacity: 64,
        ee_capacity: 64,
    }
}
fn settings() -> Settings<'static> {
    Settings {
        dt: 0.02,
        floor: -10.,
        sphere: [0.; 4],
        capsules: &[],
    }
}
#[test]
#[ignore = "Explicit real device coupled broadphase and DAT acceptance"]
fn actual_dat_truncates_crossing_retains_accepted_update_and_commits_velocity() {
    let i = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let a = i
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (d, q) = block_on(a.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated native planar DAT"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let run = |f: &dyn Fn(&mut wgpu::CommandEncoder)| {
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        f(&mut enc);
        q.submit(Some(enc.finish()));
    };
    let dat = Dat::new(&d, &q, &mesh(), opt(), settings()).unwrap();
    assert!(matches!(
        Dat::new(
            &d,
            &q,
            &mesh(),
            opt(),
            Settings {
                dt: 0.,
                ..settings()
            }
        ),
        Err(DatError::Parameters)
    ));
    assert_eq!(dat.set_proposal(&q, &[[0.; 4]; 2]), Err(DatError::Shape));
    let mut delta = [[0.; 4]; 6];
    for v in &mut delta[3..] {
        v[2] = -0.1;
    }
    dat.set_proposal(&q, &delta).unwrap();
    run(&|e| dat.encode_prediction(e));
    let after = floats(&d, &q, dat.candidate());
    assert_eq!(&after[..3], &REST[..3]);
    for p in &after[3..] {
        assert!(p[2] > 0. && p[2] < 0.05, "crossing prediction {p:?}");
    }
    assert!(read(&d, &q, dat.fractions())[..6]
        .iter()
        .any(|&v| f32::from_bits(v) < 1.));
    assert_eq!(&floats(&d, &q, dat.positions()), &REST);
    println!(
        "Actual moving triangle positive gap after prediction: {:?}",
        after[3][2]
    );

    // A real optimization accept keeps its actual delta, not the requested
    // displacement, feeds the supplied raw gradient and commits next scale.
    let grad = [[1., 2., 3., 4.]; 6];
    let scales = [[0.1, 0., 0., 0.], [0.2, 0., 0., 0.]];
    dat.set_optimizer_witness(&q, &grad, scales).unwrap();
    let mut next = [[0.; 4]; 6];
    for v in &mut next[3..] {
        v[0] = 0.005;
        v[2] = -0.1;
    }
    dat.set_proposal(&q, &next).unwrap();
    run(&|e| dat.encode_accept(e, true));
    let accepted = floats(&d, &q, dat.candidate());
    let last = floats(&d, &q, dat.last_update());
    assert_eq!(&accepted[..3], &REST[..3]);
    assert!(accepted[3..].iter().all(|v| v[2] > 0.));
    assert_eq!(floats(&d, &q, dat.last_gradient()), grad);
    assert_eq!(floats(&d, &q, dat.scales()), [scales[1], scales[1]]);
    for i in 0..6 {
        for k in 0..3 {
            assert!((last[i][k] - (accepted[i][k] - after[i][k])).abs() < 1e-6);
        }
    }
    assert!(last[3][2].abs() < 0.1);
    run(&|e| dat.encode_finish(e));
    assert_eq!(floats(&d, &q, dat.positions()), accepted);
    let vel = floats(&d, &q, dat.velocity());
    for i in 0..6 {
        for k in 0..3 {
            assert!((vel[i][k] - (accepted[i][k] - REST[i][k]) / settings().dt).abs() < 2e-6);
        }
    }
    println!("PASS prediction + pair truncation + accept + gradient history + committed velocity; gap {}",accepted[3][2]);

    // Actual overflow from broadphase prevents omitted-pair vertices moving.
    let b = Dat::new(
        &d,
        &q,
        &mesh(),
        Options {
            vt_capacity: 2,
            ee_capacity: 4,
            ..opt()
        },
        settings(),
    )
    .unwrap();
    b.set_proposal(&q, &delta).unwrap();
    run(&|e| b.encode_prediction(e));
    assert_eq!(floats(&d, &q, b.candidate()), REST);
    assert!(read(&d, &q, b.pairs().snapshot())
        .as_chunks::<4>()
        .0
        .iter()
        .all(|r| r[3] == 1));
    println!("PASS actual dropped-pair blocked vertices held through DAT");

    // Analytic colliders, no faces or EE, no optimizer assumptions.
    let verts = [[0., 0.04, 0., 0.], [0.13, 0.2, 0., 0.], [0.13, 0.5, 0., 0.]];
    let empty = Mesh {
        rest: &verts,
        faces: &[],
        edges: &[],
        rows: &[0, 0, 0, 0],
        neighbors: &[],
    };
    let capsules = [Capsule {
        start: [0., 0.4, 0.],
        end: [0., 0.6, 0.],
        radius: 0.1,
    }];
    let b = Dat::new(
        &d,
        &q,
        &empty,
        Options {
            radius: 0.5,
            ee_capacity: 0,
            ..opt()
        },
        Settings {
            floor: 0.,
            sphere: [0., 0.2, 0., 0.1],
            capsules: &capsules,
            ..settings()
        },
    )
    .unwrap();
    b.set_proposal(
        &q,
        &[
            [0., -0.09, 0., 0.],
            [-0.09, 0., 0., 0.],
            [-0.09, 0., 0., 0.],
        ],
    )
    .unwrap();
    run(&|e| b.encode_prediction(e));
    let p = floats(&d, &q, b.candidate());
    assert!(p[0][1].abs() < 1e-6);
    assert!((p[1][0] - 0.1).abs() < 1e-6);
    assert!((p[2][0] - 0.1).abs() < 1e-6);
    println!("PASS actual floor/sphere/capsule prediction projection");
}
#[test]
#[ignore = "Explicit real-device prepare + prediction + finish"]
fn actual_prepare_pins_and_ballistic_motion_share_dat_buffers() {
    use m2m_deform_physics::prepare::{Dynamics, PreparedDynamics};
    let i = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let a = i
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (d, q) = block_on(a.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated native prediction"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    // Different mass and layer IDs from the pin flags, to detect conflation.
    let rest = [[0., 1., 0., 3.], [1., 2., 0., 4.], [2., 0.002, 0., 8.]];
    let initial = [[0., 1., 0., 7.], [1., 2., 0., 2.], [2., 0.002, 0., 0.5]];
    let velocity = [[0., 0., 0.], [0.2, 0.3, -0.1], [0., -0.1, 0.]];
    let pins = [true, false, false];
    let mesh = Mesh {
        rest: &rest,
        faces: &[],
        edges: &[],
        rows: &[0, 0, 0, 0],
        neighbors: &[],
    };
    let settings = Settings {
        dt: 0.02,
        floor: 0.,
        sphere: [0.; 4],
        capsules: &[],
    };
    let state = Dynamics {
        positions: &initial,
        velocity: &velocity,
        pinned: &pins,
        gravity: 9.81,
        damping: 0.25,
    };
    let b = PreparedDynamics::new(
        &d,
        &q,
        &mesh,
        Options {
            radius: 1.,
            ee_capacity: 0,
            ..opt()
        },
        settings,
        state,
    )
    .unwrap();
    let wrong = [[0., 0., 0., 0.], [0., 0., 0., 1.], [0., 0., 0., 0.]];
    assert_eq!(b.set_pins(&q, &wrong), Err(DatError::Parameters));
    let targets = [[0.03, 1.01, 0., 1.], [0.; 4], [0.; 4]];
    b.set_pins(&q, &targets).unwrap();
    let run = |f: &dyn Fn(&mut wgpu::CommandEncoder)| {
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        f(&mut enc);
        q.submit(Some(enc.finish()));
    };
    run(&|e| b.encode_prediction(e));
    let accepted = floats(&d, &q, b.dat().candidate());
    let inertia = floats(&d, &q, b.inertia());
    let damp = (-state.damping * settings.dt).exp();
    let mut expected = initial;
    expected[0][..3].copy_from_slice(&targets[0][..3]);
    for i in 1..3 {
        for k in 0..3 {
            let y = initial[i][k] + settings.dt * damp * velocity[i][k];
            assert!((inertia[i][k] - y).abs() < 2e-6);
            expected[i][k] = if k == 1 {
                (y - state.gravity * settings.dt * settings.dt).max(0.)
            } else {
                y
            };
        }
    }
    for i in 0..3 {
        assert_eq!(inertia[i][3], initial[i][3]);
        assert_eq!(accepted[i][3], if pins[i] { 1. } else { 0. });
        for k in 0..3 {
            assert!((accepted[i][k] - expected[i][k]).abs() < 2e-6, "{i} {k}");
        }
    }
    assert_eq!(&inertia[0][..3], &targets[0][..3]);
    run(&|e| b.dat().encode_finish(e));
    let pos = floats(&d, &q, b.dat().positions());
    let vel = floats(&d, &q, b.dat().velocity());
    for i in 0..3 {
        assert_eq!(pos[i][3], initial[i][3]);
        assert_eq!(vel[i][3], if pins[i] { 1. } else { 0. });
        for k in 0..3 {
            assert!((vel[i][k] - (accepted[i][k] - initial[i][k]) / settings.dt).abs() < 2e-6);
        }
    }
    println!("PASS actual prepare: source mass preserved, pin target, damping, gravity, floor and committed kinematic velocity");
    // A second prediction actually starts from the committed state.
    run(&|e| b.encode_prediction(e));
    let second = floats(&d, &q, b.dat().candidate());
    assert_eq!(&second[0][..3], &targets[0][..3]);
    run(&|e| b.dat().encode_finish(e));
    assert_eq!(&floats(&d, &q, b.dat().velocity())[0][..3], &[0.; 3]);
    println!("PASS second native substep uses committed state and stationary pin velocity");
}
