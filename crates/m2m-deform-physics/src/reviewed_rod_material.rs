//! Geometry-derived, explicitly reviewed engineering rod material.
//! Exact planar section of an already reviewed, seam-canonical closed
//! triangle component. No inference of biological E, density, torsion,
//! anisotropic directors or body-contact behavior. No solver modification.
//! Midpoint sections define a piecewise-prismatic discrete approximation;
//! summed segment volumes are midpoint quadrature, not exact whole-mesh volume.
use std::collections::{BTreeMap, BTreeSet};

type V = [f64; 3];
type V2 = [f64; 2];
type Edge = (u32, u32);
const MAX_VERTICES: usize = 100_000;
const MAX_TRIANGLES: usize = 100_000;
const MAX_SEGMENTS: usize = 128;
const MAX_SECTION_EDGES: usize = 2048;
const MAX_WORK: usize = 32_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    Budget,
    OpenOrAmbiguousTopology,
    IncompleteSourceMembership,
    SourceSeamMismatch,
    AmbiguousPlaneVertex,
    NoSection,
    MultipleOrOpenSection,
    SelfIntersectingSection,
    CenterOutsideSection,
    InvalidSectionMoments,
    UnreviewedAnisotropy,
    UnreviewedCentroidOffset,
    InvalidMaterial,
}

/// Source unit is metres. The caller must explicitly review these limits.
/// Effective bending approximation uses the weak centroidal principal
/// moment, and refuses sections beyond the reviewed isotropy/centering band.
#[derive(Clone, Copy, Debug)]
pub struct MaterialReview {
    pub young_modulus_pa: f64,
    pub density_kg_m3: f64,
    pub maximum_principal_moment_ratio: f64,
    /// distance from section centroid to actual chain midpoint divided by
    /// equivalent circular radius sqrt(A/pi); not assumed centered.
    pub maximum_centroid_offset_ratio: f64,
    pub geometry_tolerance_m: f64,
}
impl MaterialReview {
    fn valid(self) -> bool {
        self.young_modulus_pa.is_finite()
            && self.young_modulus_pa > 0.
            && self.density_kg_m3.is_finite()
            && self.density_kg_m3 > 0.
            && self.maximum_principal_moment_ratio.is_finite()
            && self.maximum_principal_moment_ratio >= 1.
            && self.maximum_centroid_offset_ratio.is_finite()
            && self.maximum_centroid_offset_ratio >= 0.
            && self.geometry_tolerance_m.is_finite()
            && self.geometry_tolerance_m > 0.
    }
}

#[derive(Clone, Debug)]
pub struct SectionEvidence {
    pub midpoint_m: V,
    pub segment_length_m: f64,
    pub polygon_vertices: usize,
    pub area_m2: f64,
    pub volume_midpoint_m3: f64,
    pub principal_moments_m4: [f64; 2],
    pub centroid_offset_m: f64,
    pub center_clearance_m: f64,
}

#[derive(Clone, Debug)]
pub struct DerivedRodMaterial {
    pub sections: Vec<SectionEvidence>,
    /// Half each segment's mass to both of its adjacent particles.
    pub masses_kg: Vec<f32>,
    /// Original pinned rod shader expects spring coefficient N/m.
    pub stretch_stiffness_n_m: Vec<f32>,
    /// Per bend: series-compliance effective weak-axis EI, N*m^2.
    /// Intrinsic solver divides by its own exact dual segment length.
    pub flexural_rigidity_nm2: Vec<f64>,
    pub total_midpoint_volume_m3: f64,
}

