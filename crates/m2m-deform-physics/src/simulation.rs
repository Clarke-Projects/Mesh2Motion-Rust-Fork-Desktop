//! Typed optional native simulation API. Source geometry is copied into a
//! bounded preprocessed scene; no conformance-pack parser, host JS, implicit
//! filesystem access or source mesh mutation. The exact qualified reference
//! kernels, prepared state, GPU broadphase and DAT are reused. The app still
//! needs a real opt-in geometry/attachment/renderer/bake adapter.
use crate::{
    broadphase::{words, Options},
    dat::{Capsule, DatError, Settings},
    forward::{ForwardError, NedoForward},
    gradient::{ContactPasses, GradientError, ReferenceGradient, SimParameters},
    intrinsic_rod_bend::IntrinsicBendDomain,
    intrinsic_rod_scatter::{self, IntrinsicScatterError},
    mesh_build::{
        build_cloth, build_rods, build_tets, ClothOptions, MeshData, MeshError, RodChainRows,
        RodInitialShape, RodMeshData, RodMeshError, RodMeshInput, TetOptions,
    },
    prepare::{Dynamics, PreparedDynamics},
    rod::{Bend, RodError, RodInput, Segment},
    rod_strain::{AxialStrainError, AxialStrainLimits, AxialStrainMonitor},
    step::StepPlan,
};
use std::sync::Arc;
#[derive(Clone, Copy, Debug)]
pub struct Collider {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub radius: f32,
    pub velocity: [f32; 3],
}
impl Collider {
    fn row(self) -> [f32; 12] {
        [
            self.start[0],
            self.start[1],
            self.start[2],
            self.radius,
            self.end[0],
            self.end[1],
            self.end[2],
            0.,
            self.velocity[0],
            self.velocity[1],
            self.velocity[2],
            0.,
        ]
    }
    fn capsule(self) -> Capsule {
        Capsule {
            start: self.start,
            end: self.end,
            radius: self.radius,
        }
    }
    fn valid(self) -> bool {
        self.row()
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 100_000.)
            && self.radius >= 0.
    }
}
#[derive(Clone, Debug)]
pub struct Config {
    pub frame_dt: f32,
    pub substeps: u32,
    pub iterations: u32,
    pub gravity: f32,
    pub damping: f32,
    pub cloth_mu: f32,
    pub cloth_ka: f32,
    pub contact_radius: f32,
    pub contact_stiffness: f32,
    pub friction: f32,
    pub query_radius: f32,
    pub sdf_stiffness: f32,
    pub floor: f32,
    pub sphere: [f32; 4],
    pub sphere_velocity: [f32; 3],
    pub wind: [f32; 3],
    pub wind_drag: f32,
    pub warp: f32,
    pub weft: f32,
    pub wind_lift: f32,
    pub edge_contact: bool,
    pub capsules: Vec<Collider>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            frame_dt: 1. / 60.,
            substeps: 2,
            iterations: 8,
            gravity: 9.81,
            damping: 0.3,
            cloth_mu: 30.,
            cloth_ka: 30.,
            contact_radius: 0.012,
            contact_stiffness: 1.8e4,
            friction: 0.35,
            query_radius: 0.036,
            sdf_stiffness: 5e4,
            floor: 0.,
            sphere: [0., -10., 0., 0.],
            sphere_velocity: [0.; 3],
            wind: [0.; 3],
            wind_drag: 0.,
            warp: 1.,
            weft: 1.,
            wind_lift: 0.35,
            edge_contact: true,
            capsules: vec![],
        }
    }
}
/// Actual GPU snapshots for a refused hard attachment. Fraction and blocked
/// flag refer to initial DAT acceptance, not a later unrelated iteration.
#[derive(Clone, Debug)]
pub struct PinConstraintFailure {
    pub frame: u32,
    pub substep: u32,
    pub simulation_vertex: usize,
    pub previous: [f32; 3],
    pub target: [f32; 3],
    pub budgeted_update: [f32; 3],
    pub prediction: [f32; 3],
    pub committed: [f32; 3],
    pub prediction_fraction: f32,
    pub prediction_blocked: bool,
    pub prediction_pairs: [u32; 2],
    pub prediction_error_m: f64,
    pub committed_error_m: f64,
}
/// Exact accepted pose samples at EACH physical substep. No same end target
/// repeated at the start of a frame, no interpolation of bone transforms.
#[derive(Clone, Debug)]
pub struct ReviewedSubstep {
    pub pin_targets: Vec<[f32; 4]>,
    pub capsules: Vec<Collider>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RodStateField {
    Position,
    Velocity,
    Mass,
    PinFlag,
    Gradient,
    Candidate,
    Inertia,
    Proposal,
    OptimizerScale,
}
#[derive(Debug)]
pub enum SimulationError {
    Mesh(MeshError),
    RodMesh(RodMeshError),
    Rod(RodError),
    IntrinsicRod(IntrinsicScatterError),
    RodRestLawMismatch,
    /// First qualified rod-only candidate deliberately has no strand EE
    /// claim. Requesting this unqualified mode must not silently disable it.
    RodEdgeContactUnsupported,
    RodFlowMismatch,
    RodMassRange(usize),
    RodPoisoned,
    RodAxialStrainAdmission(AxialStrainError),
    RodAxialStrain {
        frame: u32,
        substep: u32,
        detail: AxialStrainError,
    },
    RodState {
        frame: u32,
        substep: u32,
        particle: usize,
        iteration: Option<u32>,
        field: RodStateField,
    },
    Prepare(DatError),
    Gradient(GradientError),
    Forward(ForwardError),
    InvalidConfig,
    ResourceLimit,
    FrameInput,
    PinConstraint(Box<PinConstraintFailure>),
    Readback,
}
impl From<MeshError> for SimulationError {
    fn from(x: MeshError) -> Self {
        Self::Mesh(x)
    }
}
impl From<RodMeshError> for SimulationError {
    fn from(x: RodMeshError) -> Self {
        Self::RodMesh(x)
    }
}
impl From<RodError> for SimulationError {
    fn from(x: RodError) -> Self {
        Self::Rod(x)
    }
}
impl From<IntrinsicScatterError> for SimulationError {
    fn from(x: IntrinsicScatterError) -> Self {
        Self::IntrinsicRod(x)
    }
}
impl From<DatError> for SimulationError {
    fn from(x: DatError) -> Self {
        Self::Prepare(x)
    }
}
impl From<GradientError> for SimulationError {
    fn from(x: GradientError) -> Self {
        Self::Gradient(x)
    }
}
impl From<ForwardError> for SimulationError {
    fn from(x: ForwardError) -> Self {
        Self::Forward(x)
    }
}
impl Config {
    fn validate(&self) -> Result<(), SimulationError> {
        fn in_range(x: f32, lo: f32, hi: f32) -> bool {
            x.is_finite() && (lo..=hi).contains(&x)
        }
        if !in_range(self.frame_dt, 1e-4, 0.2)
            || !(1..=16).contains(&self.substeps)
            || !(1..=32).contains(&self.iterations)
            || !in_range(self.gravity, 0., 1000.)
            || !in_range(self.damping, 0., 1000.)
            || !in_range(self.cloth_mu, 0., 1e6)
            || !in_range(self.cloth_ka, 0., 1e6)
            || !in_range(self.contact_radius, 1e-5, 10.)
            || !in_range(self.query_radius, self.contact_radius, 100.)
            || !in_range(self.contact_stiffness, 0., 1e7)
            || !in_range(self.sdf_stiffness, 0., 1e7)
            || !in_range(self.friction, 0., 10.)
            || !in_range(self.floor, -100_000., 100_000.)
            || !self
                .sphere
                .iter()
                .chain(&self.sphere_velocity)
                .chain(&self.wind)
                .all(|&x| in_range(x, -100_000., 100_000.))
            || self.sphere[3] < 0.
            || !in_range(self.wind_drag, 0., 1000.)
            || !in_range(self.wind_lift, 0., 1000.)
            || !in_range(self.warp, 0., 1000.)
            || !in_range(self.weft, 0., 1000.)
            || self.capsules.len() > 32
            || self.capsules.iter().any(|c| !c.valid())
        {
            return Err(SimulationError::InvalidConfig);
        }
        Ok(())
    }
    fn sub_dt(&self) -> f32 {
        (f64::from(self.frame_dt) / f64::from(self.substeps)) as f32
    }
}
/// Immutable admitted rod metadata, retained across reset. Shared MeshData
/// remains the sole source of initial particle positions and topology.
struct RodRuntimeData {
    chains: Vec<RodChainRows>,
    segments: Vec<Segment>,
    bends: Vec<Bend>,
    wind_drag: [f32; 4],
    initial_shape: RodInitialShape,
    intrinsic: Option<OwnedIntrinsicRodMaterial>,
    strain: Option<AxialStrainMonitor>,
}
#[derive(Clone, Debug)]
struct OwnedIntrinsicRodMaterial {
    flexural_rigidity_nm2: Vec<f64>,
    domain: IntrinsicBendDomain,
}
/// Explicit per-bend flexural rigidity B (N*m^2), in source chain and ordered
/// consecutive triple order (the same bend ranges exposed by chains()).
/// No implicit fluid, damping, gravity, material or torsion preset.
#[derive(Clone, Copy, Debug)]
pub struct IntrinsicRodMaterial<'a> {
    pub flexural_rigidity_nm2: &'a [f64],
    pub domain: IntrinsicBendDomain,
}
impl RodRuntimeData {
    fn input<'a>(&'a self, mesh: &'a MeshData, velocities: &'a [[f32; 4]]) -> RodInput<'a> {
        RodInput {
            positions: &mesh.positions,
            velocities,
            segments: &self.segments,
            bends: &self.bends,
            wind_drag: self.wind_drag,
        }
    }
}

