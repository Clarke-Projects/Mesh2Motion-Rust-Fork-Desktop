//! GTK-only review form for immutable worker-qualified candidate rows.
//! No geometry inference, donor selection, policy defaults or bone mutation.
//! The caller supplies worker-produced evidence, queues explicit requests,
//! and verifies exact current state/review tokens before consumption.
use gtk::prelude::*;
use m2m_document::rigging_branch_wire::{Point, Policy};
use std::{cell::{Cell, RefCell}, rc::Rc};

#[derive(Clone, Debug)]
pub(crate) struct SupportRow {
    pub identifier: u32,
    pub source_triangles: usize,
    pub area_m2: f64,
    pub topology: String,
    pub usable: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct DonorRow {
    pub slot: usize,
    pub bone_id: String,
    pub name: String,
    pub world_position: [f64; 3],
    /// Verified diagnostic or uncertainty, not asserted anatomy.
    pub evidence: String,
}
#[derive(Clone, Debug)]
pub(crate) struct PathRow {
    pub digest: String,
    pub label: String,
    pub source_points: usize,
    pub expanded_rows: usize,
    pub world_path: Vec<Point>,
    /// All exact admissible donor rows, with optional ranked evidence.
    pub donors: Vec<DonorRow>,
}
#[derive(Clone, Debug)]
pub(crate) struct ReviewModel {
    pub review_token: String,
    pub source_generation: String,
    pub chosen_support: Option<u32>,
    pub supports: Vec<SupportRow>,
    /// Only sealed, worker-qualified choices; sphere/negative candidates
    /// are separately displayed as read-only diagnostics in the host.
    pub paths: Vec<PathRow>,
    pub note: String,
}
#[derive(Clone, Debug)]
pub(crate) struct SupportSelection {
    pub review_token: String,
    pub source_generation: String,
    pub support_identifier: u32,
}
#[derive(Clone, Debug)]
pub(crate) struct PreviewSelection {
    pub review_token: String,
    pub source_generation: String,
    pub support_identifier: u32,
    pub candidate_digest: String,
    pub donor_slot: usize,
    pub donor_bone_id: String,
    pub policy: Policy,
}
const POLICY_FIELDS: [(&str, &str); 6] = [
    ("Minimum segment length (m)", "Positive; reject shorter branch segments."),
    ("Maximum projection distance (m)", "Maximum point-to-centerline distance; finite nonnegative."),
    ("Projection distance tie tolerance (m)", "Reject ambiguous equal-distance segment choices within this tolerance."),
    ("Arc-length tie tolerance (m)", "Finite nonnegative; less than half minimum segment length."),
    ("Equivalent point tolerance (m)", "Finite nonnegative; exact working-space seam correspondence."),
    ("Base attachment fade length (m)", "Positive donor-to-chain transition length; no automatic donor blend."),
];

fn digest(v: &str) -> bool {
    m2m_document::managed_upload_policy::valid_lower_digest(v)
}
fn parse_policy(text: [&str; 6]) -> Result<Policy, &'static str> {
    let mut v=[0.;6];
    for (i,t) in text.iter().enumerate() {
        // Blank values are an incomplete review, never a hidden default.
        v[i]=t.trim().parse::<f64>().map_err(|_|"Enter all six explicit metric policy values")?;
        if !v[i].is_finite() || !(0. ..=1000.).contains(&v[i]) {
            return Err("All metric values must be finite within 0–1000 m");
        }
    }
    if v[0]<=0. || v[5]<=0. || v[3]>=v[0]/2. {
        return Err("Segment/fade must be positive; arc tolerance < half minimum segment length");
    }
    Ok(Policy {min_segment_length:v[0],max_projection_distance:v[1],
        distance_tie_tolerance:v[2],arclength_tolerance:v[3],
        equivalence_tolerance:v[4],fade_distance:v[5]})
}
fn ui_label(text:&str, style:&str)->gtk::Label {
    let l=gtk::Label::new(Some(text)); l.set_xalign(0.); l.set_wrap(true); l.add_css_class(style); l
}
fn ui_button(text:&str)->gtk::Button {
    let b=gtk::Button::with_label(text); b.add_css_class("btn-secondary"); b
}
fn selected<T>(drop:&gtk::DropDown, rows:&[T])->Option<usize> {
    let i=drop.selected() as usize;
    (i<rows.len()).then_some(i)
}
fn replace_strings(model:&gtk::StringList,drop:&gtk::DropDown,strings:&[String]) {
    let rows=strings.iter().map(String::as_str).collect::<Vec<_>>();
    model.splice(0,model.n_items(),&rows);
    drop.set_selected(gtk::INVALID_LIST_POSITION);
}
fn path_length(path:&[Point])->f64 {
    path.windows(2).map(|p|{
        let [dx,dy,dz]=std::array::from_fn(|i|p[1].world_position[i]-p[0].world_position[i]);
        dx.hypot(dy).hypot(dz)
    }).sum()
}
fn valid_path(path:&[Point])->bool {
    (2..=32).contains(&path.len()) && path.iter().all(|p|p.world_position.iter().all(|n|n.is_finite()&&n.abs()<=1000.))
        && path_length(path).is_finite() && path_length(path)>0.
}

