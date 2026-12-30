//! Geometry-only closed spherical-component review. No semantic assertion,
//! automatic eye pairing, hinge inference, cut, weight, skeleton or motion.
//! Exact equal-position grouping is diagnostic; source rows are retained.
use crate::component_inventory::{inventory_primitive, InventoryError, SurfaceTopology};
use crate::{Affine64, NodeId, Primitive, PrimitiveId, ValidatedScene};

type V = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Policy {
    pub max_radial_rms: f64,
    pub max_radial_q95: f64,
    pub min_covariance_ratio: f64,
    pub min_sampled_support: f64,
    pub min_outward_area: f64,
    pub max_split_center_shift: f64,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            max_radial_rms: 0.10,
            max_radial_q95: 0.15,
            min_covariance_ratio: 0.45,
            min_sampled_support: 0.85,
            min_outward_area: 0.99,
            max_split_center_shift: 0.15,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidScope,
    InvalidGeometry,
    InvalidPolicy,
    Budget,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Topology,
    UnstableFit,
    Elongated,
    RadialResidual,
    InsufficientCoverage,
    Orientation,
    UnstableCenter,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SphereDiagnostics {
    pub center_world: V,
    pub radius: f64,
    pub radial_rms: f64,
    pub radial_q95: f64,
    pub covariance_ratio: f64,
    /// Minimum support over 26 fixed sample directions, NOT a global hull certificate.
    pub sampled_support: f64,
    pub outward_area: f64,
    /// Oriented solid angle about fitted center / 4pi, NOT a collision proof.
    pub winding: f64,
    /// Max independent alternating-half fit center discrepancy / full fit radius.
    pub split_center_shift: Option<f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentReview {
    pub source_points: Vec<u32>,
    pub equivalent_points: Vec<Vec<u32>>,
    pub source_triangles: Vec<u32>,
    pub unique_points: usize,
    pub boundary_edges: usize,
    pub nonmanifold_edges: usize,
    pub same_winding_edges: usize,
    pub nonmanifold_vertices: usize,
    pub degenerate_faces: usize,
    pub euler: i64,
    pub sphere: Option<SphereDiagnostics>,
    pub refusal: Option<Refusal>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub instance: NodeId,
    pub primitive: PrimitiveId,
    /// May be absent on lower-level decode; host must pin immutable bytes/revision.
    pub source_sha256: Option<[u8; 32]>,
    pub geometry_to_world: Affine64,
    pub components: Vec<ComponentReview>,
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn scale(a: V, t: f64) -> V {
    a.map(|x| x * t)
}
fn dot(a: V, b: V) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: V) -> f64 {
    a[0].hypot(a[1]).hypot(a[2])
}
fn unit(a: V) -> Option<V> {
    let r = norm(a);
    (r.is_finite() && r > 0.).then(|| scale(a, 1. / r))
}
fn finite(a: V) -> bool {
    a.iter().all(|x| x.is_finite())
}
fn fit(points: &[V]) -> Option<(V, f64)> {
    if points.len() < 4 {
        return None;
    }
    let c = scale(
        points.iter().copied().fold([0.; 3], add),
        1. / points.len() as f64,
    );
    let extent = points.iter().map(|&v| norm(sub(v, c))).fold(0., f64::max);
    if !extent.is_finite() || extent <= 0. {
        return None;
    }
    // Center and normalize before forming a 4x4 system. Reject rank/conditioning
    // ambiguity instead of regularizing an unidentifiable center.
    let mut m = [[0.; 5]; 4];
    for &p in points {
        let q = scale(sub(p, c), 1. / extent);
        let a = [2. * q[0], 2. * q[1], 2. * q[2], 1.];
        let b = dot(q, q);
        for i in 0..4 {
            for j in 0..4 {
                m[i][j] += a[i] * a[j];
            }
            m[i][4] += a[i] * b;
        }
    }
    let peak = m
        .iter()
        .flat_map(|r| &r[..4])
        .map(|v| v.abs())
        .fold(0., f64::max);
    for k in 0..4 {
        let pivot = (k..4).max_by(|&a, &b| m[a][k].abs().total_cmp(&m[b][k].abs()))?;
        if m[pivot][k].abs() < 1e-10 * peak || !m[pivot][k].is_finite() {
            return None;
        }
        m.swap(k, pivot);
        let d = m[k][k];
        for x in &mut m[k][k..] {
            *x /= d;
        }
        let row = m[k];
        for (i, r) in m.iter_mut().enumerate() {
            if i != k {
                let f = r[k];
                for (v, x) in r[k..].iter_mut().zip(&row[k..]) {
                    *v -= f * x;
                }
            }
        }
    }
    let u = [m[0][4], m[1][4], m[2][4]];
    let r = (m[3][4] + dot(u, u)).sqrt() * extent;
    let center = add(c, scale(u, extent));
    (finite(center) && r.is_finite() && r > 0.).then_some((center, r))
}
fn covariance_ratio(points: &[V]) -> Option<f64> {
    let c = scale(
        points.iter().copied().fold([0.; 3], add),
        1. / points.len() as f64,
    );
    let ex = points.iter().map(|&p| norm(sub(p, c))).fold(0., f64::max);
    if !ex.is_finite() || ex <= 0. {
        return None;
    }
    let mut m = [[0.; 3]; 3];
    for &p in points {
        let d = scale(sub(p, c), 1. / ex);
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += d[i] * d[j];
            }
        }
    }
    // Small symmetric Jacobi diagonalization. Stop on residual; no eigenvalue
    // invented by clamping a degenerate input to an isotropic matrix.
    let scale = m.iter().enumerate().map(|(i, r)| r[i]).sum::<f64>();
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    for _ in 0..32 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)]
            .into_iter()
            .max_by(|&(i, j), &(k, l)| m[i][j].abs().total_cmp(&m[k][l].abs()))?;
        if m[p][q].abs() <= 1e-12 * scale {
            break;
        }
        let phi = 0.5 * (2. * m[p][q]).atan2(m[q][q] - m[p][p]);
        let (s, c) = phi.sin_cos();
        // Similarity A' = R^T A R; selected two axes only.
        let mut r = [[0.; 3]; 3];
        for (i, row) in r.iter_mut().enumerate() {
            row[i] = 1.;
        }
        r[p][p] = c;
        r[q][q] = c;
        r[p][q] = s;
        r[q][p] = -s;
        let ar: [[f64; 3]; 3] = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..3).map(|k| m[i][k] * r[k][j]).sum())
        });
        m = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..3).map(|k| r[k][i] * ar[k][j]).sum())
        });
    }
    if [m[0][1], m[0][2], m[1][2]]
        .iter()
        .any(|v| v.abs() > 1e-10 * scale)
    {
        return None;
    }
    let diag = [m[0][0], m[1][1], m[2][2]];
    let lo = diag.into_iter().fold(f64::INFINITY, f64::min);
    let hi = diag.into_iter().fold(0., f64::max);
    (lo >= 0. && hi > 0.).then_some(lo / hi)
}
fn diagnose(points: &[V], faces: &[[V; 3]]) -> Option<SphereDiagnostics> {
    let (center, r) = fit(points)?;
    let mut err = Vec::with_capacity(points.len());
    let mut directions = Vec::with_capacity(points.len());
    for &p in points {
        let v = sub(p, center);
        err.push((norm(v) / r - 1.).abs());
        directions.push(unit(v)?);
    }
    let rms = (err.iter().map(|e| e * e).sum::<f64>() / err.len() as f64).sqrt();
    err.sort_by(f64::total_cmp);
    let q95 = err[((err.len() - 1) as f64 * 0.95).ceil() as usize];
    let mut sampled_support = 1f64;
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                if x == 0 && y == 0 && z == 0 {
                    continue;
                }
                let d = unit([f64::from(x), f64::from(y), f64::from(z)])?;
                sampled_support =
                    sampled_support.min(directions.iter().map(|&p| dot(p, d)).fold(-1., f64::max));
            }
        }
    }
    let mut area = 0.;
    let mut outward = 0.;
    let mut omega = 0.;
    for f in faces {
        let normal = cross(sub(f[1], f[0]), sub(f[2], f[0]));
        let w = norm(normal);
        if !w.is_finite() || w <= 0. {
            continue;
        }
        let c = scale(add(add(f[0], f[1]), f[2]), 1. / 3.);
        area += w;
        if dot(normal, sub(c, center)) > 0. {
            outward += w;
        }
        let [a, b, c] = [
            unit(sub(f[0], center))?,
            unit(sub(f[1], center))?,
            unit(sub(f[2], center))?,
        ];
        omega += 2. * dot(a, cross(b, c)).atan2(1. + dot(a, b) + dot(b, c) + dot(c, a));
    }
    if !area.is_finite() || area <= 0. || !omega.is_finite() {
        return None;
    }
    let even: Vec<_> = points.iter().step_by(2).copied().collect();
    let odd: Vec<_> = points.iter().skip(1).step_by(2).copied().collect();
    let split = fit(&even)
        .zip(fit(&odd))
        .map(|(a, b)| norm(sub(a.0, center)).max(norm(sub(b.0, center))) / r);
    Some(SphereDiagnostics {
        center_world: center,
        radius: r,
        radial_rms: rms,
        radial_q95: q95,
        covariance_ratio: covariance_ratio(points)?,
        sampled_support,
        outward_area: outward / area,
        winding: omega / (4. * std::f64::consts::PI),
        split_center_shift: split,
    })
}
/// Exact source component proposal: one distinct mesh instance and primitive;
/// caller retains original byte pin/revision, and chooses whether to review
/// any candidate. No automatic pairing or best-component selection.
pub fn review(
    scene: &ValidatedScene,
    instance: NodeId,
    primitive: PrimitiveId,
    policy: Policy,
) -> Result<Report, Error> {
    let sc = scene.scene();
    let i = sc
        .nodes
        .get(instance.index())
        .and_then(|n| n.instance.as_ref())
        .ok_or(Error::InvalidScope)?;
    let m = sc.meshes.get(i.mesh.index()).ok_or(Error::InvalidScope)?;
    if !m.primitives.contains(&primitive) {
        return Err(Error::InvalidScope);
    }
    let p = sc
        .primitives
        .get(primitive.index())
        .ok_or(Error::InvalidScope)?;
    let world = scene.geometry_world(instance).ok_or(Error::InvalidScope)?;
    let components = review_primitive(p, world, policy)?;
    Ok(Report {
        instance,
        primitive,
        source_sha256: sc.source.content_sha256,
        geometry_to_world: world,
        components,
    })
}
pub fn review_primitive(
    p: &Primitive,
    world: Affine64,
    policy: Policy,
) -> Result<Vec<ComponentReview>, Error> {
    if [
        policy.max_radial_rms,
        policy.max_radial_q95,
        policy.min_covariance_ratio,
        policy.min_sampled_support,
        policy.min_outward_area,
        policy.max_split_center_shift,
    ]
    .iter()
    .any(|v| !v.is_finite() || *v <= 0. || *v > 1.)
    {
        return Err(Error::InvalidPolicy);
    }
    let inventory = inventory_primitive(p, world).map_err(|e| match e {
        InventoryError::InvalidScope => Error::InvalidScope,
        InventoryError::InvalidGeometry => Error::InvalidGeometry,
        InventoryError::Budget => Error::Budget,
    })?;
    let mut out = Vec::new();
    for component in inventory.components {
        let t = &component.topology;
        let xy = component
            .aligned_points
            .iter()
            .map(|p| p.world_m)
            .collect::<Vec<_>>();
        let world_faces = component
            .faces
            .iter()
            .map(|f| f.aligned_indices.map(|i| xy[i]))
            .collect::<Vec<_>>();
        let sphere = diagnose(&xy, &world_faces);
        let refusal = if t.kind != SurfaceTopology::ClosedOrientedManifold || t.euler != 2 {
            Some(Refusal::Topology)
        } else if let Some(s) = &sphere {
            if s.covariance_ratio < policy.min_covariance_ratio {
                Some(Refusal::Elongated)
            } else if s.radial_rms > policy.max_radial_rms || s.radial_q95 > policy.max_radial_q95 {
                Some(Refusal::RadialResidual)
            } else if s.sampled_support < policy.min_sampled_support {
                Some(Refusal::InsufficientCoverage)
            } else if s.outward_area < policy.min_outward_area || (s.winding - 1.).abs() > 1e-6 {
                Some(Refusal::Orientation)
            } else if s
                .split_center_shift
                .is_none_or(|d| d > policy.max_split_center_shift)
            {
                Some(Refusal::UnstableCenter)
            } else {
                None
            }
        } else {
            Some(Refusal::UnstableFit)
        };
        let equivalent_points = component
            .aligned_points
            .iter()
            .filter(|p| p.source_rows.len() > 1)
            .map(|p| p.source_rows.clone())
            .collect();
        out.push(ComponentReview {
            source_points: component.source_points,
            equivalent_points,
            source_triangles: component.source_triangles,
            unique_points: component.aligned_points.len(),
            boundary_edges: t.boundary_edges,
            nonmanifold_edges: t.nonmanifold_edges,
            same_winding_edges: t.same_winding_edges,
            // Preserve legacy spherical report semantics: any non-cycle link
            // (including an ordinary open boundary) is a closed-link failure.
            nonmanifold_vertices: t.closed_link_failures,
            degenerate_faces: t.degenerate_faces,
            euler: t.euler,
            sphere,
            refusal,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sphere(stretch: V, inward: bool, open: bool) -> Primitive {
        let n = 12usize;
        let mut positions = vec![[0., 1., 0.]];
        for k in 1..6 {
            let t = std::f64::consts::PI * k as f64 / 6.;
            for j in 0..n {
                let a = 2. * std::f64::consts::PI * j as f64 / n as f64;
                positions.push([t.sin() * a.cos(), t.cos(), t.sin() * a.sin()]);
            }
        }
        let bottom = positions.len();
        positions.push([0., -1., 0.]);
        let mut faces = Vec::<[usize; 3]>::new();
        for j in 0..n {
            let i = j + 1;
            let next = (j + 1) % n + 1;
            faces.push([0, i, next]);
            for k in 0..4 {
                let a = i + k * n;
                let b = next + k * n;
                let c = a + n;
                let d = b + n;
                faces.push([a, c, b]);
                faces.push([b, c, d]);
            }
            faces.push([i + 4 * n, bottom, next + 4 * n]);
        }
        for f in &mut faces {
            let [a, b, c] = f.map(|i| positions[i]);
            if (dot(cross(sub(b, a), sub(c, a)), add(add(a, b), c)) < 0.) != inward {
                f.swap(1, 2);
            }
        }
        if open {
            faces.pop();
        }
        // Deliberate exact UV seam expansion. Topological source grouping
        // must preserve every original row, not collapse output geometry.
        let mut source = Vec::new();
        let mut triangles = Vec::new();
        for f in faces {
            let start = source.len() as u32;
            for i in f {
                let p = positions[i];
                source.push(std::array::from_fn(|k| p[k] * stretch[k]));
            }
            triangles.push([start, start + 1, start + 2]);
        }
        Primitive {
            corner_to_position: (0..source.len() as u32).collect(),
            positions: source,
            triangles,
            corner_normals: None,
            corner_tangents: None,
            color_sets: vec![],
            uv_sets: vec![],
            morph_targets: vec![],
            material: None,
        }
    }
    #[test]
    fn exact_closed_sphere_preserves_source_rows_and_transforms_center() {
        let p = sphere([1.; 3], false, false);
        let mut world = Affine64::IDENTITY;
        world.0 = [0., 2., 0., -2., 0., 0., 0., 0., 2., 3., -4., 5.];
        let r = review_primitive(&p, world, Policy::default()).unwrap();
        assert_eq!(r.len(), 1);
        let c = &r[0];
        assert_eq!(c.refusal, None);
        assert_eq!(
            c.source_points,
            (0..p.positions.len() as u32).collect::<Vec<_>>()
        );
        assert_eq!(c.unique_points, 62);
        assert_eq!(c.euler, 2);
        let d = c.sphere.as_ref().unwrap();
        assert!(norm(sub(d.center_world, [3., -4., 5.])) < 1e-10);
        assert!((d.radius - 2.).abs() < 1e-10);
        assert!(d.radial_rms < 1e-10 && d.covariance_ratio > 0.45);
        assert!((d.winding - 1.).abs() < 1e-10);
    }
    #[test]
    fn elongated_open_and_inverted_are_not_rotor_proposals() {
        for (stretch, inward, open, expected) in [
            ([1., 1., 10.], false, false, Refusal::Elongated),
            ([1.; 3], false, true, Refusal::Topology),
            ([1.; 3], true, false, Refusal::Orientation),
        ] {
            let p = sphere(stretch, inward, open);
            let r = review_primitive(&p, Affine64::IDENTITY, Policy::default()).unwrap();
            assert_eq!(r[0].refusal, Some(expected));
        }
    }
}