/// Exact stationary certificate for the explicitly disjoint rod graph.
/// No epsilon: every particle in a chain must have zero force/velocity and
/// unchanged current, predicted and inertial coordinates. Only external
/// point SDF no-contact profile is eligible (sphere off, no capsules, floor
/// outside contact radius); moving/loaded/contact chains remain unmodified.
fn stationary_rod_mask(
    chains: &[RodChainRows],
    position: &[[f32; 4]],
    candidate: &[[f32; 4]],
    inertia: &[[f32; 4]],
    velocity: &[[f32; 4]],
    gradient: &[[f32; 4]],
    config: &Config,
) -> Vec<bool> {
    let mut mask = vec![false; position.len()];
    if config.sphere[3] != 0. || !config.capsules.is_empty() || config.edge_contact {
        return mask;
    }
    for chain in chains {
        let settled = chain.particles.iter().all(|&particle| {
            let i = particle as usize;
            position[i][..3] == candidate[i][..3]
                && position[i][..3] == inertia[i][..3]
                && velocity[i][..3] == [0.; 3]
                && gradient[i][..3] == [0.; 3]
                && config.contact_radius - (candidate[i][1] - config.floor) <= 0.
        });
        if settled {
            for &particle in &chain.particles {
                mask[particle as usize] = true;
            }
        }
    }
    mask
}

fn readback_rows(
    device: &wgpu::Device,
    staging: &wgpu::Buffer,
) -> Result<Vec<[f32; 4]>, SimulationError> {
    let slice = staging.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::Maintain::Wait);
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| SimulationError::Readback)?
        .map_err(|_| SimulationError::Readback)?;
    let mapping = slice.get_mapped_range();
    let result = mapping
        .as_chunks::<16>()
        .0
        .iter()
        .map(|b| {
            std::array::from_fn(|i| {
                f32::from_le_bytes(b[4 * i..4 * i + 4].try_into().expect("fixed row"))
            })
        })
        .collect();
    drop(mapping);
    staging.unmap();
    Ok(result)
}