/// Independent projection of the exact *path*, not a geometry screenshot.
/// Draw two orthographic projections with equal axis scale per panel; the
/// actual mesh/bones/weights remain visible via the real Preview action.
fn draw_projection(c:&gtk::cairo::Context, origin:[f64;2], size:[f64;2], axes:[usize;2], path:&[Point], donor:Option<[f64;3]>) {
    let [x,y]=origin; let [w,h]=size;
    c.set_source_rgb(0.13,0.14,0.15); c.rectangle(x,y,w,h); let _=c.fill();
    c.set_source_rgb(0.67,0.69,0.71); c.set_font_size(11.);
    c.move_to(x+8.,y+14.); let _=c.show_text(if axes==[0,1] {"XY · m"}else{"XZ · m"});
    if !valid_path(path)||w<70.||h<70. {return;}
    let mut lo=[f64::INFINITY;2];let mut hi=[f64::NEG_INFINITY;2];
    for p in path.iter().map(|p|p.world_position).chain(donor) {
        for k in 0..2 {lo[k]=lo[k].min(p[axes[k]]);hi[k]=hi[k].max(p[axes[k]]);}
    }
    let delta=[hi[0]-lo[0],hi[1]-lo[1]];
    let span=delta[0].max(delta[1]).max(1e-8);
    let scale=((w-40.)/span).min((h-44.)/span);
    let project=|p:[f64;3]|{
        [x+w/2.+(p[axes[0]]-(lo[0]+hi[0])/2.)*scale,
         y+h/2.+6.-(p[axes[1]]-(lo[1]+hi[1])/2.)*scale]
    };
    c.set_source_rgb(0.31,0.33,0.34); c.set_line_width(1.);
    c.rectangle(x+6.,y+20.,w-12.,h-26.); let _=c.stroke();
    c.set_source_rgb(0.98,0.63,0.27); c.set_line_width(2.);
    for (i,p) in path.iter().enumerate() {
        let [px,py]=project(p.world_position);
        if i==0 {c.move_to(px,py);} else {c.line_to(px,py);}
    }
    let _=c.stroke();
    for (i,p) in path.iter().enumerate() {
        let [px,py]=project(p.world_position);
        c.arc(px,py,3.,0.,std::f64::consts::TAU); let _=c.fill();
        if path.len()<=12||i==0||i+1==path.len() {
            c.move_to(px+4.,py-4.); let _=c.show_text(&(i+1).to_string());
        }
    }
    if let Some(d)=donor {
        let [dx,dy]=project(d); let [px,py]=project(path[0].world_position);
        c.set_source_rgb(0.31,0.82,0.91);
        c.set_dash(&[3.,3.],0.); c.move_to(dx,dy);c.line_to(px,py);let _=c.stroke();c.set_dash(&[],0.);
        c.move_to(dx-4.,dy);c.line_to(dx+4.,dy);c.move_to(dx,dy-4.);c.line_to(dx,dy+4.);let _=c.stroke();
        c.move_to(dx+5.,dy+12.);let _=c.show_text("donor");
    }
}

