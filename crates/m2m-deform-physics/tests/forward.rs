use m2m_deform_physics::{
    conformance::Pack,
    forward::{validate, ForwardError, Hierarchy, NedoForward},
};
use std::{
    future::Future,
    path::Path,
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
#[test]
fn rejects_inconsistent_cluster_sizes_or_neighbors() {
    let h = Hierarchy {
        vertex_count: 2,
        csr_rows: &[0, 1, 2],
        csr_neighbors: &[1, 0],
        cluster_id: &[0, 0],
        cluster_inv_size: &[0.5],
        coarse_rows: &[0, 0],
        coarse_neighbors: &[],
        super_id: &[0],
        super_inv_size: &[1.],
        super_rows: &[0, 0],
        super_neighbors: &[],
    };
    assert_eq!(validate(&h), Ok(()));
    let bad = Hierarchy {
        csr_neighbors: &[2, 0],
        ..h
    };
    assert_eq!(validate(&bad), Err(ForwardError::Graph));
    let bad = Hierarchy {
        cluster_inv_size: &[0.9],
        ..bad
    };
    assert_eq!(validate(&bad), Err(ForwardError::Graph));
}
fn read(device: &wgpu::Device, queue: &wgpu::Queue, f: &NedoForward) -> (Vec<f32>, Vec<f32>) {
    let bytes = f.update_bytes();
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes + 32,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    f.encode(&mut encoder);
    encoder.copy_buffer_to_buffer(f.update_buffer(), 0, &stage, 0, bytes);
    encoder.copy_buffer_to_buffer(f.log_scale_buffer(), 0, &stage, bytes, 32);
    queue.submit(Some(encoder.finish()));
    let sl = stage.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::Maintain::Wait);
    rx.recv().unwrap().unwrap();
    let m = sl.get_mapped_range();
    let floats = m
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f32::from_le_bytes(*p))
        .collect::<Vec<_>>();
    drop(m);
    stage.unmap();
    let n = bytes as usize / 4;
    (floats[..n].to_vec(), floats[n + 4..n + 7].to_vec())
}
#[test]
#[ignore = "Explicit real device Vulkan neural forward qualification"]
fn all_six_upstream_fp32_forward_goldens_on_actual_gpu() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter = instance
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (device, queue) = block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated neural conformance"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    println!("Actual adapter: {:?}", adapter.get_info());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo");
    for id in [
        "cloth_hang",
        "cloth_sphere",
        "jelly_tet",
        "cloth_capsule",
        "cloth_pin_drag",
        "cloth_two_layer",
    ] {
        let b = std::fs::read(root.join("packs").join(format!("{id}.tnpk"))).unwrap();
        let g = std::fs::read(root.join("goldens").join(format!("{id}.tnpk"))).unwrap();
        let p = Pack::decode(&b).unwrap();
        let g = Pack::decode(&g).unwrap();
        let u = |name: &str| p.record(name).unwrap().u32s().unwrap();
        let f = |name: &str| p.record(name).unwrap().f32s().unwrap();
        let h = Hierarchy {
            vertex_count: f("m.positions").len() / 4,
            csr_rows: &u("m.csr_row_ptr"),
            csr_neighbors: &u("m.csr_neighbors"),
            cluster_id: &u("m.cluster_id"),
            cluster_inv_size: &f("m.cluster_inv_size"),
            coarse_rows: &u("m.coarse_row_ptr"),
            coarse_neighbors: &u("m.coarse_neighbors"),
            super_id: &u("m.super_id"),
            super_inv_size: &f("m.super_inv_size"),
            super_rows: &u("m.super_row_ptr"),
            super_neighbors: &u("m.super_neighbors"),
        };
        let solver = NedoForward::new(&device, &h).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        for (input, output, limit) in [("k", "fwd", 3e-5), ("k2", "fwd2", 1.5e-4)] {
            let ls = f(&format!("{input}.log_scale_in"));
            solver
                .write_inputs(
                    &queue,
                    &f(&format!("{input}.grad_in")),
                    &f(&format!("{input}.last_grad")),
                    &f(&format!("{input}.last_update")),
                    ls.try_into().unwrap(),
                )
                .unwrap();
            let (got, sc) = read(&device, &queue, &solver);
            let want = g
                .record(&format!("{output}.update"))
                .unwrap()
                .f32s()
                .unwrap();
            let log = g
                .record(&format!("{output}.log_scale"))
                .unwrap()
                .f32s()
                .unwrap();
            assert_eq!(got.len(), want.len());
            let (mut delta, mut magnitude) = (0.0f32, 0.0f32);
            for (i, (a, b)) in got.iter().zip(want).enumerate() {
                assert!(a.is_finite());
                if i % 4 == 3 {
                    assert_eq!(*a, b, "weight/fixed channel {id} {input} {i}");
                } else {
                    delta = delta.max((a - b).abs());
                    magnitude = magnitude.max(b.abs());
                }
            }
            let rel = if magnitude > 0. {
                delta / magnitude
            } else {
                delta
            };
            let scale = sc
                .iter()
                .zip(log)
                .map(|(x, y)| (x - y).abs())
                .fold(0., f32::max);
            println!("{id} {input}: rel_Linf={rel:e} log_scale_abs={scale:e}");
            assert!(
                rel <= limit && scale <= 1e-4,
                "{id} {input} exceeded exact upstream FP32 tolerances {rel} {scale}"
            );
        }
    }
}