/// Runtime scene owns its immutable source mesh and exact admitted settings.
/// Advance submits exactly one deterministic frame on its owning queue;
/// export/replay callers provide actual world-space pin targets for each
/// frame. An unsupported input is refused before any frame update.
pub struct NativeSimulation {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    mesh: Arc<MeshData>,
    rod: Option<Arc<RodRuntimeData>>,
    config: Config,
    dynamics: PreparedDynamics,
    gradient: ReferenceGradient,
    contact: ContactPasses,
    forward: NedoForward,
    frame: u32,
}
impl NativeSimulation {
    pub fn from_cloth(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        positions: &[[f32; 3]],
        faces: &[[u32; 3]],
        pinned: &[bool],
        material: ClothOptions,
        config: Config,
    ) -> Result<Self, SimulationError> {
        config.validate()?;
        let mesh = build_cloth(positions, faces, pinned, material)?;
        Self::from_mesh(device, queue, Arc::new(mesh), config)
    }
    pub fn from_tets(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        positions: &[[f32; 3]],
        tets: &[[u32; 4]],
        pinned: &[bool],
        material: TetOptions,
        config: Config,
    ) -> Result<Self, SimulationError> {
        config.validate()?;
        let mesh = build_tets(positions, tets, pinned, material)?;
        Self::from_mesh(device, queue, Arc::new(mesh), config)
    }
    fn from_mesh(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        mesh: Arc<MeshData>,
        config: Config,
    ) -> Result<Self, SimulationError> {
        Self::from_mesh_with_rod(device, queue, mesh, config, None)
    }
    fn from_mesh_with_rod(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        mesh: Arc<MeshData>,
        config: Config,
        rod: Option<Arc<RodRuntimeData>>,
    ) -> Result<Self, SimulationError> {
        // Initial runtime cap is deliberately conservative; larger scenes
        // need separate resource/scene admission. No silent decimation.
        let n = mesh.positions.len();
        if n > 65_536
            || mesh.faces.len() > 131_072
            || mesh.edges.len() > 131_072
            || mesh.tets.len() > 131_072
        {
            return Err(SimulationError::ResourceLimit);
        }
        let max_pairs = device
            .limits()
            .max_storage_buffer_binding_size
            .min(u32::try_from(device.limits().max_buffer_size).unwrap_or(u32::MAX))
            / 8;
        let capacity = |n: usize| (n as u32).saturating_mul(16).max(65536).min(max_pairs);
        let options = Options {
            radius: config.query_radius,
            exclude_one_ring: mesh.rest_excl_r2 > 0.,
            vt_capacity: capacity(n),
            ee_capacity: if config.edge_contact && !mesh.edges.is_empty() {
                capacity(mesh.edges.len())
            } else {
                0
            },
        };
        let capsules = config
            .capsules
            .iter()
            .copied()
            .map(Collider::capsule)
            .collect::<Vec<_>>();
        let m = mesh.broadphase_mesh();
        let velocity = vec![[0.; 3]; n];
        let dynamics = PreparedDynamics::new(
            &device,
            &queue,
            &m,
            options,
            Settings {
                dt: config.sub_dt(),
                floor: config.floor,
                sphere: config.sphere,
                capsules: &capsules,
            },
            Dynamics {
                positions: &mesh.positions,
                velocity: &velocity,
                pinned: &mesh.pinned,
                gravity: config.gravity,
                damping: config.damping,
            },
        )?;
        let inv = dynamics.dat().pairs().inventory();
        let par = SimParameters {
            dt: config.sub_dt(),
            gravity: config.gravity,
            damping: config.damping,
            mu: config.cloth_mu,
            ka: config.cloth_ka,
            contact_r: config.contact_radius,
            contact_k: config.contact_stiffness,
            friction: config.friction,
            query_radius: config.query_radius,
            rest_excl_r2: mesh.rest_excl_r2,
            sphere: config.sphere,
            sphere_vel: config.sphere_velocity,
            sdf_k: config.sdf_stiffness,
            wind: config.wind,
            wind_drag: config.wind_drag,
            warp: config.warp,
            weft: config.weft,
            wind_lift: config.wind_lift,
            floor: config.floor,
            has_pin: true,
        };
        let mut gradient = ReferenceGradient::from_typed_mesh(
            &device,
            &mesh,
            par,
            inv,
            config.capsules.iter().copied().map(Collider::row).collect(),
        )?;
        let contact = gradient.bind_contact(&device, dynamics.dat().pairs());
        if let Some(rod) = &rod {
            // Same initial position/source mass data and pin flags as
            // PreparedDynamics. Binding references persistent actual
            // gradient buffers; every iteration copies current GPU state.
            let initial_velocity = mesh
                .pinned
                .iter()
                .map(|&p| [0., 0., 0., if p { 1. } else { 0. }])
                .collect::<Vec<_>>();
            let input = rod.input(&mesh, &initial_velocity);
            if let Some(material) = &rod.intrinsic {
                gradient.attach_intrinsic_rod(
                    &device,
                    &queue,
                    &input,
                    &material.flexural_rigidity_nm2,
                    material.domain,
                    &contact,
                )?;
            } else {
                gradient.attach_rod(&device, &input)?;
            }
        }

        let forward = NedoForward::new(&device, &mesh.hierarchy())?;
        StepPlan {
            verts: inv.vertices,
            faces: inv.faces,
            hinges: mesh.hinges.len() as u32,
            edges: inv.edges,
            tets: mesh.tets.len() as u32,
            clusters: mesh.cluster_inv_size.len() as u32,
            supers: mesh.super_inv_size.len() as u32,
            substeps: config.substeps,
            iterations: config.iterations,
            broadphase_every: 4,
            buckets: inv.buckets,
            enable_ee: inv.ee_capacity > 0,
        }
        .encode()
        .map_err(|_| SimulationError::ResourceLimit)?;
        let s = 1e-4f64.ln() as f32;
        dynamics
            .dat()
            .set_optimizer_witness(&queue, &vec![[0.; 4]; n], [[s, s, s, 0.]; 2])?;
        Ok(Self {
            device,
            queue,
            mesh,
            rod,
            config,
            dynamics,
            gradient,
            contact,
            forward,
            frame: 0,
        })
    }
    /// None means the pins hold their current positions and the admitted
    /// capsule configuration is used. Pins must specify actual source vertex
    /// IDs by index. Capsule count is fixed for this admission; changed
    /// topology/count requires explicit rebuilding, not implicit fallback.
    pub fn advance(
        &mut self,
        targets: Option<&[[f32; 4]]>,
        capsules: Option<&[Collider]>,
    ) -> Result<(), SimulationError> {
        if self.frame >= 1_000_000 {
            return Err(SimulationError::ResourceLimit);
        }
        let caps = capsules.unwrap_or(&self.config.capsules);
        if caps.len() != self.config.capsules.len() || caps.iter().any(|c| !c.valid()) {
            return Err(SimulationError::FrameInput);
        }
        if let Some(t) = targets {
            if t.len() != self.mesh.pinned.len()
                || !crate::broadphase::positions_valid(t)
                || t.iter()
                    .zip(&self.mesh.pinned)
                    .any(|(t, &p)| t[3] != 0. && (t[3] != 1. || !p))
            {
                return Err(SimulationError::FrameInput);
            }
            self.dynamics.set_pins(&self.queue, t)?;
        } else {
            self.dynamics
                .set_pins(&self.queue, &vec![[0.; 4]; self.mesh.pinned.len()])?;
        }
        self.upload_capsules(caps);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("native deformable frame"),
            });
        for _ in 0..self.config.substeps {
            self.dynamics.encode_prediction(&mut enc);
            self.encode_optimization(&mut enc);
            self.dynamics.dat().encode_finish(&mut enc);
        }
        self.queue.submit(Some(enc.finish()));
        self.frame += 1;
        Ok(())
    }
    fn upload_capsules(&self, caps: &[Collider]) {
        let mut data = vec![0u32; 4 + 32 * 12];
        data[0] = caps.len() as u32;
        for (i, c) in caps.iter().copied().enumerate() {
            data[4 + i * 12..4 + (i + 1) * 12].copy_from_slice(&c.row().map(f32::to_bits));
        }
        let b = words(data);
        for dst in [
            self.dynamics.cap_set(),
            self.dynamics.dat().cap_set(),
            self.gradient.cap_set(),
        ] {
            self.queue.write_buffer(dst, 0, &b);
        }
    }
    fn encode_optimization(&self, enc: &mut wgpu::CommandEncoder) {
        self.encode_optimization_with_witness(enc, None);
    }
    fn encode_optimization_with_witness(
        &self,
        enc: &mut wgpu::CommandEncoder,
        witness: Option<(&wgpu::Buffer, u64)>,
    ) {
        for it in 0..self.config.iterations {
            let dat = self.dynamics.dat();
            if it % 4 == 0 {
                dat.pairs().encode(enc);
            }
            self.gradient
                .encode_coupled(enc, &self.dynamics, &self.contact);
            // Private rod qualification: retain each resolved gradient.
            // A later accumulator clear cannot hide an earlier NaN/flag.
            // GPU-to-GPU copy only; no readback during encoded optimization.
            if let Some((stage, offset)) = witness {
                let bytes = self.gradient.byte_len();
                enc.copy_buffer_to_buffer(
                    self.gradient.gradient(),
                    0,
                    stage,
                    offset + u64::from(it) * bytes,
                    bytes,
                );
            }
            self.forward
                .encode_coupled(enc, self.gradient.gradient(), dat);
            if let Some((stage, offset)) = witness {
                let bytes = self.gradient.byte_len();
                let iterations = u64::from(self.config.iterations);
                enc.copy_buffer_to_buffer(
                    dat.update_buffer(),
                    0,
                    stage,
                    offset + (iterations + u64::from(it)) * bytes,
                    bytes,
                );
            }
            dat.encode_accept(enc, false);
            if let Some((stage, offset)) = witness {
                let bytes = self.gradient.byte_len();
                let iterations = u64::from(self.config.iterations);
                enc.copy_buffer_to_buffer(
                    dat.candidate(),
                    0,
                    stage,
                    offset + (2 * iterations + u64::from(it)) * bytes,
                    bytes,
                );
            }
        }
    }
    /// Qualification-only strict rod path. Explicit GPU completion barriers
    /// preserve the accepted source optimizer on active rods, while refusing
    /// nonfinite resolved fields BEFORE forward and malformed proposals
    /// BEFORE DAT. An exact physically stationary disconnected chain never
    /// follows the learned optimizer's nonzero bias at zero residual.
    /// No blanket masking, no near-zero cutoff, no vendor/cloth/tet change.
    fn run_rod_optimization(
        &self,
        stage: &wgpu::Buffer,
        offset: u64,
        substep: u32,
    ) -> Result<(), SimulationError> {
        let rod = self.rod.as_ref().expect("strict rod path only");
        let dat = self.dynamics.dat();
        let n = self.mesh.positions.len();
        let bytes = self.gradient.byte_len();
        let iters = u64::from(self.config.iterations);
        let make = |label, size| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };
        let before = make("strict rod pre-forward fields", 5 * bytes);
        let proposal = make("strict rod proposal and scales", bytes + 32);
        let accepted = make("strict rod accepted candidate", bytes);
        let encoder = |label| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) })
        };
        let bounded = |v: [f32; 4]| v[..3].iter().all(|x| x.is_finite() && x.abs() <= 100_000.);
        for it in 0..self.config.iterations {
            let bad = |particle, field| SimulationError::RodState {
                frame: self.frame + 1,
                substep,
                particle,
                iteration: Some(it + 1),
                field,
            };
            let mut enc = encoder("strict rod resolved gradient");
            if it % 4 == 0 {
                dat.pairs().encode(&mut enc);
            }
            self.gradient
                .encode_coupled(&mut enc, &self.dynamics, &self.contact);
            for (j, buffer) in [
                dat.positions(),
                dat.candidate(),
                self.dynamics.inertia(),
                dat.velocity(),
                self.gradient.gradient(),
            ]
            .into_iter()
            .enumerate()
            {
                enc.copy_buffer_to_buffer(buffer, 0, &before, bytes * j as u64, bytes);
            }
            enc.copy_buffer_to_buffer(
                self.gradient.gradient(),
                0,
                stage,
                offset + u64::from(it) * bytes,
                bytes,
            );
            self.queue.submit(Some(enc.finish()));
            let b = readback_rows(&self.device, &before)?;
            let [position, candidate, inertia, velocity, gradient] = [
                &b[..n],
                &b[n..2 * n],
                &b[2 * n..3 * n],
                &b[3 * n..4 * n],
                &b[4 * n..5 * n],
            ];
            for i in 0..n {
                let pin = if self.mesh.pinned[i] { 1f32 } else { 0f32 };
                let mass = self.mesh.positions[i][3].to_bits();
                if !bounded(position[i]) {
                    return Err(bad(i, RodStateField::Position));
                }
                if !bounded(candidate[i]) {
                    return Err(bad(i, RodStateField::Candidate));
                }
                if !bounded(inertia[i]) {
                    return Err(bad(i, RodStateField::Inertia));
                }
                if !bounded(velocity[i]) {
                    return Err(bad(i, RodStateField::Velocity));
                }
                // Pinned grad_resolve converts any fixed-point flag to NaN.
                // All components including pin channel are checked here,
                // before submitting a learned forward dispatch.
                if !gradient[i].iter().all(|x| x.is_finite()) {
                    return Err(bad(i, RodStateField::Gradient));
                }
                if position[i][3].to_bits() != mass || inertia[i][3].to_bits() != mass {
                    return Err(bad(i, RodStateField::Mass));
                }
                if [candidate[i][3], velocity[i][3], gradient[i][3]]
                    .into_iter()
                    .any(|w| w.to_bits() != pin.to_bits())
                {
                    return Err(bad(i, RodStateField::PinFlag));
                }
            }
            let stationary = stationary_rod_mask(
                &rod.chains,
                position,
                candidate,
                inertia,
                velocity,
                gradient,
                &self.config,
            );
            let mut enc = encoder("strict rod genuine learned proposal");
            self.forward
                .encode_coupled(&mut enc, self.gradient.gradient(), dat);
            enc.copy_buffer_to_buffer(dat.update_buffer(), 0, &proposal, 0, bytes);
            enc.copy_buffer_to_buffer(dat.scales(), 0, &proposal, bytes, 32);
            // Existing witness now observes the original learned proposal,
            // not our correction, allowing exact zero-residual bias diagnosis.
            enc.copy_buffer_to_buffer(
                dat.update_buffer(),
                0,
                stage,
                offset + (iters + u64::from(it)) * bytes,
                bytes,
            );
            self.queue.submit(Some(enc.finish()));
            let p = readback_rows(&self.device, &proposal)?;
            if p[n..].iter().flatten().any(|x| !x.is_finite()) {
                return Err(bad(0, RodStateField::OptimizerScale));
            }
            let mut delta = p[..n].to_vec();
            for (i, d) in delta.iter_mut().enumerate() {
                let expected = if self.mesh.pinned[i] { 0f32 } else { 1f32 };
                if !bounded(*d) || d[3].to_bits() != expected.to_bits() {
                    return Err(bad(i, RodStateField::Proposal));
                }
                if stationary[i] {
                    d[..3].fill(0.);
                }
            }
            if stationary.iter().any(|&v| v) {
                // Preserve active rows bit-for-bit and existing free mask.
                dat.set_proposal(&self.queue, &delta)?;
            }
            let mut enc = encoder("strict rod DAT acceptance");
            dat.encode_accept(&mut enc, false);
            enc.copy_buffer_to_buffer(dat.candidate(), 0, &accepted, 0, bytes);
            enc.copy_buffer_to_buffer(
                dat.candidate(),
                0,
                stage,
                offset + (2 * iters + u64::from(it)) * bytes,
                bytes,
            );
            self.queue.submit(Some(enc.finish()));
            let actual = readback_rows(&self.device, &accepted)?;
            for i in 0..n {
                let pin = if self.mesh.pinned[i] { 1f32 } else { 0f32 };
                if !bounded(actual[i]) || actual[i][3].to_bits() != pin.to_bits() {
                    return Err(bad(i, RodStateField::Candidate));
                }
                // DAT must not displace a certified stationary chain (e.g.
                // unexpected SDF projection); refuse, don't override.
                if stationary[i] && actual[i][..3] != candidate[i][..3] {
                    return Err(bad(i, RodStateField::Candidate));
                }
            }
        }
        Ok(())
    }

    /// Strict private path. Every intermediate kinematic target is supplied
    /// by actual accepted animation FK, applied through normal DAT, then
    /// measured immediately after prediction and after commit. If DAT rejects
    /// any pin, return precise refusal. Never forcibly set a clipped pin or
    /// skip contact certification; caller must discard/reset private state.
    /// Original reference/low-level advance behavior remains unchanged.
    pub fn advance_reviewed(
        &mut self,
        substeps: &[ReviewedSubstep],
    ) -> Result<(), SimulationError> {
        const PIN_EPS_M: f64 = 1e-5; // existing host tolerance, not relaxed
        let n = self.mesh.pinned.len();
        if self.frame >= 1_000_000
            || n > 16_384
            || substeps.len() != self.config.substeps as usize
            || substeps.iter().any(|d| {
                d.pin_targets.len() != n
                    || !crate::broadphase::positions_valid(&d.pin_targets)
                    || d.pin_targets
                        .iter()
                        .zip(&self.mesh.pinned)
                        .any(|(t, &p)| t[3] != if p { 1. } else { 0. })
                    || d.capsules.len() != self.config.capsules.len()
                    || d.capsules.iter().any(|c| !c.valid())
            })
        {
            return Err(SimulationError::FrameInput);
        }
        let rows = (n as u64) * 16;
        let frac = (n as u64) * 4;
        let tail = rows * 4 + frac + 8;
        let rod_diagnostics = self.rod.is_some();
        let velocity_offset = tail + rows;
        let grad_offset = velocity_offset + rows;
        let size = if rod_diagnostics {
            grad_offset + rows * 3 * u64::from(self.config.iterations)
        } else {
            tail + rows
        };
        if rod_diagnostics && size > self.device.limits().max_buffer_size {
            return Err(SimulationError::ResourceLimit);
        }
        let stage = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("reviewed exact kinematic pin witness"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        for (substep, d) in substeps.iter().enumerate() {
            // A separate submitted encoder is required: queue.write_buffer
            // cannot change a buffer between passes in a single submission.
            self.dynamics.set_pins(&self.queue, &d.pin_targets)?;
            self.upload_capsules(&d.capsules);
            let mut enc = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("reviewed cloth exact kinematic substep"),
                });
            self.dynamics.encode_prediction(&mut enc);
            let dat = self.dynamics.dat();
            for (i, b) in [
                dat.positions(),
                dat.candidate(),
                dat.update_buffer(),
                dat.pairs().snapshot(),
            ]
            .into_iter()
            .enumerate()
            {
                enc.copy_buffer_to_buffer(b, 0, &stage, rows * i as u64, rows);
            }
            enc.copy_buffer_to_buffer(dat.fractions(), 0, &stage, rows * 4, frac);
            enc.copy_buffer_to_buffer(dat.pairs().counts(), 0, &stage, rows * 4 + frac, 8);
            if rod_diagnostics {
                self.queue.submit(Some(enc.finish()));
                self.run_rod_optimization(&stage, grad_offset, substep as u32 + 1)?;
                enc = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("reviewed rod commit after validated optimizer iterations"),
                    });
            } else {
                self.encode_optimization(&mut enc);
            }
            self.dynamics.dat().encode_finish(&mut enc);
            enc.copy_buffer_to_buffer(dat.positions(), 0, &stage, tail, rows);
            if rod_diagnostics {
                enc.copy_buffer_to_buffer(dat.velocity(), 0, &stage, velocity_offset, rows);
            }
            self.queue.submit(Some(enc.finish()));
            let slice = stage.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = self.device.poll(wgpu::Maintain::Wait);
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| SimulationError::Readback)?
                .map_err(|_| SimulationError::Readback)?;
            let mapping = slice.get_mapped_range();
            let row = |off: u64, i: usize| -> [f32; 3] {
                std::array::from_fn(|k| {
                    f32::from_le_bytes(
                        mapping[off as usize + i * 16 + k * 4..off as usize + i * 16 + k * 4 + 4]
                            .try_into()
                            .expect("validated diagnostic extent"),
                    )
                })
            };
            let word = |off: usize| {
                u32::from_le_bytes(
                    mapping[off..off + 4]
                        .try_into()
                        .expect("validated diagnostic word"),
                )
            };
            let distance = |a: [f32; 3], b: [f32; 3]| {
                a.iter()
                    .zip(b)
                    .map(|(a, b)| (f64::from(*a) - f64::from(b)).powi(2))
                    .sum::<f64>()
                    .sqrt()
            };
            let mut failure = None;
            for (i, &pinned) in self.mesh.pinned.iter().enumerate() {
                if !pinned {
                    continue;
                }
                let target = [
                    d.pin_targets[i][0],
                    d.pin_targets[i][1],
                    d.pin_targets[i][2],
                ];
                let prediction = row(rows, i);
                let committed = row(tail, i);
                let pe = distance(prediction, target);
                let ce = distance(committed, target);
                let previous = row(0, i);
                let update = row(rows * 2, i);
                let fraction = f32::from_bits(word((rows * 4) as usize + i * 4));
                let blocked = word((rows * 3) as usize + i * 16 + 12) != 0;
                // Accept exact Float32 target, or only the representable
                // arithmetic result of an entirely untruncated target ray.
                // Never accept a partially clipped pin merely because the
                // residual falls under the old aggregate host epsilon.
                let delta: [f32; 3] = std::array::from_fn(|k| target[k] - previous[k]);
                let full: [f32; 3] = std::array::from_fn(|k| previous[k] + delta[k]);
                let exact = prediction == target
                    || (!blocked && fraction == 1. && update == delta && prediction == full);
                if !exact
                    || committed != prediction
                    || !pe.is_finite()
                    || !ce.is_finite()
                    || pe > PIN_EPS_M
                    || ce > PIN_EPS_M
                {
                    let w = PinConstraintFailure {
                        frame: self.frame + 1,
                        substep: substep as u32 + 1,
                        simulation_vertex: i,
                        previous,
                        target,
                        budgeted_update: update,
                        prediction,
                        committed,
                        prediction_fraction: fraction,
                        prediction_blocked: blocked,
                        prediction_pairs: [
                            word((rows * 4 + frac) as usize),
                            word((rows * 4 + frac) as usize + 4),
                        ],
                        prediction_error_m: pe,
                        committed_error_m: ce,
                    };
                    failure = Some(w);
                    break;
                }
            }
            // The common strict path above certifies hard pins. A rod-only
            // candidate additionally refuses any nonfinite free-particle
            // state or resolved gradient in any optimizer iteration.
            if rod_diagnostics
                && self.frame == 0
                && std::env::var_os("M2M_DIAGNOSTIC_STATIONARY_ROD").is_some()
            {
                let iters = u64::from(self.config.iterations);
                for i in 0..n {
                    eprintln!("ROD_WITNESS substep={} particle={} pin={} pos={:?} predicted={:?} final={:?} velocity={:?}", substep+1,i,self.mesh.pinned[i],row(0,i),row(rows,i),row(tail,i),row(velocity_offset,i));
                    for it in 0..iters {
                        let grad = row(grad_offset + rows * it, i);
                        let update = row(grad_offset + rows * (iters + it), i);
                        let after = row(grad_offset + rows * (2 * iters + it), i);
                        eprintln!("ROD_WITNESS substep={} particle={} iteration={} gradient={grad:?} update={update:?} accepted={after:?}",substep+1,i,it+1);
                    }
                }
            }
            let mut rod_failure = None;
            if rod_diagnostics {
                let bad = |particle, iteration, field| SimulationError::RodState {
                    frame: self.frame + 1,
                    substep: substep as u32 + 1,
                    particle,
                    iteration,
                    field,
                };
                for i in 0..n {
                    let bounded =
                        |v: [f32; 3]| v.iter().all(|x| x.is_finite() && x.abs() <= 100_000.);
                    let flags = (if self.mesh.pinned[i] { 1f32 } else { 0f32 }).to_bits();
                    let read_w = |offset: u64| word(offset as usize + i * 16 + 12);
                    let problem = if !bounded(row(tail, i)) {
                        Some(bad(i, None, RodStateField::Position))
                    } else if !bounded(row(velocity_offset, i)) {
                        Some(bad(i, None, RodStateField::Velocity))
                    } else if read_w(tail) != self.mesh.positions[i][3].to_bits() {
                        Some(bad(i, None, RodStateField::Mass))
                    } else if read_w(velocity_offset) != flags {
                        Some(bad(i, None, RodStateField::PinFlag))
                    } else {
                        (0..self.config.iterations).find_map(|it| {
                            let off = grad_offset + rows * u64::from(it);
                            if !row(off, i).iter().all(|x| x.is_finite()) {
                                Some(bad(i, Some(it + 1), RodStateField::Gradient))
                            } else if read_w(off) != flags {
                                Some(bad(i, Some(it + 1), RodStateField::PinFlag))
                            } else {
                                None
                            }
                        })
                    };
                    if problem.is_some() {
                        rod_failure = problem;
                        break;
                    }
                }
            }
            // The optional explicitly reviewed strain policy checks the
            // actual committed GPU state at EVERY physical substep. No
            // project/clamp/replacement or change to the original optimizer.
            if failure.is_none() && rod_failure.is_none() {
                if let Some(monitor) = self.rod.as_ref().and_then(|r| r.strain.as_ref()) {
                    if let Err(detail) = monitor.inspect(n, |i| row(tail, i).map(f64::from)) {
                        rod_failure = Some(SimulationError::RodAxialStrain {
                            frame: self.frame + 1,
                            substep: substep as u32 + 1,
                            detail,
                        });
                    }
                }
            }
            drop(mapping);
            stage.unmap();
            if let Some(w) = failure {
                return Err(SimulationError::PinConstraint(Box::new(w)));
            }
            if let Some(e) = rod_failure {
                return Err(e);
            }
        }
        self.frame += 1;
        Ok(())
    }
    /// A deterministic restart recreates the admitted solver state. Only
    /// replace after success; original source and prior instance unchanged
    /// if admission fails. Replaying a seek must supply the same driver
    /// targets and colliders for all preceding frames.
    pub fn reset(&mut self) -> Result<(), SimulationError> {
        let replacement = Self::from_mesh_with_rod(
            self.device.clone(),
            self.queue.clone(),
            self.mesh.clone(),
            self.config.clone(),
            self.rod.clone(),
        )?;
        *self = replacement;
        Ok(())
    }
    pub fn positions(&self) -> &wgpu::Buffer {
        self.dynamics.dat().positions()
    }
    pub fn frame(&self) -> u32 {
        self.frame
    }
    pub fn mesh(&self) -> &MeshData {
        &self.mesh
    }
}

