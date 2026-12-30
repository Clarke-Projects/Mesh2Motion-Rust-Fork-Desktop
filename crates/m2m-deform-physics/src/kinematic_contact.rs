//! CPU f64 oracle for the pinned tinyNeDO point-triangle (VT) and
//! edge-edge (EE) local contact terms with an externally owned kinematic
//! body. Formulas from physics_grad.wgsl tri_closest_bary, seg_seg_closest,
//! eval_contact_and_friction, cloth_vt_contact_grad and cloth_ee_contact_grad.
//! No global collision search, contact correction, body mutation, signed
//! inside/outside, surface thickness, accumulator or DAT/CCD admission.
//! The existing exact inventory/attachment review must authenticate pair
//! identities and source pose before supplying these local coordinates.

type V = [f64; 3];
// Actual pinned kernel thresholds, not fitted geometry tolerances.
const SOURCE_GAP_EPS_M: f64 = 1e-8;
const SOURCE_DENOM_EPS: f64 = 1e-12;
const SOURCE_FRICTION_EPS_RATE: f64 = 0.01;
const SOURCE_FRICTION_EPS_MIN_M: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactLaw {
    /// Existing point-contact radius, NOT a rod tube radius or body proxy.
    pub radius_m: f64,
    /// Explicit source contact_k. E_n=k*max(radius-gap,0)^3; EE uses k/2.
    pub stiffness: f64,
    pub friction: f64,
    pub substep_dt_s: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KinematicPoint {
    pub current_m: V,
    pub previous_m: V,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RodPin {
    Free,
    PinnedRoot,
    PinnedOther,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RodPoint {
    pub pose: KinematicPoint,
    pub pin: RodPin,
}
/// Caller maps the exact inventory's pair disposition. Exclusion is legal
/// for the reviewed root VT pair ONLY; no general pinned/near-body escape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairDisposition {
    Participates,
    ReviewedRootAttachment,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactError {
    InvalidLaw,
    NonfinitePoint,
    DegenerateTriangle,
    DegenerateEdge,
    UnsupportedSourceDenominator,
    ZeroOrUnresolvedGap,
    UnresolvedClosestFeatures,
    NonfiniteEvaluation,
    InvalidAttachmentExclusion,
    ActiveContactWithoutFreeDof,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactEvaluation<const N: usize> {
    /// Euclidean positive separation of this feature pair only.
    pub gap_m: f64,
    /// Conservative numerical support-axis lower bound for these two convex
    /// features, NOT a global mesh, swept or signed-solid certificate.
    pub separating_axis_lower_bound_m: f64,
    pub radius_m: f64,
    pub penetration_into_contact_band_m: f64,
    pub active: bool,
    pub normal_body_to_rod: V,
    pub closest_rod_m: V,
    pub closest_body_m: V,
    pub rod_weights: [f64; N],
    /// VT triangle barycentric or EE edge endpoint weights, in source order.
    pub body_weights: [f64; 3],
    pub body_arity: usize,
    pub relative_displacement_m: V,
    /// Conservative normal cubic contact energy in source law units.
    pub normal_energy: f64,
    /// Gradient of normal energy with respect to FREE rod coordinates.
    pub normal_gradient: [V; N],
    /// Existing lagged friction term with normal/load/weights held fixed.
    /// Not the derivative of a globally conservative coupled potential.
    pub friction_gradient: [V; N],
    /// Unconstrained rod gradient before pin projection, diagnostic only.
    /// No body gradient is returned, and no reaction is fed into body state.
    pub unconstrained_rod_gradient: [V; N],
    pub lagged_friction_load: f64,
    pub lagged_friction_eps_m: f64,
}
impl<const N: usize> ContactEvaluation<N> {
    pub fn free_rod_gradient(&self) -> [V; N] {
        std::array::from_fn(|i| add(self.normal_gradient[i], self.friction_gradient[i]))
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContactOutcome<const N: usize> {
    /// Explicitly approved root VT exclusion. NOT a successful gap proof.
    ExcludedReviewedRootAttachment,
    Evaluated(ContactEvaluation<N>),
}
fn finite(p: V) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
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
impl KinematicPoint {
    fn finite(self) -> bool {
        finite(self.current_m) && finite(self.previous_m)
    }
}
impl ContactLaw {
    fn validate(self) -> Result<(), ContactError> {
        // Same typed Config radius/stiffness/friction bounds and possible
        // frame_dt/substeps range, no hidden constitutive defaults.
        if !(f64::from(1e-5f32)..=10.).contains(&self.radius_m)
            || !(0. ..=1e7).contains(&self.stiffness)
            || !(0. ..=10.).contains(&self.friction)
            || !(f64::from(1e-4f32 / 16.)..=f64::from(0.2f32)).contains(&self.substep_dt_s)
        {
            return Err(ContactError::InvalidLaw);
        }
        Ok(())
    }
}
fn tri_bary(p: V, [a, b, c]: [V; 3]) -> Result<[f64; 3], ContactError> {
    // Ericson closest-feature branches in pinned source order; never use
    // source's denominator clamp to pretend a singular interior is valid.
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ar = norm(cross(ab, ac));
    if !ar.is_finite() || ar <= 0. {
        return Err(ContactError::DegenerateTriangle);
    }
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0. && d2 <= 0. {
        return Ok([1., 0., 0.]);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0. && d4 <= d3 {
        return Ok([0., 1., 0.]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        let v = d1 / (d1 - d3);
        return Ok([1. - v, v, 0.]);
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0. && d5 <= d6 {
        return Ok([0., 0., 1.]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        let w = d2 / (d2 - d6);
        return Ok([1. - w, 0., w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return Ok([0., 1. - w, w]);
    }
    let denom = va + vb + vc;
    if !denom.is_finite() || denom <= SOURCE_DENOM_EPS {
        return Err(ContactError::UnsupportedSourceDenominator);
    }
    let v = vb / denom;
    let w = vc / denom;
    Ok([1. - v - w, v, w])
}
fn edge_st([p, q]: [V; 2], [a, b]: [V; 2]) -> Result<[f64; 2], ContactError> {
    let d1 = sub(q, p);
    let d2 = sub(b, a);
    let r = sub(p, a);
    let aa = dot(d1, d1);
    let ee = dot(d2, d2);
    if !aa.is_finite() || !ee.is_finite() || aa <= SOURCE_DENOM_EPS || ee <= SOURCE_DENOM_EPS {
        return Err(ContactError::DegenerateEdge);
    }
    let bb = dot(d1, d2);
    let cc = dot(d1, r);
    let ff = dot(d2, r);
    let denom = aa * ee - bb * bb;
    // Parallel/small denominator source chooses arbitrary s=0. That can
    // be a nonunique closest point or a wrong feature after rounding; no
    // invented direction/force in this newly admitted strict oracle.
    if !denom.is_finite() || denom <= SOURCE_DENOM_EPS {
        return Err(ContactError::UnsupportedSourceDenominator);
    }
    let mut s = ((bb * ff - cc * ee) / denom).clamp(0., 1.);
    let mut t = (bb * s + ff) / ee;
    if t < 0. {
        t = 0.;
        s = (-cc / aa).clamp(0., 1.);
    } else if t > 1. {
        t = 1.;
        s = ((bb - cc) / aa).clamp(0., 1.);
    }
    Ok([s, t])
}
fn weighted<const N: usize>(points: [V; N], weights: [f64; N]) -> V {
    points
        .into_iter()
        .zip(weights)
        .fold([0.; 3], |a, (p, w)| add(a, mul(p, w)))
}
fn weights_valid<const N: usize>(w: [f64; N]) -> bool {
    w.iter().all(|x| x.is_finite() && *x >= 0. && *x <= 1.)
        && (w.iter().sum::<f64>() - 1.).abs() <= 1e-12
}
/// Closest feature witness also has to exhibit positive separating-axis
/// support: every rod/body endpoint pair is separated along the candidate
/// normal. Projected support gives a lower bound, measured closest points
/// an upper bound. The f64 arithmetic allowance scales with actual local
/// differences (not a centimetre/metre assumption). This is a conservative
/// numerical oracle, not formal interval arithmetic or continuous CCD.
fn separation_bound<const N: usize, const M: usize>(
    rod: [V; N],
    body: [V; M],
    n: V,
    gap: f64,
) -> Result<f64, ContactError> {
    let mut lower = f64::INFINITY;
    let mut scale = gap;
    for r in rod {
        for b in body {
            let delta = sub(r, b);
            let projection = dot(delta, n);
            let magnitude = norm(delta);
            let product_abs = delta
                .into_iter()
                .zip(n)
                .map(|(x, y)| (x * y).abs())
                .sum::<f64>();
            if !projection.is_finite() || !magnitude.is_finite() || !product_abs.is_finite() {
                return Err(ContactError::NonfiniteEvaluation);
            }
            scale = scale.max(magnitude);
            lower = lower.min(projection - 32. * f64::EPSILON * product_abs);
        }
    }
    lower /= (norm(n) + 16. * f64::EPSILON).max(1.);
    if lower <= SOURCE_GAP_EPS_M {
        return Err(ContactError::ZeroOrUnresolvedGap);
    }
    if !lower.is_finite() || (gap - lower).abs() > 128. * f64::EPSILON * scale {
        return Err(ContactError::UnresolvedClosestFeatures);
    }
    Ok(lower.min(gap))
}
fn evaluate<const N: usize, const M: usize>(
    rod: [RodPoint; N],
    body: [KinematicPoint; M],
    rw: [f64; N],
    bw: [f64; M],
    law: ContactLaw,
    stiffness_scale: f64,
) -> Result<ContactOutcome<N>, ContactError> {
    use ContactError::*;
    if !weights_valid(rw) || !weights_valid(bw) {
        return Err(NonfiniteEvaluation);
    }
    let rp = weighted(rod.map(|p| p.pose.current_m), rw);
    let bp = weighted(body.map(|p| p.current_m), bw);
    let sep = sub(rp, bp);
    let gap = norm(sep);
    if !gap.is_finite() {
        return Err(NonfiniteEvaluation);
    }
    if gap <= SOURCE_GAP_EPS_M {
        return Err(ZeroOrUnresolvedGap);
    }
    let n = mul(sep, 1. / gap);
    let separating_axis_lower_bound_m = separation_bound(
        rod.map(|p| p.pose.current_m),
        body.map(|p| p.current_m),
        n,
        gap,
    )?;
    let rel = sub(
        weighted(rod.map(|p| sub(p.pose.current_m, p.pose.previous_m)), rw),
        weighted(body.map(|p| sub(p.current_m, p.previous_m)), bw),
    );
    let pen = (law.radius_m - gap).max(0.);
    let active = pen > 0.;
    let k = law.stiffness * stiffness_scale;
    let normal_energy = k * pen.powi(3);
    let load = 3. * k * pen * pen;
    let ng = mul(n, -load);
    let u = sub(rel, mul(n, dot(rel, n)));
    let s = norm(u);
    let eps = (SOURCE_FRICTION_EPS_RATE * law.substep_dt_s).max(SOURCE_FRICTION_EPS_MIN_M);
    let fg = if s > SOURCE_GAP_EPS_M && law.friction > 0. && active {
        let dpsi = if s < eps {
            2. * s / eps - s * s / (eps * eps)
        } else {
            1.
        };
        mul(u, law.friction * load * dpsi / s)
    } else {
        [0.; 3]
    };
    if active
        && !rod
            .iter()
            .zip(rw)
            .any(|(p, w)| p.pin == RodPin::Free && w > 0.)
    {
        return Err(ActiveContactWithoutFreeDof);
    }
    let unconstrained_rod_gradient = rw.map(|w| mul(add(ng, fg), w));
    let normal_gradient = std::array::from_fn(|i| {
        if rod[i].pin == RodPin::Free {
            mul(ng, rw[i])
        } else {
            [0.; 3]
        }
    });
    let friction_gradient = std::array::from_fn(|i| {
        if rod[i].pin == RodPin::Free {
            mul(fg, rw[i])
        } else {
            [0.; 3]
        }
    });
    if !finite(n)
        || !finite(rel)
        || !finite(rp)
        || !finite(bp)
        || !normal_energy.is_finite()
        || !load.is_finite()
        || !s.is_finite()
        || !unconstrained_rod_gradient.iter().copied().all(finite)
    {
        return Err(NonfiniteEvaluation);
    }
    let mut body_weights = [0.; 3];
    body_weights[..M].copy_from_slice(&bw);
    Ok(ContactOutcome::Evaluated(ContactEvaluation {
        gap_m: gap,
        separating_axis_lower_bound_m,
        radius_m: law.radius_m,
        penetration_into_contact_band_m: pen,
        active,
        normal_body_to_rod: n,
        closest_rod_m: rp,
        closest_body_m: bp,
        rod_weights: rw,
        body_weights,
        body_arity: M,
        relative_displacement_m: rel,
        normal_energy,
        normal_gradient,
        friction_gradient,
        unconstrained_rod_gradient,
        lagged_friction_load: load,
        lagged_friction_eps_m: eps,
    }))
}
/// Fixed source triangle; normal gradient is only on a free rod point.
pub fn vertex_triangle(
    rod: RodPoint,
    body: [KinematicPoint; 3],
    law: ContactLaw,
    disposition: PairDisposition,
) -> Result<ContactOutcome<1>, ContactError> {
    law.validate()?;
    if !rod.pose.finite() || !body.iter().copied().all(KinematicPoint::finite) {
        return Err(ContactError::NonfinitePoint);
    }
    let [a, b, c] = body.map(|p| p.current_m);
    let area = norm(cross(sub(b, a), sub(c, a)));
    if !area.is_finite() || area <= 0. {
        return Err(ContactError::DegenerateTriangle);
    }
    if disposition == PairDisposition::ReviewedRootAttachment {
        if rod.pin != RodPin::PinnedRoot {
            return Err(ContactError::InvalidAttachmentExclusion);
        }
        return Ok(ContactOutcome::ExcludedReviewedRootAttachment);
    }
    let bw = tri_bary(rod.pose.current_m, body.map(|p| p.current_m))?;
    evaluate([rod], body, [1.], bw, law, 1.)
}
/// Fixed source body edge, actual independently ordered rod edge. Existing
/// EE term uses half contact stiffness and endpoint barycentric gradients.
pub fn edge_edge(
    rod: [RodPoint; 2],
    body: [KinematicPoint; 2],
    law: ContactLaw,
    disposition: PairDisposition,
) -> Result<ContactOutcome<2>, ContactError> {
    law.validate()?;
    if !rod.iter().all(|p| p.pose.finite()) || !body.iter().copied().all(KinematicPoint::finite) {
        return Err(ContactError::NonfinitePoint);
    }
    if disposition != PairDisposition::Participates {
        return Err(ContactError::InvalidAttachmentExclusion);
    }
    let [s, t] = edge_st(rod.map(|p| p.pose.current_m), body.map(|p| p.current_m))?;
    evaluate(rod, body, [1. - s, s], [1. - t, t], law, 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pose(p: V) -> KinematicPoint {
        KinematicPoint {
            current_m: p,
            previous_m: p,
        }
    }
    fn rod(p: V) -> RodPoint {
        RodPoint {
            pose: pose(p),
            pin: RodPin::Free,
        }
    }
    fn law() -> ContactLaw {
        ContactLaw {
            radius_m: 0.1,
            stiffness: 2000.,
            friction: 0.,
            substep_dt_s: 1. / 120.,
        }
    }
    fn tri() -> [KinematicPoint; 3] {
        [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]].map(pose)
    }
    fn pair<const N: usize>(out: ContactOutcome<N>) -> ContactEvaluation<N> {
        match out {
            ContactOutcome::Evaluated(x) => x,
            ContactOutcome::ExcludedReviewedRootAttachment => panic!("expected measured gap"),
        }
    }
    const P: PairDisposition = PairDisposition::Participates;
    fn fd_vt(r: RodPoint, e: ContactEvaluation<1>, body: [KinematicPoint; 3]) {
        let h = 1e-6;
        for j in 0..3 {
            let mut a = r;
            let mut b = r;
            a.pose.current_m[j] += h;
            b.pose.current_m[j] -= h;
            let ea = pair(vertex_triangle(a, body, law(), P).unwrap()).normal_energy;
            let eb = pair(vertex_triangle(b, body, law(), P).unwrap()).normal_energy;
            assert!(((ea - eb) / (2. * h) - e.normal_gradient[0][j]).abs() < 1e-6);
        }
    }
    #[test]
    fn vt_positive_gap_interior_edge_vertex_fd_and_no_contact() {
        for p in [[0.2, 0.3, 0.04], [0.2, -0.01, 0.04], [-0.01, -0.01, 0.04]] {
            let r = rod(p);
            let x = pair(vertex_triangle(r, tri(), law(), P).unwrap());
            assert!(
                x.active
                    && x.separating_axis_lower_bound_m > 0.
                    && x.separating_axis_lower_bound_m <= x.gap_m
            );
            assert_eq!(x.friction_gradient, [[0.; 3]]);
            fd_vt(r, x, tri());
        }
        let x = pair(vertex_triangle(rod([0.2, 0.2, 0.2]), tri(), law(), P).unwrap());
        assert!(!x.active);
        assert_eq!(x.free_rod_gradient(), [[0.; 3]]);
    }
    #[test]
    fn ee_source_half_stiffness_and_free_endpoint_fd() {
        let r = [rod([-0.5, 0., 0.04]), rod([0.5, 0., 0.04])];
        let body = [pose([0., -0.5, 0.]), pose([0., 0.5, 0.])];
        let e = pair(edge_edge(r, body, law(), P).unwrap());
        assert!(e.separating_axis_lower_bound_m > 0. && e.separating_axis_lower_bound_m <= e.gap_m);
        assert_eq!(e.rod_weights, [0.5, 0.5]);
        assert_eq!(e.body_weights, [0.5, 0.5, 0.]);
        assert!((e.normal_energy - 1000. * 0.06f64.powi(3)).abs() < 1e-14);
        let h = 1e-6;
        for i in 0..2 {
            for j in 0..3 {
                let mut a = r;
                let mut b = r;
                a[i].pose.current_m[j] += h;
                b[i].pose.current_m[j] -= h;
                let ea = pair(edge_edge(a, body, law(), P).unwrap()).normal_energy;
                let eb = pair(edge_edge(b, body, law(), P).unwrap()).normal_energy;
                assert!(((ea - eb) / (2. * h) - e.normal_gradient[i][j]).abs() < 1e-6);
            }
        }
        let mut pinned = r;
        pinned[0].pin = RodPin::PinnedRoot;
        let p = pair(edge_edge(pinned, body, law(), P).unwrap());
        assert_eq!(p.normal_gradient[0], [0.; 3]);
        assert_eq!(p.normal_gradient[1], e.normal_gradient[1]);
        assert_eq!(p.unconstrained_rod_gradient, e.unconstrained_rod_gradient);
    }
    #[test]
    fn exact_attachment_and_no_faked_zero_gap_or_degenerate_contact() {
        let mut root = rod([0.2, 0.2, 0.]);
        root.pin = RodPin::PinnedRoot;
        assert_eq!(
            vertex_triangle(root, tri(), law(), PairDisposition::ReviewedRootAttachment),
            Ok(ContactOutcome::ExcludedReviewedRootAttachment)
        );
        assert_eq!(
            vertex_triangle(root, tri(), law(), P),
            Err(ContactError::ZeroOrUnresolvedGap)
        );
        root.pose.current_m[2] = 0.04;
        assert_eq!(
            vertex_triangle(root, tri(), law(), P),
            Err(ContactError::ActiveContactWithoutFreeDof)
        );
        assert_eq!(
            vertex_triangle(
                rod([0.2, 0.2, 0.]),
                tri(),
                law(),
                PairDisposition::ReviewedRootAttachment
            ),
            Err(ContactError::InvalidAttachmentExclusion)
        );
        assert_eq!(
            vertex_triangle(rod([0., 0., 0.04]), [pose([0., 0., 0.]); 3], law(), P),
            Err(ContactError::DegenerateTriangle)
        );
        assert_eq!(
            edge_edge(
                [rod([0., 0., 0.]), rod([0., 0., 0.])],
                [pose([0., 0., 1.]), pose([1., 0., 1.])],
                law(),
                P
            ),
            Err(ContactError::DegenerateEdge)
        );
        assert_eq!(
            edge_edge(
                [rod([0., 0., 0.]), rod([1., 0., 0.])],
                [pose([0., 0., 1.]), pose([1., 0., 1.])],
                law(),
                P
            ),
            Err(ContactError::UnsupportedSourceDenominator)
        );
        assert_eq!(
            edge_edge(
                [root, rod([0.5, 0.2, 0.04])],
                [pose([0., 0., 0.]), pose([0., 1., 0.])],
                law(),
                PairDisposition::ReviewedRootAttachment
            ),
            Err(ContactError::InvalidAttachmentExclusion)
        );
        let mut invalid = law();
        invalid.radius_m = f64::NAN;
        assert_eq!(
            vertex_triangle(root, tri(), invalid, P),
            Err(ContactError::InvalidLaw)
        );
    }
    #[test]
    fn moving_body_lagged_friction_fd_with_frozen_load_and_normal() {
        let mut r = rod([0.2, 0.2, 0.04]);
        r.pose.previous_m[0] -= 0.00006;
        let mut body = tri();
        for x in &mut body {
            x.previous_m[0] -= 0.00002;
        }
        let mut mat = law();
        mat.friction = 0.35;
        let old_body = body;
        let e = pair(vertex_triangle(r, body, mat, P).unwrap());
        assert_eq!(body, old_body);
        assert!(
            e.relative_displacement_m[0] > 0.
                && e.relative_displacement_m[0] < e.lagged_friction_eps_m
        );
        // Frozen source tangential potential ONLY. Recomputing load or
        // closest feature under perturbation would not be the source term.
        let psi = |d: V| {
            let u = sub(d, mul(e.normal_body_to_rod, dot(d, e.normal_body_to_rod)));
            let s = norm(u);
            let eps = e.lagged_friction_eps_m;
            mat.friction
                * e.lagged_friction_load
                * if s < eps {
                    s * s / eps - s.powi(3) / (3. * eps * eps)
                } else {
                    s - eps / 3.
                }
        };
        let h = 1e-9;
        for j in 0..3 {
            let mut a = e.relative_displacement_m;
            let mut b = a;
            a[j] += h;
            b[j] -= h;
            assert!(((psi(a) - psi(b)) / (2. * h) - e.friction_gradient[0][j]).abs() < 1e-7);
        }
    }
}
