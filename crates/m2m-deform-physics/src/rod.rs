//! Own the exact upstream rod data layout, checked Rust host admission and
//! ordered GPU gradient dispatch. The accumulator is additive: the complete
//! solver will clear once per iteration and sum elastic/contact/rod terms.
use wgpu::util::DeviceExt;

const SHADER: &str = include_str!("../third_party/tiny_nedo/shaders/rod_grad.wgsl");
const MAX_VERTICES: usize = 262_144;
const MAX_CONSTRAINTS: usize = 524_288;
#[derive(Clone, Copy, Debug)]
pub struct Segment {
    pub nodes: [u32; 2],
    pub rest_length: f32,
    pub stiffness: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Bend {
    pub nodes: [u32; 3],
    pub stiffness: f32,
    pub rest_lengths: [f32; 2],
}
pub struct RodInput<'a> {
    pub positions: &'a [[f32; 4]],
    pub velocities: &'a [[f32; 4]],
    pub segments: &'a [Segment],
    pub bends: &'a [Bend],
    /// Wind or fluid velocity xyz and drag coefficient w.
    pub wind_drag: [f32; 4],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RodError {
    BadInventory,
    BadNode,
    BadMaterial,
    NonfiniteState,
    DeviceLimit,
}
fn ubytes(v: impl IntoIterator<Item = u32>) -> Vec<u8> {
    v.into_iter().flat_map(u32::to_le_bytes).collect()
}
fn fbytes(v: impl IntoIterator<Item = f32>) -> Vec<u8> {
    v.into_iter().flat_map(f32::to_le_bytes).collect()
}
fn distinct(v: &[u32], count: usize) -> bool {
    v.iter()
        .enumerate()
        .all(|(i, x)| (*x as usize) < count && !v[..i].contains(x))
}
pub fn validate(input: &RodInput<'_>) -> Result<(), RodError> {
    let count = input.positions.len();
    if count == 0
        || count > MAX_VERTICES
        || input.velocities.len() != count
        || (input.segments.is_empty() && input.bends.is_empty())
        || input.segments.len() > MAX_CONSTRAINTS
        || input.bends.len() > MAX_CONSTRAINTS
    {
        return Err(RodError::BadInventory);
    }
    if !input
        .positions
        .iter()
        .chain(input.velocities)
        .flatten()
        .chain(&input.wind_drag)
        .all(|x| x.is_finite())
    {
        return Err(RodError::NonfiniteState);
    }
    if input.wind_drag[3] < 0. {
        return Err(RodError::BadMaterial);
    }
    for s in input.segments {
        if !distinct(&s.nodes, count) {
            return Err(RodError::BadNode);
        }
        if !s.rest_length.is_finite()
            || s.rest_length <= 1e-5
            || !s.stiffness.is_finite()
            || s.stiffness < 0.
        {
            return Err(RodError::BadMaterial);
        }
    }
    for b in input.bends {
        if !distinct(&b.nodes, count) {
            return Err(RodError::BadNode);
        }
        if !b.rest_lengths.iter().all(|x| x.is_finite() && *x > 1e-5)
            || !b.stiffness.is_finite()
            || b.stiffness < 0.
        {
            return Err(RodError::BadMaterial);
        }
    }
    Ok(())
}
fn init(
    device: &wgpu::Device,
    label: &str,
    mut bytes: Vec<u8>,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    if bytes.is_empty() {
        bytes.resize(16, 0);
    }
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage,
    })
}

fn check_device(device: &wgpu::Device, input: &RodInput<'_>) -> Result<u32, RodError> {
    validate(input)?;
    let limits = device.limits();
    let n = input.positions.len();
    let required_bytes = [
        n * 32,
        n * 16,
        input.segments.len() * 16,
        input.bends.len() * 16,
    ];
    let workgroups = input.segments.len().max(input.bends.len()).div_ceil(64) as u32;
    if limits.max_storage_buffers_per_shader_stage < 7
        || workgroups > limits.max_compute_workgroups_per_dimension
        || required_bytes.iter().any(|&b| {
            b as u64 > limits.max_buffer_size
                || b as u64 > u64::from(limits.max_storage_buffer_binding_size)
        })
    {
        return Err(RodError::DeviceLimit);
    }
    Ok(workgroups)
}

/// Same pinned immutable rod metadata and compute pass, with state buffers
/// supplied by the owning solver. Internal-only: no new timestep or
/// automatic hook registration. The owner must use its actual current
/// candidate/velocity and the accumulator cleared once by vertex_grad_sdf.
pub(crate) struct RodScatter {
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    workgroups: u32,
}

