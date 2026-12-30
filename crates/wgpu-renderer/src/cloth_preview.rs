//! Explicit, private post-LBS cloth surface frame. No source geometry mutation,
//! no arbitrary material replacement; ordinary one-primitive draw only.
use crate::{RendererError, SkinnedRig, Vertex};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) const STRIDE: u64 = 48;
pub(crate) const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![13=>Float32x4,14=>Float32x4,15=>Float32x4];
const MAX_ROWS: usize = 32_768;
const DIRECTION_DOT: f64 = 0.9999;
const SAME_POINT_M: f64 = 1e-5;
type V = [f64; 3];
fn error(s: &str) -> RendererError {
    RendererError::InvalidScene(format!("PRIVATE_CLOTH: {s}"))
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: V, b: V) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: V) -> Result<V, RendererError> {
    let l = dot(a, a).sqrt();
    if !l.is_finite() || l < 1e-12 {
        return Err(error("degenerate normal/tangent frame"));
    }
    Ok(a.map(|x| x / l))
}
fn add(a: &mut V, b: V, w: f64) {
    for i in 0..3 {
        a[i] += b[i] * w;
    }
}
fn same(a: V, b: V) -> bool {
    dot(sub(a, b), sub(a, b)).sqrt() <= SAME_POINT_M
}

/// These are verified native accessor/vertex IDs from the existing canonical
/// host candidate, not expanded triangle corners. Only free rows may move;
/// explicit reviewed split-vertex groups retain separate UV/material rows.
#[derive(Clone, Debug)]
pub struct ClothSurfaceInput {
    pub positions: Vec<(u32, [f32; 3])>,
    pub selected_faces: Vec<u32>,
    pub reviewed_groups: Vec<Vec<u32>>,
    pub held_out: Vec<(u32, [f32; 3])>,
}
#[derive(Debug)]
pub(crate) struct Frame {
    pub(crate) lane: Vec<u8>,
    pub(crate) min: [f32; 3],
    pub(crate) max: [f32; 3],
}

