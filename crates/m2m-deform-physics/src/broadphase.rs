//! Native host for the pinned tinyNeDO VT/EE broadphase. The exact upstream
//! physics_grad/support WGSL is unmodified. This component can search and
//! rebuild actual pairs; it does not yet execute DAT or a complete timestep.
//! Pair overflow is observable and the upstream deterministic whole-query
//! prefix rebuild marks every omitted pair's vertices blocked. Never treat
//! dropped pairs as a collision-free result.
use crate::broadphase_support::{ScanPlan, SCAN_BLOCK, STATE_H_LIMIT, STATE_WORDS};
use wgpu::util::DeviceExt;

const PHYS: &str = include_str!("../third_party/tiny_nedo/shaders/physics_grad.wgsl");
const SUPPORT: &str = include_str!("../third_party/tiny_nedo/shaders/broadphase_support.wgsl");
const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
    .union(wgpu::BufferUsages::COPY_SRC)
    .union(wgpu::BufferUsages::COPY_DST);
const MAX_COORD: f32 = 100_000.;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BroadphaseError {
    Inventory,
    Nonfinite,
    Topology,
    Capacity,
    DeviceLimit,
}
/// face row = three vertex IDs plus source participation flag (0 active).
/// rest positions are the source's vec4 rows; W is not used by broadphase.
pub struct Mesh<'a> {
    pub rest: &'a [[f32; 4]],
    pub faces: &'a [[u32; 4]],
    pub edges: &'a [[u32; 2]],
    pub rows: &'a [u32],
    pub neighbors: &'a [u32],
}
#[derive(Clone, Copy)]
pub struct Options {
    pub radius: f32,
    pub exclude_one_ring: bool,
    pub vt_capacity: u32,
    /// Zero disables EE. The GPU bindings are then not created.
    pub ee_capacity: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub vertices: u32,
    pub faces: u32,
    pub edges: u32,
    pub buckets: u32,
    pub vt_capacity: u32,
    pub ee_capacity: u32,
}
pub(crate) fn positions_valid(p: &[[f32; 4]]) -> bool {
    p.iter()
        .all(|v| v.iter().all(|x| x.is_finite()) && v[..3].iter().all(|x| x.abs() <= MAX_COORD))
}
pub fn validate(mesh: &Mesh<'_>, opt: Options) -> Result<Inventory, BroadphaseError> {
    use BroadphaseError as E;
    if mesh.rest.is_empty()
        || mesh.rest.len() > 262_144
        || mesh.faces.len() > 524_288
        || mesh.edges.len() > 524_288
        || mesh.neighbors.len() > 4_194_304
    {
        return Err(E::Inventory);
    }
    if !positions_valid(mesh.rest)
        || !opt.radius.is_finite()
        || !(0. ..=1000.).contains(&opt.radius)
    {
        return Err(E::Nonfinite);
    }
    let n = mesh.rest.len() as u32;
    let f = mesh.faces.len() as u32;
    let e = mesh.edges.len() as u32;
    if mesh
        .faces
        .iter()
        .any(|a| a[..3].iter().any(|&v| v >= n) || a[0] == a[1] || a[1] == a[2] || a[0] == a[2])
        || mesh
            .edges
            .iter()
            .any(|a| a[0] >= n || a[1] >= n || a[0] == a[1])
        || mesh.rows.len() != n as usize + 1
        || mesh.rows.first() != Some(&0)
        || mesh.rows.last().copied() != Some(mesh.neighbors.len() as u32)
        || mesh.rows.windows(2).any(|p| p[0] > p[1])
        || mesh.neighbors.iter().any(|&v| v >= n)
    {
        return Err(E::Topology);
    }
    // Count, per-query prefix offsets and atomic totals are u32 in upstream.
    // Conservative worst-case bounds avoid silent wrap even in dense clusters.
    if opt.vt_capacity == 0
        || (opt.ee_capacity != 0 && e == 0)
        || u64::from(n) * u64::from(f) > u64::from(u32::MAX)
        || (opt.ee_capacity != 0
            && u64::from(e) * u64::from(e.saturating_sub(1)) / 2 > u64::from(u32::MAX))
    {
        return Err(E::Capacity);
    }
    Ok(Inventory {
        vertices: n,
        faces: f,
        edges: e,
        buckets: 1024.max(f).max(e).next_power_of_two(),
        vt_capacity: opt.vt_capacity,
        ee_capacity: opt.ee_capacity,
    })
}
pub(crate) fn words(v: impl IntoIterator<Item = u32>) -> Vec<u8> {
    v.into_iter().flat_map(u32::to_le_bytes).collect()
}
pub(crate) fn points(p: &[[f32; 4]]) -> Vec<u8> {
    words(p.iter().flatten().map(|x| x.to_bits()))
}
pub(crate) fn storage(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    indirect: bool,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: if indirect {
            STORAGE | wgpu::BufferUsages::INDIRECT
        } else {
            STORAGE
        },
        mapped_at_creation: false,
    })
}
pub(crate) fn init(
    device: &wgpu::Device,
    label: &str,
    mut data: Vec<u8>,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    data.resize(data.len().max(16), 0);
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &data,
        usage,
    })
}
pub(crate) fn uniform(
    device: &wgpu::Device,
    label: &str,
    data: impl IntoIterator<Item = u32>,
) -> wgpu::Buffer {
    init(
        device,
        label,
        words(data),
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    )
}
fn limit(mesh: &Mesh<'_>, faces: bool) -> f32 {
    // Match upstream restHalfExtent's JS Number intermediate arithmetic.
    let mut h = 0.0f64;
    let mut one = |ids: &[u32]| {
        for k in 0..3 {
            let lo = ids
                .iter()
                .map(|&i| f64::from(mesh.rest[i as usize][k]))
                .fold(f64::INFINITY, f64::min);
            let hi = ids
                .iter()
                .map(|&i| f64::from(mesh.rest[i as usize][k]))
                .fold(f64::NEG_INFINITY, f64::max);
            h = h.max(0.5 * (hi - lo));
        }
    };
    if faces {
        for f in mesh.faces {
            one(&f[..3]);
        }
    } else {
        for e in mesh.edges {
            one(e);
        }
    }
    if h > 0. && h.is_finite() {
        (4. * h) as f32
    } else {
        f32::INFINITY
    }
}
struct PairBuffers {
    table: wgpu::Buffer,
    cells: wgpu::Buffer,
    elems: wgpu::Buffer,
    rank: wgpu::Buffer,
    query: wgpu::Buffer,
    pairs: wgpu::Buffer,
}
impl PairBuffers {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buckets: u32,
        elements: u32,
        queries: u32,
        cap: u32,
        h: f32,
    ) -> Self {
        let table = storage(
            device,
            "broadphase table",
            u64::from(2 * buckets + STATE_WORDS) * 4,
            false,
        );
        queue.write_buffer(
            &table,
            u64::from(2 * buckets) * 4 + (STATE_H_LIMIT as u64) * 4,
            &h.to_bits().to_le_bytes(),
        );
        Self {
            table,
            cells: storage(device, "broadphase cells", u64::from(elements) * 32, false),
            elems: storage(
                device,
                "broadphase elements",
                u64::from(elements) * 32,
                false,
            ),
            rank: storage(device, "broadphase rank", u64::from(elements) * 8, false),
            query: storage(
                device,
                "broadphase query counts/offsets",
                u64::from(queries) * 8,
                false,
            ),
            pairs: storage(device, "broadphase pairs", u64::from(cap) * 8, false),
        }
    }
}
enum Work {
    Direct(u32),
    Rebuild(u64),
}
struct Stage {
    pipe: wgpu::ComputePipeline,
    groups: Vec<wgpu::BindGroup>,
    work: Work,
}
pub(crate) fn group(
    device: &wgpu::Device,
    p: &wgpu::ComputePipeline,
    i: u32,
    buffers: &[(u32, &wgpu::Buffer)],
) -> wgpu::BindGroup {
    let entries = buffers
        .iter()
        .map(|&(binding, b)| wgpu::BindGroupEntry {
            binding,
            resource: b.as_entire_binding(),
        })
        .collect::<Vec<_>>();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &p.get_bind_group_layout(i),
        entries: &entries,
    })
}
pub(crate) fn pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    name: &str,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(name),
        layout: None,
        module,
        entry_point: name,
        compilation_options: Default::default(),
        cache: None,
    })
}
pub struct Broadphase {
    inventory: Inventory,
    vt: PairBuffers,
    ee: Option<PairBuffers>,
    candidate: wgpu::Buffer,
    faces: wgpu::Buffer,
    edges: wgpu::Buffer,
    snapshot: wgpu::Buffer,
    pair_counts: wgpu::Buffer,
    indirect: wgpu::Buffer,
    rebuild: wgpu::Buffer,
    stages: Vec<Stage>,
}
impl Broadphase {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &Mesh<'_>,
        opt: Options,
    ) -> Result<Self, BroadphaseError> {
        use BroadphaseError as E;
        let inv = validate(mesh, opt)?;
        let Inventory {
            vertices: n,
            faces: f,
            edges: e,
            buckets: b,
            vt_capacity: vc,
            ee_capacity: ec,
        } = inv;
        let l = device.limits();
        let max_storage = u64::from(l.max_storage_buffer_binding_size).min(l.max_buffer_size);
        let table = u64::from(2 * b + STATE_WORDS) * 4;
        let graph = (mesh.rows.len() + mesh.neighbors.len()) as u64 * 4;
        let scan = u64::from(b.max(n).max(e).div_ceil(SCAN_BLOCK)) * 4;
        let mut sizes = vec![
            table,
            u64::from(f) * 32,
            u64::from(f) * 32,
            u64::from(f) * 8,
            u64::from(n) * 8,
            u64::from(vc) * 8,
            u64::from(n) * 16,
            u64::from(n) * 16,
            u64::from(f) * 16,
            u64::from(e) * 8,
            graph,
            scan,
            16,
            32,
            96,
            16,
        ];
        if ec != 0 {
            sizes.extend([
                table,
                u64::from(e) * 32,
                u64::from(e) * 32,
                u64::from(e) * 8,
                u64::from(e) * 8,
                u64::from(ec) * 8,
            ]);
        }
        let max_groups = l.max_compute_workgroups_per_dimension;
        if sizes.iter().any(|&x| x.max(16) > max_storage)
            || sizes.iter().map(|x| (*x).max(16)).sum::<u64>() > MAX_BYTES
            || [n, f, e, b, vc, ec]
                .iter()
                .any(|&x| x.div_ceil(64) > max_groups)
            || l.max_storage_buffers_per_shader_stage < 8
            || l.max_bind_groups < 3
            || l.max_compute_invocations_per_workgroup < 256
            || l.max_compute_workgroup_size_x < 256
        {
            return Err(E::DeviceLimit);
        }
        let vt = PairBuffers::new(device, queue, b, f, n, vc, limit(mesh, true));
        let ee =
            (ec != 0).then(|| PairBuffers::new(device, queue, b, e, e, ec, limit(mesh, false)));
        let placeholder = storage(device, "disabled EE", 16, false);
        let candidate = init(device, "candidate", points(mesh.rest), STORAGE);
        let snapshot = storage(device, "snapshot + blocked", u64::from(n) * 16, false);
        let pair_counts = storage(device, "pair counts", 16, false);
        let indirect = storage(device, "pair args", 32, true);
        let rebuild = storage(device, "rebuild args", 96, true);
        let face = init(
            device,
            "faces",
            words(mesh.faces.iter().flatten().copied()),
            STORAGE,
        );
        let edge = init(
            device,
            "edges",
            words(mesh.edges.iter().flatten().copied()),
            STORAGE,
        );
        let graph = init(
            device,
            "packed CSR",
            words(mesh.rows.iter().chain(mesh.neighbors).copied()),
            STORAGE,
        );
        let block = storage(device, "scan scratch", scan, false);
        // Full pinned 256-byte SimParams layout. This host only uses broadphase
        // fields; all unrelated solver fields zero. No gradient/DAT dispatch.
        let mut sim = [0u32; 64];
        sim[..4].copy_from_slice(&[n, f, 0, e]);
        sim[14] = opt.radius.to_bits();
        sim[21] = vc;
        sim[22] = if opt.exclude_one_ring {
            1f32.to_bits()
        } else {
            0
        };
        sim[23] = b - 1;
        sim[52] = ec;
        sim[53] = u32::from(ec != 0);
        let sim = uniform(device, "SimParams", sim);
        let check = uniform(
            device,
            "CheckParams",
            [vc, ec, n, e, 2 * b, u32::from(ec != 0), 0, 0],
        );
        let table_scan = uniform(
            device,
            "table scan",
            ScanPlan {
                count: b,
                source: b,
                destination: 0,
            }
            .words(),
        );
        let vt_scan = uniform(
            device,
            "VT rebuild scan",
            ScanPlan {
                count: n,
                source: 0,
                destination: n,
            }
            .words(),
        );
        let ee_scan = uniform(
            device,
            "EE rebuild scan",
            ScanPlan {
                count: e,
                source: 0,
                destination: e,
            }
            .words(),
        );
        let phys = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned broadphase physics"),
            source: wgpu::ShaderSource::Wgsl(PHYS.into()),
        });
        let support = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned broadphase support"),
            source: wgpu::ShaderSource::Wgsl(SUPPORT.into()),
        });
        let mut stages = Vec::new();
        let direct = |x: u32| Work::Direct(x.div_ceil(64));
        let mk_phys = |name: &str,
                       g0: &[(u32, &wgpu::Buffer)],
                       g1: &[(u32, &wgpu::Buffer)],
                       g2: &[(u32, &wgpu::Buffer)],
                       work: Work| {
            let p = pipeline(device, &phys, name);
            let mut first = vec![(0, &sim)];
            first.extend_from_slice(g0);
            let groups = vec![
                group(device, &p, 0, &first),
                group(device, &p, 1, g1),
                group(device, &p, 2, g2),
            ];
            Stage {
                pipe: p,
                groups,
                work,
            }
        };
        let mk_scan = |name: &str, param: &wgpu::Buffer, data: &wgpu::Buffer, work: Work| {
            let p = pipeline(device, &support, name);
            let groups = vec![group(device, &p, 0, &[(0, param), (1, data), (2, &block)])];
            Stage {
                pipe: p,
                groups,
                work,
            }
        };
        let mk_check = |name: &str, args: &wgpu::Buffer| {
            let p = pipeline(device, &support, name);
            let groups = vec![group(
                device,
                &p,
                0,
                &[
                    (3, &check),
                    (4, &pair_counts),
                    (5, &vt.table),
                    (6, ee.as_ref().map_or(&placeholder, |e| &e.table)),
                    (7, args),
                ],
            )];
            Stage {
                pipe: p,
                groups,
                work: Work::Direct(1),
            }
        };
        let vt_query = |name: &str, work: Work| {
            mk_phys(
                name,
                &[(1, &face), (8, &graph)],
                &[(7, &snapshot)],
                &[
                    (0, &vt.table),
                    (1, &vt.cells),
                    (2, &vt.pairs),
                    (3, &pair_counts),
                    (7, &vt.query),
                ],
                work,
            )
        };
        let ee_query = |p: &PairBuffers, name: &str, work: Work| {
            mk_phys(
                name,
                &[(6, &edge), (8, &graph)],
                &[(7, &snapshot)],
                &[
                    (0, &p.table),
                    (1, &p.cells),
                    (3, &pair_counts),
                    (4, &p.pairs),
                    (7, &p.query),
                ],
                work,
            )
        };
        stages.push(mk_phys(
            "bp_clear_vt",
            &[],
            &[(3, &candidate), (7, &snapshot)],
            &[(0, &vt.table), (3, &pair_counts)],
            direct(b.max(n)),
        ));
        if f > 0 {
            stages.extend([
                mk_phys(
                    "bp_extent_faces",
                    &[(1, &face)],
                    &[(3, &candidate)],
                    &[(0, &vt.table), (5, &vt.elems)],
                    direct(f),
                ),
                mk_phys(
                    "bp_count_faces",
                    &[],
                    &[],
                    &[(0, &vt.table), (5, &vt.elems), (6, &vt.rank)],
                    direct(f),
                ),
                mk_scan(
                    "scan_blocks",
                    &table_scan,
                    &vt.table,
                    Work::Direct(b.div_ceil(SCAN_BLOCK)),
                ),
                mk_scan(
                    "scan_add",
                    &table_scan,
                    &vt.table,
                    Work::Direct(b.div_ceil(SCAN_BLOCK)),
                ),
                mk_phys(
                    "bp_scatter_faces",
                    &[],
                    &[],
                    &[
                        (0, &vt.table),
                        (1, &vt.cells),
                        (5, &vt.elems),
                        (6, &vt.rank),
                    ],
                    direct(f),
                ),
                vt_query("bp_query_vt", direct(n)),
            ]);
        }
        if let Some(p) = &ee {
            stages.extend([
                mk_phys(
                    "bp_clear_ee",
                    &[],
                    &[],
                    &[(0, &p.table), (3, &pair_counts)],
                    direct(b),
                ),
                mk_phys(
                    "bp_extent_edges",
                    &[(6, &edge)],
                    &[(3, &candidate)],
                    &[(0, &p.table), (5, &p.elems)],
                    direct(e),
                ),
                mk_phys(
                    "bp_count_edges",
                    &[],
                    &[],
                    &[(0, &p.table), (5, &p.elems), (6, &p.rank)],
                    direct(e),
                ),
                mk_scan(
                    "scan_blocks",
                    &table_scan,
                    &p.table,
                    Work::Direct(b.div_ceil(SCAN_BLOCK)),
                ),
                mk_scan(
                    "scan_add",
                    &table_scan,
                    &p.table,
                    Work::Direct(b.div_ceil(SCAN_BLOCK)),
                ),
                mk_phys(
                    "bp_scatter_edges",
                    &[],
                    &[],
                    &[(0, &p.table), (1, &p.cells), (5, &p.elems), (6, &p.rank)],
                    direct(e),
                ),
                ee_query(p, "bp_query_ee", direct(e)),
            ]);
        }
        stages.push(mk_check("bp_check", &rebuild));
        if f > 0 {
            stages.extend([
                mk_scan("scan_blocks", &vt_scan, &vt.query, Work::Rebuild(0)),
                mk_scan("scan_add", &vt_scan, &vt.query, Work::Rebuild(16)),
                vt_query("bp_rebuild_vt", Work::Rebuild(32)),
            ]);
        }
        if let Some(p) = &ee {
            stages.extend([
                mk_scan("scan_blocks", &ee_scan, &p.query, Work::Rebuild(48)),
                mk_scan("scan_add", &ee_scan, &p.query, Work::Rebuild(64)),
                ee_query(p, "bp_rebuild_ee", Work::Rebuild(80)),
            ]);
        }
        stages.push(mk_check("build_indirect", &indirect));
        Ok(Self {
            inventory: inv,
            vt,
            ee,
            candidate,
            faces: face,
            edges: edge,
            snapshot,
            pair_counts,
            indirect,
            rebuild,
            stages,
        })
    }
    /// For independent conformance probes; future simulation must share the
    /// accepted candidate buffer on GPU rather than this CPU upload route.
    pub fn update_positions(
        &self,
        queue: &wgpu::Queue,
        p: &[[f32; 4]],
    ) -> Result<(), BroadphaseError> {
        if p.len() != self.inventory.vertices as usize {
            return Err(BroadphaseError::Inventory);
        }
        if !positions_valid(p) {
            return Err(BroadphaseError::Nonfinite);
        }
        queue.write_buffer(&self.candidate, 0, &points(p));
        Ok(())
    }
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        // Separate passes explicitly order storage writes and the later
        // INDIRECT usage of rebuild args (not simultaneous binding).
        for s in &self.stages {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("broadphase stage"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&s.pipe);
            for (i, g) in s.groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            match s.work {
                Work::Direct(n) => pass.dispatch_workgroups(n, 1, 1),
                Work::Rebuild(offset) => pass.dispatch_workgroups_indirect(&self.rebuild, offset),
            }
        }
    }
    pub fn inventory(&self) -> Inventory {
        self.inventory
    }
    pub(crate) fn candidate(&self) -> &wgpu::Buffer {
        &self.candidate
    }
    pub(crate) fn faces(&self) -> &wgpu::Buffer {
        &self.faces
    }
    pub(crate) fn edges(&self) -> &wgpu::Buffer {
        &self.edges
    }
    pub fn counts(&self) -> &wgpu::Buffer {
        &self.pair_counts
    }
    pub fn vt_pairs(&self) -> &wgpu::Buffer {
        &self.vt.pairs
    }
    pub fn ee_pairs(&self) -> Option<&wgpu::Buffer> {
        self.ee.as_ref().map(|p| &p.pairs)
    }
    pub fn snapshot(&self) -> &wgpu::Buffer {
        &self.snapshot
    }
    pub fn indirect(&self) -> &wgpu::Buffer {
        &self.indirect
    }
    pub fn vt_table(&self) -> &wgpu::Buffer {
        &self.vt.table
    }
    pub fn ee_table(&self) -> Option<&wgpu::Buffer> {
        self.ee.as_ref().map(|p| &p.table)
    }
}
