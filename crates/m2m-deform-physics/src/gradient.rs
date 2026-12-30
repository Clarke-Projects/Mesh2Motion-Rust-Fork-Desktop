//! Native conformance adapter for the pinned physics gradient stage.
//! Includes per-vertex inertia/gravity/SDF terms, cloth, hinge and tet
//! elasticity, then fixed-point resolve. Self-contact pair search and DAT are
//! intentionally not run here (same reference kernelGrad boundary upstream).
use crate::{
    conformance::{Pack, PackError},
    intrinsic_rod_bend::IntrinsicBendDomain,
    intrinsic_rod_scatter::{device_rest_lengths, IntrinsicRodScatter, IntrinsicScatterError},
    rod::{RodError, RodInput, RodScatter},
};
use std::collections::BTreeMap;
use wgpu::util::DeviceExt;
const SHADER: &str = include_str!("../third_party/tiny_nedo/shaders/physics_grad.wgsl");
const TET: &str = include_str!("../third_party/tiny_nedo/shaders/tet_grad.wgsl");
#[derive(Debug)]
pub enum GradientError {
    Pack(PackError),
    Inventory,
    Topology,
    Parameters,
    DeviceLimit,
}
impl From<PackError> for GradientError {
    fn from(v: PackError) -> Self {
        Self::Pack(v)
    }
}
fn ubytes(v: impl IntoIterator<Item = u32>) -> Vec<u8> {
    v.into_iter().flat_map(u32::to_le_bytes).collect()
}
fn fbytes(v: impl IntoIterator<Item = f32>) -> Vec<u8> {
    v.into_iter().flat_map(f32::to_le_bytes).collect()
}
fn one_f(p: &Pack<'_>, k: &str) -> Result<f32, GradientError> {
    let v = p.record(k)?.f32s()?;
    if v.len() != 1 {
        return Err(GradientError::Parameters);
    }
    Ok(v[0])
}
fn one_u(p: &Pack<'_>, k: &str) -> Result<u32, GradientError> {
    let v = p.record(k)?.u32s()?;
    if v.len() != 1 {
        return Err(GradientError::Parameters);
    }
    Ok(v[0])
}
fn vector<const N: usize>(p: &Pack<'_>, k: &str) -> Result<[f32; N], GradientError> {
    p.record(k)?
        .f32s()?
        .try_into()
        .map_err(|_| GradientError::Parameters)
}
fn topology(rows: &[u32], stride: usize, used: usize, n: usize) -> bool {
    rows.len().is_multiple_of(stride)
        && rows.chunks_exact(stride).all(|row| {
            row[..used]
                .iter()
                .enumerate()
                .all(|(i, &v)| (v as usize) < n && !row[..i].contains(&v))
        })
}
struct Stage {
    pipe: wgpu::ComputePipeline,
    groups: Vec<wgpu::BindGroup>,
    groups_count: u32,
}
struct ContactPass {
    pipe: wgpu::ComputePipeline,
    groups: Vec<wgpu::BindGroup>,
    offset: u64,
}
pub(crate) struct ContactPasses {
    vt: ContactPass,
    ee: Option<ContactPass>,
}
struct GradientUpload {
    n: usize,
    faces: Vec<u32>,
    edges: Vec<u32>,
    hinges: Vec<u32>,
    tets: Vec<u32>,
    rest: Vec<f32>,
    candidate: Vec<f32>,
    dm: Vec<f32>,
    area: Vec<f32>,
    hw: Vec<f32>,
    tet_dm: Vec<f32>,
    tet_mat: Vec<f32>,
    vel: Vec<f32>,
    sim: Vec<u8>,
    cap_set: Vec<u8>,
}
/// Exact pinned SimParams fields for the qualified force model. Source
/// packing from a reference pack or a typed runtime mesh uses one function.
pub(crate) struct SimParameters {
    pub dt: f32,
    pub gravity: f32,
    pub damping: f32,
    pub mu: f32,
    pub ka: f32,
    pub contact_r: f32,
    pub contact_k: f32,
    pub friction: f32,
    pub query_radius: f32,
    pub rest_excl_r2: f32,
    pub sphere: [f32; 4],
    pub sphere_vel: [f32; 3],
    pub sdf_k: f32,
    pub wind: [f32; 3],
    pub wind_drag: f32,
    pub warp: f32,
    pub weft: f32,
    pub wind_lift: f32,
    pub floor: f32,
    pub has_pin: bool,
}
fn pack_sim(
    par: SimParameters,
    counts: [u32; 4],
    capacities: [u32; 2],
    mask: u32,
    caps: usize,
) -> Result<Vec<u8>, GradientError> {
    let bulk = f64::from(par.mu) + f64::from(par.ka);
    let slope = ((bulk * (1e-10 - 1.) - f64::from(par.mu)) / 2e-10) as f32;
    if !slope.is_finite() || par.mu < 0. || par.ka < 0. {
        return Err(GradientError::Parameters);
    }
    let mut sim = ubytes(counts);
    sim.extend(fbytes([
        par.dt,
        par.gravity,
        par.damping,
        par.mu,
        bulk as f32,
        slope,
        par.contact_r,
        par.contact_k,
        par.friction,
        0.01,
        par.query_radius,
        0.,
        0.,
        0.,
        0.,
        0.,
    ]));
    sim.extend(ubytes([
        u32::MAX,
        capacities[0],
        par.rest_excl_r2.to_bits(),
        mask,
    ]));
    sim.extend(fbytes(par.sphere));
    sim.extend(fbytes([
        par.sphere_vel[0],
        par.sphere_vel[1],
        par.sphere_vel[2],
        par.sdf_k,
        0.,
        -10.,
        0.,
        0.,
        0.1,
        0.1,
        0.1,
        0.12,
        1.,
        0.,
        0.,
        0.,
        0.,
        1.,
        0.,
        0.,
        0.,
        0.,
        1.,
        0.,
    ]));
    sim.extend(ubytes([
        capacities[1],
        u32::from(capacities[1] > 0),
        caps as u32,
        u32::from(par.has_pin),
    ]));
    sim.extend(fbytes([
        par.wind[0],
        par.wind[1],
        par.wind[2],
        par.wind_drag,
        par.warp,
        par.weft,
        par.wind_lift,
        par.floor,
    ]));
    if sim.len() != 256 {
        return Err(GradientError::Parameters);
    }
    Ok(sim)
}
fn pack_caps(caps: Vec<f32>) -> Vec<u8> {
    let mut b = ubytes([(caps.len() / 12) as u32, 0, 0, 0]);
    b.extend(fbytes(caps));
    b.resize(16 + 32 * 48, 0);
    b
}
pub struct ReferenceGradient {
    stages: Vec<Stage>,
    rod: Option<RodScatter>,
    intrinsic_rod: Option<IntrinsicRodScatter>,
    has_faces: bool,
    has_other_elastic: bool,
    buffers: BTreeMap<&'static str, wgpu::Buffer>,
    n: usize,
}
impl ReferenceGradient {
    /// Only for frozen, authenticated conformance input; not a model loader.
    /// All dimensions, types, indices and numerical input are checked before
    /// dispatch, including on an independently supplied test pack.
    pub fn from_pack(device: &wgpu::Device, p: &Pack<'_>) -> Result<Self, GradientError> {
        let f = |k: &str| p.record(k)?.f32s().map_err(GradientError::from);
        let u = |k: &str| p.record(k)?.u32s().map_err(GradientError::from);
        let rest = f("m.rest_pos")?;
        let candidate = f("k.pos_perturbed")?;
        let pinned = f("m.pinned")?;
        let n = pinned.len();
        if n == 0
            || n > 262_144
            || rest.len() != n * 4
            || candidate.len() != n * 4
            || pinned.iter().any(|&v| v != 0. && v != 1.)
        {
            return Err(GradientError::Inventory);
        }
        let faces = u("m.faces")?;
        let hinges = u("m.hinges")?;
        let edges = u("m.edges")?;
        let tets = match p.record("m.tets") {
            Ok(v) => v.u32s()?,
            Err(PackError::Missing) => vec![],
            Err(e) => return Err(e.into()),
        };
        if !topology(&faces, 4, 3, n)
            || !topology(&hinges, 4, 4, n)
            || !topology(&edges, 2, 2, n)
            || !topology(&tets, 4, 4, n)
        {
            return Err(GradientError::Topology);
        }
        let (face_n, hinge_n, edge_n, tet_n) = (
            faces.len() / 4,
            hinges.len() / 4,
            edges.len() / 2,
            tets.len() / 4,
        );
        let dm = f("m.face_dm_inv")?;
        let area = f("m.face_area")?;
        let hw = f("m.hinge_weight")?;
        let (tet_dm, tet_mat) = if tet_n > 0 {
            (f("m.tet_dm_inv")?, f("m.tet_mat")?)
        } else {
            (vec![], vec![])
        };
        if dm.len() != face_n * 4
            || area.len() != face_n
            || hw.len() != hinge_n
            || tet_dm.len() != tet_n * 12
            || tet_mat.len() != tet_n * 4
            || [face_n, hinge_n, edge_n, tet_n]
                .iter()
                .any(|&x| x > 524_288)
        {
            return Err(GradientError::Inventory);
        }
        let caps = match p.record("p.capsules") {
            Ok(v) => v.f32s()?,
            Err(PackError::Missing) => vec![],
            Err(e) => return Err(e.into()),
        };
        if !caps.len().is_multiple_of(12)
            || caps.len() > 32 * 12
            || caps.as_chunks::<12>().0.iter().any(|c| c[3] < 0.)
        {
            return Err(GradientError::Parameters);
        }
        let capsule_n = caps.len() / 12;
        let substeps = one_u(p, "p.substeps")?;
        let frame_dt = one_f(p, "p.dt")?;
        if substeps == 0 || substeps > 64 || frame_dt <= 0. || frame_dt > 1. {
            return Err(GradientError::Parameters);
        }
        let dt = (f64::from(frame_dt) / f64::from(substeps)) as f32;
        let mu = one_f(p, "p.mu")?;
        let ka = one_f(p, "p.ka")?;
        let bulk = f64::from(mu) + f64::from(ka);
        let slope = ((bulk * (1e-10 - 1.) - f64::from(mu)) / 2e-10) as f32;
        let sph = vector::<4>(p, "p.sphere")?;
        let sv = vector::<3>(p, "p.sphere_vel")?;
        let wind = vector::<3>(p, "p.wind")?;
        let ee = one_u(p, "p.ee_enabled")?;
        let has_pin = p.record("t.pin_vel").is_ok();
        if ee > 1 || mu < 0. || ka < 0. || !slope.is_finite() {
            return Err(GradientError::Parameters);
        }
        let mask = face_n.max(edge_n).max(1024).next_power_of_two() as u32 - 1;
        let max_pairs = device
            .limits()
            .max_storage_buffer_binding_size
            .min(u32::try_from(device.limits().max_buffer_size).unwrap_or(u32::MAX))
            / 8;
        let vt_cap = (n as u32 * 16).max(65536).min(max_pairs);
        let ee_cap = if ee != 0 && edge_n > 0 {
            (edge_n as u32 * 16).max(65536).min(max_pairs)
        } else {
            0
        };
        let sim = pack_sim(
            SimParameters {
                dt,
                gravity: one_f(p, "p.gravity")?,
                damping: one_f(p, "p.damping")?,
                mu,
                ka,
                contact_r: one_f(p, "p.contact_r")?,
                contact_k: one_f(p, "p.contact_k")?,
                friction: one_f(p, "p.friction")?,
                query_radius: one_f(p, "p.query_radius")?,
                rest_excl_r2: one_f(p, "m.rest_excl_r2")?,
                sphere: sph,
                sphere_vel: sv,
                sdf_k: one_f(p, "p.sdf_k")?,
                wind,
                wind_drag: one_f(p, "p.wind_drag")?,
                warp: one_f(p, "p.warp_scale")?,
                weft: one_f(p, "p.weft_scale")?,
                wind_lift: one_f(p, "p.wind_lift")?,
                floor: one_f(p, "p.floor_y")?,
                has_pin,
            },
            [n as u32, face_n as u32, hinge_n as u32, edge_n as u32],
            [vt_cap, ee_cap],
            mask,
            capsule_n,
        )?;
        let cap_set = pack_caps(caps);
        let vel = pinned
            .iter()
            .flat_map(|&p| [0., 0., 0., p])
            .collect::<Vec<_>>();
        Self::allocate(
            device,
            GradientUpload {
                n,
                faces,
                edges,
                hinges,
                tets,
                rest,
                candidate,
                dm,
                area,
                hw,
                tet_dm,
                tet_mat,
                vel,
                sim,
                cap_set,
            },
        )
    }
    pub(crate) fn from_typed_mesh(
        device: &wgpu::Device,
        m: &crate::mesh_build::MeshData,
        par: SimParameters,
        inv: crate::broadphase::Inventory,
        caps: Vec<[f32; 12]>,
    ) -> Result<Self, GradientError> {
        // Only called on privately built, admitted MeshData (no arbitrary
        // packed JSON path). Enforce lengths before any GPU allocation.
        let n = m.positions.len();
        if n != inv.vertices as usize
            || m.rest.len() != n
            || m.pinned.len() != n
            || m.faces.len() != inv.faces as usize
            || m.edges.len() != inv.edges as usize
            || m.face_dm_inv.len() != m.faces.len()
            || m.face_area.len() != m.faces.len()
            || m.hinges.len() != m.hinge_weight.len()
            || m.tets.len() != m.tet_dm_inv.len()
            || m.tets.len() != m.tet_mat.len()
            || caps.len() > 32
        {
            return Err(GradientError::Inventory);
        }
        let sim = pack_sim(
            par,
            [inv.vertices, inv.faces, m.hinges.len() as u32, inv.edges],
            [inv.vt_capacity, inv.ee_capacity],
            inv.buckets - 1,
            caps.len(),
        )?;
        let cap_set = pack_caps(caps.into_iter().flatten().collect());
        Self::allocate(
            device,
            GradientUpload {
                n,
                faces: m.faces.iter().flatten().copied().collect(),
                edges: m.edges.iter().flatten().copied().collect(),
                hinges: m.hinges.iter().flatten().copied().collect(),
                tets: m.tets.iter().flatten().copied().collect(),
                rest: m.rest.iter().flatten().copied().collect(),
                candidate: m.positions.iter().flatten().copied().collect(),
                dm: m.face_dm_inv.iter().flatten().copied().collect(),
                area: m.face_area.clone(),
                hw: m.hinge_weight.clone(),
                tet_dm: m.tet_dm_inv.iter().flatten().copied().collect(),
                tet_mat: m.tet_mat.iter().flatten().copied().collect(),
                vel: m
                    .pinned
                    .iter()
                    .flat_map(|&p| [0., 0., 0., if p { 1. } else { 0. }])
                    .collect(),
                sim,
                cap_set,
            },
        )
    }
    fn allocate(device: &wgpu::Device, upload: GradientUpload) -> Result<Self, GradientError> {
        let GradientUpload {
            n,
            faces,
            edges,
            hinges,
            tets,
            rest,
            candidate,
            dm,
            area,
            hw,
            tet_dm,
            tet_mat,
            vel,
            sim,
            cap_set,
        } = upload;
        let (face_n, hinge_n, tet_n) = (faces.len() / 4, hinges.len() / 4, tets.len() / 4);
        let storage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let uniform = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let lim = device.limits();
        let wg = |v: usize| v.div_ceil(64) as u32;
        if lim.max_storage_buffers_per_shader_stage < 8
            || lim.max_compute_workgroups_per_dimension < wg(n.max(face_n).max(hinge_n).max(tet_n))
            || [
                n * 32,
                faces.len() * 4,
                edges.len() * 4,
                hinges.len() * 4,
                tets.len() * 4,
                tet_dm.len() * 4,
                tet_mat.len() * 4,
            ]
            .iter()
            .any(|&v| {
                v as u64 > lim.max_buffer_size
                    || v as u64 > u64::from(lim.max_storage_buffer_binding_size)
            })
        {
            return Err(GradientError::DeviceLimit);
        }
        let mut bufs = BTreeMap::<&'static str, wgpu::Buffer>::new();
        let mut add = |name, mut b: Vec<u8>, usage| {
            while b.len() < 16 {
                b.push(0);
            }
            bufs.insert(
                name,
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(name),
                    contents: &b,
                    usage,
                }),
            );
        };
        add("sim", sim, uniform);
        add("tet_uniform", ubytes([tet_n as u32, 0, 0, 0]), uniform);
        add("caps", cap_set, uniform);
        for (name, v) in [
            ("face", faces),
            ("edge", edges),
            ("hinge", hinges),
            ("tet", tets),
        ] {
            add(name, ubytes(v), storage);
        }
        for (name, v) in [
            ("rest", rest),
            ("dm", dm),
            ("area", area),
            ("hw", hw),
            ("tet_dm", tet_dm),
            ("tet_mat", tet_mat),
            ("vel", vel),
        ] {
            add(name, fbytes(v), storage);
        }
        for name in ["pos", "candidate", "inertial"] {
            add(name, fbytes(candidate.iter().copied()), storage);
        }
        add("grad", vec![0; n * 16], storage);
        add("acc", vec![0; n * 32], storage);
        let phys = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned tinyNeDO physics"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let tet = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned tinyNeDO tetrahedra"),
            source: wgpu::ShaderSource::Wgsl(TET.into()),
        });
        type Group<'a> = &'a [(u32, &'static str)];
        let mut stages = Vec::new();
        let mut stage =
            |name: &str, module: &wgpu::ShaderModule, groups: &[Group<'_>], count: u32| {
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
                                resource: bufs[b].as_entire_binding(),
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
                    groups_count: count,
                });
            };
        stage(
            "vertex_grad_sdf",
            &phys,
            &[
                &[(0, "sim"), (7, "rest")],
                &[
                    (0, "pos"),
                    (1, "vel"),
                    (2, "inertial"),
                    (3, "candidate"),
                    (4, "grad"),
                    (6, "acc"),
                ],
                &[],
                &[(0, "caps")],
            ],
            wg(n),
        );
        if face_n > 0 || hinge_n > 0 {
            stage(
                "cloth_elastic_grad",
                &phys,
                &[
                    &[
                        (0, "sim"),
                        (1, "face"),
                        (2, "dm"),
                        (3, "area"),
                        (4, "hinge"),
                        (5, "hw"),
                    ],
                    &[(1, "vel"), (3, "candidate"), (6, "acc")],
                ],
                wg(face_n.max(hinge_n)),
            );
        }
        if tet_n > 0 {
            stage(
                "tet_elastic_grad",
                &tet,
                &[&[
                    (0, "tet_uniform"),
                    (1, "tet"),
                    (2, "tet_dm"),
                    (3, "tet_mat"),
                    (4, "candidate"),
                    (5, "acc"),
                ]],
                wg(tet_n),
            );
        }
        stage(
            "grad_resolve",
            &phys,
            &[&[(0, "sim")], &[(4, "grad"), (6, "acc")]],
            wg(n),
        );
        Ok(Self {
            stages,
            rod: None,
            intrinsic_rod: None,
            has_faces: face_n > 0,
            has_other_elastic: face_n > 0 || hinge_n > 0 || tet_n > 0,
            buffers: bufs,
            n,
        })
    }
    /// Private typed construction hook. The rod pass is bound only to
    /// this gradient owner's candidate, velocity and fixed-point scatter
    /// accumulator. Ownership prevents accidentally using a pass from
    /// another simulation's buffers. No write or clear is performed here.
    pub(crate) fn attach_rod(
        &mut self,
        device: &wgpu::Device,
        input: &RodInput<'_>,
    ) -> Result<(), RodError> {
        if self.rod.is_some() || self.intrinsic_rod.is_some() || input.positions.len() != self.n {
            return Err(RodError::BadInventory);
        }
        let rod = RodScatter::bind(
            device,
            input,
            &self.buffers["candidate"],
            &self.buffers["vel"],
            &self.buffers["acc"],
        )?;
        self.rod = Some(rod);
        Ok(())
    }

    /// Optional strict rod-only alternate bend law. Existing ordinary rod
    /// and intrinsic rod are mutually exclusive. Immutable axial lengths
    /// are evaluated once in the device's exact FP32 rest representation.
    pub(crate) fn attach_intrinsic_rod(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        input: &RodInput<'_>,
        flexural_rigidity_nm2: &[f64],
        domain: IntrinsicBendDomain,
        contact: &ContactPasses,
    ) -> Result<(), IntrinsicScatterError> {
        if self.rod.is_some()
            || self.intrinsic_rod.is_some()
            || self.has_other_elastic
            || contact.ee.is_some()
            || input.positions.len() != self.n
        {
            return Err(IntrinsicScatterError::Inventory);
        }
        let segments = device_rest_lengths(device, queue, input)?;
        let device_input = RodInput {
            positions: input.positions,
            velocities: input.velocities,
            segments: &segments,
            bends: input.bends,
            wind_drag: input.wind_drag,
        };
        self.intrinsic_rod = Some(IntrinsicRodScatter::bind_qualification(
            device,
            &device_input,
            flexural_rigidity_nm2,
            domain,
            &self.buffers["candidate"],
            &self.buffers["vel"],
            &self.buffers["acc"],
        )?);
        Ok(())
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("pinned reference physics gradient"),
            timestamp_writes: None,
        });
        for (i, s) in self.stages.iter().enumerate() {
            // The final stage is always the single grad_resolve. In the
            // optional rod case scatter only after vertex clear/elastic.
            if i + 1 == self.stages.len() {
                if let Some(rod) = &self.rod {
                    rod.encode(&mut pass);
                }
                if let Some(rod) = &self.intrinsic_rod {
                    rod.encode_qualification(&mut pass);
                }
            }
            pass.set_pipeline(&s.pipe);
            for (i, g) in s.groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups(s.groups_count, 1, 1);
        }
    }
    pub(crate) fn cap_set(&self) -> &wgpu::Buffer {
        &self.buffers["caps"]
    }
    pub(crate) fn bind_contact(
        &self,
        device: &wgpu::Device,
        bp: &crate::broadphase::Broadphase,
    ) -> ContactPasses {
        use crate::broadphase::{group, pipeline};
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned pair gradients"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let make = |name: &str,
                    topology: (u32, &wgpu::Buffer),
                    pairs: &[(u32, &wgpu::Buffer)],
                    offset: u64| {
            let p = pipeline(device, &module, name);
            let groups = vec![
                group(device, &p, 0, &[(0, &self.buffers["sim"]), topology]),
                group(
                    device,
                    &p,
                    1,
                    &[
                        (0, &self.buffers["pos"]),
                        (3, &self.buffers["candidate"]),
                        (6, &self.buffers["acc"]),
                    ],
                ),
                group(device, &p, 2, pairs),
            ];
            ContactPass {
                pipe: p,
                groups,
                offset,
            }
        };
        let vt = make(
            "cloth_vt_contact_grad",
            (1, &self.buffers["face"]),
            &[(2, bp.vt_pairs()), (3, bp.counts())],
            0,
        );
        let ee = bp.ee_pairs().map(|b| {
            make(
                "cloth_ee_contact_grad",
                (6, &self.buffers["edge"]),
                &[(3, bp.counts()), (4, b)],
                16,
            )
        });
        ContactPasses { vt, ee }
    }
    pub(crate) fn encode_coupled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        state: &crate::prepare::PreparedDynamics,
        contact: &ContactPasses,
    ) {
        // GPU-to-GPU copies into the already qualified reference gradient
        // buffers; no CPU readbacks. Replace with shared bind groups later.
        let dat = state.dat();
        for (name, src) in [
            ("pos", dat.positions()),
            ("vel", dat.velocity()),
            ("candidate", dat.candidate()),
            ("inertial", state.inertia()),
        ] {
            encoder.copy_buffer_to_buffer(src, 0, &self.buffers[name], 0, self.byte_len());
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("coupled inertia elastic contact gradients"),
            timestamp_writes: None,
        });
        let run = |pass: &mut wgpu::ComputePass<'_>, s: &Stage| {
            pass.set_pipeline(&s.pipe);
            for (i, g) in s.groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups(s.groups_count, 1, 1);
        };
        // Always last stage grad_resolve. Insert actual VT/EE contact after
        // elastic/tet contributions, before fixed-point resolve.
        let (last, earlier) = self.stages.split_last().expect("resolve exists");
        for s in earlier {
            run(&mut pass, s);
        }
        // Match upstream afterElastic hook: use the actual candidate/vel
        // just copied from this DAT state and its already-cleared shared
        // accumulator. No separate rod clear or intermediate resolve.
        if let Some(rod) = &self.rod {
            rod.encode(&mut pass);
        }
        if let Some(rod) = &self.intrinsic_rod {
            rod.encode_qualification(&mut pass);
        }

        let mut run_contact = |s: &ContactPass| {
            pass.set_pipeline(&s.pipe);
            for (i, g) in s.groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups_indirect(dat.pairs().indirect(), s.offset);
        };
        // Preserve the established no-rod sequence. The rod-only graph
        // has no faces, so do not claim a VT contact pass in that profile.
        if (self.rod.is_none() && self.intrinsic_rod.is_none()) || self.has_faces {
            run_contact(&contact.vt);
        }
        if let Some(ee) = &contact.ee {
            run_contact(ee);
        }
        run(&mut pass, last);
    }
    pub fn gradient(&self) -> &wgpu::Buffer {
        &self.buffers["grad"]
    }
    pub fn byte_len(&self) -> u64 {
        (self.n * 16) as u64
    }
}