pub(crate) fn validate_rig(rig: &SkinnedRig) -> Result<(), RendererError> {
    if rig.vertices.is_empty()
        || rig.vertices.len() > MAX_ROWS
        || rig.indices.is_empty()
        || !rig.indices.len().is_multiple_of(3)
        || rig.primitive_count != 1
        || rig.mesh_count != 1
        || !rig.material_parts.is_empty()
        || rig.animation.is_some()
    {
        return Err(error(
            "requires uncompacted single ordinary primitive and static skeleton graph",
        ));
    }
    let m = &rig.material;
    if m.phong.is_some()
        || !m.opaque_layers.is_empty()
        || m.pbr.is_some_and(|p| {
            matches!(p.alpha, m2m_scene::AlphaMode::Blend)
                || p.weight_heat_preview
                || p.weight_index_preview
        })
    {
        return Err(error(
            "Phong displacement, layered/blend or diagnostic material unsupported",
        ));
    }
    Ok(())
}
fn skin(v: &Vertex, matrices: &[[f32; 16]], point: bool, p: [f32; 3]) -> Result<V, RendererError> {
    // Same four lanes and column-major order as ordinary WGSL. No identity
    // joint insertion, no changing weights; this CPU sample is only the
    // geometric reconstruction/fit witness, original draws remain GPU LBS.
    let mut m = [0_f32; 16];
    for (&j, &w) in v.joints.iter().zip(&v.weights) {
        let a = matrices
            .get(j as usize)
            .ok_or_else(|| error("missing joint matrix"))?;
        for k in 0..16 {
            m[k] += a[k] * w;
        }
    }
    let a: V = std::array::from_fn(|r| {
        f64::from(
            m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + if point { m[12 + r] } else { 0. },
        )
    });
    if a.iter().any(|x| !x.is_finite() || x.abs() > 100_000.) {
        return Err(error("nonfinite skinned point/direction"));
    }
    Ok(a)
}
#[derive(Clone, Copy)]
struct Fan {
    area: V,
    angle: V,
    tangent: V,
    bitangent: V,
    uv_ok: bool,
}
impl Default for Fan {
    fn default() -> Self {
        Self {
            area: [0.; 3],
            angle: [0.; 3],
            tangent: [0.; 3],
            bitangent: [0.; 3],
            uv_ok: true,
        }
    }
}
fn fans(
    rig: &SkinnedRig,
    p: &[V],
    needed: &BTreeSet<usize>,
    uv_map: bool,
) -> Result<Vec<Fan>, RendererError> {
    let mut out = vec![Fan::default(); p.len()];
    for tri in rig.indices.as_chunks::<3>().0 {
        let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        if ids.iter().any(|&i| i >= p.len()) {
            return Err(error("index mismatch"));
        }
        if !ids.iter().any(|i| needed.contains(i)) {
            continue;
        }
        let [a, b, c] = ids.map(|i| p[i]);
        let e = sub(b, a);
        let f = sub(c, a);
        let normal = cross(e, f);
        let n = unit(normal)?;
        let uv = ids.map(|i| {
            if uv_map {
                rig.vertices[i].pbr_uv[1]
            } else {
                rig.vertices[i].tex_coord
            }
        });
        let s = f64::from(uv[1][0] - uv[0][0]);
        let t = f64::from(uv[1][1] - uv[0][1]);
        let u = f64::from(uv[2][0] - uv[0][0]);
        let v = f64::from(uv[2][1] - uv[0][1]);
        let det = s * v - t * u;
        let uv_ok = det.is_finite() && det.abs() > 1e-12;
        let tx: V = if uv_ok {
            std::array::from_fn(|k| (e[k] * v - f[k] * t) / det)
        } else {
            [0.; 3]
        };
        let bx: V = if uv_ok {
            std::array::from_fn(|k| (f[k] * s - e[k] * u) / det)
        } else {
            [0.; 3]
        };
        for k in 0..3 {
            let i = ids[k];
            if !needed.contains(&i) {
                continue;
            }
            let a = unit(sub(p[ids[(k + 1) % 3]], p[i]))?;
            let b = unit(sub(p[ids[(k + 2) % 3]], p[i]))?;
            let angle = dot(a, b).clamp(-1., 1.).acos();
            let x = &mut out[i];
            add(&mut x.area, normal, 1.);
            add(&mut x.angle, n, angle);
            add(&mut x.tangent, tx, angle);
            add(&mut x.bitangent, bx, angle);
            x.uv_ok &= uv_ok;
        }
    }
    Ok(out)
}
fn normal(f: Fan, angle: bool) -> Result<V, RendererError> {
    unit(if angle { f.angle } else { f.area })
}
fn tangent(f: Fan, n: V) -> Result<[f32; 4], RendererError> {
    if !f.uv_ok {
        return Err(error("degenerate source UV tangent fan"));
    }
    let t = unit(std::array::from_fn(|i| {
        f.tangent[i] - n[i] * dot(n, f.tangent)
    }))?;
    let h = dot(cross(n, t), f.bitangent);
    if !h.is_finite() || h.abs() < 1e-12 {
        return Err(error("ambiguous tangent handedness"));
    }
    Ok([
        t[0] as f32,
        t[1] as f32,
        t[2] as f32,
        if h > 0. { 1. } else { -1. },
    ])
}
fn tangent_near(a: [f32; 4], b: [f32; 4]) -> bool {
    a[3] == b[3]
        && dot(
            [a[0], a[1], a[2]].map(f64::from),
            [b[0], b[1], b[2]].map(f64::from),
        ) >= DIRECTION_DOT
}

