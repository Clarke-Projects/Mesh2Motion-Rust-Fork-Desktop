use m2m_deform_physics::{conformance::Pack, gradient::ReferenceGradient};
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
#[ignore = "Explicit real device Vulkan reference-gradient qualification"]
fn all_six_upstream_fp32_physics_gradient_goldens_on_actual_gpu() {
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
            label: Some("isolated reference physics gradient"),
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
        let solver =
            ReferenceGradient::from_pack(&device, &p).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let bytes = solver.byte_len();
        let stage = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        solver.encode(&mut encoder);
        encoder.copy_buffer_to_buffer(solver.gradient(), 0, &stage, 0, bytes);
        queue.submit(Some(encoder.finish()));
        let sl = stage.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(wgpu::Maintain::Wait);
        rx.recv().unwrap().unwrap();
        let m = sl.get_mapped_range();
        let got = m
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| f32::from_le_bytes(*p))
            .collect::<Vec<_>>();
        drop(m);
        stage.unmap();
        let expected = g.record("grad.grad").unwrap().f32s().unwrap();
        assert_eq!(got.len(), expected.len());
        let (mut delta, mut magnitude) = (0.0f32, 0.0f32);
        for (i, (a, b)) in got.iter().zip(expected).enumerate() {
            assert!(a.is_finite(), "{id} nonfinite {i}");
            if i % 4 == 3 {
                assert_eq!(*a, b, "fixed channel {id} {i}");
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
        println!("{id}: reference gradient rel_Linf={rel:e} absolute={delta:e}");
        assert!(
            rel <= 1e-5,
            "{id} exceeded exact upstream FP32 gradient tolerance {rel}"
        );
    }
}