#[cfg(test)]
mod rod_hook_tests {
    use super::*;
    use crate::{
        broadphase::{self, Options},
        mesh_build::{build_rods, RodChainInput, RodInitialShape, RodMeshInput, RodPinPolicy},
    };
    use std::{
        future::Future,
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
    fn read(device: &wgpu::Device, queue: &wgpu::Queue, g: &ReferenceGradient) -> Vec<[f32; 4]> {
        let stage = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("private integrated gradient witness"),
            size: g.byte_len(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        g.encode(&mut enc);
        enc.copy_buffer_to_buffer(g.gradient(), 0, &stage, 0, g.byte_len());
        queue.submit(Some(enc.finish()));
        let sl = stage.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(wgpu::Maintain::Wait);
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let m = sl.get_mapped_range();
        let result = m
            .as_chunks::<16>()
            .0
            .iter()
            .map(|b| {
                std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
            })
            .collect();
        drop(m);
        stage.unmap();
        result
    }

    /// The actual shared vertex clear + optional rod scatter + resolve,
    /// not a full trajectory. A wrong insertion after resolve, extra clear
    /// or detached gradient would fail the independent analytic result.
    #[test]
    #[ignore = "Explicit actual Vulkan device only; shared rod gradient hook qualification"]
    fn optional_rod_hook_after_shared_clear_before_single_resolve() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = instance
            .enumerate_adapters(wgpu::Backends::VULKAN)
            .into_iter()
            .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
            .expect("actual discrete GPU required");
        println!("Actual adapter: {:?}", adapter.get_info());
        let (device, queue) = block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("private shared rod gradient hook"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .unwrap();
        let p = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.]];
        let rod_mesh = build_rods(RodMeshInput {
            positions: &p,
            masses: &[1., 1., 1.],
            pinned: &[false, false, false],
            chains: &[RodChainInput {
                chain_id: 1,
                particles: &[0, 1, 2],
                stretch_stiffness: &[2., 2.],
                bend_stiffness: &[3.],
                layer: 0,
            }],
            cluster_size: 2,
            pin_policy: RodPinPolicy::Explicit,
            initial_shape: RodInitialShape::ReviewedInitiallyStressed,
            wind_drag: [0.; 4],
        })
        .unwrap();
        let mesh = &rod_mesh.mesh;
        let inv = broadphase::validate(
            &mesh.broadphase_mesh(),
            Options {
                radius: 0.036,
                exclude_one_ring: false,
                vt_capacity: 64,
                ee_capacity: 0,
            },
        )
        .unwrap();
        let par = SimParameters {
            dt: 1. / 60.,
            gravity: 0.,
            damping: 0.3,
            mu: 30.,
            ka: 30.,
            contact_r: 0.012,
            contact_k: 1.8e4,
            friction: 0.35,
            query_radius: 0.036,
            rest_excl_r2: 0.,
            sphere: [0., -10., 0., 0.],
            sphere_vel: [0.; 3],
            sdf_k: 5e4,
            wind: [0.; 3],
            wind_drag: 0.,
            warp: 1.,
            weft: 1.,
            wind_lift: 0.35,
            floor: -10.,
            has_pin: false,
        };
        let mut g = ReferenceGradient::from_typed_mesh(&device, mesh, par, inv, vec![]).unwrap();
        assert_eq!(read(&device, &queue, &g), vec![[0.; 4]; 3]);
        let velocity = [[0.; 4]; 3];
        let input = rod_mesh.rod_input(&velocity);
        g.attach_rod(&device, &input).unwrap();
        assert!(matches!(
            g.attach_rod(&device, &input),
            Err(RodError::BadInventory)
        ));
        // Unit segments, right angle: zero axial stretch; kappa=(-1,1,0),
        // kb=3 gives (-3,3,0),(6,-6,0),(-3,3,0).
        let expected = [[-3., 3., 0., 0.], [6., -6., 0., 0.], [-3., 3., 0., 0.]];
        let first = read(&device, &queue, &g);
        assert_eq!(first, expected);
        assert_eq!(read(&device, &queue, &g), first); // clear exactly once per run
        println!("PASS actual shared gradient hook: {first:?}");
    }
}
