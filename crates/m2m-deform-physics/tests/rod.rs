use m2m_deform_physics::{
    rod::{self, Bend, RodError, RodGradient, RodInput, Segment},
    PINNED_FP32_WEIGHTS,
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
const POS: [[f32; 4]; 3] = [[0., 0., 0., 0.], [1.2, 0., 0., 0.], [1.2, 1., 0., 0.]];
const VEL: [[f32; 4]; 3] = [[0.; 4]; 3];
const SEG: [Segment; 2] = [
    Segment {
        nodes: [0, 1],
        rest_length: 1.,
        stiffness: 2.,
    },
    Segment {
        nodes: [1, 2],
        rest_length: 1.,
        stiffness: 2.,
    },
];
const BEND: [Bend; 1] = [Bend {
    nodes: [0, 1, 2],
    stiffness: 3.,
    rest_lengths: [1., 1.],
}];
fn fixture() -> RodInput<'static> {
    RodInput {
        positions: &POS,
        velocities: &VEL,
        segments: &SEG,
        bends: &BEND,
        wind_drag: [0.; 4],
    }
}
#[test]
fn rejects_bad_inputs_and_fixed_point_flags() {
    assert_eq!(PINNED_FP32_WEIGHTS.len(), 13_384 * 4);
    let mut bad = fixture();
    bad.segments = &[Segment {
        nodes: [0, 5],
        rest_length: 1.,
        stiffness: 1.,
    }];
    assert_eq!(rod::validate(&bad), Err(RodError::BadNode));
    let mut bad = fixture();
    bad.bends = &[Bend {
        nodes: [0, 0, 1],
        stiffness: 1.,
        rest_lengths: [1., 1.],
    }];
    assert_eq!(rod::validate(&bad), Err(RodError::BadNode));
    let mut bad = fixture();
    bad.wind_drag = [0., 0., 0., -1.];
    assert_eq!(rod::validate(&bad), Err(RodError::BadMaterial));
    let mut bad = fixture();
    bad.positions = &[[f32::NAN, 0., 0., 0.]; 3];
    assert_eq!(rod::validate(&bad), Err(RodError::NonfiniteState));
    let mut bytes = [0u8; 32];
    bytes[12] = 1;
    assert_eq!(rod::decode_gradient(&bytes), Err(RodError::NonfiniteState));
    assert_eq!(rod::decode_gradient(&[0; 31]), Err(RodError::BadInventory));
}
fn witness(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rod: &RodGradient,
    adds: usize,
) -> Vec<[f64; 3]> {
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("isolated diagnostic"),
        size: rod.byte_len(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    rod.encode_clear(&mut encoder);
    for _ in 0..adds {
        rod.encode_add(&mut encoder);
    }
    encoder.copy_buffer_to_buffer(rod.gradient_buffer(), 0, &output, 0, rod.byte_len());
    queue.submit(Some(encoder.finish()));
    let sl = output.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::Maintain::Wait);
    rx.recv().unwrap().unwrap();
    let mapped = sl.get_mapped_range();
    let result = rod::decode_gradient(&mapped).unwrap();
    drop(mapped);
    output.unmap();
    result
}
#[test]
#[ignore = "Explicit real hardware Vulkan audit, no software fallback"]
fn real_gpu_rod_gradient_force_balance_additivity_and_reset() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter = instance
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("actual discrete GPU required");
    let (device, queue) = block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("private rod test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    println!("Actual adapter: {:?}", adapter.get_info());
    let rod = RodGradient::new(&device, &fixture()).unwrap();
    // Independent analytic stretch and curvature energy, not copied from shader.
    let analytic = [[-4., 3., 0.], [7.6, -6., 0.], [-3.6, 3., 0.]];
    let first = witness(&device, &queue, &rod, 1);
    let two = witness(&device, &queue, &rod, 2);
    for (i, row) in first.iter().enumerate() {
        for j in 0..3 {
            assert!((row[j] - analytic[i][j]).abs() < 2e-6);
            assert!((two[i][j] - 2. * row[j]).abs() < 2e-8);
        }
    }
    let balance: [f64; 3] = std::array::from_fn(|j| first.iter().map(|r| r[j]).sum());
    assert!(balance.iter().all(|v| v.abs() < 2e-6));
    let straight = [[0., 0., 0., 0.], [1., 0., 0., 0.], [2., 0., 0., 0.]];
    rod.update_state(&queue, &straight, &VEL).unwrap();
    assert!(witness(&device, &queue, &rod, 1)
        .iter()
        .flatten()
        .all(|v| v.abs() < 1e-8));
    // Previous state remains available after a rejected update; nothing is
    // written to either GPU buffer until validation succeeds.
    assert_eq!(
        rod.update_state(&queue, &POS, &[[f32::NAN, 0., 0., 0.]; 3]),
        Err(RodError::NonfiniteState)
    );
    assert!(witness(&device, &queue, &rod, 1)
        .iter()
        .flatten()
        .all(|v| v.abs() < 1e-8));
    println!("PASS physical gradient, exact additive accumulation, straight rest reset and invalid update rejection: {first:?}");
}