/// Pure typed rod admission, no GPU resources; used by constructor and
/// CPU tests. Rod graph remains independently available without runtime caps.
fn prepare_rod_runtime(
    input: RodMeshInput<'_>,
    config: &Config,
) -> Result<(MeshData, RodRuntimeData), SimulationError> {
    if input.initial_shape == RodInitialShape::IntrinsicReviewedRest {
        return Err(SimulationError::RodRestLawMismatch);
    }
    prepare_rod_runtime_common(input, config)
}
fn prepare_intrinsic_rod_runtime(
    input: RodMeshInput<'_>,
    config: &Config,
    material: IntrinsicRodMaterial<'_>,
) -> Result<(MeshData, RodRuntimeData), SimulationError> {
    // Require explicit intrinsic natural rest and zero original bend
    // coefficients: those coefficients are different units and must never
    // coexist with, or become, intrinsic flexural rigidity.
    if input.initial_shape != RodInitialShape::IntrinsicReviewedRest
        || input
            .chains
            .iter()
            .flat_map(|x| x.bend_stiffness)
            .any(|&v| v != 0.)
    {
        return Err(SimulationError::RodRestLawMismatch);
    }
    let (mesh, mut rod) = prepare_rod_runtime_common(input, config)?;
    let velocities = vec![[0.; 4]; mesh.positions.len()];
    intrinsic_rod_scatter::validate_material(
        &rod.input(&mesh, &velocities),
        material.flexural_rigidity_nm2,
        material.domain,
    )?;
    rod.intrinsic = Some(OwnedIntrinsicRodMaterial {
        flexural_rigidity_nm2: material.flexural_rigidity_nm2.to_vec(),
        domain: material.domain,
    });
    Ok((mesh, rod))
}
fn prepare_rod_runtime_common(
    input: RodMeshInput<'_>,
    config: &Config,
) -> Result<(MeshData, RodRuntimeData), SimulationError> {
    config.validate()?;
    // First rod-only candidate has no qualified strand-edge contact.
    // Keep explicit point SDF probes in the shared dynamics, but never
    // advertise continuous rod collision or silently switch EE off.
    if config.edge_contact {
        return Err(SimulationError::RodEdgeContactUnsupported);
    }
    let flow = [
        config.wind[0],
        config.wind[1],
        config.wind[2],
        config.wind_drag,
    ];
    if flow.map(f32::to_bits) != input.wind_drag.map(f32::to_bits) {
        return Err(SimulationError::RodFlowMismatch);
    }
    // The strict diagnostic path has a smaller explicit particle budget.
    // Reject upfront rather than allocate a rod which cannot advance.
    if input.positions.len() > 16_384 {
        return Err(SimulationError::ResourceLimit);
    }
    let RodMeshData {
        mesh,
        chains,
        segments,
        bends,
        wind_drag,
        initial_shape,
    } = build_rods(input)?;
    let sub_dt = config.sub_dt();
    let inverse_dt2 = 1. / (sub_dt * sub_dt);
    for (i, row) in mesh.positions.iter().enumerate() {
        let mass = row[3];
        let inertial = mass * inverse_dt2;
        if !mass.is_normal() || !inertial.is_normal() || !(mass * config.gravity).is_finite() {
            return Err(SimulationError::RodMassRange(i));
        }
    }
    let rod = RodRuntimeData {
        chains,
        segments,
        bends,
        wind_drag,
        initial_shape,
        intrinsic: None,
        strain: None,
    };
    Ok((mesh, rod))
}

