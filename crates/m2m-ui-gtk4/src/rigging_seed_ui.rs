//! Separate native authored-seed Create workspace. Does not publish as a
//! stock family, edit a template draft, or use template-only MCP routes.
//! Every accepted candidate is backed by the existing native renderer.
use crate::{
    app_state::PageObservation,
    import_scene::ImportedModel,
    rigging::{AuthoredSeedDraft, GeometrySuggestions, RiggingDraft},
    rigging_edit::EditMode,
    settings::SharedSettings,
    viewport::{EditorFrameSource, NativeRig, RenderReply, RenderRequest, ViewportWorker},
};
use gtk::{gdk, glib, prelude::*};
use m2m_scene::auto_rig_centerline::JointProposal;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        mpsc::{self, SyncSender},
        Arc,
    },
    time::Duration,
};

type Draft = Arc<AuthoredSeedDraft>;
enum Job {
    Import(Vec<PathBuf>),
    Edit(Draft, usize, EditMode, Vec<f64>),
    History(Draft, bool),
    Restore(Draft),
    Suggest(Draft),
    Preview(Draft, Vec<JointProposal>),
    Bind(Draft),
    ReturnEdit(Draft),
    Export(Draft, PathBuf, Option<crate::file_access::FolderGrant>),
}
enum ResultKind {
    Draft(Draft, String),
    Preview(Draft),
    Review(Arc<GeometrySuggestions>),
    Saved(String),
}
fn work(job: Job) -> Result<ResultKind, String> {
    let out = match job {
        Job::Import(paths) => {
            let model = ImportedModel::open_selected_for_retarget(&paths)?;
            let mut d = RiggingDraft::prepare_authored_seed(model)?;
            d.begin_edit()?;
            ResultKind::Draft(
                Arc::new(d),
                "Authored source seed imported as a new independent editable draft".into(),
            )
        }
        Job::Edit(d, j, m, v) => {
            let mut d = (*d).clone();
            d.edit_bone(j, m, &v)?;
            ResultKind::Draft(Arc::new(d), "Joint edited; source untouched".into())
        }
        Job::History(d, redo) => {
            let mut d = (*d).clone();
            d.edit_history(redo)?;
            ResultKind::Draft(
                Arc::new(d),
                if redo {
                    "Redo accepted"
                } else {
                    "Undo accepted"
                }
                .into(),
            )
        }
        Job::Restore(d) => {
            let mut d = (*d).clone();
            d.restore_source_seed()?;
            d.begin_edit()?;
            ResultKind::Draft(Arc::new(d), "Restored exact admitted authored seed".into())
        }
        Job::Suggest(d) => ResultKind::Review(Arc::new(d.suggest_joint_positions()?)),
        Job::Preview(d, rows) => {
            let mut candidate = (*d).clone();
            candidate.apply_reviewed_joint_positions(&rows)?;
            ResultKind::Preview(Arc::new(candidate))
        }
        Job::Bind(d) => {
            let mut d = (*d).clone();
            d.rebind_authored_seed_weights()?;
            ResultKind::Draft(Arc::new(d),"Rebound admitted source weights on the edited skeleton. No original animations copied.".into())
        }
        Job::ReturnEdit(d) => {
            let mut d = (*d).clone();
            d.return_to_edit()?;
            ResultKind::Draft(
                Arc::new(d),
                "Returned to edited skeleton; explicit rebind required".into(),
            )
        }
        Job::Export(d, path, grant) => {
            let bytes = d.export_full_skin()?;
            match grant.as_ref() {
                Some(grant) => crate::full_glb_export::write_new_seed_glb_scoped(&path, &bytes, Some(grant))?,
                None => crate::full_glb_export::write_new_seed_glb(&path, &bytes)?,
            }
            ResultKind::Saved(format!("Saved independent GLB: {}", path.display()))
        }
    };
    Ok(out)
}
#[derive(Clone)]
enum Stage {
    Install(Draft, String),
    Review(Draft),
    Revert(Draft),
}
impl Stage {
    fn draft(&self) -> &Draft {
        match self {
            Self::Install(d, _) | Self::Review(d) | Self::Revert(d) => d,
        }
    }
}
struct State {
    current: Option<Draft>,
    review: Option<Arc<GeometrySuggestions>>,
    review_preview: Option<Draft>,
    stage: Option<Stage>,
    prepared: Option<NativeRig>,
    pending: bool,
    chooser: bool,
    generation: u64,
    selected: usize,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    bones: bool,
    wire: bool,
    orthographic: bool,
    accepted: Option<PageObservation>,
    last_request: Option<RenderRequest>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            current: None,
            review: None,
            review_preview: None,
            stage: None,
            prepared: None,
            pending: false,
            chooser: false,
            generation: 1,
            selected: 0,
            yaw: 0.35,
            pitch: 0.15,
            zoom: 1.,
            pan: [0.; 2],
            bones: true,
            wire: false,
            orthographic: false,
            accepted: None,
            last_request: None,
        }
    }
}
impl State {
    fn idle(&self) -> bool {
        !self.pending && !self.chooser && self.stage.is_none()
    }
    fn editing(&self) -> bool {
        self.idle() && self.review.is_none() && self.current.as_ref().is_some_and(|d| !d.is_bound())
    }
    fn visible(&self) -> Option<&Draft> {
        self.stage
            .as_ref()
            .map(Stage::draft)
            .or(self.review_preview.as_ref())
            .or(self.current.as_ref())
    }
    fn stage(&mut self, stage: Stage) {
        self.prepared = Some(NativeRig::new(stage.draft().preview().clone()));
        self.stage = Some(stage);
        self.generation = self.generation.wrapping_add(1);
        self.accepted = None;
        self.pending = true;
    }
    fn enqueue(&mut self, tx: &SyncSender<Job>, job: Job) -> Result<(), String> {
        if !self.idle() {
            return Err("Authored seed operation already active".into());
        }
        tx.try_send(job)
            .map_err(|_| "Authored seed worker unavailable".to_owned())?;
        self.pending = true;
        self.accepted = None;
        Ok(())
    }
    fn rows(&self, index: usize) -> Result<Vec<JointProposal>, String> {
        let r = self
            .review
            .as_ref()
            .ok_or("Generate geometry review first")?;
        let p = r
            .report
            .as_ref()
            .map_err(|e| format!("Geometry review refused: {e:?}"))?
            .chains
            .get(index)
            .ok_or("Select a reviewed chain")?
            .result
            .as_ref()
            .map_err(|e| format!("Chain refused: {e:?}"))?;
        if p.iter().all(|p| p.displacement <= 1e-6) {
            return Err("Already centered; no joint change to apply".into());
        }
        Ok(p.clone())
    }
    fn labels(&self) -> Vec<String> {
        let Some(d) = &self.current else {
            return vec![];
        };
        let Some(r) = &self.review else {
            return vec![];
        };
        let names = &d.preview().joint_names;
        r.paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let from = p
                    .joints
                    .first()
                    .and_then(|&j| names.get(j))
                    .map(String::as_str)
                    .unwrap_or("?");
                let to = p
                    .joints
                    .last()
                    .and_then(|&j| names.get(j))
                    .map(String::as_str)
                    .unwrap_or("?");
                let note = match self.rows(i) {
                    Ok(rows) => format!(
                        "{} candidates · max shift {:.3} m",
                        rows.len(),
                        rows.iter().map(|r| r.displacement).fold(0., f64::max)
                    ),
                    Err(e) => e,
                };
                format!("{from} → {to} · {note}")
            })
            .collect()
    }
}
fn button(text: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("btn-secondary");
    b
}
fn spin(min: f64, max: f64, step: f64) -> gtk::SpinButton {
    let s = gtk::SpinButton::with_range(min, max, step);
    s.set_digits(4);
    s.set_width_chars(10);
    s.set_max_width_chars(12);
    s.set_value(0.);
    s.set_hexpand(true);
    s
}
fn label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(42);
    l.set_xalign(0.);
    l
}
/// Keep the selected value compact even for very long authored names. The
/// popup keeps its ordinary full list; hovering the selected value shows the
/// full exact source label. Do not let names widen the editable rail.
fn compact_dropdown(drop: &gtk::DropDown) {
    let bind = |_: &gtk::SignalListItemFactory, item: &gtk::ListItem| {
        if let (Some(label), Some(value)) = (
            item.child().and_downcast::<gtk::Label>(),
            item.item().and_downcast::<gtk::StringObject>(),
        ) {
            let value = value.string();
            label.set_text(&value);
            label.set_tooltip_text(Some(&value));
        }
    };
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let label = gtk::Label::new(None);
        label.set_xalign(0.);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(30);
        item.set_child(Some(&label));
    });
    factory.connect_bind(bind);
    let list = gtk::SignalListItemFactory::new();
    list.connect_setup(|_, item| {
        let label = gtk::Label::new(None);
        label.set_xalign(0.);
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_max_width_chars(44);
        item.set_child(Some(&label));
    });
    list.connect_bind(bind);
    drop.set_factory(Some(&factory));
    drop.set_list_factory(Some(&list));
    drop.set_hexpand(true);
}
/// A full-width numeric field per row keeps even signed millimetre precision
/// and both spin arrows visible, rather than clipping the last axis.
fn append_axes(rail: &gtk::Box, axes: &[&str], fields: &[gtk::SpinButton]) {
    for (&axis, field) in axes.iter().zip(fields) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let axis = label(axis);
        axis.set_width_chars(13);
        row.append(&axis);
        row.append(field);
        rail.append(&row);
    }
}
fn queue(state: &Rc<RefCell<State>>, tx: &SyncSender<Job>, job: Job, status: &gtk::Label) {
    if let Err(e) = state.borrow_mut().enqueue(tx, job) {
        status.set_text(&e);
    } else {
        status.set_text("Working on private authored seed…");
    }
}
fn replace_strings(model: &gtk::StringList, values: &[String]) {
    let same = model.n_items() as usize == values.len()
        && values
            .iter()
            .enumerate()
            .all(|(i, v)| model.string(i as u32).as_deref() == Some(v.as_str()));
    if !same {
        let refs = values.iter().map(String::as_str).collect::<Vec<_>>();
        model.splice(0, model.n_items(), &refs);
    }
}
fn bounds(mesh: &crate::import_scene::MeshData) -> [[f64; 3]; 2] {
    let mut b = [[f64::INFINITY; 3]; 2];
    b[1] = [f64::NEG_INFINITY; 3];
    for p in &mesh.positions {
        for i in 0..3 {
            b[0][i] = b[0][i].min(p[i]);
            b[1][i] = b[1][i].max(p[i]);
        }
    }
    b
}
// Modal-private accepted frame: never publish it as a stock Create MCP
// observation or trust an older request after camera/owner changes.
fn picking_frame(s: &State, pic: &gtk::Picture) -> Option<PageObservation> {
    if !s.editing() {
        return None;
    }
    let accepted = s.accepted.as_ref()?;
    let request = s.last_request.as_ref()?;
    let r = accepted.render.editor_frame?;
    let scale = pic.scale_factor().max(1);
    let dims = [
        (pic.width() * scale).max(16) as u32,
        (pic.height() * scale).max(16) as u32,
    ];
    if r.source != EditorFrameSource::StaticPrepared
        || r.requested.generation != s.generation
        || r.requested.dimensions != dims
        || r.requested.yaw != s.yaw
        || r.requested.pitch != s.pitch
        || r.requested.zoom != s.zoom
        || r.requested.pan != s.pan
        || r.requested.orthographic != s.orthographic
        || !r.requested.bones
        || request.generation != s.generation
    {
        return None;
    }
    Some(accepted.clone())
}
pub(super) fn present(
    parent: Option<&gtk::Window>,
    settings: SharedSettings,
    outer_status: gtk::Label,
    on_close: impl FnOnce() + 'static,
) {
    let window = gtk::Window::builder()
        .title("Mesh2Motion · Authored skeleton seed (private draft)")
        .modal(true)
        .default_width(1180)
        .default_height(820)
        .build();
    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
    }
    let state = Rc::new(RefCell::new(State::default()));
    let (tx, rx) = mpsc::sync_channel::<Job>(1);
    let (answer, results) = mpsc::sync_channel::<Result<ResultKind, String>>(1);
    let launch = std::thread::Builder::new()
        .name("m2m-authored-seed-worker".into())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                if answer.send(work(job)).is_err() {
                    break;
                }
            }
        });
    if let Err(e) = launch {
        outer_status.set_text(&e.to_string());
        on_close();
        return;
    }
    let alive = Rc::new(Cell::new(true));
    let done = Rc::new(RefCell::new(Some(on_close)));
    let keep_window = Rc::new(RefCell::new(Some(window.clone())));
    {
        let (a, done, s, outer) = (
            alive.clone(),
            done.clone(),
            state.clone(),
            outer_status.clone(),
        );
        let keep = keep_window.clone();
        window.connect_close_request(move |_| {
            if !s.borrow().idle() {
                return glib::Propagation::Stop;
            }
            if a.replace(false) {
                if let Some(close) = done.borrow_mut().take() {
                    close();
                }
                outer.set_text("Private authored seed closed · stock draft unchanged");
            }
            keep.borrow_mut().take();
            glib::Propagation::Proceed
        });
    }
    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_wide_handle(true);
    split.set_position(760);
    split.set_resize_end_child(false);
    split.set_shrink_end_child(false);
    let pic = gtk::Picture::new();
    pic.set_hexpand(true);
    pic.set_vexpand(true);
    pic.set_can_shrink(true);
    let viewport = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let grid = button("Perspective / Ortho");
    let bones = button("Bones");
    let wire = button("Wire");
    let frame = button("Frame");
    for b in [&grid, &bones, &wire, &frame] {
        controls.append(b);
    }
    viewport.append(&controls);
    viewport.append(&pic);
    split.set_start_child(Some(&viewport));
    let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);
    rail.set_margin_start(10);
    rail.set_margin_end(10);
    rail.set_margin_top(10);
    rail.set_margin_bottom(10);
    rail.append(&label("Explicitly reuse an authored skeleton. Original skin and animation file stay unchanged. This draft does not infer a new skeleton or new weights."));
    let browse = button("Choose authored GLB / glTF…");
    rail.append(&browse);
    let info = label("No authored seed selected");
    rail.append(&info);
    let status = label("Choose one ordinary skinned model.");
    let bone_model = gtk::StringList::new(&[]);
    let select = gtk::DropDown::new(Some(bone_model.clone()), None::<gtk::Expression>);
    compact_dropdown(&select);
    rail.append(&label("Selected joint · local transform"));
    rail.append(&select);
    let xyz = [
        spin(-1000., 1000., 0.005),
        spin(-1000., 1000., 0.005),
        spin(-1000., 1000., 0.005),
    ];
    let quat = [
        spin(-1., 1., 0.005),
        spin(-1., 1., 0.005),
        spin(-1., 1., 0.005),
        spin(-1., 1., 0.005),
    ];
    quat[3].set_value(1.);
    append_axes(&rail, &["Position X", "Position Y", "Position Z"], &xyz);
    let move_bone = button("Apply local position");
    rail.append(&move_bone);
    append_axes(
        &rail,
        &[
            "Quaternion X",
            "Quaternion Y",
            "Quaternion Z",
            "Quaternion W",
        ],
        &quat,
    );
    let rotate = button("Apply normalized quaternion");
    rail.append(&rotate);
    let history = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let undo = button("Undo");
    let redo = button("Redo");
    let restore = button("Restore source seed");
    for b in [&undo, &redo, &restore] {
        history.append(b);
    }
    rail.append(&label("Click or drag a bone to reposition (release applies). Right drag orbits, middle drag pans, wheel zooms."));
    let suggest = button("Suggest geometry joint positions");
    rail.append(&suggest);
    let chain_model = gtk::StringList::new(&[]);
    let chain = gtk::DropDown::new(Some(chain_model.clone()), None::<gtk::Expression>);
    compact_dropdown(&chain);
    rail.append(&chain);
    let review_info = label("");
    rail.append(&review_info);
    let preview = button("Preview reviewed chain");
    let accept = button("Apply preview");
    let cancel = button("Cancel geometry review");
    for b in [&preview, &accept, &cancel] {
        rail.append(b);
    }
    let bind = button("Rebind imported weight rows");
    let edit = button("Return to skeleton editing");
    let save = button("Export independent new GLB…");
    let close = button("Close private draft");
    for b in [&bind, &edit, &save] {
        rail.append(b);
    }
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_min_content_width(370);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_width(false);
    scroll.set_propagate_natural_height(false);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&rail));
    // Keep operation feedback, edit history and exit reachable regardless
    // of which part of the numeric/review form is currently scrolled.
    let dock = gtk::Box::new(gtk::Orientation::Vertical, 4);
    dock.append(&scroll);
    let footer = gtk::Box::new(gtk::Orientation::Vertical, 4);
    footer.set_margin_start(10);
    footer.set_margin_end(10);
    footer.set_margin_bottom(10);
    footer.append(&status);
    footer.append(&history);
    footer.append(&close);
    dock.append(&footer);
    split.set_end_child(Some(&dock));
    window.set_child(Some(&split));
    let refresh_values = Rc::new({
        let (a, xyz, quat) = (state.clone(), xyz.clone(), quat.clone());
        move || {
            let s = a.borrow();
            if let Some(d) = s.visible() {
                if let Some(&j) = d.preview().joint_nodes.get(s.selected) {
                    let n = &d.preview().nodes[j];
                    for (v, x) in xyz.iter().zip(n.translation) {
                        v.set_value(f64::from(x));
                    }
                    for (v, x) in quat.iter().zip(n.rotation) {
                        v.set_value(f64::from(x));
                    }
                }
            }
        }
    });
    {
        let (a, refresh) = (state.clone(), refresh_values.clone());
        select.connect_selected_notify(move |w| {
            a.borrow_mut().selected = w.selected() as usize;
            refresh();
        });
    }
    {
        let (a, t, s, window) = (
            state.clone(),
            tx.clone(),
            status.clone(),
            window.downgrade(),
        );
        browse.connect_clicked(move |_| {
            if !a.borrow().idle() || a.borrow().current.is_some() {
                return;
            }
            let Some(window) = window.upgrade() else {
                return;
            };
            a.borrow_mut().chooser = true;
            let generation = a.borrow().generation;
            let dialog = gtk::FileChooserDialog::new(
                Some("Choose authored GLB/glTF and companions"),
                Some(&window),
                gtk::FileChooserAction::Open,
                &[
                    ("Cancel", gtk::ResponseType::Cancel),
                    ("Use seed", gtk::ResponseType::Accept),
                ],
            );
            dialog.set_modal(true);
            dialog.set_select_multiple(true);
            dialog.set_default_size(850, 580);
            let home = std::env::var_os("M2M_UI_FILE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(gtk::glib::home_dir);
            let _ = dialog.set_current_folder(Some(&gtk::gio::File::for_path(home)));
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("GLB, glTF and companion resources"));
            for p in [
                "*.glb", "*.GLB", "*.gltf", "*.GLTF", "*.bin", "*.png", "*.jpg", "*.jpeg",
            ] {
                filter.add_pattern(p);
            }
            dialog.add_filter(&filter);
            let (a, t, s) = (a.clone(), t.clone(), s.clone());
            let guard = a.clone();
            let owner = window.downgrade();
            let status = s.clone();
            crate::file_access::Browser::in_process(dialog).run(&status, move || {
                let state = guard.borrow();
                owner.upgrade().is_some_and(|w| w.is_mapped())
                    && state.chooser && !state.pending && state.stage.is_none()
                    && state.current.is_none() && state.generation == generation
            }, move |selection| {
                a.borrow_mut().chooser = false;
                if let Some(selection) = selection {
                    match selection.paths() {
                        Ok(paths) => queue(&a, &t, Job::Import(paths), &s),
                        Err(e) => s.set_text(&e),
                    }
                }
            });
        });
    }
    for (b, mode, values) in [
        (&move_bone, EditMode::Translate, xyz.to_vec()),
        (&rotate, EditMode::Rotate, quat.to_vec()),
    ] {
        let (a, t, s) = (state.clone(), tx.clone(), status.clone());
        b.connect_clicked(move |_| {
            let job = {
                let st = a.borrow();
                if !st.editing() {
                    return;
                }
                Job::Edit(
                    st.current.as_ref().unwrap().clone(),
                    st.selected,
                    mode,
                    values.iter().map(|v| v.value()).collect(),
                )
            };
            queue(&a, &t, job, &s);
        });
    }
    for (b, redo_flag) in [(&undo, false), (&redo, true)] {
        let (a, t, s) = (state.clone(), tx.clone(), status.clone());
        b.connect_clicked(move |_| {
            let job = {
                let st = a.borrow();
                if !st.editing() {
                    return;
                }
                Job::History(st.current.as_ref().unwrap().clone(), redo_flag)
            };
            queue(&a, &t, job, &s);
        });
    }
    {
        let (a, t, s) = (state.clone(), tx.clone(), status.clone());
        restore.connect_clicked(move |_| {
            let job = {
                let st = a.borrow();
                if !st.editing() {
                    return;
                }
                Job::Restore(st.current.as_ref().unwrap().clone())
            };
            queue(&a, &t, job, &s);
        });
    }
    {
        let (a, t, s) = (state.clone(), tx.clone(), status.clone());
        suggest.connect_clicked(move |_| {
            let job = {
                let st = a.borrow();
                if !st.editing() {
                    return;
                }
                Job::Suggest(st.current.as_ref().unwrap().clone())
            };
            queue(&a, &t, job, &s);
        });
    }
    {
        let (a, t, s, c) = (state.clone(), tx.clone(), status.clone(), chain.clone());
        preview.connect_clicked(move |_| {
            let job = {
                let st = a.borrow();
                if !st.idle() || st.review_preview.is_some() {
                    return;
                }
                let rows = match st.rows(c.selected() as usize) {
                    Ok(r) => r,
                    Err(e) => {
                        s.set_text(&e);
                        return;
                    }
                };
                Job::Preview(st.current.as_ref().unwrap().clone(), rows)
            };
            queue(&a, &t, job, &s);
        });
    }
    {
        let (a, s) = (state.clone(), status.clone());
        accept.connect_clicked(move |_| {
            let mut st = a.borrow_mut();
            if !st.idle() {
                return;
            }
            if let Some(d) = st.review_preview.take() {
                st.current = Some(d);
                st.review = None;
                s.set_text("Accepted exact preview; one undo restores original positions");
            }
        });
    }
    {
        let (a, s) = (state.clone(), status.clone());
        cancel.connect_clicked(move |_| {
            let mut st = a.borrow_mut();
            if !st.idle() {
                return;
            }
            st.review = None;
            if st.review_preview.take().is_some() {
                if let Some(d) = st.current.clone() {
                    st.stage(Stage::Revert(d));
                }
            }
            s.set_text("Geometry review discarded; original draft retained");
        });
    }
    for (b, rebind) in [(&bind, true), (&edit, false)] {
        let (a, t, s) = (state.clone(), tx.clone(), status.clone());
        b.connect_clicked(move |_| {
            let job = {
                let st = a.borrow();
                if !st.idle() || st.review.is_some() {
                    return;
                }
                let Some(d) = st.current.clone() else {
                    return;
                };
                if rebind {
                    Job::Bind(d)
                } else {
                    Job::ReturnEdit(d)
                }
            };
            queue(&a, &t, job, &s);
        });
    }
    {
        let (a, t, s, w) = (
            state.clone(),
            tx.clone(),
            status.clone(),
            window.downgrade(),
        );
        save.connect_clicked(move |_| {
            let d = {
                let st = a.borrow();
                if !st.idle() {
                    return;
                }
                let Some(d) = st.current.clone().filter(|d| d.is_bound()) else {
                    return;
                };
                d
            };
            let Some(w) = w.upgrade() else {
                return;
            };
            a.borrow_mut().chooser = true;
            let generation = a.borrow().generation;
            let dlg = gtk::FileChooserDialog::new(
                Some("Export independent seed GLB (new file only)"),
                Some(&w),
                gtk::FileChooserAction::Save,
                &[
                    ("Cancel", gtk::ResponseType::Cancel),
                    ("Export", gtk::ResponseType::Accept),
                ],
            );
            dlg.set_modal(true);
            dlg.set_current_name("authored-seed-rebound.glb");
            let f = gtk::FileFilter::new();
            f.set_name(Some("New binary GLB"));
            f.add_pattern("*.glb");
            dlg.add_filter(&f);
            let (a, t, s) = (a.clone(), t.clone(), s.clone());
            let guard = a.clone();
            let owner = w.downgrade();
            let status = s.clone();
            let exact = d.clone();
            crate::file_access::Browser::in_process(dlg).run(&status, move || {
                let state = guard.borrow();
                owner.upgrade().is_some_and(|w| w.is_mapped())
                    && state.chooser && !state.pending && state.stage.is_none()
                    && state.generation == generation
                    && state.current.as_ref().is_some_and(|v| Arc::ptr_eq(v, &exact))
            }, move |selection| {
                a.borrow_mut().chooser = false;
                if let Some(selection) = selection {
                    match selection.path() {
                        Ok(path) => queue(&a, &t, Job::Export(d, path, selection.grant()), &s),
                        Err(e) => s.set_text(&e),
                    }
                }
            });
        });
    }
    {
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
    }
    {
        let a = state.clone();
        grid.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if s.idle() {
                s.orthographic = !s.orthographic;
                s.accepted = None;
            }
        });
        let a = state.clone();
        bones.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if s.idle() {
                s.bones = !s.bones;
                s.accepted = None;
            }
        });
        let a = state.clone();
        wire.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if s.idle() {
                s.wire = !s.wire;
                s.accepted = None;
            }
        });
        let a = state.clone();
        frame.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if s.idle() {
                s.zoom = 1.;
                s.pan = [0.; 2];
                s.accepted = None;
            }
        });
        let drag = gtk::GestureDrag::new();
        drag.set_button(3);
        let previous = Rc::new(Cell::new((0., 0.)));
        let p = previous.clone();
        drag.connect_drag_begin(move |_, _, _| p.set((0., 0.)));
        let (a, p) = (state.clone(), previous);
        drag.connect_drag_update(move |_, x, y| {
            let old = p.replace((x, y));
            let mut s = a.borrow_mut();
            if s.idle() {
                s.yaw += (x - old.0) as f32 * 0.005;
                s.pitch = (s.pitch + (y - old.1) as f32 * 0.005).clamp(-1.5, 1.5);
                s.accepted = None;
            }
        });
        pic.add_controller(drag);
        let drag = gtk::GestureDrag::new();
        drag.set_button(2);
        let previous = Rc::new(Cell::new((0., 0.)));
        let p = previous.clone();
        drag.connect_drag_begin(move |_, _, _| p.set((0., 0.)));
        let (a, p) = (state.clone(), previous);
        drag.connect_drag_update(move |_, x, y| {
            let old = p.replace((x, y));
            let mut s = a.borrow_mut();
            if s.idle() {
                s.pan[0] += (x - old.0) as f32 * 0.002;
                s.pan[1] += (y - old.1) as f32 * 0.002;
                s.accepted = None;
            }
        });
        pic.add_controller(drag);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let a = state.clone();
        wheel.connect_scroll(move |_, _, dy| {
            let mut s = a.borrow_mut();
            if s.idle() {
                s.zoom = (s.zoom * (1. + dy as f32 * 0.08)).clamp(0.1, 10.);
                s.accepted = None;
            }
            glib::Propagation::Stop
        });
        pic.add_controller(wheel);
    }
    // Same exact picked actual geometry helper as normal Create; frozen
    // accepted frame at press, no guessed world transform or movement on
    // stale camera/model. Single commit at release, no mirrored side.
    {
        let gesture = gtk::GestureDrag::new();
        gesture.set_button(1);
        let drag = Rc::new(RefCell::new(
            None::<(PageObservation, usize, [f64; 2], u64)>,
        ));
        let (a, p, select, start) = (state.clone(), pic.clone(), select.clone(), drag.clone());
        gesture.connect_drag_begin(move |_, x, y| {
            start.borrow_mut().take();
            let frame = {
                let st = a.borrow();
                picking_frame(&st, &p)
            };
            let Some(f) = frame else {
                return;
            };
            let dims = [f64::from(p.width()), f64::from(p.height())];
            let Some(j) = super::rigging_drag::pick(&f, x / dims[0], y / dims[1]) else {
                return;
            };
            select.set_selected(j as u32);
            let generation = a.borrow().generation;
            *start.borrow_mut() = Some((f, j, [x, y], generation));
        });
        let (a, p, t, s) = (state.clone(), pic.clone(), tx.clone(), status.clone());
        gesture.connect_drag_end(move |_, dx, dy| {
            let Some((frame, j, origin, generation)) = drag.borrow_mut().take() else {
                return;
            };
            if dx.hypot(dy) < 2. {
                return;
            }
            let job = {
                let st = a.borrow();
                if st.generation != generation || !st.editing() {
                    return;
                }
                let Some(current_frame) = picking_frame(&st, &p) else {
                    return;
                };
                if current_frame.render.editor_frame != frame.render.editor_frame {
                    return;
                }
                let d = st.current.as_ref().unwrap();
                let Some(bone) = frame.render.editor_bones.as_ref().and_then(|v| v.get(j)) else {
                    return;
                };
                let dims = [f64::from(p.width()), f64::from(p.height())];
                let pointer = [(origin[0] + dx) / dims[0], (origin[1] + dy) / dims[1]];
                let last = m2m_skeleton_edit::math::Vec3(bone.world.transform_point([0.; 3]));
                let Some((_, local)) = super::rigging_drag::target(
                    &frame,
                    d.mesh(),
                    d.preview(),
                    bounds(d.mesh()),
                    bone,
                    last,
                    pointer,
                ) else {
                    return;
                };
                Job::Edit(d.clone(), j, EditMode::Translate, local.to_vec())
            };
            queue(&a, &t, job, &s);
        });
        pic.add_controller(gesture);
    }
    let worker = ViewportWorker::spawn_editor(EditorFrameSource::StaticPrepared);
    let last_selected = Cell::new(usize::MAX);
    let last_generation = Cell::new(0);
    {
        let (a, p, s, alive, refresh) = (
            state.clone(),
            pic.clone(),
            status.clone(),
            alive.clone(),
            refresh_values.clone(),
        );
        glib::timeout_add_local(Duration::from_millis(32), move || {
            if !alive.get() {
                return glib::ControlFlow::Break;
            }
            match results.try_recv() {
                Ok(result) => {
                    let mut st = a.borrow_mut();
                    match result {
                        Ok(ResultKind::Draft(d, msg)) => st.stage(Stage::Install(d, msg)),
                        Ok(ResultKind::Preview(d)) => st.stage(Stage::Review(d)),
                        Ok(ResultKind::Review(r)) => {
                            st.review = Some(r);
                            st.pending = false;
                            st.last_request = None;
                            s.set_text("Review candidates; refused chains remain unchanged");
                        }
                        Ok(ResultKind::Saved(msg)) => {
                            st.pending = false;
                            st.last_request = None;
                            s.set_text(&msg);
                        }
                        Err(e) => {
                            st.pending = false;
                            st.last_request = None;
                            s.set_text(&e);
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let mut st = a.borrow_mut();
                    if st.pending && st.stage.is_none() {
                        st.pending = false;
                        st.last_request = None;
                        s.set_text("Authored seed worker stopped; private accepted draft retained");
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let mut st = a.borrow_mut();
            if let (Some(d), Some(prepared)) = (st.visible(), st.prepared.as_ref()) {
                let scale = p.scale_factor().max(1);
                let dims = [
                    (p.width() * scale).max(16) as u32,
                    (p.height() * scale).max(16) as u32,
                ];
                let scene = *settings.borrow();
                let req = RenderRequest {
                    generation: st.generation,
                    model: d.model().preview_path().to_path_buf(),
                    clip: None,
                    display: None,
                    time: 0.,
                    dimensions: dims,
                    yaw: st.yaw,
                    pitch: st.pitch,
                    zoom: st.zoom,
                    pan: st.pan,
                    camera_anchor: None,
                    orthographic: st.orthographic,
                    grid: scene.grid,
                    floor_rgb: scene.floor()[0],
                    grid_rgb: scene.floor()[1],
                    bones: st.bones,
                    wire: st.wire,
                    light: scene.light(),
                    bone_opacity: scene.opacity,
                    overrides: None,
                    prepared: Some(prepared.clone()),
                    props: vec![],
                };
                if p.width() > 32
                    && p.height() > 32
                    && st.last_request.as_ref() != Some(&req)
                    && worker.request(req.clone())
                {
                    st.last_request = Some(req);
                    st.accepted = None;
                }
            }
            if let Some(reply) = worker.latest() {
                match reply {
                    RenderReply::Frame(g, frame, observation)
                        if g == st.generation
                            && observation
                                .editor_frame
                                .is_some_and(|r| r.serial == worker.latest_requested_serial()) =>
                    {
                        if let Some(stage) = st.stage.take() {
                            match stage {
                                Stage::Install(d, msg) => {
                                    st.current = Some(d);
                                    st.review = None;
                                    st.review_preview = None;
                                    s.set_text(&msg);
                                }
                                Stage::Review(d) => {
                                    st.review_preview = Some(d);
                                    s.set_text(
                                        "Review this exact candidate in viewport; Apply or Cancel",
                                    );
                                }
                                Stage::Revert(_) => {
                                    s.set_text("Original draft restored");
                                }
                            }
                            st.pending = false;
                        }
                        let accepted = PageObservation {
                            render: *observation,
                            process_step: "Private authored seed".into(),
                            skeleton_type: "authored-seed".into(),
                            catalog_rig: None,
                            active_animation: None,
                            active_track_count: None,
                            active_duration: None,
                        };
                        let texture = gdk::MemoryTexture::new(
                            frame.info.width as i32,
                            frame.info.height as i32,
                            gdk::MemoryFormat::R8g8b8a8Premultiplied,
                            &glib::Bytes::from_owned(frame.rgba),
                            frame.info.width as usize * 4,
                        );
                        p.set_paintable(Some(&texture));
                        st.accepted = Some(accepted);
                    }
                    RenderReply::Frame(g, _, observation)
                        if g == st.generation && observation.editor_frame.is_none() =>
                    {
                        let had_stage = st.stage.take().is_some();
                        st.pending = false;
                        st.accepted = None;
                        s.set_text(
                            "No exact static editor frame accepted; proposed seed edit refused",
                        );
                        if had_stage {
                            st.review_preview = None;
                            if let Some(d) = st.current.clone() {
                                st.prepared = Some(NativeRig::new(d.preview().clone()));
                                st.generation = st.generation.wrapping_add(1);
                                st.last_request = None;
                            } else {
                                st.prepared = None;
                            }
                        }
                    }
                    RenderReply::Error(g, e) if g == st.generation => {
                        let had_stage = st.stage.take().is_some();
                        st.pending = false;
                        st.accepted = None;
                        s.set_text(&e);
                        if had_stage {
                            st.review_preview = None;
                            if let Some(d) = st.current.clone() {
                                st.prepared = Some(NativeRig::new(d.preview().clone()));
                                st.generation = st.generation.wrapping_add(1);
                                st.last_request = None;
                            } else {
                                st.prepared = None;
                            }
                        }
                    }
                    _ => {}
                }
            }
            let editing = st.editing();
            let idle = st.idle();
            let available = st.current.is_some();
            let bound = st.current.as_ref().is_some_and(|d| d.is_bound());
            let reviewing = st.review.is_some();
            let can_preview =
                idle && st.review_preview.is_none() && st.rows(chain.selected() as usize).is_ok();
            browse.set_sensitive(idle && !available);
            select.set_sensitive(editing);
            move_bone.set_sensitive(editing);
            rotate.set_sensitive(editing);
            for v in xyz.iter().chain(&quat) {
                v.set_sensitive(editing);
            }
            undo.set_sensitive(editing && st.current.as_ref().is_some_and(|d| d.can_undo()));
            redo.set_sensitive(editing && st.current.as_ref().is_some_and(|d| d.can_redo()));
            restore.set_sensitive(editing);
            suggest.set_sensitive(editing);
            chain.set_sensitive(idle && reviewing && st.review_preview.is_none());
            preview.set_sensitive(can_preview);
            accept.set_sensitive(idle && st.review_preview.is_some());
            cancel.set_sensitive(idle && reviewing);
            bind.set_sensitive(editing);
            edit.set_sensitive(idle && bound);
            save.set_sensitive(idle && bound);
            close.set_sensitive(idle);
            let names = st
                .visible()
                .map_or_else(Vec::new, |d| d.preview().joint_names.clone());
            let labels = st.labels();
            if let Some(d) = st.current.as_ref() {
                let i = d.info();
                info.set_text(&format!(
                    "{} joints · {} vertices · {} original takes preserved in source\n{}",
                    i.joint_count,
                    i.geometry_vertex_count,
                    i.original_take_count,
                    if bound {
                        "Independent bound draft"
                    } else {
                        "Editable authored seed"
                    }
                ));
            }
            review_info.set_text(
                &st.review
                    .as_ref()
                    .map(|r| match &r.report {
                        Ok(_) => format!(
                            "{} paths; only accepted candidate paths can be previewed",
                            r.paths.len()
                        ),
                        Err(e) => format!("Geometry review abstained: {e:?}"),
                    })
                    .unwrap_or_default(),
            );
            let update = (last_generation.replace(st.generation) != st.generation)
                || (last_selected.replace(st.selected) != st.selected);
            drop(st);
            replace_strings(&bone_model, &names);
            if !names.is_empty() && select.selected() as usize >= names.len() {
                select.set_selected(0);
            }
            replace_strings(&chain_model, &labels);
            if update {
                refresh();
            }
            glib::ControlFlow::Continue
        });
    }
    window.present();
}
