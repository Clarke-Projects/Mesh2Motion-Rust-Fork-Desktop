//! Worker-owned candidate-review orchestration for native Create BranchHost.
//! Initial cheap inventory, explicit proximity support, complete strict
//! lamina review, sealed source provenance and existing Preview transition.
//! No automatic donor, anatomical classification, fade or Apply.
use super::super::candidate_ui::{
    DonorRow, PathRow, PreviewSelection, ReviewModel, SupportRow, SupportSelection,
};
use super::{conflict, domain, BranchHost, Failure, Phase};
use crate::{
    import_scene::SourceScene,
    rigging::{
        candidate_review::{
            self as bridge, CandidateError, GeometryCandidate, GeometryCandidateInput, PathFrame,
            ReviewContext, ReviewedDonor, ReviewedSelection,
        },
        BranchComponentIntent, BranchScope, RiggingDraft,
    },
};
use m2m_document::{
    managed_upload_policy::valid_lower_digest,
    rigging_branch_wire::{Action, Point},
};
use m2m_scene::{
    auto_rig_lamina::LaminaPolicy,
    auto_rig_review::{
        self, PathOutcome, PrimitiveReview, ReviewPolicy, StationResolution, SupportChoice,
    },
    component_inventory::{inventory, SourceComponent},
    spherical_rotor_review::Policy as SpherePolicy,
    Affine64, NodeId, PrimitiveId,
};
use m2m_skin_core::attachment_donor::ReviewPolicy as DonorPolicy;
use mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode as E;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_PATH_COMPONENTS: usize = 16;
const MAX_DONOR_SCALE_PASSES: usize = 3;
#[derive(Clone)]
pub(crate) struct CandidateFormState {
    model: ReviewModel,
    instance: NodeId,
    primitive: PrimitiveId,
    // Preserve full typed geometry evidence including strict failures, not
    // just selectable paths. Arc keeps worker clone cheap.
    measured: Option<Arc<PrimitiveReview>>,
    sealed: Arc<BTreeMap<String, GeometryCandidate>>,
    diagnostic: Arc<Value>,
}
#[derive(Clone)]
struct PathChoice {
    component_index: usize,
    scale_index: usize,
    label: String,
    candidate: GeometryCandidate,
}
fn stale(message: &str) -> Failure {
    (E::StaleRevision, message.into())
}
fn invalid(message: impl Into<String>) -> Failure {
    (E::InvalidDocument, message.into())
}
pub(super) fn candidate_error(error: CandidateError) -> Failure {
    match error {
        CandidateError::StaleCandidate => {
            stale("Candidate digest differs from the current reviewed support/path")
        }
        CandidateError::StaleReview => stale("Source, geometry, scope or review token changed"),
        CandidateError::StaleDonor => {
            stale("Donor bone ID differs from the current original palette slot")
        }
        CandidateError::InvalidWire(message) => (E::BadRequest, message.into()),
        CandidateError::InvalidProvenance => {
            invalid("Incomplete exact source point/corner/working-row provenance")
        }
        CandidateError::InvalidPath => invalid("Invalid verified center path"),
        CandidateError::Overlap => invalid("Overlapping reviewed candidates"),
        CandidateError::Branch(error) => domain(error),
    }
}
/// Source detector operates in imported instance world, then maps the
/// stations to Create working coordinates. Current Create alignment's
/// proper signed-permutation linear part preserves all distances, areas,
/// topology and ordering. Never reinterpret arbitrary deformation as rigid.
fn proper_alignment(a: Affine64) -> bool {
    if !a.finite() {
        return false;
    }
    for i in 0..3 {
        if (0..3).filter(|&j| a.0[3 * i + j].abs() == 1.).count() != 1
            || (0..3).any(|j| {
                let v = a.0[3 * i + j];
                v != -1. && v != 0. && v != 1.
            })
            || (0..3).filter(|&j| a.0[3 * j + i].abs() == 1.).count() != 1
        {
            return false;
        }
    }
    let [a, d, g, b, e, h, c, f, i, _, _, _] = a.0;
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g) == 1.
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
    twice.sort_by(f64::total_cmp);
    0.5 * twice.into_iter().sum::<f64>()
}
fn support_rows(
    draft: &RiggingDraft,
    scope: &BranchScope,
    instance: NodeId,
    primitive: PrimitiveId,
) -> Result<Vec<SupportRow>, Failure> {
    if draft.branch_scope(scope.revision).map_err(domain)? != *scope {
        return Err(stale("Candidate inventory source changed"));
    }
    let SourceScene::Glb(source) = &draft.model.source else {
        return Err(conflict("Candidate review requires ordinary contained GLB"));
    };
    let frame = bridge::current_candidate_frame(draft, instance).map_err(candidate_error)?;
    if !proper_alignment(frame.working_alignment) {
        return Err(invalid("Unqualified non-rigid Create alignment"));
    }
    let inv = inventory(source, instance, primitive)
        .map_err(|e| invalid(format!("Component inventory refused: {e:?}")))?;
    if inv.source_sha256.is_some_and(|x| x != scope.source_sha256) {
        return Err(stale("Inventory source hash changed"));
    }
    let mut rows = inv
        .inventory
        .components
        .iter()
        .map(|c| {
            let area_m2 = area(c);
            SupportRow {
                identifier: c.identifier,
                source_triangles: c.source_triangles.len(),
                area_m2,
                topology: format!("{:?}", c.topology.kind),
                usable: !c.faces.is_empty()
                    && c.topology.degenerate_faces == 0
                    && area_m2.is_finite()
                    && area_m2 > 0.,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        b.area_m2
            .total_cmp(&a.area_m2)
            .then(a.identifier.cmp(&b.identifier))
    });
    if draft.branch_scope(scope.revision).map_err(domain)? != *scope {
        return Err(stale("Candidate inventory source changed"));
    }
    Ok(rows)
}
impl CandidateFormState {
    /// Cheap inventory only. A refusal here must not disable explicit manual
    /// paste review; no lamina or stock bind on BranchHost Open.
    pub(super) fn open(
        draft: &RiggingDraft,
        scope: &BranchScope,
        token: &str,
        instance: NodeId,
        primitive: PrimitiveId,
    ) -> Self {
        let (supports,note,diagnostic)=match support_rows(draft,scope,instance,primitive){
            Ok(rows)=>(rows,"Select an explicit proximity surface. Suggestions are ordered by area only; no body/anatomy or donor is inferred.".into(),json!({"status":"support_selection_required"})),
            Err((code,message))=>(vec![],format!("Candidate inventory refused: {message}. Manual branch review remains available."),json!({"status":"inventory_refused","code":format!("{code:?}"),"detail":message})),
        };
        Self {
            model: ReviewModel {
                review_token: token.into(),
                source_generation: scope.geometry_generation.clone(),
                chosen_support: None,
                supports,
                paths: vec![],
                note,
            },
            instance,
            primitive,
            measured: None,
            sealed: Arc::new(BTreeMap::new()),
            diagnostic: Arc::new(diagnostic),
        }
    }
    pub(super) fn value(&self) -> Value {
        // Full typed results live privately; bounded JSON shows actual path
        // stations and exact refusal discriminants without emitting every
        // source triangle/representative row.
        let mut v = (*self.diagnostic).clone();
        if let Some(r) = &self.measured {
            v["work"] = json!({"pair_checks":r.work.pair_checks,"bvh_node_visits":r.work.bvh_node_visits,"source_face_visits":r.work.source_face_visits,"verifier_calls":r.work.verifier_calls});
            v["component_count"] = json!(r.components.len());
        }
        v["support_suggestions"]=json!(self.model.supports.iter().map(|r|json!({"identifier":r.identifier,"source_triangles":r.source_triangles,"area_m2":r.area_m2,"topology":r.topology,"usable":r.usable})).collect::<Vec<_>>());
        v["chosen_support"] = json!(self.model.chosen_support);
        v["sealed_paths"]=json!(self.model.paths.iter().map(|p|json!({"digest":p.digest,"label":p.label,"source_points":p.source_points,"expanded_rows":p.expanded_rows,"world_path":p.world_path,"donor_option_count":p.donors.len(),"donor_suggestions":p.donors.iter().filter(|d|d.evidence.starts_with("Stock-weight evidence suggestion only")).map(|d|json!({"slot":d.slot,"bone_id":d.bone_id,"name":d.name,"world_position":d.world_position,"evidence":d.evidence})).collect::<Vec<_>>(),"donor_status":p.donors.first().map(|d|&d.evidence)})).collect::<Vec<_>>());
        v["note"] = json!(self.model.note);
        v
    }
}
fn geometry_policy(diag: f64, support: u32) -> ReviewPolicy {
    // Same expressly reviewable normalized station/ray policy as the
    // actual guarded production-source orchestration test. These are geometry
    // diagnostic thresholds, NOT the user-selected branch weights/fade.
    ReviewPolicy {
        support: SupportChoice::ExplicitComponent {
            identifier: support,
        },
        sphere: SpherePolicy::default(),
        lamina: LaminaPolicy {
            topology_tolerance_m: 1e-9,
            ray_offset_m: diag * 1e-6,
            maximum_opposed_distance_m: diag * 0.05,
            minimum_opposed_normal_cos: 0.5,
            minimum_opposed_coverage: 0.8,
            root_proximity_scales: vec![0.25, 0.5, 1.],
            stations: vec![0., 0.25, 0.5, 0.75, 1.],
            station_band_half_width: 0.125,
            max_root_tip_drift_fraction: 0.05,
            max_pair_checks: 32_000_000,
        },
        additional_station_resolutions: vec![
            StationResolution {
                stations: (0..=8).map(|i| i as f64 / 8.).collect(),
                station_band_half_width: 0.0625,
            },
            StationResolution {
                stations: (0..=16).map(|i| i as f64 / 16.).collect(),
                station_band_half_width: 0.03125,
            },
        ],
        max_total_pair_checks: 200_000_000,
        max_total_bvh_node_visits: 400_000_000,
        max_total_face_visits: 10_000_000,
        max_verifier_calls: 64,
    }
}
fn diagonal(
    source: &m2m_scene::ValidatedScene,
    primitive: PrimitiveId,
    geometry: Affine64,
) -> Result<f64, Failure> {
    let p = source
        .scene()
        .primitives
        .get(primitive.index())
        .ok_or_else(|| invalid("Missing source primitive"))?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for v in &p.positions {
        let w = geometry.transform_point(*v);
        if w.iter().any(|x| !x.is_finite()) {
            return Err(invalid("Nonfinite source geometry extent"));
        }
        for i in 0..3 {
            lo[i] = lo[i].min(w[i]);
            hi[i] = hi[i].max(w[i]);
        }
    }
    let d: [f64; 3] = std::array::from_fn(|i| hi[i] - lo[i]);
    let diag = d[0].hypot(d[1]).hypot(d[2]);
    if !diag.is_finite() || diag <= 0. {
        return Err(invalid("No finite source extent"));
    }
    Ok(diag)
}
fn all_donors(draft: &RiggingDraft) -> Result<Vec<DonorRow>, Failure> {
    let positions =
        crate::rigging_edit::geometry_template_joints(&draft.preview).map_err(invalid)?;
    if positions.len() != draft.preview.joint_names.len() {
        return Err(stale("Original donor palette changed"));
    }
    draft
        .preview
        .joint_names
        .iter()
        .enumerate()
        .map(|(slot, name)| {
            Ok(DonorRow {
                slot,
                bone_id: m2m_document::stable_bone_id(draft.family.key(), slot)
                    .map_err(|_| invalid("Original donor outside stable wire palette"))?,
                name: name.clone(),
                world_position: positions[slot].position,
                evidence: "Original template option; no donor inferred".into(),
            })
        })
        .collect()
}
fn component_intent(
    c: &SourceComponent,
    instance: NodeId,
    primitive: PrimitiveId,
) -> BranchComponentIntent {
    BranchComponentIntent {
        instance,
        primitive,
        points: c.source_points.clone(),
        equivalent_points: c
            .aligned_points
            .iter()
            .filter(|p| p.source_rows.len() > 1)
            .map(|p| p.source_rows.clone())
            .collect(),
    }
}
fn path_diagnostic(c: &auto_rig_review::ComponentReview, alignment: Affine64) -> Value {
    let common = json!({"identifier":c.source.identifier,"source_points":c.source.source_points.len(),"source_corners":c.source.source_corners.len(),"source_triangles":c.source.source_triangles.len(),"area_m2":c.area_m2,"topology":format!("{:?}",c.source.topology.kind)});
    let mut v = common;
    match &c.path {
        PathOutcome::LaminaMeasured {
            report,
            all_scales_qualified,
        } => {
            v["path_status"] = json!(if all_scales_qualified.is_ok() {
                "qualified_review_paths"
            } else {
                "refused"
            });
            v["strict_result"] = json!(format!("{all_scales_qualified:?}"));
            v["median_thickness_m"] = json!(report.median_thickness_m);
            v["actual_pair_checks"] = json!(report.pair_checks);
            v["actual_bvh_node_visits"] = json!(report.bvh_node_visits);
            v["scales"]=json!(report.scales.iter().map(|s|json!({"scale":s.proximity_factor,
                "strict_verifier":format!("{:?}",s.verification),"root_representatives":s.root_representative_rows.len(),
                "farthest_geodesic_m":s.farthest_geodesic_m,
                "stations":s.stations.iter().map(|st|json!({"level":st.level,"world":alignment.transform_point(st.center_m),"rms_breadth_m":st.rms_breadth_m,"representatives":st.representative_rows.len()})).collect::<Vec<_>>()})).collect::<Vec<_>>());
        }
        other => {
            v["path_status"] = json!("not_selectable");
            v["strict_result"] = json!(format!("{other:?}"));
        }
    }
    v["resolution_attempts"]=json!(c.resolution_attempts.iter().map(|a|{
        let mut j=json!({"station_count":a.resolution.stations.len(),"station_levels":a.resolution.stations,"station_band_half_width":a.resolution.station_band_half_width});
        match &a.result{
            Ok(r)=>{
                j["result"]=json!(format!("{:?}",r.qualified_paths().map(|_|())));
                j["actual_pair_checks"]=json!(r.pair_checks);
                j["actual_bvh_node_visits"]=json!(r.bvh_node_visits);
                j["median_thickness_m"]=json!(r.median_thickness_m);
                j["scales"]=json!(r.scales.iter().map(|s|json!({"scale":s.proximity_factor,
                    "strict_verifier":format!("{:?}",s.verification),"root_representatives":s.root_representative_rows.len(),
                    "farthest_geodesic_m":s.farthest_geodesic_m,
                    "stations":s.stations.iter().map(|st|json!({"level":st.level,"world":alignment.transform_point(st.center_m),"rms_breadth_m":st.rms_breadth_m,"representatives":st.representative_rows.len()})).collect::<Vec<_>>()})).collect::<Vec<_>>());
            }
            Err(e)=>j["result"]=json!(format!("{e:?}")),
        }
        j
    }).collect::<Vec<_>>());
    v
}
struct BuiltPaths {
    choices: Vec<PathChoice>,
    components: Vec<BranchComponentIntent>,
    refusals: Vec<Value>,
}
fn build_paths(
    draft: &RiggingDraft,
    scope: &BranchScope,
    token: &str,
    state: &CandidateFormState,
    r: &PrimitiveReview,
    support: u32,
) -> Result<BuiltPaths, Failure> {
    let frame = bridge::current_candidate_frame(draft, state.instance).map_err(candidate_error)?;
    if frame.source_geometry_to_world.0.map(f64::to_bits) != r.geometry_to_world.0.map(f64::to_bits)
        || !proper_alignment(frame.working_alignment)
    {
        return Err(stale("Candidate geometry frame changed"));
    }
    let eligible = r
        .components
        .iter()
        .filter(|c| {
            matches!(
                &c.path,
                PathOutcome::LaminaMeasured {
                    all_scales_qualified: Ok(()),
                    ..
                }
            )
        })
        .count();
    if eligible > MAX_PATH_COMPONENTS {
        return Err(invalid(
            "Too many qualified component alternatives for bounded explicit review",
        ));
    }
    let mut choices = Vec::new();
    let mut components = Vec::new();
    let mut refusals = Vec::new();
    for c in &r.components {
        let PathOutcome::LaminaMeasured {
            report,
            all_scales_qualified: Ok(()),
        } = &c.path
        else {
            continue;
        };
        let scales = report
            .qualified_paths()
            .map_err(|e| invalid(format!("Inconsistent strict qualifier: {e:?}")))?;
        if scales.len() != MAX_DONOR_SCALE_PASSES {
            return Err(invalid("Unexpected geometry review scale count"));
        }
        let component = component_intent(&c.source, state.instance, state.primitive);
        let provenance = match bridge::component_provenance(draft, &component) {
            Ok(p) => p,
            Err(e) => {
                refusals.push(json!({"identifier":c.source.identifier,"reason":format!("{e:?}")}));
                continue;
            }
        };
        // Detached inventory only admits referenced source points. Ensure
        // every verified source corner is actually represented in native
        // expanded rows, retaining additional unreferenced native rows.
        let corners: BTreeSet<_> = provenance
            .source_corner_rows
            .iter()
            .map(|x| x.source_corner)
            .collect();
        if !c.source.source_corners.iter().all(|i| corners.contains(i)) {
            refusals.push(json!({"identifier":c.source.identifier,"reason":"Incomplete verified source corners"}));
            continue;
        }
        let component_index = components.len();
        let mut pending = Vec::new();
        for (scale_index, s) in scales.iter().enumerate() {
            let ordered_path = s
                .stations
                .iter()
                .enumerate()
                .map(|(i, st)| Point {
                    // Neutral stable identities include explicit support and scale;
                    // changing support cannot silently retain an old path digest.
                    name: format!(
                        "reviewed_s{support:08x}_c{:08x}_scale{scale_index:02}_j{i:02}",
                        c.source.identifier
                    ),
                    world_position: frame.working_alignment.transform_point(st.center_m),
                })
                .collect::<Vec<_>>();
            let input = GeometryCandidateInput {
                scope: scope.clone(),
                review_token: token.into(),
                frame,
                component: component.clone(),
                provenance: provenance.clone(),
                path_frame: PathFrame::WorkingWorld,
                ordered_path,
            };
            match bridge::seal(draft, scope.revision, token, input) {
                Ok(candidate) => pending.push(PathChoice {
                    component_index,
                    scale_index,
                    label: format!(
                        "Component {} · strict scale {:.2}{}",
                        c.source.identifier,
                        s.proximity_factor,
                        if s.proximity_factor == 0.5 {
                            " (central comparison)"
                        } else {
                            ""
                        }
                    ),
                    candidate,
                }),
                Err(e) => {
                    refusals.push(json!({"identifier":c.source.identifier,"scale":s.proximity_factor,"reason":format!("{e:?}")}));
                }
            }
        }
        if !pending.is_empty() {
            components.push(component);
            choices.extend(pending);
        }
    }
    Ok(BuiltPaths {
        choices,
        components,
        refusals,
    })
}
/// Exact existing donor helper requires complete held-out face complement;
/// explicit geometry proximity surface is not relabelled as weight body.
/// One private stock-bind snapshot per strict scale (at most three), all
/// eligible component roots in that pass, with evidence-only suggestions.
fn donor_evidence(
    draft: &RiggingDraft,
    scope: &BranchScope,
    built: &BuiltPaths,
    opts: &[DonorRow],
    diag: f64,
) -> Vec<Vec<DonorRow>> {
    let mut rows = vec![opts.to_vec(); built.choices.len()];
    if built.choices.is_empty() {
        return rows;
    }
    let excluded: BTreeSet<_> = built
        .components
        .iter()
        .flat_map(|c| c.points.iter().copied())
        .collect();
    let SourceScene::Glb(source) = &draft.model.source else {
        return rows;
    };
    let p = &source.scene().primitives[built.components[0].primitive.index()];
    let heldout = p
        .triangles
        .iter()
        .enumerate()
        .filter(|(_, tri)| {
            tri.iter()
                .all(|&c| !excluded.contains(&p.corner_to_position[c as usize]))
        })
        .map(|(i, _)| i as u32)
        .collect::<Vec<_>>();
    // Diagnostic policy is not a donor assignment or fade default. Same
    // normalized scale law as previous exact stock-donor review thresholds.
    let policy = DonorPolicy {
        maximum_gap_m: diag * 0.01,
        support_band_m: diag * 0.001,
        minimum_dominant_fraction: 0.65,
        minimum_margin: 0.2,
    };
    for scale in 0..MAX_DONOR_SCALE_PASSES {
        let chosen = built
            .choices
            .iter()
            .enumerate()
            .filter(|(_, c)| c.scale_index == scale)
            .collect::<Vec<_>>();
        if chosen.is_empty() {
            continue;
        }
        let roots = chosen
            .iter()
            .map(|(_, c)| {
                (
                    c.component_index,
                    c.candidate.world_path()[0].world_position,
                )
            })
            .collect::<Vec<_>>();
        match draft.review_detached_donors(scope, &built.components, &heldout, &roots, policy) {
            Ok(reports) if reports.len() == chosen.len() => {
                for ((i, c), report) in chosen.into_iter().zip(reports) {
                    if report.scope != *scope
                        || report.component_index != c.component_index
                        || report.root_world_m != c.candidate.world_path()[0].world_position
                    {
                        for row in &mut rows[i] {
                            row.evidence =
                                "Donor evidence refused: root or scope differs; manually choose"
                                    .into();
                        }
                        continue;
                    }
                    let summary = format!(
                        "gap {:.5} m · {} held-out support witnesses",
                        report.support.nearest_gap_m,
                        report.support.witnesses.len()
                    );
                    for row in &mut rows[i] {
                        row.evidence=match &report.suggested_parent{
                            Some(parent) if parent.slot==row.slot=>format!("Stock-weight evidence suggestion only · {summary}; confirm manually"),
                            Some(_)=>format!("Original option · {summary}; no automatic selection"),
                            None=>format!("Original option · support abstained {:?} · {summary}",report.support.suggested_slot.as_ref().err()),
                        };
                    }
                }
            }
            result => {
                let reason = match result {
                    Err(e) => format!("{e:?}"),
                    Ok(_) => "Unexpected donor report count".into(),
                };
                for (i, _) in chosen {
                    for row in &mut rows[i] {
                        row.evidence =
                            format!("Private donor evidence refused: {reason}; manually choose");
                    }
                }
            }
        }
    }
    rows
}
impl BranchHost {
    pub(crate) fn candidate_form_model(&self) -> Option<ReviewModel> {
        matches!(self.phase, Phase::Open | Phase::Preview)
            .then(|| self.candidate_form.model.clone())
    }
    fn check_candidate_scope(
        &self,
        draft: &RiggingDraft,
        token: &str,
        generation: &str,
        state: &str,
    ) -> Result<(), Failure> {
        if token != self.token
            || generation != self.scope.geometry_generation
            || !valid_lower_digest(state)
            || draft.branch_scope(self.scope.revision).map_err(domain)? != self.scope
        {
            return Err(stale("Candidate source scope or review token changed"));
        }
        Ok(())
    }
    /// Explicit support selection only. Run on a worker-owned clone. The
    /// controller independently verifies captured actual current GUI state
    /// token before dispatch and again before publication.
    pub(crate) fn review_selected_support(
        &mut self,
        draft: &RiggingDraft,
        selection: &SupportSelection,
        current_state_token: &str,
    ) -> Result<(), Failure> {
        if self.phase != Phase::Open {
            return Err(conflict(
                "Support selection requires opened review without a branch preview",
            ));
        }
        self.check_candidate_scope(
            draft,
            &selection.review_token,
            &selection.source_generation,
            current_state_token,
        )?;
        if !self
            .candidate_form
            .model
            .supports
            .iter()
            .any(|r| r.identifier == selection.support_identifier && r.usable)
        {
            return Err((
                E::BadRequest,
                "Unknown or refused exact proximity component".into(),
            ));
        }

        let SourceScene::Glb(source) = &draft.model.source else {
            return Err(conflict("Candidate review requires ordinary contained GLB"));
        };
        let frame = bridge::current_candidate_frame(draft, self.candidate_form.instance)
            .map_err(candidate_error)?;
        if !proper_alignment(frame.working_alignment) {
            return Err(invalid("Unqualified non-rigid Create alignment"));
        }
        let diag = diagonal(
            source,
            self.candidate_form.primitive,
            frame.source_geometry_to_world,
        )?;
        let policy = geometry_policy(diag, selection.support_identifier);
        // Replace entire candidate list only after authenticated review ends.
        // Old sealed digests cannot leak across support change or refusal.
        let mut next = self.candidate_form.clone();
        next.model.chosen_support = Some(selection.support_identifier);
        next.model.paths.clear();
        next.sealed = Arc::new(BTreeMap::new());
        next.measured = None;
        let result = auto_rig_review::review(source, next.instance, next.primitive, &policy);
        let policy_json = json!({"topology_tolerance_m":policy.lamina.topology_tolerance_m,"ray_offset_m":policy.lamina.ray_offset_m,
            "maximum_opposed_distance_m":policy.lamina.maximum_opposed_distance_m,"minimum_opposed_normal_cos":policy.lamina.minimum_opposed_normal_cos,
            "minimum_opposed_coverage":policy.lamina.minimum_opposed_coverage,"root_proximity_scales":policy.lamina.root_proximity_scales,
            "stations":policy.lamina.stations,"station_band_half_width":policy.lamina.station_band_half_width,"max_root_tip_drift_fraction":policy.lamina.max_root_tip_drift_fraction,
            "additional_station_resolutions":policy.additional_station_resolutions.iter().map(|r|json!({"stations":r.stations,"station_band_half_width":r.station_band_half_width})).collect::<Vec<_>>(),"max_pair_checks":policy.lamina.max_pair_checks,"max_total_pair_checks":policy.max_total_pair_checks,"max_total_bvh_node_visits":policy.max_total_bvh_node_visits,
            "max_total_face_visits":policy.max_total_face_visits,"max_verifier_calls":policy.max_verifier_calls});
        match result {
            Err(e) => {
                next.model.note=format!("Geometry candidate review refused: {e:?}. No path admitted; manual review remains available.");
                next.diagnostic = Arc::new(
                    json!({"status":"geometry_review_refused","reason":format!("{e:?}"),"geometry_policy":policy_json}),
                );
            }
            Ok(r) => {
                if r.instance != next.instance
                    || r.primitive != next.primitive
                    || r.source_sha256
                        .is_some_and(|x| x != self.scope.source_sha256)
                {
                    return Err(stale("Geometry review source identity changed"));
                }
                let r = r.review;
                let components = r
                    .components
                    .iter()
                    .map(|c| path_diagnostic(c, frame.working_alignment))
                    .collect::<Vec<_>>();
                let support_ok = r
                    .support
                    .as_ref()
                    .is_ok_and(|s| s.identifier == selection.support_identifier);
                let mut diagnostic = json!({"status":"reviewed","support":format!("{:?}",r.support.as_ref().map(|x|x.identifier)),
                    "geometry_policy":policy_json,"components":components});
                if support_ok {
                    match build_paths(
                        draft,
                        &self.scope,
                        &self.token,
                        &next,
                        &r,
                        selection.support_identifier,
                    ) {
                        Ok(built) => {
                            let donors = all_donors(draft)?;
                            let donor_rows =
                                donor_evidence(draft, &self.scope, &built, &donors, diag);
                            let mut sealed = BTreeMap::new();
                            for (c, donors) in built.choices.into_iter().zip(donor_rows) {
                                let digest = c.candidate.digest().to_owned();
                                let p = c.candidate.provenance();
                                next.model.paths.push(PathRow {
                                    digest: digest.clone(),
                                    label: c.label,
                                    source_points: p.source_point_rows.len(),
                                    expanded_rows: p.selected_expanded_rows.len(),
                                    world_path: c.candidate.world_path().to_vec(),
                                    donors,
                                });
                                if sealed.insert(digest, c.candidate).is_some() {
                                    return Err(invalid(
                                        "Duplicate sealed component path identity",
                                    ));
                                }
                            }
                            next.sealed = Arc::new(sealed);
                            diagnostic["seal_refusals"] = json!(built.refusals);
                            next.model.note=format!("Reviewed explicit proximity component {}. {} strict scale paths across {} components; other outcomes retained as diagnostics. Every path, donor and numeric projection/fade policy requires explicit review; no Apply.",selection.support_identifier,next.model.paths.len(),built.components.len());
                        }
                        Err((code, message)) => {
                            if code == E::StaleRevision {
                                return Err((code, message));
                            }
                            next.model.note=format!("Strict geometry path admission refused: {message}. No path selectable; manual review remains available.");
                            diagnostic["seal_refused"] = json!(message);
                        }
                    }
                } else {
                    next.model.note=format!("Proximity support refused: {:?}. No path admitted; manual review remains available.",r.support.as_ref().err());
                }
                next.measured = Some(Arc::new(r));
                next.diagnostic = Arc::new(diagnostic);
            }
        }
        self.check_candidate_scope(
            draft,
            &selection.review_token,
            &selection.source_generation,
            current_state_token,
        )?;
        self.candidate_form = next;
        Ok(())
    }
    pub(crate) fn preview_selected_candidate(
        &mut self,
        draft: &RiggingDraft,
        selection: &PreviewSelection,
        current_state_token: &str,
    ) -> Result<(), Failure> {
        if !matches!(self.phase, Phase::Open | Phase::Preview) {
            return Err(conflict(
                "Candidate preview requires opened review or active preview",
            ));
        }
        self.check_candidate_scope(
            draft,
            &selection.review_token,
            &selection.source_generation,
            current_state_token,
        )?;
        if self.candidate_form.model.chosen_support != Some(selection.support_identifier) {
            return Err(stale(
                "Selected proximity support differs from the reviewed support",
            ));
        }
        let candidate = self
            .candidate_form
            .sealed
            .get(&selection.candidate_digest)
            .ok_or_else(|| stale("Selected path is not a current sealed geometry candidate"))?;
        let prepared = bridge::prepare_preview(
            draft,
            ReviewContext {
                revision: self.scope.revision,
                review_token: &self.token,
                state_token: current_state_token,
            },
            ReviewedSelection {
                candidate,
                expected_candidate_digest: &selection.candidate_digest,
                donor: ReviewedDonor {
                    slot: selection.donor_slot,
                    bone_id: selection.donor_bone_id.clone(),
                },
                policy: selection.policy.clone(),
            },
        )
        .map_err(candidate_error)?;
        // Use the existing exact BranchHost transaction rather than a second
        // mutation route. Single intent preserves the legacy proposal token.
        let token = self.token.clone();
        if !self.transition(
            draft,
            Action::Preview,
            Some(&token),
            None,
            Some(&prepared.wire),
        )? {
            return Err(invalid("Preview did not retain the current branch host"));
        }
        Ok(())
    }
}

