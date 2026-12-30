//! Native Create's separate reviewed topology transaction. Stored within the
//! original Candidate's staged/rollback worker lifecycle, not stock history.
use crate::{
    display_adjustment::sha,
    import_scene::SourceScene,
    rigging::{
        BranchComponentIntent, BranchError, BranchExtendedDraft, BranchReviewIntent, BranchScope,
        RiggingDraft,
    },
};
use m2m_document::rigging_branch_wire::{
    validate_batch, Action, Intent, MAX_REVIEW_BATCH_JOINTS, MAX_REVIEW_BRANCHES,
};
use m2m_scene::{reviewed_branch::ReviewedBranchPoint, NodeId, PrimitiveId};
use m2m_skin_core::branch_weights::ProjectionPolicy;
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use serde_json::{json, Value};
use std::sync::Arc;
#[path = "rigging_branch_candidate_host.rs"]
mod candidate_host;
pub(crate) type Failure = (
    mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode,
    String,
);
use mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode as E;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Open,
    Preview,
    Accepted,
    Undone,
    DiscardRequired,
}
#[derive(Clone)]
pub(crate) struct BranchHost {
    scope: BranchScope,
    token: String,
    context: Value,
    spherical_review: Arc<Value>,
    candidate_form: candidate_host::CandidateFormState,
    proposal_token: Option<String>,
    receipts: Option<Value>,
    preview: Option<Arc<BranchExtendedDraft>>,
    phase: Phase,
}
/// Publish bounded, read-only source evidence. Candidate membership remains
/// identifiable by its digest even if too large for the MCP snapshot. Never
/// pass a spherical component as an automatic rod-chain Intent.
fn spherical_review_value(draft: &RiggingDraft, scope: &BranchScope, instance: NodeId, primitive: PrimitiveId) -> Value {
    use crate::rigging::{review_spherical_geometry, CandidateReviewRefusal};
    let r=match review_spherical_geometry(draft,scope,instance,primitive) {
        Ok(v)=>v,
        Err(e)=>{
            let (code,detail)=match e {
                CandidateReviewRefusal::Scope=>("InvalidScope",None),
                CandidateReviewRefusal::Alignment=>("UnqualifiedAlignment",None),
                CandidateReviewRefusal::StaleSource=>("StaleSource",None),
                CandidateReviewRefusal::Provenance(e)=>("WorkingGeometryProvenance",Some(e)),
                CandidateReviewRefusal::Spherical(e)=>("SphericalKernel",Some(format!("{e:?}"))),
            };
            return json!({"status":"refused","refusal":code,"detail":detail,"candidate_count":0,
                "source_revision":scope.revision,"geometry_generation":scope.geometry_generation,
                "source_sha256":scope.source_sha256.iter().map(|b|format!("{b:02x}")).collect::<String>(),
                "instance":instance.index(),"primitive":primitive.index(),
                "note":"Read-only geometry review refused; manual rod review is independent."});
        }
    };
    let mut budget=16384usize;
    let components=r.report.components.iter().enumerate().map(|(i,c)| {
        let candidate=c.refusal.is_none() && c.sphere.is_some();
        let membership=json!([c.source_points,c.equivalent_points,c.source_triangles]);
        let digest=sha(&serde_json::to_vec(&membership).expect("bounded integer membership"));
        let cost=c.source_points.len()+c.source_triangles.len()+c.equivalent_points.iter().map(Vec::len).sum::<usize>();
        let inline=candidate && cost<=budget;
        if inline {budget-=cost;}
        let sphere=c.sphere.as_ref().map(|s|json!({
            "center_aligned_world":r.alignment.transform_point(s.center_world),
            "center_source_world":s.center_world,"radius":s.radius,
            "radial_rms":s.radial_rms,"radial_q95":s.radial_q95,
            "covariance_ratio":s.covariance_ratio,"sampled_support":s.sampled_support,
            "outward_area":s.outward_area,"winding":s.winding,"split_center_shift":s.split_center_shift
        }));
        json!({"component_index":i,"kind":"spherical_rotor_geometry",
            "status":if candidate {"candidate"} else {"refused"},
            "refusal":c.refusal.map(|r|format!("{r:?}")),
            "source_point_count":c.source_points.len(),"triangle_count":c.source_triangles.len(),
            "unique_points":c.unique_points,"boundary_edges":c.boundary_edges,
            "nonmanifold_edges":c.nonmanifold_edges,"same_winding_edges":c.same_winding_edges,
            "nonmanifold_vertices":c.nonmanifold_vertices,"degenerate_faces":c.degenerate_faces,
            "euler":c.euler,"sphere":sphere,"membership_sha256":digest,
            "membership_inline":inline,
            "source_points":inline.then_some(&c.source_points),
            "equivalent_points":inline.then_some(&c.equivalent_points),
            "source_triangles":inline.then_some(&c.source_triangles)
        })
    }).collect::<Vec<_>>();
    let candidates=components.iter().filter(|c|c["status"]=="candidate").count();
    json!({"status":"reviewed","kind":"spherical_rotor_geometry",
        "source_revision":scope.revision,"geometry_generation":scope.geometry_generation,
        "source_sha256":scope.source_sha256.iter().map(|b|format!("{b:02x}")).collect::<String>(),
        "instance":r.report.instance.index(),"primitive":r.report.primitive.index(),
        "source_geometry_world":r.report.geometry_to_world.0,"create_alignment":r.alignment.0,
        "component_count":components.len(),"candidate_count":candidates,"components":components,
        "note":"Closed spherical geometry candidates only. No eye identity, eyelid, hinge, pairing, bone or weight inferred. Membership digest identifies exact source points, equivalences, triangles; no automatic branch append."
    })
}

