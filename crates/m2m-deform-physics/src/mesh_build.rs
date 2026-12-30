//! Typed mesh preprocessing derived from tinyNeDO mesh.js, pinned revision
//! 4add69b0a58375a8cace0a77036ca5d99e071dfa (Apache-2.0; see vendored
//! LICENSE/NOTICE/UPSTREAM.md). Ported to bounded Rust; stricter validation
//! rejects degenerate/nonmanifold and duplicate cells instead of creating
//! zero/inverted energy matrices. Preserve source insertion order and f32
//! accumulators. No asset mutation or automatic tetrahedralization.
use crate::{broadphase::Mesh, forward::Hierarchy};
use std::collections::{BTreeMap, BTreeSet};
type V = [f64; 3];
const MAX_VERTS: usize = 262_144;
const MAX_CELLS: usize = 524_288;
const MAX_NEIGHBORS: usize = 4_194_304;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshError {
    Inventory,
    Nonfinite,
    Material,
    Index,
    Duplicate,
    Degenerate,
    Nonmanifold,
    Disconnected,
    Limit,
}
#[derive(Clone, Copy, Debug)]
pub struct ClothOptions {
    pub density: f64,
    pub bending: f64,
    pub layer: u32,
    pub cluster_size: usize,
}
impl Default for ClothOptions {
    fn default() -> Self {
        Self {
            density: 0.28,
            bending: 1.2e-4,
            layer: 0,
            cluster_size: 16,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct TetOptions {
    pub density: f64,
    pub young: f64,
    pub poisson: f64,
    pub layer: u32,
    pub cluster_size: usize,
}
impl Default for TetOptions {
    fn default() -> Self {
        Self {
            density: 900.,
            young: 5000.,
            poisson: 0.36,
            layer: 10,
            cluster_size: 16,
        }
    }
}
#[derive(Debug)]
pub struct MeshData {
    pub positions: Vec<[f32; 4]>,
    pub rest: Vec<[f32; 4]>,
    pub pinned: Vec<bool>,
    pub faces: Vec<[u32; 4]>,
    pub face_dm_inv: Vec<[f32; 4]>,
    pub face_area: Vec<f32>,
    pub hinges: Vec<[u32; 4]>,
    pub hinge_weight: Vec<f32>,
    pub edges: Vec<[u32; 2]>,
    pub tets: Vec<[u32; 4]>,
    pub tet_dm_inv: Vec<[f32; 12]>,
    pub tet_mat: Vec<[f32; 4]>,
    pub rows: Vec<u32>,
    pub neighbors: Vec<u32>,
    pub cluster_id: Vec<u32>,
    pub cluster_inv_size: Vec<f32>,
    pub coarse_rows: Vec<u32>,
    pub coarse_neighbors: Vec<u32>,
    pub super_id: Vec<u32>,
    pub super_inv_size: Vec<f32>,
    pub super_rows: Vec<u32>,
    pub super_neighbors: Vec<u32>,
    pub rest_excl_r2: f32,
}
impl MeshData {
    pub fn broadphase_mesh(&self) -> Mesh<'_> {
        Mesh {
            rest: &self.rest,
            faces: &self.faces,
            edges: &self.edges,
            rows: &self.rows,
            neighbors: &self.neighbors,
        }
    }
    pub fn hierarchy(&self) -> Hierarchy<'_> {
        Hierarchy {
            vertex_count: self.rest.len(),
            csr_rows: &self.rows,
            csr_neighbors: &self.neighbors,
            cluster_id: &self.cluster_id,
            cluster_inv_size: &self.cluster_inv_size,
            coarse_rows: &self.coarse_rows,
            coarse_neighbors: &self.coarse_neighbors,
            super_id: &self.super_id,
            super_inv_size: &self.super_inv_size,
            super_rows: &self.super_rows,
            super_neighbors: &self.super_neighbors,
        }
    }
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|k| a[k] - b[k])
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(v: V) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}
fn point(p: &[[f32; 3]], i: u32) -> V {
    p[i as usize].map(f64::from)
}
fn check(
    p: &[[f32; 3]],
    pins: &[bool],
    cells: usize,
    layer: u32,
    size: usize,
    density: f64,
) -> Result<(), MeshError> {
    if p.is_empty()
        || p.len() > MAX_VERTS
        || cells == 0
        || cells > MAX_CELLS
        || pins.len() != p.len()
    {
        return Err(MeshError::Inventory);
    }
    if p.iter()
        .flatten()
        .any(|v| !v.is_finite() || v.abs() > 100_000.)
    {
        return Err(MeshError::Nonfinite);
    }
    if !density.is_finite()
        || !(1e-9..=1e9).contains(&density)
        || !(1..=256).contains(&size)
        || layer > 16_777_216
    {
        return Err(MeshError::Material);
    }
    Ok(())
}
fn ids<const N: usize>(v: [u32; N], n: usize) -> Result<[u32; N], MeshError> {
    if v.iter().any(|&v| v as usize >= n) {
        return Err(MeshError::Index);
    }
    let mut sorted = v;
    sorted.sort_unstable();
    if sorted.windows(2).any(|p| p[0] == p[1]) {
        return Err(MeshError::Duplicate);
    }
    Ok(sorted)
}
fn add_edge(adj: &mut [BTreeSet<u32>], a: u32, b: u32) {
    adj[a as usize].insert(b);
    adj[b as usize].insert(a);
}
fn csr(mut adj: Vec<BTreeSet<u32>>) -> Result<(Vec<u32>, Vec<u32>), MeshError> {
    let mut rows = Vec::with_capacity(adj.len() + 1);
    let mut neighbors = Vec::new();
    for (i, s) in adj.iter_mut().enumerate() {
        rows.push(neighbors.len() as u32);
        s.insert(i as u32);
        if neighbors.len() + s.len() > MAX_NEIGHBORS {
            return Err(MeshError::Limit);
        }
        neighbors.extend(s.iter().copied());
    }
    rows.push(neighbors.len() as u32);
    Ok((rows, neighbors))
}
struct Coarse {
    ids: Vec<u32>,
    inv: Vec<f32>,
    rows: Vec<u32>,
    neighbors: Vec<u32>,
}
fn coarse(rows: &[u32], neighbors: &[u32], size: usize) -> Result<Coarse, MeshError> {
    let n = rows.len() - 1;
    let mut ids = vec![u32::MAX; n];
    let mut inv = Vec::new();
    for seed in 0..n {
        if ids[seed] != u32::MAX {
            continue;
        }
        let id = inv.len() as u32;
        ids[seed] = id;
        let mut queue = vec![seed];
        let mut head = 0;
        while head < queue.len() && queue.len() < size {
            let u = queue[head];
            head += 1;
            for &v in &neighbors[rows[u] as usize..rows[u + 1] as usize] {
                if queue.len() == size {
                    break;
                }
                if ids[v as usize] == u32::MAX {
                    ids[v as usize] = id;
                    queue.push(v as usize);
                }
            }
        }
        inv.push((1. / queue.len() as f64) as f32);
    }
    let mut adj = vec![BTreeSet::new(); inv.len()];
    for u in 0..n {
        for &v in &neighbors[rows[u] as usize..rows[u + 1] as usize] {
            add_edge(&mut adj, ids[u], ids[v as usize]);
        }
    }
    let (rows, neighbors) = csr(adj)?;
    Ok(Coarse {
        ids,
        inv,
        rows,
        neighbors,
    })
}
fn base(
    p: &[[f32; 3]],
    pins: &[bool],
    layer: u32,
    size: usize,
    mass: &[f32],
    adj: Vec<BTreeSet<u32>>,
    floor: f64,
) -> Result<MeshData, MeshError> {
    if adj.iter().any(BTreeSet::is_empty) {
        return Err(MeshError::Disconnected);
    }
    let (rows, neighbors) = csr(adj)?;
    let c = coarse(&rows, &neighbors, size)?;
    let s = coarse(&c.rows, &c.neighbors, size)?;
    let positions = p
        .iter()
        .zip(mass)
        .map(|(p, &m)| [p[0], p[1], p[2], f64::from(m).max(floor) as f32])
        .collect::<Vec<_>>();
    if positions.iter().any(|p| p[3] <= 0. || !p[3].is_finite()) {
        return Err(MeshError::Nonfinite);
    }
    let rest = p.iter().map(|p| [p[0], p[1], p[2], layer as f32]).collect();
    Ok(MeshData {
        positions,
        rest,
        pinned: pins.to_vec(),
        faces: vec![],
        face_dm_inv: vec![],
        face_area: vec![],
        hinges: vec![],
        hinge_weight: vec![],
        edges: vec![],
        tets: vec![],
        tet_dm_inv: vec![],
        tet_mat: vec![],
        rows,
        neighbors,
        cluster_id: c.ids,
        cluster_inv_size: c.inv,
        coarse_rows: c.rows,
        coarse_neighbors: c.neighbors,
        super_id: s.ids,
        super_inv_size: s.inv,
        super_rows: s.rows,
        super_neighbors: s.neighbors,
        rest_excl_r2: 0.,
    })
}
fn key(a: u32, b: u32) -> [u32; 2] {
    [a.min(b), a.max(b)]
}
struct Edge {
    ends: [u32; 2],
    opp: Vec<(u32, f64)>,
}
pub fn build_cloth(
    p: &[[f32; 3]],
    triangles: &[[u32; 3]],
    pins: &[bool],
    opt: ClothOptions,
) -> Result<MeshData, MeshError> {
    check(
        p,
        pins,
        triangles.len(),
        opt.layer,
        opt.cluster_size,
        opt.density,
    )?;
    if !opt.bending.is_finite() || !(0. ..=1e9).contains(&opt.bending) {
        return Err(MeshError::Material);
    }
    let mut mass = vec![0f32; p.len()];
    let mut adj = vec![BTreeSet::new(); p.len()];
    let mut seen = BTreeSet::new();
    let mut edge_idx = BTreeMap::new();
    let mut edge_list: Vec<Edge> = Vec::new();
    let mut faces = Vec::with_capacity(triangles.len());
    let mut dm = Vec::with_capacity(triangles.len());
    let mut area_out = Vec::with_capacity(triangles.len());
    let mut sum_edge = 0.;
    for &[i0, i1, i2] in triangles {
        if !seen.insert(ids([i0, i1, i2], p.len())?) {
            return Err(MeshError::Duplicate);
        }
        let a = sub(point(p, i1), point(p, i0));
        let b = sub(point(p, i2), point(p, i0));
        let l = norm(a);
        if l <= 1e-8 {
            return Err(MeshError::Degenerate);
        }
        let unit = a.map(|v| v / l);
        let proj = dot(unit, b);
        let h = norm(std::array::from_fn(|k| b[k] - proj * unit[k]));
        if h <= 1e-8 {
            return Err(MeshError::Degenerate);
        }
        let area = 0.5 * l * h;
        let m = (opt.density * area) / 3.;
        for i in [i0, i1, i2] {
            mass[i as usize] = (f64::from(mass[i as usize]) + m) as f32;
        }
        faces.push([i0, i1, i2, 0]);
        dm.push([
            (1. / l) as f32,
            0.,
            (-proj / (l * h)) as f32,
            (1. / h) as f32,
        ]);
        area_out.push(area as f32);
        for (u, v, opp) in [(i0, i1, i2), (i1, i2, i0), (i2, i0, i1)] {
            add_edge(&mut adj, u, v);
            let k = key(u, v);
            let idx = *edge_idx.entry(k).or_insert_with(|| {
                let idx = edge_list.len();
                edge_list.push(Edge {
                    ends: k,
                    opp: vec![],
                });
                sum_edge += norm(sub(point(p, k[0]), point(p, k[1])));
                idx
            });
            let list = &mut edge_list[idx].opp;
            if list.len() >= 2 {
                return Err(MeshError::Nonmanifold);
            }
            list.push((opp, area));
        }
    }
    if edge_list.len() > MAX_CELLS {
        return Err(MeshError::Limit);
    }
    let avg = (mass.iter().map(|&x| f64::from(x)).sum::<f64>() / p.len() as f64).max(1e-4);
    let mut out = base(p, pins, opt.layer, opt.cluster_size, &mass, adj, avg * 0.2)?;
    out.faces = faces;
    out.face_dm_inv = dm;
    out.face_area = area_out;
    let avg_edge = sum_edge / edge_list.len() as f64;
    out.rest_excl_r2 = (avg_edge * 2.35).powi(2) as f32;
    for e in edge_list {
        out.edges.push(e.ends);
        if let [(a, a_area), (b, b_area)] = e.opp.as_slice() {
            let v = sub(point(p, e.ends[1]), point(p, e.ends[0]));
            let w = opt.bending * (3. * dot(v, v)) / (a_area + b_area).max(1e-8);
            out.hinges.push([*a, *b, e.ends[0], e.ends[1]]);
            out.hinge_weight.push(w as f32);
        }
    }
    if !out
        .face_dm_inv
        .iter()
        .flatten()
        .chain(&out.face_area)
        .chain(&out.hinge_weight)
        .chain([&out.rest_excl_r2])
        .all(|x| x.is_finite())
    {
        return Err(MeshError::Nonfinite);
    }
    Ok(out)
}
pub fn build_tets(
    p: &[[f32; 3]],
    cells: &[[u32; 4]],
    pins: &[bool],
    opt: TetOptions,
) -> Result<MeshData, MeshError> {
    check(
        p,
        pins,
        cells.len(),
        opt.layer,
        opt.cluster_size,
        opt.density,
    )?;
    if !opt.young.is_finite()
        || !(1e-9..=1e9).contains(&opt.young)
        || !opt.poisson.is_finite()
        || !(-0.99..0.499).contains(&opt.poisson)
    {
        return Err(MeshError::Material);
    }
    let mu = opt.young / (2. * (1. + opt.poisson));
    let lam = opt.young * opt.poisson / ((1. + opt.poisson) * (1. - 2. * opt.poisson));
    let mut mass = vec![0f32; p.len()];
    let mut adj = vec![BTreeSet::new(); p.len()];
    let mut seen = BTreeSet::new();
    let mut face_idx = BTreeMap::new();
    let mut face_list: Vec<([u32; 3], u8)> = Vec::new();
    let mut tets = Vec::with_capacity(cells.len());
    let mut tet_dm = Vec::with_capacity(cells.len());
    let mut tet_mat = Vec::with_capacity(cells.len());
    for &[i0, i1, mut i2, mut i3] in cells {
        if !seen.insert(ids([i0, i1, i2, i3], p.len())?) {
            return Err(MeshError::Duplicate);
        }
        let a = sub(point(p, i1), point(p, i0));
        let mut b = sub(point(p, i2), point(p, i0));
        let mut c = sub(point(p, i3), point(p, i0));
        let mut det = dot(a, cross(b, c));
        if det.abs() <= 1e-12 {
            return Err(MeshError::Degenerate);
        }
        if det < 0. {
            std::mem::swap(&mut i2, &mut i3);
            std::mem::swap(&mut b, &mut c);
            det = -det;
        }
        let vol = (det / 6.).max(1e-10);
        let ri = [cross(b, c), cross(c, a), cross(a, b)].map(|v| v.map(|v| (v / det) as f32));
        tets.push([i0, i1, i2, i3]);
        tet_dm.push([
            ri[0][0], ri[0][1], ri[0][2], 0., ri[1][0], ri[1][1], ri[1][2], 0., ri[2][0], ri[2][1],
            ri[2][2], 0.,
        ]);
        tet_mat.push([vol as f32, mu as f32, lam as f32, 0.]);
        let m = opt.density * vol * 0.25;
        for i in [i0, i1, i2, i3] {
            mass[i as usize] = (f64::from(mass[i as usize]) + m) as f32;
        }
        let cell = [i0, i1, i2, i3];
        for (i, &a) in cell.iter().enumerate() {
            for &b in &cell[i + 1..] {
                add_edge(&mut adj, a, b);
            }
        }
        for face in [[i0, i2, i1], [i0, i1, i3], [i1, i2, i3], [i0, i3, i2]] {
            let mut k = face;
            k.sort_unstable();
            let idx = *face_idx.entry(k).or_insert_with(|| {
                let i = face_list.len();
                face_list.push((face, 0));
                i
            });
            face_list[idx].1 += 1;
            if face_list[idx].1 > 2 {
                return Err(MeshError::Nonmanifold);
            }
        }
    }
    let mut out = base(p, pins, opt.layer, opt.cluster_size, &mass, adj, 1e-4)?;
    let mut seen_edges = BTreeSet::new();
    for (f, n) in face_list {
        if n != 1 {
            continue;
        }
        out.faces.push([f[0], f[1], f[2], 0]);
        for e in [key(f[0], f[1]), key(f[1], f[2]), key(f[2], f[0])] {
            if seen_edges.insert(e) {
                out.edges.push(e);
            }
        }
    }
    if out.faces.len() > MAX_CELLS || out.edges.len() > MAX_CELLS || out.faces.is_empty() {
        return Err(MeshError::Limit);
    }
    out.face_area = vec![0.; out.faces.len()];
    out.face_dm_inv = vec![[0.; 4]; out.faces.len()];
    out.tets = tets;
    out.tet_dm_inv = tet_dm;
    out.tet_mat = tet_mat;
    out.rest_excl_r2 = 0.01;
    if !out
        .tet_dm_inv
        .iter()
        .flatten()
        .chain(out.tet_mat.iter().flatten())
        .all(|x| x.is_finite())
    {
        return Err(MeshError::Nonfinite);
    }
    Ok(out)
}

