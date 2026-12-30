//! Experimental GPU derivative, optional strict rod-only runtime.
//! Callers must inspect flagged fixed-point rows before any optimizer.
//! Existing cloth/contact scatter is not admitted by this profile.
use crate::{
    intrinsic_rod_bend::{IntrinsicBendDomain, IntrinsicBendError, IntrinsicRestBend},
    rod::{self, RodError, RodInput, RodScatter},
};
use wgpu::util::DeviceExt;

const SHADER: &str = include_str!("../shaders/intrinsic_rod_bend.wgsl");
const FIX_LIMIT: usize = 1 << 24;
// 127 individually admitted |g|<2^24 contributions cannot overflow signed
// 32.32. This budget counts both pinned stretch/drag and intrinsic bending.
// No arbitrary preexisting accumulator contribution is admitted.
const MAX_TERMS: usize = ((1usize << 31) - 1) / FIX_LIMIT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntrinsicScatterError {
    Rod(RodError),
    Rest(IntrinsicBendError),
    Inventory,
    Domain,
    Material,
    AccumulatorBudget,
    DeviceLimit,
    Readback,
}
impl From<RodError> for IntrinsicScatterError {
    fn from(value: RodError) -> Self {
        Self::Rod(value)
    }
}

/// Shared candidate/velocity/accumulator binding, with exactly one bending
/// law. The pinned shader receives *no* bends, preserving its actual
/// stretch/drag expression. Explicit flexural rigidity B (N*m^2) is required
/// for every ordered bend; old tinyNeDO bend coefficients are not SI B.
/// Qualification-only: empty/zero accumulator before encode, rod-only graph,
/// no contact/cloth/tet accumulations, no optimizer or accepted state.
pub struct IntrinsicRodScatter {
    stretch: Option<RodScatter>,
    pipe: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    workgroups: u32,
}
fn init(
    device: &wgpu::Device,
    label: &str,
    bytes: Vec<u8>,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage,
    })
}
fn normal_f32(x: f64) -> Option<f32> {
    let y = x as f32;
    (y.is_normal() && y > 0.).then_some(y)
}
/// Evaluate immutable reviewed segment lengths in the same FP32 device
/// arithmetic as the original pinned stretch shader. A CPU f64 norm rounded
/// to f32 can differ at curved rest by one bit, inducing artificial force.
/// This is source representation, not a material or solver approximation.
pub(crate) fn device_rest_lengths(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    input: &RodInput<'_>,
) -> Result<Vec<rod::Segment>, IntrinsicScatterError> {
    use IntrinsicScatterError::*;
    rod::validate(input)?;
    if input.segments.is_empty() {
        return Err(Inventory);
    }
    let n = input.segments.len();
    let size = n as u64 * 16;
    let lim = device.limits();
    let groups = n.div_ceil(64) as u32;
    if lim.max_storage_buffers_per_shader_stage < 3
        || groups > lim.max_compute_workgroups_per_dimension
        || [size, input.positions.len() as u64 * 16]
            .into_iter()
            .any(|b| b > lim.max_buffer_size || b > u64::from(lim.max_storage_buffer_binding_size))
    {
        return Err(DeviceLimit);
    }
    let storage = wgpu::BufferUsages::STORAGE;
    let rest = init(
        device,
        "reviewed rod rest",
        input
            .positions
            .iter()
            .flatten()
            .copied()
            .flat_map(f32::to_le_bytes)
            .collect(),
        storage,
    );
    let segments = init(
        device,
        "reviewed rod segment rows",
        input
            .segments
            .iter()
            .flat_map(|x| x.nodes)
            .flat_map(u32::to_le_bytes)
            .collect(),
        storage,
    );
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("device represented rod rest lengths"),
        size,
        usage: storage | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("reviewed rod rest length readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("independent reviewed rod axial rest representation"),
        source: wgpu::ShaderSource::Wgsl(
            include_str!("../shaders/intrinsic_rod_rest_length.wgsl").into(),
        ),
    });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: "intrinsic_rest_lengths",
        compilation_options: Default::default(),
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipe.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: rest.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: segments.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(groups, 1, 1);
    }
    enc.copy_buffer_to_buffer(&output, 0, &stage, 0, size);
    queue.submit(Some(enc.finish()));
    let sl = stage.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    sl.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::Maintain::Wait);
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| Readback)?
        .map_err(|_| Readback)?;
    let mapping = sl.get_mapped_range();
    let mut out = input.segments.to_vec();
    let mut valid = true;
    for (segment, row) in out.iter_mut().zip(mapping.as_chunks::<16>().0) {
        let len = f32::from_le_bytes(row[..4].try_into().expect("fixed row"));
        if !len.is_finite() || len <= 1e-5 {
            valid = false;
            break;
        }
        segment.rest_length = len;
    }
    drop(mapping);
    stage.unmap();
    if !valid {
        return Err(Material);
    }
    Ok(out)
}

