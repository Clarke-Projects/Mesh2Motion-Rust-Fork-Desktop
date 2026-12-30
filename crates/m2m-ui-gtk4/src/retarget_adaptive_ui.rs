//! Native policy UI and MCP boundary: exact current reviewed IDs, no
//! auto-assigned anatomy/parity and no silent fallback after a stale edit.
use super::{label, RetargetAuthority, State};
use crate::retarget::{
    AdaptiveChainSelection, AdaptiveScope, ConfirmedAnatomicalFrame, NativeRetarget, RetargetBake,
};
use gtk::prelude::*;
use m2m_document::adaptive_chain_wire as wire;
use m2m_retarget_map::{
    adaptive_delta::{FrameEvidence, Parity},
    functional_chains::{Boundary, Role},
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

fn role_from(r: wire::Role) -> Role {
    match r {
        wire::Role::UpperLeft => Role::UpperA,
        wire::Role::UpperRight => Role::UpperB,
        wire::Role::LowerLeft => Role::LowerA,
        wire::Role::LowerRight => Role::LowerB,
        wire::Role::Trunk => Role::Trunk,
        wire::Role::UpperAxial => Role::UpperAxial,
    }
}
fn role_to(r: Role) -> wire::Role {
    match r {
        Role::UpperA => wire::Role::UpperLeft,
        Role::UpperB => wire::Role::UpperRight,
        Role::LowerA => wire::Role::LowerLeft,
        Role::LowerB => wire::Role::LowerRight,
        Role::Trunk => wire::Role::Trunk,
        Role::UpperAxial => wire::Role::UpperAxial,
    }
}
fn scope_from(s: wire::Scope) -> AdaptiveScope {
    match s {
        wire::Scope::SelectedChainsOnly => AdaptiveScope::SelectedChainsOnly,
        wire::Scope::SelectedChainOverrideExistingMappedMotion => {
            AdaptiveScope::SelectedChainOverrideExistingMappedMotion
        }
    }
}
fn scope_to(s: AdaptiveScope) -> wire::Scope {
    match s {
        AdaptiveScope::SelectedChainsOnly => wire::Scope::SelectedChainsOnly,
        AdaptiveScope::SelectedChainOverrideExistingMappedMotion => {
            wire::Scope::SelectedChainOverrideExistingMappedMotion
        }
    }
}
fn axes_from(a: wire::Axes) -> FrameEvidence {
    FrameEvidence {
        side: a.side,
        up: a.up,
        forward: a.forward,
    }
}
fn axes_to(a: FrameEvidence) -> wire::Axes {
    wire::Axes {
        side: a.side,
        up: a.up,
        forward: a.forward,
    }
}
fn frame_from(f: wire::Frame) -> ConfirmedAnatomicalFrame {
    ConfirmedAnatomicalFrame {
        source: axes_from(f.source),
        target: axes_from(f.target),
        expected_parity: match f.expected_parity {
            wire::Parity::Proper => Parity::Proper,
            wire::Parity::Reflected => Parity::Reflected,
        },
        independently_confirmed: f.independently_confirmed,
    }
}
fn frame_to(f: ConfirmedAnatomicalFrame) -> wire::Frame {
    wire::Frame {
        source: axes_to(f.source),
        target: axes_to(f.target),
        expected_parity: match f.expected_parity {
            Parity::Proper => wire::Parity::Proper,
            Parity::Reflected => wire::Parity::Reflected,
        },
        independently_confirmed: f.independently_confirmed,
    }
}
fn selection_from(s: wire::Selection) -> AdaptiveChainSelection {
    AdaptiveChainSelection {
        role: role_from(s.role),
        source_ids: s.source_ids,
        target_ids: s.target_ids,
    }
}
fn selection_to(s: &AdaptiveChainSelection) -> wire::Selection {
    wire::Selection {
        role: role_to(s.role),
        source_ids: s.source_ids.clone(),
        target_ids: s.target_ids.clone(),
    }
}
fn scope_label(s: AdaptiveScope) -> &'static str {
    match s {
        AdaptiveScope::SelectedChainsOnly => "Selected chains only (all other locals held at bind)",
        AdaptiveScope::SelectedChainOverrideExistingMappedMotion => {
            "Selected override + existing legacy mapped motion (other locals preserved)"
        }
    }
}