/// Generic reviewed ordered strand input; IDs below are physics particle rows,
/// not file-format bone names. No automatic extraction, welding or attachment.
#[derive(Clone, Copy, Debug)]
pub struct RodChainInput<'a> {
    pub chain_id: u32,
    pub particles: &'a [u32],
    /// In chain segment order (particles.len()-1).
    pub stretch_stiffness: &'a [f32],
    /// In consecutive triple order (particles.len()-2).
    pub bend_stiffness: &'a [f32],
    /// Explicit source layer, exactly representable in rest.w.
    pub layer: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RodPinPolicy {
    /// Explicit caller pins, including an independently reviewed free rod or
    /// fully kinematic strand. The builder never adds/removes a pin.
    Explicit,
    /// For reviewed attached secondary chains: first particle is pinned,
    /// and at least one particle remains dynamic.
    AnchoredDynamic,
}

/// The pinned tinyNeDO bend energy has zero intrinsic curvature. This
/// explicit admission is NOT a curved-rest constitutive implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RodInitialShape {
    /// Admit straight geometry only wherever bend stiffness is nonzero.
    /// This is a geometric check, not a GPU zero-gradient certificate.
    StraightWhereBending,
    /// Explicitly reviewed initially stressed shape under zero-rest-curvature
    /// law. A bent chain may straighten even with a stationary driver.
    ReviewedInitiallyStressed,
    /// Explicit natural rest for the separate intrinsic turn-angle law.
    /// Requires the intrinsic runtime constructor and explicit rigidities;
    /// the original pinned zero-curvature runtime refuses this mode.
    IntrinsicReviewedRest,
}