/// Explicit rod-only candidate using the same PreparedDynamics, shared
/// ReferenceGradient, NedoForward and DAT step as the existing runtime.
/// Optional explicit intrinsic rest-angle law; no automatic skeletal driving,
/// director/twist or whole-strand collision qualification is implied. The normal cloth/tet constructor and advance
/// paths remain unchanged. Hide generic frame advance and raw state after a
/// failed partial substep; replay is caller-owned fixed-time evidence.
pub struct NativeRodSimulation {
    simulation: NativeSimulation,
    rod: Arc<RodRuntimeData>,
    poisoned: bool,
}
impl NativeRodSimulation {
    pub fn from_rods(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        input: RodMeshInput<'_>,
        config: Config,
    ) -> Result<Self, SimulationError> {
        let (mesh, rod) = prepare_rod_runtime(input, &config)?;
        let rod = Arc::new(rod);
        let simulation = NativeSimulation::from_mesh_with_rod(
            device,
            queue,
            Arc::new(mesh),
            config,
            Some(rod.clone()),
        )?;
        Ok(Self {
            simulation,
            rod,
            poisoned: false,
        })
    }
    /// Optional independently admitted curved natural-rest material, using
    /// the identical strict pre-forward and pre-DAT validation/chain-local
    /// stationary guard. No installed owner route or automatic motion.
    pub fn from_intrinsic_rods(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        input: RodMeshInput<'_>,
        config: Config,
        material: IntrinsicRodMaterial<'_>,
    ) -> Result<Self, SimulationError> {
        let (mesh, rod) = prepare_intrinsic_rod_runtime(input, &config, material)?;
        let rod = Arc::new(rod);
        let simulation = NativeSimulation::from_mesh_with_rod(
            device,
            queue,
            Arc::new(mesh),
            config,
            Some(rod.clone()),
        )?;
        Ok(Self {
            simulation,
            rod,
            poisoned: false,
        })
    }

