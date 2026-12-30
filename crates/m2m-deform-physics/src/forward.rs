//! Native host for the exact upstream FP32 three-level neural V-cycle.
//! This is the optimizer's forward update only; integration, contact and
//! accept/truncate are separate mandatory stages of a full physics step.
use std::collections::BTreeMap;
use wgpu::util::DeviceExt;
const FINE: &str = include_str!("../third_party/tiny_nedo/shaders/tiny_nedo_v2.wgsl");
const SUPER: &str = include_str!("../third_party/tiny_nedo/shaders/tiny_nedo_v3_super.wgsl");
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardError {
    Inventory,
    Graph,
    Nonfinite,
    DeviceLimit,
}
pub struct Hierarchy<'a> {
    pub vertex_count: usize,
    pub csr_rows: &'a [u32],
    pub csr_neighbors: &'a [u32],
    pub cluster_id: &'a [u32],
    pub cluster_inv_size: &'a [f32],
    pub coarse_rows: &'a [u32],
    pub coarse_neighbors: &'a [u32],
    pub super_id: &'a [u32],
    pub super_inv_size: &'a [f32],
    pub super_rows: &'a [u32],
    pub super_neighbors: &'a [u32],
}
fn csr(rows: &[u32], neighbors: &[u32], count: usize) -> bool {
    rows.len() == count + 1
        && rows.first() == Some(&0)
        && rows.last().copied() == u32::try_from(neighbors.len()).ok()
        && rows.windows(2).all(|p| p[0] <= p[1])
        && neighbors.iter().all(|&x| (x as usize) < count)
}
fn ids(ids: &[u32], count: usize, inv: &[f32]) -> bool {
    if ids.len() != count
        || inv.is_empty()
        || inv.len() > count
        || ids.iter().any(|&i| i as usize >= inv.len())
    {
        return false;
    }
    let mut counts = vec![0usize; inv.len()];
    for &i in ids {
        counts[i as usize] += 1;
    }
    counts
        .iter()
        .zip(inv)
        .all(|(&n, &v)| n > 0 && v.is_finite() && (v - 1. / n as f32).abs() < 1e-6)
}
pub fn validate(h: &Hierarchy<'_>) -> Result<(), ForwardError> {
    let n = h.vertex_count;
    let c = h.cluster_inv_size.len();
    let s = h.super_inv_size.len();
    if n == 0
        || n > 262_144
        || c == 0
        || s == 0
        || [
            h.csr_neighbors.len(),
            h.coarse_neighbors.len(),
            h.super_neighbors.len(),
        ]
        .iter()
        .any(|&n| n > 4_194_304)
    {
        return Err(ForwardError::Inventory);
    }
    if !csr(h.csr_rows, h.csr_neighbors, n)
        || !csr(h.coarse_rows, h.coarse_neighbors, c)
        || !csr(h.super_rows, h.super_neighbors, s)
        || !ids(h.cluster_id, n, h.cluster_inv_size)
        || !ids(h.super_id, c, h.super_inv_size)
    {
        return Err(ForwardError::Graph);
    }
    Ok(())
}
fn ubytes(a: impl IntoIterator<Item = u32>) -> Vec<u8> {
    a.into_iter().flat_map(u32::to_le_bytes).collect()
}
fn fbytes(a: impl IntoIterator<Item = f32>) -> Vec<u8> {
    a.into_iter().flat_map(f32::to_le_bytes).collect()
}
struct Stage {
    pipe: wgpu::ComputePipeline,
    groups: Vec<wgpu::BindGroup>,
    workgroups: u32,
}
pub struct NedoForward {
    stages: Vec<Stage>,
    buffers: BTreeMap<&'static str, wgpu::Buffer>,
    n: usize,
}
type Group<'a> = &'a [(u32, &'static str)];
impl NedoForward {
    pub fn new(device: &wgpu::Device, h: &Hierarchy<'_>) -> Result<Self, ForwardError> {
        validate(h)?;
        let n = h.vertex_count;
        let c = h.cluster_inv_size.len();
        let s = h.super_inv_size.len();
        let wg = |v: usize| v.div_ceil(64) as u32;
        let lim = device.limits();
        if lim.max_storage_buffers_per_shader_stage < 8
            || lim.max_compute_workgroups_per_dimension < wg(n.max(c).max(s * 32))
            || (n * 128) as u64 > lim.max_buffer_size
            || (n * 128) as u64 > u64::from(lim.max_storage_buffer_binding_size)
            || [
                h.csr_neighbors.len(),
                h.coarse_neighbors.len(),
                h.super_neighbors.len(),
            ]
            .iter()
            .any(|&v| (v * 4) as u64 > u64::from(lim.max_storage_buffer_binding_size))
        {
            return Err(ForwardError::DeviceLimit);
        }
        let mut buf = BTreeMap::new();
        let flags = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC;
        let mut add = |name, mut data: Vec<u8>, usage| {
            while data.len() < 16 {
                data.push(0);
            }
            let b = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(name),
                contents: &data,
                usage,
            });
            buf.insert(name, b);
        };
        add(
            "uniform",
            ubytes([n as u32, wg(n), c as u32, 0]),
            wgpu::BufferUsages::UNIFORM,
        );
        add(
            "super_uniform",
            ubytes([c as u32, s as u32, 0, 0]),
            wgpu::BufferUsages::UNIFORM,
        );
        add("weights", crate::PINNED_FP32_WEIGHTS.to_vec(), flags);
        for (name, values) in [
            ("csr_rows", h.csr_rows),
            ("csr_neighbors", h.csr_neighbors),
            ("cluster_id", h.cluster_id),
            ("coarse_rows", h.coarse_rows),
            ("coarse_neighbors", h.coarse_neighbors),
            ("super_id", h.super_id),
            ("super_rows", h.super_rows),
            ("super_neighbors", h.super_neighbors),
        ] {
            add(name, ubytes(values.iter().copied()), flags);
        }
        add(
            "cluster_inv",
            fbytes(h.cluster_inv_size.iter().copied()),
            flags,
        );
        add("super_inv", fbytes(h.super_inv_size.iter().copied()), flags);
        for (name, size) in [
            ("grad", n * 16),
            ("raw_grad", n * 16),
            ("last_grad", n * 16),
            ("last_update", n * 16),
            ("log_scale", 32),
            ("update_out", n * 16),
            ("reduce_stats", wg(n) as usize * 16),
            ("h0", n * 128),
            ("v", n * 128),
            ("dir", n * 16),
            ("pool_acc", 128),
            ("coarse_acc", c * 128),
            ("coarse_h", c * 128),
            ("coarse_out", c * 128),
            ("super_acc", s * 128),
            ("super_h", s * 128),
            ("super_out", s * 128),
        ] {
            add(name, vec![0; size], flags);
        }
        let fine = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned tinyNeDO fine cycle"),
            source: wgpu::ShaderSource::Wgsl(FINE.into()),
        });
        let super_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned tinyNeDO super cycle"),
            source: wgpu::ShaderSource::Wgsl(SUPER.into()),
        });
        let mut stages = Vec::new();
        let mut stage =
            |name: &str, module: &wgpu::ShaderModule, groups: &[Group<'_>], workgroups: u32| {
                let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: None,
                    module,
                    entry_point: name,
                    compilation_options: Default::default(),
                    cache: None,
                });
                let groups = groups
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        let entries = g
                            .iter()
                            .map(|&(binding, b)| wgpu::BindGroupEntry {
                                binding,
                                resource: buf[b].as_entire_binding(),
                            })
                            .collect::<Vec<_>>();
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some(name),
                            layout: &pipe.get_bind_group_layout(i as u32),
                            entries: &entries,
                        })
                    })
                    .collect();
                stages.push(Stage {
                    pipe,
                    groups,
                    workgroups,
                });
            };
        // Same stage sequence and binding rows as pinned upstream engine.js /
        // kernelForward; the Rust host directly dispatches on the app device.
        stage(
            "nedo_reduce",
            &fine,
            &[
                &[(0, "uniform")],
                &[(0, "grad"), (1, "raw_grad")],
                &[(0, "reduce_stats"), (4, "pool_acc"), (5, "coarse_acc")],
            ],
            wg(n),
        );
        stage(
            "nedo_encode",
            &fine,
            &[
                &[(0, "uniform"), (1, "weights")],
                &[
                    (1, "raw_grad"),
                    (2, "last_grad"),
                    (3, "last_update"),
                    (4, "log_scale"),
                ],
                &[(0, "reduce_stats"), (1, "h0"), (2, "v")],
            ],
            wg(n),
        );
        stage(
            "nedo_restrict",
            &fine,
            &[
                &[(0, "uniform"), (4, "cluster_id")],
                &[],
                &[(2, "v"), (5, "coarse_acc")],
            ],
            wg(n),
        );
        stage(
            "nedo_coarse1",
            &fine,
            &[
                &[
                    (0, "uniform"),
                    (1, "weights"),
                    (5, "cluster_inv"),
                    (6, "coarse_rows"),
                    (7, "coarse_neighbors"),
                ],
                &[],
                &[(5, "coarse_acc"), (6, "coarse_h")],
            ],
            wg(c),
        );
        stage(
            "super_clear",
            &super_module,
            &[&[(0, "super_uniform")], &[(1, "super_acc")]],
            wg(s * 32),
        );
        stage(
            "super_restrict",
            &super_module,
            &[
                &[(0, "super_uniform"), (2, "super_id")],
                &[(0, "coarse_h"), (1, "super_acc")],
            ],
            wg(c),
        );
        stage(
            "super_hop1",
            &super_module,
            &[
                &[
                    (0, "super_uniform"),
                    (1, "weights"),
                    (3, "super_inv"),
                    (4, "super_rows"),
                    (5, "super_neighbors"),
                ],
                &[(1, "super_acc"), (2, "super_h")],
            ],
            wg(s),
        );
        stage(
            "super_hop2",
            &super_module,
            &[
                &[
                    (0, "super_uniform"),
                    (1, "weights"),
                    (4, "super_rows"),
                    (5, "super_neighbors"),
                ],
                &[(2, "super_h"), (3, "super_out")],
            ],
            wg(s),
        );
        stage(
            "super_prolong",
            &super_module,
            &[
                &[(0, "super_uniform"), (2, "super_id")],
                &[(0, "coarse_h"), (3, "super_out")],
            ],
            wg(c),
        );
        stage(
            "nedo_coarse2",
            &fine,
            &[
                &[
                    (0, "uniform"),
                    (1, "weights"),
                    (6, "coarse_rows"),
                    (7, "coarse_neighbors"),
                ],
                &[],
                &[(6, "coarse_h"), (7, "coarse_out")],
            ],
            wg(c),
        );
        stage(
            "nedo_prolong",
            &fine,
            &[
                &[(0, "uniform"), (4, "cluster_id")],
                &[],
                &[(1, "h0"), (7, "coarse_out")],
            ],
            wg(n),
        );
        stage(
            "nedo_update",
            &fine,
            &[
                &[
                    (0, "uniform"),
                    (1, "weights"),
                    (2, "csr_rows"),
                    (3, "csr_neighbors"),
                ],
                &[],
                &[(1, "h0"), (2, "v"), (3, "dir"), (4, "pool_acc")],
            ],
            wg(n),
        );
        stage(
            "nedo_finish",
            &fine,
            &[
                &[(0, "uniform"), (1, "weights")],
                &[(1, "raw_grad"), (4, "log_scale"), (5, "update_out")],
                &[(3, "dir"), (4, "pool_acc")],
            ],
            wg(n),
        );
        Ok(Self {
            stages,
            buffers: buf,
            n,
        })
    }
    pub fn write_inputs(
        &self,
        queue: &wgpu::Queue,
        grad: &[f32],
        last_grad: &[f32],
        last_update: &[f32],
        log_scale: [f32; 3],
    ) -> Result<(), ForwardError> {
        if [grad, last_grad, last_update]
            .iter()
            .any(|v| v.len() != self.n * 4)
        {
            return Err(ForwardError::Inventory);
        }
        if !grad
            .iter()
            .chain(last_grad)
            .chain(last_update)
            .chain(&log_scale)
            .all(|v| v.is_finite())
        {
            return Err(ForwardError::Nonfinite);
        }
        for (name, v) in [
            ("grad", grad),
            ("last_grad", last_grad),
            ("last_update", last_update),
        ] {
            queue.write_buffer(&self.buffers[name], 0, &fbytes(v.iter().copied()));
        }
        queue.write_buffer(
            &self.buffers["log_scale"],
            0,
            &fbytes([log_scale[0], log_scale[1], log_scale[2], 0., 0., 0., 0., 0.]),
        );
        Ok(())
    }
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("full pinned tinyNeDO neural V-cycle"),
            timestamp_writes: None,
        });
        for stage in &self.stages {
            pass.set_pipeline(&stage.pipe);
            for (i, g) in stage.groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups(stage.workgroups, 1, 1);
        }
    }
    pub(crate) fn encode_coupled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        gradient: &wgpu::Buffer,
        dat: &crate::dat::Dat,
    ) {
        for (name, src) in [
            ("grad", gradient),
            ("last_grad", dat.last_gradient()),
            ("last_update", dat.last_update()),
        ] {
            encoder.copy_buffer_to_buffer(src, 0, &self.buffers[name], 0, self.update_bytes());
        }
        encoder.copy_buffer_to_buffer(dat.scales(), 0, &self.buffers["log_scale"], 0, 32);
        self.encode(encoder);
        for (name, dst) in [
            ("raw_grad", dat.raw_gradient()),
            ("update_out", dat.update_buffer()),
        ] {
            encoder.copy_buffer_to_buffer(&self.buffers[name], 0, dst, 0, self.update_bytes());
        }
        encoder.copy_buffer_to_buffer(&self.buffers["log_scale"], 0, dat.scales(), 0, 32);
    }
    pub fn update_buffer(&self) -> &wgpu::Buffer {
        &self.buffers["update_out"]
    }
    pub fn log_scale_buffer(&self) -> &wgpu::Buffer {
        &self.buffers["log_scale"]
    }
    pub fn update_bytes(&self) -> u64 {
        (self.n * 16) as u64
    }
}
