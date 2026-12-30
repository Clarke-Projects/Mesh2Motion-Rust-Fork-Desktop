//! Shared GTK/MCP motion review transaction for the native Retarget owner.
//! Evidence is read-only; editable caps live in a private dialog draft until
//! one explicit Apply. A mapping or target change invalidates the plan.
use super::{label, RetargetAuthority, State};
use crate::retarget::{MotionApplied, MotionJointEvidence, MotionLimitSelection};
use gtk::{glib, prelude::*};
use m2m_retarget_map::motion_envelope::{MotionLimits, MotionObservation, RotationInterpolation};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EvidenceRequest {
    pub expected_state_token: String,
    pub take_indices: Vec<usize>,
    pub target_ids: Vec<String>,
}
impl EvidenceRequest {
    pub fn valid(&self) -> bool {
        self.expected_state_token.len() == 64
            && self
                .expected_state_token
                .bytes()
                .all(|v| v.is_ascii_hexdigit())
            && !self.target_ids.is_empty()
            && self.target_ids.len() <= 128
            && self.take_indices.len() <= 128
            && self.target_ids.iter().collect::<BTreeSet<_>>().len() == self.target_ids.len()
            && self.take_indices.iter().collect::<BTreeSet<_>>().len() == self.take_indices.len()
            && self
                .target_ids
                .iter()
                .all(|id| !id.is_empty() && id.len() <= 512)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitRow {
    bone_id: String,
    max_excursion_rad: Option<f64>,
    max_speed_rad_per_second: Option<f64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LimitsRequest {
    pub expected_state_token: String,
    selections: Vec<LimitRow>,
}
impl LimitsRequest {
    pub fn into_plan(self) -> Result<Vec<MotionLimitSelection>, String> {
        if self.expected_state_token.len() != 64
            || !self
                .expected_state_token
                .bytes()
                .all(|v| v.is_ascii_hexdigit())
            || self.selections.len() > 4096
            || self
                .selections
                .iter()
                .map(|r| &r.bone_id)
                .collect::<BTreeSet<_>>()
                .len()
                != self.selections.len()
        {
            return Err("Invalid exact bounded motion limit selection".into());
        }
        self.selections
            .into_iter()
            .map(|row| {
                let a = row.max_excursion_rad;
                let s = row.max_speed_rad_per_second;
                if row.bone_id.is_empty()
                    || row.bone_id.len() > 512
                    || (a.is_none() && s.is_none())
                    || a.is_some_and(|x| {
                        !x.is_finite() || !(0. ..=std::f64::consts::PI).contains(&x)
                    })
                    || s.is_some_and(|x| !x.is_finite() || x < 0.)
                {
                    return Err("Explicit finite angle and/or speed limit required".into());
                }
                Ok(MotionLimitSelection {
                    bone_id: row.bone_id,
                    limits: MotionLimits {
                        max_excursion_rad: a,
                        max_speed_rad_per_second: s,
                    },
                })
            })
            .collect()
    }
}

pub(super) fn plan_json(plan: &[MotionLimitSelection]) -> Value {
    json!(plan
        .iter()
        .map(|row| json!({
            "bone_id":row.bone_id,
            "max_excursion_rad":row.limits.max_excursion_rad,
            "max_speed_rad_per_second":row.limits.max_speed_rad_per_second,
        }))
        .collect::<Vec<_>>())
}

fn observation_json(v: &MotionObservation) -> Value {
    json!({
        "key_count":v.key_count,"interval_count":v.interval_count,
        "step_discontinuities":v.step_discontinuities,"max_step_jump_rad":v.max_step_jump_rad,
        "max_excursion_rad":v.max_excursion_rad,"max_speed_rad_per_second":v.max_speed_rad_per_second,
        "max_excursion_degrees":v.max_excursion_rad.to_degrees(),
        "max_speed_degrees_per_second":v.max_speed_rad_per_second.map(f64::to_degrees),
    })
}
pub(super) fn evidence_json(rows: &[MotionJointEvidence]) -> Value {
    json!(rows.iter().map(|row|{
        let e=&row.authored;
        json!({
            "bone_id":row.bone_id,"display_name":row.display_name,
            "authored":{
                "selected_takes":e.selected_takes,"measured_takes":e.measured_takes,
                "missing_takes":e.missing_takes,"speed_measured_takes":e.speed_measured_takes,
                "discontinuous_takes":e.discontinuous_takes,"max_step_jump_rad":e.max_step_jump_rad,
                "total_keys":e.total_keys,"max_excursion_rad":e.max_excursion_rad,
                "max_speed_rad_per_second":e.max_speed_rad_per_second,
                "max_excursion_degrees":e.max_excursion_rad.map(f64::to_degrees),
                "max_speed_degrees_per_second":e.max_speed_rad_per_second.map(f64::to_degrees)
            },
            "takes":row.takes.iter().map(|t|json!({
                "index":t.index,"name":t.name,
                "interpolation":t.interpolation.map(|m|match m{RotationInterpolation::Slerp=>"slerp",RotationInterpolation::Step=>"step"}),
                "observation":t.observation.as_ref().map(observation_json)
            })).collect::<Vec<_>>()
        })
    }).collect::<Vec<_>>())
}
pub(super) fn applied_json(rows: &[MotionApplied]) -> Value {
    json!(rows.iter().map(|row|json!({
        "bone_id":row.bone_id,"before":observation_json(&row.before),"after":observation_json(&row.after),
        "excursion_limited_keys":row.excursion_limited_keys,
        "speed_limited_keys":row.speed_limited_keys,"cut_avoided_intervals":row.cut_avoided_intervals
    })).collect::<Vec<_>>())
}

impl State {
    /// Actual shared manual and MCP transaction. An unchanged plan (including
    /// order-independent same selections) does not reset playback or token.
    pub(super) fn replace_motion_limits(
        &mut self,
        mut plan: Vec<MotionLimitSelection>,
    ) -> Result<bool, String> {
        if self.pending || self.dialog_open || self.listing_active {
            return Err("Return to mapping and finish current input first".into());
        }
        let owner = self.owner.as_mut().ok_or("Actual target is required")?;
        plan.sort_by(|a, b| a.bone_id.cmp(&b.bone_id));
        if !plan.is_empty() && owner.adaptive_chains()?.is_some(){
            let ids=owner.adaptive_driven_joints()?.into_iter().map(|d|d.target_id).collect::<std::collections::BTreeSet<_>>();
            if plan.iter().any(|r|!ids.contains(&r.bone_id)){
                return Err("Adaptive policy permits motion limits only on explicitly selected chain joints. Prior plan unchanged.".into());
            }
        }

        if let Ok(existing) = owner.motion_limits() {
            let mut existing = existing.to_vec();
            existing.sort_by(|a, b| a.bone_id.cmp(&b.bone_id));
            if existing == plan {
                return Ok(false);
            }
        }
        owner.set_motion_limits(plan)?;
        self.reset_bake();
        Ok(true)
    }
}

struct MotionReview {
    authority: RetargetAuthority,
    dialog: gtk::Dialog,
    target: gtk::DropDown,
    targets: Vec<(String, String)>,
    take_checks: Vec<(usize, gtk::CheckButton)>,
    angle_enable: gtk::CheckButton,
    angle: gtk::Entry,
    speed_enable: gtk::CheckButton,
    speed: gtk::Entry,
    evidence: gtk::Label,
    summary: gtk::Label,
    message: gtk::Label,
    stage: gtk::Button,
    discard: gtk::Button,
    selected: Cell<usize>,
    loading: Cell<bool>,
    dirty: Cell<bool>,
    finished: Cell<bool>,
    draft: RefCell<BTreeMap<String, MotionLimitSelection>>,
    job: u64,
    revision: u64,
    fingerprint: String,
}

fn display_value(x: Option<f64>, unit: &str) -> String {
    x.map(|v| format!("{:.5} {unit}", v.to_degrees()))
        .unwrap_or_else(|| "not measured".into())
}
fn parse_degrees(text: &str, max: Option<f64>) -> Result<f64, String> {
    let v = text
        .trim()
        .parse::<f64>()
        .map_err(|_| "Enter an explicit finite numeric value in degrees".to_string())?;
    if !v.is_finite() || v < 0. || max.is_some_and(|cap| v > cap) {
        return Err("Value outside permitted range".into());
    }
    let radians = v.to_radians();
    if !radians.is_finite() {
        return Err("Value cannot be represented in radians".into());
    }
    Ok(radians)
}

impl MotionReview {
    fn current(&self, s: &State) -> bool {
        !s.pending
            && !s.listing_active
            && s.dialog_open
            && s.job == self.job
            && s.revision == self.revision
            && s.owner
                .as_ref()
                .is_some_and(|o| o.trusted.rig.fingerprint == self.fingerprint)
    }
    fn update_summary(&self) {
        let draft = self.draft.borrow();
        let mut lines = Vec::new();
        for row in draft.values() {
            let name = self
                .targets
                .iter()
                .find(|(id, _)| id == &row.bone_id)
                .map_or(row.bone_id.as_str(), |(_, name)| name.as_str());
            let angle = row
                .limits
                .max_excursion_rad
                .map(|v| format!("{:.3}°", v.to_degrees()))
                .unwrap_or("off".into());
            let speed = row
                .limits
                .max_speed_rad_per_second
                .map(|v| format!("{:.3}°/s", v.to_degrees()))
                .unwrap_or("off".into());
            lines.push(format!("{name}: angle {angle}, speed {speed}"));
        }
        self.summary.set_text(&if lines.is_empty() {
            "No limits selected · existing animation behavior".into()
        } else {
            format!("Draft · {} joints\n{}", lines.len(), lines.join("\n"))
        });
    }
    fn set_dirty(&self, dirty: bool) {
        self.dirty.set(dirty);
        self.stage.set_sensitive(dirty);
        self.discard.set_sensitive(dirty);
    }
    fn load_current(&self) {
        self.loading.set(true);
        let id = &self.targets[self.selected.get()].0;
        let draft = self.draft.borrow();
        let a = draft.get(id).and_then(|row| row.limits.max_excursion_rad);
        let s = draft
            .get(id)
            .and_then(|row| row.limits.max_speed_rad_per_second);
        self.angle_enable.set_active(a.is_some());
        self.speed_enable.set_active(s.is_some());
        self.angle
            .set_text(&a.map(|v| v.to_degrees().to_string()).unwrap_or_default());
        self.speed
            .set_text(&s.map(|v| v.to_degrees().to_string()).unwrap_or_default());
        self.angle.set_sensitive(a.is_some());
        self.speed.set_sensitive(s.is_some());
        self.loading.set(false);
        self.set_dirty(false);
    }
    fn form_changed(&self) {
        if self.loading.get() {
            return;
        }
        self.angle.set_sensitive(self.angle_enable.is_active());
        self.speed.set_sensitive(self.speed_enable.is_active());
        self.set_dirty(true);
    }
    fn stage_current(&self) -> Result<(), String> {
        if !self.dirty.get() {
            return Ok(());
        }
        let id = &self.targets[self.selected.get()].0;
        // Parse only explicitly enabled fields. A staged removal has neither
        // toggle enabled; observed zero is never silently selected.
        let existing = self.draft.borrow().get(id).map(|row| row.limits);
        let parse = |entry: &gtk::Entry, previous: Option<f64>, max: Option<f64>| {
            let text = entry.text();
            if let Some(old) = previous.filter(|v| v.to_degrees().to_string() == text.as_str()) {
                Ok(old)
            } else {
                parse_degrees(&text, max)
            }
        };
        let a = self
            .angle_enable
            .is_active()
            .then(|| {
                parse(
                    &self.angle,
                    existing.and_then(|l| l.max_excursion_rad),
                    Some(180.),
                )
            })
            .transpose()?;
        let s = self
            .speed_enable
            .is_active()
            .then(|| {
                parse(
                    &self.speed,
                    existing.and_then(|l| l.max_speed_rad_per_second),
                    None,
                )
            })
            .transpose()?;
        if a.is_none() && s.is_none() {
            self.draft.borrow_mut().remove(id);
        } else {
            self.draft.borrow_mut().insert(
                id.clone(),
                MotionLimitSelection {
                    bone_id: id.clone(),
                    limits: MotionLimits {
                        max_excursion_rad: a,
                        max_speed_rad_per_second: s,
                    },
                },
            );
        }
        self.set_dirty(false);
        self.update_summary();
        Ok(())
    }
    fn read_evidence(&self) {
        let id = &self.targets[self.selected.get()].0;
        let takes = self
            .take_checks
            .iter()
            .filter_map(|(i, c)| c.is_active().then_some(*i))
            .collect::<Vec<_>>();
        let s = self.authority.state.borrow();
        if !self.current(&s) {
            self.evidence
                .set_text("Target/mapping changed; reopen motion review.");
            return;
        }
        if takes.len() > 128 {
            self.evidence
                .set_text("Select no more than 128 original takes for one observation.");
            return;
        }
        let Some(owner) = s.owner.as_ref() else {
            return;
        };
        match owner.motion_evidence(&takes, std::slice::from_ref(id)) {
            Ok(rows) if !rows.is_empty() => {
                let e = &rows[0].authored;
                self.evidence.set_text(&format!(
                    "Observed authored rotation: {} / {} selected takes, {} missing channels.\nMax local excursion: {} · finite speed: {} ({} measured takes).\nSTEP jumps: {} takes; largest jump: {}. These are observations, not suggested locks or anatomy limits.",
                    e.measured_takes,e.selected_takes,e.missing_takes,
                    display_value(e.max_excursion_rad,"°"),
                    display_value(e.max_speed_rad_per_second,"°/s"),
                    e.speed_measured_takes,e.discontinuous_takes,
                    display_value(e.max_step_jump_rad,"°"),
                ));
            }
            Ok(_) => self.evidence.set_text("No authored evidence selected."),
            Err(e) => self.evidence.set_text(&e),
        }
    }
    fn finish(&self, message: &str) {
        if self.finished.replace(true) {
            return;
        }
        self.authority.state.borrow_mut().dialog_open = false;
        self.authority.status.set_text(message);
        (self.authority.refresh)();
    }
    fn apply(&self) -> Result<bool, String> {
        self.stage_current()?;
        let mut s = self.authority.state.borrow_mut();
        if !self.current(&s) {
            return Err("Mapping changed; cancel and reopen motion review".into());
        }
        s.dialog_open = false;
        let plan = self.draft.borrow().values().cloned().collect::<Vec<_>>();
        let outcome = s.replace_motion_limits(plan);
        if outcome.is_err() {
            s.dialog_open = true;
        }
        outcome
    }
}

pub(super) fn open_motion_review(authority: &RetargetAuthority, button: &gtk::Button) {
    if authority.busy() || authority.observations.interacting("Use Your Rigged Model") {
        return;
    }
    let snapshot = {
        let s = authority.state.borrow();
        if s.listing_active {
            return;
        }
        let Some(owner) = s.owner.as_ref() else {
            return;
        };
        let Ok(current) = owner.motion_limits() else {
            authority
                .status
                .set_text("Motion plan is stale; review mapping again.");
            return;
        };
        let targets = owner
            .trusted
            .bones
            .iter()
            .map(|b| (b.id.clone(), b.display_name.clone()))
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return;
        }
        let takes = owner
            .original_skeletal_takes
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t.name.clone(), t.refusal().map(str::to_owned)))
            .collect::<Vec<_>>();
        let draft = current
            .iter()
            .map(|r| (r.bone_id.clone(), r.clone()))
            .collect::<BTreeMap<_, _>>();
        (
            targets,
            takes,
            draft,
            s.job,
            s.revision,
            owner.trusted.rig.fingerprint.clone(),
        )
    };
    let (targets, takes, draft, job, revision, fingerprint) = snapshot;
    let dialog = gtk::Dialog::with_buttons(
        Some("Review motion limits"),
        button.root().and_downcast::<gtk::Window>().as_ref(),
        gtk::DialogFlags::MODAL,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Apply motion plan", gtk::ResponseType::Accept),
        ],
    );
    dialog.set_default_size(700, 620);
    let area = dialog.content_area();
    let guidance=label("Optional local motion caps; leave disabled for the normal retarget. Observed authored motion helps you judge each joint, including adapted anatomy. Staging and clearing here do not affect the rig until Apply; Cancel preserves the previous plan.","hint");
    guidance.set_wrap(true);
    area.append(&guidance);
    let names = targets
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<Vec<_>>();
    let target = gtk::DropDown::from_strings(&names);
    target.set_hexpand(true);
    area.append(&label("Target bone", "panel-header"));
    area.append(&target);

    let takes_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let mut take_checks = Vec::new();
    let mut selected_count = 0;
    for (i, name, refusal) in takes {
        let check = gtk::CheckButton::with_label(&name);
        if let Some(reason) = refusal {
            check.set_sensitive(false);
            check.set_tooltip_text(Some(&reason));
        } else {
            check.set_active(selected_count < 128);
            selected_count += 1;
            take_checks.push((i, check.clone()));
        }
        takes_box.append(&check);
    }
    if take_checks.is_empty() {
        takes_box.append(&label(
            "No available original skeletal takes; manual limits remain available.",
            "hint",
        ));
    }
    let take_scroll = gtk::ScrolledWindow::new();
    take_scroll.set_min_content_height(85);
    take_scroll.set_max_content_height(110);
    take_scroll.set_child(Some(&takes_box));
    area.append(&label("Original takes to observe", "panel-header"));
    area.append(&take_scroll);
    let read = gtk::Button::with_label("Read selected authored evidence");
    area.append(&read);
    let evidence = label("Select original takes and read evidence.", "hint");
    evidence.set_wrap(true);
    area.append(&evidence);

    let form = gtk::Grid::new();
    form.set_row_spacing(5);
    form.set_column_spacing(8);
    let angle_enable = gtk::CheckButton::with_label("Limit local excursion (degrees)");
    let angle = gtk::Entry::new();
    angle.set_placeholder_text(Some("0–180; explicit"));
    let speed_enable = gtk::CheckButton::with_label("Limit angular speed (degrees/second)");
    let speed = gtk::Entry::new();
    speed.set_placeholder_text(Some("Nonnegative; explicit"));
    form.attach(&angle_enable, 0, 0, 1, 1);
    form.attach(&angle, 1, 0, 1, 1);
    form.attach(&speed_enable, 0, 1, 1, 1);
    form.attach(&speed, 1, 1, 1, 1);
    area.append(&form);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let stage = gtk::Button::with_label("Stage selected joint");
    let discard = gtk::Button::with_label("Discard current edits");
    let clear = gtk::Button::with_label("Clear all draft limits");
    actions.append(&stage);
    actions.append(&discard);
    actions.append(&clear);
    area.append(&actions);
    let summary = label("", "hint");
    summary.set_wrap(true);
    let summary_scroll = gtk::ScrolledWindow::new();
    summary_scroll.set_vexpand(true);
    summary_scroll.set_min_content_height(80);
    summary_scroll.set_child(Some(&summary));
    area.append(&summary_scroll);
    let message = label("", "status-text");
    message.set_wrap(true);
    area.append(&message);
    let review = Rc::new(MotionReview {
        authority: authority.clone(),
        dialog: dialog.clone(),
        target: target.clone(),
        targets,
        take_checks,
        angle_enable,
        angle,
        speed_enable,
        speed,
        evidence,
        summary,
        message,
        stage,
        discard,
        selected: Cell::new(0),
        loading: Cell::new(false),
        dirty: Cell::new(false),
        finished: Cell::new(false),
        draft: RefCell::new(draft),
        job,
        revision,
        fingerprint,
    });
    authority.state.borrow_mut().dialog_open = true;
    review.load_current();
    review.update_summary();
    review.read_evidence();
    for check in [&review.angle_enable, &review.speed_enable] {
        let weak = Rc::downgrade(&review);
        check.connect_toggled(move |_| {
            if let Some(r) = weak.upgrade() {
                r.form_changed();
            }
        });
    }
    for entry in [&review.angle, &review.speed] {
        let weak = Rc::downgrade(&review);
        entry.connect_changed(move |_| {
            if let Some(r) = weak.upgrade() {
                r.form_changed();
            }
        });
    }
    for (_, check) in &review.take_checks {
        let weak = Rc::downgrade(&review);
        check.connect_toggled(move |_| {
            if let Some(r) = weak.upgrade() {
                r.evidence
                    .set_text("Take selection changed; read evidence again.");
            }
        });
    }
    let weak = Rc::downgrade(&review);
    read.connect_clicked(move |_| {
        if let Some(r) = weak.upgrade() {
            r.read_evidence();
        }
    });
    let weak = Rc::downgrade(&review);
    review.target.connect_selected_notify(move |drop| {
        if let Some(r) = weak.upgrade() {
            if r.loading.get() {
                return;
            }
            let i = drop.selected() as usize;
            if i >= r.targets.len() || i == r.selected.get() {
                return;
            }
            if r.dirty.get() {
                r.loading.set(true);
                drop.set_selected(r.selected.get() as u32);
                r.loading.set(false);
                r.message
                    .set_text("Stage or discard current joint edits before choosing another.");
                return;
            }
            r.selected.set(i);
            r.load_current();
            r.read_evidence();
            r.message.set_text("");
        }
    });
    let weak = Rc::downgrade(&review);
    review.stage.connect_clicked(move |_| {
        if let Some(r) = weak.upgrade() {
            match r.stage_current() {
                Ok(()) => r
                    .message
                    .set_text("Joint staged; Apply motion plan to commit."),
                Err(e) => r.message.set_text(&e),
            }
        }
    });
    let weak = Rc::downgrade(&review);
    review.discard.connect_clicked(move |_| {
        if let Some(r) = weak.upgrade() {
            r.load_current();
            r.message.set_text("Current joint edits discarded.");
        }
    });
    let weak = Rc::downgrade(&review);
    clear.connect_clicked(move |_| {
        if let Some(r) = weak.upgrade() {
            r.draft.borrow_mut().clear();
            r.load_current();
            r.update_summary();
            r.message.set_text(
                "All draft limits cleared; Apply to commit or Cancel to preserve existing limits.",
            );
        }
    });
    let keep = Rc::new(RefCell::new(Some(review.clone())));
    let response_keep = keep.clone();
    dialog.connect_response(move |d, response| {
        let review = response_keep.borrow().as_ref().cloned();
        let Some(r) = review else {
            return;
        };
        if response == gtk::ResponseType::Accept {
            match r.apply() {
                Ok(true) => r.finish(
                    "Motion plan applied; retargeted preview and export will use these caps.",
                ),
                Ok(false) => r.finish("Motion plan unchanged."),
                Err(e) => {
                    r.message.set_text(&e);
                    return;
                }
            }
        } else {
            r.finish("Motion review cancelled; previous plan unchanged.");
        }
        response_keep.borrow_mut().take();
        d.close();
    });
    dialog.connect_close_request(move |_| {
        if let Some(r) = keep.borrow_mut().take() {
            r.finish("Motion review cancelled; previous plan unchanged.");
        }
        glib::Propagation::Proceed
    });
    review.dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_wire_policy_validation_and_explicit_zero() {
        let token = "a".repeat(64);
        let parse = |rows: Value| {
            serde_json::from_value::<LimitsRequest>(
                json!({"expected_state_token":token,"selections":rows}),
            )
            .unwrap()
            .into_plan()
        };
        assert!(parse(json!([])).unwrap().is_empty());
        let row = json!({"bone_id":"target:bone:003","max_excursion_rad":0.0});
        assert_eq!(
            parse(json!([row.clone()])).unwrap()[0]
                .limits
                .max_excursion_rad,
            Some(0.)
        );
        assert!(parse(json!([row.clone(), row])).is_err());
        assert!(parse(json!([{"bone_id":"x"}])).is_err());
        assert!(parse(json!([{"bone_id":"x","max_excursion_rad":4.0}])).is_err());
        assert!(parse(json!([{"bone_id":"x","max_speed_rad_per_second":-1.0}])).is_err());
        assert!(serde_json::from_value::<LimitsRequest>(
            json!({"expected_state_token":token,"selections":[{"bone_id":"x","unknown":1}]})
        )
        .is_err());
    }
    #[test]
    fn manual_degree_limits_are_explicit_and_bounded() {
        assert_eq!(
            parse_degrees("180", Some(180.)).unwrap(),
            std::f64::consts::PI
        );
        assert!(parse_degrees("", Some(180.)).is_err());
        assert!(parse_degrees("NaN", None).is_err());
        assert!(parse_degrees("181", Some(180.)).is_err());
        assert!(parse_degrees("-1", None).is_err());
        assert_eq!(parse_degrees("0", None).unwrap(), 0.);
    }
}
