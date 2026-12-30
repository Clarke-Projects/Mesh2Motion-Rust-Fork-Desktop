//! Native physical prediction integrated with the previously qualified
//! Broadphase and Planar-DAT. This stage uses actual mass/pinned semantics:
//! position.w is source inverse/mass channel, velocity.w is pinned flag,
//! candidate.w is copied by prepare. No guessed substitution of mass for pin.
use crate::{
    broadphase::{group, init, pipeline, points, positions_valid, uniform, Mesh, Options},
    dat::{pack_settings, Dat, DatError, Settings},
};
const PHYS: &str = include_str!("../third_party/tiny_nedo/shaders/physics_grad.wgsl");
const STORE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
    .union(wgpu::BufferUsages::COPY_SRC)
    .union(wgpu::BufferUsages::COPY_DST);
#[derive(Clone, Copy)]
pub struct Dynamics<'a> {
    pub positions: &'a [[f32; 4]],
    pub velocity: &'a [[f32; 3]],
    pub pinned: &'a [bool],
    pub gravity: f32,
    pub damping: f32,
}
pub struct PreparedDynamics {
    dat: Dat,
    stages: [wgpu::BindGroup; 4],
    pipe: wgpu::ComputePipeline,
    inertial: wgpu::Buffer,
    pins: wgpu::Buffer,
    cap_set: wgpu::Buffer,
    pinned: Vec<bool>,
}
impl PreparedDynamics {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &Mesh<'_>,
        opts: Options,
        settings: Settings<'_>,
        state: Dynamics<'_>,
    ) -> Result<Self, DatError> {
        let inv = crate::broadphase::validate(mesh, opts)?;
        let n = inv.vertices as usize;
        if state.positions.len() != n || state.velocity.len() != n || state.pinned.len() != n {
            return Err(DatError::Shape);
        }
        if !positions_valid(state.positions)
            || state
                .velocity
                .iter()
                .flatten()
                .any(|v| !v.is_finite() || v.abs() > 100_000.)
            || state.positions.iter().any(|p| p[3] < 0.)
            || !state.gravity.is_finite()
            || !(0. ..=10000.).contains(&state.gravity)
            || !state.damping.is_finite()
            || !(0. ..=10000.).contains(&state.damping)
        {
            return Err(DatError::Parameters);
        }
        let (_, cap_words) = pack_settings(inv.vertices, inv.faces, opts.radius, settings)?;
        let dat = Dat::new(device, queue, mesh, opts, settings)?;
        let vel = state
            .velocity
            .iter()
            .zip(state.pinned)
            .map(|(v, &p)| [v[0], v[1], v[2], if p { 1. } else { 0. }])
            .collect::<Vec<_>>();
        queue.write_buffer(dat.positions(), 0, &points(state.positions));
        queue.write_buffer(dat.velocity(), 0, &points(&vel));
        queue.write_buffer(dat.candidate(), 0, &points(state.positions));
        let inertial = init(
            device,
            "inertial prediction",
            points(state.positions),
            STORE,
        );
        let pins = init(device, "kinematic targets", vec![0; 16 * n], STORE);
        // Full pinned 256-byte SimParams layout, only prepare's fields used.
        // Collider box deliberately disabled; do not imply unqualified box support.
        let mut sim = [0u32; 64];
        sim[..4].copy_from_slice(&[inv.vertices, inv.faces, 0, inv.edges]);
        sim[4] = settings.dt.to_bits();
        sim[5] = state.gravity.to_bits();
        sim[6] = state.damping.to_bits();
        sim[14] = opts.radius.to_bits();
        sim[24..28].copy_from_slice(&settings.sphere.map(f32::to_bits));
        sim[54] = settings.capsules.len() as u32;
        sim[55] = 1;
        sim[63] = settings.floor.to_bits();
        let sim = uniform(device, "preparation SimParams", sim);
        let caps = uniform(device, "preparation CapsuleSet", cap_words);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned ballistic predictor"),
            source: wgpu::ShaderSource::Wgsl(PHYS.into()),
        });
        let pipe = pipeline(device, &module, "prepare_step");
        let stages = [
            group(device, &pipe, 0, &[(0, &sim)]),
            group(
                device,
                &pipe,
                1,
                &[
                    (0, dat.positions()),
                    (1, dat.velocity()),
                    (2, &inertial),
                    (3, dat.candidate()),
                    (5, dat.update_buffer()),
                ],
            ),
            group(device, &pipe, 2, &[]),
            group(device, &pipe, 3, &[(0, &caps), (1, &pins)]),
        ];
        Ok(Self {
            dat,
            stages,
            pipe,
            inertial,
            pins,
            cap_set: caps,
            pinned: state.pinned.to_vec(),
        })
    }
    /// Explicit world-space pin targets. W is either 0 (unchanged) or 1
    /// (active). Reject an active target for a free vertex.
    pub fn set_pins(&self, queue: &wgpu::Queue, targets: &[[f32; 4]]) -> Result<(), DatError> {
        if targets.len() != self.pinned.len() {
            return Err(DatError::Shape);
        }
        if !positions_valid(targets)
            || targets
                .iter()
                .zip(&self.pinned)
                .any(|(t, &p)| t[3] != 0. && (t[3] != 1. || !p))
        {
            return Err(DatError::Parameters);
        }
        queue.write_buffer(&self.pins, 0, &points(targets));
        Ok(())
    }
    pub fn encode_prediction(&self, enc: &mut wgpu::CommandEncoder) {
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("actual prepare_step"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipe);
            for (i, g) in self.stages.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups((self.pinned.len() as u32).div_ceil(64), 1, 1);
        }
        // Exactly the same actual shared candidate, predicted displacement,
        // pair snapshot and DAT truncation; no staging/readback.
        self.dat.encode_prediction(enc);
    }
    pub fn dat(&self) -> &Dat {
        &self.dat
    }
    pub(crate) fn cap_set(&self) -> &wgpu::Buffer {
        &self.cap_set
    }
    pub fn inertia(&self) -> &wgpu::Buffer {
        &self.inertial
    }
}