/// Shared pure admission for the optional native constructor and standalone
/// qualification. Exact reviewed FP32 source promoted to f64, no GPU.
pub(crate) fn validate_material(
    input: &RodInput<'_>,
    flexural_rigidity_nm2: &[f64],
    domain: IntrinsicBendDomain,
) -> Result<(f32, f32, Vec<f32>), IntrinsicScatterError> {
    use IntrinsicScatterError::*;
    rod::validate(input)?;
    if input.bends.is_empty() || input.bends.len() != flexural_rigidity_nm2.len() {
        return Err(Inventory);
    }
    let min_length = normal_f32(domain.minimum_segment_m).ok_or(Domain)?;
    let min_sine = normal_f32(domain.minimum_turn_sine)
        .filter(|x| *x < 1.)
        .ok_or(Domain)?;
    let domain = IntrinsicBendDomain {
        minimum_segment_m: f64::from(min_length),
        minimum_turn_sine: f64::from(min_sine),
    };
    let mut k = Vec::with_capacity(input.bends.len());
    for (bend, &b) in input.bends.iter().zip(flexural_rigidity_nm2) {
        let pts = bend
            .nodes
            .map(|i| std::array::from_fn(|j| f64::from(input.positions[i as usize][j])));
        let evidence = IntrinsicRestBend::from_reviewed_rest(pts, b, domain).map_err(Rest)?;
        k.push(normal_f32(evidence.effective_stiffness_j()).ok_or(Material)?);
    }
    Ok((min_length, min_sine, k))
}

impl IntrinsicRodScatter {
    /// Positions in input are immutable reviewed rest, not the current
    /// candidate. The same f32 rest metadata is independently f64-admitted.
    /// No implicit source position upload/clear or readback of solver buffers.
    pub fn bind_qualification(
        device: &wgpu::Device,
        input: &RodInput<'_>,
        flexural_rigidity_nm2: &[f64],
        domain: IntrinsicBendDomain,
        candidate: &wgpu::Buffer,
        velocities: &wgpu::Buffer,
        gradient: &wgpu::Buffer,
    ) -> Result<Self, IntrinsicScatterError> {
        use IntrinsicScatterError::*;
        let n = input.positions.len();
        let (min_length, min_sine, k) = validate_material(input, flexural_rigidity_nm2, domain)?;
        let st = wgpu::BufferUsages::STORAGE;
        if [
            (candidate, n * 16),
            (velocities, n * 16),
            (gradient, n * 32),
        ]
        .iter()
        .any(|(b, s)| b.size() != *s as u64 || !b.usage().contains(st))
            || std::ptr::eq(candidate, velocities)
        {
            return Err(Inventory);
        }
        let mut degree = vec![0usize; n];
        for i in input
            .segments
            .iter()
            .flat_map(|x| x.nodes)
            .chain(input.bends.iter().flat_map(|x| x.nodes))
        {
            degree[i as usize] += 1;
            if degree[i as usize] > MAX_TERMS {
                return Err(AccumulatorBudget);
            }
        }
        let workgroups = input.bends.len().div_ceil(64) as u32;
        let lim = device.limits();
        if lim.max_storage_buffers_per_shader_stage < 5
            || workgroups > lim.max_compute_workgroups_per_dimension
            || [
                n * 16,
                n * 32,
                input.bends.len() * 16,
                input.bends.len() * 4,
            ]
            .iter()
            .any(|&b| {
                b as u64 > lim.max_buffer_size
                    || b as u64 > u64::from(lim.max_storage_buffer_binding_size)
            })
        {
            return Err(DeviceLimit);
        }
        let stretch_input = RodInput {
            positions: input.positions,
            velocities: input.velocities,
            segments: input.segments,
            bends: &[],
            wind_drag: input.wind_drag,
        };
        let stretch = if input.segments.is_empty() {
            None
        } else {
            Some(RodScatter::bind(
                device,
                &stretch_input,
                candidate,
                velocities,
                gradient,
            )?)
        };
        let uniform = [
            input.bends.len() as u32,
            min_length.to_bits(),
            min_sine.to_bits(),
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        let params = init(
            device,
            "intrinsic bend domain",
            uniform,
            wgpu::BufferUsages::UNIFORM,
        );
        let nodes = init(
            device,
            "ordered reviewed intrinsic bends",
            input
                .bends
                .iter()
                .flat_map(|x| [x.nodes[0], x.nodes[1], x.nodes[2], 0])
                .flat_map(u32::to_le_bytes)
                .collect(),
            st,
        );
        let stiffness = init(
            device,
            "intrinsic flexural stiffness",
            k.into_iter().flat_map(f32::to_le_bytes).collect(),
            st,
        );
        let rest = init(
            device,
            "immutable reviewed intrinsic rest",
            input
                .positions
                .iter()
                .flatten()
                .copied()
                .flat_map(f32::to_le_bytes)
                .collect(),
            st,
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("independent intrinsic rod angle derivative"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("intrinsic rod bend qualification"),
            layout: None,
            module: &module,
            entry_point: "intrinsic_bend",
            compilation_options: Default::default(),
            cache: None,
        });
        let entries = [&params, &nodes, &stiffness, &rest, candidate, gradient]
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect::<Vec<_>>();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("intrinsic bend shared candidate and accumulator"),
            layout: &pipe.get_bind_group_layout(0),
            entries: &entries,
        });
        Ok(Self {
            stretch,
            pipe,
            group,
            workgroups,
        })
    }
    /// Add to zero-initialized rod-only accumulator, once per qualification
    /// iteration. The caller must read/resolve flags *before* any optimizer;
    /// a failed scatter is not a valid partial gradient.
    pub fn encode_qualification(&self, pass: &mut wgpu::ComputePass<'_>) {
        if let Some(stretch) = &self.stretch {
            stretch.encode(pass);
        }
        pass.set_pipeline(&self.pipe);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(self.workgroups, 1, 1);
    }
}