/// Explicit alternative to reconstructing a geometric normal. A local
/// deformation gradient is fitted between actual accepted skinned surface
/// edges and candidate edges; authored skinned normals are then covectors
/// transported by F^{-T}. The fan normal is ONLY a rank-completing material
/// director, never substituted for the actual authored shading normal.
/// Unit normal thickness is an explicit membrane assumption, not a full
/// volumetric deformation or an inference about arbitrary overlapping shell.
const TRANSPORT_MAX_REL_EDGE_RESIDUAL: f64 = 0.02;
const TRANSPORT_MAX_CONDITION: f64 = 100.;
const TRANSPORT_MAX_EDGE_RATIO: f64 = 4.;
fn norm(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn outer(a: V, b: V) -> m2m_scene::Affine64 {
    let mut x = [0.; 12];
    for c in 0..3 {
        for r in 0..3 {
            x[c * 3 + r] = a[r] * b[c];
        }
    }
    m2m_scene::Affine64(x)
}
fn sum_outer(a: &mut m2m_scene::Affine64, b: m2m_scene::Affine64, weight: f64) {
    for i in 0..9 {
        a.0[i] += b.0[i] * weight;
    }
}
fn scale_linear(a: m2m_scene::Affine64, w: f64) -> m2m_scene::Affine64 {
    m2m_scene::Affine64(a.0.map(|x| x * w))
}
fn frob(a: m2m_scene::Affine64) -> f64 {
    a.0[..9].iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn gradient(
    edges: &[(V, V)],
    before_director: V,
    after_director: V,
) -> Result<Option<m2m_scene::Affine64>, RendererError> {
    use m2m_scene::Affine64;
    if edges.len() < 2 || edges.len() > 256 {
        return Err(error(
            "authored normal transport requires 2..256 unique same-surface neighbor edges",
        ));
    }
    let mut aa = Affine64([0.; 12]);
    let mut ba = Affine64([0.; 12]);
    let mut weight_sum = 0.;
    for &(x, y) in edges {
        let a = norm(x);
        let b = norm(y);
        if !a.is_finite()
            || !b.is_finite()
            || a < 1e-6
            || b < 1e-6
            || !(1. / TRANSPORT_MAX_EDGE_RATIO..=TRANSPORT_MAX_EDGE_RATIO).contains(&(b / a))
        {
            return Err(error(
                "authored normal transport edge strain/extent refused",
            ));
        }
        let w = 1. / (a * a);
        sum_outer(&mut aa, outer(x, x), w);
        sum_outer(&mut ba, outer(y, x), w);
        weight_sum += 1.;
    }
    let n = unit(before_director)?;
    let m = unit(after_director)?;
    // Reject director not supported by an independent non-collinear edge
    // fan, and validate normal-axis completion against all observed edges.
    let plane_rank = edges.iter().enumerate().any(|(i, (a, _))| {
        edges[i + 1..]
            .iter()
            .any(|(b, _)| dot(unit(cross(*a, *b)).unwrap_or([0.; 3]), n).abs() > 0.05)
    });
    if !plane_rank {
        return Err(error("authored normal transport surface rank deficient"));
    }
    sum_outer(&mut aa, outer(n, n), weight_sum);
    sum_outer(&mut ba, outer(m, n), weight_sum);
    // Normalize covariance before inversion so tiny physical cells don't
    // trigger an arbitrary determinant epsilon. Condition still checked.
    let aa = scale_linear(aa, 1. / weight_sum);
    let ba = scale_linear(ba, 1. / weight_sum);
    let ai = aa
        .inverse()
        .ok_or_else(|| error("authored normal transport covariance singular"))?;
    if frob(aa) * frob(ai) > TRANSPORT_MAX_CONDITION {
        return Err(error(
            "authored normal transport covariance ill-conditioned",
        ));
    }
    if edges.iter().all(|(a, b)| a == b) && n == m {
        return Ok(None);
    }
    let f = ba.compose(ai);
    let fi = f
        .inverse()
        .ok_or_else(|| error("authored normal transport gradient singular"))?;
    let [a, b, c, d, e, g, h, i, j, _, _, _] = f.0;
    let det = a * (e * j - g * i) - d * (b * j - c * i) + h * (b * g - c * e);
    if !det.is_finite() || det <= 0. || frob(f) * frob(fi) > TRANSPORT_MAX_CONDITION {
        return Err(error(
            "authored normal transport inverted/ill-conditioned gradient",
        ));
    }
    for &(x, y) in edges {
        if norm(sub(f.transform_vector(x), y)) > 1e-6 + TRANSPORT_MAX_REL_EDGE_RESIDUAL * norm(y) {
            return Err(error(
                "authored normal transport neighbor residual exceeds measured affine support",
            ));
        }
    }
    if norm(sub(f.transform_vector(n), m)) > TRANSPORT_MAX_REL_EDGE_RESIDUAL {
        return Err(error("authored normal transport director residual"));
    }
    Ok(Some(f))
}
fn covector(f: m2m_scene::Affine64, n: V) -> Result<V, RendererError> {
    let inv = f
        .inverse()
        .ok_or_else(|| error("authored normal transport inverse missing"))?;
    unit(std::array::from_fn(|r| {
        inv.0[r * 3] * n[0] + inv.0[r * 3 + 1] * n[1] + inv.0[r * 3 + 2] * n[2]
    }))
}
fn transport_neighbors(
    rig: &SkinnedRig,
    affected: &BTreeSet<usize>,
    smooth: &[Vec<usize>],
    base: &[V],
    world: &[V],
) -> Result<BTreeMap<usize, Vec<(V, V)>>, RendererError> {
    let mut adj = BTreeMap::<usize, BTreeSet<usize>>::new();
    for t in rig.indices.chunks_exact(3) {
        for i in 0..3 {
            let v = t[i] as usize;
            if affected.contains(&v) {
                adj.entry(v)
                    .or_default()
                    .extend([t[(i + 1) % 3] as usize, t[(i + 2) % 3] as usize]);
            }
        }
    }
    for group in smooth {
        let all = group
            .iter()
            .filter_map(|i| adj.get(i))
            .flat_map(|x| x.iter().copied())
            .collect::<BTreeSet<_>>();
        for &i in group {
            adj.insert(i, all.clone());
        }
    }
    let mut out = BTreeMap::new();
    for &i in affected {
        let mut edges = Vec::new();
        for &j in adj
            .get(&i)
            .ok_or_else(|| error("authored normal transport missing incident fan"))?
        {
            if j >= base.len() {
                return Err(error("authored normal transport neighbor extent"));
            }
            let x = sub(base[j], base[i]);
            let y = sub(world[j], world[i]);
            if x == [0.; 3] && y == [0.; 3] {
                continue;
            }
            if !edges.contains(&(x, y)) {
                edges.push((x, y));
            }
        }
        out.insert(i, edges);
    }
    Ok(out)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShadingMode {
    Geometric,
    AuthoredTransport,
}

impl Frame {
    pub(crate) fn prepare(
        rig: &SkinnedRig,
        matrices: &[[f32; 16]],
        input: &ClothSurfaceInput,
    ) -> Result<Self, RendererError> {
        Self::prepare_mode(rig, matrices, input, ShadingMode::Geometric)
    }
    pub(crate) fn prepare_transport(
        rig: &SkinnedRig,
        matrices: &[[f32; 16]],
        input: &ClothSurfaceInput,
    ) -> Result<Self, RendererError> {
        Self::prepare_mode(rig, matrices, input, ShadingMode::AuthoredTransport)
    }
    fn prepare_mode(
        rig: &SkinnedRig,
        matrices: &[[f32; 16]],
        input: &ClothSurfaceInput,
        mode: ShadingMode,
    ) -> Result<Self, RendererError> {
        validate_rig(rig)?;
        let n = rig.vertices.len();
        if matrices.len() != rig.joint_count()
            || matrices.iter().flatten().any(|x| !x.is_finite())
            || input.positions.is_empty()
            || input.positions.len() > n
            || input.selected_faces.is_empty()
            || input.selected_faces.len() > rig.indices.len() / 3
            || input.reviewed_groups.len() > n
            || input.held_out.is_empty()
        {
            return Err(error("invalid frame inventory"));
        }
        let over = input
            .positions
            .iter()
            .map(|&(i, p)| (i as usize, p.map(f64::from)))
            .collect::<BTreeMap<_, _>>();
        if over.len() != input.positions.len()
            || over
                .iter()
                .any(|(&i, p)| i >= n || p.iter().any(|x| !x.is_finite() || x.abs() > 100_000.))
        {
            return Err(error("invalid override row"));
        }
        let faces = input
            .selected_faces
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        if faces.len() != input.selected_faces.len()
            || faces.iter().any(|&i| i as usize >= rig.indices.len() / 3)
        {
            return Err(error("invalid face selection"));
        }
        let mut affected = BTreeSet::new();
        for (i, tri) in rig.indices.as_chunks::<3>().0.iter().enumerate() {
            if tri.iter().any(|v| over.contains_key(&(*v as usize))) {
                if !faces.contains(&(i as u32)) {
                    return Err(error("override touches unselected face"));
                }
                affected.extend(tri.iter().map(|&v| v as usize));
            }
        }
        if over.keys().any(|i| !affected.contains(i)) {
            return Err(error("unreferenced override row"));
        }
        let rest = rig
            .vertices
            .iter()
            .map(|v| v.position.map(f64::from))
            .collect::<Vec<_>>();
        let base = rig
            .vertices
            .iter()
            .map(|v| skin(v, matrices, true, v.position))
            .collect::<Result<Vec<_>, _>>()?;
        let mut world = base.clone();
        for (&i, &p) in &over {
            world[i] = p;
        }
        let held = input.held_out.iter().copied().collect::<BTreeMap<_, _>>();
        if held.len() != input.held_out.len()
            || held.iter().any(|(&i, &p)| {
                i as usize >= n
                    || over.contains_key(&(i as usize))
                    || !same(base[i as usize], p.map(f64::from))
            })
        {
            return Err(error("held-out primary geometry mismatch"));
        }
        let mut grouped = BTreeSet::new();
        let mut smooth = Vec::<Vec<usize>>::new();
        for group in &input.reviewed_groups {
            if group.len() < 2 || group.len() > n {
                return Err(error("malformed seam group"));
            }
            let first = group[0] as usize;
            if first >= n {
                return Err(error("seam index"));
            }
            let mut by_direction = BTreeMap::<[u32; 3], Vec<usize>>::new();
            for &v in group {
                let i = v as usize;
                if i >= n
                    || !grouped.insert(i)
                    || rest[i] != rest[first]
                    || over.contains_key(&i) != over.contains_key(&first)
                    || !same(world[i], world[first])
                {
                    return Err(error("seam identity/position disagreement"));
                }
                by_direction
                    .entry(rig.vertices[i].normal.map(f32::to_bits))
                    .or_default()
                    .push(i);
            }
            // Same authored normal means one smooth fan across a reviewed UV
            // split. Different normals are separate hard-edge fans; never weld
            // a crease. Tangent fans always remain per original UV vertex.
            for g in by_direction.into_values() {
                if g.iter().any(|i| affected.contains(i)) {
                    affected.extend(&g);
                    smooth.push(g);
                }
            }
        }
        let has_normal_map = rig.material.pbr_maps[1].is_some();
        let mut before = fans(rig, &rest, &affected, has_normal_map)?;
        let mut baseline = fans(rig, &base, &affected, has_normal_map)?;
        let mut after = fans(rig, &world, &affected, has_normal_map)?;
        for g in &smooth {
            for f in [&mut before, &mut baseline, &mut after] {
                let mut area = [0.; 3];
                let mut angle = [0.; 3];
                for &i in g {
                    add(&mut area, f[i].area, 1.);
                    add(&mut angle, f[i].angle, 1.);
                }
                for &i in g {
                    f[i].area = area;
                    f[i].angle = angle;
                }
            }
        }
        let transport = if mode == ShadingMode::AuthoredTransport {
            Some(transport_neighbors(rig, &affected, &smooth, &base, &world)?)
        } else {
            None
        };
        let mut lane = vec![0_u8; n * STRIDE as usize];
        for &i in &affected {
            let v = &rig.vertices[i];
            if let Some(neighbors) = &transport {
                let f = gradient(&neighbors[&i], baseline[i].area, after[i].area)?;
                let authored = unit(skin(v, matrices, false, v.normal)?)?;
                let transported = f
                    .map(|f| covector(f, authored))
                    .transpose()?
                    .unwrap_or(authored);
                if !over.contains_key(&i) {
                    if dot(authored, transported) < DIRECTION_DOT {
                        return Err(error(
                            "authored normal transport would alter pinned/noncloth shading",
                        ));
                    }
                    continue;
                }
                let p = world[i].map(|x| x as f32);
                // No director deformation means no new shading arithmetic
                // at all: GPU retains exact ordinary authored normal/tangent.
                let mut data = [p[0], p[1], p[2], 1., 0., 0., 0., 0., 0., 0., 0., 0.];
                if let Some(f) = f {
                    let t = if v.tangent[3] == 0. {
                        [0.; 4]
                    } else {
                        if v.tangent[3] != 1. && v.tangent[3] != -1. {
                            return Err(error("authored normal transport tangent handedness"));
                        }
                        let original = skin(
                            v,
                            matrices,
                            false,
                            [v.tangent[0], v.tangent[1], v.tangent[2]],
                        )?;
                        let direction = f.transform_vector(original);
                        let t = unit(std::array::from_fn(|k| {
                            direction[k] - transported[k] * dot(transported, direction)
                        }))?;
                        [t[0] as f32, t[1] as f32, t[2] as f32, v.tangent[3]]
                    };
                    data[4..8].copy_from_slice(&[
                        transported[0] as f32,
                        transported[1] as f32,
                        transported[2] as f32,
                        1.,
                    ]);
                    data[8..].copy_from_slice(&t);
                } else if p == base[i].map(|x| x as f32) {
                    continue;
                }
                for (k, x) in data.iter().enumerate() {
                    lane[i * 48 + k * 4..i * 48 + k * 4 + 4].copy_from_slice(&x.to_le_bytes());
                }
                continue;
            }
            let authored = unit(v.normal.map(f64::from))?;
            let area = normal(before[i], false)?;
            let angle = normal(before[i], true)?;
            let a = dot(authored, area);
            let b = dot(authored, angle);
            if a.max(b) < DIRECTION_DOT {
                return Err(error(
                    "authored smoothing fan not expressible by admitted area/angle rule",
                ));
            }
            // If rest cannot distinguish area from angle weighting and the
            // proposed result would differ, no authored smoothing rule has
            // actually been established: refuse rather than guess.
            if a >= DIRECTION_DOT
                && b >= DIRECTION_DOT
                && dot(normal(after[i], false)?, normal(after[i], true)?) < DIRECTION_DOT
            {
                return Err(error("ambiguous authored smoothing rule"));
            }
            let use_angle = b >= a;
            let next = normal(after[i], use_angle)?;
            if !over.contains_key(&i) {
                // Non-free rows retain the exact existing shader normal. A
                // cloth bend requiring a changed shared fan is not admitted.
                let unchanged = normal(baseline[i], use_angle)?;
                if dot(unchanged, next) < DIRECTION_DOT {
                    return Err(error("cloth would change a pinned/noncloth shading fan"));
                }
                continue;
            }
            let t = if v.tangent[3] == 0. {
                [0.; 4]
            } else {
                let original = tangent(before[i], authored)?;
                if !tangent_near(original, v.tangent) {
                    return Err(error("authored tangent basis not independently reproduced"));
                }
                let next_t = tangent(after[i], next)?;
                if next_t[3] != v.tangent[3] {
                    return Err(error("cloth tangent handedness changed"));
                }
                next_t
            };
            let p = world[i].map(|x| x as f32);
            let normal = next.map(|x| x as f32);
            let data = [
                p[0], p[1], p[2], 1., normal[0], normal[1], normal[2], 1., t[0], t[1], t[2], t[3],
            ];
            for (k, x) in data.iter().enumerate() {
                lane[i * 48 + k * 4..i * 48 + k * 4 + 4].copy_from_slice(&x.to_le_bytes());
            }
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in world {
            for k in 0..3 {
                min[k] = min[k].min(p[k] as f32);
                max[k] = max[k].max(p[k] as f32)
            }
        }
        Ok(Self { lane, min, max })
    }
}

/// Separate shader variant, no change to default source strings or layout.
/// Both shaded and depth-only routes replace identical post-LBS world xyz.
pub(crate) fn shader(base: &str, shadow: bool) -> String {
    let mut s=base.replacen("struct VertexIn {","struct VertexIn {\n    @location(13) cloth_position: vec4f,\n    @location(14) cloth_normal: vec4f,\n    @location(15) cloth_tangent: vec4f,",1);
    if shadow {
        s=s.replacen("    out.position=uniforms.view_proj*world;","    if input.cloth_position.w>0.5 { world=vec4f(input.cloth_position.xyz,1.0); }\n    out.position=uniforms.view_proj*world;",1);
    } else {
        s=s.replacen("    let normal = normalize((skin * vec4f(input.normal, 0.0)).xyz);","    var normal = normalize((skin * vec4f(input.normal, 0.0)).xyz);\n    if input.cloth_position.w>0.5 { world=vec4f(input.cloth_position.xyz,1.0); } if input.cloth_normal.w>0.5 { normal=input.cloth_normal.xyz; }",1).replacen("    return output;","    if input.cloth_normal.w>0.5 { output.tangent=input.cloth_tangent; }\n    return output;",1);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    fn triangle() -> SkinnedRig {
        let vertices = [[-0.6, 0.2, 0.], [0.6, 0.2, 0.], [0., 0.8, 0.]]
            .map(|position| Vertex {
                position,
                normal: [0., 0., 1.],
                joints: [0; 4],
                weights: [1., 0., 0., 0.],
                tex_coord: [0.; 2],
                pbr_uv: [[0.; 2]; 6],
                tangent: [0.; 4],
                color: [1.; 4],
            })
            .to_vec();
        SkinnedRig {
            vertices,
            indices: vec![0, 1, 2],
            primitive_count: 1,
            mesh_count: 1,
            material: crate::Material {
                phong: None,
                opaque_layers: vec![],
                base_color_factor: [0.8, 0.6, 0.3, 1.],
                base_color_texture: None,
                pbr_maps: std::array::from_fn(|_| None),
                pbr: None,
                double_sided: true,
            },
            material_parts: vec![],
            joint_names: vec!["synthetic".into()],
            joint_nodes: vec![0],
            inverse_bind: vec![crate::Mat4::identity()],
            nodes: vec![crate::gltf::GlbNode {
                name: "synthetic".into(),
                translation: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                children: vec![],
            }],
            animation: None,
        }
    }
    fn proposal() -> ClothSurfaceInput {
        ClothSurfaceInput {
            positions: vec![(2, [0., 1.1, 0.])],
            selected_faces: vec![0],
            reviewed_groups: vec![],
            held_out: vec![(0, [-0.6, 0.2, 0.]), (1, [0.6, 0.2, 0.])],
        }
    }
    #[test]
    fn lane_contains_only_reviewed_free_vertex_and_refuses_primary_overlap() {
        let rig = triangle();
        let pose = [crate::Mat4::identity().to_array()];
        let p = proposal();
        let frame = Frame::prepare(&rig, &pose, &p).unwrap();
        assert_eq!(&frame.lane[..96], &[0; 96]);
        let words = frame.lane[96..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| f32::from_le_bytes(*p))
            .collect::<Vec<_>>();
        assert_eq!(
            words.as_slice(),
            &[0., 1.1, 0., 1., 0., 0., 1., 1., 0., 0., 0., 0.]
        );
        assert_eq!(frame.max, [0.6, 1.1, 0.]);
        let mut bad = p.clone();
        bad.held_out.push((2, [0., 0.8, 0.]));
        assert!(Frame::prepare(&rig, &pose, &bad).is_err());
        let mut bad = p;
        bad.positions[0].1 = [0., 1.1, 0.4];
        assert!(Frame::prepare(&rig, &pose, &bad).is_err());
    }
    #[test]
    #[ignore = "Explicit real native GPU draw and private-cloth shadow/reset witness"]
    fn private_cloth_draw_moves_pixels_and_clears_exactly() {
        let rig = triangle();
        let pose = vec![crate::Mat4::identity().to_array()];
        let mut r = crate::NativeRenderer::new(crate::RendererConfig {
            width: 128,
            height: 128,
            max_frames: 1,
        })
        .unwrap();
        r.set_view_proj(crate::Mat4::identity().to_array());
        r.load_rig(rig.clone()).unwrap();
        r.set_pose(pose.clone()).unwrap();
        let normal = r.capture_frame().unwrap();
        r.load_cloth_preview_rig(rig).unwrap();
        r.set_pose(pose.clone()).unwrap();
        let disabled = r.capture_frame().unwrap();
        assert_eq!(normal.rgba, disabled.rgba);
        r.set_cloth_preview_frame(pose.clone(), &proposal())
            .unwrap();
        let active = r.capture_frame().unwrap();
        assert_ne!(disabled.rgba, active.rgba);
        r.set_pose(pose).unwrap();
        assert_eq!(r.capture_frame().unwrap().rgba, disabled.rgba);
    }
    #[test]
    fn authored_normal_transport_preserves_custom_shading_and_refuses_bad_fit() {
        let mut rig = triangle();
        for v in &mut rig.vertices {
            v.normal = [0.6, 0., 0.8];
        }
        let pose = [crate::Mat4::identity().to_array()];
        let zero = ClothSurfaceInput {
            positions: vec![(2, rig.vertices[2].position)],
            ..proposal()
        };
        let f = Frame::prepare_transport(&rig, &pose, &zero).unwrap();
        assert!(f.lane.iter().all(|&b| b == 0));
        assert!(Frame::prepare(&rig, &pose, &zero).is_err());
        let x = [1., 0., 0.];
        let y = [0., 1., 0.];
        let n = [0., 0., 1.];
        let f = gradient(&[(x, [2., 0., 0.]), (y, y)], n, n)
            .unwrap()
            .unwrap();
        let transported = covector(f, [0.6, 0., 0.8]).unwrap();
        let expected = unit([0.3, 0., 0.8]).unwrap();
        assert!(dot(transported, expected) > 1. - 1e-12);
        assert!(gradient(&[(x, x), (y, y), ([1., 1., 0.], [1., 1., 0.5])], n, n).is_err());
        assert!(gradient(&[(x, x), ([2., 0., 0.], [2., 0., 0.])], n, n).is_err());
    }
    #[test]
    fn private_shader_has_same_explicit_world_override_for_main_shadow() {
        let main = crate::skinned::cloth_shader_source_for_test(false);
        let shadow = crate::skinned::cloth_shader_source_for_test(true);
        for s in [&main, &shadow] {
            assert!(s.contains("@location(13) cloth_position"));
            assert!(s.contains("world=vec4f(input.cloth_position.xyz,1.0)"));
        }
        assert!(main.contains("normal=input.cloth_normal.xyz"));
        assert!(main.contains("output.tangent=input.cloth_tangent"));
    }
}
