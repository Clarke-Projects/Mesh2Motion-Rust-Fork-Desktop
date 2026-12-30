//! Native whole-step **reference** harness for authenticated tinyNeDO scene
//! packs. Uses exact existing forward, gradient and broadphase/shaders and
//! actual GPU-to-GPU state copies. No CPU readback within an encoded frame.
//! Not a public asset import or application simulation API.
use crate::{
    broadphase::{words, Mesh, Options},
    conformance::{Pack, PackError},
    dat::{Capsule, DatError, Settings},
    forward::{ForwardError, Hierarchy, NedoForward},
    gradient::{ContactPasses, GradientError, ReferenceGradient},
    prepare::{Dynamics, PreparedDynamics},
    step::StepPlan,
};
#[derive(Debug)]
pub enum CoupledError {
    Pack(PackError),
    Prepare(DatError),
    Gradient(GradientError),
    Forward(ForwardError),
    Inventory,
    Schedule,
}
impl From<PackError> for CoupledError {
    fn from(x: PackError) -> Self {
        Self::Pack(x)
    }
}
impl From<DatError> for CoupledError {
    fn from(x: DatError) -> Self {
        Self::Prepare(x)
    }
}
impl From<GradientError> for CoupledError {
    fn from(x: GradientError) -> Self {
        Self::Gradient(x)
    }
}
impl From<ForwardError> for CoupledError {
    fn from(x: ForwardError) -> Self {
        Self::Forward(x)
    }
}
pub struct CoupledReference {
    dynamics: PreparedDynamics,
    gradient: ReferenceGradient,
    contact: ContactPasses,
    forward: NedoForward,
    rest: Vec<[f32; 4]>,
    pinned: Vec<bool>,
    capsule_rows: Vec<[f32; 12]>,
    pin_velocity: Option<[f32; 3]>,
    dt: f32,
    substeps: u32,
    iterations: u32,
    frame: u32,
    frames: u32,
}
fn scalar_f(p: &Pack<'_>, k: &str) -> Result<f32, CoupledError> {
    match p.record(k)?.f32s()?.as_slice() {
        [x] => Ok(*x),
        _ => Err(CoupledError::Inventory),
    }
}
fn scalar_u(p: &Pack<'_>, k: &str) -> Result<u32, CoupledError> {
    match p.record(k)?.u32s()?.as_slice() {
        [x] => Ok(*x),
        _ => Err(CoupledError::Inventory),
    }
}
fn rows<T: Copy, const N: usize>(v: &[T]) -> Result<&[[T; N]], CoupledError> {
    let (a, b) = v.as_chunks::<N>();
    if b.is_empty() {
        Ok(a)
    } else {
        Err(CoupledError::Inventory)
    }
}
impl CoupledReference {
    pub fn from_pack(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        p: &Pack<'_>,
    ) -> Result<Self, CoupledError> {
        let f = |k| p.record(k)?.f32s();
        let u = |k| p.record(k)?.u32s();
        let rest = f("m.rest_pos")?;
        let positions = f("m.positions")?;
        let pinned = f("m.pinned")?;
        if pinned.iter().any(|&v| v != 0. && v != 1.) {
            return Err(CoupledError::Inventory);
        }
        let pinned = pinned.iter().map(|&v| v == 1.).collect::<Vec<_>>();
        let face = u("m.faces")?;
        let edge = u("m.edges")?;
        let csr = u("m.csr_row_ptr")?;
        let neighbors = u("m.csr_neighbors")?;
        let m = Mesh {
            rest: rows(&rest)?,
            faces: rows(&face)?,
            edges: rows(&edge)?,
            rows: &csr,
            neighbors: &neighbors,
        };
        if m.rest.len() != pinned.len() || positions.len() != rest.len() {
            return Err(CoupledError::Inventory);
        }
        let dt = scalar_f(p, "p.dt")?;
        let substeps = scalar_u(p, "p.substeps")?;
        let iterations = scalar_u(p, "p.iterations")?;
        let frames = scalar_u(p, "t.frames")?;
        if frames == 0
            || frames > 600
            || substeps == 0
            || substeps > 64
            || iterations == 0
            || iterations > 64
        {
            return Err(CoupledError::Schedule);
        }
        let ee = scalar_u(p, "p.ee_enabled")?;
        if ee > 1 {
            return Err(CoupledError::Inventory);
        }
        let max_pairs = device
            .limits()
            .max_storage_buffer_binding_size
            .min(u32::try_from(device.limits().max_buffer_size).unwrap_or(u32::MAX))
            / 8;
        let capacity = |n: usize| (n as u32).saturating_mul(16).max(65536).min(max_pairs);
        let options = Options {
            radius: scalar_f(p, "p.query_radius")?,
            exclude_one_ring: scalar_f(p, "m.rest_excl_r2")? > 0.,
            vt_capacity: capacity(m.rest.len()),
            ee_capacity: if ee != 0 && !m.edges.is_empty() {
                capacity(m.edges.len())
            } else {
                0
            },
        };
        let capsule_data = match p.record("p.capsules") {
            Ok(r) => r.f32s()?,
            Err(PackError::Missing) => vec![],
            Err(e) => return Err(e.into()),
        };
        let capsule_rows = rows::<_, 12>(&capsule_data)?.to_vec();
        let caps = capsule_rows
            .iter()
            .map(|r| Capsule {
                start: [r[0], r[1], r[2]],
                end: [r[4], r[5], r[6]],
                radius: r[3],
            })
            .collect::<Vec<_>>();
        let pin_velocity = match p.record("t.pin_vel") {
            Ok(r) => Some(r.f32s()?.try_into().map_err(|_| CoupledError::Inventory)?),
            Err(PackError::Missing) => None,
            Err(e) => return Err(e.into()),
        };
        let sphere = f("p.sphere")?
            .try_into()
            .map_err(|_| CoupledError::Inventory)?;
        let velocity = vec![[0.; 3]; pinned.len()];
        let settings = Settings {
            dt: (f64::from(dt) / f64::from(substeps)) as f32,
            floor: scalar_f(p, "p.floor_y")?,
            sphere,
            capsules: &caps,
        };
        let dynamics = PreparedDynamics::new(
            device,
            queue,
            &m,
            options,
            settings,
            Dynamics {
                positions: rows(&positions)?,
                velocity: &velocity,
                pinned: &pinned,
                gravity: scalar_f(p, "p.gravity")?,
                damping: scalar_f(p, "p.damping")?,
            },
        )?;
        let gradient = ReferenceGradient::from_pack(device, p)?;
        let contact = gradient.bind_contact(device, dynamics.dat().pairs());
        let cluster_id = u("m.cluster_id")?;
        let cluster_inv = f("m.cluster_inv_size")?;
        let coarse_rows = u("m.coarse_row_ptr")?;
        let coarse_neighbors = u("m.coarse_neighbors")?;
        let super_id = u("m.super_id")?;
        let super_inv = f("m.super_inv_size")?;
        let super_rows = u("m.super_row_ptr")?;
        let super_neighbors = u("m.super_neighbors")?;
        let forward = NedoForward::new(
            device,
            &Hierarchy {
                vertex_count: m.rest.len(),
                csr_rows: &csr,
                csr_neighbors: &neighbors,
                cluster_id: &cluster_id,
                cluster_inv_size: &cluster_inv,
                coarse_rows: &coarse_rows,
                coarse_neighbors: &coarse_neighbors,
                super_id: &super_id,
                super_inv_size: &super_inv,
                super_rows: &super_rows,
                super_neighbors: &super_neighbors,
            },
        )?;
        // Validate the actual source dispatch budget and scene inventory.
        let inv = dynamics.dat().pairs().inventory();
        let hinges = u("m.hinges")?.len() / 4;
        let tets = match p.record("m.tets") {
            Ok(r) => r.u32s()?.len() / 4,
            Err(PackError::Missing) => 0,
            Err(e) => return Err(e.into()),
        };
        StepPlan {
            verts: inv.vertices,
            faces: inv.faces,
            hinges: hinges as u32,
            edges: inv.edges,
            tets: tets as u32,
            clusters: cluster_inv.len() as u32,
            supers: super_inv.len() as u32,
            substeps,
            iterations,
            broadphase_every: 4,
            buckets: inv.buckets,
            enable_ee: inv.ee_capacity > 0,
        }
        .encode()
        .map_err(|_| CoupledError::Schedule)?;
        // Source initial log scale = log(1e-4) in both rows; history zero.
        let s = 1e-4f64.ln() as f32;
        dynamics.dat().set_optimizer_witness(
            queue,
            &vec![[0.; 4]; pinned.len()],
            [[s, s, s, 0.]; 2],
        )?;
        Ok(Self {
            dynamics,
            gradient,
            contact,
            forward,
            rest: m.rest.to_vec(),
            pinned,
            capsule_rows,
            pin_velocity,
            dt,
            substeps,
            iterations,
            frame: 0,
            frames,
        })
    }
    fn script(&self, queue: &wgpu::Queue, frame: u32) -> Result<(), CoupledError> {
        // Pinned scenes.mjs trajectory contract: frame is 1-based, all
        // motion calculated in f64 from stored f32 and rounded once.
        if !self.capsule_rows.is_empty() {
            let t = f64::from(frame - 1) * f64::from(self.dt);
            let mut rows = self.capsule_rows.clone();
            for a in &mut rows {
                for k in 0..3 {
                    a[k] = (f64::from(a[k]) + f64::from(a[8 + k]) * t) as f32;
                    a[4 + k] = (f64::from(a[4 + k]) + f64::from(a[8 + k]) * t) as f32;
                }
                if a.iter().any(|v| !v.is_finite() || v.abs() > 100_000.) {
                    return Err(CoupledError::Inventory);
                }
            }
            let mut data = vec![0u32; 4 + 32 * 12];
            data[0] = rows.len() as u32;
            for (i, r) in rows.iter().enumerate() {
                data[4 + i * 12..4 + (i + 1) * 12].copy_from_slice(&r.map(f32::to_bits));
            }
            let b = words(data);
            for dst in [
                self.dynamics.cap_set(),
                self.dynamics.dat().cap_set(),
                self.gradient.cap_set(),
            ] {
                queue.write_buffer(dst, 0, &b);
            }
        }
        if let Some(v) = self.pin_velocity {
            let t = f64::from(frame) * f64::from(self.dt);
            let targets = self
                .rest
                .iter()
                .zip(&self.pinned)
                .map(|(r, &p)| {
                    if p {
                        [
                            (f64::from(r[0]) + f64::from(v[0]) * t) as f32,
                            (f64::from(r[1]) + f64::from(v[1]) * t) as f32,
                            (f64::from(r[2]) + f64::from(v[2]) * t) as f32,
                            1.,
                        ]
                    } else {
                        [0.; 4]
                    }
                })
                .collect::<Vec<_>>();
            self.dynamics.set_pins(queue, &targets)?;
        }
        Ok(())
    }
    /// Submit each encoded frame before encoding the next. Queue uniform
    /// writes are frame-specific; combining multiple unsubmitted frames
    /// would not reproduce the source. This test harness deliberately
    /// exposes no arbitrary seek/mutation surface.
    pub fn encode_frame(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), CoupledError> {
        if self.frame >= self.frames {
            return Err(CoupledError::Schedule);
        }
        self.script(queue, self.frame + 1)?;
        for _ in 0..self.substeps {
            self.dynamics.encode_prediction(encoder);
            for it in 0..self.iterations {
                let dat = self.dynamics.dat();
                if it % 4 == 0 {
                    dat.pairs().encode(encoder);
                }
                self.gradient
                    .encode_coupled(encoder, &self.dynamics, &self.contact);
                self.forward
                    .encode_coupled(encoder, self.gradient.gradient(), dat);
                dat.encode_accept(encoder, false);
            }
            self.dynamics.dat().encode_finish(encoder);
        }
        self.frame += 1;
        Ok(())
    }
    pub fn positions(&self) -> &wgpu::Buffer {
        self.dynamics.dat().positions()
    }
    pub fn frame(&self) -> u32 {
        self.frame
    }
    pub fn frames(&self) -> u32 {
        self.frames
    }
}