/// Exact plan identity goes into state token; stale state is distinct from
/// default, and the explicit confirmation is never reconstructed from a candidate.
pub(super) fn plan_value(owner: &NativeRetarget) -> Value {
    match owner.adaptive_chains() {
        Ok(None) => json!({"status":"legacy_default"}),
        Ok(Some((selections, scope, frame))) => {
            json!({"status":"confirmed","scope":scope_to(scope),"selections":selections.iter().map(selection_to).collect::<Vec<_>>(),"frame":frame_to(frame)})
        }
        Err(e) => json!({"status":"stale_refusal","refusal":e}),
    }
}
pub(super) fn state_value(owner: &NativeRetarget) -> Value {
    let mut value = plan_value(owner);
    if value["status"] != "confirmed" {
        return value;
    }
    let result = (|| -> Result<(), String> {
        let driven = owner.adaptive_driven_joints()?;
        let legacy = owner.adaptive_legacy_locals()?;
        let ids = driven
            .iter()
            .map(|d| d.target_id.as_str())
            .collect::<BTreeSet<_>>();
        let mut selected_parent = std::collections::BTreeMap::<&str, Option<&str>>::new();
        for b in &owner.trusted.bones {
            let parent = b.parent_id.as_deref().and_then(|p| {
                if ids.contains(p) {
                    Some(p)
                } else {
                    selected_parent.get(p).copied().flatten()
                }
            });
            selected_parent.insert(b.id.as_str(), parent);
        }
        value["planned_drives"]=json!(driven.iter().map(|d|json!({"role":role_to(d.role),"target_id":d.target_id,"source_first_id":d.source_first_id,"source_last_id":d.source_last_id,"arc_fraction":d.arc_fraction})).collect::<Vec<_>>());
        value["planned_legacy_locals"]=json!(legacy.iter().map(|r|json!({"target_id":r.target_id,"mapped":r.mapped,"legacy_rotation_scheduled":r.legacy_rotation_scheduled,"legacy_translation_scheduled":r.legacy_translation_scheduled,"selected_ancestor":r.selected_ancestor})).collect::<Vec<_>>());
        value["mapped_rest_holds"] = json!(owner.adaptive_mapped_rest_holds()?);
        value["unselected_locals"]=json!(owner.trusted.bones.iter().filter(|b|!ids.contains(b.id.as_str())).map(|b|{
            let l=legacy.iter().find(|r|r.target_id==b.id);
            json!({"target_id":b.id,"display_name":b.display_name,"mode":if l.is_some(){"legacy_local_preserved"}else{"bind_local_hold"},"selected_ancestor":selected_parent.get(b.id.as_str()).copied().flatten()})
        }).collect::<Vec<_>>());
        value["note"]=json!("Planned only, not a measured bake. Selected ancestors can change world motion of unselected locals. Green mapping is not proof of motion. Whole-body anatomical correctness is not established.");
        Ok(())
    })();
    if let Err(e) = result {
        value["readout_refusal"] = json!(e)
    }
    value
}
pub(super) fn bake_value(doc: &RetargetBake) -> Value {
    json!({
        "actual_driven":doc.adaptive_driven_joints().iter().map(|d|json!({"role":role_to(d.role),"target_id":d.target_id,"source_first_id":d.source_first_id,"source_last_id":d.source_last_id,"arc_fraction":d.arc_fraction})).collect::<Vec<_>>(),
        "actual_legacy_locals":doc.adaptive_legacy_locals().iter().map(|r|json!({"target_id":r.target_id,"mapped":r.mapped,"legacy_rotation_scheduled":r.legacy_rotation_scheduled,"legacy_translation_scheduled":r.legacy_translation_scheduled,"selected_ancestor":r.selected_ancestor})).collect::<Vec<_>>(),
        "note":"Actual shared baked channel receipt; not measured visual quality."
    })
}
impl State {
    pub(super) fn replace_adaptive_policy(
        &mut self,
        request: wire::Request,
    ) -> Result<bool, String> {
        if self.pending || self.dialog_open || self.listing_active {
            return Err("Return to mapping and finish current input first".into());
        }
        if !request.valid() {
            return Err("Exact distinct reviewed paths, explicit scope and independently confirmed frame required".into());
        }
        let owner = self.owner.as_mut().ok_or("Actual target is required")?;
        let scope = scope_from(request.scope);
        let frame = request.frame.map(frame_from);
        let mut selections = request
            .selections
            .into_iter()
            .map(selection_from)
            .collect::<Vec<_>>();
        selections.sort_by_key(|s| s.role);
        if !selections.is_empty() {
            let ids = selections
                .iter()
                .flat_map(|s| s.target_ids.iter().map(String::as_str))
                .collect::<BTreeSet<_>>();
            if owner
                .motion_limits()?
                .iter()
                .any(|r| !ids.contains(r.bone_id.as_str()))
            {
                return Err("Existing motion limits include nonselected joints; review those limits first or select compatible chains. Prior policy unchanged.".into());
            }
        }
        if let Ok(existing) = owner.adaptive_chains() {
            if selections.is_empty() && existing.is_none() {
                return Ok(false);
            }
            if let Some((old, old_scope, old_frame)) = existing {
                let mut old = old.to_vec();
                old.sort_by_key(|s| s.role);
                if old == selections && old_scope == scope && Some(old_frame) == frame {
                    return Ok(false);
                }
            }
        }
        owner.set_adaptive_chains(selections, scope, frame)?;
        self.reset_bake();
        Ok(true)
    }
}
fn parse_axis(s: &str) -> Result<[f64; 3], String> {
    let values = s
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|v| !v.is_empty())
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "Axis must be three finite numeric world components")?;
    let a: [f64; 3] = values
        .try_into()
        .map_err(|_| "Axis must have exactly three world components")?;
    if a.iter().any(|v| !v.is_finite()) || a.iter().all(|v| *v == 0.) {
        return Err("Axis must be finite and nonzero".into());
    }
    Ok(a)
}
fn axis_text(a: [f64; 3]) -> String {
    format!("{:.9} {:.9} {:.9}", a[0], a[1], a[2])
}
pub(super) fn open_adaptive_review(authority: &RetargetAuthority, button: &gtk::Button) {
    if authority.busy() || authority.observations.interacting("Use Your Rigged Model") {
        return;
    }
    let token = authority.value(None)["state_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let snapshot = {
        let s = authority.state.borrow();
        if s.listing_active {
            return;
        }
        let Some(owner) = s.owner.as_ref() else {
            return;
        };
        let current = owner
            .adaptive_chains()
            .ok()
            .flatten()
            .map(|(p, s, f)| (p.to_vec(), s, f));
        let current_text = match owner.adaptive_chains() {
            Ok(None) => "Current: legacy default".to_owned(),
            Ok(Some((paths, scope, _))) => format!(
                "Current: {} · {} reviewed paths.",
                scope_label(scope),
                paths.len()
            ),
            Err(e) => format!(
                "Current: stale adaptive policy, baking refused until explicit clear/review. {e}"
            ),
        };
        let review = owner.functional_chain_review();
        let mut paths = Vec::new();
        let mut candidate =
            "No unambiguous anatomical frame candidate. Supply independent observations."
                .to_owned();
        if let Ok(r) = review {
            for p in r.proposals {
                let selection = AdaptiveChainSelection {
                    role: p.role,
                    source_ids: p
                        .source
                        .joints
                        .iter()
                        .map(|&i| owner.source_bones[i].id.clone())
                        .collect(),
                    target_ids: p
                        .target
                        .joints
                        .iter()
                        .map(|&i| owner.trusted.bones[i].id.clone())
                        .collect(),
                };
                let compatible = p.source.boundary != Boundary::TopologyConflict
                    && p.target.boundary != Boundary::TopologyConflict;
                let desc = format!(
                    "{} · {} → {} joints\nSource: {}\nTarget: {}{}",
                    super::functional_role(p.role).1,
                    p.source.joints.len(),
                    p.target.joints.len(),
                    p.source
                        .joints
                        .iter()
                        .map(|&i| owner.source_bones[i].display_name.as_str())
                        .collect::<Vec<_>>()
                        .join(" → "),
                    p.target
                        .joints
                        .iter()
                        .map(|&i| owner.trusted.bones[i].display_name.as_str())
                        .collect::<Vec<_>>()
                        .join(" → "),
                    if compatible {
                        ""
                    } else {
                        "\nTopology conflict — unavailable for directed motion."
                    }
                );
                paths.push((selection, compatible, desc));
            }
            if let Some(f) = r.frame_candidate {
                candidate=format!("Unconfirmed geometric candidate (not prefilled): {:?}\nSource side {} | up {} | forward {}\nTarget side {} | up {} | forward {}\nInspect both actual anatomical frames independently.",f.parity,axis_text(f.source.side),axis_text(f.source.up),axis_text(f.source.forward),axis_text(f.target.side),axis_text(f.target.up),axis_text(f.target.forward));
            }
            if !r.refusals.is_empty() {
                candidate.push_str(&format!("\nRole refusals: {:?}", r.refusals));
            }
        } else if let Err(e) = review {
            candidate = e;
        }
        (current, current_text, paths, candidate, s.job, s.revision)
    };
    let (current, current_text, paths, candidate, job, revision) = snapshot;
    let dialog = gtk::Dialog::with_buttons(
        Some("Review adaptive functional motion"),
        button.root().and_downcast::<gtk::Window>().as_ref(),
        gtk::DialogFlags::MODAL,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Clear adaptive policy", gtk::ResponseType::Other(1)),
            ("Apply reviewed policy", gtk::ResponseType::Accept),
        ],
    );
    dialog.set_default_size(800, 680);
    let area = dialog.content_area();
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 7);
    scroll.set_child(Some(&content));
    area.append(&scroll);
    let guidance=label("Opt-in only. Select exact functional paths and explicitly confirm independently observed source/target directed world axes. Selected-only keeps all other local joints at bind. Override preserves existing qualified legacy nonselected motion, not whole-body correctness. No path automatically maps a bone; accessories stay outside unless explicitly reviewed.","hint");
    guidance.set_wrap(true);
    content.append(&guidance);
    let current_label = label(&current_text, "status-text");
    current_label.set_wrap(true);
    content.append(&current_label);
    let scope = gtk::DropDown::from_strings(&[
        "Choose explicit scope",
        "Selected chains only",
        "Selected override + existing legacy mapped motion",
    ]);
    scope.set_selected(current.as_ref().map_or(0, |(_, s, _)| {
        if *s == AdaptiveScope::SelectedChainsOnly {
            1
        } else {
            2
        }
    }));
    content.append(&label("Scope", "panel-header"));
    content.append(&scope);
    let mut checks = Vec::new();
    for (path, compatible, text) in paths {
        let check = gtk::CheckButton::with_label(super::functional_role(path.role).1);
        check.set_sensitive(compatible);
        check.set_active(compatible && current.as_ref().is_some_and(|(p, _, _)| p.contains(&path)));
        content.append(&check);
        let description = label(&text, "hint");
        description.set_wrap(true);
        description.set_selectable(true);
        content.append(&description);
        checks.push((path, check));
    }
    let candidate_label = label(&candidate, "hint");
    candidate_label.set_wrap(true);
    candidate_label.set_selectable(true);
    content.append(&candidate_label);
    let axes = std::array::from_fn::<_, 6, _>(|i| {
        let e = gtk::Entry::new();
        e.set_placeholder_text(Some("x y z"));
        if let Some((_, _, f)) = &current {
            let a = [
                f.source.side,
                f.source.up,
                f.source.forward,
                f.target.side,
                f.target.up,
                f.target.forward,
            ][i];
            // Use exact round-trip values when re-reviewing an existing plan.
            e.set_text(&format!("{} {} {}", a[0], a[1], a[2]));
        }
        content.append(&label(
            [
                "Source side (toward declared left)",
                "Source up",
                "Source forward",
                "Target side (toward declared left)",
                "Target up",
                "Target forward",
            ][i],
            "status-text",
        ));
        content.append(&e);
        e
    });
    let parity = gtk::DropDown::from_strings(&[
        "Choose independently confirmed parity",
        "Proper",
        "Reflected",
    ]);
    parity.set_selected(current.as_ref().map_or(0, |(_, _, f)| {
        if f.expected_parity == Parity::Proper {
            1
        } else {
            2
        }
    }));
    content.append(&parity);
    let confirmation = gtk::CheckButton::with_label(
        "I independently observed and confirmed both anatomical frames and selected parity",
    );
    content.append(&confirmation);
    let issue = label("", "status-text");
    issue.set_wrap(true);
    area.append(&issue);
    authority.state.borrow_mut().dialog_open = true;
    let a = authority.clone();
    let keep = Rc::new(RefCell::new(Some(dialog.clone())));
    dialog.connect_response(move |d, r| {
        if r == gtk::ResponseType::Accept || r == gtk::ResponseType::Other(1) {
            let request = (|| -> Result<wire::Request, String> {
                if r == gtk::ResponseType::Other(1) {
                    return Ok(wire::Request {
                        expected_state_token: token.clone(),
                        scope: wire::Scope::SelectedChainsOnly,
                        selections: vec![],
                        frame: None,
                    });
                }
                let scope = match scope.selected() {
                    1 => wire::Scope::SelectedChainsOnly,
                    2 => wire::Scope::SelectedChainOverrideExistingMappedMotion,
                    _ => return Err("Choose an explicit scope.".into()),
                };
                let selected = checks
                    .iter()
                    .filter(|(_, c)| c.is_sensitive() && c.is_active())
                    .map(|(p, _)| selection_to(p))
                    .collect::<Vec<_>>();
                if selected.is_empty() {
                    return Err(
                        "Select reviewed paths, or use explicit Clear adaptive policy.".into(),
                    );
                }
                let a = axes
                    .iter()
                    .map(|e| parse_axis(e.text().as_str()))
                    .collect::<Result<Vec<_>, _>>()?;
                let expected_parity = match parity.selected() {
                    1 => wire::Parity::Proper,
                    2 => wire::Parity::Reflected,
                    _ => return Err("Choose independently observed parity.".into()),
                };
                if !confirmation.is_active() {
                    return Err("Confirm independent observations explicitly.".into());
                }
                Ok(wire::Request {
                    expected_state_token: token.clone(),
                    scope,
                    selections: selected,
                    frame: Some(wire::Frame {
                        source: wire::Axes {
                            side: a[0],
                            up: a[1],
                            forward: a[2],
                        },
                        target: wire::Axes {
                            side: a[3],
                            up: a[4],
                            forward: a[5],
                        },
                        expected_parity,
                        independently_confirmed: true,
                    }),
                })
            })();
            let request = match request {
                Ok(v) => v,
                Err(e) => {
                    issue.set_text(&e);
                    return;
                }
            };
            if a.value(None)["state_token"].as_str() != Some(token.as_str()) {
                issue.set_text("Mapping or policy changed; cancel and reopen review.");
                return;
            }
            let mut s = a.state.borrow_mut();
            if s.job != job
                || s.revision != revision
                || s.pending
                || !s.dialog_open
                || s.listing_active
            {
                issue.set_text("Mapping changed; cancel and reopen review.");
                return;
            }
            s.dialog_open = false;
            if let Err(e) = s.replace_adaptive_policy(request) {
                s.dialog_open = true;
                issue.set_text(&e);
                return;
            }
            drop(s);
            a.status.set_text(if r == gtk::ResponseType::Other(1) {
                "Adaptive policy explicitly cleared; legacy restored."
            } else {
                "Reviewed adaptive policy applied; preview and export share the selected scope."
            });
        } else {
            a.state.borrow_mut().dialog_open = false;
        }
        (a.refresh)();
        d.close();
        keep.borrow_mut().take();
    });
    dialog.present();
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn axes_need_independent_finite_xyz() {
        assert_eq!(parse_axis("1, 0 0").unwrap(), [1., 0., 0.]);
        for s in ["0 0 0", "1 0", "NaN 1 0", "1 2 3 4", "inf 0 1"] {
            assert!(parse_axis(s).is_err());
        }
    }
}
