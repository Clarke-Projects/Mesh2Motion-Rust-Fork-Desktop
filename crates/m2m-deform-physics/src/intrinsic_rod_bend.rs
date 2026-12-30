//! Independently derived, objective isotropic intrinsic turn-angle energy.
//! This is an analytical constitutive candidate, not pinned tinyNeDO WGSL,
//! not a complete rod timestep, and not wired to RodScatter. It preserves
//! reviewed rest turn magnitude, not bend-plane direction, twist or roll.
//! A material-director/torsional rod requires a different qualified model.
type V = [f64; 3];

/// Explicit numerical/material-domain admission chosen by the caller.
/// Lengths are metres. Curved rest/current turns with ambiguous normalized
/// binormal near sin(theta)=0 are refused, never assigned a guessed bend plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntrinsicBendDomain {
    pub minimum_segment_m: f64,
    pub minimum_turn_sine: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntrinsicBendError {
    InvalidDomain,
    InvalidMaterial,
    NonfinitePoint,
    DegenerateSegment { segment: usize },
    SingularTurn,
    NonfiniteEnergy,
    NonfiniteGradient,
}

/// Immutable explicit rest evidence. Flexural rigidity B has units N*m^2.
/// Use fixed dual rest length L*=(l0+l1)/2; k=B/L* has units joules.
/// No material preset or stiffness inferred from geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntrinsicRestBend {
    rest_lengths_m: [f64; 2],
    rest_angle_rad: f64,
    flexural_rigidity_nm2: f64,
    effective_stiffness_j: f64,
    domain: IntrinsicBendDomain,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntrinsicBendEvaluation {
    /// E = 1/2 (B/L*) (theta-theta0)^2, joules.
    pub energy_j: f64,
    /// dE/dx for the three ordered particles, N. Force is negative gradient.
    pub gradient_n: [V; 3],
    pub current_angle_rad: f64,
}

fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(v: V) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}
fn finite(v: V) -> bool {
    v.iter().all(|x| x.is_finite())
}

impl IntrinsicBendDomain {
    fn validate(self) -> Result<(), IntrinsicBendError> {
        if !self.minimum_segment_m.is_finite()
            || self.minimum_segment_m <= 0.
            || !self.minimum_turn_sine.is_finite()
            || !(0. < self.minimum_turn_sine && self.minimum_turn_sine < 1.)
        {
            return Err(IntrinsicBendError::InvalidDomain);
        }
        Ok(())
    }
}

struct Turn {
    lengths: [f64; 2],
    u: V,
    v: V,
    uv: V,
    sine: f64,
    cosine: f64,
    theta: f64,
}
fn turn(points: [V; 3], domain: IntrinsicBendDomain) -> Result<Turn, IntrinsicBendError> {
    use IntrinsicBendError::*;
    if !points.iter().copied().all(finite) {
        return Err(NonfinitePoint);
    }
    let edges = [sub(points[1], points[0]), sub(points[2], points[1])];
    let lengths = edges.map(norm);
    for (segment, (&length, edge)) in lengths.iter().zip(edges).enumerate() {
        if !finite(edge) || !length.is_finite() {
            return Err(NonfinitePoint);
        }
        if length <= domain.minimum_segment_m {
            return Err(DegenerateSegment { segment });
        }
    }
    let u = edges[0].map(|x| x / lengths[0]);
    let v = edges[1].map(|x| x / lengths[1]);
    let uv = cross(u, v);
    let sine = norm(uv);
    let cosine = dot(u, v);
    // atan2 of normalized edge cross/dot is stable for ordinary turns, and
    // avoids acos-domain clamping. Its gradient uses actual binormal below.
    let theta = sine.atan2(cosine);
    if !theta.is_finite() || !sine.is_finite() || !cosine.is_finite() {
        return Err(NonfinitePoint);
    }
    Ok(Turn {
        lengths,
        u,
        v,
        uv,
        sine,
        cosine,
        theta,
    })
}

