//! Mapping-stage native seam review and explicit ephemeral quality evaluation.
//! Candidate evaluation runs on the existing native worker; no owner mutation.
use crate::{import_scene::SourceScene, retarget::NativeRetarget, retarget_seam_review as native};
use gtk::prelude::*;
use m2m_document::seam_review_wire as wire;
use m2m_scene::Influence;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
#[derive(Clone, Debug)]
pub struct ScopeChoice {
    pub scope: native::SeamScope,
    pub title: String,
}
#[derive(Clone, Debug)]
pub struct Slot {
    pub slot: u32,
    pub source_node: u32,
    pub name: String,
    pub target_id: Option<String>,
}
#[derive(Clone, Debug)]
pub struct AuthorityRows {
    pub rows: Vec<(u32, Vec<Influence>)>,
    pub slots: Vec<Slot>,
}
const EXPLANATION:&str="Source topology/weight review only. Geometric boundary counts are not measured animated gaps. Split seam normalized L1 weight differences are deformation risk, not proof of a bad row. Explicit private candidate evaluation measures animated gaps and strain. No Apply is available. No source geometry, weights or animations are modified.";
fn scope_wire(s: &native::SeamScope) -> wire::Scope {
    wire::Scope {
        source_sha256: s.source_sha256.clone(),
        node: s.node as u32,
        binding: s.binding as u32,
        mesh: s.mesh as u32,
        primitive: s.primitive as u32,
        mesh_primitive: s.mesh_primitive as u32,
    }
}
pub(crate) fn scope_native(s: &wire::Scope) -> native::SeamScope {
    native::SeamScope {
        source_sha256: s.source_sha256.clone(),
        node: s.node as usize,
        binding: s.binding as usize,
        mesh: s.mesh as usize,
        primitive: s.primitive as usize,
        mesh_primitive: s.mesh_primitive as usize,
    }
}
pub fn scopes(owner: &NativeRetarget) -> Result<Vec<ScopeChoice>, String> {
    let actual = native::seam_scopes(&owner.model)?;
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err("Contained GLB source required.".into());
    };
    actual
        .into_iter()
        .map(|scope| {
            let node = scene
                .scene()
                .nodes
                .get(scope.node)
                .ok_or("Unknown source scope node")?;
            let title = format!(
                "{} · node {} · mesh {} · primitive {} · binding {}",
                if node.name.is_empty() {
                    "Mesh"
                } else {
                    &node.name
                },
                scope.node,
                scope.mesh,
                scope.primitive,
                scope.binding
            );
            Ok(ScopeChoice { scope, title })
        })
        .collect()
}
pub fn page(
    owner: &NativeRetarget,
    scope: &native::SeamScope,
    offset: usize,
    limit: usize,
) -> Result<native::SeamPage, String> {
    native::review_page(&owner.model, scope, offset, limit)
}
pub fn authority(
    owner: &NativeRetarget,
    scope: &native::SeamScope,
    members: &[u32],
) -> Result<AuthorityRows, String> {
    let rows = native::authority_rows(&owner.model, scope, members)?;
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err("Contained GLB source required.".into());
    };
    let s = scene.scene();
    let binding = s
        .bindings
        .get(scope.binding)
        .ok_or("Source binding missing")?;
    let skin = &s.skins[binding.skin.index()];
    let used = rows
        .iter()
        .flat_map(|(_, r)| r.iter().map(|w| w.joint_slot))
        .collect::<BTreeSet<_>>();
    let mut slots = Vec::new();
    for slot in used {
        let id = *skin
            .joints
            .get(slot as usize)
            .ok_or("Exact source joint slot out of range")?;
        let name = s.nodes[id.index()].name.clone();
        let target_id = owner
            .target
            .joint_nodes
            .iter()
            .position(|&n| n == id.index())
            .and_then(|i| owner.trusted.bones.get(i))
            .map(|b| b.id.clone());
        slots.push(Slot {
            slot,
            source_node: id.index() as u32,
            name,
            target_id,
        });
    }
    Ok(AuthorityRows { rows, slots })
}
fn page_value(p: &native::SeamPage) -> Value {
    let t = &p.topology;
    json!({"scope":scope_wire(&p.scope),
        "topology":{"source_boundary_edges":t.source_boundary_edges,"geometric_boundary_edges":t.geometric_boundary_edges,
            "geometric_nonmanifold_edges":t.geometric_nonmanifold_edges,"geometric_inconsistent_winding_edges":t.geometric_inconsistent_winding_edges,
            "geometric_degenerate_faces":t.geometric_degenerate_faces,"geometric_opening_candidates":t.geometric_opening_candidates,
            "geometric_ambiguous_boundaries":t.geometric_ambiguous_boundaries,"ambiguous_distance_groups":t.ambiguous_distance_groups,
            "resolved_closed_edge_manifold":t.resolved_closed_edge_manifold},
        "paired_boundary_edges":p.paired_boundary_edges,"mismatched_weight_edges":p.mismatched_weight_edges,"ambiguous_edge_groups":p.ambiguous_edge_groups,
        "group_count":p.group_count,"next_offset":p.next_offset,
        "groups":p.groups.iter().map(|g|json!({"positions":g.positions,"max_weight_delta":g.max_weight_delta})).collect::<Vec<_>>(),
        "private_preview_format_eligible":p.preview_available,
        "actual_gap_stretch_measured":false,"private_evaluation_available":p.preview_available,"repair_available":false})
}
/// Return one of the three exact bounded read modes, with no draft writes.
pub fn query(owner: &NativeRetarget, r: &wire::Request) -> Result<Value, String> {
    r.validate().map_err(str::to_owned)?;
    if r.evaluate.is_some() || r.job.is_some() {
        return Err("Private evaluation requires native Retarget worker".into());
    }
    let (offset, limit) = r.page();
    let mut data = match (&r.scope, &r.members) {
        (None, None) => {
            let entries = scopes(owner)?;
            if offset > entries.len() {
                return Err("Scope offset exceeds exact source inventory".into());
            }
            json!({"mode":"scopes","scope_count":entries.len(),"offset":offset,
                "next_offset":(offset+limit<entries.len()).then_some(offset+limit),
                "scopes":entries.iter().skip(offset).take(limit).map(|s|json!({"scope":scope_wire(&s.scope),"name":s.title})).collect::<Vec<_>>()})
        }
        (Some(scope), None) => {
            let mut value = page_value(&page(owner, &scope_native(scope), offset, limit)?);
            value["mode"] = json!("groups");
            value["offset"] = json!(offset);
            value
        }
        (Some(scope), Some(members)) => {
            let r = authority(owner, &scope_native(scope), members)?;
            if offset > r.rows.len() {
                return Err("Authority offset exceeds exact source row inventory".into());
            }
            let rows = &r.rows[offset..(offset + limit).min(r.rows.len())];
            let used = rows
                .iter()
                .flat_map(|(_, row)| row.iter().map(|w| w.joint_slot))
                .collect::<BTreeSet<_>>();
            json!({"mode":"authority_rows","scope":scope,"members":members,"row_count":r.rows.len(),"offset":offset,
                "next_offset":(offset+limit<r.rows.len()).then_some(offset+limit),
                "rows":rows.iter().map(|(id,row)|json!({"position":id,"influences":row.iter().map(|w|json!({"joint_slot":w.joint_slot,"weight":w.weight,"weight_bits":format!("{:016x}",w.weight.to_bits())})).collect::<Vec<_>>() })).collect::<Vec<_>>(),
                "joint_slots":r.slots.iter().filter(|s|used.contains(&s.slot)).map(|s|json!({"joint_slot":s.slot,"source_node":s.source_node,"name":s.name,"target_id":s.target_id})).collect::<Vec<_>>()})
        }
        _ => return Err("Exact source scope required for authority row review".into()),
    };
    data["state_token"] = json!(r.expected_state_token);
    data["read_only"] = json!(true);
    data["applied"] = json!(false);
    data["repair_available"] = json!(false);
    data["note"] = json!(EXPLANATION);
    if serde_json::to_vec(&data).map_or(true, |b| b.len() > 192 * 1024) {
        return Err("Exact seam response exceeds bounded IPC payload; use smaller page".into());
    }
    Ok(data)
}
/// Runs only on the native worker. Original owner is borrowed, all candidate
/// files and candidate owners are private and dropped before returning. No
/// access to an original path or an apply/export operation is supplied.
pub fn evaluate_private(
    owner: &NativeRetarget,
    assets: &crate::catalog::Assets,
    clips: &[crate::catalog::Clip],
    scope: &native::SeamScope,
    request: &wire::Evaluation,
) -> Result<Value, String> {
    use crate::retarget_seam_metrics::{
        compare_native_reconciled_preview, compare_native_seam_preview, ComparativeQuality,
        NativeSeamComparison,
    };
    request.validate().map_err(str::to_owned)?;
    if !native::seam_scopes(&owner.model)?.contains(scope) {
        return Err("Stale or unknown source seam scope".into());
    }
    let chosen = request
        .clip_ids
        .iter()
        .map(|id| {
            clips
                .iter()
                .find(|c| c.id == *id)
                .ok_or_else(|| format!("Unknown exact source clip {id}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let before = chosen
        .iter()
        .map(|c| owner.bake(assets, c))
        .collect::<Result<Vec<_>, _>>()?;
    let result: NativeSeamComparison = match &request.candidate {
        wire::Candidate::Authority { choices } => {
            let choices = choices
                .iter()
                .map(|c| m2m_scene::SeamChoice {
                    positions: c.members.clone(),
                    copy_from: c.copy_from,
                })
                .collect::<Vec<_>>();
            let preview = native::prepare_preview(&owner.model, scope, &choices)?;
            let candidate = preview.open_native(assets, owner, chosen[0])?;
            let after = chosen
                .iter()
                .map(|c| candidate.bake(assets, c))
                .collect::<Result<Vec<_>, _>>()?;
            compare_native_seam_preview(
                owner,
                &candidate,
                &preview,
                &choices,
                &before.iter().zip(&after).collect::<Vec<_>>(),
            )?
        }
        wire::Candidate::Reconcile {
            groups,
            editable,
            iterations,
        } => {
            let preview = match native::attempt_reconciled_preview(
                owner,
                scope,
                groups,
                editable,
                &before.iter().collect::<Vec<_>>(),
                *iterations,
            )? {
                native::ReconciledAttempt::Candidate(p) => p,
                native::ReconciledAttempt::Refused(p) => {
                    use m2m_skin_core::seam_reconcile::ReconcileQuality;
                    let quality = |q: &ReconcileQuality| json!({"samples":q.samples,"max_gap_before":q.max_gap_before,"max_gap_after":q.max_gap_after,"max_incident_ratio_before":q.max_incident_ratio_before,"max_incident_ratio_after":q.max_incident_ratio_after,"worsened_gap_pairs":q.worsened_gap_pairs,"worsened_stretch_edges":q.worsened_stretch_edges,"worsened_compression_edges":q.worsened_compression_edges,"worsened_short_edges":q.worsened_short_edges,"improved_selected_gap_pairs":q.improved_selected_gap_pairs});
                    return Ok(
                        json!({"mode":"private_candidate_quality","status":"refused_before_serialization","reason":format!("{:?}",p.status),"scope":scope_wire(scope),"clip_ids":request.clip_ids,"applied":false,"candidate_discarded":true,"actual_gap_stretch_measured":true,"post_serialization_measured":false,"training":quality(&p.training),"held_out":quality(&p.held_out),"repair_available":false}),
                    );
                }
            };
            let candidate = preview.preview().open_native(assets, owner, chosen[0])?;
            let after = chosen
                .iter()
                .map(|c| candidate.bake(assets, c))
                .collect::<Result<Vec<_>, _>>()?;
            compare_native_reconciled_preview(
                owner,
                &candidate,
                &preview,
                &before.iter().zip(&after).collect::<Vec<_>>(),
            )?
        }
    };
    let status = match result.quality {
        ComparativeQuality::RefusedWorsened => "refused_worsened",
        ComparativeQuality::RefusedNoMeasuredImprovement => "refused_no_measured_improvement",
        ComparativeQuality::EligibleForOwnerReview => "eligible_for_separate_owner_review",
    };
    let clips=result.clips.iter().map(|c|{
        let max=|f:fn(&m2m_scene::SeamFrameComparison)->f64|c.samples.iter().map(|r|f(&r.comparison)).fold(0.,f64::max);
        let min=|f:fn(&m2m_scene::SeamFrameComparison)->f64|c.samples.iter().map(|r|f(&r.comparison)).fold(1.,f64::min);
        json!({"name":c.name,"authored_source":c.authored_source,"duration":c.duration,"samples":c.samples.len(),"max_gap_before":max(|r|r.gap_before.max),"max_gap_after":max(|r|r.gap_after.max),"local_max_gap_before":max(|r|r.local_gap_before.max),"local_max_gap_after":max(|r|r.local_gap_after.max),"local_peak_stretch_before":max(|r|r.local_stretch_before.max_ratio),"local_peak_stretch_after":max(|r|r.local_stretch_after.max_ratio),"local_min_compression_before":min(|r|r.local_stretch_before.min_ratio),"local_min_compression_after":min(|r|r.local_stretch_after.min_ratio),"worsened_gap_pairs":c.samples.iter().map(|r|r.comparison.worsened_gap_pairs).sum::<usize>(),"worsened_stretch_edges":c.samples.iter().map(|r|r.comparison.worsened_stretch_edges).sum::<usize>(),"worsened_compression_edges":c.samples.iter().map(|r|r.comparison.worsened_compression_edges).sum::<usize>(),"worsened_short_edges":c.samples.iter().map(|r|r.comparison.worsened_short_edges).sum::<usize>()})
    }).collect::<Vec<_>>();
    let report = json!({"mode":"private_candidate_quality","status":status,"scope":scope_wire(scope),"clip_ids":request.clip_ids,"preview_sha256":result.preview_sha256,"paired_edges":result.paired_edges,"local_paired_edges":result.local_paired_edges,"local_edges":result.local_edges,"short_local_edges":result.short_local_edges,"samples":result.total_samples,"worsened_gap_pairs":result.worsened_gap_pairs,"worsened_stretch_edges":result.worsened_stretch_edges,"worsened_compression_edges":result.worsened_compression_edges,"worsened_short_edges":result.worsened_short_edges,"clips":clips,"applied":false,"candidate_discarded":true,"actual_gap_stretch_measured":true,"post_serialization_measured":true,"repair_available":false,"note":"Private candidate discarded. No source or owner changes. Eligibility is not an approval or continuous-time guarantee; separate explicit inspection is required."});
    if serde_json::to_vec(&report).map_or(true, |b| b.len() > 192 * 1024) {
        return Err("Private quality report exceeds bound".into());
    }
    Ok(report)
}
fn quality_text(v: &Value) -> String {
    let mut lines = vec![format!(
        "Private quality: {}. No repair applied; candidate discarded.",
        v["status"].as_str().unwrap_or("unknown")
    )];
    if let Some(reason) = v["reason"].as_str() {
        lines.push(reason.to_owned());
    }
    for key in ["training", "held_out"] {
        if let Some(c) = v[key].as_object() {
            let f = |k: &str| c.get(k).and_then(Value::as_f64).unwrap_or(0.);
            lines.push(format!("{key} · {} actual samples · gap {:.2}→{:.2} cm · peak strain {:.2}→{:.2}× (not serialized)",c.get("samples").unwrap_or(&Value::Null),100.*f("max_gap_before"),100.*f("max_gap_after"),f("max_incident_ratio_before"),f("max_incident_ratio_after")));
        }
    }
    if let Some(clips) = v["clips"].as_array() {
        for c in clips {
            let f = |k: &str| c[k].as_f64().unwrap_or(0.);
            lines.push(format!("{} · {} samples · gap {:.2}→{:.2} cm · local {:.2}→{:.2} cm · peak strain {:.2}→{:.2}× · min {:.2}→{:.2}×",c["name"].as_str().unwrap_or("Clip"),c["samples"],100.*f("max_gap_before"),100.*f("max_gap_after"),100.*f("local_max_gap_before"),100.*f("local_max_gap_after"),f("local_peak_stretch_before"),f("local_peak_stretch_after"),f("local_min_compression_before"),f("local_min_compression_after")));
        }
    }
    lines.join("\n")
}
fn topology_text(p: &native::SeamPage) -> String {
    let t = &p.topology;
    format!("Source boundary edges: {}\nGeometric boundary edges: {}\nGeometric nonmanifold edges: {} · inconsistent winding: {} · degenerate faces: {}\nOpening candidates: {} · ambiguous boundaries: {} · ambiguous distance groups: {}\nResolved closed edge manifold: {}\nPaired source boundary edges: {} · mismatched-weight edges: {} · ambiguous edge groups: {}\nExact mismatch groups: {}\n{}",
        t.source_boundary_edges,t.geometric_boundary_edges,t.geometric_nonmanifold_edges,t.geometric_inconsistent_winding_edges,t.geometric_degenerate_faces,
        t.geometric_opening_candidates,t.geometric_ambiguous_boundaries,t.ambiguous_distance_groups,
        if t.resolved_closed_edge_manifold{"yes (no resolved geometric openings; weighted splits can still move apart)"}else{"no / unresolved"},
        p.paired_boundary_edges,p.mismatched_weight_edges,p.ambiguous_edge_groups,p.group_count,EXPLANATION)
}
fn authority_text(a: &AuthorityRows) -> String {
    let names = a
        .slots
        .iter()
        .map(|s| (s.slot, s))
        .collect::<BTreeMap<_, _>>();
    let mut text = String::new();
    for (position, row) in &a.rows {
        text.push_str(&format!(
            "Source position {position} — exact authority candidate\n"
        ));
        for w in row {
            if let Some(s) = names.get(&w.joint_slot) {
                text.push_str(&format!(
                    "  slot {} · {} (node {}) = {}\n",
                    w.joint_slot, s.name, s.source_node, w.weight
                ));
            } else {
                text.push_str(&format!("  slot {} = {}\n", w.joint_slot, w.weight));
            }
        }
    }
    text
}
#[derive(Default)]
struct Draft {
    current_scope: Option<native::SeamScope>,
    current_page: Option<native::SeamPage>,
    current_offset: usize,
    selected_members: Option<Vec<u32>>,
    selected_rows: Option<AuthorityRows>,
    choices: BTreeMap<Vec<u32>, u32>,
}
impl Draft {
    fn set_page(
        &mut self,
        scope: native::SeamScope,
        offset: usize,
        page: native::SeamPage,
    ) -> Result<(), String> {
        if page.scope != scope {
            return Err("Scope changed during review".into());
        }
        if self.current_scope.as_ref() != Some(&scope) {
            self.choices.clear();
        }
        self.current_scope = Some(scope);
        self.current_offset = offset;
        self.current_page = Some(page);
        self.selected_members = None;
        self.selected_rows = None;
        Ok(())
    }
    fn select_group(&mut self, index: usize, rows: AuthorityRows) -> Result<(), String> {
        let group = self
            .current_page
            .as_ref()
            .and_then(|p| p.groups.get(index))
            .ok_or("Choose an exact reviewed group")?;
        if rows.rows.iter().map(|(id, _)| *id).collect::<Vec<_>>() != group.positions {
            return Err("Authority row membership changed".into());
        }
        self.selected_members = Some(group.positions.clone());
        self.selected_rows = Some(rows);
        Ok(())
    }
    fn record_choice(&mut self, index: usize) -> Result<(), String> {
        let members = self
            .selected_members
            .as_ref()
            .ok_or("Read exact group authority rows first")?;
        let rows = self
            .selected_rows
            .as_ref()
            .ok_or("Read exact group authority rows first")?;
        let target = rows
            .rows
            .get(index)
            .ok_or("Explicitly select one source authority row")?
            .0;
        if !members.contains(&target) {
            return Err("Authority row not in exact current group".into());
        }
        if self.choices.len() >= 1024 && !self.choices.contains_key(members) {
            return Err("Draft group budget exceeded".into());
        }
        self.choices.insert(members.clone(), target);
        Ok(())
    }
}
fn set_text(box_: &gtk::TextView, value: &str) {
    box_.buffer().set_text(value);
}
fn dropdown_names(drop: &gtk::DropDown, names: &[String]) {
    let v = names.iter().map(String::as_str).collect::<Vec<_>>();
    drop.set_model(Some(&gtk::StringList::new(&v)));
    drop.set_selected(gtk::INVALID_LIST_POSITION);
}
fn draft_text(d: &Draft) -> String {
    let mut lines=vec![format!("Transient draft choices: {}. Nothing applied or saved; closing/scope change discards these.",d.choices.len())];
    lines.extend(
        d.choices
            .iter()
            .map(|(members, copy)| format!("  Group {:?} ← source position {}", members, copy)),
    );
    lines.join("\n")
}
pub fn open_dialog(
    parent: Option<&gtk::Window>,
    catalog: Vec<ScopeChoice>,
    clip_ids: Vec<String>,
    evaluate: impl Fn(
            native::SeamScope,
            wire::Evaluation,
            Box<dyn FnOnce(Result<Value, String>)>,
        ) -> Result<(), String>
        + 'static,
    read_page: impl Fn(&native::SeamScope, usize, usize) -> Result<native::SeamPage, String> + 'static,
    read_rows: impl Fn(&native::SeamScope, &[u32]) -> Result<AuthorityRows, String> + 'static,
    close: impl Fn() + 'static,
) {
    let d = gtk::Dialog::with_buttons(
        Some("Review skin seams"),
        parent,
        gtk::DialogFlags::MODAL,
        &[("Close (discard draft)", gtk::ResponseType::Close)],
    );
    d.set_default_size(850, 760);
    let form = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let text = gtk::Label::new(Some(EXPLANATION));
    text.set_wrap(true);
    text.set_xalign(0.);
    form.append(&text);
    let names = catalog.iter().map(|s| s.title.as_str()).collect::<Vec<_>>();
    let scope = gtk::DropDown::from_strings(&names);
    scope.set_selected(if catalog.len() == 1 {
        0
    } else {
        gtk::INVALID_LIST_POSITION
    });
    form.append(&gtk::Label::new(Some(
        "Exact source mesh/binding/primitive scope",
    )));
    form.append(&scope);
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let load = gtk::Button::with_label("Inspect scope");
    let prev = gtk::Button::with_label("Previous groups");
    let next = gtk::Button::with_label("Next groups");
    prev.set_sensitive(false);
    next.set_sensitive(false);
    nav.append(&load);
    nav.append(&prev);
    nav.append(&next);
    form.append(&nav);
    let summary = gtk::Label::new(Some("Select source scope. No model changes."));
    summary.set_wrap(true);
    summary.set_xalign(0.);
    summary.set_selectable(true);
    form.append(&summary);
    let group = gtk::DropDown::from_strings(&[]);
    group.set_selected(gtk::INVALID_LIST_POSITION);
    form.append(&gtk::Label::new(Some("Exact mismatch group")));
    form.append(&group);
    let rows_button = gtk::Button::with_label("Read exact authority candidate weights");
    rows_button.set_sensitive(false);
    form.append(&rows_button);
    let rows_text = gtk::TextView::new();
    rows_text.set_editable(false);
    rows_text.set_cursor_visible(false);
    rows_text.set_wrap_mode(gtk::WrapMode::WordChar);
    rows_text.set_size_request(-1, 180);
    form.append(&rows_text);
    let choice = gtk::DropDown::from_strings(&[]);
    choice.set_selected(gtk::INVALID_LIST_POSITION);
    form.append(&gtk::Label::new(Some(
        "Choose intended authority source row (draft only)",
    )));
    form.append(&choice);
    let record = gtk::Button::with_label("Record explicit draft choice");
    let clear = gtk::Button::with_label("Clear draft choices");
    record.set_sensitive(false);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.append(&record);
    actions.append(&clear);
    form.append(&actions);
    let draft_label = gtk::Label::new(Some("Transient draft choices: 0. No Apply available."));
    draft_label.set_wrap(true);
    draft_label.set_xalign(0.);
    form.append(&draft_label);
    let clip_names = clip_ids.iter().map(String::as_str).collect::<Vec<_>>();
    let clip_select = gtk::DropDown::from_strings(&clip_names);
    clip_select.set_selected(gtk::INVALID_LIST_POSITION);
    form.append(&gtk::Label::new(Some(
        "Choose exact Retarget clip for private comparison (all authored takes also sampled)",
    )));
    form.append(&clip_select);
    let mode = gtk::DropDown::from_strings(&[
        "Evaluate recorded authority rows",
        "Reconcile selected group & explicitly entered local point IDs",
    ]);
    mode.set_selected(0);
    form.append(&mode);
    let region = gtk::Entry::new();
    region.set_placeholder_text(Some(
        "Optional additional local position IDs, comma separated",
    ));
    form.append(&region);
    let evaluate_button = gtk::Button::with_label("Evaluate private candidate");
    form.append(&evaluate_button);
    let quality = gtk::Label::new(Some("No private animated comparison yet."));
    quality.set_wrap(true);
    quality.set_xalign(0.);
    quality.set_selectable(true);
    form.append(&quality);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_child(Some(&form));
    d.content_area().append(&scroll);
    let catalog = Rc::new(catalog);
    let draft = Rc::new(RefCell::new(Draft::default()));
    let read_page = Rc::new(read_page);
    let show_page: Rc<dyn Fn(usize)> = {
        let (
            catalog,
            draft,
            scope,
            summary,
            group,
            choice,
            prev,
            next,
            rows_button,
            record,
            rows_text,
            draft_label,
        ) = (
            catalog.clone(),
            draft.clone(),
            scope.clone(),
            summary.clone(),
            group.clone(),
            choice.clone(),
            prev.clone(),
            next.clone(),
            rows_button.clone(),
            record.clone(),
            rows_text.clone(),
            draft_label.clone(),
        );
        Rc::new(move |offset| {
            let Some(selected) = catalog.get(scope.selected() as usize) else {
                summary.set_text("Select exact source scope first.");
                return;
            };
            match read_page(&selected.scope, offset, 16) {
                Ok(page) => {
                    let title = format!(
                        "Source SHA-256: {}\nGroup window {}..{} / {}\n{}",
                        page.scope.source_sha256,
                        offset,
                        offset + page.groups.len(),
                        page.group_count,
                        topology_text(&page)
                    );
                    let labels = page
                        .groups
                        .iter()
                        .map(|g| {
                            format!(
                                "Positions {:?} · max L1 weight Δ {:.6}",
                                g.positions, g.max_weight_delta
                            )
                        })
                        .collect::<Vec<_>>();
                    let has_next = page.next_offset.is_some();
                    if let Err(e) =
                        draft
                            .borrow_mut()
                            .set_page(selected.scope.clone(), offset, page)
                    {
                        summary.set_text(&e);
                        return;
                    }
                    summary.set_text(&title);
                    dropdown_names(&group, &labels);
                    dropdown_names(&choice, &[]);
                    set_text(
                        &rows_text,
                        "Select exact group and read authority candidate rows.",
                    );
                    prev.set_sensitive(offset > 0);
                    next.set_sensitive(has_next);
                    rows_button.set_sensitive(!labels.is_empty());
                    record.set_sensitive(false);
                    draft_label.set_text(&draft_text(&draft.borrow()));
                }
                Err(e) => {
                    *draft.borrow_mut() = Draft::default();
                    dropdown_names(&group, &[]);
                    dropdown_names(&choice, &[]);
                    set_text(&rows_text, "");
                    draft_label.set_text(&draft_text(&draft.borrow()));
                    summary.set_text(&format!("Review refused: {e}"));
                    prev.set_sensitive(false);
                    next.set_sensitive(false);
                    rows_button.set_sensitive(false);
                    record.set_sensitive(false);
                }
            }
        })
    };
    {
        let show = show_page.clone();
        load.connect_clicked(move |_| show(0));
    }
    {
        let show = show_page.clone();
        let draft = draft.clone();
        prev.connect_clicked(move |_| {
            let offset = draft.borrow().current_offset.saturating_sub(16);
            show(offset);
        });
    }
    {
        let show = show_page.clone();
        let draft = draft.clone();
        next.connect_clicked(move |_| {
            let offset = draft
                .borrow()
                .current_page
                .as_ref()
                .and_then(|p| p.next_offset);
            if let Some(offset) = offset {
                show(offset);
            }
        });
    }
    // Changing source scope invalidates all prior pages and ephemeral drafts.
    {
        let (
            draft,
            summary,
            group,
            choice,
            prev,
            next,
            rows_button,
            record,
            rows_text,
            draft_label,
        ) = (
            draft.clone(),
            summary.clone(),
            group.clone(),
            choice.clone(),
            prev.clone(),
            next.clone(),
            rows_button.clone(),
            record.clone(),
            rows_text.clone(),
            draft_label.clone(),
        );
        scope.connect_selected_notify(move |_| {
            *draft.borrow_mut() = Draft::default();
            summary.set_text("Source scope changed. Inspect scope again; old draft discarded.");
            dropdown_names(&group, &[]);
            dropdown_names(&choice, &[]);
            set_text(&rows_text, "");
            prev.set_sensitive(false);
            next.set_sensitive(false);
            rows_button.set_sensitive(false);
            record.set_sensitive(false);
            draft_label.set_text(&draft_text(&draft.borrow()));
        });
    }
    // Changing group invalidates the previously fetched exact authority rows.
    {
        let (draft, choice, rows_text, record) = (
            draft.clone(),
            choice.clone(),
            rows_text.clone(),
            record.clone(),
        );
        group.connect_selected_notify(move |_| {
            let mut d = draft.borrow_mut();
            d.selected_members = None;
            d.selected_rows = None;
            drop(d);
            dropdown_names(&choice, &[]);
            set_text(
                &rows_text,
                "Read authority candidates for the selected group.",
            );
            record.set_sensitive(false);
        });
    }
    {
        let (draft, group, choice, rows_text, record) = (
            draft.clone(),
            group.clone(),
            choice.clone(),
            rows_text.clone(),
            record.clone(),
        );
        rows_button.connect_clicked(move |_| {
            let index = group.selected() as usize;
            let (scope, members) = {
                let d = draft.borrow();
                let Some(scope) = d.current_scope.clone() else {
                    set_text(&rows_text, "Inspect scope first.");
                    return;
                };
                let Some(g) = d.current_page.as_ref().and_then(|p| p.groups.get(index)) else {
                    set_text(&rows_text, "Select exact group first.");
                    return;
                };
                (scope, g.positions.clone())
            };
            match read_rows(&scope, &members) {
                Ok(rows) => {
                    let labels = rows
                        .rows
                        .iter()
                        .map(|(id, _)| format!("Source position {id}"))
                        .collect::<Vec<_>>();
                    let text = authority_text(&rows);
                    if let Err(e) = draft.borrow_mut().select_group(index, rows) {
                        set_text(&rows_text, &e);
                        return;
                    }
                    set_text(&rows_text, &text);
                    dropdown_names(&choice, &labels);
                    record.set_sensitive(false);
                }
                Err(e) => {
                    {
                        let mut d = draft.borrow_mut();
                        d.selected_members = None;
                        d.selected_rows = None;
                    }
                    dropdown_names(&choice, &[]);
                    set_text(&rows_text, &format!("Authority review refused: {e}"));
                    record.set_sensitive(false);
                }
            }
        });
    }
    {
        let record = record.clone();
        choice.connect_selected_notify(move |c| {
            record.set_sensitive(c.selected() != gtk::INVALID_LIST_POSITION)
        });
    }
    {
        let (draft, choice, draft_label) = (draft.clone(), choice.clone(), draft_label.clone());
        record.connect_clicked(move |_| {
            let mut d = draft.borrow_mut();
            if let Err(e) = d.record_choice(choice.selected() as usize) {
                draft_label.set_text(&e);
            } else {
                draft_label.set_text(&draft_text(&d));
            }
        });
    }
    {
        let (draft, draft_label) = (draft.clone(), draft_label.clone());
        clear.connect_clicked(move |_| {
            let mut d = draft.borrow_mut();
            d.choices.clear();
            draft_label.set_text(&draft_text(&d));
        });
    }
    {
        let form = form.clone();
        let (draft, quality, mode, region, scope_select, catalog) = (
            draft.clone(),
            quality.clone(),
            mode.clone(),
            region.clone(),
            scope.clone(),
            catalog.clone(),
        );
        evaluate_button.connect_clicked(move |button| {
            let args = (|| {
                let selected_scope = catalog
                    .get(scope_select.selected() as usize)
                    .ok_or("Select exact scope")?
                    .scope
                    .clone();
                let d = draft.borrow();
                if d.current_scope.as_ref() != Some(&selected_scope) {
                    return Err("Inspect exact selected scope first".to_owned());
                }
                let clip = clip_ids
                    .get(clip_select.selected() as usize)
                    .ok_or("Choose exact Retarget clip")?
                    .clone();
                let candidate = if mode.selected() == 0 {
                    wire::Candidate::Authority {
                        choices: d
                            .choices
                            .iter()
                            .map(|(members, copy)| wire::Choice {
                                members: members.clone(),
                                copy_from: *copy,
                            })
                            .collect(),
                    }
                } else {
                    let group = d
                        .selected_members
                        .clone()
                        .ok_or("Read exact selected seam group authority rows first")?;
                    let mut editable = group.iter().copied().collect::<BTreeSet<_>>();
                    for part in region
                        .text()
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        editable.insert(
                            part.parse::<u32>()
                                .map_err(|_| "Invalid local position ID")?,
                        );
                    }
                    wire::Candidate::Reconcile {
                        groups: vec![group],
                        editable: editable.into_iter().collect(),
                        iterations: 128,
                    }
                };
                let req = wire::Evaluation {
                    clip_ids: vec![clip],
                    candidate,
                };
                req.validate().map_err(str::to_owned)?;
                Ok((selected_scope, req))
            })();
            let (scope, req) = match args {
                Ok(v) => v,
                Err(e) => {
                    quality.set_text(&e);
                    return;
                }
            };
            button.set_sensitive(false);
            form.set_sensitive(false);
            quality.set_text("Evaluating actual native poses in private worker…");
            let weak = quality.downgrade();
            let weak_button = button.downgrade();
            let weak_form = form.downgrade();
            if let Err(e) = evaluate(
                scope,
                req,
                Box::new(move |result| {
                    if let Some(q) = weak.upgrade() {
                        q.set_text(&match result {
                            Ok(v) => quality_text(&v),
                            Err(e) => format!("Private evaluation refused: {e}"),
                        });
                    }
                    if let Some(f) = weak_form.upgrade() {
                        f.set_sensitive(true);
                    }
                    if let Some(b) = weak_button.upgrade() {
                        b.set_sensitive(true);
                    }
                }),
            ) {
                quality.set_text(&e);
                form.set_sensitive(true);
                button.set_sensitive(true);
            }
        });
    }
    let keep = Rc::new(RefCell::new(Some(d.clone())));
    d.connect_response(move |dialog, _| {
        close();
        dialog.close();
        keep.borrow_mut().take();
    });
    d.present();
}
#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> native::SeamScope {
        native::SeamScope {
            source_sha256: "b".repeat(64),
            node: 0,
            binding: 0,
            mesh: 0,
            primitive: 0,
            mesh_primitive: 0,
        }
    }
    #[test]
    fn no_draft_choice_without_exact_authority_group() {
        let mut d = Draft::default();
        assert!(d.record_choice(0).is_err());
        let scope = scope();
        let page = native::SeamPage {
            scope: scope.clone(),
            topology: native::TopologySummary {
                source_boundary_edges: 2,
                geometric_boundary_edges: 0,
                geometric_nonmanifold_edges: 0,
                geometric_inconsistent_winding_edges: 0,
                geometric_degenerate_faces: 0,
                geometric_opening_candidates: 0,
                geometric_ambiguous_boundaries: 0,
                ambiguous_distance_groups: 0,
                resolved_closed_edge_manifold: true,
            },
            paired_boundary_edges: 1,
            mismatched_weight_edges: 1,
            ambiguous_edge_groups: 0,
            group_count: 1,
            groups: vec![m2m_scene::SeamGroup {
                positions: vec![2, 9],
                max_weight_delta: 1.,
            }],
            next_offset: None,
            preview_available: true,
        };
        d.set_page(scope.clone(), 0, page.clone()).unwrap();
        assert!(d
            .select_group(
                0,
                AuthorityRows {
                    rows: vec![(2, vec![])],
                    slots: vec![]
                }
            )
            .is_err());
        d.select_group(
            0,
            AuthorityRows {
                rows: vec![(2, vec![]), (9, vec![])],
                slots: vec![],
            },
        )
        .unwrap();
        assert!(d.record_choice(2).is_err());
        d.record_choice(1).unwrap();
        assert_eq!(d.choices[&vec![2, 9]], 9);
        d.set_page(scope, 0, page).unwrap();
        assert_eq!(d.choices.len(), 1);
        assert!(d.record_choice(0).is_err());
        assert!(
            topology_text(d.current_page.as_ref().unwrap()).contains("not measured animated gaps")
        );
    }
}
