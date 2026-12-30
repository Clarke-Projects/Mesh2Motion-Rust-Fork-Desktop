//! Read-only detached component candidate orchestration, not automatic rigging.
//! Exact source row/corner/face identities, instance and aligned metre space
//! are retained. The largest surface is only a possible distance support,
//! never a body label, donor, attachment, root orientation or skin policy.
use crate::{
    auto_rig_centerline::{CandidateError, Refusal},
    auto_rig_lamina::{review_detached_lamina, LaminaError, LaminaPolicy, LaminaReview},
    component_inventory::{
        inventory, inventory_primitive, InventoryError, PrimitiveInventory, SourceComponent,
        SurfaceTopology, TopologyCounts,
    },
    spherical_rotor_review::{self, ComponentReview as SphereReview, Policy as SpherePolicy},
    Affine64, NodeId, Primitive, PrimitiveId, ValidatedScene,
};
use std::collections::BTreeMap;

const MAX_TOTAL_PAIR_CHECKS: usize = 256_000_000;
const MAX_TOTAL_BVH_NODE_VISITS: usize = 512_000_000;
const MAX_TOTAL_FACE_VISITS: usize = 32_000_000;
const MAX_VERIFIER_CALLS: usize = 64;
const MAX_ADDITIONAL_RESOLUTIONS: usize = 3;
const MAX_STATION_COUNT: usize = 32;
#[derive(Clone, Debug, PartialEq)]
pub struct StationResolution {
    /// Explicit ascending normalized levels, including 0 and 1.
    /// Each refinement contains every previous level exactly.
    pub stations: Vec<f64>,
    pub station_band_half_width: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct StationResolutionAttempt {
    pub resolution: StationResolution,
    pub result: Result<LaminaReview, LaminaError>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SupportChoice {
    /// Surface area in aligned metres, not point count or semantic inference.
    /// No implicit choice if the largest is open/ambiguous/incomplete, or
    /// if its area is not sufficiently separated from the runner-up.
    UniqueLargestClosed { min_area_ratio: f64 },
    /// Explicit source component identifier. An open/nonmanifold surface
    /// may be chosen for proximity ONLY if its individual faces are valid.
    ExplicitComponent { identifier: u32 },
}
#[derive(Clone, Debug)]
pub struct ReviewPolicy {
    pub support: SupportChoice,
    pub sphere: SpherePolicy,
    pub lamina: LaminaPolicy,
    /// Optional, bounded additional resolutions. Root proximity, metric
    /// tolerance, opposed coverage and all non-station settings remain
    /// exactly unchanged. Empty list preserves single-resolution behavior.
    pub additional_station_resolutions: Vec<StationResolution>,
    pub max_total_pair_checks: usize,
    pub max_total_bvh_node_visits: usize,
    /// Counts planned full source-triangle scans for lamina and its
    /// independent per-scale admission. Not a wall-clock promise.
    pub max_total_face_visits: usize,
    /// Separately bounds calls to the existing independently bounded
    /// topology, pair-separation and line-crossing verifier.
    pub max_verifier_calls: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewError {
    Policy,
    Inventory(InventoryError),
    Sphere(spherical_rotor_review::Error),
    InconsistentInventory,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupportRefusal {
    NoDetachedAlternative,
    AmbiguousLargestArea,
    LargestNotClosedOrIncomplete {
        identifier: u32,
        kind: SurfaceTopology,
    },
    UnknownExplicitComponent {
        identifier: u32,
    },
    InvalidSupportFaces {
        identifier: u32,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct SupportSuggestion {
    pub identifier: u32,
    pub source_triangles: usize,
    pub area_m2: f64,
    pub topology: TopologyCounts,
    pub usable_for_explicit_proximity: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ProximitySupport {
    pub identifier: u32,
    pub source_triangles: Vec<u32>,
    pub area_m2: f64,
    pub topology: TopologyCounts,
    pub choice: SupportChoice,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkReservation {
    pub pair_checks: usize,
    pub bvh_node_visits: usize,
    pub source_face_visits: usize,
    pub verifier_calls: usize,
}
impl WorkReservation {
    fn checked_mul(self, n: usize) -> Option<Self> {
        Some(Self {
            pair_checks: self.pair_checks.checked_mul(n)?,
            bvh_node_visits: self.bvh_node_visits.checked_mul(n)?,
            source_face_visits: self.source_face_visits.checked_mul(n)?,
            verifier_calls: self.verifier_calls.checked_mul(n)?,
        })
    }
    fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            pair_checks: self.pair_checks.checked_add(other.pair_checks)?,
            bvh_node_visits: self.bvh_node_visits.checked_add(other.bvh_node_visits)?,
            source_face_visits: self
                .source_face_visits
                .checked_add(other.source_face_visits)?,
            verifier_calls: self.verifier_calls.checked_add(other.verifier_calls)?,
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum PathOutcome {
    ProximitySupportOnly,
    SphereReviewOnly,
    OpenTopology,
    AmbiguousTopology,
    IncompleteExactMembership,
    NoProximitySupport(SupportRefusal),
    PerComponentBudget,
    AggregateBudget,
    LaminaRefused(LaminaError),
    /// Keep each scale's stations, exact source representatives and typed
    /// verifier result, even if a different scale was refused. Only
    /// qualified_paths on the underlying report authorizes review paths.
    LaminaMeasured {
        report: LaminaReview,
        all_scales_qualified: Result<(), LaminaError>,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentReview {
    pub source: SourceComponent,
    pub area_m2: f64,
    pub sphere: SphereReview,
    pub path: PathOutcome,
    /// Every attempted resolution in the original order, including all
    /// per-scale verifier refusals. Unattempted finer levels are not results.
    pub resolution_attempts: Vec<StationResolutionAttempt>,
    pub reserved_work: WorkReservation,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PrimitiveReview {
    pub geometry_to_world: Affine64,
    pub support: Result<ProximitySupport, SupportRefusal>,
    /// Descending aligned surface area. These are suggestions only, even
    /// when the largest source has nonmanifold edges or duplicate faces.
    pub support_suggestions: Vec<SupportSuggestion>,
    pub components: Vec<ComponentReview>,
    pub unreferenced_source_points: Vec<u32>,
    pub unreferenced_source_corners: Vec<u32>,
    /// Reserved upper bound, not a claim that every loop executed.
    pub work: WorkReservation,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SceneReview {
    pub instance: NodeId,
    pub primitive: PrimitiveId,
    pub source_sha256: Option<[u8; 32]>,
    pub review: PrimitiveReview,
}
fn area(c: &SourceComponent) -> f64 {
    let mut twice = c
        .faces
        .iter()
        .map(|f| {
            let [a, b, d] = f.aligned_indices.map(|i| c.aligned_points[i].world_m);
            let x: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
            let y: [f64; 3] = std::array::from_fn(|i| d[i] - a[i]);
            let v = [
                x[1] * y[2] - x[2] * y[1],
                x[2] * y[0] - x[0] * y[2],
                x[0] * y[1] - x[1] * y[0],
            ];
            v[0].hypot(v[1]).hypot(v[2])
        })
        .collect::<Vec<_>>();
    // Stable reduction under source triangle permutation.
    twice.sort_by(f64::total_cmp);
    0.5 * twice.into_iter().sum::<f64>()
}
fn choose_support(
    components: &[SourceComponent],
    areas: &[f64],
    choice: SupportChoice,
) -> Result<ProximitySupport, SupportRefusal> {
    if components.len() < 2 {
        return Err(SupportRefusal::NoDetachedAlternative);
    }
    let i = match choice {
        SupportChoice::UniqueLargestClosed { min_area_ratio } => {
            let mut rows = (0..areas.len()).collect::<Vec<_>>();
            rows.sort_by(|&a, &b| areas[b].total_cmp(&areas[a]));
            if !areas[rows[0]].is_finite()
                || !areas[rows[1]].is_finite()
                || areas[rows[0]] <= 0.
                || areas[rows[0]] <= min_area_ratio * areas[rows[1]]
            {
                return Err(SupportRefusal::AmbiguousLargestArea);
            }
            let i = rows[0];
            let c = &components[i];
            if c.detached_candidate().is_none() {
                return Err(SupportRefusal::LargestNotClosedOrIncomplete {
                    identifier: c.identifier,
                    kind: c.topology.kind,
                });
            }
            i
        }
        SupportChoice::ExplicitComponent { identifier } => components
            .iter()
            .position(|c| c.identifier == identifier)
            .ok_or(SupportRefusal::UnknownExplicitComponent { identifier })?,
    };
    let c = &components[i];
    // Duplicate valid triangles do not change minimum unsigned distance.
    // Preserve all source face IDs and topology findings in this receipt;
    // an explicit proximity surface is not a valid solid-volume claim.
    if c.faces.is_empty()
        || c.topology.degenerate_faces != 0
        || !areas[i].is_finite()
        || areas[i] <= 0.
    {
        return Err(SupportRefusal::InvalidSupportFaces {
            identifier: c.identifier,
        });
    }
    Ok(ProximitySupport {
        identifier: c.identifier,
        source_triangles: c.source_triangles.clone(),
        area_m2: areas[i],
        topology: c.topology.clone(),
        choice,
    })
}
fn base_resolution(p: &ReviewPolicy) -> StationResolution {
    StationResolution {
        stations: p.lamina.stations.clone(),
        station_band_half_width: p.lamina.station_band_half_width,
    }
}
fn valid_resolution(r: &StationResolution) -> bool {
    (2..=MAX_STATION_COUNT).contains(&r.stations.len())
        && r.stations.first() == Some(&0.)
        && r.stations.last() == Some(&1.)
        && r.stations.iter().all(|v| v.is_finite())
        && r.stations.windows(2).all(|p| p[0] < p[1])
        && r.station_band_half_width.is_finite()
        && r.station_band_half_width > 0.
        && r.station_band_half_width <= 0.5
}
fn valid_resolution_plan(p: &ReviewPolicy) -> bool {
    if p.additional_station_resolutions.len() > MAX_ADDITIONAL_RESOLUTIONS {
        return false;
    }
    let base = base_resolution(p);
    if !valid_resolution(&base) {
        return false;
    }
    let mut previous = &base;
    for next in &p.additional_station_resolutions {
        if !valid_resolution(next)
            || next.stations.len() <= previous.stations.len()
            || next.station_band_half_width > previous.station_band_half_width
            || previous.stations.iter().any(|v| !next.stations.contains(v))
        {
            return false;
        }
        previous = next;
    }
    true
}
/// Refine only a measured, geometrically refused path. A malformed policy,
/// ambiguous root, unresolved manifold/seam, no support, or any exceeded
/// resource budget is not repaired by adding stations.
fn resolution_can_refine(report: &LaminaReview) -> bool {
    let mut geometric_refusal = false;
    for scale in &report.scales {
        if let Err(e) = &scale.verification {
            match e {
                CandidateError::Center { reason, .. } | CandidateError::Segment { reason, .. }
                    if matches!(
                        reason,
                        Refusal::SeedOutside
                            | Refusal::SegmentOutside
                            | Refusal::TangentOrAmbiguousCrossing
                            | Refusal::MissingSurface
                    ) =>
                {
                    geometric_refusal = true;
                }
                _ => return false,
            }
        }
    }
    geometric_refusal
}
fn valid(p: &ReviewPolicy) -> bool {
    let support = match p.support {
        SupportChoice::UniqueLargestClosed { min_area_ratio } => {
            min_area_ratio.is_finite() && min_area_ratio > 1.
        }
        SupportChoice::ExplicitComponent { .. } => true,
    };
    support
        && valid_resolution_plan(p)
        && (1..=MAX_TOTAL_PAIR_CHECKS).contains(&p.max_total_pair_checks)
        && (1..=MAX_TOTAL_BVH_NODE_VISITS).contains(&p.max_total_bvh_node_visits)
        && (1..=MAX_TOTAL_FACE_VISITS).contains(&p.max_total_face_visits)
        && (1..=MAX_VERIFIER_CALLS).contains(&p.max_verifier_calls)
}
fn work(
    c: &SourceComponent,
    support: &ProximitySupport,
    source_faces: usize,
    p: &ReviewPolicy,
) -> Option<WorkReservation> {
    let f = c.faces.len();
    let s = support.source_triangles.len();
    let v = c.aligned_points.len();
    // Exact BVH traverses each node and each leaf item at most once per
    // query. Unlike the prior exhaustive diagnostic, pair callback visits
    // include skipped self-ray entries. A binary tree with n leaves has
    // at most 2n−1 nodes, even when individual leaves hold several faces.
    let pair_checks = f.checked_mul(f)?.checked_add(v.checked_mul(s)?)?;
    let bvh_node_visits = f
        .checked_mul(f.checked_mul(2)?.checked_sub(1)?)?
        .checked_add(v.checked_mul(s.checked_mul(2)?.checked_sub(1)?)?)?;
    let verifier_calls = p.lamina.root_proximity_scales.len();
    Some(WorkReservation {
        pair_checks,
        bvh_node_visits,
        source_face_visits: source_faces.checked_mul(verifier_calls.checked_add(1)?)?,
        verifier_calls,
    })
}
fn within(w: WorkReservation, p: &ReviewPolicy) -> bool {
    w.pair_checks <= p.max_total_pair_checks
        && w.bvh_node_visits <= p.max_total_bvh_node_visits
        && w.source_face_visits <= p.max_total_face_visits
        && w.verifier_calls <= p.max_verifier_calls
}
fn from_inventory(
    p: &Primitive,
    inv: PrimitiveInventory,
    policy: &ReviewPolicy,
) -> Result<PrimitiveReview, ReviewError> {
    if !valid(policy) {
        return Err(ReviewError::Policy);
    }
    let world = inv.geometry_to_world;
    let spheres = spherical_rotor_review::review_primitive(p, world, policy.sphere)
        .map_err(ReviewError::Sphere)?;
    let mut spheres = spheres
        .into_iter()
        .map(|s| {
            let key = s
                .source_points
                .iter()
                .copied()
                .min()
                .ok_or(ReviewError::InconsistentInventory)?;
            Ok((key, s))
        })
        .collect::<Result<BTreeMap<_, _>, ReviewError>>()?;
    if spheres.len() != inv.components.len() {
        return Err(ReviewError::InconsistentInventory);
    }
    let areas = inv.components.iter().map(area).collect::<Vec<_>>();
    let support = choose_support(&inv.components, &areas, policy.support);
    let mut support_suggestions = inv
        .components
        .iter()
        .zip(&areas)
        .map(|(c, &area_m2)| SupportSuggestion {
            identifier: c.identifier,
            source_triangles: c.source_triangles.len(),
            area_m2,
            topology: c.topology.clone(),
            usable_for_explicit_proximity: !c.faces.is_empty()
                && c.topology.degenerate_faces == 0
                && area_m2.is_finite()
                && area_m2 > 0.,
        })
        .collect::<Vec<_>>();
    support_suggestions.sort_by(|a, b| {
        b.area_m2
            .total_cmp(&a.area_m2)
            .then(a.identifier.cmp(&b.identifier))
    });
    let aligned = inv.aligned_geometry();
    let mut result = Vec::new();
    let mut aggregate = Some(WorkReservation::default());
    // Preflight every eligible dispatch before ANY lamina call. If the
    // total budget is insufficient, refuse the entire eligible batch
    // instead of choosing a row-order-dependent partial candidate set.
    for (source, area_m2) in inv.components.into_iter().zip(areas) {
        let sphere = spheres
            .remove(&source.identifier)
            .ok_or(ReviewError::InconsistentInventory)?;
        if sphere.source_points != source.source_points
            || sphere.source_triangles != source.source_triangles
        {
            return Err(ReviewError::InconsistentInventory);
        }
        let mut reserved_work = WorkReservation::default();
        let path = if support
            .as_ref()
            .is_ok_and(|s| s.identifier == source.identifier)
        {
            PathOutcome::ProximitySupportOnly
        } else if sphere.sphere.is_some() && sphere.refusal.is_none() {
            PathOutcome::SphereReviewOnly
        } else if source.topology.kind == SurfaceTopology::OpenOrientedManifold {
            PathOutcome::OpenTopology
        } else if source.topology.kind != SurfaceTopology::ClosedOrientedManifold {
            PathOutcome::AmbiguousTopology
        } else if source.detached_candidate().is_none() {
            PathOutcome::IncompleteExactMembership
        } else if let Ok(s) = &support {
            match work(&source, s, aligned.triangles.len(), policy) {
                Some(round) if round.pair_checks <= policy.lamina.max_pair_checks => {
                    // Reserve *all* allowed rounds even when the first
                    // qualifies or returns a terminal refusal.
                    if let Some(w) =
                        round.checked_mul(1 + policy.additional_station_resolutions.len())
                    {
                        reserved_work = w;
                        aggregate = aggregate.and_then(|total| total.checked_add(w));
                        // Temporary preflight sentinel.
                        PathOutcome::AggregateBudget
                    } else {
                        PathOutcome::PerComponentBudget
                    }
                }
                _ => PathOutcome::PerComponentBudget,
            }
        } else {
            PathOutcome::NoProximitySupport(support.as_ref().unwrap_err().clone())
        };
        result.push(ComponentReview {
            source,
            area_m2,
            sphere,
            path,
            resolution_attempts: vec![],
            reserved_work,
        });
    }
    let mut charged = WorkReservation::default();
    if let Some(total) = aggregate.filter(|w| within(*w, policy)) {
        charged = total;
        if let Ok(s) = &support {
            for c in &mut result {
                if c.path != PathOutcome::AggregateBudget {
                    continue;
                }
                let component = c
                    .source
                    .detached_candidate()
                    .ok_or(ReviewError::InconsistentInventory)?;
                let round = work(&c.source, s, aligned.triangles.len(), policy)
                    .ok_or(ReviewError::InconsistentInventory)?;
                let resolutions = std::iter::once(base_resolution(policy))
                    .chain(policy.additional_station_resolutions.iter().cloned());
                for resolution in resolutions {
                    // Same exact primitive, explicit support and reviewed
                    // non-station settings. Recompute bounded diagnostics
                    // per round; no hidden threshold or tolerance tuning.
                    let mut local = policy.lamina.clone();
                    local.stations = resolution.stations.clone();
                    local.station_band_half_width = resolution.station_band_half_width;
                    let result =
                        review_detached_lamina(&aligned, &component, &s.source_triangles, &local);
                    let retry = match &result {
                        Ok(report) => {
                            if report.pair_checks > round.pair_checks
                                || report.bvh_node_visits > round.bvh_node_visits
                                || report.scales.len() > round.verifier_calls
                            {
                                return Err(ReviewError::InconsistentInventory);
                            }
                            let all_scales_qualified = report.qualified_paths().map(|_| ());
                            c.path = PathOutcome::LaminaMeasured {
                                report: report.clone(),
                                all_scales_qualified,
                            };
                            resolution_can_refine(report)
                        }
                        Err(e) => {
                            c.path = PathOutcome::LaminaRefused(e.clone());
                            false
                        }
                    };
                    c.resolution_attempts
                        .push(StationResolutionAttempt { resolution, result });
                    // First all-scale admission wins; non-path error stops.
                    if !retry {
                        break;
                    }
                }
            }
        }
    }
    Ok(PrimitiveReview {
        geometry_to_world: world,
        support,
        support_suggestions,
        components: result,
        unreferenced_source_points: inv.unreferenced_source_points,
        unreferenced_source_corners: inv.unreferenced_source_corners,
        work: charged,
    })
}
/// Explicit instance-scoped read-only review of one validated primitive.
pub fn review(
    scene: &ValidatedScene,
    instance: NodeId,
    primitive: PrimitiveId,
    policy: &ReviewPolicy,
) -> Result<SceneReview, ReviewError> {
    let inv = inventory(scene, instance, primitive).map_err(ReviewError::Inventory)?;
    let p = &scene.scene().primitives[primitive.index()];
    Ok(SceneReview {
        instance,
        primitive,
        source_sha256: inv.source_sha256,
        review: from_inventory(p, inv.inventory, policy)?,
    })
}
/// Pure source helper. The host must authenticate source, transform and
/// original row identities before interpreting any returned candidate.
pub fn review_primitive(
    p: &Primitive,
    world: Affine64,
    policy: &ReviewPolicy,
) -> Result<PrimitiveReview, ReviewError> {
    let inv = inventory_primitive(p, world).map_err(ReviewError::Inventory)?;
    from_inventory(p, inv, policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> ReviewPolicy {
        ReviewPolicy {
            support: SupportChoice::UniqueLargestClosed {
                min_area_ratio: 1.05,
            },
            sphere: SpherePolicy::default(),
            lamina: LaminaPolicy {
                topology_tolerance_m: 1e-6,
                ray_offset_m: 1e-6,
                maximum_opposed_distance_m: 1.,
                minimum_opposed_normal_cos: 0.5,
                minimum_opposed_coverage: 0.8,
                root_proximity_scales: vec![0.25, 0.5, 1.],
                stations: vec![0., 0.25, 0.5, 0.75, 1.],
                station_band_half_width: 0.125,
                max_root_tip_drift_fraction: 0.05,
                max_pair_checks: 64_000_000,
            },
            additional_station_resolutions: vec![],
            max_total_pair_checks: 64_000_000,
            max_total_bvh_node_visits: 128_000_000,
            max_total_face_visits: 10_000_000,
            max_verifier_calls: 32,
        }
    }
    fn boxes() -> Primitive {
        let mut positions = vec![];
        let mut triangles = vec![];
        let base = [
            [-1., -1., -1.],
            [1., -1., -1.],
            [1., 1., -1.],
            [-1., 1., -1.],
            [-1., -1., 1.],
            [1., -1., 1.],
            [1., 1., 1.],
            [-1., 1., 1.],
        ];
        let faces = [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [3, 7, 6],
            [3, 6, 2],
            [0, 4, 7],
            [0, 7, 3],
            [1, 2, 6],
            [1, 6, 5],
        ];
        for (center, scale) in [(0., 1.), (4., 0.5)] {
            let offset = positions.len() as u32;
            positions.extend(base.map(|[x, y, z]| [x * scale + center, y * scale, z * scale]));
            triangles.extend(faces.map(|f| f.map(|i| i + offset)));
        }
        Primitive {
            corner_to_position: (0..positions.len() as u32).collect(),
            positions,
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
    fn exact_support_is_not_semantic_and_equal_area_refuses() {
        let mut source = boxes();
        let inv = inventory_primitive(&source, Affine64::IDENTITY).unwrap();
        let areas = inv.components.iter().map(area).collect::<Vec<_>>();
        let s = choose_support(&inv.components, &areas, policy().support).unwrap();
        assert_eq!(s.identifier, 0);
        // Equal-area ranking must not choose arbitrary source row zero.
        assert_eq!(
            choose_support(&inv.components, &[1., 1.], policy().support),
            Err(SupportRefusal::AmbiguousLargestArea)
        );
        source.triangles.remove(0);
        let inv = inventory_primitive(&source, Affine64::IDENTITY).unwrap();
        let areas = inv.components.iter().map(area).collect::<Vec<_>>();
        assert!(matches!(
            choose_support(&inv.components, &areas, policy().support),
            Err(SupportRefusal::LargestNotClosedOrIncomplete { .. })
        ));
        let reviewed = choose_support(
            &inv.components,
            &areas,
            SupportChoice::ExplicitComponent { identifier: 0 },
        )
        .unwrap();
        assert_eq!(
            reviewed.topology.kind,
            SurfaceTopology::OpenOrientedManifold
        );
    }
    #[test]
    fn refinement_plan_must_preserve_levels_and_reserve_all_rounds() {
        let mut p = policy();
        p.additional_station_resolutions = vec![
            StationResolution {
                stations: (0..=8).map(|i| i as f64 / 8.).collect(),
                station_band_half_width: 0.0625,
            },
            StationResolution {
                stations: (0..=16).map(|i| i as f64 / 16.).collect(),
                station_band_half_width: 0.03125,
            },
        ];
        assert!(valid(&p));
        let one = WorkReservation {
            pair_checks: 20,
            bvh_node_visits: 40,
            source_face_visits: 100,
            verifier_calls: 3,
        };
        let all = one
            .checked_mul(1 + p.additional_station_resolutions.len())
            .unwrap();
        assert_eq!(
            all,
            WorkReservation {
                pair_checks: 60,
                bvh_node_visits: 120,
                source_face_visits: 300,
                verifier_calls: 9
            }
        );
        p.max_verifier_calls = 8;
        assert!(!within(all, &p));
        p.additional_station_resolutions[1].stations[8] = 0.501;
        assert!(!valid(&p));
    }
    #[test]
    fn aggregate_bound_is_distinct_from_pair_count_and_overflow() {
        let mut p = policy();
        p.max_verifier_calls = 1;
        let w = WorkReservation {
            pair_checks: 10,
            bvh_node_visits: 20,
            source_face_visits: 100,
            verifier_calls: 2,
        };
        assert!(!within(w, &p));
        assert!(w
            .checked_add(WorkReservation {
                pair_checks: usize::MAX,
                ..Default::default()
            })
            .is_none());
    }
}