pub(crate) fn spherical_review_labels(report: &Value) -> Vec<String> {
    if report["status"]!="reviewed" {
        return vec![format!("Spherical review refused: {} {}",report["refusal"].as_str().unwrap_or("Unknown"),report["detail"].as_str().unwrap_or(""))];
    }
    let Some(rows)=report["components"].as_array() else {return vec!["Review evidence unavailable".into()];};
    if rows.is_empty() {return vec!["No closed components found.".into()];}
    rows.iter().map(|r| {
        let i=r["component_index"].as_u64().unwrap_or(0)+1;
        if r["status"]=="candidate" {
            let w=&r["sphere"]["center_aligned_world"];
            format!("Component {i}: spherical pivot candidate · {} points · center ({:.4}, {:.4}, {:.4}) · radius {:.4} m",
                r["source_point_count"],w[0].as_f64().unwrap_or(f64::NAN),w[1].as_f64().unwrap_or(f64::NAN),w[2].as_f64().unwrap_or(f64::NAN),r["sphere"]["radius"].as_f64().unwrap_or(f64::NAN))
        } else {
            format!("Component {i}: refused {} · {} points",r["refusal"].as_str().unwrap_or("Unknown"),r["source_point_count"])
        }
    }).collect()
}

fn conflict(message: &str) -> Failure {
    (E::SessionConflict, message.into())
}
fn domain(error: BranchError) -> Failure {
    let code = if matches!(error, BranchError::StaleReview) {
        E::StaleRevision
    } else {
        E::InvalidDocument
    };
    (code, format!("Reviewed branch: {error:?}"))
}
impl BranchHost {
    pub(crate) fn open(draft: &RiggingDraft, revision: u64) -> Result<Self, Failure> {
        let SourceScene::Glb(source) = &draft.model.source else {
            return Err(conflict(
                "Reviewed branch currently requires ordinary geometry-only GLB/glTF",
            ));
        };
        let scene = source.scene();
        let mut instances = scene
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.instance.as_ref().map(|ins| (i, ins)));
        let (instance, ins) = instances
            .next()
            .ok_or_else(|| conflict("No actual geometry instance"))?;
        let mesh = &scene.meshes[ins.mesh.index()];
        if instances.next().is_some()
            || mesh.primitives.len() != 1
            || !mesh.morph_slots.is_empty()
            || !scene.skins.is_empty()
            || !scene.bindings.is_empty()
            || !scene.clips.is_empty()
            || draft.mesh.positions.len() > 200_000
        {
            return Err(conflict("Reviewed branch requires one geometry-only instance/primitive, no morph or authored skin/clip, at most 200000 expanded rows"));
        }
        let scope = draft.branch_scope(revision).map_err(domain)?;
        let positions = crate::rigging_edit::geometry_template_joints(&draft.preview)
            .map_err(|e| (E::InvalidDocument, e))?;
        let parents=draft.preview.joint_names.iter().enumerate().map(|(slot,name)|json!({
            "slot":slot,"bone_id":m2m_document::stable_bone_id(draft.family.key(),slot).ok(),
            "name":name,"world_position":positions[slot].position
        })).collect::<Vec<_>>();
        let context = json!({
            "source_revision":revision,"source_sha256":scope.source_sha256.iter().map(|b|format!("{b:02x}")).collect::<String>(),
            "geometry_generation":scope.geometry_generation,
            "instance":instance,"primitive":mesh.primitives[0].index(),
            "source_point_count":scene.primitives[mesh.primitives[0].index()].positions.len(),
            "expanded_row_count":draft.mesh.positions.len(),"donor_options":parents,
            "discovery_available":false,
            "instruction":"Supply explicitly reviewed source point membership, ordered world-space chain, donor and numeric projection policy. No branch is inferred here."
        });
        let token = sha(&serde_json::to_vec(&context).map_err(|e| (E::Internal, e.to_string()))?);
        // This work is on the existing Branch Open worker. Diagnostics do not
        // change its original manual transaction token or the geometry.
        let spherical_review = Arc::new(spherical_review_value(
            draft, &scope, NodeId::new(instance as u32), mesh.primitives[0],
        ));
        let candidate_form = candidate_host::CandidateFormState::open(
            draft, &scope, &token, NodeId::new(instance as u32), mesh.primitives[0],
        );
        Ok(Self {
            scope,
            token,
            context,
            spherical_review,
            candidate_form,
            proposal_token: None,
            receipts: None,
            preview: None,
            phase: Phase::Open,
        })
    }
    pub(crate) fn token(&self) -> &str {
        &self.token
    }
    pub(crate) fn proposal_token(&self) -> Option<&str> {
        self.proposal_token.as_deref()
    }
    pub(crate) fn phase(&self) -> &'static str {
        match self.phase {
            Phase::Open => "open",
            Phase::Preview => "preview",
            Phase::Accepted => "accepted",
            Phase::Undone => "undone",
            Phase::DiscardRequired => "discard_required",
        }
    }
    pub(crate) fn visible(&self) -> Option<&SkinnedRig> {
        if matches!(self.phase, Phase::Preview | Phase::Accepted) {
            self.preview.as_ref().map(|p| p.preview())
        } else {
            None
        }
    }
    pub(crate) fn identifier(&self) -> Option<&str> {
        self.visible()?;
        self.preview.as_ref().map(|p| p.identifier())
    }
    pub(crate) fn accepted(&self) -> bool {
        self.phase == Phase::Accepted
    }
    pub(crate) fn discard_required(&self) -> bool {
        self.phase == Phase::DiscardRequired
    }
    /// Explicit source discard is also a recovery for unexpected mutation of
    /// the in-memory stock geometry (which cannot be safely rendered as the
    /// previously reviewed baseline). Called only on an explicit action.
    pub(crate) fn can_discard_source(&self, draft: &RiggingDraft) -> bool {
        self.discard_required()
            || draft.geometry_review_generation() != self.scope.geometry_generation
    }

    pub(crate) fn value(&self) -> Value {
        let mut result = self.context.clone();
        result["review_token"] = json!(self.token);
        result["proposal_token"] = json!(self.proposal_token);
        result["phase"] = json!(self.phase());
        result["export_ready"] = json!(self.accepted());
        result["discard_required"] = json!(self.discard_required());
        // Capability reporting is outside the original hashed review context
        // so the established single-intent review token stays identical.
        result["max_review_branches"] = json!(MAX_REVIEW_BRANCHES);
        result["max_batch_added_joints"] = json!(MAX_REVIEW_BATCH_JOINTS);
        // Distinguish read-only geometric discovery from automatic rod
        // creation (the established discovery_available flag remains false).
        result["geometry_candidate_review"] = if self.discard_required() {
            json!({"status":"refused","refusal":"StaleSource","candidate_count":0,
                "note":"Source changed; old geometry evidence is not current."})
        } else {
            (*self.spherical_review).clone()
        };
        result["auto_rig_candidate_review"] = if self.discard_required() {
            json!({"status":"refused","reason":"StaleSource","note":"Re-import source before further candidate review."})
        } else {
            self.candidate_form.value()
        };
        result["reviewed_branch_count"] =
            json!(self.preview.as_ref().map_or(0, |p| p.branches().len()));
        result["branch_receipts"] = self.receipts.clone().unwrap_or(Value::Null);
        if self.discard_required() {
            result["instruction"] = json!("Private source bytes changed or became unavailable. Only the previously admitted in-memory template is shown. Explicitly discard this source and re-import; no further edits/export/redo are permitted.");
        }
        if let Some(p) = &self.preview {
            result["candidate_identifier"] = json!(p.identifier());
            result["candidate_joint_count"] = json!(p.preview().joint_nodes.len());
            result["appended_joint_count"] =
                json!(p.preview().joint_nodes.len() - p.prior_joint_count());
            result["selected_expanded_row_count"] = json!(p.selected_rows().len());
            result["appended_bones"]=json!(p.preview().joint_names.iter().enumerate().skip(p.prior_joint_count()).map(|(i,n)|json!({"slot":i,"name":n,"id":m2m_document::stable_bone_id(p.identifier(),i).ok()})).collect::<Vec<_>>());
        }
        result
    }
    /// Run only on a worker-owned clone. The GUI publishes this result after
    /// the actual same-generation frame; a failed action leaves current intact.
    pub(crate) fn transition(
        &mut self,
        draft: &RiggingDraft,
        action: Action,
        review: Option<&str>,
        proposal: Option<&str>,
        intent: Option<&Intent>,
    ) -> Result<bool, Failure> {
        self.transition_inner(
            draft,
            action,
            review,
            proposal,
            intent.map(std::slice::from_ref),
            false,
        )
    }
    /// Distinct ordered batch form. All preview data reaches the same worker
    /// and publication gate as the existing single-intent transaction.
    pub(crate) fn transition_batch(
        &mut self,
        draft: &RiggingDraft,
        action: Action,
        review: Option<&str>,
        proposal: Option<&str>,
        intents: &[Intent],
    ) -> Result<bool, Failure> {
        self.transition_inner(draft, action, review, proposal, Some(intents), true)
    }
    fn transition_inner(
        &mut self,
        draft: &RiggingDraft,
        action: Action,
        review: Option<&str>,
        proposal: Option<&str>,
        intents: Option<&[Intent]>,
        batch: bool,
    ) -> Result<bool, Failure> {
        if action != Action::Preview && intents.is_some() {
            return Err((E::BadRequest, "No intents outside preview".into()));
        }
        if review != Some(self.token()) {
            return Err((
                E::StaleRevision,
                "Read exact current branch review token".into(),
            ));
        }
        if matches!(action, Action::Accept | Action::Undo | Action::Redo)
            && proposal != self.proposal_token()
        {
            return Err((
                E::StaleRevision,
                "Read exact current branch proposal token".into(),
            ));
        }
        // Restoring the original in-memory template is safe only while its
        // geometry and topology are exactly the reviewed baseline. Never
        // materialize/reload altered input to recover. The Create renderer
        // consumes a prepared NativeRig (no file read, no clip, no props).
        if draft.geometry_review_generation() != self.scope.geometry_generation {
            return Err((E::StaleRevision,
                "Original in-memory geometry changed; explicitly discard_source rather than reloading this review".into()));
        }
        // Preview/Accept/Redo consume source evidence: retain the full hash
        // and revision gate. Undo only hides the accepted candidate; stock
        // controls remain locked until a separate Cancel resolves source.
        if matches!(action, Action::Preview | Action::Accept | Action::Redo)
            && draft.branch_scope(self.scope.revision).map_err(domain)? != self.scope
        {
            return Err((
                E::StaleRevision,
                "Original branch source/geometry changed".into(),
            ));
        }
        match (action, self.phase) {
            (Action::Preview, Phase::Open | Phase::Preview) => {
                let items = intents.ok_or_else(|| conflict("No reviewed branch intent supplied; discovery is not available in this host"))?;
                validate_batch(items).map_err(|e| (E::BadRequest, e.into()))?;
                let mut reviewed = Vec::with_capacity(items.len());
                for i in items {
                    let expected = m2m_document::stable_bone_id(draft.family.key(), i.parent_slot)
                        .map_err(|e| (E::BadRequest, format!("{e:?}")))?;
                    if expected != i.parent_bone_id {
                        return Err((
                            E::StaleRevision,
                            "Donor bone ID differs from the original palette slot".into(),
                        ));
                    }
                    let p = &i.policy;
                    reviewed.push(BranchReviewIntent {
                        scope: self.scope.clone(),
                        parent: draft
                            .branch_parent(&self.scope, i.parent_slot)
                            .map_err(domain)?,
                        component: BranchComponentIntent {
                            instance: NodeId::new(i.instance),
                            primitive: PrimitiveId::new(i.primitive),
                            points: i.points.clone(),
                            equivalent_points: i.equivalent_points.clone(),
                        },
                        chain: i
                            .chain
                            .iter()
                            .map(|p| ReviewedBranchPoint {
                                name: p.name.clone(),
                                world_position: p.world_position,
                            })
                            .collect(),
                        policy: ProjectionPolicy {
                            min_segment_length: p.min_segment_length,
                            max_projection_distance: p.max_projection_distance,
                            distance_tie_tolerance: p.distance_tie_tolerance,
                            arclength_tolerance: p.arclength_tolerance,
                            equivalence_tolerance: p.equivalence_tolerance,
                        },
                        fade_distance: p.fade_distance,
                    });
                }
                let candidate =
                    BranchExtendedDraft::propose_many(draft, self.scope.revision, &reviewed)
                        .map_err(domain)?;
                let receipts = json!(candidate.branches().iter().enumerate().map(|(index, r)| json!({
                    "index":index,
                    "instance":r.instance.index(), "primitive":r.primitive.index(),
                    "parent_slot":r.parent.slot, "parent_node":r.parent.node.index(), "parent_name":r.parent.name,
                    "source_point_count":r.source_point_rows.len(),
                    "selected_expanded_row_count":r.selected_rows.len(),
                    "source_point_rows_sha256":sha(json!(&r.source_point_rows).to_string().as_bytes()),
                    "expanded_rows_sha256":sha(json!(&r.selected_rows).to_string().as_bytes()),
                    "first_joint_slot":r.joint_slots.start,"joint_slot_end_exclusive":r.joint_slots.end
                })).collect::<Vec<_>>());
                // Preserve the single form's exact existing token derivation.
                // The batch token binds the ordered intent list, actual
                // point/row receipts, custom rig identity, and opened review.
                let token_payload = if batch {
                    json!([
                        self.token,
                        "reviewed-branch-batch-v1",
                        items,
                        candidate.identifier(),
                        receipts
                    ])
                } else {
                    json!([self.token, &items[0], candidate.identifier()])
                };
                let token = sha(&serde_json::to_vec(&token_payload)
                    .map_err(|e| (E::Internal, e.to_string()))?);
                self.preview = Some(Arc::new(candidate));
                self.proposal_token = Some(token);
                self.receipts = Some(receipts);
                self.phase = Phase::Preview;
            }
            (Action::Accept, Phase::Preview) | (Action::Redo, Phase::Undone) => {
                Arc::make_mut(
                    self.preview
                        .as_mut()
                        .ok_or_else(|| conflict("No exact candidate"))?,
                )
                .accept(draft, self.scope.revision)
                .map_err(domain)?;
                self.phase = Phase::Accepted;
            }
            (Action::Undo, Phase::Accepted) => {
                Arc::make_mut(
                    self.preview
                        .as_mut()
                        .ok_or_else(|| conflict("No accepted branch"))?,
                )
                .cancel_acceptance();
                self.phase = Phase::Undone;
            }
            (Action::Cancel, Phase::Open | Phase::Preview | Phase::Undone) => {
                // Normally release the separate workspace. If authenticated
                // private source changed or vanished, discard only the private
                // branch and retain the lock over the in-memory baseline.
                // Stock rebind/export may consume source bytes; require a
                // separate explicit unload before any such operation.
                if draft
                    .branch_scope(self.scope.revision)
                    .is_ok_and(|scope| scope == self.scope)
                {
                    return Ok(false);
                }
                self.preview = None;
                self.proposal_token = None;
                self.receipts = None;
                self.phase = Phase::DiscardRequired;
            }
            _ => {
                return Err(conflict(
                    "Invalid branch phase; undo an accepted branch before discarding it",
                ))
            }
        }
        Ok(true)
    }
    pub(crate) fn export(&self) -> Result<Vec<u8>, Failure> {
        if !self.accepted() {
            return Err(conflict("Accept the visible reviewed branch before export"));
        }
        self.preview
            .as_ref()
            .ok_or_else(|| conflict("No accepted branch"))?
            .export_full_skin()
            .map_err(domain)
    }
}


#[cfg(test)]
mod spherical_candidate_presentation_tests {
    use super::*;
    #[test]
    fn labels_distinguish_candidate_and_refusal_without_eye_claim() {
        let report=json!({"status":"reviewed","components":[
            {"component_index":0,"status":"candidate","source_point_count":40,"sphere":{"center_aligned_world":[1.,2.,3.],"radius":0.1}},
            {"component_index":1,"status":"refused","refusal":"Topology","source_point_count":41}
        ]});
        let labels=spherical_review_labels(&report);
        assert!(labels[0].contains("spherical pivot candidate"));
        assert!(labels[0].contains("(1.0000, 2.0000, 3.0000)"));
        assert!(labels[1].contains("refused Topology"));
        assert!(spherical_review_labels(&json!({"status":"refused","refusal":"StaleSource"}))[0].contains("StaleSource"));
        assert!(!labels.join(" ").contains("eye"));
    }
}