pub(crate) struct CandidateForm {
    pub root:gtk::Box,
    pub choose_support:gtk::Button,
    pub preview:gtk::Button,
    support_model:gtk::StringList,
    support_drop:gtk::DropDown,
    candidate_model:gtk::StringList,
    candidate_drop:gtk::DropDown,
    donor_model:gtk::StringList,
    donor_drop:gtk::DropDown,
    values:[gtk::Entry;6],
    note:gtk::Label,
    support_status:gtk::Label,
    details:gtk::Label,
    validation:gtk::Label,
    sketch:gtk::DrawingArea,
    data:RefCell<Option<ReviewModel>>,
    updating:Cell<bool>,
    support_enabled:Cell<bool>,
    preview_enabled:Cell<bool>,
}
impl CandidateForm {
    pub(crate) fn new()->Rc<Self> {
        let root=gtk::Box::new(gtk::Orientation::Vertical,6);
        root.append(&ui_label("Review verified branch paths","panel-header"));
        root.append(&ui_label("Choose the exact support surface; inspect one independently qualified path, choose a donor, enter explicit metric projection/fade values, and preview. Acceptance remains separate.","hint"));
        let note=ui_label("No verified path review available.","hint");
        root.append(&note);
        let support_model=gtk::StringList::new(&[]); let support_drop=gtk::DropDown::new(Some(support_model.clone()),None::<gtk::Expression>);
        support_drop.set_selected(gtk::INVALID_LIST_POSITION);
        root.append(&ui_label("Support surface (explicit)","status-text")); root.append(&support_drop);
        let choose_support=ui_button("Review selected support");
        root.append(&choose_support);
        let support_status=ui_label("No support selected by user.","hint");root.append(&support_status);
        let candidate_model=gtk::StringList::new(&[]);let candidate_drop=gtk::DropDown::new(Some(candidate_model.clone()),None::<gtk::Expression>);
        candidate_drop.set_selected(gtk::INVALID_LIST_POSITION);
        root.append(&ui_label("Verified component / station-path alternative","status-text")); root.append(&candidate_drop);
        let details=ui_label("No path selected.","hint");details.set_selectable(true);root.append(&details);
        let donor_model=gtk::StringList::new(&[]);let donor_drop=gtk::DropDown::new(Some(donor_model.clone()),None::<gtk::Expression>);
        donor_drop.set_selected(gtk::INVALID_LIST_POSITION);
        root.append(&ui_label("Attachment donor (explicit)","status-text"));root.append(&donor_drop);
        let sketch=gtk::DrawingArea::new();sketch.set_content_height(156);sketch.set_hexpand(true);
        root.append(&ui_label("Station path sketch (amber) and selected donor (cyan); not mesh/weight preview.","hint"));
        root.append(&sketch);
        let values=std::array::from_fn(|i|{
            let e=gtk::Entry::new(); e.set_placeholder_text(Some("Enter metres (e.g. decimal)"));e.set_tooltip_text(Some(POLICY_FIELDS[i].1));
            root.append(&ui_label(POLICY_FIELDS[i].0,"status-text"));root.append(&e);e
        });
        let validation=ui_label("Select a verified path and donor; all six values are explicit.","hint");root.append(&validation);
        let preview=ui_button("Preview selected path and weights");root.append(&preview);
        let f=Rc::new(Self {root,choose_support,preview,support_model,support_drop,candidate_model,candidate_drop,donor_model,donor_drop,values,note,support_status,details,validation,sketch,data:RefCell::new(None),updating:Cell::new(false),support_enabled:Cell::new(false),preview_enabled:Cell::new(false)});
        let weak=Rc::downgrade(&f);f.support_drop.connect_selected_notify(move |_|{if let Some(f)=weak.upgrade(){if !f.updating.get(){f.refresh_enabled();}}});
        let weak=Rc::downgrade(&f);f.candidate_drop.connect_selected_notify(move |_|{if let Some(f)=weak.upgrade(){if !f.updating.get(){f.refresh_path();}}});
        let weak=Rc::downgrade(&f);f.donor_drop.connect_selected_notify(move |_|{if let Some(f)=weak.upgrade(){if !f.updating.get(){f.sketch.queue_draw();f.refresh_enabled();}}});
        for value in &f.values {
            let weak=Rc::downgrade(&f);value.connect_changed(move |_|{if let Some(f)=weak.upgrade(){if !f.updating.get(){f.refresh_enabled();}}});
        }
        let weak=Rc::downgrade(&f);f.sketch.set_draw_func(move |_,c,w,h|{
            let Some(f)=weak.upgrade() else{return;};let data=f.data.borrow();let Some(d)=data.as_ref()else{return;};
            let Some(i)=selected(&f.candidate_drop,&d.paths)else{return;};
            let path=&d.paths[i];let donor=selected(&f.donor_drop,&path.donors).map(|i|path.donors[i].world_position);
            let half=f64::from(w)/2.;
            draw_projection(c,[0.,0.],[half-2.,f64::from(h)],[0,1],&path.world_path,donor);
            draw_projection(c,[half+2.,0.],[half-2.,f64::from(h)],[0,2],&path.world_path,donor);
        });
        f.refresh_enabled();f
    }
    /// Refresh only on immutable review/support changes (not frame ticks).
    /// New review, new support, or new candidate membership always clears
    /// user choices/policy instead of silently recycling another candidate.
    pub(crate) fn set_model(&self,model:Option<ReviewModel>) {
        // Preserve user-entered values only for the identical immutable
        // review+support+candidate list. New worker review invalidates them.
        let key=|m:&ReviewModel| format!("{}|{}|{:?}|{}|{:?}|{:?}",
            m.review_token,m.source_generation,m.chosen_support,m.note,
            m.supports.iter().map(|s|(s.identifier,s.usable,s.area_m2.to_bits(),s.source_triangles,&s.topology)).collect::<Vec<_>>(),
            m.paths.iter().map(|p|(&p.digest,&p.label,p.donors.iter().map(|d|(d.slot,&d.bone_id,&d.evidence)).collect::<Vec<_>>())).collect::<Vec<_>>());
        if self.data.borrow().as_ref().map(key)==model.as_ref().map(key) {return;}
        self.updating.set(true);
        let supports=model.as_ref().map(|d| d.supports.iter().map(|s|format!("Component {} · {:.5} m² · {} triangles · {}{}",s.identifier,s.area_m2,s.source_triangles,s.topology,if s.usable {""} else {" · unavailable"})).collect::<Vec<_>>()).unwrap_or_default();
        let paths=model.as_ref().map(|d|d.paths.iter().map(|p|format!("{} · {} stations · {} points / {} rows",p.label,p.world_path.len(),p.source_points,p.expanded_rows)).collect::<Vec<_>>()).unwrap_or_default();
        if let Some(d)=model.as_ref() {
            self.note.set_text(&d.note);
            self.support_status.set_text(&d.chosen_support.map_or("No support selected by user.".into(),|id|format!("Exact reviewed support: component {id}")));
        } else {
            self.note.set_text("No verified path review available.");
            self.support_status.set_text("No support selected by user.");
        }
        let accepted_support=model.as_ref().and_then(|d|d.chosen_support
            .and_then(|id|d.supports.iter().position(|s|s.identifier==id)));
        *self.data.borrow_mut()=model;
        replace_strings(&self.support_model,&self.support_drop,&supports);
        // Restore only the exact support that has already been reviewed by
        // the user; never preselect a ranked suggestion as a new decision.
        if let Some(i)=accepted_support {self.support_drop.set_selected(i as u32);}
        replace_strings(&self.candidate_model,&self.candidate_drop,&paths);
        self.updating.set(false);
        self.refresh_path();
    }
    fn refresh_path(&self) {
        self.updating.set(true);
        let data=self.data.borrow();
        let path=data.as_ref().and_then(|d|selected(&self.candidate_drop,&d.paths).map(|i|&d.paths[i]));
        let donors=path.map(|p|p.donors.iter().map(|d|format!("Slot {} · {} · {}",d.slot,d.name,d.evidence)).collect::<Vec<_>>()).unwrap_or_default();
        replace_strings(&self.donor_model,&self.donor_drop,&donors);
        // No guessed donor or metric defaults. Changing path clears values.
        for value in &self.values {value.set_text("");}
        if let Some(p)=path {
            let mut s=format!("{} · path length {:.5} m · exact digest {}",p.label,path_length(&p.world_path),p.digest);
            for (i,row) in p.world_path.iter().enumerate() {
                let [x,y,z]=row.world_position;
                s.push_str(&format!("\n{} · {} · ({x:.5}, {y:.5}, {z:.5}) m",i+1,row.name));
            }
            self.details.set_text(&s);
        } else {self.details.set_text("No path selected.");}
        drop(data);
        self.updating.set(false);
        self.sketch.queue_draw();self.refresh_enabled();
    }
    pub(crate) fn set_enabled(&self,support:bool,preview:bool) {
        let s=self.support_enabled.replace(support)!=support;
        let p=self.preview_enabled.replace(preview)!=preview;
        if s||p {self.refresh_enabled();}
    }
    fn refresh_enabled(&self) {
        let support_enabled=self.support_enabled.get();
        let preview_enabled=self.preview_enabled.get();
        let d=self.data.borrow();
        let supports=d.as_ref().is_some_and(|d|!d.supports.is_empty());
        let paths=d.as_ref().is_some_and(|d|d.chosen_support.is_some()&&!d.paths.is_empty());
        let selected_path=d.as_ref().is_some_and(|d|selected(&self.candidate_drop,&d.paths).is_some());
        drop(d);
        self.support_drop.set_sensitive(support_enabled&&supports);
        self.candidate_drop.set_sensitive(preview_enabled&&paths);
        self.donor_drop.set_sensitive(preview_enabled&&selected_path);
        for value in &self.values {value.set_sensitive(preview_enabled&&selected_path);}
        self.choose_support.set_sensitive(support_enabled&&self.support_selection().is_ok());
        let preview=self.preview_selection();
        self.preview.set_sensitive(preview_enabled&&preview.is_ok());
        let msg=match preview {Ok(_)=>"Selections complete; review the real viewport before accepting.",Err(e)=>e};
        if self.validation.text().as_str()!=msg {self.validation.set_text(msg);}
    }
    pub(crate) fn support_selection(&self)->Result<SupportSelection,&'static str> {
        let d=self.data.borrow();let m=d.as_ref().ok_or("Open a fresh geometry review")?;
        if !digest(&m.review_token)||!digest(&m.source_generation) {return Err("Current review identity required");}
        let row=selected(&self.support_drop,&m.supports).map(|i|&m.supports[i]).ok_or("Select a support surface")?;
        if !row.usable||!row.area_m2.is_finite()||row.area_m2<=0.||row.source_triangles==0 {return Err("This component is not an admitted proximity support");}
        Ok(SupportSelection {review_token:m.review_token.clone(),source_generation:m.source_generation.clone(),support_identifier:row.identifier})
    }
    pub(crate) fn preview_selection(&self)->Result<PreviewSelection,&'static str> {
        let d=self.data.borrow();let m=d.as_ref().ok_or("Open a fresh geometry review")?;
        let support=m.chosen_support.ok_or("Explicitly review a support surface first")?;
        if selected(&self.support_drop,&m.supports).is_none_or(|i|m.supports[i].identifier!=support) {
            return Err("Review the newly selected support before choosing a path");
        }
        let path=selected(&self.candidate_drop,&m.paths).map(|i|&m.paths[i]).ok_or("Select a verified component path")?;
        if !digest(&m.review_token)||!digest(&m.source_generation)||!digest(&path.digest)||!valid_path(&path.world_path)||path.source_points==0||path.expanded_rows==0 {
            return Err("Invalid or stale verified candidate identity");
        }
        let donor=selected(&self.donor_drop,&path.donors).map(|i|&path.donors[i]).ok_or("Select the attachment donor (no automatic donor)")?;
        if donor.bone_id.is_empty()||donor.slot>=256||donor.world_position.iter().any(|v|!v.is_finite()) {return Err("Invalid exact donor identity");}
        let text=self.values.each_ref().map(|e|e.text());
        let policy=parse_policy(text.each_ref().map(|s|s.as_str()))?;
        Ok(PreviewSelection{review_token:m.review_token.clone(),source_generation:m.source_generation.clone(),support_identifier:support,candidate_digest:path.digest.clone(),donor_slot:donor.slot,donor_bone_id:donor.bone_id.clone(),policy})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metric_policy_is_explicit_and_never_defaults_blank() {
        assert!(parse_policy(["","0.1","0","0","0","0.05"]).is_err());
        assert!(parse_policy(["0.01","NaN","0","0","0","0.05"]).is_err());
        assert!(parse_policy(["0.01","0.1","0","0.005","0","0.05"]).is_err());
        assert!(parse_policy(["0.01","0.1","0","0","0","0"]).is_err());
        let p=parse_policy(["0.01","0.1","0","0.004","0","0.05"]).unwrap();
        assert_eq!(p.min_segment_length,0.01);assert_eq!(p.max_projection_distance,0.1);
        assert_eq!(p.fade_distance,0.05);assert_eq!(p.distance_tie_tolerance,0.);
    }
    #[test]
    fn exact_path_length_is_measured_in_working_world_not_screen_space() {
        let row=|p| Point{name:"n".into(),world_position:p};
        let path=vec![row([0.,0.,0.]),row([3.,4.,0.]),row([3.,4.,2.])];
        assert_eq!(path_length(&path),7.);assert!(valid_path(&path));
        assert!(!valid_path(&[row([1.,1.,1.]),row([1.,1.,1.])]));
    }
}