impl RodScatter {
    /// Bind exact existing buffer extents; the private caller must own these
    /// distinct buffers on this device. No uploads, clear, readback or
    /// private candidate/velocity allocation occur here.
    pub(crate) fn bind(
        device: &wgpu::Device,
        input: &RodInput<'_>,
        positions: &wgpu::Buffer,
        velocities: &wgpu::Buffer,
        gradient: &wgpu::Buffer,
    ) -> Result<Self, RodError> {
        let workgroups = check_device(device, input)?;
        let n = input.positions.len() as u64;
        let storage = wgpu::BufferUsages::STORAGE;
        if [
            (positions, n * 16),
            (velocities, n * 16),
            (gradient, n * 32),
        ]
        .iter()
        .any(|(b, size)| b.size() != *size || !b.usage().contains(storage))
            || std::ptr::eq(positions, velocities)
        {
            return Err(RodError::BadInventory);
        }
        let mut uniform = ubytes([input.segments.len() as u32, input.bends.len() as u32, 0, 0]);
        uniform.extend(fbytes(input.wind_drag));
        let params = init(
            device,
            "rod parameters",
            uniform,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let segments = init(
            device,
            "rod segments",
            ubytes(input.segments.iter().flat_map(|x| x.nodes)),
            storage,
        );
        let seg_meta = init(
            device,
            "rod segment metadata",
            fbytes(
                input
                    .segments
                    .iter()
                    .flat_map(|x| [x.rest_length, x.stiffness, 0., 0.]),
            ),
            storage,
        );
        let bends = init(
            device,
            "rod bends",
            ubytes(
                input
                    .bends
                    .iter()
                    .flat_map(|x| [x.nodes[0], x.nodes[1], x.nodes[2], 0]),
            ),
            storage,
        );
        let bend_meta = init(
            device,
            "rod bend metadata",
            fbytes(
                input
                    .bends
                    .iter()
                    .flat_map(|x| [x.stiffness, x.rest_lengths[0], x.rest_lengths[1], 0.]),
            ),
            storage,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned tinyNeDO rod gradients"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("rod stretch bend and drag gradient"),
            layout: None,
            module: &shader,
            entry_point: "rod_stretch_bend_grad",
            compilation_options: Default::default(),
            cache: None,
        });
        let entries = [
            &params, &segments, &seg_meta, &bends, &bend_meta, positions, velocities, gradient,
        ]
        .iter()
        .enumerate()
        .map(|(i, b)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: b.as_entire_binding(),
        })
        .collect::<Vec<_>>();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rod gradient inputs"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Ok(Self {
            pipeline,
            group,
            workgroups,
        })
    }

    /// The caller orders this after shared accumulator clear and before
    /// the single resolve. No clearing or CPU gradient conversion here.
    pub(crate) fn encode(&self, pass: &mut wgpu::ComputePass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(self.workgroups, 1, 1);
    }
}

pub struct RodGradient {
    scatter: RodScatter,
    positions: wgpu::Buffer,
    velocities: wgpu::Buffer,
    gradient: wgpu::Buffer,
    count: usize,
}
impl RodGradient {
    /// Use the existing application device. No adapter selection or fallback.
    /// GPU buffers are persistent, and no render-frame readback is required.
    pub fn new(device: &wgpu::Device, input: &RodInput<'_>) -> Result<Self, RodError> {
        check_device(device, input)?;
        let n = input.positions.len();
        let storage = wgpu::BufferUsages::STORAGE;
        let rw = storage | wgpu::BufferUsages::COPY_DST;
        let positions = init(
            device,
            "rod candidate positions",
            fbytes(input.positions.iter().flatten().copied()),
            rw,
        );
        let velocities = init(
            device,
            "rod velocity",
            fbytes(input.velocities.iter().flatten().copied()),
            rw,
        );
        let gradient = init(
            device,
            "rod fixed point gradient",
            vec![0; n * 32],
            rw | wgpu::BufferUsages::COPY_SRC,
        );
        let scatter = RodScatter::bind(device, input, &positions, &velocities, &gradient)?;
        Ok(Self {
            scatter,
            positions,
            velocities,
            gradient,
            count: n,
        })
    }
    pub fn update_state(
        &self,
        queue: &wgpu::Queue,
        positions: &[[f32; 4]],
        velocities: &[[f32; 4]],
    ) -> Result<(), RodError> {
        if positions.len() != self.count || velocities.len() != self.count {
            return Err(RodError::BadInventory);
        }
        if !positions
            .iter()
            .chain(velocities)
            .flatten()
            .all(|v| v.is_finite())
        {
            return Err(RodError::NonfiniteState);
        }
        queue.write_buffer(
            &self.positions,
            0,
            &fbytes(positions.iter().flatten().copied()),
        );
        queue.write_buffer(
            &self.velocities,
            0,
            &fbytes(velocities.iter().flatten().copied()),
        );
        Ok(())
    }
    /// Clear for a stand-alone witness; a coupled solver clears the shared
    /// accumulation once and dispatches additive gradients separately.
    pub fn encode_clear(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.clear_buffer(&self.gradient, 0, None);
    }
    pub fn encode_add(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("tinyNeDO rod contribution"),
            timestamp_writes: None,
        });
        self.scatter.encode(&mut pass);
    }
    pub fn gradient_buffer(&self) -> &wgpu::Buffer {
        &self.gradient
    }
    pub fn byte_len(&self) -> u64 {
        (self.count * 32) as u64
    }
}
/// Diagnostic readback from upstream two-word signed 32.32 accumulator.
/// Production consumers should use the existing GPU gradient resolve stage.
pub fn decode_gradient(data: &[u8]) -> Result<Vec<[f64; 3]>, RodError> {
    if data.is_empty() || !data.len().is_multiple_of(32) {
        return Err(RodError::BadInventory);
    }
    data.as_chunks::<32>()
        .0
        .iter()
        .map(|row| {
            let word = |i: usize| {
                u32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().expect("fixed chunk"))
            };
            if word(3) != 0 {
                return Err(RodError::NonfiniteState);
            }
            Ok(std::array::from_fn(|j| {
                (((u64::from(word(j + 4)) << 32) | u64::from(word(j))) as i64) as f64 / 4294967296.
            }))
        })
        .collect()
}

