//! Native Use Your Rigged Model page: actual imported target joint map,
//! selectable source clip, real Rust bake and native playback/export.
use crate::{
    catalog::Assets,
    retarget::{NativeRetarget, RetargetBake},
    viewport::{MappingBoneStatus, NativeRig, RenderReply, RenderRequest, ViewportWorker},
};
use crate::{managed_incoming::ManagedIncoming, remix_core::PrivateClip};
#[path = "retarget_adaptive_ui.rs"]
mod adaptive_ui;
#[path = "retarget_motion_ui.rs"]
mod motion_ui;
#[path = "source_face_ui.rs"]
mod source_face_ui;
use gtk::{gdk, glib, prelude::*};
use m2m_document::AnimationBone;
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use mesh2motion_rust_fork_desktop_mcp::{
    AuthoringErrorCode as E, AuthoringOperation as Op, AuthoringRequest,
};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc,
    },
    time::Instant,
};
fn functional_role(
    role: m2m_retarget_map::functional_chains::Role,
) -> (&'static str, &'static str) {
    use m2m_retarget_map::functional_chains::Role::*;
    match role {
        UpperA => ("upper_left", "Left upper limb"),
        UpperB => ("upper_right", "Right upper limb"),
        LowerA => ("lower_left", "Left lower limb"),
        LowerB => ("lower_right", "Right lower limb"),
        Trunk => ("trunk", "Central trunk"),
        UpperAxial => ("upper_axial", "Upper axial branch"),
    }
}
fn functional_boundary(boundary: m2m_retarget_map::functional_chains::Boundary) -> &'static str {
    use m2m_retarget_map::functional_chains::Boundary::*;
    match boundary {
        Leaf => "leaf",
        Fork => "fork",
        AxialStop => "axial_stop",
        TopologyConflict => "topology_conflict",
        Hub => "hub",
    }
}
fn functional_review_value(owner: &NativeRetarget) -> Value {
    use m2m_retarget_map::functional_chains::Evidence;
    let review = match owner.functional_chain_review() {
        Ok(r) => r,
        Err(e) => return json!({"refusal":e}),
    };
    let mapped = owner
        .mapping
        .report
        .pairs
        .iter()
        .map(|p| (p.target as usize, p.source as usize))
        .collect::<std::collections::BTreeMap<_, _>>();
    let path = |p: &m2m_retarget_map::functional_chains::Path, target: bool| {
        let bones = if target {
            &owner.trusted.bones
        } else {
            &owner.source_bones
        };
        json!({
            "ordered_joints":p.joints.iter().zip(&p.arc).map(|(&i,&arc)| {
                let b=&bones[i];
                let selected=if target{mapped.contains_key(&i)}else{mapped.values().any(|&v|v==i)};
                json!({"bone_id":b.id,"palette_index":i,"bone_name":b.display_name,"normalized_arc":arc,"mapped":selected})
            }).collect::<Vec<_>>(),
            "rest_length":p.length,"rest_direction":p.direction,
            "boundary":functional_boundary(p.boundary),
            "max_authored_key_excursion_radians":p.max_motion_radians,
        })
    };
    let motion = |v: Option<&crate::retarget::FunctionalMotionEvidence>| {
        v.map(|e|json!({
        "provenance":e.provenance,"rotation_channel_count":e.channel_count,"clip_count":e.clip_count,
        "method":"maximum shortest-angle from first key per rotation channel, over stored keys only; zero may mean no rotation channel"
    }))
    };
    let (source_motion, target_motion) = owner.functional_motion_evidence();
    json!({
        "source_role_reference":"qualified Human",
        "review_only":true,
        "source_motion_evidence":motion(source_motion),"target_motion_evidence":motion(target_motion),
        "paths":review.proposals.iter().map(|p|json!({
            "role":functional_role(p.role).0,"label":functional_role(p.role).1,
            "evidence":match p.evidence{Evidence::ConfirmedRoot=>"confirmed_root",Evidence::BilateralRecoveredRoot=>"bilateral_recovered_root",Evidence::AxialHubs=>"axial_hubs"},
            "source":path(&p.source,false),"target":path(&p.target,true),
            "target_source_rest_length_ratio":p.length_ratio,
            "directed_chain_compatible":p.source.boundary!=m2m_retarget_map::functional_chains::Boundary::TopologyConflict&&p.target.boundary!=m2m_retarget_map::functional_chains::Boundary::TopologyConflict,
        })).collect::<Vec<_>>(),
        "refusals":review.refusals.iter().map(|&(role,reason)|json!({"role":functional_role(role).0,"reason":format!("{reason:?}")})).collect::<Vec<_>>(),
        "outside_proposed_paths":review.outside_proposed_paths.iter().map(|&i|json!({"bone_id":owner.trusted.bones[i].id,"palette_index":i,"bone_name":owner.trusted.bones[i].display_name,"mapped":mapped.contains_key(&i)})).collect::<Vec<_>>(),
        "frame_candidate":review.frame_candidate.as_ref().map(|r|json!({
            "parity":format!("{:?}",r.parity),"requires_confirmation":r.requires_confirmation,
            "source":{"side":r.source.side,"up":r.source.up,"forward":r.source.forward},
            "target":{"side":r.target.side,"up":r.target.up,"forward":r.target.forward}
        })),
        "note":"Functional path candidates, not one-to-one assignments, deformation proof, confidence probability or limits. Never interpolate across topology conflict; outside joints may be intentional accessories."
    })
}
fn semantic_review_value(owner: &NativeRetarget) -> Value {
    use m2m_retarget_map::semantic_anchors::JointEvidence;
    let review = match owner.semantic_anchor_review() {
        Ok(r) => r,
        Err(e) => return json!({"refusal": e, "review_only": true}),
    };
    let support = |v: Result<&[f64], &str>| match v {
        Ok(values) => {
            json!({"available":true,"total_area_weighted_support":values.iter().sum::<f64>(),
            "method":"canonical default morph position face area/3 times raw normalized skin weight; one complete ordinary binding"})
        }
        Err(e) => json!({"available":false,"refusal":e}),
    };
    let bone = |i: usize, target: bool| {
        let b = if target {
            &owner.trusted.bones[i]
        } else {
            &owner.source_bones[i]
        };
        json!({"bone_id":b.id,"palette_index":i,"bone_name":b.display_name})
    };
    let evidence = |e: &JointEvidence| {
        json!({
            "direct_support_fraction_in_path":e.direct_support_fraction,
            "max_authored_key_excursion_radians":e.authored_excursion_rad,
            "rest_bend_radians":e.bend_rad,
            "outside_path_children":e.outside_path_children,
            "outside_path_support_fraction_total":e.outside_path_support_fraction,
            "outside_path_max_authored_key_excursion_radians":e.outside_path_authored_excursion_rad
        })
    };
    let (source, target) = owner.semantic_support_evidence();
    json!({
        "review_only": true,
        "source_support": support(source), "target_support": support(target),
        "groups":review.groups.iter().map(|g|json!({
            "roles":g.roles.iter().map(|r|functional_role(*r).0).collect::<Vec<_>>(),
            "status": format!("{:?}",g.status),
            "source_joints":g.source_joints.iter().map(|&i|bone(i,false)).collect::<Vec<_>>(),
            "alternatives":g.alternatives.iter().map(|a|json!({
                "pairs":a.pairs.iter().map(|&(t,s)|json!({"target":bone(t,true),"source":bone(s,false)})).collect::<Vec<_>>(),
                "max_arc_error":a.max_arc_error,"target_side_arc_difference":a.target_side_arc_difference,
                "source_evidence":a.source_evidence.iter().map(&evidence).collect::<Vec<_>>(),
                "target_evidence":a.target_evidence.iter().map(&evidence).collect::<Vec<_>>()
            })).collect::<Vec<_>>()
        })).collect::<Vec<_>>(),
        "topology_conflicts":review.topology_conflicts.iter().map(|r|functional_role(*r).0).collect::<Vec<_>>(),
        "terminal_decisions":review.terminal_decisions.iter().map(|r|functional_role(*r).0).collect::<Vec<_>>(),
        "note":"No suggestions applied. Unique supported review is not anatomy certainty. Null excursion means no authored channel evidence; zero is measured. An off-path branch inherits its ancestor world motion even if its own authored keys never move. Terminal and topology-conflicting correspondences require manual review."
    })
}
fn semantic_review_text(owner: &NativeRetarget) -> Vec<String> {
    use m2m_retarget_map::semantic_anchors::Status;
    let review = match owner.semantic_anchor_review() {
        Ok(r) => r,
        Err(e) => return vec![e],
    };
    let mut lines = vec!["Semantic interior anchors — review only. These suggestions never change mapping; use the normal manual mapper after reviewing anatomy.".into()];
    let (source, target) = owner.semantic_support_evidence();
    for (name, support) in [("Source", source), ("Target", target)] {
        if let Err(e) = support {
            lines.push(format!("{name} skin support unavailable: {e}"));
        }
    }
    for g in &review.groups {
        lines.push(format!(
            "{:?}: {}",
            g.status,
            g.roles
                .iter()
                .map(|r| functional_role(*r).1)
                .collect::<Vec<_>>()
                .join(" / ")
        ));
        for a in &g.alternatives {
            let pairs = a
                .pairs
                .iter()
                .zip(&a.target_evidence)
                .map(|(&(t, s), e)| {
                    let mut row = format!(
                        "{} ← {}",
                        owner.trusted.bones[t].display_name, owner.source_bones[s].display_name
                    );
                    if e.outside_path_children > 0 {
                        row.push_str(&format!(
                            " · {} attachment branch(es), inherited world motion",
                            e.outside_path_children
                        ));
                    }
                    if let Some(extent) = e.authored_excursion_rad {
                        row.push_str(&format!(
                            " · authored local keys {:.3}°",
                            extent.to_degrees()
                        ));
                    } else {
                        row.push_str(" · no authored rotation evidence");
                    }
                    row
                })
                .collect::<Vec<_>>();
            lines.push(format!(
                "{} · arc difference {:.1}%",
                pairs.join(" / "),
                a.max_arc_error * 100.
            ));
        }
        if g.status == Status::AttachmentBranchReview {
            lines.push("Check attachments before mapping: stationary local keys do not mean the branch stays stationary when its parent is driven.".into());
        }
    }
    lines
}
fn functional_review_text(owner: &NativeRetarget) -> Vec<String> {
    use m2m_retarget_map::functional_chains::Boundary;
    let review = match owner.functional_chain_review() {
        Ok(r) => r,
        Err(e) => return vec![e],
    };
    let mut lines = Vec::new();
    for p in &review.proposals {
        let path = |j: &[usize], bones: &[AnimationBone]| {
            j.iter()
                .map(|&i| bones[i].display_name.as_str())
                .collect::<Vec<_>>()
                .join(" → ")
        };
        let mut line = format!(
            "{} · {} source / {} target joints · rest length ratio {:.2}\nSource: {}\nTarget: {}",
            functional_role(p.role).1,
            p.source.joints.len(),
            p.target.joints.len(),
            p.length_ratio,
            path(&p.source.joints, &owner.source_bones),
            path(&p.target.joints, &owner.trusted.bones)
        );
        if p.source.boundary == Boundary::TopologyConflict
            || p.target.boundary == Boundary::TopologyConflict
        {
            line.push_str("\nAncestry differs: review geometry only; do not interpolate this as a directed spine.");
        }
        if let Some(angle) = p.target.max_motion_radians {
            line.push_str(&format!(
                "\nTarget authored key excursion ≤ {:.1}° (not a limit).",
                angle.to_degrees()
            ));
        }
        lines.push(line);
    }
    for (role, reason) in review.refusals {
        lines.push(format!(
            "{}: {reason:?}. Confirm a distinct compatible root or review the branch manually.",
            functional_role(role).1
        ));
    }
    if let Some(f) = review.frame_candidate {
        lines.push(format!("Candidate anatomical registration: {:?}. Confirm the side, up and forward frame independently before use.",f.parity));
    }
    let total = review.outside_proposed_paths.len();
    let mapped = review
        .outside_proposed_paths
        .iter()
        .filter(|&&i| {
            owner
                .mapping
                .report
                .pairs
                .iter()
                .any(|p| p.target as usize == i)
        })
        .count();
    let outside = review
        .outside_proposed_paths
        .iter()
        .take(24)
        .map(|&i| owner.trusted.bones[i].display_name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    lines.push(format!("{total} target joints outside proposed paths ({mapped} already mapped). Accessories may intentionally remain outside. {outside}{}",if total>24{" …"}else{""}));
    lines.extend(semantic_review_text(owner));
    lines
}
fn configure_local_browser(dlg: &gtk::FileChooserDialog, last: Option<&PathBuf>) {
    dlg.set_modal(true);
    dlg.set_default_size(850, 580);
    let home = std::env::var_os("M2M_UI_FILE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(gtk::glib::home_dir);
    if home != gtk::glib::home_dir() {
        let _ = dlg.add_shortcut_folder(&gtk::gio::File::for_path(&home));
    }
    let initial = last.filter(|p| p.is_dir()).cloned().unwrap_or(home);
    let _ = dlg.set_current_folder(Some(&gtk::gio::File::for_path(initial)));
}
enum Work {
    Open(u64, crate::file_access::InputFiles, SkeletonType),
    OpenManaged(u64, PrivateClip, String, String, SkeletonType),
    Bake(u64, Box<NativeRetarget>, usize, f64),
    EvaluateSeam(
        u64,
        Box<NativeRetarget>,
        crate::retarget_seam_review::SeamScope,
        m2m_document::seam_review_wire::Evaluation,
    ),
    Export(
        u64,
        Box<NativeRetarget>,
        Vec<(usize, bool)>,
        f64,
        bool,
        bool,
        bool,
        Option<String>,
    ),
}
enum Reply {
    Opened(u64, Box<NativeRetarget>, String, Option<String>),
    Baked(
        u64,
        Box<NativeRetarget>,
        usize,
        f64,
        Box<Result<RetargetBake, String>>,
    ),
    Exported(u64, Box<NativeRetarget>, Result<Vec<u8>, String>),
    EvaluatedSeam(u64, Box<NativeRetarget>, Result<Value, String>),
    Error(u64, String),
}
const SEAM_JOB_RETENTION: std::time::Duration = std::time::Duration::from_secs(120);
const SEAM_JOB_RUN_BUDGET: std::time::Duration = std::time::Duration::from_secs(600);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SeamJobPhase {
    Pending,
    Cancelling,
    Complete,
    Cancelled,
}
/// A single session-bound, bounded private report; no model/file capability.
/// The worker owns the actual original model only until its reply returns.
struct McpSeamJob {
    id: u64,
    session: String,
    token: String,
    revision: u64,
    started: Instant,
    finished: Option<Instant>,
    phase: SeamJobPhase,
    report: Option<Result<Value, String>>,
    delivered: bool,
}
impl McpSeamJob {
    fn new(id: u64, session: String, token: String, revision: u64) -> Self {
        Self {
            id,
            session,
            token,
            revision,
            started: Instant::now(),
            finished: None,
            phase: SeamJobPhase::Pending,
            report: None,
            delivered: false,
        }
    }
    fn authorized(&self, session: &str, token: &str, id: u64) -> bool {
        self.session == session && self.token == token && self.id == id
    }
    fn cancel(&mut self) {
        match self.phase {
            SeamJobPhase::Pending => self.phase = SeamJobPhase::Cancelling,
            SeamJobPhase::Complete => {
                self.phase = SeamJobPhase::Cancelled;
                self.report = None;
                self.finished = Some(Instant::now());
            }
            _ => {}
        }
    }
    fn finish(&mut self, result: Result<Value, String>) {
        self.finished = Some(Instant::now());
        if self.phase == SeamJobPhase::Cancelling {
            self.phase = SeamJobPhase::Cancelled;
            self.report = None;
        } else {
            self.phase = SeamJobPhase::Complete;
            self.report = Some(result);
        }
    }
    fn receipt(&mut self) -> Value {
        let mut v = match self.phase {
            SeamJobPhase::Pending => json!({"mode":"private_candidate_job","job_status":"pending"}),
            SeamJobPhase::Cancelling => {
                json!({"mode":"private_candidate_job","job_status":"cancelling","note":"Cancellation requested; original owner is restored when the bounded worker returns."})
            }
            SeamJobPhase::Cancelled => {
                self.delivered = true;
                json!({"mode":"private_candidate_job","job_status":"cancelled","candidate_discarded":true})
            }
            SeamJobPhase::Complete => {
                self.delivered = true;
                match self.report.as_ref() {
                    Some(Ok(report)) => {
                        let mut result = report.clone();
                        result["job_status"] = json!(if report["status"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("refused"))
                        {
                            "refused"
                        } else {
                            "complete"
                        });
                        result
                    }
                    Some(Err(e)) => {
                        json!({"mode":"private_candidate_quality","job_status":"refused","status":"refused","reason":e,"candidate_discarded":true,"actual_gap_stretch_measured":false,"post_serialization_measured":false,"repair_available":false})
                    }
                    None => {
                        json!({"mode":"private_candidate_job","job_status":"refused","status":"refused","reason":"Missing worker receipt"})
                    }
                }
            }
        };
        v["job_id"] = json!(self.id);
        v["state_token"] = json!(self.token);
        v["applied"] = json!(false);
        v
    }
}
struct State {
    owner: Option<Box<NativeRetarget>>,
    prepared: Option<NativeRig>,
    doc: Option<Rc<RetargetBake>>,
    ordinary_source: Option<usize>,
    listing_active: bool,
    arm: f64,
    export_result: Option<Result<Vec<u8>, String>>,
    seam_result: Option<Result<Value, String>>,
    mcp_seam_job: Option<McpSeamJob>,
    current: Option<usize>,
    revision: u64,
    rendered: Option<(u64, f32)>,
    render_error: Option<(u64, String)>,
    job: u64,
    cancelled_job: bool,
    job_error: Option<(u64, String)>,
    dialog_open: bool,
    region_review: Rc<RefCell<Option<Value>>>,
    last_import_dir: Option<PathBuf>,
    play_epoch: u64,
    path: Option<PathBuf>,
    generation: u64,
    pending: bool,
    time: f64,
    playing: bool,
    clock: Instant,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    orthographic: bool,
    bones: bool,
    wire: bool,
}
impl State {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.rendered = None;
        self.render_error = None;
    }
    fn active_source(&self) -> Option<&crate::source_animation::SourceAnimation> {
        let src = self.owner.as_ref()?.source_animation.as_ref()?;
        (!self.listing_active && self.prepared.as_ref() == Some(&src.prepared)).then_some(src)
    }
    fn active_skeletal(&self) -> Option<&crate::retarget::OriginalSkeletalTake> {
        if self.listing_active {
            return None;
        }
        self.owner
            .as_ref()?
            .original_skeletal_takes
            .get(self.ordinary_source?)
    }
    fn original_active(&self) -> bool {
        self.active_source().is_some() || self.active_skeletal().is_some()
    }
    fn original_name(&self) -> Option<&str> {
        self.active_source()
            .map(|s| s.name.as_str())
            .or_else(|| self.active_skeletal().map(|s| s.name.as_str()))
    }
    fn original_track_count(&self) -> Option<u32> {
        self.active_source()
            .map(|s| s.track_count)
            .or_else(|| self.active_skeletal().map(|s| s.track_count))
    }
    fn playback_duration(&self) -> Option<f64> {
        self.doc
            .as_ref()
            .map(|d| d.clip.duration_seconds)
            .or_else(|| self.active_source().map(|s| s.duration))
            .or_else(|| self.active_skeletal().map(|s| s.duration))
    }
    fn toggle_source_preview(&mut self, selected: usize) -> Result<bool, String> {
        if self.pending || self.dialog_open || self.listing_active {
            return Err("Original source preview is unavailable in this stage".into());
        }
        let owner = self.owner.as_ref().ok_or("No original source take")?;
        if let Some(prepared) = owner.source_animation.as_ref().map(|x| x.prepared.clone()) {
            let active = self.active_source().is_some();
            self.reset_bake();
            if !active {
                self.prepared = Some(prepared);
            }
            return Ok(!active);
        }
        let take = owner
            .original_skeletal_takes
            .get(selected)
            .ok_or("Choose an original source take")?;
        if let Some(reason) = take.refusal() {
            return Err(reason.to_owned());
        }
        let same = self.ordinary_source == Some(selected);
        self.reset_bake();
        if !same {
            self.ordinary_source = Some(selected);
        }
        Ok(!same)
    }
    fn reset_bake(&mut self) {
        if let Some(owner) = &self.owner {
            self.prepared = Some(owner.prepared.clone());
        }
        self.doc = None;
        self.ordinary_source = None;
        self.current = None;
        self.time = 0.;
        self.playing = false;
        self.clock = Instant::now();
        self.revision = self.revision.wrapping_add(1);
        self.invalidate();
    }
    fn begin(&mut self, job: u64) {
        self.job = job;
        self.pending = true;
        self.cancelled_job = false;
        self.job_error = None;
        self.export_result = None;
        self.seam_result = None;
    }
    fn enter_listing(&mut self) -> Result<(), String> {
        if self.pending
            || self.dialog_open
            || self.listing_active
            || self.owner.as_ref().is_none_or(|o| !o.can_continue())
        {
            return Err("Valid actual bone mapping required".into());
        }
        // A stale adaptive policy is an explicit refusal, never legacy fallback.
        self.owner
            .as_ref()
            .ok_or("Actual target required")?
            .adaptive_chains()?;
        self.listing_active = true;
        self.arm = 0.;
        // Installed listing begins empty: no auto-play after Continue.
        self.reset_bake();
        Ok(())
    }
    fn prune_seam_jobs(&mut self) {
        let Some(j) = self.mcp_seam_job.as_mut() else {
            return;
        };
        if j.finished.is_some_and(|t| t.elapsed() > SEAM_JOB_RETENTION) {
            self.mcp_seam_job = None;
            return;
        }
        if j.phase == SeamJobPhase::Pending && j.started.elapsed() > SEAM_JOB_RUN_BUDGET {
            j.cancel();
            if self.pending && self.job == j.id {
                self.cancelled_job = true;
            }
        }
    }
    fn cancel_mcp_seam_session(&mut self, session: &str) {
        if let Some(j) = self.mcp_seam_job.as_mut().filter(|j| j.session == session) {
            j.cancel();
            // Disconnected/explicitly ended session cannot collect a later
            // receipt. Do not retain an orphan result or block future jobs.
            j.delivered = true;
            if self.pending && self.job == j.id {
                self.cancelled_job = true;
            }
        }
    }
    fn start_seam_evaluation(
        &mut self,
        sender: &SyncSender<Work>,
        scope: crate::retarget_seam_review::SeamScope,
        request: m2m_document::seam_review_wire::Evaluation,
        from_dialog: bool,
    ) -> Result<u64, String> {
        if self.pending || self.listing_active || self.dialog_open != from_dialog {
            return Err("Native Retarget seam evaluation busy or wrong stage".into());
        }
        request.validate().map_err(str::to_owned)?;
        let owner = self.owner.take().ok_or("No actual target")?;
        let job = self.job.wrapping_add(1);
        match sender.try_send(Work::EvaluateSeam(job, owner, scope, request)) {
            Ok(()) => {
                self.begin(job);
                Ok(job)
            }
            Err(
                std::sync::mpsc::TrySendError::Full(Work::EvaluateSeam(_, owner, _, _))
                | std::sync::mpsc::TrySendError::Disconnected(Work::EvaluateSeam(_, owner, _, _)),
            ) => {
                self.owner = Some(owner);
                Err("Native Retarget worker busy".into())
            }
            Err(_) => unreachable!(),
        }
    }
    fn start_export(
        &mut self,
        sender: &SyncSender<Work>,
        indices: Vec<(usize, bool)>,
        full: bool,
        mixamo: bool,
        native_fbx: bool,
        managed_fbx_preset: Option<String>,
    ) -> Result<u64, String> {
        if self.pending
            || self.dialog_open
            || !self.listing_active
            || indices.is_empty()
            || indices.len() > 16
        {
            return Err("Native Retarget export unavailable or busy".into());
        }
        let owner = self.owner.take().ok_or("No actual target")?;
        let job = self.job.wrapping_add(1);
        let arm = self.arm;
        match sender.try_send(Work::Export(
            job,
            owner,
            indices,
            arm,
            full,
            mixamo,
            native_fbx,
            managed_fbx_preset,
        )) {
            Ok(()) => {
                self.begin(job);
                Ok(job)
            }
            Err(
                std::sync::mpsc::TrySendError::Full(Work::Export(_, owner, _, _, _, _, _, _))
                | std::sync::mpsc::TrySendError::Disconnected(Work::Export(
                    _,
                    owner,
                    _,
                    _,
                    _,
                    _,
                    _,
                    _,
                )),
            ) => {
                self.owner = Some(owner);
                Err("Retarget worker busy".into())
            }
            Err(_) => unreachable!(),
        }
    }
    fn start_bake(
        &mut self,
        sender: &SyncSender<Work>,
        index: usize,
        arm: f64,
    ) -> Result<u64, String> {
        if self.pending || self.dialog_open {
            return Err("Native Retarget is busy".into());
        }
        let owner = self.owner.take().ok_or("No actual target rig")?;
        let job = self.job.wrapping_add(1);
        match sender.try_send(Work::Bake(job, owner, index, arm)) {
            Ok(()) => {
                self.begin(job);
                Ok(job)
            }
            Err(
                std::sync::mpsc::TrySendError::Full(Work::Bake(_, owner, _, _))
                | std::sync::mpsc::TrySendError::Disconnected(Work::Bake(_, owner, _, _)),
            ) => {
                self.owner = Some(owner);
                Err("Native Retarget worker is busy".into())
            }
            Err(_) => unreachable!(),
        }
    }
}
pub struct RetargetView {
    pub root: gtk::Box,
    pub authority: RetargetAuthority,
}
struct SourceChoice {
    family: SkeletonType,
    bones: Vec<AnimationBone>,
    fingerprint: String,
    clips: Arc<Vec<crate::catalog::Clip>>,
}
fn source_choice(assets: &Assets, family: SkeletonType) -> Result<SourceChoice, String> {
    let clips = Arc::new(assets.clips(family, PreviewTheme::Dark)?);
    let representative = clips
        .iter()
        .find(|c| c.id == "Idle_A")
        .or(clips.first())
        .ok_or("Source rig has no clips")?;
    let (_, source) = crate::retarget::qualified_source(assets, family, representative)?;
    Ok(SourceChoice {
        family,
        bones: source.rig.bones,
        fingerprint: source.rig.fingerprint,
        clips,
    })
}
#[derive(Clone)]
pub struct RetargetAuthority {
    state: Rc<RefCell<State>>,
    choice: Rc<RefCell<SourceChoice>>,
    assets: Arc<Assets>,
    families: Arc<Vec<(SkeletonType, String)>>,
    source_dropdown: gtk::DropDown,
    sender: SyncSender<Work>,
    upload: Rc<RefCell<ManagedIncoming>>,
    refresh: Rc<dyn Fn()>,
    hint: gtk::Label,
    filename: gtk::Label,
    status: gtk::Label,
    observations: crate::app_state::Observations,
}
impl RetargetAuthority {
    pub fn cancel_session(&self, session: &str) {
        self.upload.borrow_mut().cancel_session(session);
        self.state.borrow_mut().cancel_mcp_seam_session(session);
    }
    pub fn busy(&self) -> bool {
        self.upload.borrow_mut().active()
            || self.state.borrow().pending
            || self.state.borrow().dialog_open
    }
    fn value(&self, listing: Option<(usize, usize)>) -> Value {
        let upload = self.upload.borrow_mut().active();
        let s = self.state.borrow();
        let owner = s.owner.as_ref();
        let choice = self.choice.borrow();
        let source_bones = choice
            .bones
            .iter()
            .map(|b| b.display_name.as_str())
            .collect::<Vec<_>>();
        let target_bones = owner
            .map(|o| {
                o.trusted
                    .bones
                    .iter()
                    .map(|b| b.display_name.as_str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mappings=owner.map(|o|{let mut p=o.mapping.report.pairs.iter().map(|r|json!({"target_bone":o.trusted.bones[r.target as usize].display_name,"source_bone":o.source_bones[r.source as usize].display_name})).collect::<Vec<_>>();p.sort_by(|a,b|a["target_bone"].as_str().cmp(&b["target_bone"].as_str()));p}).unwrap_or_default();
        let target_joints = owner
            .map(|o| {
                o.trusted
                    .bones
                    .iter()
                    .map(|b| {
                        json!({
                            "id":b.id,"display_name":b.display_name,"index":b.index
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let motion_plan = owner.map(|o| o.motion_limits().map(motion_ui::plan_json));
        let motion_limits = motion_plan
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .cloned()
            .unwrap_or_else(|| json!([]));
        let adaptive_plan = owner
            .map(|o| adaptive_ui::plan_value(o))
            .unwrap_or(Value::Null);
        let fp = owner.map(|o| o.trusted.rig.fingerprint.as_str());
        let current = s.current.map(|i| choice.clips[i].id.as_str());
        let catalog_revision = crate::display_adjustment::sha(
            &serde_json::to_vec(&json!([choice.fingerprint, s.revision, current, s.arm]))
                .expect("bounded listing identity"),
        );
        let identity = json!({"catalog_revision":catalog_revision,"current_playing_id":current,"arm_extension":s.arm,"active":s.listing_active});
        let token = crate::display_adjustment::sha(
            &serde_json::to_vec(&json!([
                choice.fingerprint,
                fp,
                mappings,
                motion_limits,
                adaptive_plan,
                s.revision,
                s.listing_active,
                s.arm,
                current
            ]))
            .expect("bounded native state identity"),
        );
        let mut result = json!({"state_token":token,"page":"retarget","source_type":choice.family.key(),"source_ready":true,"source_loading":false,"target_fingerprint":fp,"listing_identity":s.listing_active.then_some(identity.clone()),"target_ready":owner.is_some(),"target_work":s.path.is_some()||s.pending||s.dialog_open,"upload_pending":upload,"listing_active":s.listing_active,"source_bones":source_bones,"target_bones":target_bones,"mappings":mappings,"identical_rigs":owner.is_some_and(|o|o.identical_rigs()),"root_correction_x_degrees":0.,"source_rigs":self.families.iter().map(|(f,n)|json!({"id":f.key(),"name":n})).collect::<Vec<_>>(),"native_pending":s.pending});
        if s.dialog_open && !s.pending && !s.listing_active {
            if let Some(review) = s.region_review.borrow().as_ref() {
                if review["job"] == json!(s.job) && review["revision"] == json!(s.revision) {
                    result["source_face_review"] = review.clone();
                }
            }
        }
        result["target_joints"] = json!(target_joints);
        // Keep the existing source_type contract, but identify its authority.
        result["source_type_role"] = json!("retarget_library_not_imported_anatomy");
        result["active_motion_authority"] = json!(if s.original_active() {
            "imported_original_take"
        } else if s.doc.is_some() {
            "retargeted_library_clip"
        } else {
            "bind_pose"
        });
        result["library_mapping_applied_to_active_playback"] =
            json!(!s.original_active() && s.doc.is_some());
        if let Some(o) = owner {
            let r = &o.reference_family_review;
            result["reference_family_review"] = json!({
                "method":"exact_named_reference_joint_parent_subgraph",
                "matches":r.exact_matches.iter().map(|(f,n)|json!({"family":f.key(),"reference_joint_count":n})).collect::<Vec<_>>(),
                "unavailable":r.unavailable.iter().map(|(f,e)|json!({"family":f.key(),"reason":e})).collect::<Vec<_>>(),
                "unique_reference_family":r.unique().map(|(f,_)|f.key()),
                "note":"Exact stock identity evidence only; no inferred anatomy, no automatic source change, no mapping of extra branches."
            });
        }
        if let (Some(o), Some(take)) = (owner, s.active_skeletal()) {
            let authored = take.local_track_joint_ids();
            result["original_local_track_coverage"] = json!({
                "authored_joint_count":authored.len(),
                "target_joint_count":o.trusted.bones.len(),
                "joints":o.trusted.bones.iter().map(|b|json!({
                    "id":b.id,"display_name":b.display_name,
                    "original_local_track":authored.contains(&b.id),
                    "library_mapped":o.mapping.report.pairs.iter().any(|p|usize::from(b.index)==p.target as usize)
                })).collect::<Vec<_>>(),
                "note":"Authored local channel presence, not a measured excursion; unmapped joints may have their own channels or inherit ancestor motion."
            });
        }
        result["motion_limits"] = motion_limits;
        result["adaptive_policy"] = owner
            .map(|o| adaptive_ui::state_value(o))
            .unwrap_or(Value::Null);

        if let Some(Err(e)) = motion_plan {
            result["motion_policy_refusal"] = json!(e);
        }
        // Observe the actual accepted GPU overlay, never claim a requested
        // mapping color while the worker still has an older generation.
        if let Some((_, time)) = s.rendered.filter(|(g, _)| *g == s.generation) {
            if let Some(observation) = self.observations.get("Use Your Rigged Model") {
                if observation.render.time == time {
                    if let Some(slots) = &observation.render.mapped_joint_slots {
                        result["mapping_overlay"] = json!({
                            "mode":"target_joint_endpoint", "generation":s.generation,
                            "mapped_target_slots":slots,
                            "mapped_target_names":slots.iter().filter_map(|&i|observation.render.bone_names.get(i)).collect::<Vec<_>>(),
                            "mapped_color":"#0e9747", "unmapped_color":"#ff0000"
                        });
                    }
                }
            }
        }
        if let Some(o) = owner.filter(|_| !s.listing_active && !s.pending) {
            match o.mapping_review() {
                Ok(review) => {
                    let source_name = |i: usize| o.source_bones[i].display_name.as_str();
                    let target_name = |i: usize| o.trusted.bones[i].display_name.as_str();
                    result["mapping_review"] = json!({
                        "unmapped_target_count":review.unmapped_targets,
                        "unused_source_count":review.unused_sources,
                        "reused_sources":review.reused_sources.iter().map(|&i|source_name(i)).collect::<Vec<_>>(),
                        "ancestry_differences":review.ancestry.iter().map(|r|json!({
                          "target_bone":target_name(r.target),
                          "source_bone":source_name(r.source),
                          "target_ancestor":r.target_ancestor.map(target_name),
                          "source_for_target_ancestor":r.source_for_target_ancestor.map(source_name),
                          "source_ancestor":r.source_ancestor.map(source_name)
                        })).collect::<Vec<_>>(),
                        "note":"Review structural differences; adapted anatomy and unmatched accessory joints can be intentional."
                    });
                }
                Err(e) => result["mapping_review_refusal"] = json!(e),
            }
            // This is a route/scheduled-write readout, deliberately separate
            // from mapping_overlay's accepted green/red correspondence state.
            let coverage = match o.motion_coverage() {
                Ok(coverage) => {
                    let source_name = |i: usize| o.source_bones[i].display_name.as_str();
                    let target_name = |i: usize| o.trusted.bones[i].display_name.as_str();
                    use m2m_retarget_map::adaptive_delta::RotationDriver;
                    if let Some(rows) = coverage.human {
                        let scheduled = rows
                            .iter()
                            .filter(|r| r.rotation != RotationDriver::None)
                            .count();
                        let ignored = rows
                            .iter()
                            .filter(|r| {
                                r.mapped_source.is_some()
                                    && r.rotation == RotationDriver::None
                                    && r.pelvis_translation.is_none()
                            })
                            .collect::<Vec<_>>();
                        json!({
                            "route":coverage.route.key(),
                            "scheduled_rotation_count":scheduled,
                            "mapped_not_scheduled_count":ignored.len(),
                            "mapped_not_scheduled":ignored.iter().map(|r|target_name(r.target)).collect::<Vec<_>>(),
                            "inherited_only_count":rows.iter().filter(|r|r.rotation==RotationDriver::None && r.pelvis_translation.is_none() && r.driven_ancestor.is_some()).count(),
                            "rows":rows.iter().map(|r|json!({
                                "target_bone":target_name(r.target),
                                "mapped_source":r.mapped_source.map(source_name),
                                "rotation_driver":match r.rotation {
                                    RotationDriver::None => Value::Null,
                                    RotationDriver::Direct{source} => json!({"kind":"direct","source":source_name(source)}),
                                    RotationDriver::SpineEnds{first,last} => json!({"kind":"spine_ends","first":source_name(first),"last":source_name(last)}),
                                },
                                "translation_source":r.pelvis_translation.map(source_name),
                                "driven_ancestor":r.driven_ancestor.map(target_name),
                            })).collect::<Vec<_>>(),
                            "note":"Scheduled local writes and structural inheritance only; not measured clip motion, deformation quality or complete anatomical correspondence."
                        })
                    } else {
                        json!({
                            "route":coverage.route.key(),
                            "direct_eligible_count":coverage.direct_eligible.len(),
                            "direct_eligible":coverage.direct_eligible.iter().map(|&(t,s)|json!({"target_bone":target_name(t),"source_bone":source_name(s)})).collect::<Vec<_>>(),
                            "note":"Direct route eligibility only; actual writes depend on channels present in a selected source clip."
                        })
                    }
                }
                Err(e) => json!({"refusal":e}),
            };
            // Preserve a separate receipt even if the existing topology review refused.
            if let Some(review) = result.get_mut("mapping_review") {
                review["motion_coverage"] = coverage;
            } else {
                result["motion_coverage"] = coverage;
            }
            result["functional_chain_review"] = functional_review_value(o);
            result["semantic_anchor_review"] = semantic_review_value(o);
            match o.chain_suggestions() {
                Ok(items) => {
                    result["chain_suggestions"] = json!(items
                        .iter()
                        .map(|p| json!({
                            "source_bone": o.source_bones[p.source].display_name,
                            "target_bone": o.trusted.bones[p.target].display_name,
                            "kind": match p.kind {
                                m2m_retarget_map::adaptive_chain::SuggestionKind::OpenEndpoint => "topology_endpoint",
                                m2m_retarget_map::adaptive_chain::SuggestionKind::InteriorArc => "interior_arc",
                                m2m_retarget_map::adaptive_chain::SuggestionKind::BilateralHub => "bilateral_hub",
                                m2m_retarget_map::adaptive_chain::SuggestionKind::MirroredCounterpart => "mirrored_counterpart",
                                m2m_retarget_map::adaptive_chain::SuggestionKind::AxialInterior => "axial_interior",
                                m2m_retarget_map::adaptive_chain::SuggestionKind::AxialBranchStart => "axial_branch_start",
                            },
                    "normalized_arc_error": (p.kind == m2m_retarget_map::adaptive_chain::SuggestionKind::InteriorArc).then_some(p.arc_error)
                        }))
                        .collect::<Vec<_>>())
                }
                Err(e) => result["chain_suggestion_refusal"] = json!(e),
            }
        }
        if let Some(o) = owner.filter(|_| !s.listing_active && !s.pending) {
            result["chain_coverage_input"] = crate::chain_coverage_ui::catalog_value(o);
        }
        if let Some(source) = owner.and_then(|o| o.source_animation.as_ref()) {
            result["original_animation"] = json!({"name":source.name,"duration_seconds":source.duration,"active":s.active_source().is_some(),"time_seconds":s.active_source().and_then(|_|s.rendered.map(|(_,t)|t)),"playing":s.active_source().is_some()&&s.playing});
        }
        if let Some(owner) = owner.filter(|o| !o.original_skeletal_takes.is_empty()) {
            result["original_takes"] = json!(owner.original_skeletal_takes.iter().enumerate().map(|(i,t)|
                json!({"index":i,"name":t.name,"duration_seconds":t.duration,"track_count":t.track_count,"refusal":t.refusal()})).collect::<Vec<_>>());
            if let Some(take) = s.active_skeletal() {
                result["original_animation"] = json!({"name":take.name,"duration_seconds":take.duration,"active":true,
                    "time_seconds":s.rendered.map(|(_,t)|t),"playing":s.playing,"index":s.ordinary_source});
                // Catalog bones deliberately report bind rest, not live local
                // pose. Publish the exact accepted frame witness separately;
                // never return a previous clip or pre-scrub frame as current.
                if let Some((generation, time)) = s.rendered.filter(|(g, _)| *g == s.generation) {
                    if let Some(observation) = self.observations.get("Use Your Rigged Model") {
                        if generation == s.generation
                            && observation.active_animation.as_deref()
                                == Some(&format!("original:{}", take.name))
                            && observation.render.time == time
                        {
                            if let Some(bones) = observation
                                .render
                                .editor_bones
                                .as_ref()
                                .filter(|b| b.len() == owner.trusted.bones.len())
                            {
                                result["original_pose"] = json!({"time_seconds":time,"bones":bones.iter().zip(&owner.trusted.bones).map(|(frame,bone)|json!({
                                    "id":bone.id,"display_name":bone.display_name,"index":bone.index,
                                    "local_position":frame.local.position,"local_quaternion":frame.local.quaternion,"local_scale":frame.local.scale
                                })).collect::<Vec<_>>()});
                            }
                        }
                    }
                }
            } else {
                result["original_animation"] =
                    json!({"active":false,"time_seconds":null,"playing":false});
            }
        }
        if let Some((offset, limit)) = listing {
            let playback = if let Some(doc) = &s.doc {
                json!({"clip_name":doc.clip.name,"duration_seconds":doc.clip.duration_seconds,"time_seconds":s.rendered.map(|(_,t)|t),"playing":s.playing,
                    "motion_reports":(!s.pending).then(||motion_ui::applied_json(doc.motion_reports())),
                    "adaptive_bake":(!s.pending).then(||adaptive_ui::bake_value(doc))})
            } else {
                json!({"clip_name":null,"duration_seconds":null,"time_seconds":null,"playing":false})
            };
            let obj = result.as_object_mut().unwrap();
            obj.extend(identity.as_object().unwrap().clone());
            obj.extend(json!({"playback":playback,"total":choice.clips.len(),"offset":offset,"next_offset":(offset.saturating_add(limit)<choice.clips.len()).then_some(offset.saturating_add(limit)),"entries":choice.clips.iter().skip(offset).take(limit).map(|c|json!({"id":c.id,"name":c.label,"state":"ready"})).collect::<Vec<_>>()}).as_object().unwrap().clone());
        }
        result
    }
    fn change_source(&self, family: SkeletonType) -> Result<(), String> {
        if self.choice.borrow().family == family {
            return Ok(());
        }
        if self.busy() || self.state.borrow().path.is_some() || self.state.borrow().owner.is_some()
        {
            return Err("Select source before importing target".into());
        }
        let choice = source_choice(&self.assets, family)?;
        *self.choice.borrow_mut() = choice;
        {
            let mut s = self.state.borrow_mut();
            s.arm = 0.;
            s.reset_bake();
        }
        if let Some(i) = self.families.iter().position(|(f, _)| *f == family) {
            self.source_dropdown.set_selected(i as u32);
        }
        (self.refresh)();
        self.status.set_text("Native retarget source ready");
        Ok(())
    }
    fn restore_empty(&self, s: &mut State) {
        s.owner = None;
        s.path = None;
        s.prepared = None;
        s.listing_active = false;
        s.arm = 0.;
        s.reset_bake();
        self.hint.set_visible(true);
        self.filename.set_text("No model selected");
        self.observations.clear("Use Your Rigged Model");
    }
    pub fn dispatch(&self, req: &AuthoringRequest) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        self.state.borrow_mut().prune_seam_jobs();
        let p = &req.payload;
        if req.operation == Op::RetargetSeamReview && p.get("job").is_some_and(|v| !v.is_null()) {
            use m2m_document::seam_review_wire::{JobAction, Request};
            let args = match serde_json::from_value::<Request>(p.clone()) {
                Ok(v) => v,
                Err(e) => return fail(E::BadRequest, &e.to_string()),
            };
            if let Err(e) = args.validate() {
                return fail(E::BadRequest, e);
            }
            let Some(control) = args.job else {
                return fail(E::BadRequest, "Private seam job control required");
            };
            let (phase, revision) = {
                let s = self.state.borrow();
                let Some(j) = s.mcp_seam_job.as_ref() else {
                    return fail(E::StaleRevision, "Unknown or expired private seam job");
                };
                if !j.authorized(&req.session_id, &args.expected_state_token, control.job_id) {
                    return fail(E::StaleRevision, "Unknown or stale private seam job");
                }
                if s.revision != j.revision || s.job != j.id {
                    return fail(
                        E::StaleRevision,
                        "Original Retarget state changed; private result unavailable",
                    );
                }
                (j.phase, j.revision)
            };
            if matches!(phase, SeamJobPhase::Complete | SeamJobPhase::Cancelled)
                && self.value(None)["state_token"].as_str()
                    != Some(args.expected_state_token.as_str())
            {
                return fail(
                    E::StaleRevision,
                    "Original Retarget authority changed during private job",
                );
            }
            let mut s = self.state.borrow_mut();
            if s.revision != revision || s.job != control.job_id {
                return fail(E::StaleRevision, "Original Retarget state changed");
            }
            let pending = s.pending;
            let j = s.mcp_seam_job.as_mut().expect("validated private seam job");
            if control.action == JobAction::Cancel {
                j.cancel();
            }
            let cancelled = matches!(j.phase, SeamJobPhase::Cancelling) && pending;
            let receipt = j.receipt();
            if cancelled {
                s.cancelled_job = true;
            }
            return D::Immediate(req.success_response(receipt));
        }
        let now = self.value(None);
        match req.operation {
            Op::RetargetState => return D::Immediate(req.success_response(now)),
            Op::RetargetListingState => {
                if now["listing_active"] != true {
                    return fail(E::RigUnavailable, "Open the native Retarget listing");
                }
                let offset = p["offset"].as_u64().unwrap_or(0);
                let limit = p["limit"].as_u64().unwrap_or(24);
                if offset > 10_000 || !(1..=100).contains(&limit) {
                    return fail(E::BadRequest, "Invalid bounded listing page");
                }
                return D::Immediate(
                    req.success_response(self.value(Some((offset as usize, limit as usize)))),
                );
            }
            Op::RiggingImportAbort => {
                return D::Immediate(
                    req.success_response(json!({"released":self.upload.borrow_mut().abort(req)})),
                )
            }
            Op::RiggingImportChunk => {
                return D::Immediate(match self.upload.borrow_mut().chunk(req) {
                    Ok(v) => req.success_response(v),
                    Err((e, m)) => req.error_response(req.error(e, &m)),
                })
            }
            Op::RiggingImportBegin => {
                if p.get("rerig_geometry")
                    .is_some_and(|v| v.as_bool() != Some(false))
                {
                    return fail(E::BadRequest, "Geometry re-rig is only available in Use Your Model; Retarget preserves the source skin");
                }
                if now["target_work"] == true
                    || now["listing_active"] == true
                    || self.observations.interacting("Use Your Rigged Model")
                {
                    return fail(E::SessionConflict, "Source ready and target empty required");
                }
                return D::Immediate(
                    match self
                        .upload
                        .borrow_mut()
                        .begin(req, now["state_token"].as_str().unwrap())
                    {
                        Ok(v) => req.success_response(v),
                        Err((e, m)) => req.error_response(req.error(e, &m)),
                    },
                );
            }
            Op::RiggingImportFinish => {
                if now["target_work"] == true || now["listing_active"] == true {
                    return fail(E::SessionConflict, "Existing target work is protected");
                }
                let input = match self.upload.borrow_mut().take(
                    req,
                    now["state_token"].as_str().unwrap(),
                    m2m_document::managed_glb::ImportKind::Model,
                ) {
                    Ok(x) => x,
                    Err((e, m)) => return fail(e, &m),
                };
                let private = match PrivateClip::new_for_import(&input.bytes, input.format) {
                    Ok(x) => x,
                    Err(e) => return fail(E::InvalidDocument, &e),
                };
                let sha = input.metadata.sha256;
                let name = input.metadata.file_name;
                let mut s = self.state.borrow_mut();
                let job = s.job.wrapping_add(1);
                if self
                    .sender
                    .try_send(Work::OpenManaged(
                        job,
                        private,
                        name,
                        sha.clone(),
                        self.choice.borrow().family,
                    ))
                    .is_err()
                {
                    return fail(E::SessionConflict, "Native target loader busy");
                }
                s.begin(job);
                drop(s);
                let a = self.clone();
                let r = req.clone();
                return D::Deferred(Box::new(move |cancel| {
                    let mut s = a.state.borrow_mut();
                    if s.job != job {
                        return (!cancel).then(|| {
                            r.error_response(
                                r.error(E::SessionConflict, "Target import superseded"),
                            )
                        });
                    }
                    if cancel {
                        if s.pending {
                            s.cancelled_job = true;
                        } else {
                            a.restore_empty(&mut s);
                            drop(s);
                            (a.refresh)();
                        }
                        return None;
                    }
                    if let Some((j, e)) = &s.job_error {
                        if *j == job {
                            return Some(r.error_response(r.error(E::InvalidDocument, e)));
                        }
                    }
                    if s.pending {
                        return None;
                    }
                    if let Some((g, e)) = &s.render_error {
                        if *g == s.generation {
                            let message = e.clone();
                            a.restore_empty(&mut s);
                            drop(s);
                            (a.refresh)();
                            return Some(r.error_response(r.error(E::RigUnavailable, &message)));
                        }
                    }
                    if s.owner.is_none() || s.rendered.is_none_or(|(g, _)| g != s.generation) {
                        return None;
                    }
                    drop(s);
                    let mut data = a.value(None);
                    data["imported_sha256"] = json!(sha);
                    Some(r.success_response(data))
                }));
            }
            _ => {}
        }
        if p["expected_state_token"] != now["state_token"] {
            return fail(E::StaleRevision, "Read exact current native Retarget state");
        }
        if self.busy() || self.observations.interacting("Use Your Rigged Model") {
            return fail(
                E::SessionConflict,
                "Finish native Retarget input or job first",
            );
        }
        if req.operation == Op::RetargetSelectSource {
            if now["target_work"] == true {
                return fail(E::SessionConflict, "Select source before importing target");
            }
            let Some(family) = p["source_type"]
                .as_str()
                .and_then(SkeletonType::from_key)
                .filter(|f| self.families.iter().any(|(x, _)| x == f))
            else {
                return fail(E::BadRequest, "Unknown exact source rig");
            };
            return match self.change_source(family) {
                Ok(()) => D::Immediate(req.success_response(self.value(None))),
                Err(e) => fail(E::RigUnavailable, &e),
            };
        }
        if now["target_ready"] != true {
            return fail(E::RigUnavailable, "Actual skinned target is required");
        }
        if req.operation == Op::RetargetSeamReview {
            if now["listing_active"] == true {
                return fail(E::SessionConflict, "Return to mapping first");
            }
            let args = match serde_json::from_value::<m2m_document::seam_review_wire::Request>(
                p.clone(),
            ) {
                Ok(a) => a,
                Err(e) => return fail(E::BadRequest, &e.to_string()),
            };
            if let Err(e) = args.validate() {
                return fail(E::BadRequest, e);
            }
            if let Some(eval) = args.evaluate.clone() {
                let Some(scope) = args.scope.as_ref().map(crate::seam_review_ui::scope_native)
                else {
                    return fail(E::BadRequest, "Exact scope required");
                };
                // Reject stale exact source identity and unknown clips before accepting a job.
                {
                    let s = self.state.borrow();
                    let Some(owner) = s.owner.as_ref() else {
                        return fail(E::RigUnavailable, "Actual target required");
                    };
                    match crate::retarget_seam_review::seam_scopes(&owner.model) {
                        Ok(scopes) if scopes.contains(&scope) => {}
                        Ok(_) => return fail(E::StaleRevision, "Stale exact source seam scope"),
                        Err(e) => return fail(E::BadRequest, &e),
                    }
                    if s.mcp_seam_job.as_ref().is_some_and(|j| !j.delivered) {
                        return fail(
                            E::SessionConflict,
                            "Collect or expire the preceding private seam job receipt first",
                        );
                    }
                }
                if eval
                    .clip_ids
                    .iter()
                    .any(|id| !self.choice.borrow().clips.iter().any(|c| c.id == *id))
                {
                    return fail(E::BadRequest, "Unknown exact source clip");
                }
                let mut s = self.state.borrow_mut();
                let job = match s.start_seam_evaluation(&self.sender, scope, eval, false) {
                    Ok(j) => j,
                    Err(e) => return fail(E::SessionConflict, &e),
                };
                s.mcp_seam_job = Some(McpSeamJob::new(
                    job,
                    req.session_id.clone(),
                    args.expected_state_token,
                    s.revision,
                ));
                let v = s.mcp_seam_job.as_mut().expect("submitted job").receipt();
                return D::Immediate(req.success_response(v));
            }
            let s = self.state.borrow();
            let Some(owner) = s.owner.as_ref() else {
                return fail(E::RigUnavailable, "Actual target required");
            };
            return match crate::seam_review_ui::query(owner, &args) {
                Ok(report) => D::Immediate(req.success_response(report)),
                Err(e) => fail(
                    if e.starts_with("Stale") {
                        E::StaleRevision
                    } else {
                        E::BadRequest
                    },
                    &e,
                ),
            };
        }
        if req.operation == Op::RetargetChainCoverage {
            if now["listing_active"] == true {
                return fail(E::SessionConflict, "Return to mapping first");
            }
            let args = match serde_json::from_value::<m2m_document::chain_coverage_wire::Request>(
                p.clone(),
            ) {
                Ok(a) => a,
                Err(e) => return fail(E::BadRequest, &e.to_string()),
            };
            let request = match crate::chain_coverage_ui::from_wire(args) {
                Ok(r) => r,
                Err(e) => return fail(E::BadRequest, &e),
            };
            let s = self.state.borrow();
            let Some(owner) = s.owner.as_ref() else {
                return fail(E::RigUnavailable, "Actual target required");
            };
            return match crate::chain_coverage_ui::diagnose(owner, &request) {
                Ok(report) => {
                    D::Immediate(req.success_response(crate::chain_coverage_ui::report_value(
                        &report,
                        now["state_token"].as_str().unwrap_or_default(),
                    )))
                }
                Err(e) => fail(E::BadRequest, &e),
            };
        }
        match req.operation {
            Op::RetargetMotionEvidence => {
                if now["listing_active"] == true {
                    return fail(E::SessionConflict, "Return to mapping first");
                }
                let Ok(args) = serde_json::from_value::<motion_ui::EvidenceRequest>(p.clone())
                else {
                    return fail(E::BadRequest, "Exact motion evidence request required");
                };
                if !args.valid() {
                    return fail(
                        E::BadRequest,
                        "Distinct bounded take indices and target IDs required",
                    );
                }
                let s = self.state.borrow();
                let Some(owner) = s.owner.as_ref() else {
                    return fail(E::RigUnavailable, "Actual target required");
                };
                match owner.motion_evidence(&args.take_indices,&args.target_ids) {
                    Ok(rows)=>D::Immediate(req.success_response(json!({
                        "state_token":now["state_token"],"target_fingerprint":now["target_fingerprint"],
                        "rows":motion_ui::evidence_json(&rows),
                        "note":"Observed local motion only; no automatic limit, lock or geometry guarantee."
                    }))),
                    Err(e)=>fail(E::BadRequest,&e),
                }
            }
            Op::RetargetSetMotionLimits => {
                if now["listing_active"] == true {
                    return fail(E::SessionConflict, "Return to mapping first");
                }
                let Ok(args) = serde_json::from_value::<motion_ui::LimitsRequest>(p.clone()) else {
                    return fail(E::BadRequest, "Exact explicit motion limit plan required");
                };
                let plan = match args.into_plan() {
                    Ok(rows) => rows,
                    Err(e) => return fail(E::BadRequest, &e),
                };
                let outcome = self.state.borrow_mut().replace_motion_limits(plan);
                match outcome {
                    Ok(changed) => {
                        if changed {
                            (self.refresh)();
                            self.status.set_text(
                                "Motion plan applied; preview and export share the selected caps.",
                            );
                        }
                        D::Immediate(req.success_response(self.value(None)))
                    }
                    Err(e) => fail(E::BadRequest, &e),
                }
            }
            Op::RetargetSetAdaptiveChains => {
                if now["listing_active"] == true {
                    return fail(E::SessionConflict, "Return to mapping first");
                }
                let args = match serde_json::from_value::<m2m_document::adaptive_chain_wire::Request>(
                    p.clone(),
                ) {
                    Ok(a) => a,
                    Err(e) => return fail(E::BadRequest, &e.to_string()),
                };
                let result = self.state.borrow_mut().replace_adaptive_policy(args);
                match result {
                    Ok(changed) => {
                        if changed {
                            (self.refresh)();
                            self.status.set_text("Explicit adaptive policy updated; preview and export use the reviewed scope.");
                        }
                        D::Immediate(req.success_response(self.value(None)))
                    }
                    Err(e) => fail(E::BadRequest, &e),
                }
            }
            Op::RetargetAutoMap | Op::RetargetSetMapping => {
                if now["listing_active"] == true {
                    return fail(E::SessionConflict, "Return to mapping first");
                }
                if req.operation == Op::RetargetAutoMap && !p["confirmed_pairs"].is_null() {
                    let Some(rows) = p["confirmed_pairs"]
                        .as_array()
                        .filter(|v| !v.is_empty() && v.len() <= 128)
                    else {
                        return fail(
                            E::BadRequest,
                            "Exact nonempty geometry review subset required",
                        );
                    };
                    let chosen = {
                        let s = self.state.borrow();
                        let Some(owner) = s.owner.as_ref() else {
                            return fail(E::RigUnavailable, "Actual target required");
                        };
                        let Ok(current) = owner.chain_suggestions() else {
                            return fail(E::BadRequest, "Geometry suggestions unavailable");
                        };
                        let mut chosen = Vec::new();
                        for row in rows {
                            let Some(target) = row["target_bone"].as_str() else {
                                return fail(E::BadRequest, "Exact target proposal required");
                            };
                            let Some(source) = row["source_bone"].as_str() else {
                                return fail(E::BadRequest, "Exact source proposal required");
                            };
                            let Some(proposal) = current.iter().find(|q| {
                                owner.trusted.bones[q.target].display_name == target
                                    && owner.source_bones[q.source].display_name == source
                            }) else {
                                return fail(
                                    E::BadRequest,
                                    "Proposal is not in the current geometry review",
                                );
                            };
                            chosen.push(*proposal);
                        }
                        chosen
                    };
                    if let Err(e) = self
                        .state
                        .borrow_mut()
                        .edit_mapping(MappingEdit::ConfirmChains(&chosen))
                    {
                        return fail(E::BadRequest, &e);
                    }
                    (self.refresh)();
                    return D::Immediate(req.success_response(self.value(None)));
                }
                let edit = if req.operation == Op::RetargetAutoMap {
                    MappingEdit::Auto
                } else {
                    let Some(target) = p["target_bone"].as_str() else {
                        return fail(E::BadRequest, "Exact target bone required");
                    };
                    if p["source_bone"].is_null() {
                        MappingEdit::Remove { target }
                    } else {
                        let Some(source) = p["source_bone"].as_str() else {
                            return fail(E::BadRequest, "Exact source bone required");
                        };
                        MappingEdit::Assign { target, source }
                    }
                };
                if let Err(e) = self.state.borrow_mut().edit_mapping(edit) {
                    return fail(E::BadRequest, &e);
                }
                (self.refresh)();
                D::Immediate(req.success_response(self.value(None)))
            }
            Op::RetargetContinue => {
                if let Err(e) = self.state.borrow_mut().enter_listing() {
                    return fail(E::SessionConflict, &e);
                }
                self.status
                    .set_text("Native Retarget animation listing ready");
                D::Immediate(req.success_response(self.value(None)))
            }
            Op::RetargetBack => {
                let mut s = self.state.borrow_mut();
                if !s.listing_active {
                    return fail(E::RigUnavailable, "Listing is not active");
                }
                s.listing_active = false;
                s.arm = 0.;
                s.reset_bake();
                drop(s);
                self.status.set_text("Native target mapping");
                D::Immediate(req.success_response(self.value(None)))
            }
            Op::RetargetArmExtension if self.choice.borrow().family == SkeletonType::Human => {
                self.playback(req)
            }
            Op::RetargetArmExtension => {
                fail(E::RigUnavailable, "Arm extension requires Human source")
            }
            Op::RetargetPlayback => self.playback(req),
            _ => fail(
                E::UnknownOperation,
                "Native Retarget operation not attached",
            ),
        }
    }
    pub fn export(
        &self,
        req: &AuthoringRequest,
        store: Rc<RefCell<crate::managed_artifact::ManagedArtifacts>>,
    ) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        let p = &req.payload;
        let fbx_preset = match p.get("fbx_preset") {
            None => None,
            Some(v) => match v.as_str() {
                Some(preset @ ("unity" | "unreal" | "source-skin")) => Some(preset.to_owned()),
                _ => return fail(E::BadRequest, "Unknown explicit FBX export preset"),
            },
        };
        let before = self.value(None);
        if p["retarget"] != true || before["listing_active"] != true {
            return fail(
                E::RigUnavailable,
                "Use retarget_export_glb from the actual Retarget listing",
            );
        }
        if p["expected_catalog_revision"] != before["state_token"]
            || p["expected_rig_fingerprint"] != before["target_fingerprint"]
        {
            return fail(
                E::StaleRevision,
                "Read actual Retarget listing token and target fingerprint",
            );
        }
        if self.busy() || self.observations.interacting("Use Your Rigged Model") {
            return fail(E::SessionConflict, "Native Retarget target is busy");
        }
        let Some(contents) = p["contents"]
            .as_str()
            .filter(|v| matches!(*v, "full" | "skeleton"))
        else {
            return fail(E::BadRequest, "Invalid export contents");
        };
        let Some(naming) = p["bone_naming"].as_str().filter(|v| {
            *v == "default"
                || (*v == "mixamo"
                    && before["identical_rigs"] == true
                    && before["source_type"] == "human")
        }) else {
            return fail(
                E::BadRequest,
                "Use default naming for arbitrary Retarget targets",
            );
        };
        let Some(selections) = p["selections"]
            .as_array()
            .filter(|a| (1..=8).contains(&a.len()))
        else {
            return fail(E::BadRequest, "Select 1–8 actual clips");
        };
        let mut ids = Vec::new();
        let mut indices = Vec::new();
        let clips = self.choice.borrow().clips.clone();
        for row in selections {
            let Some(i) = clips
                .iter()
                .position(|c| row["animation_id"].as_str() == Some(c.id.as_str()))
            else {
                return fail(E::BadRequest, "Unknown exact Retarget clip");
            };
            let id = clips[i].id.clone();
            if ids.contains(&id) {
                return fail(E::BadRequest, "Duplicate Retarget selection");
            }
            ids.push(id);
            match row["mirror_export_mode"].as_str() {
                Some("none") => indices.push((i, false)),
                Some("mirrored") => indices.push((i, true)),
                Some("both") => indices.extend([(i, false), (i, true)]),
                _ => return fail(E::BadRequest, "Invalid Retarget mirror selection"),
            }
        }
        let count = indices.len();
        let full = contents == "full";
        let mixamo = naming == "mixamo";
        let contents = contents.to_owned();
        let naming = naming.to_owned();
        let mut s = self.state.borrow_mut();
        let native_fbx = fbx_preset.as_deref() == Some("source-skin");
        if fbx_preset.is_some() {
            let source_skin = s
                .owner
                .as_ref()
                .is_some_and(|o| o.model.requires_source_fbx());
            if !full || (native_fbx && mixamo) || native_fbx != source_skin {
                return fail(E::BadRequest, "Choose full source-skin FBX with original naming for exact source material or nonordinary targets, or explicit Unity/Unreal for ordinary diffuse targets");
            }
        }
        let job = match s.start_export(
            &self.sender,
            indices,
            full,
            mixamo,
            native_fbx,
            fbx_preset.clone(),
        ) {
            Ok(job) => job,
            Err(e) => return fail(E::SessionConflict, &e),
        };
        drop(s);
        let a = self.clone();
        let r = req.clone();
        D::Deferred(Box::new(move |cancel| {
            let mut s = a.state.borrow_mut();
            if s.job != job {
                return (!cancel).then(|| {
                    r.error_response(r.error(E::SessionConflict, "Retarget export superseded"))
                });
            }
            if cancel {
                if s.pending {
                    s.cancelled_job = true;
                }
                s.export_result = None;
                return None;
            }
            if s.pending {
                return None;
            }
            let result = s.export_result.take()?;
            drop(s);
            if a.value(None)["state_token"] != before["state_token"] {
                return Some(
                    r.error_response(r.error(E::StaleRevision, "Retarget changed during export")),
                );
            }
            Some(match result {
                Ok(bytes) => match store.borrow_mut().prepare_with_fbx_preset(
                    &r,
                    crate::managed_artifact::ExportSnapshot {
                        bytes,
                        contents: contents.clone(),
                        bone_naming: naming.clone(),
                        animation_ids: ids.clone(),
                        animation_count: count,
                    },
                    fbx_preset.as_deref(),
                ) {
                    Ok(data) => r.success_response(data),
                    Err((code, msg)) => r.error_response(r.error(code, &msg)),
                },
                Err(msg) => r.error_response(r.error(E::InvalidDocument, &msg)),
            })
        }))
    }
    /// Drive the same original-source preview as the GUI, without entering
    /// retarget listing or changing mappings. An accepted render is required
    /// before the MCP operation succeeds, including exact seek readback.
    fn original_playback(&self, req: &AuthoringRequest) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        let p = &req.payload;
        let action = p["action"].as_str().unwrap_or("");
        let mut s = self.state.borrow_mut();
        if s.listing_active || req.operation != Op::RetargetPlayback {
            return fail(
                E::RigUnavailable,
                "Original take preview requires target mapping stage",
            );
        }
        let previous = (
            s.prepared.clone(),
            s.doc.clone(),
            s.ordinary_source,
            s.current,
            s.time,
            s.playing,
            s.revision,
        );
        if action == "select_original" {
            let Some(name) = p["animation_id"].as_str() else {
                return fail(E::BadRequest, "Exact original take name required");
            };
            let Some(owner) = s.owner.as_ref() else {
                return fail(E::RigUnavailable, "Actual target required");
            };
            if let Some(source) = &owner.source_animation {
                if source.name != name {
                    return fail(E::BadRequest, "Unknown exact original take name");
                }
                let prepared = source.prepared.clone();
                s.reset_bake();
                s.prepared = Some(prepared);
            } else {
                let mut matches = owner
                    .original_skeletal_takes
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.name == name);
                let Some((index, take)) = matches.next() else {
                    return fail(E::BadRequest, "Unknown exact original take name");
                };
                if matches.next().is_some() {
                    return fail(E::BadRequest, "Ambiguous original take name");
                }
                if let Some(reason) = take.refusal() {
                    return fail(E::RigUnavailable, reason);
                }
                s.reset_bake();
                s.ordinary_source = Some(index);
            }
        } else {
            if !s.original_active() {
                return fail(E::BadRequest, "Select an original take first");
            }
            if !p["animation_id"].is_null() && p["animation_id"].as_str() != s.original_name() {
                return fail(E::BadRequest, "Current exact original take name required");
            }
            let Some(duration) = s.playback_duration() else {
                return fail(E::RigUnavailable, "Original take duration unavailable");
            };
            match action {
                "play" => s.playing = true,
                "pause" => {
                    s.playing = false;
                    s.time = s.rendered.map(|(_, t)| f64::from(t)).unwrap_or(s.time);
                }
                "seek" => {
                    let Some(t) = p["time_seconds"]
                        .as_f64()
                        .filter(|v| v.is_finite() && *v >= 0. && *v <= duration)
                    else {
                        return fail(E::BadRequest, "Seek outside actual original take duration");
                    };
                    s.time = f64::from(t as f32).min(duration);
                    s.playing = false;
                }
                "clear" => s.reset_bake(),
                _ => return fail(E::BadRequest, "Invalid original take playback action"),
            }
        }
        s.invalidate();
        s.clock = Instant::now();
        s.play_epoch = s.play_epoch.wrapping_add(1);
        let seq = s.play_epoch;
        let gen = s.generation;
        let target = s.time as f32;
        let playing = s.playing;
        drop(s);
        let a = self.clone();
        let r = req.clone();
        D::Deferred(Box::new(move |cancel| {
            let mut s = a.state.borrow_mut();
            if s.generation != gen || s.play_epoch != seq {
                return (!cancel).then(|| {
                    r.error_response(
                        r.error(E::SessionConflict, "Owner changed original take playback"),
                    )
                });
            }
            let error = s
                .render_error
                .as_ref()
                .filter(|(g, _)| *g == gen)
                .map(|(_, e)| e.clone());
            if cancel || error.is_some() {
                (
                    s.prepared,
                    s.doc,
                    s.ordinary_source,
                    s.current,
                    s.time,
                    s.playing,
                    s.revision,
                ) = previous.clone();
                s.invalidate();
                return if cancel {
                    None
                } else {
                    error.map(|e| r.error_response(r.error(E::RigUnavailable, &e)))
                };
            }
            let (g, t) = s.rendered?;
            if g != gen || (!playing && t.to_bits() != target.to_bits()) {
                return None;
            }
            drop(s);
            Some(r.success_response(a.value(None)))
        }))
    }
    fn playback(&self, req: &AuthoringRequest) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        let p = &req.payload;
        let action = p["action"].as_str().unwrap_or("");
        let clips = self.choice.borrow().clips.clone();
        let mut s = self.state.borrow_mut();
        if !s.listing_active {
            drop(s);
            return self.original_playback(req);
        }
        let previous = (
            s.doc.clone(),
            s.current,
            s.time,
            s.playing,
            s.revision,
            s.arm,
        );
        let epoch = s.play_epoch;
        let a = self.clone();
        let r = req.clone();
        let arm_change = req.operation == Op::RetargetArmExtension;
        if action == "select" || arm_change {
            let arm = if arm_change {
                let Some(v) = p["value"]
                    .as_f64()
                    .filter(|v| v.is_finite() && (-120. ..=20.).contains(v))
                else {
                    return fail(E::BadRequest, "Invalid arm extension");
                };
                if v == s.arm {
                    drop(s);
                    return D::Immediate(req.success_response(self.value(Some((0, 24)))));
                }
                v
            } else {
                s.arm
            };
            let index = if arm_change {
                let Some(i) = s.current else {
                    s.arm = arm;
                    s.revision = s.revision.wrapping_add(1);
                    drop(s);
                    return D::Immediate(req.success_response(self.value(Some((0, 24)))));
                };
                i
            } else {
                let Some(i) = clips
                    .iter()
                    .position(|c| p["animation_id"].as_str() == Some(c.id.as_str()))
                else {
                    return fail(E::BadRequest, "Exact native Retarget animation required");
                };
                i
            };
            let job = match s.start_bake(&self.sender, index, arm) {
                Ok(j) => j,
                Err(e) => return fail(E::SessionConflict, &e),
            };
            drop(s);
            return D::Deferred(Box::new(move |cancel| {
                let mut s = a.state.borrow_mut();
                if s.job != job || s.play_epoch != epoch {
                    return (!cancel).then(|| {
                        r.error_response(
                            r.error(E::SessionConflict, "Retarget playback superseded"),
                        )
                    });
                }
                if cancel {
                    if s.pending {
                        s.cancelled_job = true;
                    } else {
                        (s.doc, s.current, s.time, s.playing, s.revision, s.arm) = previous.clone();
                        s.invalidate();
                    }
                    return None;
                }
                if let Some((j, e)) = &s.job_error {
                    if *j == job {
                        return Some(r.error_response(r.error(E::InvalidDocument, e)));
                    }
                }
                if s.pending {
                    return None;
                }
                if let Some((g, e)) = &s.render_error {
                    if *g == s.generation {
                        let msg = e.clone();
                        (s.doc, s.current, s.time, s.playing, s.revision, s.arm) = previous.clone();
                        s.invalidate();
                        return Some(r.error_response(r.error(E::RigUnavailable, &msg)));
                    }
                }
                if s.current != Some(index) || s.rendered.is_none_or(|(g, _)| g != s.generation) {
                    return None;
                }
                drop(s);
                Some(r.success_response(a.value(Some((0, 24)))))
            }));
        }
        if action == "clear" {
            s.reset_bake();
        } else {
            let Some(index) = s.current else {
                return fail(E::BadRequest, "Select actual retargeted animation first");
            };
            if !p["animation_id"].is_null()
                && p["animation_id"].as_str() != Some(clips[index].id.as_str())
            {
                return fail(E::BadRequest, "Current exact animation ID required");
            }
            let duration = s.doc.as_ref().unwrap().clip.duration_seconds;
            match action {
                "play" => {
                    s.playing = true;
                }
                "pause" => {
                    s.playing = false;
                    s.time = s.rendered.map(|(_, t)| f64::from(t)).unwrap_or(s.time);
                }
                "seek" => {
                    let Some(t) = p["time_seconds"]
                        .as_f64()
                        .filter(|v| v.is_finite() && *v >= 0. && *v <= duration)
                    else {
                        return fail(E::BadRequest, "Seek outside actual duration");
                    };
                    s.time = f64::from(t as f32).min(duration);
                    s.playing = false;
                }
                _ => return fail(E::BadRequest, "Invalid Retarget playback action"),
            }
            s.invalidate();
        }
        s.clock = Instant::now();
        s.play_epoch = s.play_epoch.wrapping_add(1);
        let seq = s.play_epoch;
        let gen = s.generation;
        let target = s.time as f32;
        let playing = s.playing;
        drop(s);
        D::Deferred(Box::new(move |cancel| {
            let mut s = a.state.borrow_mut();
            if s.generation != gen || s.play_epoch != seq {
                return (!cancel).then(|| {
                    r.error_response(r.error(E::SessionConflict, "Owner changed Retarget playback"))
                });
            }
            let error = s
                .render_error
                .as_ref()
                .filter(|(g, _)| *g == gen)
                .map(|(_, e)| e.clone());
            if cancel || error.is_some() {
                (s.doc, s.current, s.time, s.playing, s.revision, s.arm) = previous.clone();
                s.invalidate();
                return if cancel {
                    None
                } else {
                    error.map(|e| r.error_response(r.error(E::RigUnavailable, &e)))
                };
            }
            let (g, t) = s.rendered?;
            if g != gen || (!playing && t.to_bits() != target.to_bits()) {
                return None;
            }
            drop(s);
            Some(r.success_response(a.value(Some((0, 24)))))
        }))
    }
}
fn label(s: &str, c: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(s));
    l.add_css_class(c);
    l.set_xalign(0.);
    l
}
fn button(s: &str, c: &str) -> gtk::Button {
    let b = gtk::Button::with_label(s);
    b.add_css_class(c);
    b
}
/// Installed 137b697 StepBoneMapping.ts: target rows are keyed by exact bone
/// name; source list is alphabetical, independent case-insensitive filters,
/// copy-drop onto a target replaces that target's mapping. No displayed row
/// index is used as a palette slot.
enum MappingEdit<'a> {
    Auto,
    Assign { target: &'a str, source: &'a str },
    Remove { target: &'a str },
    Clear,
    ConfirmChains(&'a [m2m_retarget_map::adaptive_chain::Suggestion]),
    LoadProfile(&'a [u8]),
}
impl State {
    fn edit_mapping(&mut self, edit: MappingEdit<'_>) -> Result<(), String> {
        if self.pending || self.dialog_open || self.listing_active {
            return Err("Return to mapping and finish the current operation first".into());
        }
        let owner = self.owner.as_mut().ok_or("No actual target rig")?;
        match edit {
            MappingEdit::Auto => owner.map()?,
            MappingEdit::Assign { target, source } => {
                let t = owner
                    .trusted
                    .bones
                    .iter()
                    .position(|b| b.display_name == target)
                    .ok_or("Exact target bone required")?;
                let s = owner
                    .source_bones
                    .iter()
                    .position(|b| b.display_name == source)
                    .ok_or("Exact source bone required")?;
                owner.set_pair(t as u32, s as u32)?;
            }
            MappingEdit::Remove { target } => {
                let t = owner
                    .trusted
                    .bones
                    .iter()
                    .position(|b| b.display_name == target)
                    .ok_or("Exact target bone required")?;
                owner.remove_pair(t as u32);
            }
            MappingEdit::Clear => owner.clear_pairs(),
            MappingEdit::ConfirmChains(suggestions) => {
                owner.accept_chain_suggestions(suggestions)?
            }
            MappingEdit::LoadProfile(bytes) => owner.apply_mapping_profile(bytes)?,
        }
        self.reset_bake();
        Ok(())
    }
}
const DRAG_FORMAT: &str = "m2m-retarget-source-v1";
fn drag_payload(
    source_rig: &str,
    target_rig: &str,
    job: u64,
    revision: u64,
    source: &str,
) -> String {
    json!([DRAG_FORMAT, source_rig, target_rig, job, revision, source]).to_string()
}
fn drag_source_from_payload(
    text: &str,
    source_rig: &str,
    target_rig: &str,
    job: u64,
    revision: u64,
    valid_source: impl FnOnce(&str) -> bool,
) -> Option<String> {
    if text.len() > 8192 {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let source = value.get(5)?.as_str()?;
    (valid_source(source) && drag_payload(source_rig, target_rig, job, revision, source) == text)
        .then(|| source.to_owned())
}

struct TargetMappingRow {
    target: String,
    mapped: gtk::Label,
    remove: gtk::Button,
}
struct MappingPanel {
    state: Rc<RefCell<State>>,
    choice: Rc<RefCell<SourceChoice>>,
    upload: Rc<RefCell<ManagedIncoming>>,
    source: gtk::ListBox,
    target: gtk::ListBox,
    source_count: gtk::Label,
    target_count: gtk::Label,
    target_pane: gtk::Box,
    identical_hint: gtk::Label,
    mapped_count: gtk::Label,
    clear: gtk::Button,
    assign: gtk::Button,
    status: gtk::Label,
    export: gtk::Button,
    source_key: RefCell<Option<String>>,
    target_key: RefCell<Option<String>>,
    target_rows: RefCell<Vec<TargetMappingRow>>,
}
fn bone_list(name: &str, placeholder: &str) -> (gtk::Box, gtk::ListBox, gtk::Label) {
    let pane = gtk::Box::new(gtk::Orientation::Vertical, 4);
    pane.set_hexpand(true);
    pane.append(&label(name, "panel-header"));
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(placeholder));
    search.set_hexpand(true);
    search.set_width_chars(10);
    pane.append(&search);
    let count = label("0 bones", "status-text");
    pane.append(&count);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    let weak_search = search.downgrade();
    list.set_filter_func(move |row| {
        let q = weak_search
            .upgrade()
            .map(|e| e.text().trim().to_lowercase())
            .unwrap_or_default();
        q.is_empty() || bone_row_name(row).is_some_and(|n| n.to_lowercase().contains(&q))
    });
    let weak_list = list.downgrade();
    search.connect_search_changed(move |_| {
        if let Some(list) = weak_list.upgrade() {
            list.invalidate_filter();
        }
    });
    let empty = label("No matching bones", "status-text");
    list.set_placeholder(Some(&empty));
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_vexpand(true);
    scroll.set_min_content_height(200);
    scroll.set_child(Some(&list));
    pane.append(&scroll);
    (pane, list, count)
}
fn bone_row_name(row: &gtk::ListBoxRow) -> Option<String> {
    let body = row.child()?.downcast::<gtk::Box>().ok()?;
    let title = body.first_child()?.downcast::<gtk::Label>().ok()?;
    Some(title.text().to_string())
}
fn bone_row(name: &str) -> (gtk::ListBoxRow, gtk::Box) {
    let row = gtk::ListBoxRow::new();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
    body.add_css_class("panel-item");
    let title = label(name, "anim-name");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_max_width_chars(16);
    title.set_tooltip_text(Some(name));
    body.append(&title);
    row.set_child(Some(&body));
    row.set_activatable(false);
    (row, body)
}
impl MappingPanel {
    fn ready(&self) -> bool {
        let s = self.state.borrow();
        !s.pending
            && !s.dialog_open
            && !s.listing_active
            && s.owner.is_some()
            && !self.upload.borrow_mut().active()
    }
    fn edit(self: &Rc<Self>, edit: MappingEdit<'_>) -> bool {
        if !self.ready() {
            return false;
        }
        let result = self.state.borrow_mut().edit_mapping(edit);
        match result {
            Ok(()) => {
                self.export.set_sensitive(false);
                self.refresh();
                true
            }
            Err(e) => {
                self.status.set_text(&e);
                false
            }
        }
    }
    fn dragged_source(&self, name: &str) -> Option<String> {
        if !self.ready() {
            return None;
        }
        let s = self.state.borrow();
        let owner = s.owner.as_ref()?;
        if !owner.source_bones.iter().any(|b| b.display_name == name) {
            return None;
        }
        // Scope the COPY payload to the exact current source/target and the
        // live revision. A stale drag after source/target/job/map changes
        // must not accidentally act on a recycled row or external text.
        Some(drag_payload(
            &self.choice.borrow().fingerprint,
            &owner.trusted.rig.fingerprint,
            s.job,
            s.revision,
            name,
        ))
    }
    fn drop_source(&self, text: &str) -> Option<String> {
        if !self.ready() {
            return None;
        }
        let s = self.state.borrow();
        let owner = s.owner.as_ref()?;
        drag_source_from_payload(
            text,
            &self.choice.borrow().fingerprint,
            &owner.trusted.rig.fingerprint,
            s.job,
            s.revision,
            |name| owner.source_bones.iter().any(|b| b.display_name == name),
        )
    }
    fn refresh(self: &Rc<Self>) {
        let (source_key, mut names) = {
            let choice = self.choice.borrow();
            (
                choice.fingerprint.clone(),
                choice
                    .bones
                    .iter()
                    .map(|b| b.display_name.clone())
                    .collect::<Vec<_>>(),
            )
        };
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        self.source_count
            .set_text(&format!("{} bones", names.len()));
        if self.source_key.borrow().as_ref() != Some(&source_key) {
            while let Some(row) = self.source.row_at_index(0) {
                self.source.remove(&row);
            }
            for name in names {
                let (row, _) = bone_row(&name);
                row.set_tooltip_text(Some("Drag this source bone onto your target bone"));
                let drag = gtk::DragSource::new();
                drag.set_actions(gdk::DragAction::COPY);
                let weak = Rc::downgrade(self);
                drag.connect_prepare(move |_, _, _| {
                    let pane = weak.upgrade()?;
                    let payload = pane.dragged_source(&name)?;
                    Some(gdk::ContentProvider::for_value(&payload.to_value()))
                });
                let weak_row = row.downgrade();
                drag.connect_drag_begin(move |_, _| {
                    if let Some(row) = weak_row.upgrade() {
                        row.set_opacity(0.65);
                    }
                });
                let weak_row = row.downgrade();
                drag.connect_drag_end(move |_, _, _| {
                    if let Some(row) = weak_row.upgrade() {
                        row.set_opacity(1.0);
                    }
                });
                row.add_controller(drag);
                self.source.append(&row);
            }
            *self.source_key.borrow_mut() = Some(source_key);
        }

        let (key, mut targets, pairs, identical) = {
            let s = self.state.borrow();
            if let Some(owner) = s.owner.as_ref() {
                let targets = owner
                    .trusted
                    .bones
                    .iter()
                    .map(|b| b.display_name.clone())
                    .collect::<Vec<_>>();
                let pairs = owner
                    .mapping
                    .report
                    .pairs
                    .iter()
                    .map(|p| {
                        (
                            owner.trusted.bones[p.target as usize].display_name.clone(),
                            owner.source_bones[p.source as usize].display_name.clone(),
                        )
                    })
                    .collect::<std::collections::BTreeMap<_, _>>();
                (
                    Some(owner.trusted.rig.fingerprint.clone()),
                    targets,
                    pairs,
                    owner.identical_rigs(),
                )
            } else {
                (None, vec![], std::collections::BTreeMap::new(), false)
            }
        };
        targets.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        self.target_pane.set_visible(!identical);
        self.identical_hint.set_visible(identical);
        self.assign.set_visible(key.is_some() && !identical);
        self.target.set_placeholder(Some(&label(
            if key.is_some() {
                "No matching target bones"
            } else {
                "No target skeleton loaded"
            },
            "status-text",
        )));
        self.target_count
            .set_text(&format!("{} bones", targets.len()));
        let mut summary = format!(
            "Library: {} mapped / {} target joints",
            pairs.len(),
            targets.len()
        );
        let mut tooltip = None;
        if let Some(owner) = self.state.borrow().owner.as_ref() {
            match owner.mapping_review() {
                Ok(review) => {
                    if !review.ancestry.is_empty() || !review.reused_sources.is_empty() {
                        summary.push_str(&format!(
                            " · Review: {} parent differences, {} reused source",
                            review.ancestry.len(),
                            review.reused_sources.len()
                        ));
                        let source = |i: usize| owner.source_bones[i].display_name.as_str();
                        let target = |i: usize| owner.trusted.bones[i].display_name.as_str();
                        let mut details=vec!["Structural differences can be intentional on adapted rigs; review anatomy, do not force every bone to map.".to_string()];
                        for r in &review.ancestry {
                            details.push(format!("{} → {}: mapped target ancestor {} corresponds to {}; source ancestor {}.",target(r.target),source(r.source),r.target_ancestor.map(target).unwrap_or("none"),r.source_for_target_ancestor.map(source).unwrap_or("none"),r.source_ancestor.map(source).unwrap_or("none")));
                        }
                        if !review.reused_sources.is_empty() {
                            details.push(format!(
                                "Reused source bones: {}",
                                review
                                    .reused_sources
                                    .iter()
                                    .map(|&i| source(i))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                        tooltip = Some(details.join("\n"));
                    } else if review.unmapped_targets > 0 {
                        tooltip=Some("Unmapped accessory joints can be intentional. Review functional correspondences.".to_string());
                    }
                }
                Err(e) => tooltip = Some(e),
            }
        }
        if let Some(owner) = self.state.borrow().owner.as_ref() {
            use m2m_retarget_map::adaptive_delta::RotationDriver;
            let detail = match owner.motion_coverage() {
                Ok(coverage) => {
                    if let Some(rows) = coverage.human {
                        let scheduled = rows
                            .iter()
                            .filter(|r| r.rotation != RotationDriver::None)
                            .count();
                        let ignored = rows
                            .iter()
                            .filter(|r| {
                                r.mapped_source.is_some()
                                    && r.rotation == RotationDriver::None
                                    && r.pelvis_translation.is_none()
                            })
                            .map(|r| owner.trusted.bones[r.target].display_name.as_str())
                            .collect::<Vec<_>>();
                        summary.push_str(&format!(
                            " · {} rotation-scheduled / {} mapped not driven",
                            scheduled,
                            ignored.len()
                        ));
                        format!("Human chain coverage (not measured movement): {} scheduled local rotations. Mapped but not scheduled: {}. Unmapped helpers may inherit parent motion.",scheduled,if ignored.is_empty(){"none".to_owned()}else{ignored.join(", ")})
                    } else {
                        use crate::retarget::MotionCoverageRoute;
                        if coverage.route == MotionCoverageRoute::NoMapping {
                            "No retarget route can run until a valid mapping exists.".to_owned()
                        } else {
                            summary.push_str(&format!(
                                " · {} eligible for direct clip tracks",
                                coverage.direct_eligible.len()
                            ));
                            format!("{}: {} targets eligible for copied source tracks. Actual channels depend on the selected source clip.",coverage.route.key(),coverage.direct_eligible.len())
                        }
                    }
                }
                Err(e) => e,
            };
            tooltip = Some(match tooltip {
                Some(old) => format!("{old}\n{detail}"),
                None => detail,
            });
        }
        self.mapped_count.set_wrap(true);
        if key.is_some() && !identical {
            summary.push_str(" · Green mapped / Red unmapped");
        }
        self.mapped_count.set_text(&summary);
        let legend = "Library mapping only: green = mapped target at segment endpoint; red = unmapped. Original-take playback uses its own channels and neutral skeleton colors. Unmapped accessories may be intentional. Coincident/root joints are listed even without a visible edge.";
        let tooltip = if let Some(detail) = tooltip {
            format!("{legend}\n{detail}")
        } else {
            legend.to_owned()
        };
        self.mapped_count.set_tooltip_text(Some(&tooltip));
        // Recreate rows only when the target skeleton changes. Ordinary map
        // edits update labels/buttons in place, preserving scroll and focus.
        if *self.target_key.borrow() != key {
            while let Some(row) = self.target.row_at_index(0) {
                self.target.remove(&row);
            }
            self.target_rows.borrow_mut().clear();
            for target in targets {
                let (row, body) = bone_row(&target);
                let mapped = label("Unmapped", "status-text");
                mapped.set_ellipsize(gtk::pango::EllipsizeMode::End);
                mapped.set_max_width_chars(16);
                mapped.set_hexpand(true);
                let mapping = gtk::Box::new(gtk::Orientation::Horizontal, 3);
                mapping.append(&mapped);
                let remove = button("✕", "tool-btn");
                remove.set_tooltip_text(Some("Remove this mapping"));
                mapping.append(&remove);
                body.append(&mapping);
                let weak = Rc::downgrade(self);
                let target_name = target.clone();
                let target_key = key.clone();
                remove.connect_clicked(move |_| {
                    if let Some(pane) = weak.upgrade() {
                        if *pane.target_key.borrow() == target_key {
                            pane.edit(MappingEdit::Remove {
                                target: &target_name,
                            });
                        }
                    }
                });
                let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::COPY);
                let weak_body = body.downgrade();
                drop.connect_enter(move |_, _, _| {
                    if let Some(body) = weak_body.upgrade() {
                        body.add_css_class("panel-item-sel");
                    }
                    gdk::DragAction::COPY
                });
                let weak_body = body.downgrade();
                drop.connect_leave(move |_| {
                    if let Some(body) = weak_body.upgrade() {
                        body.remove_css_class("panel-item-sel");
                    }
                });
                let weak_body = body.downgrade();
                let weak = Rc::downgrade(self);
                let target_name = target.clone();
                let target_key = key.clone();
                drop.connect_drop(move |_, value, _, _| {
                    if let Some(body) = weak_body.upgrade() {
                        body.remove_css_class("panel-item-sel");
                    }
                    let Some(pane) = weak.upgrade() else {
                        return false;
                    };
                    if *pane.target_key.borrow() != target_key {
                        return false;
                    }
                    let Ok(text) = value.get::<String>() else {
                        return false;
                    };
                    let Some(source) = pane.drop_source(&text) else {
                        return false;
                    };
                    pane.edit(MappingEdit::Assign {
                        target: &target_name,
                        source: &source,
                    })
                });
                row.add_controller(drop);
                self.target.append(&row);
                self.target_rows.borrow_mut().push(TargetMappingRow {
                    target,
                    mapped,
                    remove,
                });
            }
            *self.target_key.borrow_mut() = key;
        }
        for row in self.target_rows.borrow().iter() {
            if let Some(source) = pairs.get(&row.target) {
                row.mapped.set_text(&format!("← {source}"));
                row.mapped.set_tooltip_text(Some(source));
                row.remove.set_visible(true);
            } else {
                row.mapped.set_text("Unmapped");
                row.mapped.set_tooltip_text(None);
                row.remove.set_visible(false);
            }
        }
        self.clear.set_visible(!pairs.is_empty());
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum MirrorMode {
    #[default]
    Original,
    Mirrored,
    Both,
}
impl MirrorMode {
    fn next(self) -> Self {
        match self {
            Self::Original => Self::Mirrored,
            Self::Mirrored => Self::Both,
            Self::Both => Self::Original,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Mirrored => "Mirrored",
            Self::Both => "Both",
        }
    }
    fn count(self) -> usize {
        if self == Self::Both {
            2
        } else {
            1
        }
    }
}
#[derive(Default)]
struct ListingChoices {
    selected: std::collections::BTreeSet<String>,
    mirror: std::collections::BTreeMap<String, MirrorMode>,
    favorites: std::collections::BTreeSet<String>,
    tags: std::collections::BTreeSet<String>,
    query: String,
    selected_only: bool,
    favorites_only: bool,
}
impl ListingChoices {
    fn visible(&self, clips: &[crate::catalog::Clip]) -> Vec<String> {
        // Installed 137b697 AnimationSearch.get_matching_animations:
        // text matches normalized name or tag; tags are OR, selection and
        // favorites are independent filters.
        let q = self.query.trim().to_lowercase();
        clips
            .iter()
            .filter(|c| {
                (!self.selected_only || self.selected.contains(&c.id))
                    && (!self.favorites_only || self.favorites.contains(&c.id))
                    && (self.tags.is_empty()
                        || c.animation
                            .tags
                            .iter()
                            .any(|t| self.tags.contains(&t.to_lowercase())))
                    && (c.label.to_lowercase().replace('_', " ").contains(&q)
                        || c.animation
                            .tags
                            .iter()
                            .any(|t| t.to_lowercase().contains(&q)))
            })
            .map(|c| c.id.clone())
            .collect()
    }
    fn mode(&self, id: &str) -> MirrorMode {
        self.mirror.get(id).copied().unwrap_or_default()
    }
    fn set_checked(&mut self, id: String, yes: bool) {
        if yes {
            self.selected.insert(id);
        } else {
            self.selected.remove(&id);
            self.mirror.remove(&id);
        }
    }
    fn toggle_visible(&mut self, clips: &[crate::catalog::Clip]) {
        let visible = self.visible(clips);
        let all = visible.iter().all(|id| self.selected.contains(id));
        // Installed bulk select/deselect touches visible rows ONLY and leaves
        // mirror state intact (individual checkbox deselection resets it).
        for id in visible {
            if all {
                self.selected.remove(&id);
            } else {
                self.selected.insert(id);
            }
        }
    }
    fn export_count(&self) -> usize {
        self.selected.iter().map(|id| self.mode(id).count()).sum()
    }
    fn requests(&self, clips: &[crate::catalog::Clip]) -> Result<Vec<(usize, bool)>, String> {
        if !(1..=8).contains(&self.selected.len()) {
            return Err("Select 1–8 source animations for this native export".into());
        }
        let mut out = Vec::new();
        let mut found = 0;
        for (i, c) in clips.iter().enumerate() {
            if !self.selected.contains(&c.id) {
                continue;
            }
            found += 1;
            match self.mode(&c.id) {
                MirrorMode::Original => out.push((i, false)),
                MirrorMode::Mirrored => out.push((i, true)),
                MirrorMode::Both => out.extend([(i, false), (i, true)]),
            }
        }
        if found != self.selected.len() {
            return Err("Selected source catalog changed".into());
        }
        Ok(out)
    }
}
struct RetargetLibrary {
    state: Rc<RefCell<State>>,
    choice: Rc<RefCell<SourceChoice>>,
    assets: Arc<Assets>,
    upload: Rc<RefCell<ManagedIncoming>>,
    sender: SyncSender<Work>,
    status: gtk::Label,
    root: gtk::Box,
    model: gtk::StringList,
    choices: RefCell<ListingChoices>,
    search: gtk::SearchEntry,
    library: gtk::Button,
    selected: gtk::Button,
    all: gtk::Button,
    count: gtk::Label,
    chips: Vec<(gtk::Button, &'static str)>,
    tags: gtk::MenuButton,
    tag_box: gtk::Box,
    tag_checks: RefCell<Vec<(String, gtk::CheckButton)>>,
    tag_sync: Cell<bool>,
    grid: gtk::GridView,
    export: gtk::Button,
    contents: gtk::DropDown,
    naming: gtk::DropDown,
    pictures: RefCell<std::collections::BTreeMap<String, PathBuf>>,
    poster_theme: Cell<Option<PreviewTheme>>,
    tiles: RefCell<Vec<glib::WeakRef<gtk::ListItem>>>,
    binding: Cell<bool>,
    active: Cell<bool>,
    current: Cell<Option<usize>>,
}
fn item_id(item: &gtk::ListItem) -> Option<String> {
    Some(
        item.item()?
            .downcast::<gtk::StringObject>()
            .ok()?
            .string()
            .to_string(),
    )
}
impl RetargetLibrary {
    fn new(
        state: Rc<RefCell<State>>,
        choice: Rc<RefCell<SourceChoice>>,
        assets: Arc<Assets>,
        upload: Rc<RefCell<ManagedIncoming>>,
        sender: SyncSender<Work>,
        status: gtk::Label,
        controls: (gtk::Button, gtk::DropDown, gtk::DropDown),
    ) -> Rc<Self> {
        let (export, contents, naming) = controls;
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.set_vexpand(true);
        root.append(&label("ANIMATIONS", "panel-header"));
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let library = button("Library", "seg-active");
        let selected = button("Selected", "seg-btn");
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Filter"));
        search.set_width_chars(8);
        search.set_hexpand(true);
        search.add_css_class("filter-entry");
        top.append(&library);
        top.append(&selected);
        top.append(&search);
        root.append(&top);
        let chip_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let chips = [
            ("All", "all"),
            ("Locomotion", "locomotion"),
            ("Combat", "combat"),
            ("Favorites", "favorites"),
        ]
        .into_iter()
        .map(|(name, mode)| {
            let b = button(name, "chip");
            chip_row.append(&b);
            (b, mode)
        })
        .collect::<Vec<_>>();
        root.append(&chip_row);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let all = button("Select All", "tool-btn");
        actions.append(&all);
        let tags = gtk::MenuButton::builder().label("Tags").build();
        let pop = gtk::Popover::new();
        let tag_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let tag_scroll = gtk::ScrolledWindow::new();
        tag_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        tag_scroll.set_min_content_width(150);
        tag_scroll.set_max_content_height(280);
        tag_scroll.set_propagate_natural_height(true);
        tag_scroll.set_child(Some(&tag_box));
        pop.set_child(Some(&tag_scroll));
        tags.set_popover(Some(&pop));
        actions.append(&tags);
        let count = label("0 animations", "status-text");
        count.set_hexpand(true);
        count.set_xalign(1.);
        actions.append(&count);
        root.append(&actions);
        let model = gtk::StringList::new(&[]);
        let selection = gtk::SingleSelection::new(Some(model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let factory = gtk::SignalListItemFactory::new();
        let grid = gtk::GridView::new(Some(selection), Some(factory.clone()));
        grid.set_min_columns(1);
        grid.set_max_columns(2);
        // Poster has its own real play button. Keyboard activation also
        // selects the exact item, but checkbox/mirror clicks do not play.
        grid.set_single_click_activate(false);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_min_content_height(300);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&grid));
        root.append(&scroll);
        let panel = Rc::new(Self {
            state,
            choice,
            assets,
            upload,
            sender,
            status,
            root,
            model,
            choices: RefCell::new(ListingChoices::default()),
            search,
            library,
            selected,
            all,
            count,
            chips,
            tags,
            tag_box,
            tag_checks: RefCell::new(Vec::new()),
            tag_sync: Cell::new(false),
            grid,
            export,
            contents,
            naming,
            pictures: RefCell::new(std::collections::BTreeMap::new()),
            poster_theme: Cell::new(None),
            tiles: RefCell::new(Vec::new()),
            binding: Cell::new(false),
            active: Cell::new(false),
            current: Cell::new(None),
        });
        Self::connect(&panel, &factory);
        panel
    }
    fn ready(&self) -> bool {
        let s = self.state.borrow();
        s.listing_active
            && !s.pending
            && !s.dialog_open
            && s.owner.is_some()
            && !self.upload.borrow_mut().active()
    }
    fn play(&self, id: &str) {
        if !self.ready() {
            return;
        }
        let index = self.choice.borrow().clips.iter().position(|c| c.id == id);
        let Some(index) = index else {
            return;
        };
        let mut s = self.state.borrow_mut();
        let arm = s.arm;
        if let Err(e) = s.start_bake(&self.sender, index, arm) {
            self.status.set_text(&e);
        }
    }
    fn paint_state(&self, item: &gtk::ListItem) {
        let Some(id) = item_id(item) else {
            return;
        };
        let Some(cell) = item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        let Some(overlay) = cell.first_child().and_downcast::<gtk::Overlay>() else {
            return;
        };
        let Some(star) = overlay.last_child().and_downcast::<gtk::Button>() else {
            return;
        };
        let Some(row) = cell.last_child().and_downcast::<gtk::Box>() else {
            return;
        };
        let Some(check) = row.first_child().and_downcast::<gtk::CheckButton>() else {
            return;
        };
        let Some(name) = check.next_sibling().and_downcast::<gtk::Label>() else {
            return;
        };
        let Some(mirror) = name.next_sibling().and_downcast::<gtk::Button>() else {
            return;
        };
        let Some(clip) = self
            .choice
            .borrow()
            .clips
            .iter()
            .find(|c| c.id == id)
            .cloned()
        else {
            return;
        };
        let choices = self.choices.borrow();
        name.set_text(&clip.label);
        name.set_tooltip_text(Some(&clip.label));
        self.binding.set(true);
        check.set_active(choices.selected.contains(&id));
        self.binding.set(false);
        if choices.selected.contains(&id) {
            cell.add_css_class("anim-cell-selected");
        } else {
            cell.remove_css_class("anim-cell-selected");
        }
        star.set_label(if choices.favorites.contains(&id) {
            "★"
        } else {
            "☆"
        });
        mirror.set_label(choices.mode(&id).label());
        mirror.set_tooltip_text(Some("Cycle original, mirrored, or both for export"));
        let playing = self
            .current
            .get()
            .and_then(|i| self.choice.borrow().clips.get(i).map(|c| c.id == id))
            .unwrap_or(false);
        if playing {
            name.add_css_class("status-ready");
        } else {
            name.remove_css_class("status-ready");
        }
    }
    fn paint_poster(&self, item: &gtk::ListItem) {
        let Some(id) = item_id(item) else {
            return;
        };
        let Some(cell) = item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        let Some(overlay) = cell.first_child().and_downcast::<gtk::Overlay>() else {
            return;
        };
        let Some(play) = overlay.child().and_downcast::<gtk::Button>() else {
            return;
        };
        let Some(pic) = play.child().and_downcast::<gtk::Picture>() else {
            return;
        };
        if let Some(path) = self.pictures.borrow().get(&id) {
            match crate::poster::texture(path) {
                Ok(texture) => pic.set_paintable(Some(&texture)),
                Err(e) => {
                    pic.set_paintable(None::<&gdk::Paintable>);
                    self.status.set_text(&e);
                }
            }
        } else {
            pic.set_paintable(None::<&gdk::Paintable>);
        }
    }
    fn update_tiles(&self, posters: bool) {
        let items = {
            let mut rows = self.tiles.borrow_mut();
            let mut items = Vec::new();
            rows.retain(|weak| {
                if let Some(item) = weak.upgrade() {
                    items.push(item);
                    true
                } else {
                    false
                }
            });
            items
        };
        // Do not hold registry borrow across widget updates; layout may
        // synchronously realize another virtualized list item.
        for item in items {
            self.paint_state(&item);
            if posters {
                self.paint_poster(&item);
            }
        }
    }
    fn refresh(&self) {
        let clips = self.choice.borrow().clips.clone();
        let (visible, selected_only, all_checked, tag_count, favorites_only, chosen_tags, n) = {
            let c = self.choices.borrow();
            let v = c.visible(&clips);
            let all = !v.is_empty() && v.iter().all(|id| c.selected.contains(id));
            (
                v,
                c.selected_only,
                all,
                c.tags.len(),
                c.favorites_only,
                c.tags.clone(),
                c.export_count(),
            )
        };
        let old = (0..self.model.n_items())
            .filter_map(|i| self.model.string(i).map(|x| x.to_string()))
            .collect::<Vec<_>>();
        if old != visible {
            let rows = visible.iter().map(String::as_str).collect::<Vec<_>>();
            self.model.splice(0, self.model.n_items(), &rows);
        }
        self.count
            .set_text(&format!("{} animations", visible.len()));
        self.all.set_label(if all_checked {
            "Deselect All"
        } else {
            "Select All"
        });
        self.all.set_sensitive(!visible.is_empty());
        self.export.set_label(&format!("Download ({n})"));
        self.export.set_sensitive(n > 0 && self.ready());
        for (b, active) in [
            (&self.library, !selected_only),
            (&self.selected, selected_only),
        ] {
            if active {
                b.add_css_class("seg-active");
            } else {
                b.remove_css_class("seg-active");
            }
        }
        let tag_label = if tag_count == 0 {
            String::from("Tags")
        } else {
            format!("Tags ({tag_count})")
        };
        self.tags.set_label(&tag_label);
        for (b, mode) in &self.chips {
            let active = match *mode {
                "favorites" => favorites_only,
                "all" => !favorites_only && chosen_tags.is_empty(),
                tag => !favorites_only && chosen_tags.len() == 1 && chosen_tags.contains(tag),
            };
            if active {
                b.add_css_class("chip-active");
            } else {
                b.remove_css_class("chip-active");
            }
        }
        self.tag_sync.set(true);
        for (tag, check) in self.tag_checks.borrow().iter() {
            check.set_active(chosen_tags.contains(tag));
        }
        self.tag_sync.set(false);
        self.update_tiles(false);
    }
    fn rebuild_tags(self: &Rc<Self>) {
        let tags = self
            .choice
            .borrow()
            .clips
            .iter()
            .flat_map(|c| c.animation.tags.iter().map(|t| t.to_lowercase()))
            .collect::<std::collections::BTreeSet<_>>();
        while let Some(w) = self.tag_box.first_child() {
            self.tag_box.remove(&w);
        }
        self.tag_checks.borrow_mut().clear();
        for tag in &tags {
            let check = gtk::CheckButton::with_label(tag);
            let weak = Rc::downgrade(self);
            let name = tag.clone();
            check.connect_toggled(move |b| {
                let Some(p) = weak.upgrade() else {
                    return;
                };
                if p.tag_sync.get() {
                    return;
                }
                {
                    let mut c = p.choices.borrow_mut();
                    if b.is_active() {
                        c.tags.insert(name.clone());
                    } else {
                        c.tags.remove(&name);
                    }
                }
                p.refresh();
            });
            self.tag_box.append(&check);
            self.tag_checks.borrow_mut().push((tag.clone(), check));
        }
        self.tags.set_visible(!tags.is_empty());
        for (b, mode) in &self.chips {
            b.set_visible(matches!(*mode, "favorites" | "all") || tags.contains(*mode));
        }
    }
    fn sync(
        self: &Rc<Self>,
        active: bool,
        current: Option<usize>,
        theme: PreviewTheme,
        enabled: bool,
        identical: bool,
    ) {
        if active != self.active.replace(active) {
            if active {
                let favorites = std::mem::take(&mut self.choices.borrow_mut().favorites);
                *self.choices.borrow_mut() = ListingChoices {
                    favorites,
                    ..Default::default()
                };
                self.search.set_text("");
                self.rebuild_tags();
                self.poster_theme.set(None);
                self.current.set(None);
                self.refresh();
            } else {
                self.model.splice(0, self.model.n_items(), &[]);
                self.pictures.borrow_mut().clear();
                self.poster_theme.set(None);
            }
        }
        if !active {
            return;
        }
        if self.poster_theme.get() != Some(theme) {
            self.poster_theme.set(Some(theme));
            let family = self.choice.borrow().family;
            match self.assets.clips(family, theme) {
                Ok(rows) => {
                    *self.pictures.borrow_mut() =
                        rows.into_iter().map(|c| (c.id, c.poster)).collect();
                    self.update_tiles(true);
                }
                Err(e) => self.status.set_text(&e),
            }
        }
        if current != self.current.replace(current) {
            self.update_tiles(false);
        }
        self.grid.set_sensitive(enabled);
        self.export
            .set_sensitive(enabled && self.choices.borrow().export_count() > 0);
        self.contents.set_sensitive(enabled);
        self.naming.set_sensitive(enabled && identical);
        if enabled && !identical {
            self.naming.set_selected(0);
        }
    }
    fn connect(panel: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        let weak = Rc::downgrade(panel);
        factory.connect_setup(move |_, item| {
            let Some(p) = weak.upgrade() else {
                return;
            };
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 3);
            cell.add_css_class("anim-cell");
            let overlay = gtk::Overlay::new();
            let play = button("", "tool-btn");
            let pic = gtk::Picture::new();
            pic.set_can_shrink(true);
            pic.set_size_request(108, 124);
            play.set_child(Some(&pic));
            overlay.set_child(Some(&play));
            let star = button("☆", "anim-star");
            star.set_halign(gtk::Align::End);
            star.set_valign(gtk::Align::Start);
            overlay.add_overlay(&star);
            cell.append(&overlay);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let check = gtk::CheckButton::new();
            let name = label("", "anim-name");
            name.set_wrap(true);
            name.set_hexpand(true);
            name.set_max_width_chars(16);
            let mirror = button("Original", "tool-btn");
            row.append(&check);
            row.append(&name);
            row.append(&mirror);
            cell.append(&row);
            item.set_child(Some(&cell));
            p.tiles.borrow_mut().push(item.downgrade());
            let weak = Rc::downgrade(&p);
            let i = item.downgrade();
            play.connect_clicked(move |_| {
                if let (Some(p), Some(i)) = (weak.upgrade(), i.upgrade()) {
                    if let Some(id) = item_id(&i) {
                        p.play(&id);
                    }
                }
            });
            let weak = Rc::downgrade(&p);
            let i = item.downgrade();
            check.connect_toggled(move |b| {
                let (Some(p), Some(i)) = (weak.upgrade(), i.upgrade()) else {
                    return;
                };
                if p.binding.get() || !p.ready() {
                    return;
                }
                let Some(id) = item_id(&i) else {
                    return;
                };
                p.choices.borrow_mut().set_checked(id, b.is_active());
                glib::idle_add_local_once(move || p.refresh());
            });
            let weak = Rc::downgrade(&p);
            let i = item.downgrade();
            mirror.connect_clicked(move |_| {
                let (Some(p), Some(i)) = (weak.upgrade(), i.upgrade()) else {
                    return;
                };
                if !p.ready() {
                    return;
                }
                let Some(id) = item_id(&i) else {
                    return;
                };
                {
                    let mut c = p.choices.borrow_mut();
                    let next = c.mode(&id).next();
                    c.mirror.insert(id, next);
                }
                p.refresh();
            });
            let weak = Rc::downgrade(&p);
            let i = item.downgrade();
            star.connect_clicked(move |_| {
                let (Some(p), Some(i)) = (weak.upgrade(), i.upgrade()) else {
                    return;
                };
                if !p.ready() {
                    return;
                }
                let Some(id) = item_id(&i) else {
                    return;
                };
                {
                    let mut c = p.choices.borrow_mut();
                    if !c.favorites.remove(&id) {
                        c.favorites.insert(id);
                    }
                }
                glib::idle_add_local_once(move || p.refresh());
            });
        });
        let weak = Rc::downgrade(panel);
        factory.connect_bind(move |_, item| {
            if let Some(p) = weak.upgrade() {
                p.paint_state(item);
                p.paint_poster(item);
            }
        });
        factory.connect_unbind(|_, item| {
            if let Some(pic) = item
                .child()
                .and_downcast::<gtk::Box>()
                .and_then(|c| c.first_child().and_downcast::<gtk::Overlay>())
                .and_then(|o| o.child().and_downcast::<gtk::Button>())
                .and_then(|b| b.child().and_downcast::<gtk::Picture>())
            {
                pic.set_paintable(None::<&gdk::Paintable>);
            }
        });
        let weak = Rc::downgrade(panel);
        panel.grid.connect_activate(move |_, i| {
            if let Some(p) = weak.upgrade() {
                if let Some(id) = p.model.string(i) {
                    p.play(id.as_str());
                }
            }
        });
        for (button, selected) in [(&panel.library, false), (&panel.selected, true)] {
            let weak = Rc::downgrade(panel);
            button.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.choices.borrow_mut().selected_only = selected;
                    p.refresh();
                }
            });
        }
        let weak = Rc::downgrade(panel);
        panel.search.connect_search_changed(move |e| {
            if let Some(p) = weak.upgrade() {
                p.choices.borrow_mut().query = e.text().to_string();
                p.refresh();
            }
        });
        for (b, mode) in &panel.chips {
            let mode = *mode;
            let weak = Rc::downgrade(panel);
            b.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    {
                        let mut c = p.choices.borrow_mut();
                        c.favorites_only = mode == "favorites";
                        if mode != "favorites" {
                            c.tags.clear();
                            if mode != "all" {
                                c.tags.insert(mode.into());
                            }
                        }
                    }
                    p.refresh();
                }
            });
        }
        let weak = Rc::downgrade(panel);
        panel.all.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                if !p.ready() {
                    return;
                }
                p.choices
                    .borrow_mut()
                    .toggle_visible(&p.choice.borrow().clips);
                p.refresh();
            }
        });
    }
}

pub fn build(
    assets: Arc<Assets>,
    status: gtk::Label,
    shared: crate::settings::SharedSettings,
    observations: crate::app_state::Observations,
) -> Result<RetargetView, String> {
    let initial = source_choice(&assets, SkeletonType::Human)?;
    let choice = Rc::new(RefCell::new(initial));
    let families = Arc::new(
        assets
            .catalog
            .entries
            .iter()
            .map(|e| (e.skeleton_type, e.rig_display_name.clone()))
            .collect::<Vec<_>>(),
    );
    let rows_by_family = assets
        .catalog
        .entries
        .iter()
        .map(|e| {
            Ok((
                e.skeleton_type,
                assets.clips(e.skeleton_type, PreviewTheme::Dark)?,
            ))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
    let worker_assets = assets.clone();
    let upload = Rc::new(RefCell::new(ManagedIncoming::default()));
    let state = Rc::new(RefCell::new(State {
        owner: None,
        prepared: None,
        doc: None,
        ordinary_source: None,
        listing_active: false,
        arm: 0.,
        export_result: None,
        seam_result: None,
        mcp_seam_job: None,
        current: None,
        revision: 0,
        rendered: None,
        render_error: None,
        job: 0,
        cancelled_job: false,
        job_error: None,
        dialog_open: false,
        region_review: Rc::new(RefCell::new(None)),
        last_import_dir: None,
        play_epoch: 0,
        path: None,
        generation: 1,
        pending: false,
        time: 0.,
        playing: false,
        clock: Instant::now(),
        yaw: 0.35,
        pitch: 0.15,
        zoom: 1.,
        pan: [0.; 2],
        orthographic: false,
        bones: true,
        wire: false,
    }));
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.set_vexpand(true);
    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_hexpand(true);
    split.set_vexpand(true);
    root.append(&split);
    let center = gtk::Box::new(gtk::Orientation::Vertical, 4);
    center.set_hexpand(true);
    let overlay = gtk::Overlay::new();
    overlay.set_vexpand(true);
    overlay.add_css_class("viewport");
    overlay.add_css_class("workshop-viewport");
    overlay.set_overflow(gtk::Overflow::Hidden);
    let pic = gtk::Picture::new();
    pic.set_can_shrink(true);
    pic.set_vexpand(true);
    pic.set_hexpand(true);
    overlay.set_child(Some(&pic));
    let hint = label("Choose your rigged 3D model", "placeholder");
    hint.set_halign(gtk::Align::Center);
    hint.set_valign(gtk::Align::Center);
    overlay.add_overlay(&hint);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tools.set_halign(gtk::Align::Start);
    tools.set_valign(gtk::Align::Start);
    tools.add_css_class("viewport-tools");
    tools.set_margin_top(8);
    tools.set_margin_start(8);
    let mut tool_buttons = Vec::new();
    for (name, id) in [
        ("Perspective", 0),
        ("Grid", 1),
        ("Bones", 2),
        ("Wire", 3),
        ("Frame", 4),
    ] {
        let b = button(name, "tool-btn");
        let a = state.clone();
        let scene = shared.clone();
        b.connect_clicked(move |b| {
            let mut s = a.borrow_mut();
            match id {
                0 => {
                    s.orthographic = !s.orthographic;
                    b.set_label(if s.orthographic {
                        "Orthographic"
                    } else {
                        "Perspective"
                    });
                }
                1 => {
                    let grid = scene.borrow().grid;
                    scene.borrow_mut().grid = !grid;
                }
                2 => s.bones = !s.bones,
                3 => s.wire = !s.wire,
                _ => {
                    s.zoom = 1.;
                    s.pan = [0.; 2];
                }
            }
        });
        tool_buttons.push((id, b.clone()));
        tools.append(&b);
    }
    overlay.add_overlay(&tools);
    let a = state.clone();
    let scene = shared.clone();
    tools.add_tick_callback(move |_, _| {
        let s = a.borrow();
        for (id, b) in &tool_buttons {
            let active = match id {
                0 => s.orthographic,
                1 => scene.borrow().grid,
                2 => s.bones,
                3 => s.wire,
                _ => false,
            };
            if active != b.has_css_class("tool-btn-on") {
                if active {
                    b.add_css_class("tool-btn-on");
                } else {
                    b.remove_css_class("tool-btn-on");
                }
            }
        }
        glib::ControlFlow::Continue
    });
    let a = state.clone();
    let read = Rc::new(move || {
        let s = a.borrow();
        (s.yaw, s.pitch)
    });
    let a = state.clone();
    let apply = Rc::new(move |yaw, pitch| {
        let mut s = a.borrow_mut();
        s.yaw = yaw;
        s.pitch = pitch;
    });
    crate::workshop::attach_orientation_and_hints(&overlay, read, apply);
    let orbit = gtk::GestureDrag::new();
    orbit.set_button(1);
    let origin = Rc::new(Cell::new((0., 0.)));
    let o = origin.clone();
    let a = state.clone();
    orbit.connect_drag_begin(move |_, _, _| {
        let s = a.borrow();
        o.set((s.yaw, s.pitch));
    });
    let a = state.clone();
    orbit.connect_drag_update(move |_, x, y| {
        let mut s = a.borrow_mut();
        let (u, v) = origin.get();
        s.yaw = u - x as f32 * 0.006;
        s.pitch = (v + y as f32 * 0.006).clamp(-1.565, 1.565);
    });

    let observe = observations.clone();
    orbit
        .connect_drag_begin(move |_, _, _| observe.pointer("Use Your Rigged Model", "orbit", true));
    let observe = observations.clone();
    orbit.connect_drag_end(move |_, _, _| observe.pointer("Use Your Rigged Model", "orbit", false));
    let observe = observations.clone();
    orbit.connect_cancel(move |_, _| observe.pointer("Use Your Rigged Model", "orbit", false));
    pic.add_controller(orbit.clone());
    let pan = gtk::GestureDrag::new();
    pan.set_button(2);
    let origin = Rc::new(Cell::new([0.; 2]));
    let o = origin.clone();
    let a = state.clone();
    let observe = observations.clone();
    pan.connect_drag_begin(move |_, _, _| {
        let s = a.borrow();
        o.set(s.pan);
        observe.pointer("Use Your Rigged Model", "pan", true);
    });
    let a = state.clone();
    pan.connect_drag_update(move |_, x, y| {
        let mut s = a.borrow_mut();
        let p = origin.get();
        s.pan = [p[0] - x as f32 * 0.005, p[1] + y as f32 * 0.005];
    });
    let observe = observations.clone();
    pan.connect_drag_end(move |_, _, _| observe.pointer("Use Your Rigged Model", "pan", false));
    let observe = observations.clone();
    pan.connect_cancel(move |_, _| observe.pointer("Use Your Rigged Model", "pan", false));
    pic.add_controller(pan);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let a = state.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let mut s = a.borrow_mut();
        s.zoom = (s.zoom * (dy * 0.08).exp() as f32).clamp(0.15, 8.);
        glib::Propagation::Stop
    });
    pic.add_controller(scroll);
    center.append(&overlay);
    let playback = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    playback.add_css_class("playback");
    let clip_title = label("", "anim-name");
    let prev_frame = button("◀", "tool-btn");
    prev_frame.set_tooltip_text(Some("Previous frame"));
    let play = button("▶", "seg-active");
    let next_frame = button("▶", "tool-btn");
    next_frame.set_tooltip_text(Some("Next frame"));
    let time = label("0 / 0", "status-text");
    let scrub = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 1., 0.001);
    scrub.set_draw_value(false);
    scrub.set_hexpand(true);
    playback.append(&clip_title);
    playback.append(&prev_frame);
    playback.append(&play);
    playback.append(&next_frame);
    playback.append(&time);
    playback.append(&scrub);
    center.append(&playback);
    split.set_start_child(Some(&center));
    let rail = gtk::Box::new(gtk::Orientation::Vertical, 6);
    rail.add_css_class("rail");
    rail.set_margin_start(6);
    rail.set_margin_end(6);
    let map_stage = gtk::Box::new(gtk::Orientation::Vertical, 6);
    map_stage.set_vexpand(true);
    let list_stage = gtk::Box::new(gtk::Orientation::Vertical, 6);
    list_stage.set_vexpand(true);
    list_stage.set_visible(false);
    rail.append(&map_stage);
    rail.append(&list_stage);
    map_stage.append(&label("Use Your Rigged Model", "panel-header"));
    let family_names = families.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>();
    let source_dropdown = gtk::DropDown::from_strings(&family_names);
    source_dropdown.set_selected(
        families
            .iter()
            .position(|(f, _)| *f == SkeletonType::Human)
            .ok_or("Missing Human family")? as u32,
    );
    map_stage.append(&label("Source skeleton (retarget library)", "panel-header"));
    source_dropdown.set_tooltip_text(Some("Select the bundled animation source before importing a target. This does not identify or replace the imported skeleton. Original takes play independently."));
    map_stage.append(&source_dropdown);
    let source_context = label(
        "Library source only; imported rigs keep their own skeleton.",
        "status-text",
    );
    source_context.set_wrap(true);
    map_stage.append(&source_context);

    let choose = button("Choose rigged model…", "btn-primary");
    map_stage.append(&choose);
    let filename = label("No model selected", "status-text");
    filename.set_wrap(true);
    map_stage.append(&filename);
    let unload_target = button("Unload rigged model", "tool-btn");
    unload_target.set_visible(false);
    map_stage.append(&unload_target);
    let original_list = gtk::StringList::new(&[]);
    let original_dropdown =
        gtk::DropDown::new(Some(original_list.clone()), None::<gtk::Expression>);
    original_dropdown.set_visible(false);
    map_stage.append(&original_dropdown);
    let preview_original = button("Preview original take", "tool-btn");
    let export_original = button("Export original take…", "tool-btn");
    let original_actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    original_actions.append(&preview_original);
    original_actions.append(&export_original);
    original_actions.set_visible(false);
    map_stage.append(&original_actions);
    let original_context = label("", "status-text");
    original_context.set_wrap(true);
    original_context.set_visible(false);
    map_stage.append(&original_context);
    let a = state.clone();
    let st = status.clone();
    let take_choice = original_dropdown.clone();
    preview_original.connect_clicked(move |_| {
        match a
            .borrow_mut()
            .toggle_source_preview(take_choice.selected() as usize)
        {
            Ok(true) => st.set_text("Original source take · native skeletal and shape playback"),
            Ok(false) => st.set_text("Ready · target skeleton mapping"),
            Err(e) => st.set_text(&e),
        }
    });
    let a = state.clone();
    let st = status.clone();
    export_original.connect_clicked(move |b| {
        let (bytes, ordinary, job, revision) = {
            let mut s = a.borrow_mut();
            if s.pending || s.dialog_open || s.listing_active {
                return;
            }
            let Some(owner) = s.owner.as_ref() else {
                return;
            };
            let (bytes, ordinary) = if let Some(source) = owner.source_animation.as_ref() {
                (source.bytes().to_vec(), false)
            } else if !owner.original_skeletal_takes.is_empty() {
                match crate::display_export::bounded(owner.model.preview_path()) {
                    Ok(bytes) => (bytes, true),
                    Err(e) => {
                        st.set_text(&e);
                        return;
                    }
                }
            } else {
                return;
            };
            s.dialog_open = true;
            s.playing = false;
            s.clock = Instant::now();
            (bytes, ordinary, s.job, s.revision)
        };
        let dlg = gtk::FileChooserDialog::new(
            Some(if ordinary {
                "Export original rigged model and authored takes"
            } else {
                "Export original source take"
            }),
            b.root().and_downcast::<gtk::Window>().as_ref(),
            gtk::FileChooserAction::Save,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ],
        );
        configure_local_browser(&dlg, a.borrow().last_import_dir.as_ref());
        dlg.set_current_name(if ordinary {
            "original-rigged-model.glb"
        } else {
            "original-animation.glb"
        });
        if ordinary {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("GLB (binary)"));
            filter.add_pattern("*.glb");
            dlg.add_filter(&filter);
            dlg.set_filter(&filter);
        } else {
            crate::full_glb_export::configure_formats(&dlg, true);
        }
        let st = st.clone();
        let a = a.clone();
        let guard = a.clone();
        let button = b.downgrade();
        let status = st.clone();
        crate::file_access::Browser::in_process(dlg).run(&status, move || {
            let state = guard.borrow();
            button.upgrade().is_some_and(|b| b.is_mapped())
                && state.dialog_open && !state.pending && !state.listing_active
                && state.owner.is_some() && state.job == job && state.revision == revision
        }, move |selection| {
            a.borrow_mut().dialog_open = false;
            if let Some(selection) = selection {
                crate::full_glb_export::save_async_selection(&selection, bytes, true, st.clone());
            } else {
                st.set_text("Original animation export cancelled");
            }
        });
    });
    let aut = button("Auto-Map + review", "tool-btn");
    aut.set_sensitive(false);
    let clear = button("Clear Mappings", "tool-btn");
    clear.set_visible(false);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    actions.append(&aut);
    actions.append(&clear);
    let chain_assist = button("Review geometry suggestions…", "tool-btn");
    chain_assist.set_tooltip_text(Some("Review geometry and hierarchy proposals from existing anchors, including reflected bilateral branches and differing chain lengths. Repeat after accepting verified anchors; unmatched accessories can stay unmapped."));
    chain_assist.set_sensitive(false);
    map_stage.append(&actions);
    map_stage.append(&chain_assist);
    let adaptive_review = button("Review adaptive motion…", "tool-btn");
    adaptive_review.set_sensitive(false);
    adaptive_review.set_tooltip_text(Some("Select reviewed complete functional paths and independently confirm anatomical axes/parity, or explicitly clear the policy. No automatic mapping."));
    map_stage.append(&adaptive_review);
    let adaptive_status = label("Adaptive motion: legacy default", "status-text");
    adaptive_status.set_wrap(true);
    map_stage.append(&adaptive_status);
    let motion_review = button("Review motion limits…", "tool-btn");
    motion_review.set_tooltip_text(Some("Observe original target-joint rotations and explicitly review optional local angle and speed caps. Leaves other tracks unchanged."));
    motion_review.set_sensitive(false);
    map_stage.append(&motion_review);
    let profile_actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let save_profile = button("Save mapping…", "tool-btn");
    let load_profile = button("Load mapping…", "tool-btn");
    save_profile.set_sensitive(false);
    load_profile.set_sensitive(false);
    save_profile.set_tooltip_text(Some(
        "Save reviewed pairings for these exact source and target rigs; no model data.",
    ));
    load_profile.set_tooltip_text(Some(
        "Restore a compatible mapping profile, with exact rig identity checks.",
    ));
    profile_actions.append(&save_profile);
    profile_actions.append(&load_profile);
    map_stage.append(&profile_actions);
    let coverage_button = button("Chain coverage diagnostic…", "tool-btn");
    coverage_button.set_tooltip_text(Some("Inspect exact bind-space mesh support beyond a target chain. Read-only; no bones or weights are changed."));
    map_stage.append(&coverage_button);
    let seam_review_button = button("Review skin seams…", "tool-btn");
    seam_review_button.set_tooltip_text(Some("Inspect exact source topology, split-seam weights and explicit draft authority rows. No repair is applied."));
    map_stage.append(&seam_review_button);
    let count = label("0 mapped / 0 target joints", "status-text");
    map_stage.append(&count);
    let (source_pane, sources, source_count) =
        bone_list("Library source skeleton", "Source bones filter");
    let (target_pane, targets, target_count) =
        bone_list("Your 3D Rig Model", "Target bones filter");
    let map_panes = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    map_panes.set_vexpand(true);
    map_panes.append(&source_pane);
    map_panes.append(&label("⇨", "status-text"));
    let target_dock = gtk::Box::new(gtk::Orientation::Vertical, 4);
    target_dock.set_hexpand(true);
    target_dock.append(&target_pane);
    let identical_hint = label(
        "No bone mapping needed. Your model uses the same Mesh2Motion bone graph.",
        "status-text",
    );
    identical_hint.set_wrap(true);
    identical_hint.set_visible(false);
    target_dock.append(&identical_hint);
    map_panes.append(&target_dock);
    map_stage.append(&map_panes);
    let apply = button("Assign selected pair", "tool-btn");
    apply.set_tooltip_text(Some(
        "Keyboard alternative: select a source and target bone and assign",
    ));
    map_stage.append(&apply);
    let bake = button("Continue", "btn-primary");
    bake.set_sensitive(false);
    map_stage.append(&bake);
    let back = button("Back to mapping", "tool-btn");
    back.set_sensitive(false);
    let arm_label = label("Expand / Contract Arms", "panel-header");
    let arm_input = gtk::SpinButton::with_range(-120., 20., 1.);
    let arm_updating = Rc::new(Cell::new(false));
    let export = button("Download (0)", "btn-primary");
    export.set_sensitive(false);
    export.set_hexpand(true);
    let contents = gtk::DropDown::from_strings(&["Full model + animations", "Skeleton only"]);
    let naming = gtk::DropDown::from_strings(&["Default bone names", "Mixamo bone names"]);
    let export_options = gtk::Box::new(gtk::Orientation::Vertical, 4);
    export_options.append(&label("Export contents", "status-text"));
    export_options.append(&contents);
    export_options.append(&label("Bone naming", "status-text"));
    export_options.append(&naming);
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    footer.append(&back);
    footer.append(&export);
    let progress = label("Waiting for a target model", "status-text");
    progress.set_wrap(true);
    let panel = gtk::ScrolledWindow::new();
    panel.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    panel.set_min_content_width(430);
    panel.set_child(Some(&rail));
    // Keep the action bar reachable when cards or mapping rows exceed the viewport.
    // The animation library and mapping rail scroll independently of this footer.
    panel.set_vexpand(true);
    let dock = gtk::Box::new(gtk::Orientation::Vertical, 4);
    dock.append(&panel);
    dock.append(&export_options);
    dock.append(&footer);
    dock.append(&progress);
    export_options.set_visible(false);
    footer.set_visible(false);
    split.set_end_child(Some(&dock));
    split.set_resize_end_child(false);
    let pane = split.clone();
    let first = Rc::new(Cell::new(true));
    root.add_tick_callback(move |w, _| {
        if first.get() && w.width() > 800 {
            pane.set_position(w.width() * 55 / 100);
            first.set(false);
        }
        glib::ControlFlow::Continue
    });
    let (tx, rx) = sync_channel::<Work>(1);
    let (out, received) = sync_channel::<Reply>(1);
    std::thread::Builder::new()
        .name("m2m-native-retarget".into())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                let result = match job {
                    Work::Open(job, files, family) => {
                        let rows = &rows_by_family[&family];
                        let rep = rows.iter().find(|c| c.id == "Idle_A").unwrap_or(&rows[0]);
                        match NativeRetarget::open_input_files_family(
                            &worker_assets,
                            &files,
                            rep,
                            family,
                        ) {
                            Ok(s) => {
                                let name = s
                                    .model
                                    .path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned();
                                Reply::Opened(job, Box::new(s), name, None)
                            }
                            Err(e) => Reply::Error(job, e),
                        }
                    }
                    Work::OpenManaged(job, private, name, sha, family) => {
                        let rows = &rows_by_family[&family];
                        let rep = rows.iter().find(|c| c.id == "Idle_A").unwrap_or(&rows[0]);
                        match NativeRetarget::open_selected_family(
                            &worker_assets,
                            &[private.path().to_path_buf()],
                            rep,
                            family,
                        ) {
                            Ok(mut s) => match s.model.retain_managed_source(private) {
                                Ok(()) => Reply::Opened(job, Box::new(s), name, Some(sha)),
                                Err(e) => Reply::Error(job, e),
                            },
                            Err(e) => Reply::Error(job, e),
                        }
                    }
                    Work::Bake(job, owner, i, arm) => {
                        let rows = &rows_by_family[&owner.source_family];
                        let r = rows
                            .get(i)
                            .ok_or_else(|| "Invalid source clip".to_string())
                            .and_then(|clip| owner.bake_adjusted(&worker_assets, clip, arm, false));
                        Reply::Baked(job, owner, i, arm, Box::new(r))
                    }
                    Work::EvaluateSeam(job,owner,scope,request)=>{
                        let rows=&rows_by_family[&owner.source_family];
                        let result=crate::seam_review_ui::evaluate_private(&owner,&worker_assets,rows,&scope,&request);
                        Reply::EvaluatedSeam(job,owner,result)
                    }
                    Work::Export(job, owner, indices, arm, full, mixamo, native_fbx, managed_fbx_preset) => {
                        let rows = &rows_by_family[&owner.source_family];
                        let result = (|| {
                            let bakes = indices
                                .into_iter()
                                .map(|(i, mirror)| {
                                    let clip = rows.get(i).ok_or("Unknown source animation")?;
                                    owner.bake_adjusted(&worker_assets, clip, arm, mirror)
                                })
                                .collect::<Result<Vec<_>, String>>()?;
                            if native_fbx {
                                if !full || mixamo {return Err("Native source-skin FBX requires full contents and original bone naming".into());}
                                let bytes = owner.export_native_fbx(&bakes)?;
                                if managed_fbx_preset.is_some() {
                                    m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&bytes, bakes.len()).map_err(|e| format!("FBX managed export verification: {e:?}"))?;
                                }
                                return Ok(bytes);
                            }
                            let mut bytes = owner.export_many(&bakes, full)?;
                            if mixamo {
                                bytes = crate::remix_ui::remix_mixamo(&bytes, full)?;
                            }
                            if let Some(preset) = managed_fbx_preset.as_deref() {
                                bytes = crate::fbx_export::encode(&bytes, preset)?;
                                m2m_fbx_transfer::editor_route::verify_managed_full_fbx(&bytes, bakes.len()).map_err(|e| format!("FBX managed export verification: {e:?}"))?;
                            }
                            Ok(bytes)
                        })();
                        Reply::Exported(job, owner, result)
                    }
                };
                if out.send(result).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let a = state.clone();
    let sender = tx.clone();
    let st = status.clone();
    let incoming = upload.clone();
    let chosen_source = choice.clone();
    choose.connect_clicked(move |b| {
        if a.borrow().pending || a.borrow().dialog_open || incoming.borrow_mut().active() {
            return;
        }
        a.borrow_mut().dialog_open = true;
        let family = chosen_source.borrow().family;
        let (job, revision) = { let s = a.borrow(); (s.job, s.revision) };
        let dlg = gtk::FileChooserDialog::new(
            Some("Choose one rigged model and any required companion resources"),
            b.root().and_downcast::<gtk::Window>().as_ref(),
            gtk::FileChooserAction::Open,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Import", gtk::ResponseType::Accept),
            ],
        );
        configure_local_browser(&dlg, a.borrow().last_import_dir.as_ref());
        dlg.set_select_multiple(true);
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Rigged models and common companion resources"));
        for suffix in [
            "*.glb", "*.fbx", "*.gltf", "*.GLB", "*.FBX", "*.GLTF", "*.bin", "*.png", "*.jpg",
            "*.jpeg",
        ] {
            filter.add_pattern(suffix);
        }
        dlg.add_filter(&filter);
        let all = gtk::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        dlg.add_filter(&all);
        let sender = sender.clone();
        let a = a.clone();
        let st = st.clone();
        let guard = a.clone();
        let source = chosen_source.clone();
        let button = b.downgrade();
        let status = st.clone();
        crate::file_access::Browser::in_process(dlg).run(&status, move || {
            let state = guard.borrow();
            button.upgrade().is_some_and(|b| b.is_mapped())
                && state.dialog_open && !state.pending
                && state.job == job && state.revision == revision
                && source.borrow().family == family
        }, move |selection| {
            a.borrow_mut().dialog_open = false;
            if let Some(selection) = selection {
                match selection.inputs() {
                    Ok(files) if !files.paths().is_empty() => {
                        let mut state = a.borrow_mut();
                        state.last_import_dir = files.paths()[0].parent().map(PathBuf::from);
                        let job = state.job.wrapping_add(1);
                        if sender.try_send(Work::Open(job, files, family)).is_ok() {
                            state.begin(job);
                            st.set_text("Importing actual rig and selected resources…");
                        } else {
                            st.set_text("Import worker busy; retry");
                        }
                    }
                    Ok(_) => st.set_text("Choose local model files and companion resources"),
                    Err(e) => st.set_text(&e),
                }
            }
        });
    });
    let drop_target = gtk::DropTargetAsync::new(
        Some(gdk::ContentFormats::new(&["text/uri-list"])),
        gdk::DragAction::COPY,
    );
    let a = state.clone();
    let sender = tx.clone();
    let st = status.clone();
    let incoming = upload.clone();
    let chosen_source = choice.clone();
    drop_target.connect_drop(move |_, drop, _, _| {
        if a.borrow().pending || a.borrow().dialog_open || incoming.borrow_mut().active() {
            return false;
        }
        let family = chosen_source.borrow().family;
        let source = chosen_source.clone();
        a.borrow_mut().dialog_open = true;
        let (expected_job, expected_revision) = { let s = a.borrow(); (s.job, s.revision) };
        let a = a.clone();
        let sender = sender.clone();
        let st = st.clone();
        let drop = drop.clone();
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                let (stream, _) = drop
                    .read_future(&["text/uri-list"], glib::Priority::DEFAULT)
                    .await
                    .map_err(|e| e.to_string())?;
                let mut bytes = vec![];
                loop {
                    let part = stream
                        .read_bytes_future(4096, glib::Priority::DEFAULT)
                        .await
                        .map_err(|e| e.to_string())?;
                    if part.is_empty() {
                        break;
                    }
                    if bytes.len() + part.len() > 65536 {
                        return Err("Dropped file list exceeds 64 KiB".into());
                    }
                    bytes.extend_from_slice(part.as_ref());
                }
                crate::rigging_view::parse_model_drop(&bytes).and_then(crate::file_access::checked_model_drop)
            }
            .await;
            let mut s = a.borrow_mut();
            s.dialog_open = false;
            let accepted = result.and_then(|files| {
                if crate::file_access::flatpak()
                    && (s.job != expected_job || s.revision != expected_revision || source.borrow().family != family)
                {
                    return Err("Model context changed during drop; retry the operation".into());
                }
                s.last_import_dir = files.paths()[0].parent().map(PathBuf::from);
                let job = s.job.wrapping_add(1);
                sender
                    .try_send(Work::Open(job, files, family))
                    .map_err(|_| "Import worker busy; retry".to_string())?;
                s.begin(job);
                Ok(())
            });
            match accepted {
                Ok(()) => {
                    st.set_text("Importing actual rig and selected resources…");
                    drop.finish(gdk::DragAction::COPY);
                }
                Err(e) => {
                    st.set_text(&e);
                    drop.finish(gdk::DragAction::empty());
                }
            }
        });
        true
    });
    root.add_controller(drop_target);
    let mapping = Rc::new(MappingPanel {
        state: state.clone(),
        choice: choice.clone(),
        upload: upload.clone(),
        source: sources,
        target: targets,
        source_count,
        target_count,
        target_pane,
        identical_hint,
        mapped_count: count,
        clear,
        assign: apply,
        status: status.clone(),
        export: export.clone(),
        source_key: RefCell::new(None),
        target_key: RefCell::new(None),
        target_rows: RefCell::new(Vec::new()),
    });
    mapping.refresh();
    let region_outline = source_face_ui::attach(
        &map_stage,
        (&seam_review_button, &rail, &panel),
        &pic,
        &overlay,
        &orbit,
        &mapping,
        observations.clone(),
    );
    let weak = Rc::downgrade(&mapping);
    coverage_button.connect_clicked(move |button| {
        let Some(pane) = weak.upgrade() else {
            return;
        };
        if !pane.ready() {
            pane.status
                .set_text("Load an idle target in mapping stage first.");
            return;
        }
        let (catalog, job, revision) = {
            let s = pane.state.borrow();
            let Some(owner) = s.owner.as_ref() else {
                return;
            };
            match crate::chain_coverage_ui::catalog(owner) {
                Ok(c) => (c, s.job, s.revision),
                Err(e) => {
                    pane.status.set_text(&e);
                    return;
                }
            }
        };
        pane.state.borrow_mut().dialog_open = true;
        let run = Rc::downgrade(&pane);
        let close = Rc::downgrade(&pane);
        crate::chain_coverage_ui::open_dialog(
            button.root().and_downcast::<gtk::Window>().as_ref(),
            catalog,
            move |request| {
                let pane = run.upgrade().ok_or("Mapping workspace closed")?;
                let s = pane.state.borrow();
                if s.job != job
                    || s.revision != revision
                    || s.pending
                    || s.listing_active
                    || !s.dialog_open
                {
                    return Err("Mapping state changed; open fresh chain diagnostic.".into());
                }
                crate::chain_coverage_ui::diagnose(
                    s.owner.as_ref().ok_or("Actual target unavailable")?,
                    &request,
                )
            },
            move || {
                if let Some(pane) = close.upgrade() {
                    let mut s = pane.state.borrow_mut();
                    if s.job == job && s.revision == revision {
                        s.dialog_open = false;
                    }
                }
            },
        );
    });
    let weak = Rc::downgrade(&mapping);
    let seam_sender = tx.clone();
    seam_review_button.connect_clicked(move |button| {
        let Some(pane) = weak.upgrade() else {
            return;
        };
        if !pane.ready() {
            pane.status
                .set_text("Load an idle target in mapping stage first.");
            return;
        }
        let (scopes, revision) = {
            let s = pane.state.borrow();
            let Some(owner) = s.owner.as_ref() else {
                return;
            };
            match crate::seam_review_ui::scopes(owner) {
                Ok(c) if !c.is_empty() => (c, s.revision),
                Ok(_) => {
                    pane.status.set_text("No qualified source seam scopes.");
                    return;
                }
                Err(e) => {
                    pane.status.set_text(&e);
                    return;
                }
            }
        };
        let clips = pane
            .choice
            .borrow()
            .clips
            .iter()
            .map(|c| c.id.clone())
            .collect::<Vec<_>>();
        pane.state.borrow_mut().dialog_open = true;
        let page_owner = Rc::downgrade(&pane);
        let rows_owner = Rc::downgrade(&pane);
        let close = Rc::downgrade(&pane);
        let eval = Rc::downgrade(&pane);
        let sender = seam_sender.clone();
        crate::seam_review_ui::open_dialog(
            button.root().and_downcast::<gtk::Window>().as_ref(),
            scopes,
            clips,
            move |scope, request, finish| {
                let pane = eval.upgrade().ok_or("Mapping workspace closed")?;
                let job = {
                    let mut s = pane.state.borrow_mut();
                    if s.revision != revision || !s.dialog_open {
                        return Err("Mapping changed; open fresh seam review".into());
                    }
                    s.start_seam_evaluation(&sender, scope, request, true)?
                };
                let weak = Rc::downgrade(&pane);
                let mut finish = Some(finish);
                glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                    let Some(p) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let mut s = p.state.borrow_mut();
                    if s.job != job || s.revision != revision || !s.dialog_open {
                        return glib::ControlFlow::Break;
                    }
                    if s.pending {
                        return glib::ControlFlow::Continue;
                    }
                    let result = s
                        .seam_result
                        .take()
                        .unwrap_or_else(|| Err("Private evaluation cancelled".into()));
                    drop(s);
                    if let Some(done) = finish.take() {
                        done(result);
                    }
                    glib::ControlFlow::Break
                });
                Ok(())
            },
            move |scope, offset, limit| {
                let pane = page_owner.upgrade().ok_or("Mapping workspace closed")?;
                let s = pane.state.borrow();
                if s.revision != revision || s.pending || s.listing_active || !s.dialog_open {
                    return Err("Mapping state changed; open fresh seam review.".into());
                }
                crate::seam_review_ui::page(
                    s.owner.as_ref().ok_or("Actual target unavailable")?,
                    scope,
                    offset,
                    limit,
                )
            },
            move |scope, members| {
                let pane = rows_owner.upgrade().ok_or("Mapping workspace closed")?;
                let s = pane.state.borrow();
                if s.revision != revision || s.pending || s.listing_active || !s.dialog_open {
                    return Err("Mapping state changed; open fresh seam review.".into());
                }
                crate::seam_review_ui::authority(
                    s.owner.as_ref().ok_or("Actual target unavailable")?,
                    scope,
                    members,
                )
            },
            move || {
                if let Some(pane) = close.upgrade() {
                    let mut s = pane.state.borrow_mut();
                    if s.revision == revision && s.dialog_open {
                        if s.pending {
                            s.cancelled_job = true;
                        }
                        s.seam_result = None;
                        s.dialog_open = false;
                    }
                }
            },
        );
    });
    let listing = RetargetLibrary::new(
        state.clone(),
        choice.clone(),
        assets.clone(),
        upload.clone(),
        tx.clone(),
        status.clone(),
        (export.clone(), contents, naming),
    );
    list_stage.append(&listing.root);
    list_stage.append(&arm_label);
    list_stage.append(&arm_input);
    let refresh: Rc<dyn Fn()> = {
        let mapping = mapping.clone();
        Rc::new(move || mapping.refresh())
    };
    let authority = RetargetAuthority {
        state: state.clone(),
        choice: choice.clone(),
        assets: assets.clone(),
        families: families.clone(),
        source_dropdown: source_dropdown.clone(),
        sender: tx.clone(),
        upload: upload.clone(),
        refresh: refresh.clone(),
        hint: hint.clone(),
        filename: filename.clone(),
        status: status.clone(),
        observations: observations.clone(),
    };
    let motion_authority = authority.clone();
    motion_review
        .connect_clicked(move |button| motion_ui::open_motion_review(&motion_authority, button));
    let unload_authority = authority.clone();
    let unload_picture = pic.clone();
    unload_target.connect_clicked(move |_| {
        if unload_authority.busy() {
            return;
        }
        {
            let mut state = unload_authority.state.borrow_mut();
            if state.owner.is_none() {
                return;
            }
            unload_authority.restore_empty(&mut state);
        }
        unload_picture.set_paintable(None::<&gdk::Paintable>);
        (unload_authority.refresh)();
        unload_authority
            .status
            .set_text("Target unloaded · choose source and model");
    });
    let source_authority = authority.clone();
    source_dropdown.connect_selected_notify(move |drop| {
        if let Some((family, _)) = source_authority.families.get(drop.selected() as usize) {
            if let Err(e) = source_authority.change_source(*family) {
                // A notification racing target import/busy lock must not
                // leave the widget showing a source that was never accepted.
                let actual = source_authority.choice.borrow().family;
                if let Some(i) = source_authority
                    .families
                    .iter()
                    .position(|(f, _)| *f == actual)
                {
                    if drop.selected() != i as u32 {
                        drop.set_selected(i as u32);
                    }
                }
                source_authority.status.set_text(&e);
            }
        }
    });
    let adaptive_authority = authority.clone();
    adaptive_review.connect_clicked(move |button| {
        adaptive_ui::open_adaptive_review(&adaptive_authority, button)
    });
    let weak = Rc::downgrade(&mapping);
    let review_button = chain_assist.clone();
    aut.connect_clicked(move |_| {
        if let Some(pane) = weak.upgrade() {
            if pane.edit(MappingEdit::Auto) {
                review_button.emit_clicked();
            }
        }
    });
    for (profile_button, save) in [(&save_profile, true), (&load_profile, false)] {
        let weak = Rc::downgrade(&mapping);
        profile_button.connect_clicked(move |button| {
            let Some(pane) = weak.upgrade() else { return };
            if !pane.ready() {
                return;
            }
            let (bytes, job, revision) = {
                let s = pane.state.borrow();
                let Some(owner) = s.owner.as_ref() else {
                    return;
                };
                let bytes = if save {
                    match owner.mapping_profile() {
                        Ok(b) => Some(b),
                        Err(e) => {
                            pane.status.set_text(&e);
                            return;
                        }
                    }
                } else {
                    None
                };
                (bytes, s.job, s.revision)
            };
            let dlg = gtk::FileChooserDialog::new(
                Some(if save {
                    "Save mapping profile"
                } else {
                    "Load mapping profile"
                }),
                button.root().and_downcast::<gtk::Window>().as_ref(),
                if save {
                    gtk::FileChooserAction::Save
                } else {
                    gtk::FileChooserAction::Open
                },
                &[
                    ("Cancel", gtk::ResponseType::Cancel),
                    (
                        if save { "Save" } else { "Load" },
                        gtk::ResponseType::Accept,
                    ),
                ],
            );
            configure_local_browser(&dlg, None);
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Mesh2Motion mapping JSON"));
            filter.add_pattern("*.json");
            dlg.add_filter(&filter);
            dlg.set_filter(&filter);
            if save {
                dlg.set_current_name("rig-mapping.json");
            }
            pane.state.borrow_mut().dialog_open = true;
            let p = pane.clone();
            let guard = p.state.clone();
            let owner = button.downgrade();
            let status = p.status.clone();
            crate::file_access::Browser::in_process(dlg).run(&status, move || {
                let s = guard.borrow();
                owner.upgrade().is_some_and(|b| b.is_mapped())
                    && s.dialog_open && !s.pending && !s.listing_active
                    && s.job == job && s.revision == revision && s.owner.is_some()
            }, move |selection| {
                let mut s = p.state.borrow_mut();
                let current = s.job == job && s.revision == revision
                    && s.owner.is_some() && !s.pending && !s.listing_active;
                s.dialog_open = false;
                let outcome = match selection {
                    None => Ok("Mapping profile cancelled"),
                    Some(_) if !current => Err("Mapping changed; reopen the profile chooser".to_string()),
                    Some(selection) => {
                        if let Some(bytes) = &bytes {
                            selection.output().and_then(|target| crate::retarget::write_mapping_profile_output(&target, bytes)).map(|_| "Mapping profile saved")
                        } else {
                            selection.inputs().and_then(|inputs| crate::retarget::read_mapping_profile_input(&inputs))
                                .and_then(|data| s.edit_mapping(MappingEdit::LoadProfile(&data)))
                                .map(|_| "Mapping profile restored")
                        }
                    },
                };
                drop(s);
                match outcome {
                    Ok(message) => p.status.set_text(message),
                    Err(e) => p.status.set_text(&e),
                }
                p.refresh();
            });
        });
    }
    let weak = Rc::downgrade(&mapping);
    chain_assist.connect_clicked(move |button| {
        let Some(pane) = weak.upgrade() else { return };
        if !pane.ready() { return; }
        let (suggestions, explanation, functional, job, revision) = {
            let s = pane.state.borrow();
            let Some(owner) = s.owner.as_ref() else { return };
            let items = match owner.chain_suggestions() {
                Ok(v) => v,
                Err(e) => { pane.status.set_text(&e); return; }
            };
            let functional = functional_review_text(owner);
            if items.len() > 128 {
                pane.status.set_text("Too many proposals for one review; use smaller manually anchored chains.");
                return;
            }
            let rows = items.iter().map(|p| {
                use m2m_retarget_map::adaptive_chain::SuggestionKind as K;
                let reason = match p.kind {
                    K::OpenEndpoint => "topology endpoint; verify function".into(),
                    K::InteriorArc => format!("arc difference {:.1}%", p.arc_error * 100.),
                    K::BilateralHub => "bilateral branch hub; verify ancestry".into(),
                    K::MirroredCounterpart => "reflected counterpart; verify side".into(),
                    K::AxialInterior => "central chain candidate; verify anatomy".into(),
                    K::AxialBranchStart => "central branch candidate; verify anatomy".into(),
                };
                format!("{} ← {} ({reason})", owner.trusted.bones[p.target].display_name, owner.source_bones[p.source].display_name)
            }).collect::<Vec<_>>();
            (items, rows, functional, s.job, s.revision)
        };
        let dialog = gtk::Dialog::with_buttons(
            Some("Review functional paths and suggested mappings"),
            button.root().and_downcast::<gtk::Window>().as_ref(),
            gtk::DialogFlags::MODAL,
            &[("Cancel", gtk::ResponseType::Cancel), ("Apply suggestions", gtk::ResponseType::Accept)],
        );
        dialog.set_default_size(680, 560);
        let text = label("Choose only anatomically correct proposals. Branch hubs can differ in ancestry; accessory joints may remain unmatched. Repeat review after applying.", "hint");
        text.set_wrap(true);
        dialog.content_area().append(&text);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 6);
        for description in &functional {
            let item=label(description,"hint");
            item.set_wrap(true);
            item.set_xalign(0.);
            item.set_selectable(true);
            rows.append(&item);
        }
        let heading=label(if suggestions.is_empty(){"No selectable one-to-one proposals. Functional paths above remain review-only."}else{"Selectable one-to-one suggestions (not the whole paths above):"},"status-text");
        heading.set_wrap(true);
        rows.append(&heading);
        if suggestions.is_empty() { dialog.set_response_sensitive(gtk::ResponseType::Accept,false); }
        let checks = explanation.iter().zip(&suggestions).map(|(text, item)| {
            let check=gtk::CheckButton::with_label(text);
            // Structural changes are review-only; do not preselect
            // uncertain axial hubs or branches on adapted rigs.
            let _ = item;
            check.set_active(false);
            rows.append(&check);
            check
        }).collect::<Vec<_>>();
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vexpand(true);
        scroll.set_child(Some(&rows));
        dialog.content_area().append(&scroll);
        pane.state.borrow_mut().dialog_open = true;
        let weak = Rc::downgrade(&pane);
        let keep = Rc::new(RefCell::new(Some(dialog.clone())));
        dialog.connect_response(move |d,r| {
            if let Some(pane) = weak.upgrade() {
                let valid = {
                    let mut s = pane.state.borrow_mut();
                    s.dialog_open = false;
                    s.job == job && s.revision == revision
                };
                if r == gtk::ResponseType::Accept {
                    if valid {
                        let chosen = suggestions.iter().zip(&checks).filter_map(|(p,c)| c.is_active().then_some(*p)).collect::<Vec<_>>();
                        if chosen.is_empty() {
                            pane.status.set_text("No mapping proposals selected.");
                        } else if pane.edit(MappingEdit::ConfirmChains(&chosen)) {
                            pane.status.set_text("Reviewed mappings applied; review more geometry or test motion.");
                        }
                    } else { pane.status.set_text("Mapping changed; review suggestions again."); }
                }
            }
            d.close();
            keep.borrow_mut().take();
        });
        dialog.present();
    });
    let weak = Rc::downgrade(&mapping);
    mapping.clear.connect_clicked(move |_| {
        if let Some(pane) = weak.upgrade() {
            pane.edit(MappingEdit::Clear);
        }
    });
    let weak = Rc::downgrade(&mapping);
    mapping.assign.connect_clicked(move |_| {
        if let Some(pane) = weak.upgrade() {
            let source = pane
                .source
                .selected_row()
                .filter(|r| r.is_child_visible())
                .as_ref()
                .and_then(bone_row_name);
            let target = pane
                .target
                .selected_row()
                .filter(|r| r.is_child_visible())
                .as_ref()
                .and_then(bone_row_name);
            if let (Some(source), Some(target)) = (source, target) {
                pane.edit(MappingEdit::Assign {
                    target: &target,
                    source: &source,
                });
            }
        }
    });
    let a = state.clone();
    let st = status.clone();
    let incoming = upload.clone();
    bake.connect_clicked(move |_| {
        if incoming.borrow_mut().active() {
            return;
        }
        match a.borrow_mut().enter_listing() {
            Ok(()) => st.set_text("Native Retarget animation listing ready"),
            Err(e) => st.set_text(&e),
        }
    });
    let a = state.clone();
    back.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if !s.pending && s.listing_active {
            s.listing_active = false;
            s.arm = 0.;
            s.reset_bake();
        }
    });
    let a = state.clone();
    let sender = tx.clone();
    let guard = arm_updating.clone();
    arm_input.connect_value_changed(move |spin| {
        if guard.get() {
            return;
        }
        let mut s = a.borrow_mut();
        if s.pending || !s.listing_active || s.arm == spin.value() {
            return;
        }
        if let Some(i) = s.current {
            let _ = s.start_bake(&sender, i, spin.value());
        } else {
            s.arm = spin.value();
            s.revision = s.revision.wrapping_add(1);
        }
    });
    let weak = Rc::downgrade(&listing);
    export.connect_clicked(move |b| {
        let Some(l) = weak.upgrade() else {
            return;
        };
        if !l.ready() {
            return;
        }
        let indices = match l.choices.borrow().requests(&l.choice.borrow().clips) {
            Ok(x) => x,
            Err(e) => {
                l.status.set_text(&e);
                return;
            }
        };
        let full = l.contents.selected() == 0;
        let mixamo = l.naming.selected() == 1;
        // A direct source-material model has both a legacy GLB/glTF route
        // and an exact source-skin FBX route. Choose the real format before
        // baking, so the GUI never silently sends a Phong FBX through GLB.
        let direct_source = full
            && l.state.borrow().owner.as_ref().is_some_and(|o| {
                o.model
                    .material_source_fbx()
                    .is_some_and(|a| !a.is_layered())
                    && o.model.can_convert_direct_material_to_glb()
            });
        if direct_source {
            if mixamo
                && !l
                    .state
                    .borrow()
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.identical_rigs())
            {
                l.status
                    .set_text("Use default naming for arbitrary Retarget targets");
                return;
            }
            let dlg = gtk::FileChooserDialog::new(
                Some("Export selected retargeted animations"),
                b.root().and_downcast::<gtk::Window>().as_ref(),
                gtk::FileChooserAction::Save,
                &[
                    ("Cancel", gtk::ResponseType::Cancel),
                    ("Save", gtk::ResponseType::Accept),
                ],
            );
            configure_local_browser(&dlg, l.state.borrow().last_import_dir.as_ref());
            dlg.set_current_name("retargeted-animations.glb");
            crate::full_glb_export::configure_source_material_formats(&dlg);
            l.state.borrow_mut().dialog_open = true;
            let state = l.state.clone();
            let sender = l.sender.clone();
            let status = l.status.clone();
            let (expected_job, revision) = { let s = state.borrow(); (s.job, s.revision) };
            let guard = state.clone();
            let button = b.downgrade();
            let worker_button = button.clone();
            let message = status.clone();
            crate::file_access::Browser::in_process(dlg).run(&message, move || {
                let s = guard.borrow();
                button.upgrade().is_some_and(|b| b.is_mapped())
                    && s.dialog_open && !s.pending && s.listing_active
                    && s.owner.is_some() && s.job == expected_job && s.revision == revision
            }, move |selection| {
                state.borrow_mut().dialog_open = false;
                let Some(selection) = selection else { return; };
                let scoped = match selection.output() {
                    Ok(target) => target.scope().is_some(),
                    Err(e) => { status.set_text(&e); return; }
                };
                let native_fbx =
                    selection.filter_name() == Some("FBX (source skin)");
                if native_fbx && mixamo {
                    status.set_text("Source-skin FBX requires original bone naming");
                    return;
                }
                let job = {
                    let mut s = state.borrow_mut();
                    match s.start_export(&sender, indices, true, mixamo, native_fbx, None) {
                        Ok(job) => {
                            s.dialog_open = true;
                            job
                        }
                        Err(e) => {
                            status.set_text(&e);
                            return;
                        }
                    }
                };
                status.set_text("Preparing selected retargeted animations…");
                glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                    let result = {
                        let mut s = state.borrow_mut();
                        if s.job != job {
                            return glib::ControlFlow::Break;
                        }
                        if s.pending {
                            return glib::ControlFlow::Continue;
                        }
                        s.dialog_open = false;
                        let result = s.export_result.take()
                            .unwrap_or_else(|| Err("Retarget export ended without receipt".into()));
                        if scoped
                            && (s.revision != revision || !s.listing_active || s.owner.is_none()
                                || !worker_button.upgrade().is_some_and(|b| b.is_mapped()))
                        {
                            status.set_text("Retarget changed during export; prepared bytes discarded");
                            return glib::ControlFlow::Break;
                        }
                        result
                    };
                    match result {
                        Ok(bytes) => crate::full_glb_export::save_async_selection(&selection, bytes, true, status.clone()),
                        Err(e) => status.set_text(&e),
                    }
                    glib::ControlFlow::Break
                });
            });
            return;
        }
        let revision = l.state.borrow().revision;
        let job = {
            let mut s = l.state.borrow_mut();
            if mixamo
                && !(s.owner.as_ref().is_some_and(|o| o.identical_rigs())
                    && l.choice.borrow().family == SkeletonType::Human)
            {
                l.status
                    .set_text("Use default naming for arbitrary Retarget targets");
                return;
            }
            let native_fbx = full
                && s.owner
                    .as_ref()
                    .is_some_and(|o| o.model.requires_source_fbx());
            match s.start_export(&l.sender, indices, full, mixamo, native_fbx, None) {
                Ok(job) => {
                    s.dialog_open = true;
                    job
                }
                Err(e) => {
                    l.status.set_text(&e);
                    return;
                }
            }
        };
        l.status
            .set_text("Preparing selected retargeted animations…");
        let a = l.state.clone();
        let st = l.status.clone();
        let button = b.downgrade();
        glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
            let result = {
                let mut s = a.borrow_mut();
                if s.job != job {
                    return glib::ControlFlow::Break;
                }
                if s.pending {
                    return glib::ControlFlow::Continue;
                }
                s.export_result
                    .take()
                    .unwrap_or_else(|| Err("Retarget export ended without receipt".into()))
            };
            let Some(b) = button.upgrade() else {
                a.borrow_mut().dialog_open = false;
                return glib::ControlFlow::Break;
            };
            match result {
                Ok(bytes) => {
                    let dlg = gtk::FileChooserDialog::new(
                        Some("Export selected retargeted animations"),
                        b.root().and_downcast::<gtk::Window>().as_ref(),
                        gtk::FileChooserAction::Save,
                        &[
                            ("Cancel", gtk::ResponseType::Cancel),
                            ("Save", gtk::ResponseType::Accept),
                        ],
                    );
                    configure_local_browser(&dlg, a.borrow().last_import_dir.as_ref());
                    if crate::full_glb_export::is_native_fbx(&bytes) {
                        dlg.set_current_name("retargeted-animations.fbx");
                        let filter = gtk::FileFilter::new();
                        filter.set_name(Some("FBX (source skin)"));
                        filter.add_pattern("*.fbx");
                        dlg.add_filter(&filter);
                        dlg.set_filter(&filter);
                    } else {
                        dlg.set_current_name("retargeted-animations.glb");
                        crate::full_glb_export::configure_formats(&dlg, full);
                    }
                    let st = st.clone();
                    let a = a.clone();
                    let guard = a.clone();
                    let owner = b.downgrade();
                    let status = st.clone();
                    crate::file_access::Browser::in_process(dlg).run(&status, move || {
                        let s = guard.borrow();
                        owner.upgrade().is_some_and(|b| b.is_mapped())
                            && s.dialog_open && !s.pending && s.listing_active
                            && s.owner.is_some() && s.job == job && s.revision == revision
                    }, move |selection| {
                        a.borrow_mut().dialog_open = false;
                        if let Some(selection) = selection {
                            crate::full_glb_export::save_async_selection(&selection, bytes, full, st.clone());
                        } else {
                            st.set_text("Retarget export cancelled");
                        }
                    });
                }
                Err(e) => {
                    a.borrow_mut().dialog_open = false;
                    st.set_text(&e);
                }
            }
            glib::ControlFlow::Break
        });
    });
    let a = state.clone();
    play.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.pending || s.dialog_open || s.playback_duration().is_none() {
            return;
        }
        s.playing = !s.playing;
        if !s.playing {
            s.time = s.rendered.map(|(_, t)| f64::from(t)).unwrap_or(s.time);
        }
        s.play_epoch = s.play_epoch.wrapping_add(1);
        s.invalidate();
        s.clock = Instant::now();
    });
    for (b, delta) in [(&prev_frame, -1.), (&next_frame, 1.)] {
        let a = state.clone();
        b.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if s.pending || s.dialog_open {
                return;
            }
            let Some(duration) = s.playback_duration() else {
                return;
            };
            let t = s.rendered.map(|(_, t)| f64::from(t)).unwrap_or(s.time);
            s.time = f64::from((t + delta / 30.).clamp(0., duration) as f32).min(duration);
            s.playing = false;
            s.play_epoch = s.play_epoch.wrapping_add(1);
            s.invalidate();
            s.clock = Instant::now();
        });
    }
    let updating = Rc::new(Cell::new(false));
    let change = updating.clone();
    let a = state.clone();
    scrub.connect_value_changed(move |v| {
        if !change.get() {
            let mut s = a.borrow_mut();
            if s.pending || s.dialog_open || s.playback_duration().is_none() {
                return;
            }
            s.time = f64::from(v.value() as f32);
            s.playing = false;
            s.play_epoch = s.play_epoch.wrapping_add(1);
            s.invalidate();
        }
    });
    let worker = ViewportWorker::spawn_editor(crate::viewport::EditorFrameSource::StaticPrepared);
    let a = state.clone();
    let p = pic.clone();
    let st = status.clone();
    let last = Rc::new(RefCell::new(
        None::<(RenderRequest, Option<MappingBoneStatus>)>,
    ));
    let root_weak = root.downgrade();
    let refresh2 = refresh.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let Some(r) = root_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        a.borrow_mut().prune_seam_jobs();
        let private_mcp_worker_pending = {
            let s = a.borrow();
            s.pending && s.mcp_seam_job.as_ref().is_some_and(|j| j.id == s.job)
        };
        if !r.is_mapped() && !private_mcp_worker_pending {
            a.borrow_mut().clock = Instant::now();
            return glib::ControlFlow::Continue;
        }
        let mut refresh_needed = false;
        let mut s = a.borrow_mut();
        let scene_settings = *shared.borrow();
        while let Ok(reply) = received.try_recv() {
            match reply {
                Reply::Opened(job, owner, name, _sha) if job == s.job => {
                    s.pending = false;
                    if s.cancelled_job {
                        s.cancelled_job = false;
                        continue;
                    }
                    filename.set_text(&name);
                    let labels: Vec<String> = owner
                        .original_skeletal_takes
                        .iter()
                        .map(|t| {
                            if t.refusal().is_some() {
                                format!("{} · unavailable", t.name)
                            } else {
                                t.name.clone()
                            }
                        })
                        .collect();
                    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                    original_list.splice(0, original_list.n_items(), &labels);
                    if !labels.is_empty() {
                        original_dropdown.set_selected(0);
                    }
                    s.path = Some(owner.model.preview_path().to_path_buf());
                    s.prepared = Some(owner.prepared.clone());
                    s.owner = Some(owner);
                    s.listing_active = false;
                    s.arm = 0.;
                    s.reset_bake();
                    hint.set_visible(false);
                    refresh_needed = true;
                    progress.set_text("Actual target rig imported and mapped");
                    st.set_text("Ready · native rig mapped");
                }
                Reply::Baked(job, owner, index, arm, result) if job == s.job => {
                    s.pending = false;
                    s.owner = Some(owner);
                    if s.cancelled_job {
                        s.cancelled_job = false;
                        continue;
                    }
                    match *result {
                        Ok(doc) => {
                            s.doc = Some(Rc::new(doc));
                            s.current = Some(index);
                            s.arm = arm;
                            s.listing_active = true;
                            s.revision = s.revision.wrapping_add(1);
                            s.invalidate();
                            s.time = 0.;
                            s.clock = Instant::now();
                            s.playing = true;
                            progress.set_text("Rust retarget bake complete");
                            st.set_text("Ready · native retarget");
                        }
                        Err(e) => {
                            s.job_error = Some((job, e.clone()));
                            progress.set_text(&e);
                            st.set_text(&e);
                        }
                    }
                }
                Reply::EvaluatedSeam(job, owner, result) if job == s.job => {
                    s.owner = Some(owner);
                    s.pending = false;
                    let cancelled = s.cancelled_job;
                    s.cancelled_job = false;
                    if let Some(j) = s.mcp_seam_job.as_mut().filter(|j| j.id == job) {
                        if cancelled {
                            j.cancel();
                        }
                        j.finish(result);
                    } else if !cancelled {
                        s.seam_result = Some(result);
                    }
                }
                Reply::Exported(job, owner, result) if job == s.job => {
                    s.owner = Some(owner);
                    s.pending = false;
                    if s.cancelled_job {
                        s.cancelled_job = false;
                        continue;
                    }
                    s.export_result = Some(result);
                }
                Reply::Error(job, e) if job == s.job => {
                    s.pending = false;
                    if s.cancelled_job {
                        s.cancelled_job = false;
                        continue;
                    }
                    s.job_error = Some((job, e.clone()));
                    progress.set_text(&e);
                    st.set_text(&e);
                }
                _ => {}
            }
        }
        if !r.is_mapped() && !refresh_needed {
            s.clock = Instant::now();
            return glib::ControlFlow::Continue;
        }
        if refresh_needed {
            drop(s);
            refresh2();
            s = a.borrow_mut();
        }
        let uploading = upload.borrow_mut().active();
        choose.set_sensitive(!s.pending && !s.dialog_open && !uploading);
        source_dropdown
            .set_sensitive(!s.pending && !s.dialog_open && !uploading && s.path.is_none());
        let mapping_ready =
            !s.pending && !s.dialog_open && !uploading && !s.listing_active && s.owner.is_some();
        aut.set_sensitive(mapping_ready);
        chain_assist.set_sensitive(mapping_ready);
        adaptive_review.set_sensitive(mapping_ready);
        let adaptive_ready = match s.owner.as_ref().map(|o| o.adaptive_chains()) {
            None | Some(Ok(None)) => {
                adaptive_status.set_text("Adaptive motion: legacy default");
                true
            }
            Some(Ok(Some((paths, scope, _)))) => {
                use crate::retarget::AdaptiveScope;
                let label = match scope {
                    AdaptiveScope::SelectedChainsOnly => "selected only; other locals bind-held",
                    AdaptiveScope::SelectedChainOverrideExistingMappedMotion => {
                        "selected override; other legacy locals preserved"
                    }
                };
                adaptive_status.set_text(&format!(
                    "Adaptive motion: {} · {} reviewed paths",
                    label,
                    paths.len()
                ));
                true
            }
            Some(Err(_)) => {
                adaptive_status
                    .set_text("Adaptive policy stale: review or explicitly clear before Continue.");
                false
            }
        };

        motion_review
            .set_sensitive(mapping_ready && s.owner.as_ref().is_some_and(|o| o.can_continue()));
        save_profile.set_sensitive(mapping_ready);
        load_profile.set_sensitive(mapping_ready);
        mapping.clear.set_sensitive(mapping_ready);
        mapping.target.set_sensitive(mapping_ready);
        mapping.assign.set_sensitive(mapping_ready);
        mapping
            .source
            .set_sensitive(!s.pending && !s.dialog_open && !uploading && !s.listing_active);
        back.set_sensitive(!s.pending && !s.dialog_open && s.listing_active);
        let human = choice.borrow().family == SkeletonType::Human;
        arm_label.set_visible(human);
        arm_input.set_visible(human);
        arm_input.set_sensitive(!s.pending && !s.dialog_open && s.listing_active && human);
        map_stage.set_visible(!s.listing_active);
        list_stage.set_visible(s.listing_active);
        export_options.set_visible(s.listing_active);
        footer.set_visible(s.listing_active);
        arm_updating.set(true);
        arm_input.set_value(s.arm);
        arm_updating.set(false);
        bake.set_sensitive(
            mapping_ready && adaptive_ready && s.owner.as_ref().is_some_and(|o| o.can_continue()),
        );
        let active = s.listing_active;
        let current = s.current;
        let enabled = !s.pending && !s.dialog_open && !uploading && s.owner.is_some() && active;
        let identical = human && s.owner.as_ref().is_some_and(|o| o.identical_rigs());
        // Change only on state transitions; no per-frame template scans.
        let source_summary = if let Some(o) = s.owner.as_ref() {
            let r = &o.reference_family_review;
            if let Some((family, n)) = r.unique() {
                let family_name = assets.rig(family).rig_display_name.as_str();
                if family == choice.borrow().family {
                    format!("Imported rig contains exact {family_name} reference graph ({n} joints); extra anatomy is not mapped by this evidence.")
                } else {
                    format!("Imported rig contains exact {family_name} reference graph ({n} joints). Library choice is locked; unload only if you intend to change the library source.")
                }
            } else if r.unavailable.is_empty() {
                "Imported rig: no unique exact reference graph. Review anatomy; no automatic family assignment.".into()
            } else {
                "Imported rig: reference graph review incomplete. Library choice is independent of target anatomy.".into()
            }
        } else {
            "Library source only; imported rigs keep their own skeleton.".into()
        };
        if source_context.text().as_str() != source_summary {
            source_context.set_text(&source_summary);
        }
        let original_summary = if let (Some(owner), Some(take)) =
            (s.owner.as_ref(), s.active_skeletal())
        {
            format!("Original take · {} / {} joints have authored local tracks. Library mapping is NOT used; other joints may inherit motion.",take.local_track_joint_ids().len(),owner.trusted.bones.len())
        } else if s.active_source().is_some() {
            "Original take · native skeletal/shape playback; library mapping is NOT used.".into()
        } else {
            String::new()
        };
        original_context.set_visible(!original_summary.is_empty());
        if original_context.text().as_str() != original_summary {
            original_context.set_text(&original_summary);
        }
        let ordinary_available = s
            .owner
            .as_ref()
            .is_some_and(|o| !o.original_skeletal_takes.is_empty());
        let source_available = ordinary_available
            || s.owner
                .as_ref()
                .is_some_and(|o| o.source_animation.is_some());
        unload_target.set_visible(s.owner.is_some() && !s.listing_active);
        unload_target.set_sensitive(mapping_ready);
        original_dropdown.set_visible(ordinary_available && !s.listing_active);
        original_dropdown.set_sensitive(mapping_ready);
        export_original.set_label(if ordinary_available {
            "Export original model & takes…"
        } else {
            "Export original take…"
        });
        original_actions.set_visible(source_available && !s.listing_active);
        preview_original.set_sensitive(mapping_ready && source_available);
        export_original.set_sensitive(mapping_ready && source_available);
        preview_original.set_label(
            if s.active_source().is_some()
                || s.ordinary_source == Some(original_dropdown.selected() as usize)
            {
                "Back to target mapping"
            } else {
                "Preview original take"
            },
        );
        let playback_ready =
            !s.pending && !s.dialog_open && !uploading && s.playback_duration().is_some();
        prev_frame.set_sensitive(playback_ready);
        next_frame.set_sensitive(playback_ready);
        play.set_sensitive(playback_ready);
        scrub.set_sensitive(playback_ready);
        drop(s);
        listing.sync(
            active,
            current,
            scene_settings.preview_theme(),
            enabled,
            identical,
        );
        s = a.borrow_mut();
        if s.pending {
            progress.set_text("Working…");
        } else if progress.text() == "Working…" {
            progress.set_text(if s.listing_active {
                "Ready · native retarget"
            } else {
                "Ready · native rig mapped"
            });
        }
        let duration = s.playback_duration().unwrap_or(0.);
        let now = Instant::now();
        let dt = (now - s.clock).as_secs_f64().min(0.1);
        s.clock = now;
        s.yaw += dt as f32 * scene_settings.angular_speed();
        if s.playing && duration > 0. {
            s.time = (s.time + dt) % duration;
        }
        updating.set(true);
        scrub.set_range(0., duration.max(0.001));
        scrub.set_value(s.time);
        updating.set(false);
        play.set_label(if s.playing { "⏸" } else { "▶" });
        let name = s
            .original_name()
            .map(|name| format!("Original · {name}"))
            .or_else(|| {
                s.current
                    .and_then(|i| choice.borrow().clips.get(i).map(|c| c.label.clone()))
            })
            .unwrap_or_default();
        clip_title.set_text(&name);
        time.set_text(&format!(
            "{} / {}",
            (s.time * 30.).round() as u32,
            (duration * 30.).floor() as u32
        ));
        // A bake/export temporarily owns the target. Leave the last accepted
        // frame intact rather than republishing it under anatomy colors.
        if let (Some(model), Some(prepared), Some(owner)) = (&s.path, &s.prepared, &s.owner) {
            let overrides = if let Some(doc) = &s.doc {
                match doc.sample(s.time) {
                    Ok(x) => Some(x),
                    Err(e) => {
                        st.set_text(&format!("Retarget evaluation: {e:?}"));
                        return glib::ControlFlow::Continue;
                    }
                }
            } else if let Some(take) = s.active_skeletal() {
                match take.sample(s.time) {
                    Ok(x) => Some(x),
                    Err(e) => {
                        st.set_text(&e);
                        return glib::ControlFlow::Continue;
                    }
                }
            } else {
                None
            };
            let scale = p.scale_factor().max(1);
            let dims = [
                (p.width() * scale).max(16) as u32,
                (p.height() * scale).max(16) as u32,
            ];
            let req = RenderRequest {
                generation: s.generation,
                model: model.clone(),
                clip: None,
                display: None,
                time: s.time as f32,
                dimensions: dims,
                yaw: s.yaw,
                pitch: s.pitch,
                zoom: s.zoom,
                pan: s.pan,
                camera_anchor: None,
                orthographic: s.orthographic,
                grid: scene_settings.grid,
                floor_rgb: scene_settings.floor()[0],
                grid_rgb: scene_settings.floor()[1],
                bones: s.bones,
                wire: s.wire,
                light: scene_settings.light(),
                bone_opacity: scene_settings.opacity,
                overrides,
                prepared: Some(prepared.clone()),
                props: vec![],
            };
            let mapping = if s.original_active() {
                // Original source playback does not claim a target mapping.
                None
            } else {
                if owner.trusted.bones.len() != owner.target.joint_names.len()
                    || !owner
                        .trusted
                        .bones
                        .iter()
                        .zip(&owner.target.joint_names)
                        .enumerate()
                        .all(|(i, (b, name))| usize::from(b.index) == i && &b.display_name == name)
                {
                    st.set_text("Retarget palette order no longer matches mapping");
                    return glib::ControlFlow::Continue;
                }
                match MappingBoneStatus::new(
                    &owner.target,
                    owner.mapping.report.pairs.iter().map(|p| p.target as usize),
                    owner.identical_rigs() && owner.mapping.report.pairs.is_empty(),
                ) {
                    Ok(status) => Some(status),
                    Err(e) => {
                        st.set_text(&e);
                        return glib::ControlFlow::Continue;
                    }
                }
            };
            let key = (req.clone(), mapping.clone());
            if p.width() > 32 && p.height() > 32 && last.borrow().as_ref() != Some(&key) {
                observations.editor_pending("Use Your Rigged Model", None);
                region_outline.queue_draw();
                if worker.request_mapping(req.clone(), mapping) {
                    if last
                        .borrow()
                        .as_ref()
                        .is_none_or(|old| old.0.generation != req.generation)
                    {
                        observations.clear("Use Your Rigged Model");
                    }
                    observations.editor_pending(
                        "Use Your Rigged Model",
                        Some(worker.latest_requested_serial()),
                    );
                    *last.borrow_mut() = Some(key);
                }
            }
        }
        if let Some(reply) = worker.latest() {
            match reply {
                RenderReply::Frame(g, frame, observation) if g == s.generation => {
                    s.rendered = Some((g, observation.time));
                    let projection = crate::app_state::PageObservation {
                        skeleton_type: s
                            .owner
                            .as_ref()
                            .map(|d| d.trusted.rig.identifier.clone())
                            .unwrap_or_else(|| "imported".into()),
                        catalog_rig: None,
                        active_animation: s
                            .original_name()
                            .map(|name| format!("original:{name}"))
                            .or_else(|| s.current.map(|i| choice.borrow().clips[i].id.clone())),
                        active_track_count: s
                            .original_track_count()
                            .or_else(|| s.doc.as_ref().map(|d| d.clip.tracks.len() as u32)),
                        active_duration: s.playback_duration().map(|d| d as f32),
                        process_step: if s.original_active() {
                            "Original source playback".into()
                        } else if s.doc.is_some() {
                            "Retarget playback".into()
                        } else {
                            "Target skeleton mapping".into()
                        },
                        render: *observation,
                    };
                    observations.accept("Use Your Rigged Model", projection);
                    let texture = gdk::MemoryTexture::new(
                        frame.info.width as i32,
                        frame.info.height as i32,
                        gdk::MemoryFormat::R8g8b8a8Premultiplied,
                        &glib::Bytes::from_owned(frame.rgba),
                        frame.info.width as usize * 4,
                    );
                    p.set_paintable(Some(&texture));
                    region_outline.queue_draw();
                }
                RenderReply::Error(g, e) if g == s.generation => {
                    s.render_error = Some((g, e.clone()));
                    st.set_text(&e)
                }
                _ => {}
            }
        }
        glib::ControlFlow::Continue
    });
    Ok(RetargetView { root, authority })
}