    /// Optional explicit axial-strain acceptance in addition to the actual
    /// intrinsic runtime. The caller must review the material and limits;
    /// unreviewed existing reference constructors remain unchanged. A
    /// violating GPU commit is refused and poisons this private instance.
    pub fn from_intrinsic_rods_with_axial_review(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        input: RodMeshInput<'_>,
        config: Config,
        material: IntrinsicRodMaterial<'_>,
        limits: AxialStrainLimits,
    ) -> Result<Self, SimulationError> {
        let (mesh, mut rod) = prepare_intrinsic_rod_runtime(input, &config, material)?;
        let pairs = rod.segments.iter().map(|s| s.nodes).collect::<Vec<_>>();
        rod.strain = Some(
            AxialStrainMonitor::from_rest(&mesh.positions, &pairs, limits)
                .map_err(SimulationError::RodAxialStrainAdmission)?,
        );
        let rod = Arc::new(rod);
        let simulation = NativeSimulation::from_mesh_with_rod(
            device, queue, Arc::new(mesh), config, Some(rod.clone()),
        )?;
        Ok(Self { simulation, rod, poisoned: false })
    }
    /// Same immutable metric for independent decoded baked-pose samples.
    pub fn axial_strain_monitor(&self) -> Option<&AxialStrainMonitor> {
        self.rod.strain.as_ref()
    }