/// Exact reviewed source correspondence. The host passes canonical primitive
/// source-point positions in the accepted aligned frame and source triangles
/// (corner_to_position already applied, winding reflected if necessary).
/// No proximity weld: every seam class must exactly match all coincident
/// source rows, and no selected triangle or coincident class may be split.
pub struct ReviewedSectionComponent {
    positions: Vec<V>,
    triangles: Vec<[u32; 3]>,
    source_rows: Vec<Vec<u32>>,
}
impl ReviewedSectionComponent {
    pub fn from_source_points(
        positions: &[V],
        triangles: &[[u32; 3]],
        selected: &[u32],
        equivalents: &[Vec<u32>],
    ) -> Result<Self, Error> {
        if positions.is_empty()
            || positions.len() > MAX_VERTICES
            || triangles.is_empty()
            || triangles.len() > MAX_TRIANGLES
            || selected.is_empty()
            || selected.len() > positions.len()
            || equivalents.len() > selected.len()
            || positions
                .iter()
                .flatten()
                .any(|v| !v.is_finite() || v.abs() > 100_000.)
        {
            return Err(Error::Budget);
        }
        let selection = selected.iter().copied().collect::<BTreeSet<_>>();
        if selection.len() != selected.len()
            || selection.iter().any(|&v| v as usize >= positions.len())
        {
            return Err(Error::IncompleteSourceMembership);
        }
        let mut coincident = BTreeMap::<[u64; 3], Vec<u32>>::new();
        for (i, p) in positions.iter().enumerate() {
            let key = p.map(|x| if x == 0. { 0 } else { x.to_bits() });
            coincident.entry(key).or_default().push(i as u32);
        }
        let mut complete = BTreeSet::new();
        let mut dense = BTreeMap::<u32, u32>::new();
        let mut points = Vec::new();
        let mut rows = Vec::new();
        for group in coincident.values() {
            let included = group.iter().filter(|v| selection.contains(v)).count();
            if included == 0 {
                continue;
            }
            if included != group.len() || group.len() > 64 {
                return Err(Error::SourceSeamMismatch);
            }
            if group.len() > 1 {
                complete.insert(group.clone());
            }
            let i = points.len() as u32;
            points.push(positions[group[0] as usize]);
            rows.push(group.clone());
            for &pt in group {
                dense.insert(pt, i);
            }
        }
        let mut reviewed = BTreeSet::new();
        let mut used = BTreeSet::new();
        for group in equivalents {
            if group.len() < 2 || group.len() > 64 {
                return Err(Error::SourceSeamMismatch);
            }
            let mut group = group.clone();
            group.sort_unstable();
            if group
                .iter()
                .any(|&v| !selection.contains(&v) || !used.insert(v))
                || !reviewed.insert(group)
            {
                return Err(Error::SourceSeamMismatch);
            }
        }
        if reviewed != complete || dense.len() != selection.len() {
            return Err(Error::SourceSeamMismatch);
        }
        let mut indices = Vec::new();
        for tri in triangles {
            if tri.iter().any(|&v| v as usize >= positions.len()) {
                return Err(Error::InvalidInput);
            }
            match tri.map(|v| dense.get(&v).copied()) {
                [None, None, None] => (),
                [Some(a), Some(b), Some(c)] => indices.push([a, b, c]),
                _ => return Err(Error::IncompleteSourceMembership),
            }
        }
        if indices.is_empty() {
            return Err(Error::IncompleteSourceMembership);
        }
        Ok(Self {
            positions: points,
            triangles: indices,
            source_rows: rows,
        })
    }
    pub fn source_equivalence_rows(&self) -> &[Vec<u32>] {
        &self.source_rows
    }
    /// Map the already verified canonical points into the caller's exact
    /// accepted solver-rest frame (e.g. actual donor t0 affine). This does
    /// not reassign the component or weld new positions. The derive step
    /// revalidates actual transformed geometry; a singular map refuses.
    pub fn map_positions(mut self, map: impl Fn(V) -> V) -> Result<Self, Error> {
        for p in &mut self.positions {
            *p = map(*p);
            if p.iter().any(|v| !v.is_finite() || v.abs() > 100_000.) {
                return Err(Error::InvalidInput);
            }
        }
        Ok(self)
    }
    pub fn derive(
        &self,
        points: &[V],
        material: MaterialReview,
    ) -> Result<DerivedRodMaterial, Error> {
        derive_reviewed_rod_material(&self.positions, &self.triangles, points, material)
    }
}

fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn mul(a: V, s: f64) -> V {
    a.map(|x| x * s)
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
fn unit(a: V, tol: f64) -> Result<V, Error> {
    let v = norm(a);
    if !v.is_finite() || v <= tol {
        return Err(Error::InvalidInput);
    }
    Ok(mul(a, 1. / v))
}
fn edge(a: u32, b: u32) -> Edge {
    (a.min(b), a.max(b))
}
fn budget(work: &mut usize, amount: usize) -> Result<(), Error> {
    *work = work.checked_add(amount).ok_or(Error::Budget)?;
    if *work > MAX_WORK {
        return Err(Error::Budget);
    }
    Ok(())
}
fn sub2(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn cross2(a: V2, b: V2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn norm2(a: V2) -> f64 {
    a[0].hypot(a[1])
}
fn distance_to_segment(p: V2, a: V2, b: V2) -> f64 {
    let d = sub2(b, a);
    let s = sub2(p, a);
    let u = ((s[0] * d[0] + s[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0., 1.);
    norm2([s[0] - d[0] * u, s[1] - d[1] * u])
}
fn intersect_or_touch(a: V2, b: V2, c: V2, d: V2, tol: f64) -> bool {
    if [
        distance_to_segment(a, c, d),
        distance_to_segment(b, c, d),
        distance_to_segment(c, a, b),
        distance_to_segment(d, a, b),
    ]
    .into_iter()
    .any(|x| x <= tol)
    {
        return true;
    }
    let u = sub2(b, a);
    let v = sub2(d, c);
    let z = cross2(u, v);
    if z == 0. {
        return false;
    }
    let delta = sub2(c, a);
    let t = cross2(delta, v) / z;
    let s = cross2(delta, u) / z;
    (0. ..=1.).contains(&t) && (0. ..=1.).contains(&s)
}

/// Caller must provide the exact reviewed component's seam-canonical points,
/// triangles and no unrelated geometry. This validates closed oriented edge
/// and vertex manifolds, plus connectedness. It does NOT certify global 3D
/// self-intersection; section-specific geometry is checked independently.
fn validate_component(p: &[V], tri: &[[u32; 3]], tol: f64) -> Result<(), Error> {
    if p.is_empty() || tri.is_empty() || p.len() > MAX_VERTICES || tri.len() > MAX_TRIANGLES {
        return Err(Error::Budget);
    }
    if p.iter()
        .flatten()
        .any(|v| !v.is_finite() || v.abs() > 100_000.)
    {
        return Err(Error::InvalidInput);
    }
    let mut directed = BTreeSet::new();
    let mut links = vec![BTreeMap::<u32, Vec<u32>>::new(); p.len()];
    let mut adjacency = vec![Vec::<u32>::new(); p.len()];
    for &[a, b, c] in tri {
        if a == b || b == c || c == a || [a, b, c].iter().any(|v| *v as usize >= p.len()) {
            return Err(Error::InvalidInput);
        }
        let [pa, pb, pc] = [a, b, c].map(|i| p[i as usize]);
        let ab = sub(pb, pa);
        let ac = sub(pc, pa);
        if norm(ab) <= tol
            || norm(ac) <= tol
            || norm(sub(pc, pb)) <= tol
            || norm(cross(ab, ac)) <= tol * tol
        {
            return Err(Error::OpenOrAmbiguousTopology);
        }
        for (u, v, opp) in [(a, b, c), (b, c, a), (c, a, b)] {
            if !directed.insert((u, v)) {
                return Err(Error::OpenOrAmbiguousTopology);
            }
            adjacency[u as usize].push(v);
            links[u as usize].entry(v).or_default().push(opp);
            links[u as usize].entry(opp).or_default().push(v);
        }
    }
    if directed.iter().any(|&(u, v)| !directed.contains(&(v, u))) {
        return Err(Error::OpenOrAmbiguousTopology);
    }
    for link in &links {
        let start = *link.keys().next().ok_or(Error::OpenOrAmbiguousTopology)?;
        if link.values().any(|ns| ns.len() != 2 || ns[0] == ns[1]) {
            return Err(Error::OpenOrAmbiguousTopology);
        }
        let mut visited = BTreeSet::new();
        let mut todo = vec![start];
        while let Some(u) = todo.pop() {
            if visited.insert(u) {
                todo.extend(link.get(&u).ok_or(Error::OpenOrAmbiguousTopology)?);
            }
        }
        if visited.len() != link.len() {
            return Err(Error::OpenOrAmbiguousTopology);
        }
    }
    let mut visited = BTreeSet::new();
    let mut todo = vec![0u32];
    while let Some(u) = todo.pop() {
        if visited.insert(u) {
            todo.extend(&adjacency[u as usize]);
        }
    }
    if visited.len() != p.len() {
        return Err(Error::OpenOrAmbiguousTopology);
    }
    Ok(())
}

fn section(
    p: &[V],
    triangles: &[[u32; 3]],
    a: V,
    b: V,
    tol: f64,
    work: &mut usize,
) -> Result<SectionEvidence, Error> {
    budget(
        work,
        p.len().checked_add(triangles.len()).ok_or(Error::Budget)?,
    )?;
    let midpoint = mul(add(a, b), 0.5);
    let length = norm(sub(b, a));
    let direction = unit(sub(b, a), tol)?;
    let signed = p
        .iter()
        .map(|&v| dot(sub(v, midpoint), direction))
        .collect::<Vec<_>>();
    // Plane through an authored vertex/edge is ambiguous. Do not silently
    // jitter the section or guess a cycle from nearly coincident hits.
    if signed.iter().any(|v| !v.is_finite() || v.abs() <= tol) {
        return Err(Error::AmbiguousPlaneVertex);
    }
    let mut crossings = BTreeMap::<Edge, V>::new();
    let mut graph = BTreeMap::<Edge, Vec<Edge>>::new();
    for &[a, b, c] in triangles {
        let mut hits = Vec::with_capacity(2);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            if signed[u as usize].is_sign_positive() == signed[v as usize].is_sign_positive() {
                continue;
            }
            let key = edge(u, v);
            let (i, j) = (key.0 as usize, key.1 as usize);
            crossings.entry(key).or_insert_with(|| {
                let t = -signed[i] / (signed[j] - signed[i]);
                add(p[i], mul(sub(p[j], p[i]), t))
            });
            hits.push(key);
        }
        match hits.as_slice() {
            [] => (),
            [u, v] => {
                graph.entry(*u).or_default().push(*v);
                graph.entry(*v).or_default().push(*u);
            }
            _ => return Err(Error::MultipleOrOpenSection),
        }
        if crossings.len() > MAX_SECTION_EDGES {
            return Err(Error::Budget);
        }
    }
    let start = *graph.keys().next().ok_or(Error::NoSection)?;
    if graph.values().any(|v| v.len() != 2 || v[0] == v[1]) {
        return Err(Error::MultipleOrOpenSection);
    }
    let mut vertices = vec![start];
    let mut seen = BTreeSet::from([start]);
    let mut previous = None;
    let mut current = start;
    loop {
        let ns = graph.get(&current).ok_or(Error::MultipleOrOpenSection)?;
        let next = *ns
            .iter()
            .find(|&&v| Some(v) != previous)
            .ok_or(Error::MultipleOrOpenSection)?;
        if next == start {
            break;
        }
        if !seen.insert(next) {
            return Err(Error::MultipleOrOpenSection);
        }
        vertices.push(next);
        previous = Some(current);
        current = next;
    }
    if vertices.len() < 3 || vertices.len() != graph.len() {
        return Err(Error::MultipleOrOpenSection);
    }
    let n = vertices.len();
    budget(work, n.checked_mul(n).ok_or(Error::Budget)?)?;
    let basis = (0..3)
        .min_by(|&i, &j| direction[i].abs().total_cmp(&direction[j].abs()))
        .ok_or(Error::InvalidInput)?;
    let mut reference = [0.; 3];
    reference[basis] = 1.;
    let u = unit(cross(direction, reference), f64::EPSILON)?;
    let v = cross(direction, u);
    let polygon = vertices
        .iter()
        .map(|k| {
            let q = sub(crossings[k], midpoint);
            [dot(q, u), dot(q, v)]
        })
        .collect::<Vec<_>>();
    if polygon.iter().flatten().any(|x| !x.is_finite())
        || (0..n).any(|i| norm2(sub2(polygon[i], polygon[(i + 1) % n])) <= tol)
    {
        return Err(Error::InvalidSectionMoments);
    }
    for i in 0..n {
        for j in i + 2..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            if intersect_or_touch(
                polygon[i],
                polygon[(i + 1) % n],
                polygon[j],
                polygon[(j + 1) % n],
                tol,
            ) {
                return Err(Error::SelfIntersectingSection);
            }
        }
    }
    let mut clearance = f64::INFINITY;
    let mut inside = false;
    let (mut twice_area, mut cx, mut cy, mut ixx, mut iyy, mut ixy) = (0., 0., 0., 0., 0., 0.);
    for i in 0..n {
        let [x, y] = polygon[i];
        let [xx, yy] = polygon[(i + 1) % n];
        clearance = clearance.min(distance_to_segment([0.; 2], [x, y], [xx, yy]));
        if (y > 0.) != (yy > 0.) && x + (xx - x) * (-y) / (yy - y) > 0. {
            inside = !inside;
        }
        let c = x * yy - xx * y;
        twice_area += c;
        cx += (x + xx) * c;
        cy += (y + yy) * c;
        ixx += (y * y + y * yy + yy * yy) * c;
        iyy += (x * x + x * xx + xx * xx) * c;
        ixy += (2. * x * y + x * yy + xx * y + 2. * xx * yy) * c;
    }
    if !inside || clearance <= tol {
        return Err(Error::CenterOutsideSection);
    }
    let sign = twice_area.signum();
    let area = twice_area.abs() * 0.5;
    if !area.is_finite() || area <= tol * tol {
        return Err(Error::InvalidSectionMoments);
    }
    let cx = sign * cx / (6. * area);
    let cy = sign * cy / (6. * area);
    let ixx = sign * ixx / 12. - area * cy * cy;
    let iyy = sign * iyy / 12. - area * cx * cx;
    let ixy = sign * ixy / 24. - area * cx * cy;
    let half_trace = 0.5 * (ixx + iyy);
    let gap = (0.5 * (ixx - iyy)).hypot(ixy);
    let moments = [half_trace - gap, half_trace + gap];
    if moments.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err(Error::InvalidSectionMoments);
    }
    let volume = area * length;
    if !volume.is_finite() || volume <= 0. {
        return Err(Error::InvalidSectionMoments);
    }
    Ok(SectionEvidence {
        midpoint_m: midpoint,
        segment_length_m: length,
        polygon_vertices: n,
        area_m2: area,
        volume_midpoint_m3: volume,
        principal_moments_m4: moments,
        centroid_offset_m: cx.hypot(cy),
        center_clearance_m: clearance,
    })
}
fn normal_f32(v: f64) -> Result<f32, Error> {
    let x = v as f32;
    if !x.is_normal() || x <= 0. {
        return Err(Error::InvalidMaterial);
    }
    Ok(x)
}

/// Derive discrete axial stiffness EA/L, intrinsic weak-axis EI, and
/// dual-volume particle masses from actual reviewed section geometry.
/// Points are the fixed natural-rest solver centerline at actual t=0,
/// in the same canonical metre frame as surface. No implicit scaling.
pub fn derive_reviewed_rod_material(
    surface: &[V],
    triangles: &[[u32; 3]],
    points: &[V],
    material: MaterialReview,
) -> Result<DerivedRodMaterial, Error> {
    if !material.valid()
        || points.len() < 2
        || points.len() - 1 > MAX_SEGMENTS
        || points
            .iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 100_000.)
    {
        return Err(Error::InvalidInput);
    }
    let tol = material.geometry_tolerance_m;
    validate_component(surface, triangles, tol)?;
    let mut sections = Vec::with_capacity(points.len() - 1);
    let mut masses = vec![0.; points.len()];
    let mut stretch = Vec::with_capacity(points.len() - 1);
    let mut ei = Vec::with_capacity(points.len() - 1);
    let mut total_volume = 0.;
    let mut work = 0usize;
    for (i, pair) in points.windows(2).enumerate() {
        let e = section(surface, triangles, pair[0], pair[1], tol, &mut work)?;
        if e.principal_moments_m4[1] / e.principal_moments_m4[0]
            > material.maximum_principal_moment_ratio
        {
            return Err(Error::UnreviewedAnisotropy);
        }
        if e.centroid_offset_m / (e.area_m2 / std::f64::consts::PI).sqrt()
            > material.maximum_centroid_offset_ratio
        {
            return Err(Error::UnreviewedCentroidOffset);
        }
        let m = material.density_kg_m3 * e.volume_midpoint_m3;
        masses[i] += 0.5 * m;
        masses[i + 1] += 0.5 * m;
        stretch.push(normal_f32(
            material.young_modulus_pa * e.area_m2 / e.segment_length_m,
        )?);
        let b = material.young_modulus_pa * e.principal_moments_m4[0];
        if !b.is_finite() || b <= 0. {
            return Err(Error::InvalidMaterial);
        }
        ei.push(b);
        total_volume += e.volume_midpoint_m3;
        sections.push(e);
    }
    let flexural = ei
        .windows(2)
        .zip(sections.windows(2))
        .map(|(b, s)| {
            let d = [0.5 * s[0].segment_length_m, 0.5 * s[1].segment_length_m];
            let k = (d[0] + d[1]) / (d[0] / b[0] + d[1] / b[1]);
            if k.is_finite() && k > 0. {
                Ok(k)
            } else {
                Err(Error::InvalidMaterial)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let masses = masses
        .into_iter()
        .map(normal_f32)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(DerivedRodMaterial {
        sections,
        masses_kg: masses,
        stretch_stiffness_n_m: stretch,
        flexural_rigidity_nm2: flexural,
        total_midpoint_volume_m3: total_volume,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prism() -> (Vec<V>, Vec<[u32; 3]>, Vec<V>) {
        let p = vec![
            [-1., -0.5, 0.],
            [1., -0.5, 0.],
            [1., 0.5, 0.],
            [-1., 0.5, 0.],
            [-1., -0.5, 4.],
            [1., -0.5, 4.],
            [1., 0.5, 4.],
            [-1., 0.5, 4.],
        ];
        let t = vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        (p, t, vec![[0., 0., 0.5], [0., 0., 1.5], [0., 0., 3.5]])
    }
    fn review() -> MaterialReview {
        MaterialReview {
            young_modulus_pa: 12.,
            density_kg_m3: 2.,
            maximum_principal_moment_ratio: 4.1,
            maximum_centroid_offset_ratio: 0.1,
            geometry_tolerance_m: 1e-8,
        }
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-10 * b.abs().max(1.));
    }
    #[test]
    fn exact_prism_material_and_dual_volume() {
        let (p, t, c) = prism();
        let m = derive_reviewed_rod_material(&p, &t, &c, review()).unwrap();
        for s in &m.sections {
            near(s.area_m2, 2.);
            near(s.principal_moments_m4[0], 1. / 6.);
            near(s.principal_moments_m4[1], 2. / 3.);
            near(s.centroid_offset_m, 0.);
            near(s.center_clearance_m, 0.5);
        }
        assert_eq!(m.stretch_stiffness_n_m, [24., 12.]);
        assert_eq!(m.masses_kg, [2., 6., 4.]);
        near(m.flexural_rigidity_nm2[0], 2.);
        near(m.total_midpoint_volume_m3, 6.);
    }
    #[test]
    fn exact_source_seams_required_and_partial_triangles_refused() {
        let (mut p, mut t, c) = prism();
        p.push(p[0]); // split the same source-point coordinate on one face
        t[0][0] = 8;
        let points = (0..9u32).collect::<Vec<_>>();
        assert!(matches!(
            ReviewedSectionComponent::from_source_points(&p, &t, &points, &[]),
            Err(Error::SourceSeamMismatch)
        ));
        assert!(matches!(
            ReviewedSectionComponent::from_source_points(&p, &t, &points[..8], &[]),
            Err(Error::SourceSeamMismatch)
        ));
        assert!(matches!(
            ReviewedSectionComponent::from_source_points(&p, &t, &points[1..], &[]),
            Err(Error::SourceSeamMismatch)
        ));
        let good =
            ReviewedSectionComponent::from_source_points(&p, &t, &points, &[vec![0, 8]]).unwrap();
        assert_eq!(good.source_equivalence_rows().len(), 8);
        let m = good
            .map_positions(|v| v)
            .unwrap()
            .derive(&c, review())
            .unwrap();
        assert_eq!(m.stretch_stiffness_n_m, [24., 12.]);
        let partial = points
            .iter()
            .copied()
            .filter(|&v| v != 7)
            .collect::<Vec<_>>();
        assert!(matches!(
            ReviewedSectionComponent::from_source_points(&p, &t, &partial, &[vec![0, 8]]),
            Err(Error::IncompleteSourceMembership)
        ));
    }
    #[test]
    fn physical_scale_covariance() {
        let (p, t, c) = prism();
        let x = derive_reviewed_rod_material(&p, &t, &c, review()).unwrap();
        let p = p.into_iter().map(|v| mul(v, 2.)).collect::<Vec<_>>();
        let c = c.into_iter().map(|v| mul(v, 2.)).collect::<Vec<_>>();
        let y = derive_reviewed_rod_material(&p, &t, &c, review()).unwrap();
        for (a, b) in x.sections.iter().zip(&y.sections) {
            near(b.area_m2, 4. * a.area_m2);
            near(b.principal_moments_m4[0], 16. * a.principal_moments_m4[0]);
            near(b.segment_length_m, 2. * a.segment_length_m);
        }
        assert_eq!(y.stretch_stiffness_n_m, [48., 24.]);
        assert_eq!(y.masses_kg, [16., 48., 32.]);
        near(y.flexural_rigidity_nm2[0], 32.);
    }
    #[test]
    fn refuses_outside_unreviewed_anisotropy_open_and_vertex_plane() {
        let (p, t, mut c) = prism();
        let mut r = review();
        r.maximum_principal_moment_ratio = 2.;
        assert_eq!(
            derive_reviewed_rod_material(&p, &t, &c, r).unwrap_err(),
            Error::UnreviewedAnisotropy
        );
        assert_eq!(
            derive_reviewed_rod_material(&p, &t[1..], &c, review()).unwrap_err(),
            Error::OpenOrAmbiguousTopology
        );
        c.iter_mut().for_each(|v| v[0] = 2.);
        assert_eq!(
            derive_reviewed_rod_material(&p, &t, &c, review()).unwrap_err(),
            Error::CenterOutsideSection
        );
        let c = [[0., 0., -1.], [0., 0., 1.]];
        assert_eq!(
            derive_reviewed_rod_material(&p, &t, &c, review()).unwrap_err(),
            Error::AmbiguousPlaneVertex
        );
    }
}
