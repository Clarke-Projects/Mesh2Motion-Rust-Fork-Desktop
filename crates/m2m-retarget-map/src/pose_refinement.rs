//! Surface-strain-aware, selected-DOF pose proposal. This module does not own
//! a skeleton, skin, animation or renderer. The host supplies exact current
//! LBS observations and evaluates each candidate on a private pose using the
//! real hierarchy/skin before any owner mutation.
//!
//! Edge residuals are log(current length / reference length) outside an
//! explicit target interval, not a demand that all soft surfaces remain
//! rigid. Authored observed intervals, anchor/contact distances and actual
//! joint-range measurements must be chosen by the caller; evidence does
//! not automatically become a constraint or lock. Scalar residual units
//! are caller-defined and weighted accordingly. Hard limits and held-out
//! guards are checked on actual nonlinear measurements, not inferred from
//! the linearized solver. No claim of global optimality or collision safety.
use crate::adaptive_strain::{damped_step, AffineRotationBasis, StrainStepError};
use std::collections::BTreeSet;

const MAX_DOF: usize = 192;
const MAX_ROWS: usize = 4096;
const MAX_BACKTRACKS: usize = 20;
// Same collapsed-edge cutoff as AffineRotationBasis::log_edge_derivative.
const MIN_EDGE_SQ: f64 = 1e-18;
// Same-pose evaluator parity witness, not a deformation acceptance tolerance.
const BASELINE_EDGE_REL_TOL: f64 = 1e-9;
const BASELINE_SCALAR_ABS_TOL: f64 = 1e-12;
const BASELINE_SCALAR_REL_TOL: f64 = 1e-9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}
impl Range {
    fn valid(self) -> bool {
        self.min.is_finite() && self.max.is_finite() && self.min <= self.max
    }
    fn contains(self, value: f64) -> bool {
        value >= self.min && value <= self.max
    }
    fn residual(self, value: f64) -> f64 {
        value - value.clamp(self.min, self.max)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisSelection {
    /// Allowed signed local increment, radians. Must contain zero. Use None
    /// on the joint's axis array for an explicitly unselected/locked axis.
    pub increment_range: Range,
    /// Optional caller-supplied prior, e.g. a preferred correction relative
    /// to the current pose. Zero is the ordinary stay-near-current prior.
    pub preferred_increment_rad: f64,
}

#[derive(Clone, Debug)]
pub struct SelectedJoint {
    pub joint_id: u32,
    /// Actual current parent-to-world linear transform times current local
    /// rotation, excluding local scale, in rows. Right local rotation
    /// increments are represented by a rotation vector in radians.
    pub local_rotation_basis: [[f64; 3]; 3],
    pub axes: [Option<AxisSelection>; 3],
    /// Strictly between zero and pi per joint (no exponential-map wrap).
    pub max_increment_rad: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointIncrement {
    pub joint_id: u32,
    /// Unselected axes always exactly +0. The host applies a single right
    /// local exponential-map rotation per selected joint, not Euler edits.
    pub local_xyz_rad: [f64; 3],
}

#[derive(Clone, Copy, Debug)]
pub enum MetricRole {
    /// Participates in weighted residual objective and Jacobian.
    Fit,
    /// Does not influence the linear solve or objective. Actual distance
    /// from target range must not grow by more than this explicit allowance.
    HeldOut { max_residual_increase: f64 },
}
#[derive(Clone, Copy, Debug)]
pub struct MetricPolicy {
    pub target_range: Range,
    /// Actual hard admissibility, including baseline. A violated baseline
    /// refuses; use a soft target for a contact not yet established.
    pub hard_range: Option<Range>,
    /// Squared residual weight. For Fit, positive finite; HeldOut uses its
    /// explicit max_residual_increase instead and may have weight zero.
    pub weight: f64,
    pub role: MetricRole,
}

#[derive(Clone, Copy, Debug)]
pub struct JointAffectedOffsets {
    pub joint_id: u32,
    /// World-space weighted affected offsets, including every influence
    /// descended from this selected joint, relative to its actual pivot.
    /// Nonaffected influences contribute to world_edge but not these sums.
    pub endpoint_a: [f64; 3],
    pub endpoint_b: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct EdgeObservation {
    pub edge_id: u64,
    pub reference_length: f64,
    pub world_edge: [f64; 3],
    /// For Fit, exactly one row per selected joint in the same order, even
    /// if zero. HeldOut rows may leave this empty; no derivative is needed.
    pub affected_offsets: Vec<JointAffectedOffsets>,
    /// Ranges are dimensionless log edge strain relative to reference_length.
    pub policy: MetricPolicy,
}

#[derive(Clone, Copy, Debug)]
pub struct JointScalarGradient {
    pub joint_id: u32,
    /// Derivative of the actual signed scalar measurement relative to local
    /// right-rotation increments xyz, not Euler angles.
    pub local_xyz: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct ScalarObservation {
    pub constraint_id: u64,
    pub value: f64,
    /// For Fit exactly one per selected joint, ordered as above. HeldOut
    /// observations may leave this empty. Suitable for explicitly measured
    /// anchor coordinates, contact gaps or authored-motion constraints.
    pub gradients: Vec<JointScalarGradient>,
    pub policy: MetricPolicy,
}

#[derive(Clone, Copy, Debug)]
pub struct TrialEdge {
    pub edge_id: u64,
    pub world_edge: [f64; 3],
}
#[derive(Clone, Copy, Debug)]
pub struct TrialScalar {
    pub constraint_id: u64,
    pub value: f64,
}
#[derive(Clone, Debug)]
pub struct TrialMeasurements {
    /// Ordered same exact metric IDs/frames as baseline. Must be recomputed
    /// from each private candidate using actual hierarchy/skin; never J*delta.
    pub edges: Vec<TrialEdge>,
    pub constraints: Vec<TrialScalar>,
}

#[derive(Clone, Copy, Debug)]
pub struct RefinementPolicy {
    pub damping: f64,
    pub max_global_increment_rad: f64,
    /// Number of candidates including the first; successive candidates are
    /// halved. Limited to MAX_BACKTRACKS by the kernel.
    pub max_trials: usize,
    pub min_objective_improvement: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Objective {
    pub surface: f64,
    pub constraints: f64,
    pub regularization: f64,
    pub total: f64,
}
impl Objective {
    fn data(self) -> f64 {
        self.surface + self.constraints
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefinementError {
    Dimensions,
    DuplicateId,
    InvalidPolicy,
    InvalidObservation,
    CollapsedEdge,
    BaselineHardLimit,
    BaselineMetricIdentity,
    BaselineMismatch,
    BaselineEvaluator(EvaluatorRefusal),
    SingularBasis,
    NumericFailure,
    Solver(StrainStepError),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluatorRefusal {
    // Host cannot verify the actual private candidate, including explicit
    // pose/contact limits or unchanged unselected degrees.
    Unverifiable,
    InvalidPose,
    CollisionOrHardLimit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrialRejection {
    Evaluator(EvaluatorRefusal),
    WrongMetricIdentity,
    InvalidMeasurement,
    CollapsedEdge,
    HardLimit,
    HeldOutWorsened,
    SurfaceObjectiveWorsened,
    DataObjectiveWorsened,
    ObjectiveNotImproved,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Accepted,
    NoDirection,
    TrialsExhausted,
}
#[derive(Clone, Debug)]
pub struct AcceptedProposal {
    pub increments: Vec<JointIncrement>,
    pub objective_after: Objective,
    /// Scale of bounded first candidate, after successive halvings.
    pub backtrack_scale: f64,
}
#[derive(Clone, Debug)]
pub struct RefinementReport {
    pub objective_before: Objective,
    pub effective_dof: f64,
    pub selected_dof: usize,
    pub fit_rows: usize,
    pub active_rows: usize,
    pub stop: StopReason,
    pub rejections: Vec<TrialRejection>,
    pub accepted: Option<AcceptedProposal>,
}

fn finite3(v: [f64; 3]) -> bool {
    v.iter().all(|x| x.is_finite())
}
fn norm(v: &[f64]) -> f64 {
    v.iter().fold(0., |a, x| a.hypot(*x))
}
fn log_strain(edge: [f64; 3], rest: f64) -> Result<f64, RefinementError> {
    if !finite3(edge) || !rest.is_finite() || rest <= 0. {
        return Err(RefinementError::InvalidObservation);
    }
    let sq = edge.iter().map(|x| x * x).sum::<f64>();
    if !sq.is_finite() {
        return Err(RefinementError::InvalidObservation);
    }
    if sq <= MIN_EDGE_SQ || rest <= MIN_EDGE_SQ.sqrt() {
        return Err(RefinementError::CollapsedEdge);
    }
    let strain = 0.5 * sq.ln() - rest.ln();
    if !strain.is_finite() {
        return Err(RefinementError::NumericFailure);
    }
    Ok(strain)
}
fn validate_metric(policy: MetricPolicy) -> bool {
    policy.target_range.valid()
        && policy.hard_range.is_none_or(Range::valid)
        && policy.weight.is_finite()
        && match policy.role {
            MetricRole::Fit => policy.weight > 0.,
            MetricRole::HeldOut {
                max_residual_increase,
            } => {
                policy.weight >= 0.
                    && max_residual_increase.is_finite()
                    && max_residual_increase >= 0.
            }
        }
}

struct Linearization {
    residuals: Vec<f64>,
    jacobian: Vec<f64>,
    columns: Vec<(usize, usize, AxisSelection)>,
    preferred: Vec<f64>,
    edge_values: Vec<f64>,
    scalar_values: Vec<f64>,
    before: Objective,
    active_rows: usize,
}

fn regularization(damping: f64, increment: &[f64], preferred: &[f64]) -> f64 {
    damping
        * increment
            .iter()
            .zip(preferred)
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f64>()
}

fn objective(
    edges: &[EdgeObservation],
    scalars: &[ScalarObservation],
    edge_values: &[f64],
    scalar_values: &[f64],
    regularization: f64,
) -> Result<Objective, RefinementError> {
    let metric_energy = |p: MetricPolicy, v: f64| match p.role {
        MetricRole::Fit => p.weight * p.target_range.residual(v).powi(2),
        MetricRole::HeldOut { .. } => 0.,
    };
    let surface = edges
        .iter()
        .zip(edge_values)
        .map(|(e, &v)| metric_energy(e.policy, v))
        .sum::<f64>();
    let constraints = scalars
        .iter()
        .zip(scalar_values)
        .map(|(e, &v)| metric_energy(e.policy, v))
        .sum::<f64>();
    let total = surface + constraints + regularization;
    if [surface, constraints, regularization, total]
        .iter()
        .any(|v| !v.is_finite())
    {
        return Err(RefinementError::NumericFailure);
    }
    Ok(Objective {
        surface,
        constraints,
        regularization,
        total,
    })
}

fn append_row(
    p: MetricPolicy,
    value: f64,
    derivative: &[f64],
    residuals: &mut Vec<f64>,
    jacobian: &mut Vec<f64>,
    active: &mut usize,
) -> Result<(), RefinementError> {
    let residual = p.target_range.residual(value);
    let scale = p.weight.sqrt();
    let r = residual * scale;
    if !r.is_finite() || derivative.iter().any(|v| !v.is_finite()) {
        return Err(RefinementError::NumericFailure);
    }
    residuals.push(r);
    // Hinge range residual has zero local derivative in its interior; at
    // a zero-residual boundary the zero branch is conservative. Actual
    // nonlinear trial is always checked, including boundary crossings.
    if residual == 0. && p.target_range.min < p.target_range.max {
        jacobian.extend(std::iter::repeat_n(0., derivative.len()));
    } else {
        *active += 1;
        jacobian.extend(derivative.iter().map(|d| d * scale));
    }
    Ok(())
}

fn linearize(
    joints: &[SelectedJoint],
    edges: &[EdgeObservation],
    scalars: &[ScalarObservation],
    policy: RefinementPolicy,
) -> Result<Linearization, RefinementError> {
    if joints.is_empty()
        || joints.len() > MAX_DOF
        || edges.is_empty()
        || edges
            .len()
            .checked_add(scalars.len())
            .is_none_or(|n| n > MAX_ROWS)
    {
        return Err(RefinementError::Dimensions);
    }
    if !policy.damping.is_finite()
        || policy.damping <= 0.
        || !policy.max_global_increment_rad.is_finite()
        || policy.max_global_increment_rad <= 0.
        || !(1..=MAX_BACKTRACKS).contains(&policy.max_trials)
        || !policy.min_objective_improvement.is_finite()
        || policy.min_objective_improvement < 0.
    {
        return Err(RefinementError::InvalidPolicy);
    }
    if joints
        .iter()
        .map(|j| j.joint_id)
        .collect::<BTreeSet<_>>()
        .len()
        != joints.len()
        || edges
            .iter()
            .map(|e| e.edge_id)
            .collect::<BTreeSet<_>>()
            .len()
            != edges.len()
        || scalars
            .iter()
            .map(|s| s.constraint_id)
            .collect::<BTreeSet<_>>()
            .len()
            != scalars.len()
    {
        return Err(RefinementError::DuplicateId);
    }
    let mut bases = Vec::with_capacity(joints.len());
    let mut columns = Vec::new();
    for (i, j) in joints.iter().enumerate() {
        if !j.max_increment_rad.is_finite()
            || j.max_increment_rad <= 0.
            || j.max_increment_rad >= std::f64::consts::PI
            || j.axes.iter().all(Option::is_none)
        {
            return Err(RefinementError::InvalidPolicy);
        }
        let basis =
            AffineRotationBasis::new(j.local_rotation_basis).map_err(|error| match error {
                StrainStepError::NonFinite => RefinementError::InvalidObservation,
                _ => RefinementError::SingularBasis,
            })?;
        bases.push(basis);
        for (axis, slot) in j.axes.iter().enumerate() {
            if let Some(a) = slot {
                if !a.increment_range.valid()
                    || !a.increment_range.contains(0.)
                    || a.increment_range.min == a.increment_range.max
                    || !a.preferred_increment_rad.is_finite()
                    || !a.increment_range.contains(a.preferred_increment_rad)
                {
                    return Err(RefinementError::InvalidPolicy);
                }
                columns.push((i, axis, *a));
            }
        }
    }
    if columns.is_empty() || columns.len() > MAX_DOF {
        return Err(RefinementError::Dimensions);
    }
    let mut edge_values = Vec::with_capacity(edges.len());
    let mut scalar_values = Vec::with_capacity(scalars.len());
    let mut residuals = Vec::new();
    let mut jacobian = Vec::new();
    let mut active_rows = 0;
    for e in edges {
        if !validate_metric(e.policy) {
            return Err(RefinementError::InvalidPolicy);
        }
        let v = log_strain(e.world_edge, e.reference_length)?;
        if e.policy.hard_range.is_some_and(|r| !r.contains(v)) {
            return Err(RefinementError::BaselineHardLimit);
        }
        if !e.policy.target_range.residual(v).is_finite() {
            return Err(RefinementError::InvalidObservation);
        }
        edge_values.push(v);
        if matches!(e.policy.role, MetricRole::Fit) {
            if e.affected_offsets.len() != joints.len() {
                return Err(RefinementError::Dimensions);
            }
            let mut rows = Vec::with_capacity(joints.len());
            for ((j, basis), a) in joints.iter().zip(&bases).zip(&e.affected_offsets) {
                if a.joint_id != j.joint_id {
                    return Err(RefinementError::InvalidObservation);
                }
                let grad = basis
                    .log_edge_derivative(e.world_edge, a.endpoint_a, a.endpoint_b)
                    .map_err(RefinementError::Solver)?;
                rows.push(grad);
            }
            let derivative = columns
                .iter()
                .map(|&(i, d, _)| rows[i][d])
                .collect::<Vec<_>>();
            append_row(
                e.policy,
                v,
                &derivative,
                &mut residuals,
                &mut jacobian,
                &mut active_rows,
            )?;
        }
    }
    for s in scalars {
        if !validate_metric(s.policy) {
            return Err(RefinementError::InvalidPolicy);
        }
        if !s.value.is_finite() {
            return Err(RefinementError::InvalidObservation);
        }
        if s.policy.hard_range.is_some_and(|r| !r.contains(s.value)) {
            return Err(RefinementError::BaselineHardLimit);
        }
        if !s.policy.target_range.residual(s.value).is_finite() {
            return Err(RefinementError::InvalidObservation);
        }
        scalar_values.push(s.value);
        if matches!(s.policy.role, MetricRole::Fit) {
            if s.gradients.len() != joints.len() {
                return Err(RefinementError::Dimensions);
            }
            for (j, g) in joints.iter().zip(&s.gradients) {
                if g.joint_id != j.joint_id || !finite3(g.local_xyz) {
                    return Err(RefinementError::InvalidObservation);
                }
            }
            let derivative = columns
                .iter()
                .map(|&(i, d, _)| s.gradients[i].local_xyz[d])
                .collect::<Vec<_>>();
            append_row(
                s.policy,
                s.value,
                &derivative,
                &mut residuals,
                &mut jacobian,
                &mut active_rows,
            )?;
        }
    }
    if residuals.is_empty() {
        return Err(RefinementError::Dimensions);
    }
    let preferred = columns
        .iter()
        .map(|(_, _, a)| a.preferred_increment_rad)
        .collect::<Vec<_>>();
    let zero = vec![0.; preferred.len()];
    let before = objective(
        edges,
        scalars,
        &edge_values,
        &scalar_values,
        regularization(policy.damping, &zero, &preferred),
    )?;
    Ok(Linearization {
        residuals,
        jacobian,
        columns,
        preferred,
        edge_values,
        scalar_values,
        before,
        active_rows,
    })
}

fn guard(p: MetricPolicy, baseline: f64, trial: f64) -> Result<(), TrialRejection> {
    if !trial.is_finite() {
        return Err(TrialRejection::InvalidMeasurement);
    }
    if p.hard_range.is_some_and(|r| !r.contains(trial)) {
        return Err(TrialRejection::HardLimit);
    }
    if let MetricRole::HeldOut {
        max_residual_increase,
    } = p.role
    {
        let old = p.target_range.residual(baseline).abs();
        let new = p.target_range.residual(trial).abs();
        if !old.is_finite() || !new.is_finite() {
            return Err(TrialRejection::InvalidMeasurement);
        }
        if new - old > max_residual_increase {
            return Err(TrialRejection::HeldOutWorsened);
        }
    }
    Ok(())
}

fn trial_objective(
    edges: &[EdgeObservation],
    scalars: &[ScalarObservation],
    linear: &Linearization,
    trial: TrialMeasurements,
    regularization: f64,
) -> Result<Objective, TrialRejection> {
    if trial.edges.len() != edges.len() || trial.constraints.len() != scalars.len() {
        return Err(TrialRejection::WrongMetricIdentity);
    }
    let mut ev = Vec::with_capacity(edges.len());
    let mut sv = Vec::with_capacity(scalars.len());
    for ((edge, value), &base) in edges.iter().zip(trial.edges).zip(&linear.edge_values) {
        if edge.edge_id != value.edge_id {
            return Err(TrialRejection::WrongMetricIdentity);
        }
        let v = log_strain(value.world_edge, edge.reference_length).map_err(|e| {
            if e == RefinementError::CollapsedEdge {
                TrialRejection::CollapsedEdge
            } else {
                TrialRejection::InvalidMeasurement
            }
        })?;
        guard(edge.policy, base, v)?;
        ev.push(v);
    }
    for ((constraint, value), &base) in scalars
        .iter()
        .zip(trial.constraints)
        .zip(&linear.scalar_values)
    {
        if constraint.constraint_id != value.constraint_id {
            return Err(TrialRejection::WrongMetricIdentity);
        }
        guard(constraint.policy, base, value.value)?;
        sv.push(value.value);
    }
    objective(edges, scalars, &ev, &sv, regularization)
        .map_err(|_| TrialRejection::InvalidMeasurement)
}

// Before the first actual nonzero trial, independently request the current
// private pose with zero increments. Refuse stale metric identity or an
// evaluator in a different coordinate frame. The tolerance is relative to
// actual edge length (1e-9), plus a small absolute/relative scalar tolerance
// (1e-12 + 1e-9 * magnitude). It is only a same-pose consistency witness.
fn verify_baseline(
    edges: &[EdgeObservation],
    scalars: &[ScalarObservation],
    baseline: TrialMeasurements,
) -> Result<(), RefinementError> {
    if baseline.edges.len() != edges.len() || baseline.constraints.len() != scalars.len() {
        return Err(RefinementError::BaselineMetricIdentity);
    }
    for (edge, observed) in edges.iter().zip(baseline.edges) {
        if edge.edge_id != observed.edge_id {
            return Err(RefinementError::BaselineMetricIdentity);
        }
        let strain = log_strain(observed.world_edge, edge.reference_length)?;
        if edge.policy.hard_range.is_some_and(|r| !r.contains(strain)) {
            return Err(RefinementError::BaselineHardLimit);
        }
        let diff = std::array::from_fn::<_, 3, _>(|i| observed.world_edge[i] - edge.world_edge[i]);
        if norm(&diff) > BASELINE_EDGE_REL_TOL * norm(&edge.world_edge) {
            return Err(RefinementError::BaselineMismatch);
        }
    }
    for (constraint, observed) in scalars.iter().zip(baseline.constraints) {
        if constraint.constraint_id != observed.constraint_id {
            return Err(RefinementError::BaselineMetricIdentity);
        }
        if !observed.value.is_finite() {
            return Err(RefinementError::InvalidObservation);
        }
        if constraint
            .policy
            .hard_range
            .is_some_and(|r| !r.contains(observed.value))
        {
            return Err(RefinementError::BaselineHardLimit);
        }
        let scale = observed.value.abs().max(constraint.value.abs());
        if (observed.value - constraint.value).abs()
            > BASELINE_SCALAR_ABS_TOL + BASELINE_SCALAR_REL_TOL * scale
        {
            return Err(RefinementError::BaselineMismatch);
        }
    }
    Ok(())
}

/// One bounded local refinement step; no mutation. Box-project the damped
/// solution onto explicit axis ranges, then scale by each joint and global
/// trust radius. Backtracking uses actual nonlinear geometry and constraint
/// values supplied by the private evaluator. A rejected candidate is never
/// returned as an accepted pose; caller must also revalidate serialized/
/// applied pose (including real collision/attachment/skin semantics).
pub fn refine(
    joints: &[SelectedJoint],
    edges: &[EdgeObservation],
    scalars: &[ScalarObservation],
    policy: RefinementPolicy,
    mut evaluate: impl FnMut(&[JointIncrement]) -> Result<TrialMeasurements, EvaluatorRefusal>,
) -> Result<RefinementReport, RefinementError> {
    let linear = linearize(joints, edges, scalars, policy)?;
    let step = damped_step(
        &linear.residuals,
        &linear.jacobian,
        &linear.preferred,
        policy.damping,
        true,
    )
    .map_err(RefinementError::Solver)?;
    let mut bounded = joints
        .iter()
        .map(|j| JointIncrement {
            joint_id: j.joint_id,
            local_xyz_rad: [0.; 3],
        })
        .collect::<Vec<_>>();
    for (&v, &(j, d, a)) in step.increment.iter().zip(&linear.columns) {
        bounded[j].local_xyz_rad[d] = v.clamp(a.increment_range.min, a.increment_range.max);
    }
    for (j, b) in joints.iter().zip(&mut bounded) {
        let n = norm(&b.local_xyz_rad);
        if !n.is_finite() {
            return Err(RefinementError::NumericFailure);
        }
        if n > j.max_increment_rad {
            let scale = j.max_increment_rad / n;
            b.local_xyz_rad = b.local_xyz_rad.map(|v| v * scale);
        }
    }
    let global = bounded
        .iter()
        .fold(0_f64, |acc, b| acc.hypot(norm(&b.local_xyz_rad)));
    if !global.is_finite() {
        return Err(RefinementError::NumericFailure);
    }
    if global > policy.max_global_increment_rad {
        let scale = policy.max_global_increment_rad / global;
        for b in &mut bounded {
            b.local_xyz_rad = b.local_xyz_rad.map(|v| v * scale);
        }
    }
    let mut report = RefinementReport {
        objective_before: linear.before,
        effective_dof: step.effective_dof.ok_or(RefinementError::NumericFailure)?,
        selected_dof: linear.columns.len(),
        fit_rows: linear.residuals.len(),
        active_rows: linear.active_rows,
        stop: StopReason::NoDirection,
        rejections: Vec::new(),
        accepted: None,
    };
    if bounded.iter().all(|b| b.local_xyz_rad == [0.; 3]) {
        return Ok(report);
    }
    // The evaluator must confirm it is measuring the same actual current
    // pose supplied to the Jacobian. This is not a trial or acceptance.
    let zero = joints
        .iter()
        .map(|j| JointIncrement {
            joint_id: j.joint_id,
            local_xyz_rad: [0.; 3],
        })
        .collect::<Vec<_>>();
    let baseline = evaluate(&zero).map_err(RefinementError::BaselineEvaluator)?;
    verify_baseline(edges, scalars, baseline)?;
    report.stop = StopReason::TrialsExhausted;
    let mut scale = 1.;
    for _ in 0..policy.max_trials {
        let candidate = bounded
            .iter()
            .map(|b| JointIncrement {
                joint_id: b.joint_id,
                local_xyz_rad: b.local_xyz_rad.map(|x| x * scale),
            })
            .collect::<Vec<_>>();
        let increments = linear
            .columns
            .iter()
            .map(|&(j, d, _)| candidate[j].local_xyz_rad[d])
            .collect::<Vec<_>>();
        let evaluation = evaluate(&candidate)
            .map_err(TrialRejection::Evaluator)
            .and_then(|trial| {
                trial_objective(
                    edges,
                    scalars,
                    &linear,
                    trial,
                    regularization(policy.damping, &increments, &linear.preferred),
                )
            });
        match evaluation {
            Ok(after) => {
                // Do not accept a better prior or contact target at the
                // expense of increased actual weighted surface strain. Both
                // surface and combined data subtotals must be nonworsening;
                // total must improve strictly.
                let data_before = linear.before.data();
                if after.surface > linear.before.surface {
                    report
                        .rejections
                        .push(TrialRejection::SurfaceObjectiveWorsened);
                } else if after.data() > data_before {
                    report
                        .rejections
                        .push(TrialRejection::DataObjectiveWorsened);
                } else if after.total >= linear.before.total
                    || linear.before.total - after.total < policy.min_objective_improvement
                {
                    report.rejections.push(TrialRejection::ObjectiveNotImproved);
                } else {
                    report.stop = StopReason::Accepted;
                    report.accepted = Some(AcceptedProposal {
                        increments: candidate,
                        objective_after: after,
                        backtrack_scale: scale,
                    });
                    return Ok(report);
                }
            }
            Err(reason) => report.rejections.push(reason),
        }
        scale *= 0.5;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    const THETA: f64 = 0.9;
    const PARENT: [[f64; 3]; 3] = [[1.8, 0.2, 0.1], [0., 0.8, 0.1], [0., 0., 1.1]];
    const A: [f64; 3] = [1., 0.2, 0.1];
    const B: [f64; 3] = [-0.1, 1., 0.3];
    fn mul(m: [[f64; 3]; 3], p: [f64; 3]) -> [f64; 3] {
        m.map(|r| r.iter().zip(p).map(|(x, y)| x * y).sum())
    }
    fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| a[i] - b[i])
    }
    fn rotate_z(theta: f64, p: [f64; 3]) -> [f64; 3] {
        [
            theta.cos() * p[0] - theta.sin() * p[1],
            theta.sin() * p[0] + theta.cos() * p[1],
            p[2],
        ]
    }
    // Independent exponential-map/Rodrigues implementation. The nonlinear
    // evaluator recomputes actual two-influence LBS vertices from bind
    // coordinates, never consumes the analytic Jacobian or solver residual.
    fn rotate(delta: [f64; 3], p: [f64; 3]) -> [f64; 3] {
        let angle = delta.iter().map(|x| x * x).sum::<f64>().sqrt();
        if angle == 0. {
            return p;
        }
        let [x, y, z] = delta.map(|v| v / angle);
        let cross = [
            y * p[2] - z * p[1],
            z * p[0] - x * p[2],
            x * p[1] - y * p[0],
        ];
        let dot = x * p[0] + y * p[1] + z * p[2];
        std::array::from_fn(|i| {
            p[i] * angle.cos() + cross[i] * angle.sin() + [x, y, z][i] * dot * (1. - angle.cos())
        })
    }
    fn vertex(theta: f64, delta: [f64; 3], p: [f64; 3], weight: f64) -> [f64; 3] {
        let animated = mul(PARENT, rotate_z(theta, rotate(delta, p)));
        let static_vertex = mul(PARENT, p);
        std::array::from_fn(|i| weight * animated[i] + (1. - weight) * static_vertex[i])
    }
    fn edge(theta: f64, delta: [f64; 3], weights: [f64; 2]) -> [f64; 3] {
        sub(
            vertex(theta, delta, A, weights[0]),
            vertex(theta, delta, B, weights[1]),
        )
    }
    fn basis(theta: f64) -> [[f64; 3]; 3] {
        let cols: [[f64; 3]; 3] = std::array::from_fn(|i| {
            mul(
                PARENT,
                rotate_z(theta, std::array::from_fn(|j| if i == j { 1. } else { 0. })),
            )
        });
        std::array::from_fn(|i| std::array::from_fn(|j| cols[j][i]))
    }
    fn axis(min: f64, max: f64, preferred: f64) -> Option<AxisSelection> {
        Some(AxisSelection {
            increment_range: Range { min, max },
            preferred_increment_rad: preferred,
        })
    }
    fn joint(theta: f64) -> SelectedJoint {
        SelectedJoint {
            joint_id: 72,
            local_rotation_basis: basis(theta),
            axes: [None, None, axis(-1., 1., 0.)],
            max_increment_rad: 0.35,
        }
    }
    fn fit(target: Range) -> MetricPolicy {
        MetricPolicy {
            target_range: target,
            hard_range: None,
            weight: 1.,
            role: MetricRole::Fit,
        }
    }
    fn observed(theta: f64, weights: [f64; 2], id: u64) -> EdgeObservation {
        EdgeObservation {
            edge_id: id,
            reference_length: norm(&edge(0., [0.; 3], weights)),
            world_edge: edge(theta, [0.; 3], weights),
            affected_offsets: vec![JointAffectedOffsets {
                joint_id: 72,
                endpoint_a: mul(PARENT, rotate_z(theta, A)).map(|v| weights[0] * v),
                endpoint_b: mul(PARENT, rotate_z(theta, B)).map(|v| weights[1] * v),
            }],
            policy: fit(Range { min: 0., max: 0. }),
        }
    }
    fn policy() -> RefinementPolicy {
        RefinementPolicy {
            damping: 0.05,
            max_global_increment_rad: 0.3,
            max_trials: 8,
            min_objective_improvement: 1e-12,
        }
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-8, "{a} != {b}");
    }
    fn constraint(min: f64, max: f64) -> ScalarObservation {
        ScalarObservation {
            constraint_id: 44,
            value: THETA,
            gradients: vec![JointScalarGradient {
                joint_id: 72,
                local_xyz: [0., 0., 1.],
            }],
            policy: MetricPolicy {
                hard_range: Some(Range { min, max }),
                weight: 0.2,
                ..fit(Range { min: 0., max: 0.3 })
            },
        }
    }
    #[test]
    fn actual_lbs_jacobian_matches_independent_central_difference_and_reduces_strain() {
        let weights = [0.8, 0.2];
        let e = observed(THETA, weights, 9);
        let mut j = joint(THETA);
        j.axes = [axis(-1., 1., 0.); 3];
        let l = linearize(
            std::slice::from_ref(&j),
            std::slice::from_ref(&e),
            &[],
            policy(),
        )
        .unwrap();
        let h = 1e-5;
        for i in 0..3 {
            let d = std::array::from_fn(|a| if a == i { h } else { 0. });
            let a = log_strain(edge(THETA, d, weights), e.reference_length).unwrap();
            let b = log_strain(edge(THETA, d.map(|x| -x), weights), e.reference_length).unwrap();
            near(l.jacobian[i], (a - b) / (2. * h));
        }
        j.axes = [None, None, axis(-1., 1., 0.)];
        let anchor = constraint(0., 1.5);
        let report = refine(&[j], &[e], &[anchor], policy(), |inc| {
            assert_eq!(inc[0].joint_id, 72);
            assert_eq!(inc[0].local_xyz_rad[0].to_bits(), 0_f64.to_bits());
            assert_eq!(inc[0].local_xyz_rad[1].to_bits(), 0_f64.to_bits());
            assert!(norm(&inc[0].local_xyz_rad) <= 0.3 + 1e-12);
            Ok(TrialMeasurements {
                edges: vec![TrialEdge {
                    edge_id: 9,
                    world_edge: edge(THETA, inc[0].local_xyz_rad, weights),
                }],
                constraints: vec![TrialScalar {
                    constraint_id: 44,
                    value: THETA + inc[0].local_xyz_rad[2],
                }],
            })
        })
        .unwrap();
        assert_eq!(report.stop, StopReason::Accepted);
        assert!(report.effective_dof > 0. && report.effective_dof <= 1.);
        assert_eq!(
            (report.selected_dof, report.fit_rows, report.active_rows),
            (1, 2, 2)
        );
        let p = report.accepted.unwrap();
        assert!(p.increments[0].local_xyz_rad[2] < 0.);
        assert!(p.objective_after.total < report.objective_before.total);
        assert!(p.objective_after.surface < report.objective_before.surface);
        assert!(p.objective_after.constraints < report.objective_before.constraints);
    }
    #[test]
    fn held_out_actual_edge_prevents_harm_even_when_fit_improves() {
        let w = [0.8, 0.2];
        let held = [0.3, 0.9];
        let fit_edge = observed(THETA, w, 9);
        let mut held_edge = observed(THETA, held, 10);
        held_edge.reference_length = norm(&held_edge.world_edge);
        held_edge.affected_offsets.clear();
        held_edge.policy.role = MetricRole::HeldOut {
            max_residual_increase: 0.,
        };
        let report = refine(
            &[joint(THETA)],
            &[fit_edge, held_edge],
            &[constraint(0., 1.5)],
            policy(),
            |inc| {
                Ok(TrialMeasurements {
                    edges: vec![
                        TrialEdge {
                            edge_id: 9,
                            world_edge: edge(THETA, inc[0].local_xyz_rad, w),
                        },
                        TrialEdge {
                            edge_id: 10,
                            world_edge: edge(THETA, inc[0].local_xyz_rad, held),
                        },
                    ],
                    constraints: vec![TrialScalar {
                        constraint_id: 44,
                        value: THETA + inc[0].local_xyz_rad[2],
                    }],
                })
            },
        )
        .unwrap();
        assert_eq!(report.stop, StopReason::TrialsExhausted);
        assert!(report.accepted.is_none());
        assert_eq!(report.rejections, vec![TrialRejection::HeldOutWorsened; 8]);
        assert_eq!(report.fit_rows, 2);
    }
    #[test]
    fn actual_hard_joint_range_causes_backtracking() {
        let w = [0.8, 0.2];
        let e = observed(THETA, w, 9);
        let report = refine(
            &[joint(THETA)],
            &[e],
            &[constraint(0.8, 1.2)],
            policy(),
            |inc| {
                Ok(TrialMeasurements {
                    edges: vec![TrialEdge {
                        edge_id: 9,
                        world_edge: edge(THETA, inc[0].local_xyz_rad, w),
                    }],
                    constraints: vec![TrialScalar {
                        constraint_id: 44,
                        value: THETA + inc[0].local_xyz_rad[2],
                    }],
                })
            },
        )
        .unwrap();
        assert!(report.rejections.contains(&TrialRejection::HardLimit));
        let accepted = report.accepted.unwrap();
        assert!(accepted.backtrack_scale < 1.);
        assert!(THETA + accepted.increments[0].local_xyz_rad[2] >= 0.8);
        assert!(accepted.objective_after.total < report.objective_before.total);
    }
    #[test]
    fn nonlinear_evaluator_bad_geometry_identity_and_refusal_never_accepted() {
        let w = [0.8, 0.2];
        let mut attempt = 0;
        let mut settings = policy();
        settings.max_trials = 6;
        let report = refine(
            &[joint(THETA)],
            &[observed(THETA, w, 9)],
            &[constraint(0., 1.5)],
            settings,
            |inc| {
                if inc[0].local_xyz_rad == [0.; 3] {
                    return Ok(TrialMeasurements {
                        edges: vec![TrialEdge {
                            edge_id: 9,
                            world_edge: edge(THETA, [0.; 3], w),
                        }],
                        constraints: vec![TrialScalar {
                            constraint_id: 44,
                            value: THETA,
                        }],
                    });
                }
                attempt += 1;
                let (id, world_edge) = match attempt {
                    1 => (999, edge(THETA, inc[0].local_xyz_rad, w)),
                    2 => (9, [0.; 3]),
                    3 => (9, [f64::NAN, 0., 0.]),
                    4 => return Err(EvaluatorRefusal::InvalidPose),
                    5 => return Err(EvaluatorRefusal::Unverifiable),
                    _ => return Err(EvaluatorRefusal::CollisionOrHardLimit),
                };
                Ok(TrialMeasurements {
                    edges: vec![TrialEdge {
                        edge_id: id,
                        world_edge,
                    }],
                    constraints: vec![TrialScalar {
                        constraint_id: 44,
                        value: THETA,
                    }],
                })
            },
        )
        .unwrap();
        assert!(report.accepted.is_none());
        assert_eq!(
            report.rejections,
            vec![
                TrialRejection::WrongMetricIdentity,
                TrialRejection::CollapsedEdge,
                TrialRejection::InvalidMeasurement,
                TrialRejection::Evaluator(EvaluatorRefusal::InvalidPose),
                TrialRejection::Evaluator(EvaluatorRefusal::Unverifiable),
                TrialRejection::Evaluator(EvaluatorRefusal::CollisionOrHardLimit)
            ]
        );
    }
    #[test]
    fn preferred_motion_cannot_worsen_surface_to_reduce_prior_energy() {
        let w = [0.8, 0.2];
        let mut j = joint(0.);
        j.axes = [None, None, axis(-1., 1., 0.6)];
        let mut settings = policy();
        settings.damping = 1.;
        settings.max_trials = 3;
        let report = refine(&[j], &[observed(0., w, 9)], &[], settings, |inc| {
            Ok(TrialMeasurements {
                edges: vec![TrialEdge {
                    edge_id: 9,
                    world_edge: edge(0., inc[0].local_xyz_rad, w),
                }],
                constraints: vec![],
            })
        })
        .unwrap();
        assert!(report.accepted.is_none());
        assert_eq!(
            report.rejections,
            vec![TrialRejection::SurfaceObjectiveWorsened; 3]
        );
    }
    #[test]
    fn box_and_global_trust_region_limit_selected_axis_only() {
        let w = [0.8, 0.2];
        let mut j = joint(THETA);
        j.axes = [None, None, axis(-0.02, 0.01, 0.)];
        let mut settings = policy();
        settings.max_global_increment_rad = 0.015;
        let report = refine(
            &[j],
            &[observed(THETA, w, 9)],
            &[constraint(0., 1.5)],
            settings,
            |inc| {
                let [x, y, z] = inc[0].local_xyz_rad;
                assert_eq!(x.to_bits(), 0_f64.to_bits());
                assert_eq!(y.to_bits(), 0_f64.to_bits());
                assert!((-0.015 - 1e-15..=0.01).contains(&z));
                Ok(TrialMeasurements {
                    edges: vec![TrialEdge {
                        edge_id: 9,
                        world_edge: edge(THETA, inc[0].local_xyz_rad, w),
                    }],
                    constraints: vec![TrialScalar {
                        constraint_id: 44,
                        value: THETA + z,
                    }],
                })
            },
        )
        .unwrap();
        near(
            report.accepted.unwrap().increments[0].local_xyz_rad[2],
            -0.015,
        );
    }
    #[test]
    fn singular_collapsed_nonfinite_and_hard_baseline_refuse_before_callback() {
        let w = [0.8, 0.2];
        let mut j = joint(THETA);
        j.local_rotation_basis = [[0.; 3]; 3];
        let err = refine(&[j], &[observed(THETA, w, 9)], &[], policy(), |_| {
            panic!("called")
        })
        .unwrap_err();
        assert_eq!(err, RefinementError::SingularBasis);
        let mut collapsed = observed(THETA, w, 9);
        collapsed.world_edge = [0.; 3];
        assert_eq!(
            refine(&[joint(THETA)], &[collapsed], &[], policy(), |_| panic!(
                "called"
            ))
            .unwrap_err(),
            RefinementError::CollapsedEdge
        );
        assert_eq!(
            refine(
                &[joint(THETA)],
                &[observed(THETA, w, 9)],
                &[constraint(0., 0.5)],
                policy(),
                |_| panic!("called")
            )
            .unwrap_err(),
            RefinementError::BaselineHardLimit
        );
        let mut bad = observed(THETA, w, 9);
        bad.world_edge[0] = f64::INFINITY;
        assert_eq!(
            refine(&[joint(THETA)], &[bad], &[], policy(), |_| panic!("called")).unwrap_err(),
            RefinementError::InvalidObservation
        );
    }
    #[test]
    fn observed_soft_interval_has_no_implicit_lock_or_fake_edf() {
        let mut e = observed(THETA, [0.8, 0.2], 9);
        e.policy.target_range = Range { min: -2., max: 2. };
        let report = refine(&[joint(THETA)], &[e], &[], policy(), |_| {
            panic!("no candidate")
        })
        .unwrap();
        assert_eq!(report.stop, StopReason::NoDirection);
        assert_eq!(report.effective_dof, 0.);
        assert_eq!(report.active_rows, 0);
        assert!(report.accepted.is_none());
    }
    #[test]
    fn coupled_parent_child_lbs_uses_all_descendant_influences_and_actual_trials() {
        let root_angle = 0.7;
        let child_angle = -0.5;
        let child_rest = [0.8, 0.2, 0.1];
        let weights_a = [0.2, 0.65, 0.15];
        let weights_b = [0.55, 0.15, 0.3];
        let add = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|i| a[i] + b[i]);
        // Independent hierarchy and inverse-bind LBS for root, child and
        // unaffected static influence. Child is rotated in its local frame
        // about the rest child pivot; the root moves all descendant points.
        let transformed = |p: [f64; 3], theta: f64, beta: f64, rd: [f64; 3], cd: [f64; 3]| {
            let root_world = |v| mul(PARENT, rotate_z(theta, rotate(rd, v)));
            let child_world = root_world(add(
                child_rest,
                rotate([beta, 0., 0.], rotate(cd, sub(p, child_rest))),
            ));
            [root_world(p), child_world, mul(PARENT, p)]
        };
        let blended = |p, w: [f64; 3], theta, beta, rd, cd| {
            let positions = transformed(p, theta, beta, rd, cd);
            std::array::from_fn(|i| (0..3).map(|j| w[j] * positions[j][i]).sum())
        };
        let actual_edge = |theta, beta, rd, cd| {
            sub(
                blended(A, weights_a, theta, beta, rd, cd),
                blended(B, weights_b, theta, beta, rd, cd),
            )
        };
        let current = actual_edge(root_angle, child_angle, [0.; 3], [0.; 3]);
        let rest = norm(&actual_edge(0., 0., [0.; 3], [0.; 3]));
        let child_pivot = mul(PARENT, rotate_z(root_angle, child_rest));
        let offsets = |p, w: [f64; 3]| {
            let points = transformed(p, root_angle, child_angle, [0.; 3], [0.; 3]);
            let root = std::array::from_fn(|i| w[0] * points[0][i] + w[1] * points[1][i]);
            let child = sub(points[1], child_pivot).map(|x| w[1] * x);
            [root, child]
        };
        let off_a = offsets(A, weights_a);
        let off_b = offsets(B, weights_b);
        let child_basis_cols: [[f64; 3]; 3] = std::array::from_fn(|i| {
            mul(
                PARENT,
                rotate_z(
                    root_angle,
                    rotate(
                        [child_angle, 0., 0.],
                        std::array::from_fn(|j| if i == j { 1. } else { 0. }),
                    ),
                ),
            )
        });
        let child_basis = std::array::from_fn(|i| std::array::from_fn(|j| child_basis_cols[j][i]));
        let selected = [
            SelectedJoint {
                joint_id: 72,
                local_rotation_basis: basis(root_angle),
                axes: [axis(-1., 1., 0.); 3],
                max_increment_rad: 0.2,
            },
            SelectedJoint {
                joint_id: 99,
                local_rotation_basis: child_basis,
                axes: [axis(-1., 1., 0.); 3],
                max_increment_rad: 0.2,
            },
        ];
        let observation = EdgeObservation {
            edge_id: 123,
            reference_length: rest,
            world_edge: current,
            affected_offsets: [72, 99]
                .iter()
                .enumerate()
                .map(|(i, &joint_id)| JointAffectedOffsets {
                    joint_id,
                    endpoint_a: off_a[i],
                    endpoint_b: off_b[i],
                })
                .collect(),
            policy: fit(Range { min: 0., max: 0. }),
        };
        let l = linearize(&selected, std::slice::from_ref(&observation), &[], policy()).unwrap();
        let h = 1e-5;
        for joint in 0..2 {
            for axis_index in 0..3 {
                let d = std::array::from_fn(|i| if i == axis_index { h } else { 0. });
                let zero = [0.; 3];
                let plus = if joint == 0 {
                    actual_edge(root_angle, child_angle, d, zero)
                } else {
                    actual_edge(root_angle, child_angle, zero, d)
                };
                let minus = if joint == 0 {
                    actual_edge(root_angle, child_angle, d.map(|x| -x), zero)
                } else {
                    actual_edge(root_angle, child_angle, zero, d.map(|x| -x))
                };
                near(
                    l.jacobian[joint * 3 + axis_index],
                    (log_strain(plus, rest).unwrap() - log_strain(minus, rest).unwrap()) / (2. * h),
                );
            }
        }
        let r = refine(&selected, &[observation], &[], policy(), |inc| {
            assert_eq!(inc.iter().map(|x| x.joint_id).collect::<Vec<_>>(), [72, 99]);
            assert!(inc.iter().all(|x| norm(&x.local_xyz_rad) <= 0.2 + 1e-15));
            Ok(TrialMeasurements {
                edges: vec![TrialEdge {
                    edge_id: 123,
                    world_edge: actual_edge(
                        root_angle,
                        child_angle,
                        inc[0].local_xyz_rad,
                        inc[1].local_xyz_rad,
                    ),
                }],
                constraints: vec![],
            })
        })
        .unwrap();
        let accepted = r.accepted.unwrap();
        assert_eq!(r.selected_dof, 6);
        assert!(r.effective_dof > 0. && r.effective_dof <= 1.);
        assert!(accepted.objective_after.surface < r.objective_before.surface);
        println!("Coupled parent/child: selected DOF {}, local EDF {:.9}, actual surface {:.12} -> {:.12}, total {:.12} -> {:.12}",
            r.selected_dof,r.effective_dof,r.objective_before.surface,accepted.objective_after.surface,r.objective_before.total,accepted.objective_after.total);
    }
    #[test]
    fn zero_increment_evaluator_witness_rejects_stale_geometry_before_trial() {
        let w = [0.8, 0.2];
        let e = observed(THETA, w, 9);
        let mut calls = 0;
        let err = refine(
            &[joint(THETA)],
            &[e],
            &[constraint(0., 1.5)],
            policy(),
            |inc| {
                calls += 1;
                assert_eq!(inc[0].local_xyz_rad, [0.; 3]);
                Ok(TrialMeasurements {
                    edges: vec![TrialEdge {
                        edge_id: 9,
                        world_edge: edge(THETA, [0.; 3], w).map(|v| v * 1.001),
                    }],
                    constraints: vec![TrialScalar {
                        constraint_id: 44,
                        value: THETA,
                    }],
                })
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(err, RefinementError::BaselineMismatch);
    }
}