    /// Exact actual externally provided targets at every physical substep.
    /// Any post-preflight failure blocks access to private partial state.
    pub fn advance_reviewed(
        &mut self,
        substeps: &[ReviewedSubstep],
    ) -> Result<(), SimulationError> {
        if self.poisoned {
            return Err(SimulationError::RodPoisoned);
        }
        match self.simulation.advance_reviewed(substeps) {
            Ok(()) => Ok(()),
            Err(e) => {
                // FrameInput is checked completely before allocation or queue
                // writes. All other failures conservatively poison the state.
                if !matches!(e, SimulationError::FrameInput) {
                    self.poisoned = true;
                }
                Err(e)
            }
        }
    }
    /// Recreate the same admitted graph/pass/state. No source mutation, no
    /// implicit keyframe replay; caller supplies the same actual driver stream.
    pub fn reset(&mut self) -> Result<(), SimulationError> {
        self.simulation.reset()?;
        self.poisoned = false;
        Ok(())
    }
    pub fn positions(&self) -> Result<&wgpu::Buffer, SimulationError> {
        if self.poisoned {
            return Err(SimulationError::RodPoisoned);
        }
        Ok(self.simulation.positions())
    }
    pub fn frame(&self) -> u32 {
        self.simulation.frame()
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    pub fn mesh(&self) -> &MeshData {
        self.simulation.mesh()
    }
    pub fn chains(&self) -> &[RodChainRows] {
        &self.rod.chains
    }
    pub fn initial_shape(&self) -> RodInitialShape {
        self.rod.initial_shape
    }
}

#[cfg(test)]
mod rod_preflight_tests {
    use super::*;
    use crate::mesh_build::{RodChainInput, RodPinPolicy};