#[derive(Clone, Copy, Debug)]
pub struct RodMeshInput<'a> {
    /// Actual finite Float32 world-space positions, metres, in stable row order.
    pub positions: &'a [[f32; 3]],
    /// Explicit positive per-particle mass, never inferred from geometry.
    pub masses: &'a [f32],
    pub pinned: &'a [bool],
    pub chains: &'a [RodChainInput<'a>],
    pub cluster_size: usize,
    pub pin_policy: RodPinPolicy,
    pub initial_shape: RodInitialShape,
    /// Existing rod shader relative-flow vector xyz and drag w. Not an
    /// implicit water, wind, gravity or buoyancy preset.
    pub wind_drag: [f32; 4],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RodMeshError {
    Mesh(MeshError),
    Rod(crate::rod::RodError),
    DuplicateChain(u32),
    DuplicateParticle(u32),
    MissingParticle(u32),
    ChainShape(u32),
    ChainLayer(u32),
    ChainPinPolicy(u32),
    InvalidMass(usize),
    InvalidStiffness(u32),
    DegenerateSegment { chain: u32, segment: usize },
    CurvedInitialShape { chain: u32, bend: usize },
}
impl From<MeshError> for RodMeshError {
    fn from(value: MeshError) -> Self {
        Self::Mesh(value)
    }
}
impl From<crate::rod::RodError> for RodMeshError {
    fn from(value: crate::rod::RodError) -> Self {
        Self::Rod(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RodChainRows {
    pub chain_id: u32,
    pub particles: Vec<u32>,
    pub segment_range: std::ops::Range<usize>,
    pub bend_range: std::ops::Range<usize>,
    pub layer: u32,
}

/// Detached reusable graph and exact pinned rod metadata. No actual solver
/// step, pin trajectory, collision, renderer or skeletal export is implied.
#[derive(Debug)]
pub struct RodMeshData {
    pub mesh: MeshData,
    pub chains: Vec<RodChainRows>,
    pub segments: Vec<crate::rod::Segment>,
    pub bends: Vec<crate::rod::Bend>,
    pub wind_drag: [f32; 4],
    pub initial_shape: RodInitialShape,
}
impl RodMeshData {
    /// Initial admitted positions and rod metadata, with independently
    /// supplied velocity rows. This is not a dynamic-position readback;
    /// a future coupled pass must bind its actual GPU candidate/velocity.
    pub fn rod_input<'a>(&'a self, velocities: &'a [[f32; 4]]) -> crate::rod::RodInput<'a> {
        crate::rod::RodInput {
            positions: &self.mesh.positions,
            velocities,
            segments: &self.segments,
            bends: &self.bends,
            wind_drag: self.wind_drag,
        }
    }
}

/// Build a 1D rod-only graph using the existing CSR/coarse/base machinery.
/// The caller supplies authoritative positions, masses, chains and pins.
/// All particles must occur exactly once in one chain; no inter-chain
/// adjacency is invented. Broadphase edges use existing canonical endpoint
/// order but rod constraints retain explicit chain orientation/order.
pub fn build_rods(input: RodMeshInput<'_>) -> Result<RodMeshData, RodMeshError> {
    use crate::rod::{self, Bend, Segment};
    use RodMeshError::*;
    let p = input.positions;
    if input.masses.len() != p.len() || input.chains.is_empty() || input.chains.len() > p.len() {
        return Err(Mesh(MeshError::Inventory));
    }
    let count = input.chains.iter().try_fold(0usize, |total, chain| {
        if chain.particles.len() < 2
            || chain.stretch_stiffness.len() != chain.particles.len() - 1
            || chain.bend_stiffness.len() != chain.particles.len() - 2
        {
            return Err(ChainShape(chain.chain_id));
        }
        total
            .checked_add(chain.particles.len() - 1)
            .filter(|&n| n <= MAX_CELLS)
            .ok_or(Mesh(MeshError::Limit))
    })?;
    // Use existing shared geometry/resource/cluster validation. Density is
    // not used for rods: every positive explicit mass is preserved exactly.
    check(p, input.pinned, count, 0, input.cluster_size, 1.)?;
    for (i, &mass) in input.masses.iter().enumerate() {
        if !mass.is_finite() || mass <= 0. {
            return Err(InvalidMass(i));
        }
    }
    if !input.wind_drag.iter().all(|v| v.is_finite()) {
        return Err(Rod(rod::RodError::NonfiniteState));
    }
    if input.wind_drag[3] < 0. {
        return Err(Rod(rod::RodError::BadMaterial));
    }
    let mut ids = BTreeSet::new();
    let mut occupied = vec![false; p.len()];
    let mut adjacency = vec![BTreeSet::new(); p.len()];
    let mut layers = vec![0u32; p.len()];
    let mut segments = Vec::with_capacity(count);
    let mut bends = Vec::with_capacity(count);
    let mut edges = Vec::with_capacity(count);
    let mut chains = Vec::with_capacity(input.chains.len());
    for chain in input.chains {
        let id = chain.chain_id;
        if !ids.insert(id) {
            return Err(DuplicateChain(id));
        }
        if chain.layer > 16_777_216 {
            return Err(ChainLayer(id));
        }
        if chain
            .stretch_stiffness
            .iter()
            .chain(chain.bend_stiffness)
            .any(|v| !v.is_finite() || *v < 0.)
        {
            return Err(InvalidStiffness(id));
        }
        for &particle in chain.particles {
            let at = particle as usize;
            if at >= p.len() {
                return Err(Mesh(MeshError::Index));
            }
            if occupied[at] {
                return Err(DuplicateParticle(particle));
            }
            occupied[at] = true;
            layers[at] = chain.layer;
        }
        if input.pin_policy == RodPinPolicy::AnchoredDynamic
            && (!input.pinned[chain.particles[0] as usize]
                || chain.particles.iter().all(|&i| input.pinned[i as usize]))
        {
            return Err(ChainPinPolicy(id));
        }
        let start = segments.len();
        let bend_start = bends.len();
        let mut unit = Vec::<V>::with_capacity(chain.particles.len() - 1);
        for (i, pair) in chain.particles.windows(2).enumerate() {
            let a = pair[0];
            let b = pair[1];
            let delta = sub(point(p, b), point(p, a));
            let exact = norm(delta);
            let represented = exact as f32;
            // Pinned rod::validate and WGSL divide by this same length.
            // Check the represented value, not just original f64 distance.
            if !represented.is_finite() || represented <= 1e-5 {
                return Err(DegenerateSegment {
                    chain: id,
                    segment: i,
                });
            }
            unit.push(delta.map(|v| v / exact));
            segments.push(Segment {
                nodes: [a, b],
                rest_length: represented,
                stiffness: chain.stretch_stiffness[i],
            });
            edges.push(key(a, b));
            add_edge(&mut adjacency, a, b);
        }
        for (i, triple) in chain.particles.windows(3).enumerate() {
            let stiffness = chain.bend_stiffness[i];
            // The input coordinates are promoted exact f32 values. Refuse
            // genuinely curved geometry under "straight" admission; no
            // attempt to flatten points or modify the pinned shader energy.
            if input.initial_shape == RodInitialShape::StraightWhereBending
                && stiffness > 0.
                && norm(sub(unit[i + 1], unit[i])) > 8. * f64::EPSILON
            {
                return Err(CurvedInitialShape { chain: id, bend: i });
            }
            bends.push(Bend {
                nodes: [triple[0], triple[1], triple[2]],
                stiffness,
                rest_lengths: [
                    segments[start + i].rest_length,
                    segments[start + i + 1].rest_length,
                ],
            });
        }
        chains.push(RodChainRows {
            chain_id: id,
            particles: chain.particles.to_vec(),
            segment_range: start..segments.len(),
            bend_range: bend_start..bends.len(),
            layer: chain.layer,
        });
    }
    if let Some(i) = occupied.iter().position(|&x| !x) {
        return Err(MissingParticle(i as u32));
    }
    // Existing base constructs ordered CSR, BFS clusters and superclusters.
    // Floor zero preserves every explicitly positive mass bit-for-bit.
    let mut mesh = base(
        p,
        input.pinned,
        0,
        input.cluster_size,
        input.masses,
        adjacency,
        0.,
    )?;
    mesh.edges = edges;
    for (r, layer) in mesh.rest.iter_mut().zip(layers) {
        r[3] = layer as f32;
    }
    let output = RodMeshData {
        mesh,
        chains,
        segments,
        bends,
        wind_drag: input.wind_drag,
        initial_shape: input.initial_shape,
    };
    // Validate the actual shared rod metadata shape with a disposable
    // validation-only velocity inventory. This is not initial simulation
    // state, nor a default velocity policy for the later runtime.
    let validation_velocity = vec![[0.; 4]; p.len()];
    rod::validate(&output.rod_input(&validation_velocity))?;
    Ok(output)
}
