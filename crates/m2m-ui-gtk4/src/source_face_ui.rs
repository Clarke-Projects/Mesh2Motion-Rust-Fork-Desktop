//! Explicit, temporary source-face diagnostic. No topology or model mutation.
use super::{MappingPanel, State};
use crate::{
    app_state::{Observations, PageObservation},
    chain_coverage_native as coverage,
    source_face_native::{self as face, FaceDraft, ScopedRegion, StaticPicker},
    viewport::{EditorFrameSource, EditorFrameView},
};
use gtk::prelude::*;
use m2m_retarget_map::{chain_coverage::Options, source_face_region::GrowthPolicy};
use std::{cell::RefCell, rc::Rc};
const PAGE: &str = "Use Your Rigged Model";
struct Draft {
    region: ScopedRegion,
    faces: FaceDraft,
    path: Vec<String>,
    support: Vec<String>,
}
struct Session {
    job: u64,
    revision: u64,
    picker: StaticPicker,
    bones: Vec<m2m_document::AnimationBone>,
    draft: Option<Draft>,
    last_pick: Option<(face::SourceTriangle, u64)>,
    receipt: Rc<RefCell<Option<serde_json::Value>>>,
}
impl Session {
    fn publish(&self, action: &str, refusal: Option<&str>, report: Option<serde_json::Value>) {
        let draft=self.draft.as_ref().map(|d| serde_json::json!({"mesh_node":d.faces.scope().mesh_node,"primitive":d.faces.scope().primitive,"face_count":d.faces.triangle_ordinals().len(),"triangle_ordinals":d.faces.triangle_ordinals(),"path":d.path,"support_bones":d.support}));
        let pick=self.last_pick.map(|(hit,serial)|serde_json::json!({"mesh_node":hit.scope.mesh_node,"primitive":hit.scope.primitive,"triangle":hit.triangle,"accepted_frame_serial":serial}));
        *self.receipt.borrow_mut() = Some(
            serde_json::json!({"job":self.job,"revision":self.revision,"active":true,"read_only":true,"applied":false,"action":action,"refusal":refusal,"source_sha256":self.picker.face_map().source_sha256(),"rig_fingerprint":self.picker.face_map().rig_fingerprint(),"draft":draft,"last_pick":pick,"confirmed_report":report}),
        );
    }
}
fn idle(s: &State) -> bool {
    !s.pending
        && !s.listing_active
        && !s.playing
        && !s.original_active()
        && s.doc.is_none()
        && s.current.is_none()
        && s.owner
            .as_ref()
            .is_some_and(|o| s.prepared.as_ref() == Some(&o.prepared))
}
fn frame(
    s: &State,
    p: &gtk::Picture,
    obs: &Observations,
) -> Option<(PageObservation, EditorFrameView)> {
    if !idle(s) || obs.interacting(PAGE) {
        return None;
    }
    let scale = p.scale_factor().max(1);
    let expected = EditorFrameView {
        generation: s.generation,
        time: s.time as f32,
        dimensions: [
            (p.width() * scale).max(16) as u32,
            (p.height() * scale).max(16) as u32,
        ],
        yaw: s.yaw,
        pitch: s.pitch,
        zoom: s.zoom,
        pan: s.pan,
        camera_anchor: None,
        orthographic: s.orthographic,
        bones: s.bones,
    };
    let accepted = obs.editor_frame(PAGE, EditorFrameSource::StaticPrepared, expected)?;
    (!accepted.render.grid && !accepted.render.wire && !accepted.render.bones)
        .then_some((accepted, expected))
}
fn current(s: &State, session: &Session) -> bool {
    idle(s) && s.dialog_open && s.job == session.job && s.revision == session.revision
}
fn set_message(label: &gtk::Label, text: &str) {
    label.set_text(text);
}
fn spin(
    panel: &gtk::Box,
    label: &str,
    min: f64,
    max: f64,
    step: f64,
    value: f64,
) -> gtk::SpinButton {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let l = gtk::Label::new(Some(label));
    l.set_hexpand(true);
    l.set_xalign(0.);
    let n = gtk::SpinButton::with_range(min, max, step);
    n.set_value(value);
    row.append(&l);
    row.append(&n);
    panel.append(&row);
    n
}
fn valid_path(
    bones: &[m2m_document::AnimationBone],
    a: u32,
    b: u32,
) -> Result<Vec<String>, String> {
    let start = bones
        .get(a as usize)
        .ok_or("Select actual starting joint")?;
    let end = bones.get(b as usize).ok_or("Select actual end joint")?;
    crate::chain_coverage_ui::path_between(bones, &start.id, &end.id)
}
fn policy(
    min: &gtk::SpinButton,
    delta: &gtk::SpinButton,
    normal: &gtk::SpinButton,
) -> GrowthPolicy {
    GrowthPolicy {
        same_material: true,
        min_membership: Some(min.value()),
        max_membership_delta: Some(delta.value()),
        max_normal_angle_degrees: Some(normal.value()),
        max_faces: 1024,
    }
}
fn describe(d: &Draft) -> String {
    let scope = d.faces.scope();
    format!("Draft: mesh node {} / primitive {} · {} connected source faces. Amber x-ray outlines are NOT depth-tested. Review before confirming.",scope.mesh_node,scope.primitive,d.faces.triangle_ordinals().len())
}
// Explicit opening: wait for the real child allocation and scroll bounds.
// Weak refs and a finite retry budget do not keep a closed workspace alive.
fn reveal_region(
    panel: &gtk::Box,
    rail: &gtk::Box,
    scroll: &gtk::ScrolledWindow,
    first: &gtk::DropDown,
) {
    let (panel, rail, scroll, first) = (
        panel.downgrade(),
        rail.downgrade(),
        scroll.downgrade(),
        first.downgrade(),
    );
    let mut retries = 0;
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(25), move || {
        let (Some(panel), Some(rail), Some(scroll), Some(first)) = (
            panel.upgrade(),
            rail.upgrade(),
            scroll.upgrade(),
            first.upgrade(),
        ) else {
            return gtk::glib::ControlFlow::Break;
        };
        if !panel.is_visible() || !scroll.is_mapped() {
            return gtk::glib::ControlFlow::Break;
        }
        retries += 1;
        let adjustment = scroll.vadjustment();
        if let Some(bounds) = panel.compute_bounds(&rail) {
            let y = f64::from(bounds.y());
            let height = f64::from(bounds.height());
            if height > 0. && adjustment.page_size() > 0. && adjustment.upper() + 1. >= y + height {
                let lower = adjustment.lower();
                let upper = (adjustment.upper() - adjustment.page_size()).max(lower);
                adjustment.set_value((y - 4.).clamp(lower, upper));
                first.grab_focus();
                return gtk::glib::ControlFlow::Break;
            }
        }
        if retries >= 20 {
            first.grab_focus();
            gtk::glib::ControlFlow::Break
        } else {
            gtk::glib::ControlFlow::Continue
        }
    });
}
pub(super) fn attach(
    stage: &gtk::Box,
    diagnostic_rail: (&gtk::Button, &gtk::Box, &gtk::ScrolledWindow),
    picture: &gtk::Picture,
    overlay: &gtk::Overlay,
    orbit: &gtk::GestureDrag,
    mapping: &Rc<MappingPanel>,
    observations: Observations,
) -> gtk::DrawingArea {
    let (after, rail, scroller) = diagnostic_rail;
    let open = gtk::Button::with_label("Select connected source region…");
    open.add_css_class("tool-btn");
    stage.insert_child_after(&open, Some(after));
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 4);
    panel.set_visible(false);
    stage.insert_child_after(&panel, Some(&open));
    let instructions=gtk::Label::new(Some("Turn off Grid, Bones and Wire. Right-drag orbits; left-click picks an exact unambiguous source face. Choose a contiguous joint path first. Click an adjoining face to add or a selected non-seed face to remove. No changes are applied."));
    instructions.set_wrap(true);
    instructions.set_xalign(0.);
    panel.append(&instructions);
    let starts = gtk::DropDown::from_strings(&[]);
    let ends = gtk::DropDown::from_strings(&[]);
    let a = gtk::Label::new(Some("Chain start"));
    a.set_xalign(0.);
    panel.append(&a);
    panel.append(&starts);
    let a = gtk::Label::new(Some("Chain end (descendant)"));
    a.set_xalign(0.);
    panel.append(&a);
    panel.append(&ends);
    let exclude = gtk::CheckButton::with_label("Exclude start joint from support weights");
    exclude.set_active(true);
    panel.append(&exclude);
    let minimum = spin(&panel, "Minimum support fraction", 0., 1., 0.05, 0.10);
    let delta = spin(&panel, "Maximum membership change", 0., 1., 0.05, 0.30);
    let normal = spin(&panel, "Maximum normal angle (°)", 0., 180., 5., 45.);
    let rings = spin(&panel, "Grow/shrink rings", 1., 8., 1., 1.);
    let spacing = spin(
        &panel,
        "Maximum segment length (m)",
        0.001,
        100.,
        0.01,
        0.10,
    );
    let corridor = spin(
        &panel,
        "Distal corridor radius (m)",
        0.001,
        100.,
        0.01,
        0.20,
    );
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let grow = gtk::Button::with_label("Grow");
    let shrink = gtk::Button::with_label("Shrink");
    let reset = gtk::Button::with_label("Reset draft");
    row.append(&grow);
    row.append(&shrink);
    row.append(&reset);
    panel.append(&row);
    let confirm = gtk::Button::with_label("Confirm draft for diagnostic (no Apply)");
    panel.append(&confirm);
    let close = gtk::Button::with_label("Close region review");
    panel.append(&close);
    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.set_xalign(0.);
    panel.append(&status);
    let outline = gtk::DrawingArea::new();
    outline.set_can_target(false);
    outline.set_hexpand(true);
    outline.set_vexpand(true);
    overlay.add_overlay(&outline);
    let session = Rc::new(RefCell::new(None::<Session>));
    let state = mapping.state.clone();
    let (ss, pane, panel2, starts2, ends2, ex, orb, st) = (
        session.clone(),
        mapping.clone(),
        panel.clone(),
        starts.clone(),
        ends.clone(),
        exclude.clone(),
        orbit.clone(),
        status.clone(),
    );
    let rail = rail.clone();
    let scroller = scroller.clone();
    open.connect_clicked(move |b| {
        if !pane.ready() || !idle(&pane.state.borrow()) {
            set_message(&pane.status, "Load an idle target in mapping stage first.");
            return;
        }
        let s = pane.state.borrow();
        let owner = s.owner.as_ref().unwrap();
        let picker = match StaticPicker::prepare(owner) {
            Ok(p) => p,
            Err(e) => {
                set_message(&pane.status, &e);
                return;
            }
        };
        let bones = owner.trusted.bones.clone();
        let names = bones
            .iter()
            .map(|b| b.display_name.as_str())
            .collect::<Vec<_>>();
        let model = gtk::StringList::new(&names);
        starts2.set_model(Some(&model));
        ends2.set_model(Some(&model));
        starts2.set_selected(gtk::INVALID_LIST_POSITION);
        ends2.set_selected(gtk::INVALID_LIST_POSITION);
        starts2.set_sensitive(true);
        ends2.set_sensitive(true);
        ex.set_sensitive(true);
        *ss.borrow_mut() = Some(Session {
            job: s.job,
            revision: s.revision,
            picker,
            bones,
            draft: None,
            last_pick: None,
            receipt: s.region_review.clone(),
        });
        ss.borrow().as_ref().unwrap().publish("opened", None, None);
        drop(s);
        pane.state.borrow_mut().dialog_open = true;
        orb.set_button(3);
        panel2.set_visible(true);
        b.set_sensitive(false);
        reveal_region(&panel2, &rail, &scroller, &starts2);
        set_message(
            &st,
            "Choose the joint path, then click the visible intended surface.",
        );
    });
    let activate = gtk::GestureClick::new();
    activate.set_button(1);
    let (ss, s, p, ob, starts2, ends2, ex, mi, de, no, st, draw) = (
        session.clone(),
        state.clone(),
        picture.clone(),
        observations.clone(),
        starts.clone(),
        ends.clone(),
        exclude.clone(),
        minimum.clone(),
        delta.clone(),
        normal.clone(),
        status.clone(),
        outline.clone(),
    );
    activate.connect_pressed(move |_, n, x, y| {
        if n != 1 {
            return;
        }
        let mut lock = ss.borrow_mut();
        let Some(se) = lock.as_mut() else {
            return;
        };
        let s = s.borrow();
        if !current(&s, se) {
            set_message(
                &st,
                "Mapping state changed; close and reopen region review.",
            );
            return;
        }
        let result = (|| -> Result<(face::SourceTriangle, u64), String> {
            let (f, e) = frame(&s, &p, &ob)
                .ok_or("Wait for a current accepted static frame with Grid/Bones/Wire off.")?;
            let serial = f
                .render
                .editor_frame
                .ok_or("No accepted editor frame")?
                .serial;
            let owner = s.owner.as_ref().ok_or("No owner")?;
            let (hit, _) = se
                .picker
                .candidate(
                    owner,
                    &f,
                    e,
                    serial,
                    [x / f64::from(p.width()), y / f64::from(p.height())],
                )?
                .ok_or("No unique visible source face at that point (edge/tie/miss refused).")?;
            if let Some(d) = se.draft.as_mut() {
                let next = if d.faces.scope() == hit.scope
                    && d.faces.triangle_ordinals().contains(&hit.triangle)
                {
                    d.region.remove_face(&d.faces, hit)?
                } else {
                    d.region.add_face(&d.faces, hit, policy(&mi, &de, &no))?
                };
                d.faces = next;
            } else {
                let path = valid_path(&se.bones, starts2.selected(), ends2.selected())?;
                let support = if ex.is_active() {
                    path[1..].to_vec()
                } else {
                    path.clone()
                };
                let region = face::region_mesh(owner, se.picker.face_map(), hit.scope, &support)?;
                let faces = region.seed(hit)?;
                se.draft = Some(Draft {
                    region,
                    faces,
                    path,
                    support,
                });
                starts2.set_sensitive(false);
                ends2.set_sensitive(false);
                ex.set_sensitive(false);
            }
            Ok((hit, serial))
        })();
        match result {
            Ok((hit, serial)) => {
                se.last_pick = Some((hit, serial));
                se.publish("picked", None, None);
                set_message(
                    &st,
                    &format!(
                        "Clicked triangle {}. {}",
                        hit.triangle,
                        describe(se.draft.as_ref().unwrap())
                    ),
                );
            }
            Err(e) => {
                se.publish("pick_refused", Some(&e), None);
                set_message(&st, &e);
            }
        };
        draw.queue_draw();
    });
    picture.add_controller(activate);
    for (button, is_grow) in [(grow, true), (shrink, false)] {
        let (ss, s, mi, de, no, ri, st, draw) = (
            session.clone(),
            state.clone(),
            minimum.clone(),
            delta.clone(),
            normal.clone(),
            rings.clone(),
            status.clone(),
            outline.clone(),
        );
        button.connect_clicked(move |_| {
            let mut lock = ss.borrow_mut();
            let Some(se) = lock.as_mut() else {
                return;
            };
            if !current(&s.borrow(), se) {
                set_message(&st, "Stale region review");
                return;
            }
            let Some(d) = se.draft.as_mut() else {
                set_message(&st, "Pick a seed face first.");
                return;
            };
            let n = ri.value_as_int() as usize;
            let result = if is_grow {
                d.region.grow(&d.faces, policy(&mi, &de, &no), n)
            } else {
                d.region.shrink(&d.faces, n)
            };
            let action = if is_grow { "grown" } else { "shrunk" };
            match result {
                Ok(update) => {
                    d.faces = update.draft;
                    set_message(
                        &st,
                        &format!(
                            "{} Added {}, removed {}.",
                            describe(d),
                            update.added.len(),
                            update.removed.len()
                        ),
                    );
                }
                Err(e) => {
                    set_message(&st, &e);
                    se.publish("growth_refused", Some(&e), None);
                    draw.queue_draw();
                    return;
                }
            };
            se.publish(action, None, None);
            draw.queue_draw();
        });
    }
    let (ss, st, draw, starts2, ends2, ex) = (
        session.clone(),
        status.clone(),
        outline.clone(),
        starts.clone(),
        ends.clone(),
        exclude.clone(),
    );
    reset.connect_clicked(move |_| {
        if let Some(se) = ss.borrow_mut().as_mut() {
            se.draft = None;
            se.last_pick = None;
            se.publish("reset", None, None);
        }
        starts2.set_sensitive(true);
        ends2.set_sensitive(true);
        ex.set_sensitive(true);
        set_message(&st, "Draft reset. Pick a fresh source face.");
        draw.queue_draw();
    });
    let (ss, s, p, ob, st) = (
        session.clone(),
        state.clone(),
        picture.clone(),
        observations.clone(),
        status.clone(),
    );
    confirm.connect_clicked(move |_| {
        let lock=ss.borrow();let Some(se)=lock.as_ref() else{return;};let s=s.borrow();
        let result=(||->Result<(String,serde_json::Value),String>{
            if !current(&s,se){return Err("Confirm only on a current static frame".into());}
            let (f,_)=frame(&s,&p,&ob).ok_or("Confirm only on a current accepted frame with overlays off")?;
            let serial=f.render.editor_frame.ok_or("Missing accepted frame")?.serial;
            let d=se.draft.as_ref().ok_or("No connected face draft")?;let owner=s.owner.as_ref().ok_or("No owner")?;
            let verified=face::region_mesh(owner,se.picker.face_map(),d.faces.scope(),&d.support)?;let faces=verified.draft_faces(&d.faces)?;
            let request=coverage::Request{mesh_node:d.faces.scope().mesh_node,path:d.path.clone(),support_bones:d.support.clone(),region:coverage::Region::ConfirmedFaces(faces),options:Options{max_segment_length:spacing.value(),distal_corridor_radius:corridor.value(),min_tip_extension:0.025,min_tail_mass_fraction:0.1,max_off_axis_fraction:0.2,tip_quantile:0.95,max_forward_gap:0.05,max_new_joints:30}};
            let r=crate::chain_coverage_ui::diagnose(owner,&request)?;
            let mut report=crate::chain_coverage_ui::report_value(&r,"");report.as_object_mut().unwrap().remove("state_token");report["accepted_frame_serial"]=serde_json::json!(serial);
            Ok((format!("CONFIRMED SOURCE REGION (diagnostic only): {} faces; tail {:?}; extent {:?} m; {} review proposals. No topology, mesh or weights changed. Thresholds: min extension .025 m, tail mass .1, off-axis .2, quantile .95, gap .05 m, budget 30.",r.source_face_count,r.tail.status,r.tail.robust_forward_extent,r.placements.len()),report))
        })();match result{Ok((t,r))=>{se.publish("confirmed",None,Some(r));set_message(&st,&t);},Err(e)=>{se.publish("confirm_refused",Some(&e),None);set_message(&st,&e);}}
    });
    let (ss, s, orb, draw, panel2, open2) = (
        session.clone(),
        state.clone(),
        orbit.clone(),
        outline.clone(),
        panel.clone(),
        open.clone(),
    );
    close.connect_clicked(move |_| {
        if let Some(se) = ss.borrow_mut().take() {
            *se.receipt.borrow_mut() = None;
            let mut s = s.borrow_mut();
            if s.job == se.job && s.revision == se.revision {
                s.dialog_open = false;
            }
        }
        orb.set_button(1);
        panel2.set_visible(false);
        open2.set_sensitive(true);
        open2.grab_focus();
        draw.queue_draw();
    });
    let (ss, s, p, ob) = (session, state, picture.clone(), observations);
    outline.set_draw_func(move |_, cr, w, h| {
        let lock = ss.borrow();
        let Some(se) = lock.as_ref() else {
            return;
        };
        let s = s.borrow();
        if !current(&s, se) {
            return;
        }
        let Some(d) = se.draft.as_ref() else {
            return;
        };
        let Some((f, e)) = frame(&s, &p, &ob) else {
            return;
        };
        let Some(owner) = s.owner.as_ref() else {
            return;
        };
        let Ok(lines) = se.picker.outline(owner, &f, e, &d.faces) else {
            return;
        };
        cr.set_source_rgba(1., 0.65, 0.12, 0.9);
        cr.set_line_width(1.1);
        for [a, b] in lines {
            cr.move_to(a[0] * f64::from(w), a[1] * f64::from(h));
            cr.line_to(b[0] * f64::from(w), b[1] * f64::from(h));
        }
        let _ = cr.stroke();
    });
    outline
}