    const P: [[f32; 3]; 3] = [[0., 0., 0.], [0.125, 0., 0.], [0.25, 0., 0.]];
    const MASS: [f32; 3] = [1., 2., 3.];
    const PINS: [bool; 3] = [true, false, false];
    const CHAIN: [RodChainInput<'static>; 1] = [RodChainInput {
        chain_id: 7,
        particles: &[0, 1, 2],
        stretch_stiffness: &[10., 20.],
        bend_stiffness: &[0.1],
        layer: 0,
    }];
    fn input() -> RodMeshInput<'static> {
        RodMeshInput {
            positions: &P,
            masses: &MASS,
            pinned: &PINS,
            chains: &CHAIN,
            cluster_size: 2,
            pin_policy: RodPinPolicy::AnchoredDynamic,
            initial_shape: RodInitialShape::StraightWhereBending,
            wind_drag: [0.; 4],
        }
    }
    fn config() -> Config {
        Config {
            edge_contact: false,
            gravity: 0.,
            floor: -10.,
            ..Config::default()
        }
    }
    #[test]
    fn exact_equilibrium_requires_complete_disconnected_chain_and_no_contact() {
        let chains = [
            RodChainRows {
                chain_id: 7,
                particles: vec![0, 2],
                segment_range: 0..1,
                bend_range: 0..0,
                layer: 0,
            },
            RodChainRows {
                chain_id: 9,
                particles: vec![1, 3],
                segment_range: 1..2,
                bend_range: 0..0,
                layer: 0,
            },
        ];
        let p = [
            [0., 0., 0., 1.],
            [0., 1., 0., 1.],
            [0.125, 0., 0., 1.],
            [0.125, 1., 0., 1.],
        ];
        let mut candidate = p;
        candidate[0][3] = 0.;
        candidate[1][3] = 0.;
        let mut grad = [[0.; 4]; 4];
        let mut vel = [[0.; 4]; 4];
        let c = config();
        let mask = |q: &[[f32; 4]], y: &[[f32; 4]], v: &[[f32; 4]], g: &[[f32; 4]], c: &Config| {
            stationary_rod_mask(&chains, &p, q, y, v, g, c)
        };
        assert_eq!(mask(&candidate, &p, &vel, &grad, &c), vec![true; 4]);
        // Even the smallest representable nonzero force is not an epsilon
        // match; complete chain remains active including its zero row.
        grad[2][0] = f32::from_bits(1);
        assert_eq!(
            mask(&candidate, &p, &vel, &grad, &c),
            vec![false, true, false, true]
        );
        grad[2][0] = 0.;
        vel[0][1] = f32::from_bits(1);
        assert_eq!(
            mask(&candidate, &p, &vel, &grad, &c),
            vec![false, true, false, true]
        );
        vel[0][1] = 0.;
        let mut inertia = p;
        inertia[2][0] = 0.126;
        assert_eq!(
            mask(&candidate, &inertia, &vel, &grad, &c),
            vec![false, true, false, true]
        );
        candidate[2][0] = 0.126;
        assert_eq!(
            mask(&candidate, &p, &vel, &grad, &c),
            vec![false, true, false, true]
        );
        candidate[2][0] = p[2][0];
        let floor = Config {
            floor: 0.,
            ..c.clone()
        };
        assert_eq!(
            mask(&candidate, &p, &vel, &grad, &floor),
            vec![false, true, false, true]
        );
        let sphere = Config {
            sphere: [0., 0., 0., 1.],
            ..c
        };
        assert_eq!(mask(&candidate, &p, &vel, &grad, &sphere), vec![false; 4]);
    }

    #[test]
    fn explicit_intrinsic_material_mode_and_rigidity_admit_without_gpu() {
        let p = [[0., 0., 0.], [0.125, 0.0625, 0.], [0.25, 0., 0.]];
        let chain = [RodChainInput {
            bend_stiffness: &[0.],
            ..CHAIN[0]
        }];
        let input = RodMeshInput {
            positions: &p,
            chains: &chain,
            initial_shape: RodInitialShape::IntrinsicReviewedRest,
            ..input()
        };
        let material = IntrinsicRodMaterial {
            flexural_rigidity_nm2: &[1.],
            domain: IntrinsicBendDomain {
                minimum_segment_m: 1e-5,
                minimum_turn_sine: 1e-4,
            },
        };
        let (mesh, rod) = prepare_intrinsic_rod_runtime(input, &config(), material).unwrap();
        assert_eq!(rod.initial_shape, RodInitialShape::IntrinsicReviewedRest);
        assert_eq!(
            rod.intrinsic.as_ref().unwrap().flexural_rigidity_nm2,
            vec![1.]
        );
        assert_eq!(mesh.positions[1][..3], p[1]);
        assert!(matches!(
            prepare_rod_runtime(input, &config()),
            Err(SimulationError::RodRestLawMismatch)
        ));
        assert!(matches!(
            prepare_intrinsic_rod_runtime(
                RodMeshInput {
                    initial_shape: RodInitialShape::ReviewedInitiallyStressed,
                    ..input
                },
                &config(),
                material
            ),
            Err(SimulationError::RodRestLawMismatch)
        ));
        assert!(matches!(
            prepare_intrinsic_rod_runtime(
                RodMeshInput {
                    chains: &CHAIN,
                    ..input
                },
                &config(),
                material
            ),
            Err(SimulationError::RodRestLawMismatch)
        ));
        assert!(matches!(
            prepare_intrinsic_rod_runtime(
                input,
                &config(),
                IntrinsicRodMaterial {
                    flexural_rigidity_nm2: &[],
                    ..material
                }
            ),
            Err(SimulationError::IntrinsicRod(
                IntrinsicScatterError::Inventory
            ))
        ));
        assert!(matches!(
            prepare_intrinsic_rod_runtime(
                input,
                &config(),
                IntrinsicRodMaterial {
                    flexural_rigidity_nm2: &[0.],
                    ..material
                }
            ),
            Err(SimulationError::IntrinsicRod(IntrinsicScatterError::Rest(
                _
            )))
        ));
        assert!(matches!(
            prepare_intrinsic_rod_runtime(
                input,
                &Config {
                    edge_contact: true,
                    ..config()
                },
                material
            ),
            Err(SimulationError::RodEdgeContactUnsupported)
        ));
    }

    #[test]
    fn exact_graph_and_strict_rod_profile_admission_without_gpu() {
        let (mesh, rod) = prepare_rod_runtime(input(), &config()).unwrap();
        assert_eq!(mesh.pinned, PINS);
        assert_eq!(rod.chains[0].chain_id, 7);
        assert_eq!(rod.chains[0].segment_range, 0..2);
        assert_eq!(rod.initial_shape, RodInitialShape::StraightWhereBending);
        assert_eq!(
            mesh.positions
                .iter()
                .map(|p| p[3].to_bits())
                .collect::<Vec<_>>(),
            MASS.map(f32::to_bits)
        );
        assert!(matches!(
            prepare_rod_runtime(
                input(),
                &Config {
                    edge_contact: true,
                    ..config()
                }
            ),
            Err(SimulationError::RodEdgeContactUnsupported)
        ));
        assert!(matches!(
            prepare_rod_runtime(
                input(),
                &Config {
                    wind_drag: 0.1,
                    ..config()
                }
            ),
            Err(SimulationError::RodFlowMismatch)
        ));
        assert!(matches!(
            prepare_rod_runtime(
                input(),
                &Config {
                    frame_dt: 0.,
                    ..config()
                }
            ),
            Err(SimulationError::InvalidConfig)
        ));
        let mut m = MASS;
        m[1] = f32::MAX;
        assert!(matches!(
            prepare_rod_runtime(
                RodMeshInput {
                    masses: &m,
                    ..input()
                },
                &config()
            ),
            Err(SimulationError::RodMassRange(1))
        ));
        m[1] = f32::from_bits(1);
        assert!(matches!(
            prepare_rod_runtime(
                RodMeshInput {
                    masses: &m,
                    ..input()
                },
                &config()
            ),
            Err(SimulationError::RodMassRange(1))
        ));
        let mut p = P;
        p[1][1] = 0.0625;
        assert!(matches!(
            prepare_rod_runtime(
                RodMeshInput {
                    positions: &p,
                    ..input()
                },
                &config()
            ),
            Err(SimulationError::RodMesh(
                RodMeshError::CurvedInitialShape { .. }
            ))
        ));
        let (candidate, rod) = prepare_rod_runtime(
            RodMeshInput {
                positions: &p,
                initial_shape: RodInitialShape::ReviewedInitiallyStressed,
                ..input()
            },
            &config(),
        )
        .unwrap();
        assert_eq!(
            rod.initial_shape,
            RodInitialShape::ReviewedInitiallyStressed
        );
        assert_eq!(candidate.positions[1][..3], p[1]);
    }
}
