use m2m_deform_physics::{
    intrinsic_rod_bend::{IntrinsicBendDomain, IntrinsicRestBend},
    intrinsic_rod_scatter::{IntrinsicRodScatter, IntrinsicScatterError},
    rod::{decode_gradient, Bend, RodInput, Segment},
};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
};
use wgpu::util::DeviceExt;
type Points = [[f32; 4]; 3];
const DOMAIN: IntrinsicBendDomain = IntrinsicBendDomain {
    minimum_segment_m: 1e-5,
    minimum_turn_sine: 1e-4,
};
struct ThreadWake(thread::Thread);
impl Wake for ThreadWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn block_on<F: Future>(f: F) -> F::Output {
    let w = Waker::from(Arc::new(ThreadWake(thread::current())));
    let mut cx = Context::from_waker(&w);
    let mut f = Box::pin(f);
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}
fn device() -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter = instance
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("actual discrete Vulkan GPU");
    println!("Actual adapter: {:?}", adapter.get_info());
    block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("intrinsic derivative witness"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap()
}
fn xyz(p: Points) -> [[f64; 3]; 3] {
    p.map(|v| [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])])
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn len(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}
fn lengths(p: [[f64; 3]; 3]) -> [f64; 2] {
    [len(sub(p[1], p[0])), len(sub(p[2], p[1]))]
}
fn angle(p: [[f64; 3]; 3]) -> f64 {
    let a = sub(p[1], p[0]);
    let b = sub(p[2], p[1]);
    (dot(a, b) / (len(a) * len(b))).clamp(-1., 1.).acos()
}
fn fd(rest: Points, candidate: Points, b: f64) -> [[f64; 3]; 3] {
    // Independent scalar energy via acos dot, not the shader or Rust gradient.
    let r = xyz(rest);
    let c = xyz(candidate);
    let [l0, l1] = lengths(r);
    let k = b / (0.5 * (l0 + l1));
    let theta0 = angle(r);
    let e = |p| 0.5 * k * (angle(p) - theta0).powi(2);
    let h = lengths(c).into_iter().fold(f64::INFINITY, f64::min) * 1e-6;
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let mut a = c;
            let mut z = c;
            a[i][j] += h;
            z[i][j] -= h;
            (e(a) - e(z)) / (2. * h)
        })
    })
}
fn init(device: &wgpu::Device, p: Points) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &p
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>(),
        usage: wgpu::BufferUsages::STORAGE,
    })
}
fn run(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rest: Points,
    current: Points,
    b: f64,
    segments: bool,
) -> Result<Vec<[f64; 3]>, IntrinsicScatterError> {
    let vel = [[0.; 4]; 3];
    let [l0, l1] = lengths(xyz(rest)).map(|l| l as f32);
    let ss = [
        Segment {
            nodes: [0, 1],
            rest_length: l0,
            stiffness: 2.,
        },
        Segment {
            nodes: [1, 2],
            rest_length: l1,
            stiffness: 2.,
        },
    ];
    // Deliberately nonzero original bend coefficient; retaining the pinned
    // bend scatter would be immediately visible at unchanged curved rest.
    let bends = [Bend {
        nodes: [0, 1, 2],
        stiffness: 7.,
        rest_lengths: [l0, l1],
    }];
    let input = RodInput {
        positions: &rest,
        velocities: &vel,
        segments: if segments { &ss } else { &[] },
        bends: &bends,
        wind_drag: [0.; 4],
    };
    let candidate = init(device, current);
    let velocity = init(device, vel);
    let acc = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 96,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 96,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let scatter = IntrinsicRodScatter::bind_qualification(
        device,
        &input,
        &[b],
        DOMAIN,
        &candidate,
        &velocity,
        &acc,
    )?;
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.clear_buffer(&acc, 0, None);
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        scatter.encode_qualification(&mut pass);
    }
    enc.copy_buffer_to_buffer(&acc, 0, &stage, 0, 96);
    queue.submit(Some(enc.finish()));
    let sl = stage.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::Maintain::Wait);
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    let m = sl.get_mapped_range();
    let result = decode_gradient(&m).map_err(IntrinsicScatterError::Rod);
    drop(m);
    stage.unmap();
    result
}
fn check(device: &wgpu::Device, queue: &wgpu::Queue, rest: Points, current: Points, b: f64) {
    let oracle = fd(rest, current, b);
    let analytic = IntrinsicRestBend::from_reviewed_rest(xyz(rest), b, DOMAIN)
        .unwrap()
        .evaluate(xyz(current))
        .unwrap();
    let actual = run(device, queue, rest, current, b, false).unwrap();
    // A priori dimensionful error scale: FP32 arithmetic conditioning in
    // the normalized edge/binormal and finite difference truncation. No
    // fitted material parameter or measured GPU error used as threshold.
    let min_l = lengths(xyz(current))
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    let min_s = angle(xyz(current))
        .sin()
        .abs()
        .min(angle(xyz(rest)).sin().abs())
        .max(DOMAIN.minimum_turn_sine);
    let scale = b / (lengths(xyz(rest)).into_iter().sum::<f64>() * 0.5) / min_l;
    let tol = 128. * f64::from(f32::EPSILON) * scale / min_s + 2. / 4294967296.;
    for i in 0..3 {
        for j in 0..3 {
            assert!(
                (oracle[i][j] - analytic.gradient_n[i][j]).abs() <= 1e-7 * scale / min_s,
                "independent f64 FD disagreement"
            );
            assert!(
                (actual[i][j] - oracle[i][j]).abs() <= tol,
                "GPU FD mismatch: actual={} oracle={} tolerance={tol}",
                actual[i][j],
                oracle[i][j]
            );
        }
    }
    let r = run(device, queue, rest, rest, b, false).unwrap();
    assert_eq!(r, vec![[0.; 3]; 3], "exact unchanged FP32 natural rest");
    let transform = |p: Points| p.map(|[x, y, z, w]| [-z + 0.125, y - 0.25, x + 0.5, w]);
    let rr = transform(rest);
    let cc = transform(current);
    let g = run(device, queue, rr, cc, b, false).unwrap();
    let transformed = fd(rr, cc, b);
    for i in 0..3 {
        for j in 0..3 {
            assert!(
                (g[i][j] - transformed[i][j]).abs() <= tol * 2.,
                "transformed GPU FD mismatch"
            );
        }
    }
    let rotated = actual
        .iter()
        .map(|[x, y, z]| [-z, *y, *x])
        .collect::<Vec<_>>();
    // FP32 representability of translated coordinates matters too; compare
    // covariance against exact FD for the actually uploaded coordinates.
    for i in 0..3 {
        for j in 0..3 {
            assert!(
                (g[i][j] - rotated[i][j]).abs()
                    <= 2. * tol
                        + (transformed[i][j] - [-oracle[i][2], oracle[i][1], oracle[i][0]][j])
                            .abs(),
                "rigid-motion covariance"
            );
        }
    }
}
#[test]
#[ignore = "Explicit actual Vulkan qualification; no optimizer or software fallback"]
fn intrinsic_gpu_fd_rest_covariance_and_poison() {
    let (device, queue) = device();
    let rest = [[0., 0., 0., 0.], [1., 0., 0., 0.], [1., 1., 0., 0.]];
    let current = [[0., 0., 0., 0.], [1., 0.1, 0., 0.], [1.2, 0.8, 0.25, 0.]];
    check(&device, &queue, rest, current, 1.);
    assert_eq!(
        run(&device, &queue, rest, rest, 1., true).unwrap(),
        vec![[0.; 3]; 3],
        "alternate bend must not double-count pinned bending"
    );
    let straight = [[0., 0., 0., 0.], [1., 0., 0., 0.], [2., 0., 0., 0.]];
    assert!(matches!(
        run(&device, &queue, rest, straight, 1., false),
        Err(IntrinsicScatterError::Rod(_))
    ));
    assert!(matches!(
        run(&device, &queue, rest, current, 1e12, false),
        Err(IntrinsicScatterError::Rod(_))
    ));
    let mut bad = current;
    bad[1][0] = f32::NAN;
    assert!(matches!(
        run(&device, &queue, rest, bad, 1., false),
        Err(IntrinsicScatterError::Rod(_))
    ));
    assert_eq!(
        run(&device, &queue, straight, straight, 1., false).unwrap(),
        vec![[0.; 3]; 3]
    );
}
#[test]
#[ignore = "Explicit actual Vulkan + independent heldout TSV path; no optimizer"]
fn intrinsic_gpu_all_heldout_centerline_triplets() {
    let path = std::env::var("M2M_HELDOUT_INTRINSIC_CENTERS")
        .expect("independent heldout TSV must be supplied");
    let mut groups = std::collections::BTreeMap::<u32, Vec<[f32; 4]>>::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let v = line.split('\t').collect::<Vec<_>>();
        assert_eq!(v.len(), 5);
        let id = v[0].parse().unwrap();
        let points = groups.entry(id).or_default();
        assert_eq!(v[1].parse::<usize>().unwrap(), points.len());
        let p = std::array::from_fn(|j| {
            if j == 3 {
                0.
            } else {
                f64::from_bits(u64::from_str_radix(v[j + 2], 16).unwrap()) as f32
            }
        });
        points.push(p);
    }
    assert_eq!(groups.keys().copied().collect::<Vec<_>>(), vec![4, 5, 7]);
    let (device, queue) = device();
    let mut count = 0;
    for points in groups.values() {
        assert_eq!(points.len(), 9);
        for triplet in points.windows(3) {
            let rest: Points = triplet.try_into().unwrap();
            let mut current = rest;
            let len = lengths(xyz(rest)).into_iter().fold(f64::INFINITY, f64::min);
            current[1][0] += (0.01 * len) as f32;
            check(&device, &queue, rest, current, 1.);
            count += 1;
        }
    }
    assert_eq!(count, 21);
}
