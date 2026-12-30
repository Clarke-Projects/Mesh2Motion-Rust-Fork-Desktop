//! Shared read-only diagnostic wire conversion and manual mapping-stage dialog.
//! The state owner supplies and checks the current immutable target snapshot.
//! No apply control, mutation, or semantic region inference.
use crate::{chain_coverage_native as native, import_scene::SourceScene, retarget::NativeRetarget};
use gtk::prelude::*;
use m2m_document::{chain_coverage_wire as wire, AnimationBone};
use m2m_retarget_map::chain_coverage::{Options, TailStatus};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
#[derive(Clone)]
pub struct MeshChoice {
    pub node: u32,
    pub title: String,
}
#[derive(Clone)]
pub struct Catalog {
    pub bones: Vec<AnimationBone>,
    pub meshes: Vec<MeshChoice>,
}
pub fn catalog(owner: &NativeRetarget) -> Result<Catalog, String> {
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err(
            "Chain coverage currently supports canonical ordinary GLB/glTF source binding space."
                .into(),
        );
    };
    let meshes = scene
        .scene()
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.instance.as_ref().is_some_and(|i| i.binding.is_some()))
        .map(|(i, n)| MeshChoice {
            node: i as u32,
            title: format!(
                "{} · node {}",
                if n.name.is_empty() { "Mesh" } else { &n.name },
                i
            ),
        })
        .collect::<Vec<_>>();
    if meshes.len() > 128 {
        return Err("Too many source mesh instances for bounded diagnostic catalog.".into());
    }
    if meshes.is_empty() {
        return Err("No actual skinned source mesh instance.".into());
    }
    Ok(Catalog {
        bones: owner.trusted.bones.clone(),
        meshes,
    })
}
pub fn catalog_value(owner: &NativeRetarget) -> Value {
    match catalog(owner) {
        Ok(c) => {
            json!({"target_bones":c.bones.iter().map(|b|json!({"id":b.id,"name":b.display_name,"parent_id":b.parent_id})).collect::<Vec<_>>(),
            "mesh_instances":c.meshes.iter().map(|m|json!({"node":m.node,"name":m.title})).collect::<Vec<_>>(),
            "read_only":true,"coordinate_space":"selected_geometry_bind_meters","note":"Weight support alone never confirms the intended surface. No proposal is applied."})
        }
        Err(e) => json!({"refusal":e,"read_only":true}),
    }
}
pub fn from_wire(r: wire::Request) -> Result<native::Request, String> {
    r.validate().map_err(str::to_owned)?;
    let o = r.options;
    Ok(native::Request {
        mesh_node: r.mesh_node,
        path: r.path,
        support_bones: r.support_bones,
        region: r
            .confirmed_faces
            .map_or(native::Region::SourceWeights, |faces| {
                native::Region::ConfirmedFaces(
                    faces
                        .into_iter()
                        .map(|f| native::SourceFace {
                            primitive: f.primitive,
                            triangle: f.triangle,
                        })
                        .collect(),
                )
            }),
        options: Options {
            max_segment_length: o.max_segment_length,
            distal_corridor_radius: o.distal_corridor_radius,
            min_tip_extension: o.min_tip_extension,
            min_tail_mass_fraction: o.min_tail_mass_fraction,
            max_off_axis_fraction: o.max_off_axis_fraction,
            tip_quantile: o.tip_quantile,
            max_forward_gap: o.max_forward_gap,
            max_new_joints: o.max_new_joints,
        },
    })
}
/// On the GTK main thread, cap geometry inspected synchronously. A larger
/// instance needs a separate cancellable background diagnostic route.
pub fn diagnose(owner: &NativeRetarget, r: &native::Request) -> Result<native::Report, String> {
    let SourceScene::Glb(scene) = &owner.model.source else {
        return Err("Chain coverage requires qualified ordinary GLB/glTF source.".into());
    };
    let s = scene.scene();
    let n = s
        .nodes
        .get(r.mesh_node as usize)
        .and_then(|n| n.instance.as_ref())
        .ok_or("Unknown actual source mesh instance")?;
    let mesh = &s.meshes[n.mesh.index()];
    let points = mesh
        .primitives
        .iter()
        .map(|p| s.primitives[p.index()].positions.len())
        .try_fold(0usize, usize::checked_add)
        .ok_or("Source point count overflow")?;
    let triangles = mesh
        .primitives
        .iter()
        .map(|p| s.primitives[p.index()].triangles.len())
        .try_fold(0usize, usize::checked_add)
        .ok_or("Source triangle count overflow")?;
    if points > 250_000 || triangles > 500_000 {
        return Err("Interactive chain coverage exceeds current synchronous source budget (250k positions / 500k triangles). No diagnosis or topology change performed.".into());
    }
    native::analyze(owner, r)
}
fn status_key(s: TailStatus) -> &'static str {
    match s {
        TailStatus::NoSupport => "no_support",
        TailStatus::EndpointNotLeaf => "endpoint_not_leaf",
        TailStatus::UnverifiedRegion => "unverified_region",
        TailStatus::InsufficientTailMass => "insufficient_tail_mass",
        TailStatus::AmbiguousAxis => "ambiguous_axis",
        TailStatus::AlreadyWithinTolerance => "already_within_tolerance",
        TailStatus::UnsupportedGap => "unsupported_gap",
        TailStatus::Proposed => "proposed",
    }
}
pub fn report_value(r: &native::Report, state_token: &str) -> Value {
    json!({"state_token":state_token,"read_only":true,"applied":false,
        "rig_fingerprint":r.rig_fingerprint,"mesh_node":r.mesh_node,"mesh":r.mesh,"skin":r.skin,
        "coordinate_space":"selected_geometry_bind_meters","bind_to_default_world":r.bind_to_default_world.map(|a|a.0),
        "default_world_max_abs_error":r.default_world_max_abs_error,
        "confirmed_connected_region":r.confirmed_connected_region,
        "source_face_count":r.source_face_count,"positive_area_face_count":r.positive_area_face_count,
        "support_sample_count":r.support_sample_count,"total_selected_area":r.total_selected_area,
        "membership_roundoff_clamps":r.membership_roundoff_clamps,
        "path":r.path,"support_bones":r.support_bones,
        "segment_lengths":r.segment_lengths,
        "tail":{"status":status_key(r.tail.status),"total_support_mass":r.tail.total_support_mass,"forward_mass_fraction":r.tail.forward_mass_fraction,
            "corridor_mass_fraction":r.tail.corridor_mass_fraction,"off_axis_forward_fraction":r.tail.off_axis_forward_fraction,
            "robust_forward_extent":r.tail.robust_forward_extent,"max_observed_gap":r.tail.max_observed_gap,"estimated_tip":r.tail.estimated_tip},
        "proposals":r.placements.iter().map(|p|match p{
            native::StablePlacement::Insert{parent,child,fraction,position}=>json!({"kind":"insert","parent_id":parent,"child_id":child,"fraction":fraction,"position":position}),
            native::StablePlacement::Append{original_leaf,ordinal,position}=>json!({"kind":"append","original_leaf_id":original_leaf,"ordinal":ordinal,"position":position}),
        }).collect::<Vec<_>>(),
        "note":"Diagnostic only. Weight-only support cannot confirm a surface or authorize topology changes. Re-read current immutable owner before relying on a proposal."})
}
pub(crate) fn path_between(bones: &[AnimationBone], start: &str, end: &str) -> Result<Vec<String>, String> {
    let map = bones
        .iter()
        .map(|b| (b.id.as_str(), b.parent_id.as_deref()))
        .collect::<BTreeMap<_, _>>();
    if start == end || !map.contains_key(start) || !map.contains_key(end) {
        return Err("Select two distinct actual target joints.".into());
    }
    let mut at = end;
    let mut path = vec![at.to_owned()];
    while let Some(Some(p)) = map.get(at) {
        at = p;
        path.push(at.to_owned());
        if at == start {
            path.reverse();
            return Ok(path);
        }
        if path.len() > bones.len() {
            break;
        }
    }
    Err("End must descend from start along a contiguous parent-child chain.".into())
}
fn text_for_report(r: &native::Report, c: &Catalog) -> String {
    let name = |id: &str| {
        c.bones
            .iter()
            .find(|b| b.id == id)
            .map_or(id.to_owned(), |b| b.display_name.clone())
    };
    let mut lines=vec![format!("WEIGHT-ONLY DIAGNOSTIC — {} source triangles, {} supported positions.",r.positive_area_face_count,r.support_sample_count),
        format!("Path segments (m): {}",r.segment_lengths.iter().map(|l|format!("{l:.4}")).collect::<Vec<_>>().join(", ")),
        format!("Forward support: {:.1}% · corridor support: {:.1}% · outside forward corridor: {:.1}%",
            r.tail.forward_mass_fraction*100.,r.tail.corridor_mass_fraction*100.,r.tail.off_axis_forward_fraction*100.),
        format!("Robust extent beyond last joint: {} m",r.tail.robust_forward_extent.map_or("not observed".into(),|x|format!("{x:.4}"))),
        format!("Tail review: {}",status_key(r.tail.status)),
        "Weights alone do not confirm intended connected geometry; distal extension is not authorized. No change has been applied.".into()];
    if !r.placements.is_empty() {
        lines.push(format!("{} interior review proposals:", r.placements.len()));
    }
    for p in &r.placements {
        match p {
            native::StablePlacement::Insert {
                parent,
                child,
                fraction,
                ..
            } => lines.push(format!(
                "  {} → {} at {:.1}%",
                name(parent),
                name(child),
                fraction * 100.
            )),
            native::StablePlacement::Append { .. } => lines.push(
                "  Unexpected append withheld; manual face selection is not available here.".into(),
            ),
        }
    }
    lines.join("\n")
}
fn numeric(
    label: &str,
    container: &gtk::Box,
    min: f64,
    max: f64,
    step: f64,
    value: f64,
    digits: u32,
) -> gtk::SpinButton {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = gtk::Label::new(Some(label));
    title.set_xalign(0.);
    title.set_hexpand(true);
    let spin = gtk::SpinButton::with_range(min, max, step);
    spin.set_digits(digits);
    spin.set_value(value);
    row.append(&title);
    row.append(&spin);
    container.append(&row);
    spin
}
pub fn open_dialog(
    parent: Option<&gtk::Window>,
    catalog: Catalog,
    run: impl Fn(native::Request) -> Result<native::Report, String> + 'static,
    close: impl Fn() + 'static,
) {
    let d = gtk::Dialog::with_buttons(
        Some("Chain coverage diagnostic"),
        parent,
        gtk::DialogFlags::MODAL,
        &[
            ("Close", gtk::ResponseType::Close),
            ("Analyze (read only)", gtk::ResponseType::Accept),
        ],
    );
    d.set_default_size(700, 720);
    let body = d.content_area();
    let intro=gtk::Label::new(Some("Choose one actual mesh instance and the start/end of a contiguous target chain. This is a weight-only geometry diagnostic; it cannot confirm the intended surface or apply additional bones."));
    intro.set_wrap(true);
    intro.set_xalign(0.);
    body.append(&intro);
    let form = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let choices = catalog
        .meshes
        .iter()
        .map(|m| m.title.as_str())
        .collect::<Vec<_>>();
    let mesh = gtk::DropDown::from_strings(&choices);
    mesh.set_selected(if choices.len() == 1 {
        0
    } else {
        gtk::INVALID_LIST_POSITION
    });
    form.append(&gtk::Label::new(Some("Source mesh instance")));
    form.append(&mesh);
    let bones = catalog
        .bones
        .iter()
        .map(|b| b.display_name.as_str())
        .collect::<Vec<_>>();
    let start = gtk::DropDown::from_strings(&bones);
    start.set_selected(gtk::INVALID_LIST_POSITION);
    let end = gtk::DropDown::from_strings(&bones);
    end.set_selected(gtk::INVALID_LIST_POSITION);
    form.append(&gtk::Label::new(Some("Chain start (ancestor)")));
    form.append(&start);
    form.append(&gtk::Label::new(Some("Chain end (descendant)")));
    form.append(&end);
    let exclude =
        gtk::CheckButton::with_label("Exclude start/attachment joint from support weights");
    exclude.set_active(false);
    form.append(&exclude);
    let spacing = numeric(
        "Maximum segment spacing (m)",
        &form,
        0.000001,
        1000.,
        0.01,
        0.10,
        6,
    );
    let corridor = numeric(
        "Distal corridor radius (m)",
        &form,
        0.000001,
        1000.,
        0.01,
        0.20,
        6,
    );
    let tip = numeric("Minimum tip extent (m)", &form, 0., 1000., 0.005, 0.025, 6);
    let mass = numeric("Minimum tail mass fraction", &form, 0., 1., 0.05, 0.10, 2);
    let off = numeric("Maximum off-axis fraction", &form, 0., 1., 0.05, 0.20, 2);
    let quantile = numeric("Robust tip quantile", &form, 0.5, 1., 0.01, 0.95, 2);
    let gap = numeric(
        "Maximum supported axial gap (m)",
        &form,
        0.000001,
        1000.,
        0.01,
        0.05,
        6,
    );
    let budget = numeric("Maximum proposed new joints", &form, 0., 128., 1., 30., 0);
    let text = gtk::TextView::new();
    text.set_editable(false);
    text.set_size_request(-1, 200);
    text.set_cursor_visible(false);
    text.set_wrap_mode(gtk::WrapMode::WordChar);
    text.buffer()
        .set_text("Select exact chain endpoints and a source mesh to inspect.");
    form.append(&text);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_child(Some(&form));
    body.append(&scroll);
    let keep = Rc::new(RefCell::new(Some(d.clone())));
    d.connect_response(move |dialog, response| {
        if response == gtk::ResponseType::Accept {
            let result = (|| {
                let m = catalog
                    .meshes
                    .get(mesh.selected() as usize)
                    .ok_or("Select an actual source mesh instance.")?;
                let a = catalog
                    .bones
                    .get(start.selected() as usize)
                    .ok_or("Select chain start.")?;
                let b = catalog
                    .bones
                    .get(end.selected() as usize)
                    .ok_or("Select chain end.")?;
                let path = path_between(&catalog.bones, &a.id, &b.id)?;
                let support_bones = if exclude.is_active() {
                    path[1..].to_vec()
                } else {
                    path.clone()
                };
                run(native::Request {
                    mesh_node: m.node,
                    path,
                    support_bones,
                    region: native::Region::SourceWeights,
                    options: Options {
                        max_segment_length: spacing.value(),
                        distal_corridor_radius: corridor.value(),
                        min_tip_extension: tip.value(),
                        min_tail_mass_fraction: mass.value(),
                        max_off_axis_fraction: off.value(),
                        tip_quantile: quantile.value(),
                        max_forward_gap: gap.value(),
                        max_new_joints: budget.value_as_int() as usize,
                    },
                })
            })();
            text.buffer().set_text(&match result {
                Ok(r) => text_for_report(&r, &catalog),
                Err(e) => format!("Diagnostic refused: {e}\nNo model changes."),
            });
            return;
        }
        close();
        dialog.close();
        keep.borrow_mut().take();
    });
    d.present();
}
#[cfg(test)]
mod tests {
    use super::*;
    fn b(id: &str, parent: Option<&str>, index: u16) -> AnimationBone {
        AnimationBone {
            id: id.into(),
            display_name: id.into(),
            index,
            parent_id: parent.map(str::to_owned),
        }
    }
    #[test]
    fn manual_endpoint_path_is_exact_contiguous_and_not_reversed() {
        let bones = [
            b("root", None, 0),
            b("a", Some("root"), 1),
            b("b", Some("a"), 2),
            b("other", Some("root"), 3),
        ];
        assert_eq!(
            path_between(&bones, "root", "b").unwrap(),
            ["root", "a", "b"]
        );
        for (a, b) in [("b", "root"), ("other", "b"), ("a", "a"), ("missing", "b")] {
            assert!(path_between(&bones, a, b).is_err());
        }
    }
}