#[cfg(test)]
mod retarget_drag_tests {
    use super::*;
    #[test]
    fn exact_current_source_drag_and_stale_refusal() {
        let payload = drag_payload("source A", "target A", 7, 11, "hips");
        let valid = |name: &str| name == "hips";
        assert_eq!(
            drag_source_from_payload(&payload, "source A", "target A", 7, 11, valid).as_deref(),
            Some("hips")
        );
        assert_eq!(
            drag_source_from_payload(&payload, "source B", "target A", 7, 11, valid),
            None
        );
        assert_eq!(
            drag_source_from_payload(&payload, "source A", "target B", 7, 11, valid),
            None
        );
        assert_eq!(
            drag_source_from_payload(&payload, "source A", "target A", 8, 11, valid),
            None
        );
        assert_eq!(
            drag_source_from_payload(&payload, "source A", "target A", 7, 12, valid),
            None
        );
        assert_eq!(
            drag_source_from_payload("hips", "source A", "target A", 7, 11, valid),
            None
        );
        let fake = drag_payload("source A", "target A", 7, 11, "other");
        assert_eq!(
            drag_source_from_payload(&fake, "source A", "target A", 7, 11, valid),
            None
        );
    }
}

#[cfg(test)]
mod retarget_listing_tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn actual_catalog_filters_hidden_selection_and_mirror_export_requests() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
        let assets = Assets::open(&root).unwrap();
        let clips = assets
            .clips(SkeletonType::Human, PreviewTheme::Dark)
            .unwrap();
        let idle = clips.iter().position(|c| c.id == "Idle_A").unwrap();
        let bow = clips.iter().position(|c| c.id == "Bow").unwrap();
        let mut c = ListingChoices::default();
        assert_eq!(c.visible(&clips).len(), clips.len());
        c.set_checked(clips[idle].id.clone(), true);
        c.query = "  BOW  ".into();
        let visible = c.visible(&clips);
        assert!(visible.contains(&clips[bow].id));
        assert!(!visible.contains(&clips[idle].id));
        c.toggle_visible(&clips);
        assert!(c.selected.contains(&clips[idle].id));
        assert!(visible.iter().all(|i| c.selected.contains(i)));
        c.toggle_visible(&clips);
        assert_eq!(c.selected.len(), 1);
        c.set_checked(clips[bow].id.clone(), true);
        c.mirror
            .insert(clips[bow].id.clone(), MirrorMode::Original.next().next());
        assert_eq!(c.export_count(), 3);
        let requests = c.requests(&clips).unwrap();
        assert!(requests.contains(&(idle, false)));
        assert!(requests.contains(&(bow, false)));
        assert!(requests.contains(&(bow, true)));
        assert_eq!(requests.len(), 3);
        c.selected_only = true;
        assert_eq!(c.visible(&clips), vec![clips[bow].id.clone()]);
        c.set_checked(clips[bow].id.clone(), false);
        assert_eq!(c.mode(&clips[bow].id), MirrorMode::Original);
        assert!(c.visible(&clips).is_empty());
        c.selected_only = false;
        c.query.clear();
        c.tags.insert("combat".into());
        c.tags.insert("locomotion".into());
        let expected = clips
            .iter()
            .filter(|x| {
                x.animation.tags.iter().any(|t| {
                    t.eq_ignore_ascii_case("combat") || t.eq_ignore_ascii_case("locomotion")
                })
            })
            .map(|x| x.id.clone())
            .collect::<Vec<_>>();
        assert!(!expected.is_empty());
        assert_eq!(c.visible(&clips), expected);
        c.tags.clear();
        c.toggle_visible(&clips);
        assert!(c.selected.len() > 8);
        assert!(c.requests(&clips).is_err());
    }
}