impl IntrinsicRestBend {
    pub fn from_reviewed_rest(
        points: [V; 3],
        flexural_rigidity_nm2: f64,
        domain: IntrinsicBendDomain,
    ) -> Result<Self, IntrinsicBendError> {
        use IntrinsicBendError::*;
        domain.validate()?;
        if !flexural_rigidity_nm2.is_finite() || flexural_rigidity_nm2 <= 0. {
            return Err(InvalidMaterial);
        }
        let t = turn(points, domain)?;
        // Exact straight rest is an analytic limiting case. Curved rest
        // below the conditioning limit is not silently rounded to straight.
        // Folded/antiparallel rest has undefined bend plane and is refused.
        if t.sine < domain.minimum_turn_sine && !(t.sine == 0. && t.cosine > 0.) {
            return Err(SingularTurn);
        }
        // Half first to avoid an avoidable overflow in the length sum.
        let dual_length = 0.5 * t.lengths[0] + 0.5 * t.lengths[1];
        let k = flexural_rigidity_nm2 / dual_length;
        if !k.is_finite() || k <= 0. {
            return Err(InvalidMaterial);
        }
        Ok(Self {
            rest_lengths_m: t.lengths,
            rest_angle_rad: t.theta,
            flexural_rigidity_nm2,
            effective_stiffness_j: k,
            domain,
        })
    }

    pub fn rest_lengths_m(&self) -> [f64; 2] {
        self.rest_lengths_m
    }
    pub fn rest_angle_rad(&self) -> f64 {
        self.rest_angle_rad
    }
    pub fn flexural_rigidity_nm2(&self) -> f64 {
        self.flexural_rigidity_nm2
    }
    pub fn effective_stiffness_j(&self) -> f64 {
        self.effective_stiffness_j
    }

    pub fn evaluate(&self, points: [V; 3]) -> Result<IntrinsicBendEvaluation, IntrinsicBendError> {
        use IntrinsicBendError::*;
        let t = turn(points, self.domain)?;
        let delta = t.theta - self.rest_angle_rad;
        // A nonstraight rest cannot choose a bend plane at straight/folded
        // current geometry. Refuse rather than arbitrarily select a normal.
        // Straight-rest energy has a smooth theta->0 limit below.
        let straight_limit = self.rest_angle_rad == 0. && t.cosine > 0.;
        if t.sine < self.domain.minimum_turn_sine && !straight_limit {
            return Err(SingularTurn);
        }
        let k = self.effective_stiffness_j;
        let energy_j = 0.5 * k * delta * delta;
        if !energy_j.is_finite() {
            return Err(NonfiniteEnergy);
        }
        if delta == 0. {
            return Ok(IntrinsicBendEvaluation {
                energy_j,
                gradient_n: [[0.; 3]; 3],
                current_angle_rad: t.theta,
            });
        }
        // a=x1-x0,b=x2-x1, u=a/|a|,v=b/|b|, n=(u×v)/sin(theta).
        // dtheta/da=-(n×u)/|a|, dtheta/db=(n×v)/|b|.
        // dE/da=-k*delta*(n×u)/|a|, dE/db=k*delta*(n×v)/|b|.
        // Thus node contributions: -ga, ga-gb, gb. For straight rest and
        // theta->0, theta/sin(theta)->1; use the unnormalized cross directly
        // instead of dividing out a vanishing binormal direction.
        let (ga, gb) = if straight_limit && t.sine < self.domain.minimum_turn_sine {
            let ratio = if t.sine == 0. { 1. } else { t.theta / t.sine };
            (
                cross(t.uv, t.u).map(|x| (-k * ratio / t.lengths[0]) * x),
                cross(t.uv, t.v).map(|x| (k * ratio / t.lengths[1]) * x),
            )
        } else {
            let normal = t.uv.map(|x| x / t.sine);
            (
                cross(normal, t.u).map(|x| (-k * delta / t.lengths[0]) * x),
                cross(normal, t.v).map(|x| (k * delta / t.lengths[1]) * x),
            )
        };
        let gradient_n = [ga.map(|x| -x), sub(ga, gb), gb];
        if !gradient_n.iter().copied().all(finite) {
            return Err(NonfiniteGradient);
        }
        Ok(IntrinsicBendEvaluation {
            energy_j,
            gradient_n,
            current_angle_rad: t.theta,
        })
    }
}