#[cfg(test)]
mod shared_scatter_tests {
    use super::*;
    use std::{
        future::Future,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread,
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
                Poll::Ready(value) => return value,
                Poll::Pending => thread::park(),
            }
        }
    }

    /// Independent actual external-state witness, not a full solver timestep.
    /// The test uses a different CPU admission position from the supplied
    /// GPU candidate and a preseeded 32.32 accumulator. A stale copy, private
    /// buffer fallback or second clear would change the expected result.
    #[test]
    #[ignore = "Explicit real discrete Vulkan device; no software fallback"]
    fn external_buffers_scatter_without_hidden_upload_or_clear() {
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
                label: Some("private shared rod scatter witness"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .unwrap();
        println!("Actual adapter: {:?}", adapter.get_info());
        let positions = [[0., 0., 0., 1.], [1., 0., 0., 1.], [2., 0., 0., 1.]];
        let velocity = [[0.; 4]; 3];
        let segments = [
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
        let bends = [Bend {
            nodes: [0, 1, 2],
            stiffness: 3.,
            rest_lengths: [1., 1.],
        }];
        let input = RodInput {
            positions: &positions,
            velocities: &velocity,
            segments: &segments,
            bends: &bends,
            wind_drag: [0.; 4],
        };
        let actual = [[0., 0., 0., 1.], [1.2, 0., 0., 1.], [1.2, 1., 0., 1.]];
        let flags = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let candidate = init(
            &device,
            "actual external rod candidate",
            fbytes(actual.into_iter().flatten()),
            flags,
        );
        let vel = init(
            &device,
            "actual external rod velocity",
            fbytes(velocity.into_iter().flatten()),
            flags,
        );
        // Preceding scatter contributed exactly +1.0 in X, no other values.
        let mut seeded = [0u32; 24];
        for i in 0..3 {
            seeded[i * 8 + 4] = 1;
        }
        let acc = init(
            &device,
            "existing shared accumulator",
            ubytes(seeded),
            flags,
        );
        let wrong = init(&device, "wrong state extent", vec![0; 16], flags);
        let missing_usage = init(
            &device,
            "wrong state usage",
            vec![0; 48],
            wgpu::BufferUsages::UNIFORM,
        );
        assert!(matches!(
            RodScatter::bind(&device, &input, &candidate, &candidate, &acc),
            Err(RodError::BadInventory)
        ));
        assert!(matches!(
            RodScatter::bind(&device, &input, &candidate, &vel, &wrong),
            Err(RodError::BadInventory)
        ));
        assert!(matches!(
            RodScatter::bind(&device, &input, &candidate, &missing_usage, &acc),
            Err(RodError::BadInventory)
        ));
        let scatter = RodScatter::bind(&device, &input, &candidate, &vel, &acc).unwrap();
        let size = 96 + 48 + 48;
        let stage = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("private existing accumulator and state readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("external scatter without clear"),
                timestamp_writes: None,
            });
            scatter.encode(&mut pass);
        }
        encoder.copy_buffer_to_buffer(&acc, 0, &stage, 0, 96);
        encoder.copy_buffer_to_buffer(&candidate, 0, &stage, 96, 48);
        encoder.copy_buffer_to_buffer(&vel, 0, &stage, 144, 48);
        queue.submit(Some(encoder.finish()));
        let slice = stage.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(wgpu::Maintain::Wait);
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let mapping = slice.get_mapped_range();
        let actual_gradient = decode_gradient(&mapping[..96]).unwrap();
        // Same independent analytic bent-rod fixture as existing rod.rs,
        // with the preseeded +1.0 in X from an earlier shared contribution.
        let expected = [[-3., 3., 0.], [8.6, -6., 0.], [-2.6, 3., 0.]];
        for (row, wanted) in actual_gradient.iter().zip(expected) {
            for (&a, b) in row.iter().zip(wanted) {
                assert!((a - b).abs() < 2e-6);
            }
        }
        assert_eq!(
            &mapping[96..144],
            fbytes(actual.into_iter().flatten()).as_slice()
        );
        assert_eq!(
            &mapping[144..192],
            fbytes(velocity.into_iter().flatten()).as_slice()
        );
        drop(mapping);
        stage.unmap();
        println!("PASS external actual candidate and preserved prior shared accumulation: {actual_gradient:?}");
    }
}