#[cfg(test)]
mod seam_job_lifecycle_tests {
    use super::*;
    #[test]
    fn exact_session_token_job_and_idempotent_terminal_receipts() {
        let mut j = McpSeamJob::new(8, "owner-session".into(), "abc".into(), 4);
        assert!(j.authorized("owner-session", "abc", 8));
        assert!(!j.authorized("other", "abc", 8));
        assert!(!j.authorized("owner-session", "abc", 9));
        assert!(!j.authorized("owner-session", "other", 8));
        assert_eq!(j.receipt()["job_status"], "pending");
        assert!(!j.delivered);
        j.finish(Ok(
            json!({"status":"refused_worsened","actual_gap_stretch_measured":true}),
        ));
        let r = j.receipt();
        assert_eq!(r["job_status"], "refused");
        assert_eq!(r["applied"], false);
        assert!(j.delivered);
        assert_eq!(r, j.receipt());
    }
    #[test]
    fn cancellation_requires_owner_return_and_discards_report() {
        let mut j = McpSeamJob::new(8, "owner-session".into(), "abc".into(), 4);
        j.cancel();
        assert_eq!(j.receipt()["job_status"], "cancelling");
        assert!(!j.delivered);
        j.finish(Ok(json!({"private":"not returned"})));
        let r = j.receipt();
        assert_eq!(r["job_status"], "cancelled");
        assert!(r.get("private").is_none());
        assert!(j.report.is_none());
        assert_eq!(r, j.receipt());
    }
}
