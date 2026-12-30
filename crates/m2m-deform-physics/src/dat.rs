//! Exact pinned planar-DAT GPU dispatches for a prescribed displacement.
//! Owns a Broadphase, binds its actual candidate, snapshot and pair buffers,
//! and accepts/truncates the displacement on the GPU. This is not yet a
//! complete dynamics step: preparation, contact/elastic gradient and neural
//! optimizer integration remain separate. No CPU readback during encoding.
use crate::broadphase::{
    group, init, pipeline, points, positions_valid, storage, uniform, Broadphase, BroadphaseError,
    Mesh, Options,
};
const DAT: &str = include_str!("../third_party/tiny_nedo/shaders/planar_dat.wgsl");
const STORE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
    .union(wgpu::BufferUsages::COPY_SRC)
    .union(wgpu::BufferUsages::COPY_DST);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatError {
    Broadphase(BroadphaseError),
    Parameters,
    Shape,
    Nonfinite,
    DeviceLimit,
}
impl From<BroadphaseError> for DatError {
    fn from(e: BroadphaseError) -> Self {
        Self::Broadphase(e)
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Capsule {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub radius: f32,
}
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    pub dt: f32,
    pub floor: f32,
    /// xyz center, w radius; radius zero disables sphere.
    pub sphere: [f32; 4],
    pub capsules: &'a [Capsule],
}
fn bounded(v: f32) -> bool {
    v.is_finite() && v.abs() <= 100_000.
}
pub(crate) fn pack_settings(
    n: u32,
    f: u32,
    radius: f32,
    settings: Settings<'_>,
) -> Result<([u32; 32], Vec<u32>), DatError> {
    if !settings.dt.is_finite()
        || !(1e-6..=1.).contains(&settings.dt)
        || !radius.is_finite()
        || !(1e-4..=1000.).contains(&radius)
        || !bounded(settings.floor)
        || !settings.sphere.iter().all(|&x| bounded(x))
        || settings.sphere[3] < 0.
        || settings.capsules.len() > 32
        || settings.capsules.iter().any(|c| {
            !c.start.iter().chain(&c.end).all(|&x| bounded(x))
                || !bounded(c.radius)
                || c.radius < 0.
        })
    {
        return Err(DatError::Parameters);
    }
    // Exact 128-byte DatParams. Source gamma .85, safe radius .45 *
    // actual query radius. Explicit disabled box (not a box support claim).
    let mut dat = [0u32; 32];
    dat[..8].copy_from_slice(&[
        n,
        f,
        settings.dt.to_bits(),
        0.85f32.to_bits(),
        (radius * 0.45).to_bits(),
        settings.sphere[3].to_bits(),
        settings.floor.to_bits(),
        settings.capsules.len() as u32,
    ]);
    dat[8..11].copy_from_slice(
        &settings.sphere[..3]
            .iter()
            .map(|x| x.to_bits())
            .collect::<Vec<_>>(),
    );
    let mut caps = vec![0u32; 4 + 32 * 12];
    caps[0] = settings.capsules.len() as u32;
    for (i, c) in settings.capsules.iter().enumerate() {
        let base = 4 + 12 * i;
        for k in 0..3 {
            caps[base + k] = c.start[k].to_bits();
            caps[base + 4 + k] = c.end[k].to_bits();
        }
        caps[base + 3] = c.radius.to_bits();
    }
    Ok((dat, caps))
}
enum Work {
    Vertices,
    Pairs(u64),
    One,
}
struct Stage {
    pipe: wgpu::ComputePipeline,
    groups: [wgpu::BindGroup; 2],
    work: Work,
}
impl Stage {
    fn encode(&self, encoder: &mut wgpu::CommandEncoder, n: u32, bp: &Broadphase) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("planar DAT"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipe);
        for (i, g) in self.groups.iter().enumerate() {
            pass.set_bind_group(i as u32, g, &[]);
        }
        match self.work {
            Work::Vertices => pass.dispatch_workgroups(n.div_ceil(64), 1, 1),
            Work::Pairs(off) => pass.dispatch_workgroups_indirect(bp.indirect(), off),
            Work::One => pass.dispatch_workgroups(1, 1, 1),
        }
    }
}
/// Dedicated proof/host adapter for the actual shared candidate and DAT
/// acceptance. Caller submits each upload/encode sequence before changing
/// its inputs; a future coupled solver will write these buffers GPU-to-GPU.
pub struct Dat {
    bp: Broadphase,
    pos: wgpu::Buffer,
    vel: wgpu::Buffer,
    update: wgpu::Buffer,
    raw_grad: wgpu::Buffer,
    last_grad: wgpu::Buffer,
    last_update: wgpu::Buffer,
    scales: wgpu::Buffer,
    fractions: wgpu::Buffer,
    cap_set: wgpu::Buffer,
    init: Stage,
    vt: Stage,
    ee: Option<Stage>,
    prediction: Stage,
    accept: Stage,
    commit: Stage,
    finish: Stage,
}
impl Dat {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &Mesh<'_>,
        options: Options,
        settings: Settings<'_>,
    ) -> Result<Self, DatError> {
        let inv = crate::broadphase::validate(mesh, options)?;
        let (dat, caps) = pack_settings(inv.vertices, inv.faces, options.radius, settings)?;
        let limits = device.limits();
        if limits.max_uniform_buffer_binding_size < 1552
            || limits.max_storage_buffers_per_shader_stage < 8
        {
            return Err(DatError::DeviceLimit);
        }
        let bp = Broadphase::new(device, queue, mesh, options)?;
        let n = inv.vertices;
        let size = u64::from(n) * 16;
        let pos = init(device, "DAT positions", points(mesh.rest), STORE);
        let vel = storage(device, "DAT velocity", size, false);
        let update = storage(device, "DAT displacement", size, false);
        let raw_grad = storage(device, "DAT raw gradients", size, false);
        let last_grad = storage(device, "DAT last gradient", size, false);
        let last_update = storage(device, "DAT last update", size, false);
        let scales = storage(device, "DAT scales", 32, false);
        let fractions = storage(device, "DAT fractions", u64::from(n) * 4, false);
        let dat = uniform(device, "DatParams", dat);
        let caps = uniform(device, "CapsuleSet", caps);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned planar DAT"),
            source: wgpu::ShaderSource::Wgsl(DAT.into()),
        });
        let make =
            |entry: &str, a: &[(u32, &wgpu::Buffer)], b: &[(u32, &wgpu::Buffer)], work: Work| {
                let p = pipeline(device, &module, entry);
                let groups = [group(device, &p, 0, a), group(device, &p, 1, b)];
                Stage {
                    pipe: p,
                    groups,
                    work,
                }
            };
        let c = bp.candidate();
        let snap = bp.snapshot();
        let pairs = bp.counts();
        let init_stage = make(
            "dat_init",
            &[(0, &dat), (6, &caps)],
            &[(0, &pos), (2, c), (3, &update), (8, &fractions), (9, snap)],
            Work::Vertices,
        );
        let vt = make(
            "dat_vt_truncate",
            &[(0, &dat), (1, bp.faces()), (2, bp.vt_pairs()), (3, pairs)],
            &[(2, c), (3, &update), (8, &fractions)],
            Work::Pairs(0),
        );
        let ee = bp.ee_pairs().map(|ee| {
            make(
                "dat_ee_truncate",
                &[(0, &dat), (3, pairs), (4, bp.edges()), (5, ee)],
                &[(2, c), (3, &update), (8, &fractions)],
                Work::Pairs(16),
            )
        });
        let prediction = make(
            "dat_apply_pred",
            &[(0, &dat)],
            &[(2, c), (3, &update), (8, &fractions), (9, snap)],
            Work::Vertices,
        );
        let accept = make(
            "dat_apply_and_accept",
            &[(0, &dat)],
            &[
                (2, c),
                (3, &update),
                (4, &raw_grad),
                (5, &last_grad),
                (6, &last_update),
                (8, &fractions),
                (9, snap),
            ],
            Work::Vertices,
        );
        let commit = make("dat_commit_scale", &[], &[(7, &scales)], Work::One);
        let finish = make(
            "finish_step",
            &[(0, &dat)],
            &[(0, &pos), (1, &vel), (2, c)],
            Work::Vertices,
        );
        Ok(Self {
            bp,
            pos,
            vel,
            update,
            raw_grad,
            last_grad,
            last_update,
            scales,
            fractions,
            cap_set: caps,
            init: init_stage,
            vt,
            ee,
            prediction,
            accept,
            commit,
            finish,
        })
    }
    pub(crate) fn cap_set(&self) -> &wgpu::Buffer {
        &self.cap_set
    }
    pub(crate) fn raw_gradient(&self) -> &wgpu::Buffer {
        &self.raw_grad
    }
    pub(crate) fn update_buffer(&self) -> &wgpu::Buffer {
        &self.update
    }
    pub fn set_proposal(&self, queue: &wgpu::Queue, delta: &[[f32; 4]]) -> Result<(), DatError> {
        if delta.len() != self.bp.inventory().vertices as usize {
            return Err(DatError::Shape);
        }
        if !positions_valid(delta) {
            return Err(DatError::Nonfinite);
        }
        queue.write_buffer(&self.update, 0, &points(delta));
        Ok(())
    }
    pub fn set_optimizer_witness(
        &self,
        queue: &wgpu::Queue,
        grad: &[[f32; 4]],
        scales: [[f32; 4]; 2],
    ) -> Result<(), DatError> {
        if grad.len() != self.bp.inventory().vertices as usize {
            return Err(DatError::Shape);
        }
        if !positions_valid(grad) || !positions_valid(&scales) {
            return Err(DatError::Nonfinite);
        }
        queue.write_buffer(&self.raw_grad, 0, &points(grad));
        queue.write_buffer(&self.scales, 0, &points(&scales));
        Ok(())
    }
    fn truncate(&self, enc: &mut wgpu::CommandEncoder) {
        let n = self.bp.inventory().vertices;
        self.init.encode(enc, n, &self.bp);
        self.vt.encode(enc, n, &self.bp);
        if let Some(ee) = &self.ee {
            ee.encode(enc, n, &self.bp);
        }
    }
    /// Real initial broadphase + truncation + apply. Candidate is unchanged
    /// until the accepted step; current/velocity are committed by finish.
    pub fn encode_prediction(&self, enc: &mut wgpu::CommandEncoder) {
        self.bp.encode(enc);
        self.truncate(enc);
        self.prediction
            .encode(enc, self.bp.inventory().vertices, &self.bp);
    }
    /// Optimization update after a prediction; recompute broadphase when the
    /// step plan calls for it. DAT reads the exact current candidate snapshot.
    pub fn encode_accept(&self, enc: &mut wgpu::CommandEncoder, rebuild_pairs: bool) {
        if rebuild_pairs {
            self.bp.encode(enc);
        }
        self.truncate(enc);
        let n = self.bp.inventory().vertices;
        self.accept.encode(enc, n, &self.bp);
        self.commit.encode(enc, n, &self.bp);
    }
    pub fn encode_finish(&self, enc: &mut wgpu::CommandEncoder) {
        self.finish
            .encode(enc, self.bp.inventory().vertices, &self.bp);
    }
    pub fn candidate(&self) -> &wgpu::Buffer {
        self.bp.candidate()
    }
    pub fn positions(&self) -> &wgpu::Buffer {
        &self.pos
    }
    pub fn velocity(&self) -> &wgpu::Buffer {
        &self.vel
    }
    pub fn last_gradient(&self) -> &wgpu::Buffer {
        &self.last_grad
    }
    pub fn last_update(&self) -> &wgpu::Buffer {
        &self.last_update
    }
    pub fn scales(&self) -> &wgpu::Buffer {
        &self.scales
    }
    pub fn fractions(&self) -> &wgpu::Buffer {
        &self.fractions
    }
    pub fn pairs(&self) -> &Broadphase {
        &self.bp
    }
}
