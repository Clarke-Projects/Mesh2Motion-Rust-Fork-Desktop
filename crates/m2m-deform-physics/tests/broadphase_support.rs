use m2m_deform_physics::broadphase_support::{
    ScanPlan, SupportError, SupportPipelines, STATE_KEPT, STATE_OVERFLOWS, STATE_WORDS,
};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
};
use wgpu::util::DeviceExt;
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
fn bytes(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}
#[test]
fn rejects_overlap_and_out_of_bound_scan_ranges() {
    let p = ScanPlan {
        count: 2049,
        source: 0,
        destination: 2049,
    };
    assert_eq!(p.workgroups(4098, 3, 65535), Ok(3));
    assert_eq!(p.workgroups(4098, 2, 65535), Err(SupportError::Limit));
    assert_eq!(p.workgroups(4097, 3, 65535), Err(SupportError::Extent));
    assert_eq!(
        ScanPlan {
            destination: 100,
            ..p
        }
        .workgroups(4098, 3, 65535),
        Err(SupportError::Overlap)
    );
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
#[test]
#[ignore = "Explicit real device Vulkan scan and overflow support qualification"]
fn native_scan_multiblock_and_indirect_overflow_sizing() {
    let inst = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter = inst
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (d, q) = block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated broadphase support"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let p = SupportPipelines::new(&d);
    let storage =
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
    let make = |data: &[u32], usage| {
        d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &bytes(data),
            usage,
        })
    };
    let bind = |pipe: &wgpu::ComputePipeline, pairs: &[(u32, &wgpu::Buffer)]| {
        let entries = pairs
            .iter()
            .map(|&(binding, b)| wgpu::BindGroupEntry {
                binding,
                resource: b.as_entire_binding(),
            })
            .collect::<Vec<_>>();
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &entries,
        })
    };
    let scan = ScanPlan {
        count: 2049,
        source: 0,
        destination: 2049,
    };
    let n = scan.count as usize;
    let input = (0..n).map(|i| (i % 5) as u32).collect::<Vec<_>>();
    let mut data = input.clone();
    data.resize(n * 2, 0);
    let data = make(&data, storage);
    let block = make(&[0; 4], storage);
    let uniform = make(&scan.words(), wgpu::BufferUsages::UNIFORM);
    let scan_bg = bind(&p.scan_blocks, &[(0, &uniform), (1, &data), (2, &block)]);
    let add_bg = bind(&p.scan_add, &[(0, &uniform), (1, &data), (2, &block)]);
    let mut encoder = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&p.scan_blocks);
        pass.set_bind_group(0, &scan_bg, &[]);
        pass.dispatch_workgroups(3, 1, 1);
        pass.set_pipeline(&p.scan_add);
        pass.set_bind_group(0, &add_bg, &[]);
        pass.dispatch_workgroups(3, 1, 1);
    }
    q.submit(Some(encoder.finish()));
    let actual = read(&d, &q, &data);
    assert_eq!(&actual[..n], input.as_slice());
    let expected = input
        .iter()
        .scan(0, |s, v| {
            let a = *s;
            *s += v;
            Some(a)
        })
        .collect::<Vec<_>>();
    assert_eq!(&actual[n..], expected.as_slice());
    println!("PASS 2049-entry GPU exclusive scan over 3 blocks; source unchanged");
    let state = 2048usize;
    let mut table = vec![0; state + STATE_WORDS as usize];
    table[state + 3] = 1;
    let vt_table = make(&table, storage);
    let ee_table = make(&table, storage);
    let counts = make(&[17, 10, 0, 0], storage);
    let check_uniform = make(
        &[4, 3, 1025, 129, state as u32, 1, 0, 0],
        wgpu::BufferUsages::UNIFORM,
    );
    let rebuild = make(&[0; 24], storage | wgpu::BufferUsages::INDIRECT);
    let indirect = make(&[0; 8], storage | wgpu::BufferUsages::INDIRECT);
    let check = bind(
        &p.check,
        &[
            (3, &check_uniform),
            (4, &counts),
            (5, &vt_table),
            (6, &ee_table),
            (7, &rebuild),
        ],
    );
    let build = bind(
        &p.build_indirect,
        &[
            (3, &check_uniform),
            (4, &counts),
            (5, &vt_table),
            (6, &ee_table),
            (7, &indirect),
        ],
    );
    let run = |pipe: &wgpu::ComputePipeline, bg: &wgpu::BindGroup| {
        let mut cmd = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = cmd.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bg, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        q.submit(Some(cmd.finish()));
    };
    run(&p.check, &check);
    assert_eq!(
        read(&d, &q, &rebuild),
        [2, 1, 1, 0, 2, 1, 1, 0, 17, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 0, 3, 1, 1, 0]
    );
    assert_eq!(read(&d, &q, &vt_table)[state + STATE_OVERFLOWS], 1);
    assert_eq!(read(&d, &q, &ee_table)[state + STATE_OVERFLOWS], 1);
    // Inject the known kept count as if the separate pair rebuild completed.
    // This tests the real support kernel, not whether pair search found pairs.
    q.write_buffer(&vt_table, ((state + STATE_KEPT) * 4) as u64, &bytes(&[4]));
    q.write_buffer(&ee_table, ((state + STATE_KEPT) * 4) as u64, &bytes(&[3]));
    run(&p.build_indirect, &build);
    assert_eq!(&read(&d, &q, &counts)[..2], &[4, 3]);
    assert_eq!(read(&d, &q, &indirect), [1, 1, 1, 0, 1, 1, 1, 0]);
    println!("PASS real overflow check, deterministic rebuild dispatch args, bounded kept-pair indirect sizes");
}
