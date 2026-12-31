//! Native New Animation page. All edits update the actual validated Rust
//! AnimationDocument, not a local fake bone list. The Rust evaluator drives
//! viewport pose even for mixed interpolation; export retains strict refusal.
use crate::{
    author::AuthorDraft,
    author_gizmo_viewport::AuthorOverlayRequest,
    author_library::AuthorLibrary,
    author_manipulation::{GestureDriver, GestureEvent, GizmoAxis, PickedBegin, Space},
    author_manipulation_host::{apply_preview_row, EditWitness, NativeAuthorFrame},
    catalog::Assets,
    explore::ExploreAuthority,
    viewport::{EditorFrameSource, EditorFrameView, RenderReply, RenderRequest, ViewportWorker},
};
use gtk::{gdk, glib, prelude::*};
use m2m_document::{AnimationProperty, Interpolation};
use m2m_rig_catalog::SkeletonType;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Instant,
};
#[derive(Clone, Debug)]
struct HandoffBinding {
    revision: u64,
    rig_fingerprint: String,
    document_digest: String,
}
struct Editor {
    // Reference rendering uses an empty document even before the user creates
    // a draft. Do not silently offer or replace an explicitly created draft.
    gui_draft: bool,
    rig_change_pending: bool,
    handoff: Option<HandoffBinding>,
    delegated: bool,
    draft: Option<AuthorDraft>,
    prior: Option<AuthorDraft>,
    agent: Option<String>,
    // Retain the installed document store after commit, but no unfinished
    // draft remains. The agent still owns that retained revision session.
    committed: bool,
    revision_floor: u64,
    accepted: Option<u64>,
    render_error: Option<(u64, String)>,
    time: f64,
    playing: bool,
    gui_previewing: bool,
    clock: Instant,
    generation: u64,
    bone: usize,
    property: AnimationProperty,
    selected_key_time: Option<f64>,
    gizmo_space: Space,
    gizmo_dragging: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    orthographic: bool,
    bones: bool,
    wire: bool,
}
impl Editor {
    fn selected_key(&self) -> Option<m2m_document::AnimationKeyframe> {
        let d = self.draft.as_ref()?.document();
        let id = &d.bones.get(self.bone)?.id;
        let channel = d
            .channels
            .iter()
            .find(|c| &c.bone_id == id && c.property == self.property)?;
        m2m_document::keyframe_editor::selected_key(&channel.keyframes, self.selected_key_time)
            .ok()
            .flatten()
    }
    // Installed value inspector: selected marker wins over cursor; numeric
    // writes use unrounded authoritative values, never sibling spin text.
    fn edit_values(&self) -> Option<(String, f64, Vec<f64>, Interpolation)> {
        let d = self.draft.as_ref()?;
        let doc = d.document();
        let id = doc.bones.get(self.bone)?.id.clone();
        let selected = self.selected_key();
        let time = selected.as_ref().map_or(self.time, |k| k.time_seconds);
        let mode = selected
            .as_ref()
            .map(|k| k.interpolation)
            .or_else(|| {
                doc.channels
                    .iter()
                    .find(|c| c.bone_id == id && c.property == self.property)
                    .and_then(|c| {
                        m2m_document::keyframe_editor::selected_key(&c.keyframes, Some(time))
                            .ok()
                            .flatten()
                    })
                    .map(|k| k.interpolation)
            })
            .unwrap_or(match self.property {
                AnimationProperty::Quaternion => Interpolation::Slerp,
                _ => Interpolation::Linear,
            });
        let data = selected
            .map(|k| k.values)
            .or_else(|| {
                d.sample(time)
                    .ok()?
                    .into_iter()
                    .find(|r| r.index as usize == self.bone && r.property == self.property)
                    .map(|r| r.values)
            })
            .or_else(|| {
                let r = doc.rest_transforms.as_ref()?.get(self.bone)?;
                Some(match self.property {
                    AnimationProperty::Position => r.position.to_vec(),
                    AnimationProperty::Quaternion => r.quaternion.to_vec(),
                    AnimationProperty::Scale => r.scale.to_vec(),
                })
            })?;
        Some((id, time, data, mode))
    }
    fn gui_edit(&mut self) {
        self.gui_draft = true;
        self.handoff = None;
    }
    fn can_offer_handoff(&self) -> bool {
        self.gui_draft
            && !self.rig_change_pending
            && !self.gizmo_dragging
            && self.agent.is_none()
            && !self.committed
            && !self.playing
            && self.draft.is_some()
            && self.accepted == Some(self.generation)
    }
    fn handoff_available(&self) -> bool {
        self.can_offer_handoff()
            && self
                .handoff
                .as_ref()
                .zip(self.draft.as_ref())
                .is_some_and(|(b, d)| {
                    b.revision == d.document().revision
                        && b.rig_fingerprint == d.document().rig.fingerprint
                })
    }
}
/// The pointer driver is intentionally a thin client of the existing document
/// transaction planner. Pointer movement never mutates the authoritative draft.
struct AuthorGestureHost {
    state: Rc<RefCell<Editor>>,
    witness: crate::author_manipulation_host::EditWitness,
}

impl Editor {
    fn gesture_context(&self) -> crate::author_manipulation_host::EditContext {
        use crate::author_manipulation::GizmoMode;
        crate::author_manipulation_host::EditContext {
            generation: self.generation,
            bone: self.bone,
            mode: match self.property {
                AnimationProperty::Position => GizmoMode::Translate,
                AnimationProperty::Quaternion => GizmoMode::Rotate,
                AnimationProperty::Scale => GizmoMode::Scale,
            },
            cursor_time: self.time,
            selected_key_time: self.selected_key_time,
        }
    }

    fn accepts_gesture(&self) -> bool {
        self.gui_draft
            && self.agent.is_none()
            && !self.committed
            && !self.rig_change_pending
            && !self.playing
            && !self.gui_previewing
            && self.draft.is_some()
    }
}

impl crate::author_manipulation::DocumentHost for AuthorGestureHost {
    fn bone_count(&self) -> usize {
        self.state
            .borrow()
            .draft
            .as_ref()
            .map_or(0, |d| d.document().bones.len())
    }

    fn validate_transaction(
        &self,
        tx: &crate::author_manipulation::Transaction,
    ) -> Result<(), String> {
        let s = self.state.borrow();
        if !s.accepts_gesture() {
            return Err("Author editor no longer owns this gesture".into());
        }
        let draft = s.draft.as_ref().ok_or("Author draft closed")?;
        self.witness
            .validate_transaction(draft, s.gesture_context(), tx)
    }

    fn commit_transaction(
        &mut self,
        tx: &crate::author_manipulation::Transaction,
    ) -> Result<(), String> {
        let mut s = self.state.borrow_mut();
        if !s.accepts_gesture() {
            return Err("Author editor no longer owns this gesture".into());
        }
        let current = s.gesture_context();
        let draft = s.draft.as_mut().ok_or("Author draft closed")?;
        let time = self.witness.commit_transaction(draft, current, tx)?;
        s.selected_key_time = Some(time);
        s.gui_edit();
        s.generation = s.generation.wrapping_add(1);
        Ok(())
    }

    fn undo(&mut self) -> bool {
        let mut s = self.state.borrow_mut();
        if !s.accepts_gesture() {
            return false;
        }
        if s.draft.as_mut().is_some_and(AuthorDraft::undo) {
            s.selected_key_time = None;
            s.gui_edit();
            s.generation = s.generation.wrapping_add(1);
            true
        } else {
            false
        }
    }
}

fn author_view_witness(s: &Editor, dimensions: [u32; 2]) -> EditorFrameView {
    EditorFrameView {
        generation: s.generation,
        time: s.time as f32,
        dimensions,
        yaw: s.yaw,
        pitch: s.pitch,
        zoom: s.zoom,
        pan: s.pan,
        camera_anchor: None,
        orthographic: s.orthographic,
        bones: s.bones,
    }
}

fn author_dimensions(picture: &gtk::Picture) -> [u32; 2] {
    let scale = picture.scale_factor().max(1);
    [
        (picture.width() * scale).max(16) as u32,
        (picture.height() * scale).max(16) as u32,
    ]
}

fn idle_overlay(s: &Editor, axis: Option<GizmoAxis>) -> Option<AuthorOverlayRequest> {
    (s.accepts_gesture()
        && s.draft
            .as_ref()
            .is_some_and(|d| s.bone < d.document().bones.len()))
    .then(|| AuthorOverlayRequest {
        bone: s.bone,
        mode: s.gesture_context().mode,
        space: s.gizmo_space,
        // A previous mode can have a different compound handle under
        // the cursor. Never send that stale hover to an incompatible mode.
        axis: axis.filter(|axis| axis.valid_for(s.gesture_context().mode)),
        dragging: false,
        world_position_start: [0.; 3],
        world_quaternion_start: [0., 0., 0., 1.],
        rotation_axis: [0.; 3],
    })
}

fn exact_idle_overlay_matches(
    expected: Option<&AuthorOverlayRequest>,
    visible: Option<&AuthorOverlayRequest>,
) -> bool {
    expected == visible && visible.is_none_or(|request| !request.dragging)
}

/// A material-only hover request may be queued while the previous accepted
/// texture is still on display. Its geometry is identical and the pointer must
/// not fall through to orbit while that texture is visible. The fallback is
/// restricted to the exact same idle pose, camera, selected bone/mode/space and
/// rig; pending geometry changes and previously displayed drag previews refuse.
fn visible_author_frame_for_input(
    s: &Editor,
    observations: &crate::app_state::Observations,
    dimensions: [u32; 2],
) -> Option<crate::app_state::PageObservation> {
    if !s.accepts_gesture()
        || s.gizmo_dragging
        || s.accepted != Some(s.generation)
        || s.render_error
            .as_ref()
            .is_some_and(|(g, _)| *g == s.generation)
        || observations.interacting("New Animation")
    {
        return None;
    }
    let accepted = observations.get("New Animation")?;
    let receipt = accepted.render.editor_frame?;
    if receipt.source != EditorFrameSource::AuthorDocument
        || receipt.requested != author_view_witness(s, dimensions)
        || accepted.render.dimensions != dimensions
        || accepted.render.editor_bones.as_ref()?.len() != accepted.render.rest.len()
        || accepted
            .render
            .author_overlay
            .as_ref()
            .is_some_and(|batch| batch.request.dragging)
    {
        return None;
    }
    let expected_fingerprint = &s.draft.as_ref()?.document().rig.fingerprint;
    if &m2m_document::rig_identity_v1(&accepted.skeleton_type, &accepted.render.rest)
        .ok()?
        .fingerprint
        != expected_fingerprint
    {
        return None;
    }
    let batch = accepted.render.author_overlay.as_ref();
    // EditorFrameView does not encode the selected joint, gizmo mode or
    // local/world space. The old serial may still be marked current before
    // the UI's next render submission. Fence old visible geometry here even
    // when the camera/time/serial are otherwise exact.
    let expected = idle_overlay(s, batch.and_then(|b| b.request.axis));
    if !exact_idle_overlay_matches(expected.as_ref(), batch.map(|b| &b.request))
        || batch.is_some_and(|b| b.receipt != receipt)
    {
        return None;
    }
    if observations
        .editor_frame(
            "New Animation",
            EditorFrameSource::AuthorDocument,
            author_view_witness(s, dimensions),
        )
        .is_some()
    {
        return Some(accepted);
    }
    // Only material hover emphasis may differ from the pending request.
    // If neither request has a gizmo there is no such hover fallback.
    batch?;
    Some(accepted)
}

fn pick_accepted_overlay(
    s: &Editor,
    frame: &crate::app_state::PageObservation,
    screen: [f64; 2],
) -> Result<Option<GizmoAxis>, String> {
    let Some(batch) = frame.render.author_overlay.as_ref() else {
        return Ok(None);
    };
    // A hover changes only material emphasis, not the idle authoritative
    // geometry. A different selected bone, mode or space invalidates the pick.
    let expected = idle_overlay(s, batch.request.axis);
    if expected.as_ref() != Some(&batch.request) || Some(batch.receipt) != frame.render.editor_frame
    {
        return Err("Wait for the current author gizmo before dragging".into());
    }
    batch.pick(screen)
}

struct ActiveAuthorGesture {
    driver: GestureDriver<AuthorGestureHost>,
    witness: EditWitness,
    view: EditorFrameView,
    request: AuthorOverlayRequest,
    screen_start: [f64; 2],
    scale_factor: f64,
    preview: Option<m2m_document::EvaluatedValue>,
}

impl ActiveAuthorGesture {
    fn check(&self, s: &Editor, dimensions: [u32; 2], scale: f64) -> Result<(), String> {
        if !s.accepts_gesture()
            || !s.gizmo_dragging
            || s.render_error
                .as_ref()
                .is_some_and(|(g, _)| *g == s.generation)
            || self.view != author_view_witness(s, dimensions)
            || self.request.space != s.gizmo_space
            || self.scale_factor != scale
        {
            return Err("Gesture cancelled because the editor view changed".into());
        }
        self.witness.check(
            s.draft.as_ref().ok_or("Author draft closed")?,
            s.gesture_context(),
        )
    }
}

#[derive(Default)]
struct AuthorPointer {
    gesture: Option<ActiveAuthorGesture>,
    orbit: Option<(f32, f32)>,
    hover: Option<GizmoAxis>,
}

fn cancel_author_pointer(
    pointer: &RefCell<AuthorPointer>,
    state: &RefCell<Editor>,
    observations: &crate::app_state::Observations,
) {
    let mut pointer = pointer.borrow_mut();
    if let Some(mut gesture) = pointer.gesture.take() {
        let _ = gesture.driver.feed(GestureEvent::Cancel);
    }
    pointer.orbit = None;
    pointer.hover = None;
    state.borrow_mut().gizmo_dragging = false;
    observations.pointer("New Animation", "gizmo", false);
    observations.pointer("New Animation", "orbit", false);
}

fn sync_handoff_button(button: &gtk::Button, s: &Editor) {
    button.set_sensitive(s.can_offer_handoff());
    let label = if s.handoff_available() {
        "Revoke MCP handoff"
    } else if s.agent.is_some() {
        "MCP editing this draft"
    } else {
        "Allow one MCP session to edit"
    };
    if button.label().as_deref() != Some(label) {
        button.set_label(label);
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
// Inspectable axis labels must hide together with their actual spin input.
fn set_value_visible(spin: &gtk::SpinButton, visible: bool) {
    spin.set_visible(visible);
    if let Some(row) = spin.parent() {
        row.set_visible(visible);
    }
}
fn update_values(
    state: &Rc<RefCell<Editor>>,
    values: &[gtk::SpinButton; 4],
    who: &gtk::Label,
    slider: &gtk::Scale,
    mode: &gtk::DropDown,
    inspector_time: &Cell<Option<f64>>,
) {
    inspector_time.set(None);
    let s = state.borrow();
    let Some(d) = &s.draft else {
        who.set_text("No draft");
        for spin in values {
            set_value_visible(spin, false);
        }
        return;
    };
    let doc = d.document();
    let Some(b) = doc.bones.get(s.bone) else {
        who.set_text("No bone selected");
        for spin in values {
            set_value_visible(spin, false);
        }
        return;
    };
    who.set_text(&b.display_name);
    let Some((_, edit_time, data, interpolation)) = s.edit_values() else {
        for spin in values {
            set_value_visible(spin, false);
        }
        return;
    };
    inspector_time.set(Some(edit_time));
    mode.set_selected(match interpolation {
        Interpolation::Linear => 0,
        Interpolation::Step => 1,
        Interpolation::Slerp => 2,
    });
    for (i, spin) in values.iter().enumerate() {
        set_value_visible(spin, i < data.len());
        if let Some(v) = data.get(i) {
            spin.set_value(*v);
        }
    }
    let max = doc.clip.duration_seconds.max(0.001);
    drop(s);
    slider.set_range(0., max);
}
// The installed ruler uses its complete canvas-relative width, not page
// coordinates or a separate padded time range.
fn lane_time(x: f64, width: i32, duration: f64) -> Option<f64> {
    if !x.is_finite() || !duration.is_finite() || duration <= 0. || width <= 0 {
        return None;
    }
    Some((x / f64::from(width)).clamp(0., 1.) * duration)
}
fn lane_x(time: f64, width: i32, duration: f64) -> f64 {
    (time / duration).clamp(0., 1.) * f64::from(width.max(0))
}
const KEY_INSET: i32 = 10;
fn graph_x(time: f64, width: i32, duration: f64) -> f64 {
    f64::from(KEY_INSET) + lane_x(time, width - KEY_INSET * 2, duration)
}
fn graph_time(x: f64, width: i32, duration: f64) -> Option<f64> {
    lane_time(x - f64::from(KEY_INSET), width - KEY_INSET * 2, duration)
}
/// Installed v0.1.10 keyframeEditor.ts:384–411 selects exact key time
/// on click and only changes a key after a pointermove. Real movement uses
/// the actual absolute timeline pointer time, including the original grab
/// offset. Release commits the last movement, not a new pointer coordinate.
#[derive(Clone, Copy)]
struct MarkerDrag {
    from: f64,
    pointer_x: f64,
    width: i32,
    generation: u64,
    target: Option<f64>,
}

impl MarkerDrag {
    fn move_target(self, dx: f64, width: i32, duration: f64) -> Option<f64> {
        (width == self.width)
            .then(|| graph_time(self.pointer_x + dx, width, duration))
            .flatten()
    }

    fn drop_time(self, width: i32) -> Option<f64> {
        (width == self.width).then_some(self.target.unwrap_or(self.from))
    }
}

fn ruler_ticks(duration: f64) -> Vec<f64> {
    if !duration.is_finite() || duration <= 0. || duration > 3600. {
        return vec![];
    }
    let step = if duration <= 2. {
        0.25
    } else if duration <= 6. {
        0.5
    } else {
        1.
    };
    let mut ticks = Vec::new();
    let mut t = 0.;
    while t < duration - 1e-6 {
        ticks.push(t);
        t += step;
    }
    ticks.push(duration);
    ticks
}
fn draw_playhead(c: &gtk::cairo::Context, width: i32, height: i32, duration: f64, time: f64) {
    if width <= 2 * KEY_INSET {
        return;
    }
    let x = graph_x(time, width, duration);
    c.set_source_rgb(0.43, 0.906, 0.718); // installed #6ee7b7
    c.rectangle(x - 1., 0., 2., f64::from(height.max(0)));
    let _ = c.fill();
}
fn marker_at(times: &[f64], x: f64, y: f64, width: i32, height: i32, duration: f64) -> Option<f64> {
    if width <= 2 * KEY_INSET
        || height <= 0
        || !x.is_finite()
        || !y.is_finite()
        || !duration.is_finite()
        || duration <= 0.
    {
        return None;
    }
    times
        .iter()
        .copied()
        .min_by(|a, b| {
            (graph_x(*a, width, duration) - x)
                .abs()
                .total_cmp(&(graph_x(*b, width, duration) - x).abs())
        })
        .filter(|t| {
            (graph_x(*t, width, duration) - x).abs() + (y - f64::from(height) * 0.5).abs() <= 7.
        })
}
#[derive(Clone, Copy)]
enum LaneAction {
    SelectChannel,
    SelectTime(f64),
    SelectKey(f64),
    Insert(f64),
    Move { from: f64, to: f64 },
}
type LaneEdit =
    Rc<dyn Fn(&str, AnimationProperty, &m2m_document::AnimationDocument, u64, LaneAction)>;
type TimelineSeek = Rc<dyn Fn(&m2m_document::AnimationDocument, u64, f64, bool) -> Option<u64>>;
type InspectorWrite = Rc<dyn Fn(Option<(usize, f64)>, Option<Interpolation>)>;
fn timeline_generation(state: &Editor, expected: &m2m_document::AnimationDocument) -> Option<u64> {
    (!state.rig_change_pending
        && !state.gui_previewing
        && state.agent.is_none()
        && state
            .draft
            .as_ref()
            .is_some_and(|d| d.document() == expected))
    .then_some(state.generation)
}
fn tick_text(t: f64) -> String {
    let text = format!("{t:.2}");
    format!("{}s", text.trim_end_matches('0').trim_end_matches('.'))
}
fn redraw_playhead(timeline: &gtk::Grid) {
    let mut next = timeline.first_child();
    while let Some(w) = next {
        next = w.next_sibling();
        if w.is::<gtk::DrawingArea>() {
            w.queue_draw();
        }
    }
}
fn sync_timeline(timeline: &gtk::Grid, state: &Editor) {
    let Some(doc) = state.draft.as_ref().map(|d| d.document()) else {
        return;
    };
    if let Some(ruler) = timeline.child_at(1, 0) {
        ruler.queue_draw();
    }
    let selected = doc.bones.get(state.bone).map(|b| b.id.as_str());
    for (i, ch) in doc.channels.iter().enumerate() {
        let row = (i + 1) as i32;
        if let Some(label) = timeline.child_at(0, row) {
            if selected == Some(ch.bone_id.as_str()) && state.property == ch.property {
                label.add_css_class("seg-active");
            } else {
                label.remove_css_class("seg-active");
            }
        }
        if let Some(lane) = timeline.child_at(1, row) {
            lane.queue_draw();
        }
    }
}
type WeakRefresh = Rc<RefCell<Option<std::rc::Weak<dyn Fn()>>>>;
type TimelineCache = Rc<RefCell<Option<m2m_document::AnimationDocument>>>;
fn update_tree(
    state: &Rc<RefCell<Editor>>,
    tree: &gtk::StringList,
    bone_list: &gtk::ListBox,
    timeline: &gtk::Grid,
    revision: &gtk::Label,
    lane: (
        &LaneEdit,
        &TimelineCache,
        &TimelineSeek,
        &crate::app_state::Observations,
    ),
) {
    let (lane_edit, cache, seek, observations) = lane;
    let s = state.borrow();
    let Some(d) = &s.draft else {
        drop(s);
        tree.splice(0, tree.n_items(), &[]);
        *cache.borrow_mut() = None;
        while let Some(w) = timeline.first_child() {
            timeline.remove(&w);
        }
        while let Some(w) = bone_list.first_child() {
            bone_list.remove(&w);
        }
        revision.set_text("No open draft");
        return;
    };
    let selected = s.bone;
    let doc = d.document().clone();
    drop(s);
    let names = doc
        .bones
        .iter()
        .map(|b| b.display_name.as_str())
        .collect::<Vec<_>>();
    if tree.n_items() != names.len() as u32
        || names
            .iter()
            .enumerate()
            .any(|(i, n)| tree.string(i as u32).as_deref() != Some(*n))
    {
        tree.splice(0, tree.n_items(), &names);
        while let Some(w) = bone_list.first_child() {
            bone_list.remove(&w);
        }
        for name in names {
            let item = label(name, "anim-name");
            item.set_margin_top(3);
            item.set_margin_bottom(3);
            item.set_margin_start(5);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&item));
            bone_list.append(&row);
        }
    }
    let selected_row = i32::try_from(selected)
        .ok()
        .and_then(|i| bone_list.row_at_index(i));
    bone_list.select_row(selected_row.as_ref());
    revision.set_text(&format!(
        "Revision {} · {} tracks · GUI editing",
        doc.revision,
        doc.channels.len()
    ));
    if cache.borrow().as_ref() == Some(&doc) {
        sync_timeline(timeline, &state.borrow());
        return;
    }
    while let Some(w) = timeline.first_child() {
        timeline.remove(&w);
    }
    let duration = doc.clip.duration_seconds;
    // One immutable exact document witness shared by all callbacks; old lane
    // callbacks cannot edit a newly created same-revision/same-rig document.
    let expected = Rc::new(doc.clone());
    let corner = label("Channels", "status-text");
    corner.set_width_request(140);
    timeline.attach(&corner, 0, 0, 1, 1);
    let ruler = gtk::DrawingArea::new();
    ruler.set_hexpand(true);
    ruler.set_content_width(170);
    ruler.set_content_height(28);
    ruler.set_tooltip_text(Some("Drag time ruler to scrub the actual pose"));
    let ticks = ruler_ticks(duration)
        .into_iter()
        .map(|t| (t, tick_text(t)))
        .collect::<Vec<_>>();
    let a = state.clone();
    ruler.set_draw_func(move |_, c, w, h| {
        c.set_source_rgb(0.14, 0.17, 0.23);
        let _ = c.paint();
        if w <= KEY_INSET * 2 {
            return;
        }
        c.set_font_size(10.);
        let Some((_, end_text)) = ticks.last() else {
            return;
        };
        let end_x = graph_x(duration, w, duration);
        let end_width = c.text_extents(end_text).map_or(0., |e| e.width());
        let end_label_left = (end_x - end_width - 2.).max(0.);
        let mut last_pixel = None;
        let mut last_label_right = -1.;
        for (t, text) in &ticks {
            let x = graph_x(*t, w, duration);
            // Preserve exact tick coordinates, but overlapping subpixel
            // strokes and unreadable text are not painted thousands of times.
            let pixel = x.round() as i32;
            if last_pixel != Some(pixel) {
                c.set_source_rgb(0.45, 0.49, 0.56);
                c.rectangle(x, 0., 1., f64::from(h));
                let _ = c.fill();
                last_pixel = Some(pixel);
            }
            if *t == duration {
                c.set_source_rgb(0.84, 0.87, 0.91);
                c.move_to(end_label_left, 12.);
                let _ = c.show_text(text);
            } else if x + 2. > last_label_right && x + 2. < end_label_left {
                let width = c.text_extents(text).map_or(0., |e| e.width());
                if x + 2. + width + 3. < end_label_left {
                    c.set_source_rgb(0.84, 0.87, 0.91);
                    c.move_to(x + 2., 12.);
                    let _ = c.show_text(text);
                    last_label_right = x + 2. + width + 3.;
                }
            }
        }
        draw_playhead(c, w, h, duration, a.borrow().time);
    });
    let click = gtk::GestureClick::new();
    click.set_button(1);
    let area = ruler.downgrade();
    let at = seek.clone();
    let witness = expected.clone();
    let a = state.clone();
    click.connect_pressed(move |_, _, x, _| {
        let generation = timeline_generation(&a.borrow(), &witness);
        if let (Some(g), Some(area)) = (generation, area.upgrade()) {
            if let Some(t) = graph_time(x, area.width(), duration) {
                at(&witness, g, t, false);
            }
        }
    });
    ruler.add_controller(click);
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    let origin = Rc::new(Cell::new(None::<(f64, u64)>));
    let initial = origin.clone();
    let area = ruler.downgrade();
    let at = seek.clone();
    let obs = observations.clone();
    let a = state.clone();
    let witness = expected.clone();
    drag.connect_drag_begin(move |gesture, x, _| {
        let g = timeline_generation(&a.borrow(), &witness);
        let Some(g) = g else {
            gesture.set_state(gtk::EventSequenceState::Denied);
            return;
        };
        if let Some(area) = area.upgrade() {
            if let Some(t) = graph_time(x, area.width(), duration) {
                if let Some(next) = at(&witness, g, t, true) {
                    initial.set(Some((x, next)));
                    obs.pointer("New Animation", "timeline-ruler", true);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            }
        }
    });
    let pos = origin.clone();
    let area = ruler.downgrade();
    let at = seek.clone();
    let witness = expected.clone();
    let obs = observations.clone();
    drag.connect_drag_update(move |_, dx, _| {
        if let (Some((x, g)), Some(area)) = (pos.get(), area.upgrade()) {
            if let Some(t) = graph_time(x + dx, area.width(), duration) {
                if let Some(next) = at(&witness, g, t, true) {
                    pos.set(Some((x, next)));
                } else {
                    pos.set(None);
                    obs.pointer("New Animation", "timeline-ruler", false);
                }
            }
        }
    });
    let pos = origin.clone();
    let area = ruler.downgrade();
    let at = seek.clone();
    let obs = observations.clone();
    let witness = expected.clone();
    drag.connect_drag_end(move |_, dx, _| {
        obs.pointer("New Animation", "timeline-ruler", false);
        if let (Some((x, g)), Some(area)) = (pos.take(), area.upgrade()) {
            if let Some(t) = graph_time(x + dx, area.width(), duration) {
                at(&witness, g, t, false);
            }
        }
    });
    let obs = observations.clone();
    drag.connect_cancel(move |_, _| {
        origin.set(None);
        obs.pointer("New Animation", "timeline-ruler", false);
    });
    ruler.add_controller(drag);
    timeline.attach(&ruler, 1, 0, 1, 1);
    if doc.channels.is_empty() {
        let hint = label(
            "No keyframes yet — select a bone and click + Keyframe.",
            "status-text",
        );
        hint.set_wrap(true);
        timeline.attach(&hint, 0, 1, 2, 1);
    }
    for (row, channel) in doc.channels.iter().enumerate() {
        let row = (row + 1) as i32;
        let name = doc
            .bones
            .iter()
            .find(|b| b.id == channel.bone_id)
            .map(|b| b.display_name.as_str())
            .unwrap_or("Unknown");
        let text = format!("{name} · {:?}", channel.property);
        let l = button(&text, "tool-btn");
        l.set_width_request(140);
        l.set_tooltip_text(Some(&text));
        if let Some(label) = l.child().and_downcast::<gtk::Label>() {
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(22);
        }
        let id = channel.bone_id.clone();
        let property = channel.property;
        let edit = lane_edit.clone();
        let witness = expected.clone();
        let a = state.clone();
        l.connect_clicked(move |_| {
            let g = timeline_generation(&a.borrow(), &witness);
            if let Some(g) = g {
                edit(&id, property, &witness, g, LaneAction::SelectChannel);
            }
        });
        timeline.attach(&l, 0, row, 1, 1);
        let keys = gtk::DrawingArea::new();
        keys.set_hexpand(true);
        keys.set_content_width(170);
        keys.set_content_height(28);
        keys.set_focusable(true);
        keys.set_tooltip_text(Some("Click to select/seek; double-click inserts; drag a diamond; keyboard Left/Right selects keys"));
        let times = channel
            .keyframes
            .iter()
            .map(|k| k.time_seconds)
            .collect::<Vec<_>>();
        let ghost = Rc::new(Cell::new(None::<(f64, f64)>));
        let draw_ghost = ghost.clone();
        let draw_times = times.clone();
        let id = channel.bone_id.clone();
        let a = state.clone();
        keys.set_draw_func(move |_, c, w, h| {
            let y = f64::from(h) * 0.5;
            let s = a.borrow();
            let selected = s
                .draft
                .as_ref()
                .and_then(|d| d.document().bones.get(s.bone))
                .is_some_and(|b| b.id == id)
                && s.property == property;
            if selected {
                c.set_source_rgba(0.29, 0.56, 0.85, 0.18);
                c.rectangle(0., 0., f64::from(w.max(0)), f64::from(h.max(0)));
                let _ = c.fill();
            }
            c.set_source_rgb(0.18, 0.22, 0.29);
            c.rectangle(
                f64::from(KEY_INSET),
                y - 1.,
                f64::from((w - 2 * KEY_INSET).max(0)),
                2.,
            );
            let _ = c.fill();
            for &time in &draw_times {
                let t = draw_ghost
                    .get()
                    .filter(|(from, _)| (*from - time).abs() < 1e-6)
                    .map_or(time, |(_, to)| to);
                let is_selected =
                    selected && s.selected_key_time.is_some_and(|v| (v - time).abs() < 1e-6);
                if is_selected {
                    c.set_source_rgb(1., 0.82, 0.40);
                } else {
                    c.set_source_rgb(0.55, 0.72, 0.94);
                }
                let x = graph_x(t, w, duration);
                c.move_to(x, y - 5.);
                c.line_to(x + 5., y);
                c.line_to(x, y + 5.);
                c.line_to(x - 5., y);
                c.close_path();
                let _ = c.fill_preserve();
                if is_selected {
                    c.set_source_rgb(1., 0.95, 0.77);
                } else {
                    c.set_source_rgb(0.86, 0.92, 1.);
                }
                let _ = c.stroke();
            }
            draw_playhead(c, w, h, duration, s.time);
        });
        let lane = keys.downgrade();
        let id = channel.bone_id.clone();
        let edit = lane_edit.clone();
        let click_times = times.clone();
        let gesture = gtk::GestureClick::new();
        gesture.set_button(1);
        let witness = expected.clone();
        let a = state.clone();
        let click_generation = Rc::new(Cell::new(None::<u64>));
        let pressed = click_generation.clone();
        gesture.connect_pressed(move |_, _, _, _| {
            pressed.set(timeline_generation(&a.borrow(), &witness));
        });
        let witness = expected.clone();
        gesture.connect_released(move |_, count, x, y| {
            // A claimed marker drag handles its own selection/move. An
            // unrelated revision or cursor change after pointerdown is stale.
            let Some(g) = click_generation.take() else {
                return;
            };
            let Some(lane) = lane.upgrade() else {
                return;
            };
            if let Some(key) = marker_at(&click_times, x, y, lane.width(), lane.height(), duration)
            {
                edit(&id, property, &witness, g, LaneAction::SelectKey(key));
            } else if let Some(t) = graph_time(x, lane.width(), duration) {
                if count == 2 {
                    edit(&id, property, &witness, g, LaneAction::Insert(t));
                } else if count == 1 {
                    edit(&id, property, &witness, g, LaneAction::SelectTime(t));
                }
            }
        });
        keys.add_controller(gesture);
        // Existing planner performs exactly one document mutation at drag release.
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        let start = Rc::new(Cell::new(None::<MarkerDrag>));
        let origin = start.clone();
        let lane = keys.downgrade();
        let hit_times = times.clone();
        let obs = observations.clone();
        let a = state.clone();
        let witness = expected.clone();
        drag.connect_drag_begin(move |gesture, x, y| {
            let g = timeline_generation(&a.borrow(), &witness);
            let Some(g) = g else {
                return;
            };
            let Some(lane) = lane.upgrade() else {
                return;
            };
            let hit = marker_at(&hit_times, x, y, lane.width(), lane.height(), duration);
            origin.set(hit.map(|from| MarkerDrag {
                from,
                pointer_x: x,
                width: lane.width(),
                generation: g,
                target: None,
            }));
            if hit.is_some() {
                obs.pointer("New Animation", "timeline-marker", true);
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        let lane = keys.downgrade();
        let pos = start.clone();
        let preview = ghost.clone();
        let at = seek.clone();
        let witness = expected.clone();
        let obs = observations.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            if let (Some(mut drag), Some(lane)) = (pos.get(), lane.upgrade()) {
                // A zero-displacement initial GTK drag update is not a
                // pointer move. Once moved, returning to the press point
                // still follows the installed absolute timeline mapping.
                if dx == 0. && dy == 0. && drag.target.is_none() {
                    return;
                }
                if let Some(t) = drag.move_target(dx, lane.width(), duration) {
                    if let Some(next) = at(&witness, drag.generation, t, true) {
                        drag.generation = next;
                        drag.target = Some(t);
                        pos.set(Some(drag));
                        preview.set(Some((drag.from, t)));
                    } else {
                        pos.set(None);
                        preview.set(None);
                        obs.pointer("New Animation", "timeline-marker", false);
                    }
                } else {
                    // Resizing changes the scale between screen displacement
                    // and key time. Refuse rather than moving to another key.
                    pos.set(None);
                    preview.set(None);
                    obs.pointer("New Animation", "timeline-marker", false);
                }
                lane.queue_draw();
            }
        });
        let lane = keys.downgrade();
        let edit = lane_edit.clone();
        let id = channel.bone_id.clone();
        let obs = observations.clone();
        let preview = ghost.clone();
        let pos = start.clone();
        let witness = expected.clone();
        drag.connect_drag_end(move |_, _, _| {
            obs.pointer("New Animation", "timeline-marker", false);
            preview.set(None);
            let Some(drag) = pos.take() else {
                return;
            };
            let Some(lane) = lane.upgrade() else {
                return;
            };
            lane.queue_draw();
            if let Some(to) = drag.drop_time(lane.width()) {
                let from = drag.from;
                let action = if drag.target.is_some() && (to - from).abs() > 1e-4 {
                    LaneAction::Move { from, to }
                } else {
                    LaneAction::SelectKey(from)
                };
                edit(&id, property, &witness, drag.generation, action);
            }
        });
        let lane = keys.downgrade();
        let obs = observations.clone();
        drag.connect_cancel(move |_, _| {
            start.set(None);
            ghost.set(None);
            obs.pointer("New Animation", "timeline-marker", false);
            if let Some(lane) = lane.upgrade() {
                lane.queue_draw();
            }
        });
        keys.add_controller(drag);
        let keyboard = gtk::EventControllerKey::new();
        let a = state.clone();
        let edit = lane_edit.clone();
        let id = channel.bone_id.clone();
        let witness = expected.clone();
        keyboard.connect_key_pressed(move |_, key, _, _| {
            let s = a.borrow();
            let Some(g) = timeline_generation(&s, &witness) else {
                return glib::Propagation::Proceed;
            };
            let cursor = s.time;
            let selected = s
                .draft
                .as_ref()
                .and_then(|d| d.document().bones.get(s.bone))
                .is_some_and(|b| b.id == id)
                && s.property == property;
            let t = if selected {
                s.selected_key_time.unwrap_or(cursor)
            } else {
                cursor
            };
            let target = match key {
                gdk::Key::Left => times
                    .iter()
                    .rev()
                    .copied()
                    .find(|x| *x < t - 1e-6)
                    .or_else(|| times.first().copied()),
                gdk::Key::Right => times
                    .iter()
                    .copied()
                    .find(|x| *x > t + 1e-6)
                    .or_else(|| times.last().copied()),
                gdk::Key::Return | gdk::Key::space => times
                    .iter()
                    .copied()
                    .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())),
                _ => return glib::Propagation::Proceed,
            };
            drop(s);
            if let Some(target) = target {
                edit(&id, property, &witness, g, LaneAction::SelectKey(target));
            }
            glib::Propagation::Stop
        });
        keys.add_controller(keyboard);
        timeline.attach(&keys, 1, row, 1, 1);
    }
    sync_timeline(timeline, &state.borrow());
    *cache.borrow_mut() = Some(doc);
}
pub struct AuthorView {
    pub root: gtk::Box,
    pub authority: AuthorAuthority,
}
fn accepted_author_frame(
    s: &Editor,
    observations: &crate::app_state::Observations,
    dimensions: [u32; 2],
) -> Option<crate::app_state::PageObservation> {
    if s.agent.is_some()
        || s.rig_change_pending
        || s.playing
        || s.gui_previewing
        || s.accepted != Some(s.generation)
        || s.draft.is_none()
        || observations.interacting("New Animation")
    {
        return None;
    }
    let accepted = observations.editor_frame(
        "New Animation",
        EditorFrameSource::AuthorDocument,
        EditorFrameView {
            generation: s.generation,
            time: s.time as f32,
            dimensions,
            yaw: s.yaw,
            pitch: s.pitch,
            zoom: s.zoom,
            pan: s.pan,
            camera_anchor: None,
            orthographic: s.orthographic,
            bones: s.bones,
        },
    )?;
    let expected_fingerprint = s.draft.as_ref()?.document().rig.fingerprint.clone();
    let actual = m2m_document::rig_identity_v1(&accepted.skeleton_type, &accepted.render.rest)
        .ok()?
        .fingerprint;
    (actual == expected_fingerprint).then_some(accepted)
}

pub fn build(
    assets: Arc<Assets>,
    status: gtk::Label,
    shared: crate::settings::SharedSettings,
    observations: crate::app_state::Observations,
    library: Option<Rc<AuthorLibrary>>,
    explore: ExploreAuthority,
) -> Result<AuthorView, String> {
    let initial = AuthorDraft::create(&assets, SkeletonType::Human, "New Animation", 2.5)?;
    let state = Rc::new(RefCell::new(Editor {
        draft: Some(initial),
        gui_draft: false,
        rig_change_pending: false,
        handoff: None,
        delegated: false,
        prior: None,
        agent: None,
        committed: false,
        revision_floor: 0,
        accepted: None,
        render_error: None,
        time: 0.,
        playing: false,
        gui_previewing: false,
        clock: Instant::now(),
        generation: 1,
        bone: 0,
        property: AnimationProperty::Quaternion,
        selected_key_time: None,
        gizmo_space: Space::Local,
        gizmo_dragging: false,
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
    pic.set_focusable(true);
    pic.set_can_shrink(true);
    pic.set_hexpand(true);
    pic.set_vexpand(true);
    overlay.set_child(Some(&pic));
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
            if s.rig_change_pending {
                return;
            }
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
        if s.rig_change_pending || s.gizmo_dragging {
            return;
        }
        s.yaw = yaw;
        s.pitch = pitch;
    });
    crate::workshop::attach_orientation_and_hints(&overlay, read, apply);
    center.append(&overlay);
    let pointer = Rc::new(RefCell::new(AuthorPointer::default()));
    let pan = gtk::GestureDrag::new();
    pan.set_button(2);
    let origin = Rc::new(Cell::new([0.; 2]));
    let o = origin.clone();
    let a = state.clone();
    let observe = observations.clone();
    pan.connect_drag_begin(move |gesture, _, _| {
        let s = a.borrow();
        if s.rig_change_pending || observe.interacting("New Animation") {
            gesture.set_state(gtk::EventSequenceState::Denied);
            return;
        }
        o.set(s.pan);
        observe.pointer("New Animation", "pan", true);
    });
    let a = state.clone();
    pan.connect_drag_update(move |_, x, y| {
        let mut s = a.borrow_mut();
        if s.rig_change_pending {
            return;
        }
        let p = origin.get();
        s.pan = [p[0] - x as f32 * 0.005, p[1] + y as f32 * 0.005];
    });
    let observe = observations.clone();
    pan.connect_drag_end(move |_, _, _| observe.pointer("New Animation", "pan", false));
    let observe = observations.clone();
    pan.connect_cancel(move |_, _| observe.pointer("New Animation", "pan", false));
    pic.add_controller(pan);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let a = state.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let mut s = a.borrow_mut();
        if s.rig_change_pending || s.gizmo_dragging {
            return glib::Propagation::Stop;
        }
        s.zoom = (s.zoom * (dy * 0.08).exp() as f32).clamp(0.15, 8.);
        glib::Propagation::Stop
    });
    pic.add_controller(scroll);
    split.set_start_child(Some(&center));
    let rail = gtk::Box::new(gtk::Orientation::Vertical, 4);
    rail.add_css_class("rail");
    rail.set_margin_start(5);
    rail.set_margin_end(5);
    rail.append(&label("New Animation", "panel-header"));
    let intro = label(
        "Author bone keyframes on the live rig, or copy tracks from an existing animation.",
        "status-text",
    );
    intro.set_wrap(true);
    rail.append(&intro);
    let setup = gtk::Grid::new();
    setup.set_column_spacing(8);
    setup.set_row_spacing(4);
    setup.set_hexpand(true);
    setup.attach(&label("Loaded rig", "status-text"), 0, 0, 1, 1);
    setup.attach(&label("Clip name", "status-text"), 0, 1, 1, 1);
    setup.attach(&label("Duration (seconds)", "status-text"), 0, 2, 1, 1);
    let name = gtk::Entry::new();
    name.set_text("New Animation");
    name.set_hexpand(true);
    setup.attach(&name, 1, 1, 1, 1);
    let list_names = assets
        .catalog
        .entries
        .iter()
        .map(|r| r.rig_display_name.as_str())
        .collect::<Vec<_>>();
    let families = assets
        .catalog
        .entries
        .iter()
        .map(|r| r.skeleton_type)
        .collect::<Vec<_>>();
    let rig = gtk::DropDown::from_strings(&list_names);
    rig.set_selected(
        families
            .iter()
            .position(|f| *f == SkeletonType::Human)
            .unwrap() as u32,
    );
    rig.set_hexpand(true);
    setup.attach(&rig, 1, 0, 1, 1);
    // Match installed input bounds and document validation (0.001–3600).
    // Keep the current native 2.5s initial clip default for existing gates.
    let duration = gtk::SpinButton::with_range(0.001, 3600., 0.1);
    duration.set_digits(3);
    duration.set_value(2.5);
    setup.attach(&duration, 1, 2, 1, 1);
    rail.append(&setup);
    rail.append(&label("Creation mode", "panel-header"));
    let scratch = gtk::CheckButton::with_label("From scratch");
    let existing = gtk::CheckButton::with_label("From existing animation");
    existing.set_group(Some(&scratch));
    scratch.set_active(true);
    let creation = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    creation.append(&scratch);
    creation.append(&existing);
    rail.append(&creation);
    let source_names = gtk::StringList::new(&[]);
    let source = gtk::DropDown::new(Some(source_names.clone()), None::<gtk::Expression>);
    source.set_enable_search(true);
    source.set_visible(false);
    rail.append(&source);
    let source_ids = Rc::new(RefCell::new(Vec::<String>::new()));
    let refresh_source: Rc<dyn Fn()> = {
        let assets = assets.clone();
        let families = families.clone();
        let source_names = source_names.clone();
        let source = source.clone();
        let ids = source_ids.clone();
        let rig = rig.clone();
        let st = status.clone();
        Rc::new(move || {
            let Some(f) = families.get(rig.selected() as usize) else {
                return;
            };
            match assets.clips(*f, m2m_rig_catalog::PreviewTheme::Dark) {
                Ok(clips) => {
                    *ids.borrow_mut() = clips.iter().map(|c| c.id.clone()).collect();
                    let labels = clips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>();
                    source_names.splice(0, source_names.n_items(), &labels);
                    source.set_selected(if labels.is_empty() {
                        gtk::INVALID_LIST_POSITION
                    } else {
                        0
                    });
                }
                Err(e) => {
                    ids.borrow_mut().clear();
                    source_names.splice(0, source_names.n_items(), &[]);
                    st.set_text(&e);
                }
            }
        })
    };
    refresh_source();
    let update = refresh_source.clone();
    rig.connect_selected_notify(move |_| update());
    let source_widget = source.clone();
    let duration_widget = duration.clone();
    existing.connect_toggled(move |b| {
        source_widget.set_visible(b.is_active());
        duration_widget.set_sensitive(!b.is_active());
    });
    let create = button("Create new animation", "btn-primary");
    rail.append(&create);
    let reclaim = button("Take control of agent draft", "tool-btn");
    reclaim.set_visible(false);
    rail.append(&reclaim);
    let handoff = button("Allow one MCP session to edit", "tool-btn");
    rail.append(&handoff);
    rail.append(&label("Clip editor", "panel-header"));
    let rev = label("", "status-text");
    rail.append(&rev);
    let playbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let play = button("▶", "seg-active");
    let stop = button("■", "tool-btn");
    let preview = button("Preview draft", "tool-btn");
    let time = label("0 / 2.5s", "status-text");
    playbar.append(&play);
    playbar.append(&stop);
    playbar.append(&preview);
    playbar.append(&time);
    rail.append(&playbar);
    let add = button("+ Keyframe", "btn-primary");
    let remove = button("− Keyframe", "tool-btn");
    let key_tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    key_tools.append(&add);
    key_tools.append(&remove);
    let key_hint = label(
        "Select a bone, scrub, then + Keyframe (or double-click a lane).",
        "status-text",
    );
    key_hint.set_wrap(true);
    key_hint.set_hexpand(true);
    key_tools.append(&key_hint);
    rail.append(&key_tools);
    let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 2.5, 0.001);
    slider.set_draw_value(false);
    rail.append(&slider);
    let timeline = gtk::Grid::new();
    timeline.set_column_spacing(4);
    timeline.set_row_spacing(0);
    timeline.set_hexpand(true);
    let timeline_scroll = gtk::ScrolledWindow::new();
    timeline_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    // Installed lanes have a bounded 16.5rem viewport. Let short native
    // documents compact rather than reserve surplus vertical space.
    timeline_scroll.set_min_content_height(110);
    timeline_scroll.set_max_content_height(264);
    timeline_scroll.set_propagate_natural_height(true);
    timeline_scroll.set_vexpand(false);
    timeline_scroll.set_child(Some(&timeline));
    rail.append(&timeline_scroll);
    rail.append(&label("Bone editing", "panel-header"));
    let who = label("", "status-text");
    rail.append(&who);
    let tree = gtk::StringList::new(&[]);
    let filter = gtk::SearchEntry::new();
    filter.set_placeholder_text(Some("Filter bones by name"));
    rail.append(&filter);
    let bone_list = gtk::ListBox::new();
    bone_list.set_selection_mode(gtk::SelectionMode::Single);
    let bone_scroll = gtk::ScrolledWindow::new();
    bone_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    bone_scroll.set_min_content_height(84);
    bone_scroll.set_max_content_height(112);
    bone_scroll.set_propagate_natural_height(true);
    bone_scroll.set_child(Some(&bone_list));
    rail.append(&bone_scroll);
    let filter_query = Rc::new(RefCell::new(String::new()));
    let q = filter_query.clone();
    bone_list.set_filter_func(move |row| {
        row.child()
            .and_downcast::<gtk::Label>()
            .is_some_and(|l| l.text().to_lowercase().contains(q.borrow().as_str()))
    });
    let list = bone_list.clone();
    filter.connect_search_changed(move |entry| {
        *filter_query.borrow_mut() = entry.text().to_lowercase();
        list.invalidate_filter();
    });
    let clear_bone = button("Clear bone selection", "tool-btn");
    rail.append(&clear_bone);
    let prop = gtk::DropDown::from_strings(&["Position", "Quaternion", "Scale"]);
    prop.set_selected(1);
    let transforms = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let mut transform_buttons = Vec::new();
    for (i, title) in ["Move", "Rotate", "Scale"].into_iter().enumerate() {
        let b = button(title, "tool-btn");
        let p = prop.clone();
        b.connect_clicked(move |_| p.set_selected(i as u32));
        transform_buttons.push((i, b.clone()));
        transforms.append(&b);
    }
    let mode_selector = prop.clone();
    transforms.add_tick_callback(move |_, _| {
        let selected = mode_selector.selected();
        for (i, b) in &transform_buttons {
            let on = selected == *i as u32;
            if on != b.has_css_class("tool-btn-on") {
                if on {
                    b.add_css_class("tool-btn-on");
                } else {
                    b.remove_css_class("tool-btn-on");
                }
            }
        }
        glib::ControlFlow::Continue
    });
    rail.append(&transforms);
    let space = gtk::DropDown::from_strings(&["Space: Local", "Space: World"]);
    space.set_selected(0);
    {
        let a = state.clone();
        space.connect_selected_notify(move |w| {
            let mut s = a.borrow_mut();
            if !s.rig_change_pending && !s.gizmo_dragging {
                s.gizmo_space = if w.selected() == 1 {
                    Space::World
                } else {
                    Space::Local
                };
            }
        });
    }
    rail.append(&space);
    rail.append(&label("Local transform values", "status-text"));
    rail.append(&prop);
    let values = [
        gtk::SpinButton::with_range(-1000., 1000., 0.01),
        gtk::SpinButton::with_range(-1000., 1000., 0.01),
        gtk::SpinButton::with_range(-1000., 1000., 0.01),
        gtk::SpinButton::with_range(-1000., 1000., 0.01),
    ];
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 3);
    for (i, spin) in values.iter().enumerate() {
        spin.set_digits(4);
        spin.set_increments(0.001, 0.01);
        spin.set_hexpand(true);
        spin.set_tooltip_text(Some(["X", "Y", "Z", "W"][i]));
        spin.set_width_chars(7);
        let axis = gtk::Box::new(gtk::Orientation::Vertical, 2);
        axis.set_hexpand(true);
        axis.append(&label(["X", "Y", "Z", "W"][i], "status-text"));
        axis.append(spin);
        row.append(&axis);
    }
    rail.append(&row);
    let mode = gtk::DropDown::from_strings(&["linear", "step", "slerp"]);
    let interpolation_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    interpolation_row.append(&label("Interpolation", "status-text"));
    mode.set_hexpand(true);
    interpolation_row.append(&mode);
    rail.append(&interpolation_row);
    let undo = button("Undo", "tool-btn");
    let redo = button("Redo", "tool-btn");
    let edits = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    for b in [&undo, &redo] {
        edits.append(b);
    }
    rail.append(&edits);
    rail.append(&label("Document actions", "panel-header"));
    let export = button("Export full model GLB", "btn-primary");
    rail.append(&export);
    let document_tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let export_json = button("Export JSON", "tool-btn");
    let import_json = button("Import document", "tool-btn");
    let cancel = button("Cancel draft", "tool-btn");
    for b in [&export_json, &import_json, &cancel] {
        document_tools.append(b);
    }
    rail.append(&document_tools);
    let save_clip = button("Save clip to library", "btn-primary");
    rail.append(&save_clip);
    rail.append(&label("Saved clips", "panel-header"));
    let saved_hint = label("Saved clips appear in Explore. Only user/MCP clips can be deleted; bundled animations are protected.", "status-text");
    saved_hint.set_wrap(true);
    rail.append(&saved_hint);
    let saved_list = gtk::Box::new(gtk::Orientation::Vertical, 3);
    let saved_scroll = gtk::ScrolledWindow::new();
    saved_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    saved_scroll.set_min_content_height(56);
    saved_scroll.set_max_content_height(128);
    saved_scroll.set_propagate_natural_height(true);
    saved_scroll.set_child(Some(&saved_list));
    rail.append(&saved_scroll);
    let sw = gtk::ScrolledWindow::new();
    sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sw.set_child(Some(&rail));
    sw.set_min_content_width(430);
    split.set_end_child(Some(&sw));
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
    let updating = Rc::new(Cell::new(false));
    let inspector_time = Rc::new(Cell::new(None::<f64>));
    // Weak reference avoids a refresh -> lane callback -> refresh cycle.
    let lane_refresh: WeakRefresh = Rc::new(RefCell::new(None));
    let timeline_cache: TimelineCache = Rc::new(RefCell::new(None));
    let timeline_seek: TimelineSeek = {
        let a = state.clone();
        let handle = lane_refresh.clone();
        Rc::new(move |expected, generation, time, light| {
            let mut s = a.borrow_mut();
            if timeline_generation(&s, expected) != Some(generation) {
                return None;
            }
            let d = s.draft.as_ref()?;
            let time = time.clamp(0., d.document().clip.duration_seconds);
            if s.time != time {
                s.time = time;
                s.generation = s.generation.wrapping_add(1);
            }
            let next = s.generation;
            drop(s);
            if !light {
                if let Some(change) = handle.borrow().as_ref().and_then(|r| r.upgrade()) {
                    change();
                }
            }
            Some(next)
        })
    };
    let lane_edit: LaneEdit = {
        let a = state.clone();
        let handle = lane_refresh.clone();
        let st = status.clone();
        let prop = prop.clone();
        Rc::new(move |id, property, expected, generation, action| {
            let mut s = a.borrow_mut();
            if timeline_generation(&s, expected) != Some(generation) {
                st.set_text("Timeline changed; stale gesture refused");
                return;
            }
            let Some(d) = s.draft.as_mut() else {
                return;
            };
            let Some(index) = d.document().bones.iter().position(|b| b.id == id) else {
                return;
            };
            let result = match action {
                LaneAction::SelectChannel => Ok((None, None, "Selected channel")),
                LaneAction::SelectTime(time) => Ok((Some(time), None, "Selected channel")),
                LaneAction::SelectKey(time) => {
                    let keys = d
                        .document()
                        .channels
                        .iter()
                        .find(|c| c.bone_id == id && c.property == property)
                        .map(|c| c.keyframes.as_slice())
                        .unwrap_or_default();
                    match m2m_document::keyframe_editor::selected_key(keys, Some(time)) {
                        Ok(Some(key)) => Ok((
                            Some(key.time_seconds),
                            Some(key.time_seconds),
                            "Selected keyframe",
                        )),
                        _ => Err("Selected keyframe changed".into()),
                    }
                }
                LaneAction::Insert(time) => d
                    .insert_sampled_keyframe(id, property, time)
                    .map(|()| (Some(time), Some(time), "Keyframe written")),
                LaneAction::Move { from, to } => d
                    .move_timeline_keyframe(id, property, from, to)
                    .map(|time| (Some(time), Some(time), "Keyframe moved")),
            };
            match result {
                Ok((time, selected_key, message)) => {
                    let mutated = matches!(action, LaneAction::Insert(_) | LaneAction::Move { .. });
                    if mutated {
                        s.gui_edit();
                    }
                    s.bone = index;
                    s.property = property;
                    s.selected_key_time = selected_key;
                    if let Some(time) = time {
                        let changed = s.time != time || mutated;
                        s.time = time;
                        if changed {
                            s.generation = s.generation.wrapping_add(1);
                        }
                    } else if mutated {
                        s.generation = s.generation.wrapping_add(1);
                    }
                    drop(s);
                    prop.set_selected(match property {
                        AnimationProperty::Position => 0,
                        AnimationProperty::Quaternion => 1,
                        AnimationProperty::Scale => 2,
                    });
                    if let Some(change) = handle.borrow().as_ref().and_then(|r| r.upgrade()) {
                        change();
                    }
                    st.set_text(message);
                }
                Err(e) => st.set_text(&e),
            }
        })
    };
    let refresh: Rc<dyn Fn()> = {
        let a = state.clone();
        let t = tree.clone();
        let list = bone_list.clone();
        let tl = timeline.clone();
        let r = rev.clone();
        let sl = slider.clone();
        let v = values.clone();
        let who = who.clone();
        let undo = undo.clone();
        let redo = redo.clone();
        let create = create.clone();
        let add = add.clone();
        let remove = remove.clone();
        let reclaim = reclaim.clone();
        let handoff = handoff.clone();
        let export_json = export_json.clone();
        let import_json = import_json.clone();
        let cancel = cancel.clone();
        let export = export.clone();
        let save_clip = save_clip.clone();
        let store_available = library.is_some();
        let updating = updating.clone();
        let lane_edit = lane_edit.clone();
        let timeline_seek = timeline_seek.clone();
        let timeline_obs = observations.clone();
        let timeline_cache = timeline_cache.clone();
        let play = play.clone();
        let stop = stop.clone();
        let preview = preview.clone();
        let mode = mode.clone();
        let inspector_time = inspector_time.clone();
        let rig = rig.clone();
        let space = space.clone();
        Rc::new(move || {
            updating.set(true);
            update_tree(
                &a,
                &t,
                &list,
                &tl,
                &r,
                (&lane_edit, &timeline_cache, &timeline_seek, &timeline_obs),
            );
            update_values(&a, &v, &who, &sl, &mode, &inspector_time);
            updating.set(false);
            let s = a.borrow();
            let agent = s.agent.is_some();
            let busy = agent || s.rig_change_pending || s.gizmo_dragging;
            rig.set_sensitive(!busy);
            space.set_sensitive(!busy);
            list.set_sensitive(!busy);
            sl.set_sensitive(!busy && !s.gui_previewing);
            let draft = s.draft.as_ref();
            let selected = draft.is_some_and(|d| s.bone < d.document().bones.len());
            let can_replace =
                !s.gui_draft && draft.is_none_or(|d| d.document().channels.is_empty());
            sync_handoff_button(&handoff, &s);
            create.set_sensitive(!busy && can_replace);
            import_json.set_sensitive(!busy && can_replace);
            export_json.set_sensitive(!s.rig_change_pending && draft.is_some());
            export.set_sensitive(!s.rig_change_pending && draft.is_some());
            save_clip.set_sensitive(
                store_available
                    && !busy
                    && draft.is_some_and(|d| !d.document().channels.is_empty()),
            );
            play.set_sensitive(!busy && !s.gui_previewing && s.gui_draft);
            stop.set_sensitive(!busy && !s.gui_previewing && s.gui_draft);
            preview.set_sensitive(!busy && s.gui_draft);
            preview.set_label(if s.gui_previewing {
                "Stop preview"
            } else {
                "Preview draft"
            });
            cancel.set_sensitive(!busy && draft.is_some());
            for spin in &v {
                spin.set_sensitive(!busy && !s.gui_previewing && selected && s.gui_draft);
            }
            mode.set_sensitive(!busy && !s.gui_previewing && selected && s.gui_draft);
            add.set_sensitive(!busy && !s.gui_previewing && selected);
            remove.set_sensitive(!busy && !s.gui_previewing && selected);
            undo.set_sensitive(false);
            redo.set_sensitive(false);
            reclaim.set_visible(agent);
            if let Some(d) = draft {
                undo.set_sensitive(!busy && !s.gui_previewing && d.can_undo());
                redo.set_sensitive(!busy && !s.gui_previewing && d.can_redo());
                if agent {
                    r.set_text(&format!(
                        "Revision {} · {} tracks · MCP editing",
                        d.document().revision,
                        d.document().channels.len()
                    ));
                }
            }
        })
    };
    // One left-pointer authority: an actual source picker hit claims the
    // gizmo; otherwise preserve installed pointer-down bone selection/orbit.
    let left = gtk::GestureDrag::new();
    left.set_button(1);
    {
        let a = state.clone();
        let pointers = pointer.clone();
        let observe = observations.clone();
        let picture = pic.clone();
        let changed = refresh.clone();
        let st = status.clone();
        left.connect_drag_begin(move |gesture, x, y| {
            if a.borrow().rig_change_pending || observe.interacting("New Animation") {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            let scale = f64::from(picture.scale_factor().max(1));
            let dimensions = author_dimensions(&picture);
            let screen = [x * scale, y * scale];
            let begin = (|| -> Result<Option<ActiveAuthorGesture>, String> {
                let s = a.borrow();
                if !s.accepts_gesture() || picture.width() <= 32 || picture.height() <= 32 {
                    return Ok(None);
                }
                let Some(frame) = visible_author_frame_for_input(&s, &observe, dimensions) else {
                    if idle_overlay(&s, None).is_some() {
                        return Err("Wait for the current author view before dragging".into());
                    }
                    return Ok(None);
                };
                let draft = s.draft.as_ref().ok_or("Author draft closed")?;
                let native = NativeAuthorFrame::from_accepted(draft, &frame)?;
                let Some(axis) = pick_accepted_overlay(&s, &frame, screen)? else {
                    return Ok(None);
                };
                let batch = frame
                    .render
                    .author_overlay
                    .as_ref()
                    .ok_or("Missing accepted gizmo")?;
                let context = s.gesture_context();
                native.editable_bone(context.bone)?;
                let witness = EditWitness::capture(draft, context)?;
                let mut driver = GestureDriver::new(AuthorGestureHost {
                    state: a.clone(),
                    witness: witness.clone(),
                });
                driver
                    .begin_picked(PickedBegin {
                        selected_bone: context.bone,
                        screen,
                        generation: context.generation,
                        bones: &native.bones,
                        cam: &native.camera,
                        ray_camera: &native.ray_camera,
                        mode: context.mode,
                        space: s.gizmo_space,
                        axis,
                        snap: None,
                        limits: None,
                    })
                    .map_err(|e| format!("Gizmo refused: {e:?}"))?;
                let mut request = batch.request.clone();
                request.axis = Some(axis);
                request.dragging = true;
                request.world_position_start = batch.world_position;
                request.world_quaternion_start = batch.world_quaternion;
                request.rotation_axis = [0.; 3];
                Ok(Some(ActiveAuthorGesture {
                    driver,
                    witness,
                    view: native.receipt.requested,
                    request,
                    screen_start: screen,
                    scale_factor: scale,
                    preview: None,
                }))
            })();
            match begin {
                Ok(Some(active)) => {
                    a.borrow_mut().gizmo_dragging = true;
                    pointers.borrow_mut().gesture = Some(active);
                    observe.pointer("New Animation", "gizmo", true);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    picture.grab_focus();
                    changed();
                }
                Ok(None) => {
                    // Same exact G2 canvas-NDC selection as before. Root
                    // rejection remains in NativeAuthorFrame::pick_bone.
                    let mut s = a.borrow_mut();
                    let picked =
                        if s.accepts_gesture() && picture.width() > 32 && picture.height() > 32 {
                            visible_author_frame_for_input(&s, &observe, dimensions)
                                .and_then(|frame| {
                                    NativeAuthorFrame::from_accepted(s.draft.as_ref()?, &frame).ok()
                                })
                                .and_then(|native| native.pick_bone(screen))
                        } else {
                            None
                        };
                    let selected = picked.is_some_and(|index| {
                        if s.bone == index {
                            false
                        } else {
                            s.bone = index;
                            s.selected_key_time = None;
                            true
                        }
                    });
                    pointers.borrow_mut().orbit = Some((s.yaw, s.pitch));
                    drop(s);
                    if selected {
                        changed();
                    }
                    // Orbit becomes active only once there is real movement.
                    // This preserves click-to-select without a false busy flag.
                }
                Err(e) => {
                    st.set_text(&e);
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
    }
    {
        let a = state.clone();
        let pointers = pointer.clone();
        let observe = observations.clone();
        let picture = pic.clone();
        let changed = refresh.clone();
        let st = status.clone();
        left.connect_drag_update(move |_, x, y| {
            let mut p = pointers.borrow_mut();
            if let Some(active) = p.gesture.as_mut() {
                let dims = author_dimensions(&picture);
                let scale = f64::from(picture.scale_factor().max(1));
                let result = (|| -> Result<(), String> {
                    let s = a.borrow();
                    active.check(&s, dims, scale)?;
                    let event = GestureEvent::Update {
                        screen: [
                            active.screen_start[0] + x * scale,
                            active.screen_start[1] + y * scale,
                        ],
                        generation: s.generation,
                    };
                    let output = active
                        .driver
                        .feed(event)
                        .map_err(|e| format!("Gizmo update refused: {e:?}"))?;
                    if let Some(edit) = output.pending {
                        active.preview = Some(active.witness.preview_value(
                            s.draft.as_ref().ok_or("Author draft closed")?,
                            s.gesture_context(),
                            edit,
                        )?);
                    }
                    active.request.rotation_axis = active.driver.rotation_axis();
                    Ok(())
                })();
                if let Err(e) = result {
                    drop(p);
                    cancel_author_pointer(&pointers, &a, &observe);
                    changed();
                    st.set_text(&e);
                }
            } else if let Some((yaw, pitch)) = p.orbit {
                let mut s = a.borrow_mut();
                if !s.rig_change_pending && !s.gizmo_dragging {
                    observe.pointer("New Animation", "orbit", true);
                    s.yaw = yaw - x as f32 * 0.006;
                    s.pitch = (pitch + y as f32 * 0.006).clamp(-1.565, 1.565);
                    p.hover = None;
                }
            }
        });
    }
    {
        let a = state.clone();
        let pointers = pointer.clone();
        let observe = observations.clone();
        let picture = pic.clone();
        let changed = refresh.clone();
        let st = status.clone();
        left.connect_drag_end(move |_, _, _| {
            let active = pointers.borrow_mut().gesture.take();
            if let Some(mut active) = active {
                let result = {
                    let s = a.borrow();
                    active
                        .check(
                            &s,
                            author_dimensions(&picture),
                            f64::from(picture.scale_factor().max(1)),
                        )
                        .map(|()| s.generation)
                }
                .and_then(|generation| {
                    active
                        .driver
                        .feed(GestureEvent::End { generation })
                        .map_err(|e| format!("Gizmo commit refused: {e:?}"))
                });
                match result {
                    Ok(outcome) if outcome.committed => st.set_text("Gizmo keyframe written"),
                    Ok(_) => st.set_text("Gizmo gesture ended without an edit"),
                    Err(e) => {
                        let _ = active.driver.feed(GestureEvent::Cancel);
                        st.set_text(&e);
                    }
                }
                cancel_author_pointer(&pointers, &a, &observe);
                changed();
            } else {
                cancel_author_pointer(&pointers, &a, &observe);
            }
        });
    }
    {
        let a = state.clone();
        let pointers = pointer.clone();
        let observe = observations.clone();
        let changed = refresh.clone();
        left.connect_cancel(move |_, _| {
            cancel_author_pointer(&pointers, &a, &observe);
            changed();
        });
    }
    pic.add_controller(left);

    let motion = gtk::EventControllerMotion::new();
    {
        let a = state.clone();
        let pointers = pointer.clone();
        let observe = observations.clone();
        let picture = pic.clone();
        motion.connect_motion(move |_, x, y| {
            if pointers.borrow().gesture.is_some() || pointers.borrow().orbit.is_some() {
                return;
            }
            let s = a.borrow();
            let scale = f64::from(picture.scale_factor().max(1));
            if let Some(frame) =
                visible_author_frame_for_input(&s, &observe, author_dimensions(&picture))
            {
                let axis = pick_accepted_overlay(&s, &frame, [x * scale, y * scale])
                    .ok()
                    .flatten();
                pointers.borrow_mut().hover = axis;
            }
        });
    }
    {
        let pointers = pointer.clone();
        motion.connect_leave(move |_| {
            if pointers.borrow().gesture.is_none() {
                pointers.borrow_mut().hover = None;
            }
        });
    }
    pic.add_controller(motion);
    let escape = gtk::EventControllerKey::new();
    escape.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let a = state.clone();
        let pointers = pointer.clone();
        let observe = observations.clone();
        let changed = refresh.clone();
        escape.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape && pointers.borrow().gesture.is_some() {
                cancel_author_pointer(&pointers, &a, &observe);
                changed();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    root.add_controller(escape);
    *lane_refresh.borrow_mut() = Some(Rc::downgrade(&refresh));
    refresh();
    let saved_refresh = wire_saved_library(
        &saved_list,
        &save_clip,
        SavedUiContext {
            library: library.clone(),
            explore: explore.clone(),
            assets: assets.clone(),
            state: state.clone(),
            refresh: refresh.clone(),
            observations: observations.clone(),
            status: status.clone(),
            picker: rig.clone(),
        },
    );
    let authority = AuthorAuthority {
        state: state.clone(),
        assets: assets.clone(),
        refresh: refresh.clone(),
        observations: observations.clone(),
        status: status.clone(),
        rig_picker: rig.clone(),
        library,
        explore,
        saved_refresh,
    };
    let a = authority.clone();
    rig.connect_selected_notify(move |picker| {
        let Some(target) = a
            .assets
            .catalog
            .entries
            .get(picker.selected() as usize)
            .map(|e| e.skeleton_type)
        else {
            return;
        };
        let (family, generation, protected, blocked) = {
            let s = a.state.borrow();
            let Some(d) = s.draft.as_ref() else {
                return;
            };
            let Some(family) = SkeletonType::from_key(&d.document().rig.identifier) else {
                return;
            };
            (
                family,
                s.generation,
                s.gui_draft || !d.document().channels.is_empty() || d.can_undo() || d.can_redo(),
                s.agent.is_some() || s.rig_change_pending,
            )
        };
        // Already synchronized by accepted MCP/GUI transition or JSON open.
        if target == family {
            return;
        }
        let Some(index) = a
            .assets
            .catalog
            .entries
            .iter()
            .position(|e| e.skeleton_type == family)
        else {
            return;
        };
        picker.set_selected(index as u32);
        if blocked {
            a.status
                .set_text("Finish the current native editor operation before switching rigs");
            return;
        }
        if !protected {
            a.start_gui_rig_change(target, false);
            return;
        }
        let Some((dialog, answer)) = a.confirmation(
            "Switch rigs and discard the unfinished draft?",
            "Export it first if you want to keep it.",
        ) else {
            a.status
                .set_text("Visible owner confirmation is unavailable; draft retained");
            return;
        };
        let a = a.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            let Some(approved) = answer.get() else {
                return glib::ControlFlow::Continue;
            };
            dialog.close();
            if approved && a.state.borrow().generation == generation {
                a.start_gui_rig_change(target, true);
            } else {
                a.status.set_text("Rig change cancelled; draft retained");
            }
            glib::ControlFlow::Break
        });
    });
    let a = state.clone();
    let update = refresh.clone();
    let st = status.clone();
    let obs = observations.clone();
    handoff.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.handoff_available() {
            s.handoff = None;
            drop(s);
            update();
            st.set_text("MCP handoff permission revoked.");
            return;
        }
        if !s.can_offer_handoff() || obs.interacting("New Animation") {
            st.set_text("Pause and wait for the actual native draft frame.");
            return;
        }
        let Some(o) = obs.get("New Animation") else {
            st.set_text("Wait for the actual native authoring frame.");
            return;
        };
        let Some(d) = s.draft.as_ref() else {
            return;
        };
        let identity = match m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest) {
            Ok(identity) if identity.fingerprint == d.document().rig.fingerprint => identity,
            _ => {
                st.set_text("The actual native rig no longer matches the draft.");
                return;
            }
        };
        let bytes = match d.json_bytes() {
            Ok(bytes) => bytes,
            Err(e) => {
                st.set_text(&e);
                return;
            }
        };
        s.handoff = Some(HandoffBinding {
            revision: d.document().revision,
            rig_fingerprint: identity.fingerprint,
            // Bind the exact native JSON bytes; not a legacy JS wire digest.
            document_digest: crate::display_adjustment::sha(&bytes),
        });
        drop(s);
        update();
        st.set_text(
            "One MCP session may attach to this exact draft. Editing it revokes permission.",
        );
    });
    let a = state.clone();
    let update = refresh.clone();
    let st = status.clone();
    reclaim.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.agent.take().is_some() {
            s.gui_draft = !s.committed;
            s.delegated = false;
            s.handoff = None;
            s.prior = None;
            s.playing = false;
            s.gui_previewing = false;
            s.generation = s.generation.wrapping_add(1);
            drop(s);
            update();
            st.set_text("GUI owns the preserved agent draft");
        }
    });
    let a = state.clone();
    let refresh2 = refresh.clone();
    let st = status.clone();
    create.connect_clicked(move |_| {
        if a.borrow().agent.is_some()
            || a.borrow().rig_change_pending
            || a.borrow().gui_draft
            || a.borrow()
                .draft
                .as_ref()
                .is_some_and(|d| !d.document().channels.is_empty())
        {
            st.set_text("Cancel or export the current draft first");
            return;
        }
        let Some(f) = families.get(rig.selected() as usize) else {
            return;
        };
        let title = name.text().trim().to_owned();
        let title = if title.is_empty() {
            "Untitled Authored Clip"
        } else {
            &title
        };
        let candidate = if existing.is_active() {
            let ids = source_ids.borrow();
            ids.get(source.selected() as usize)
                .ok_or("Select an existing animation".to_owned())
                .and_then(|id| AuthorDraft::from_bundled(&assets, *f, title, id))
        } else {
            AuthorDraft::create(&assets, *f, title, duration.value())
        };
        match candidate {
            Ok(d) => {
                let mut s = a.borrow_mut();
                s.draft = Some(d);
                s.gui_edit();
                s.committed = false;
                s.time = 0.;
                s.bone = 0;
                s.selected_key_time = None;
                s.generation = s.generation.wrapping_add(1);
                s.playing = false;
                s.gui_previewing = false;
                drop(s);
                refresh2();
                st.set_text("Native draft created from the selected source");
            }
            Err(e) => st.set_text(&e),
        }
    });
    let a = state.clone();
    let changed = refresh.clone();
    let busy = updating.clone();
    bone_list.connect_row_selected(move |_, row| {
        if busy.get() || a.borrow().rig_change_pending {
            return;
        }
        let index = row
            .and_then(|r| usize::try_from(r.index()).ok())
            .unwrap_or(usize::MAX);
        {
            let mut s = a.borrow_mut();
            if s.bone != index {
                s.selected_key_time = None;
            }
            s.bone = index;
        }
        changed();
    });
    let list = bone_list.clone();
    clear_bone.connect_clicked(move |_| list.unselect_all());
    let a = state.clone();
    let changed = refresh.clone();
    let guard = updating.clone();
    prop.connect_selected_notify(move |w| {
        if guard.get() || a.borrow().rig_change_pending {
            return;
        }
        {
            let mut s = a.borrow_mut();
            let property = match w.selected() {
                0 => AnimationProperty::Position,
                1 => AnimationProperty::Quaternion,
                _ => AnimationProperty::Scale,
            };
            if s.property != property {
                s.selected_key_time = None;
            }
            s.property = property;
        }
        changed();
    });
    let write_value: InspectorWrite = {
        let a = state.clone();
        let refresh2 = refresh.clone();
        let st = status.clone();
        let guard = updating.clone();
        let inspector_time = inspector_time.clone();
        Rc::new(move |component, interpolation| {
            if guard.get() {
                return;
            }
            let mut s = a.borrow_mut();
            if s.agent.is_some() || s.rig_change_pending || s.gui_previewing || !s.gui_draft {
                return;
            }
            let Some((id, _, mut data, _)) = s.edit_values() else {
                return;
            };
            let Some(time) = inspector_time.get() else {
                return;
            };
            if let Some((i, value)) = component {
                let Some(old) = data.get_mut(i) else {
                    return;
                };
                if *old == value {
                    return;
                }
                *old = value;
            }
            let property = s.property;
            let Some(d) = s.draft.as_mut() else {
                return;
            };
            // Installed numeric edits default interpolation, explicit dropdown
            // edits set it. Both use the same validated revision planner.
            let result = d.upsert(&id, property, time, data, interpolation);
            let message = match result {
                Ok(()) => {
                    s.selected_key_time = Some(time);
                    s.gui_edit();
                    s.generation = s.generation.wrapping_add(1);
                    format!("Local {:?} updated at {:.3} s", property, time)
                }
                Err(e) => e,
            };
            drop(s);
            refresh2();
            st.set_text(&message);
        })
    };
    for (i, spin) in values.iter().enumerate() {
        let edit = write_value.clone();
        spin.connect_value_changed(move |spin| edit(Some((i, spin.value())), None));
    }
    let edit = write_value.clone();
    mode.connect_selected_notify(move |mode| {
        let interpolation = match mode.selected() {
            0 => Interpolation::Linear,
            1 => Interpolation::Step,
            2 => Interpolation::Slerp,
            _ => return,
        };
        edit(None, Some(interpolation));
    });
    let a = state.clone();
    let refresh2 = refresh.clone();
    let st = status.clone();
    add.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.agent.is_some() || s.rig_change_pending || s.gui_previewing {
            return;
        }
        let (index, property, time) = (s.bone, s.property, s.time);
        let Some(d) = s.draft.as_mut() else {
            return;
        };
        let Some(b) = d.document().bones.get(index) else {
            return;
        };
        let id = b.id.clone();
        // Original + Keyframe targets the cursor and actual live local
        // transform, regardless of the marker currently selected.
        match d.insert_sampled_keyframe(&id, property, time) {
            Ok(()) => {
                s.selected_key_time = Some(time);
                s.gui_edit();
                s.generation = s.generation.wrapping_add(1);
                drop(s);
                refresh2();
                st.set_text("Keyframe added");
            }
            Err(e) => st.set_text(&e),
        }
    });
    let a = state.clone();
    let refresh2 = refresh.clone();
    let st = status.clone();
    remove.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.agent.is_some() || s.rig_change_pending || s.gui_previewing {
            return;
        }
        let (index, property, time) = (
            s.bone,
            s.property,
            s.selected_key().map_or(s.time, |k| k.time_seconds),
        );
        let Some(d) = s.draft.as_mut() else {
            return;
        };
        let Some(b) = d.document().bones.get(index) else {
            return;
        };
        let id = b.id.clone();
        match d.remove(&id, property, time) {
            Ok(()) => {
                s.selected_key_time = None;
                s.gui_edit();
                s.generation = s.generation.wrapping_add(1);
                drop(s);
                refresh2();
            }
            Err(e) => st.set_text(&e),
        }
    });
    for (b, back) in [(undo, true), (redo, false)] {
        let a = state.clone();
        let refresh2 = refresh.clone();
        b.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if s.agent.is_some() || s.rig_change_pending || s.gui_previewing {
                return;
            }
            if let Some(d) = s.draft.as_mut() {
                let changed = if back { d.undo() } else { d.redo() };
                if changed {
                    s.gui_edit();
                    s.generation = s.generation.wrapping_add(1);
                    drop(s);
                    refresh2();
                }
            }
        });
    }
    let file_chooser_open = Rc::new(Cell::new(false));
    let chooser_busy = file_chooser_open.clone();
    let a = state.clone();
    let st = status.clone();
    export_json.connect_clicked(move |b| {
        let scoped = crate::file_access::flatpak();
        if scoped && chooser_busy.get() { return; }
        let s = a.borrow();
        let Some(d) = &s.draft else {
            return;
        };
        let bytes = match d.json_bytes() {
            Ok(v) => v,
            Err(e) => {
                st.set_text(&e);
                return;
            }
        };
        let title = d
            .document()
            .clip
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let generation = s.generation;
        let revision = d.document().revision;
        drop(s);
        let parent = b.root().and_downcast::<gtk::Window>();
        let dlg = crate::file_access::Browser::native(
            "Export animation document",
            parent.as_ref(),
            gtk::FileChooserAction::Save,
            "Save",
            "Cancel",
        );
        dlg.chooser().set_current_name(&format!("{title}.animation-document.json"));
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Animation document JSON"));
        filter.add_pattern("*.json");
        dlg.chooser().add_filter(&filter);
        let guard = a.clone();
        let owner = b.downgrade();
        let message = st.clone();
        let busy = chooser_busy.clone();
        if scoped { busy.set(true); }
        let status = st.clone();
        dlg.run(&message, move || {
            let state = guard.borrow();
            owner.upgrade().is_some_and(|b| b.is_mapped()) && state.generation == generation
                && !state.rig_change_pending
                && state.draft.as_ref().is_some_and(|d| d.document().revision == revision)
        }, move |selection| {
            if scoped { busy.set(false); }
            if let Some(selection) = selection {
                match selection.output().and_then(|target| AuthorDraft::write_json_output(&target, &bytes)) {
                    Ok(()) => status.set_text("Animation document exported"),
                    Err(e) => status.set_text(&e),
                }
            }
        });
    });
    let chooser_busy = file_chooser_open.clone();
    let a = state.clone();
    let st = status.clone();
    let refresh2 = refresh.clone();
    let import_assets = authority.assets.clone();
    let picker = authority.rig_picker.clone();
    import_json.connect_clicked(move |b| {
        let scoped = crate::file_access::flatpak();
        if scoped && chooser_busy.get() { return; }
        let generation = {
            let s = a.borrow();
            if s.agent.is_some()
                || s.rig_change_pending
                || s.gui_draft
                || s.draft
                    .as_ref()
                    .is_some_and(|d| !d.document().channels.is_empty())
            {
                st.set_text("Cancel or export the current draft first");
                return;
            }
            s.generation
        };
        let parent = b.root().and_downcast::<gtk::Window>();
        let dlg = crate::file_access::Browser::native(
            "Import animation document",
            parent.as_ref(),
            gtk::FileChooserAction::Open,
            "Import",
            "Cancel",
        );
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Animation document JSON"));
        filter.add_pattern("*.json");
        dlg.chooser().add_filter(&filter);
        let a = a.clone();
        let st = st.clone();
        let assets = import_assets.clone();
        let change = refresh2.clone();
        let picker = picker.clone();
        let guard = a.clone();
        let owner = b.downgrade();
        let busy = chooser_busy.clone();
        if scoped { busy.set(true); }
        let message = st.clone();
        dlg.run(&message, move || {
            let state = guard.borrow();
            owner.upgrade().is_some_and(|b| b.is_mapped())
                && state.generation == generation && state.agent.is_none()
                && !state.rig_change_pending && !state.gui_draft
                && state.draft.as_ref().is_none_or(|d| d.document().channels.is_empty())
        }, move |selection| {
            if scoped { busy.set(false); }
            if let Some(selection) = selection {
                match selection.inputs() {
                    Ok(inputs) => {
                    match AuthorDraft::read_json_input(&assets, &inputs) {
                        Ok(draft) => {
                            let mut s = a.borrow_mut();
                            if s.generation != generation
                                || s.agent.is_some()
                                || s.rig_change_pending
                            {
                                st.set_text(
                                    "Draft changed while the chooser was open; import cancelled",
                                );
                            } else {
                                let family = draft.document().rig.identifier.clone();
                                s.draft = Some(draft);
                                s.gui_edit();
                                s.committed = false;
                                s.time = 0.;
                                s.bone = 0;
                                s.selected_key_time = None;
                                s.playing = false;
                                s.gui_previewing = false;
                                s.generation = s.generation.wrapping_add(1);
                                drop(s);
                                if let Some(i) = assets
                                    .catalog
                                    .entries
                                    .iter()
                                    .position(|v| v.skeleton_type.key() == family)
                                {
                                    picker.set_selected(i as u32);
                                }
                                change();
                                st.set_text("Validated animation document imported");
                            }
                        }
                        Err(e) => st.set_text(&e),
                    }
                    }
                    Err(e) => st.set_text(&e),
                }
            }
        });
    });
    let a = state.clone();
    let st = status.clone();
    let refresh2 = refresh.clone();
    let observations2 = observations.clone();
    let cancel_assets = authority.assets.clone();
    cancel.connect_clicked(move |b| {
        let generation = {
            let s=a.borrow();
            if s.agent.is_some() || s.rig_change_pending || s.draft.is_none() {return;}
            s.generation
        };
        let parent=b.root().and_downcast::<gtk::Window>();
        let dlg=gtk::MessageDialog::builder()
            .modal(true)
            .message_type(gtk::MessageType::Question)
            .buttons(gtk::ButtonsType::OkCancel)
            .text("Cancel the current draft?")
            .secondary_text("Unsaved keyframes will be discarded. Previously exported documents are not changed.")
            .build();
        dlg.set_transient_for(parent.as_ref());
        let a=a.clone();
        let st=st.clone();
        let change=refresh2.clone();
        let obs=observations2.clone();
        let assets=cancel_assets.clone();
        dlg.connect_response(move |d,r| {
            if r==gtk::ResponseType::Ok {
                let mut s=a.borrow_mut();
                if s.generation!=generation||s.agent.is_some()||s.rig_change_pending {
                    st.set_text("Draft changed; cancellation refused");
                } else {
                    let Some(family)=s.draft.as_ref().and_then(|d|SkeletonType::from_key(&d.document().rig.identifier)) else {
                        st.set_text("Current reference rig unavailable");
                        d.close();
                        return;
                    };
                    match AuthorDraft::create(&assets,family,"New Animation",2.5) {
                        Ok(reference)=>{
                            s.draft=Some(reference);
                            s.gui_draft=false;
                            s.handoff=None;
                            s.committed=false;
                            s.time=0.;
                            s.bone=usize::MAX;
                            s.selected_key_time=None;
                            s.playing=false; s.gui_previewing=false;
                            s.accepted=None;
                            s.generation=s.generation.wrapping_add(1);
                            drop(s);
                            obs.clear("New Animation");
                            change();
                            st.set_text("Draft cancelled; empty reference editor ready");
                        }
                        Err(e)=>st.set_text(&e),
                    }
                }
            }
            d.close();
        });
        dlg.present();
    });
    let chooser_busy = file_chooser_open;
    let a = state.clone();
    let st = status.clone();
    export.connect_clicked(move |b| {
        let scoped = crate::file_access::flatpak();
        if scoped && chooser_busy.get() { return; }
        let s = a.borrow();
        let Some(d) = &s.draft else {
            return;
        };
        match d.export_full() {
            Ok(bytes) => {
                let generation = s.generation;
                let revision = d.document().revision;
                let name = d.document().clip.name.clone();
                drop(s);
                let parent = b.root().and_downcast::<gtk::Window>();
                let dlg = crate::file_access::Browser::native(
                    "Export animation (.glb or .gltf)",
                    parent.as_ref(),
                    gtk::FileChooserAction::Save,
                    "Save",
                    "Cancel",
                );
                dlg.chooser().set_current_name(&format!("{name}.glb"));
                crate::full_glb_export::configure_formats(dlg.chooser(), true);
                let st = st.clone();
                let guard = a.clone();
                let owner = b.downgrade();
                let busy = chooser_busy.clone();
                if scoped { busy.set(true); }
                let message = st.clone();
                dlg.run(&message, move || {
                    let state = guard.borrow();
                    owner.upgrade().is_some_and(|b| b.is_mapped())
                        && state.generation == generation && !state.rig_change_pending
                        && state.draft.as_ref().is_some_and(|d| d.document().revision == revision)
                }, move |selection| {
                    if scoped { busy.set(false); }
                    if let Some(selection) = selection {
                        crate::full_glb_export::save_async_selection(&selection, bytes, true, st.clone());
                    }
                });
            }
            Err(e) => st.set_text(&e),
        }
    });
    let a = state.clone();
    let changed = refresh.clone();
    play.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.agent.is_some() || s.rig_change_pending || s.gui_previewing || !s.gui_draft {
            return;
        }
        // Installed Pause is stop-and-rewind; stopped Stop is a no-op.
        if s.playing {
            s.playing = false;
            s.time = 0.;
        } else {
            s.playing = true;
        }
        s.clock = Instant::now();
        s.generation = s.generation.wrapping_add(1);
        drop(s);
        changed();
    });
    let a = state.clone();
    let changed = refresh.clone();
    stop.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.agent.is_some() || s.rig_change_pending || s.gui_previewing || !s.playing {
            return;
        }
        s.playing = false;
        s.time = 0.;
        s.generation = s.generation.wrapping_add(1);
        drop(s);
        changed();
    });
    let a = state.clone();
    let changed = refresh.clone();
    let st = status.clone();
    preview.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if s.agent.is_some() || s.rig_change_pending || !s.gui_draft || s.draft.is_none() {
            return;
        }
        // One accepted native evaluator/clock, separate local timeline and
        // preview ownership. The MCP preview route already uses this clock.
        s.gui_previewing = !s.gui_previewing;
        s.playing = s.gui_previewing;
        s.time = 0.;
        s.handoff = None;
        s.clock = Instant::now();
        s.generation = s.generation.wrapping_add(1);
        let message = if s.gui_previewing {
            "Previewing the authored draft."
        } else {
            "Preview stopped."
        };
        drop(s);
        changed();
        st.set_text(message);
    });
    let change = updating.clone();
    let a = state.clone();
    let updated = refresh.clone();
    slider.connect_value_changed(move |r| {
        if !change.get() {
            let mut s = a.borrow_mut();
            if s.agent.is_some() || s.rig_change_pending || s.gui_previewing {
                return;
            }
            s.time = r.value();
            // The installed set_time is a seek, not Pause.
            s.generation = s.generation.wrapping_add(1);
            drop(s);
            updated();
        }
    });
    let worker = ViewportWorker::spawn_editor(EditorFrameSource::AuthorDocument);
    let a = state.clone();
    let p = pic.clone();
    let st = status.clone();
    let last = Rc::new(RefCell::new(
        None::<(RenderRequest, Option<AuthorOverlayRequest>)>,
    ));
    let root_weak = root.downgrade();
    let timeline_clock = timeline.clone();
    let last_cursor = Cell::new(f64::NAN);
    let pointer_refresh = refresh.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let Some(r) = root_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !r.is_mapped() {
            observations.editor_pending("New Animation", None);
            if pointer.borrow().gesture.is_some() {
                cancel_author_pointer(&pointer, &a, &observations);
                pointer_refresh();
            }
            a.borrow_mut().clock = Instant::now();
            return glib::ControlFlow::Continue;
        }
        let invalid = {
            let s = a.borrow();
            pointer.borrow().gesture.as_ref().is_some_and(|active| {
                active
                    .check(
                        &s,
                        author_dimensions(&p),
                        f64::from(p.scale_factor().max(1)),
                    )
                    .is_err()
            })
        };
        if invalid {
            cancel_author_pointer(&pointer, &a, &observations);
            pointer_refresh();
        }
        let mut s = a.borrow_mut();
        let scene_settings = *shared.borrow();
        let now = Instant::now();
        let dt = (now - s.clock).as_secs_f64().min(0.1);
        s.clock = now;
        if !s.rig_change_pending && !s.gizmo_dragging {
            s.yaw += dt as f32 * scene_settings.angular_speed();
        }
        let duration = s
            .draft
            .as_ref()
            .map(|d| d.document().clip.duration_seconds)
            .unwrap_or(0.);
        if s.playing && duration > 0. && s.accepted == Some(s.generation) {
            let next = s.time + dt;
            s.time = if s.gui_previewing || s.agent.is_some() {
                next % duration
            } else if next > duration {
                0.
            } else {
                next
            };
        }
        updating.set(true);
        slider.set_value(s.time);
        updating.set(false);
        if last_cursor.replace(s.time) != s.time {
            redraw_playhead(&timeline_clock);
        }
        play.set_label(if s.playing && !s.gui_previewing && s.agent.is_none() {
            "⏸"
        } else {
            "▶"
        });
        time.set_text(&format!("{:.3} / {:.3}s", s.time, duration));
        if let Some(d) = &s.draft {
            match d.sample(s.time) {
                Ok(mut pose) => {
                    let dims = author_dimensions(&p);
                    let overlay = {
                        let pointer = pointer.borrow();
                        if let Some(active) = pointer.gesture.as_ref() {
                            if let Some(value) = active.preview.clone() {
                                apply_preview_row(&mut pose, value);
                            }
                            Some(active.request.clone())
                        } else {
                            idle_overlay(&s, pointer.hover)
                        }
                    };
                    let req = RenderRequest {
                        generation: s.generation,
                        model: d.model.clone(),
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
                        overrides: Some(pose),
                        prepared: None,
                        props: vec![],
                    };
                    let already_requested = last
                        .borrow()
                        .as_ref()
                        .is_some_and(|(old, old_overlay)| *old == req && *old_overlay == overlay);
                    let valid_size = p.width() > 32 && p.height() > 32;
                    if !valid_size {
                        observations.editor_pending("New Animation", None);
                    } else if already_requested {
                        observations.editor_pending(
                            "New Animation",
                            Some(worker.latest_requested_serial()),
                        );
                    }
                    if valid_size && !already_requested && {
                        observations.editor_pending("New Animation", None);
                        worker.request_author(req.clone(), overlay.clone())
                    } {
                        if last
                            .borrow()
                            .as_ref()
                            .is_none_or(|(old, _)| old.generation != req.generation)
                        {
                            observations.clear("New Animation");
                        }
                        observations.editor_pending(
                            "New Animation",
                            Some(worker.latest_requested_serial()),
                        );
                        *last.borrow_mut() = Some((req, overlay));
                    }
                }
                Err(e) => st.set_text(&e),
            }
        }
        if let Some(reply) = worker.latest() {
            match reply {
                RenderReply::Frame(g, frame, observation) if g == s.generation => {
                    s.accepted = Some(g);
                    s.render_error = None;
                    let projection = crate::app_state::PageObservation {
                        skeleton_type: s
                            .draft
                            .as_ref()
                            .map(|d| d.document().rig.identifier.clone())
                            .unwrap_or_else(|| "none".into()),
                        catalog_rig: None,
                        active_animation: None,
                        active_track_count: None,
                        active_duration: None,
                        process_step: "Native animation editing".into(),
                        render: *observation,
                    };
                    observations.accept("New Animation", projection);
                    let texture = gdk::MemoryTexture::new(
                        frame.info.width as i32,
                        frame.info.height as i32,
                        gdk::MemoryFormat::R8g8b8a8Premultiplied,
                        &glib::Bytes::from_owned(frame.rgba),
                        frame.info.width as usize * 4,
                    );
                    p.set_paintable(Some(&texture));
                }
                RenderReply::Error(g, e) if g == s.generation => {
                    s.render_error = Some((g, e.clone()));
                    st.set_text(&e);
                }
                _ => {}
            }
        }
        sync_handoff_button(&handoff, &s);
        glib::ControlFlow::Continue
    });
    Ok(AuthorView { root, authority })
}

#[derive(Clone)]
struct SavedUiContext {
    library: Option<Rc<AuthorLibrary>>,
    explore: ExploreAuthority,
    assets: Arc<Assets>,
    state: Rc<RefCell<Editor>>,
    refresh: Rc<dyn Fn()>,
    observations: crate::app_state::Observations,
    status: gtk::Label,
    picker: gtk::DropDown,
}
impl SavedUiContext {
    fn open_entry(&self, entry: &crate::author_library::SavedEntry) -> Result<(), String> {
        {
            let s = self.state.borrow();
            if s.agent.is_some()
                || s.rig_change_pending
                || s.gui_draft
                || s.draft
                    .as_ref()
                    .is_some_and(|d| !d.document().channels.is_empty())
            {
                return Err("Cancel or export the current draft first".into());
            }
        }
        let store = self
            .library
            .as_ref()
            .ok_or("Native saved library unavailable")?;
        let verified = store.get(&entry.id, &entry.digest)?;
        let draft = verified.open(&self.assets)?;
        let family = draft.document().rig.identifier.clone();
        let mut s = self.state.borrow_mut();
        s.draft = Some(draft);
        s.gui_edit();
        s.committed = false;
        s.time = 0.;
        s.bone = 0;
        s.selected_key_time = None;
        s.playing = false;
        s.gui_previewing = false;
        s.generation = s.generation.wrapping_add(1);
        drop(s);
        if let Some(i) = self
            .assets
            .catalog
            .entries
            .iter()
            .position(|v| v.skeleton_type.key() == family)
        {
            self.picker.set_selected(i as u32);
        }
        self.observations.clear("New Animation");
        (self.refresh)();
        Ok(())
    }
}
fn wire_saved_library(list: &gtk::Box, save: &gtk::Button, ctx: SavedUiContext) -> Rc<dyn Fn()> {
    let weak_refresh: WeakRefresh = Rc::new(RefCell::new(None));
    let reload: Rc<dyn Fn()> = {
        let list = list.downgrade();
        let context = ctx.clone();
        let handle = weak_refresh.clone();
        Rc::new(move || {
            let Some(list) = list.upgrade() else {
                return;
            };
            while let Some(w) = list.first_child() {
                list.remove(&w);
            }
            let Some(store) = &context.library else {
                list.append(&label("Native saved library unavailable", "status-text"));
                return;
            };
            let entries = match store.list() {
                Ok(v) => v,
                Err(e) => {
                    list.append(&label(&e, "status-text"));
                    return;
                }
            };
            if entries.is_empty() {
                list.append(&label("No saved clips yet.", "status-text"));
                return;
            }
            for entry in entries {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                let name = label(
                    &format!(
                        "{} · rev {}",
                        entry.document.clip.name, entry.document.revision
                    ),
                    "anim-name",
                );
                name.set_hexpand(true);
                name.set_wrap(true);
                row.append(&name);
                let open = button("Open", "tool-btn");
                let delete = button("Delete", "tool-btn");
                row.append(&open);
                row.append(&delete);
                let c = context.clone();
                let e = entry.clone();
                open.connect_clicked(move |_| match c.open_entry(&e) {
                    Ok(()) => c.status.set_text("Saved clip opened as an editable draft"),
                    Err(e) => c.status.set_text(&e),
                });
                let c = context.clone();
                let h = handle.clone();
                delete.connect_clicked(move|b|{
                    let parent=b.root().and_downcast::<gtk::Window>();
                    let dlg=gtk::MessageDialog::builder().modal(true).message_type(gtk::MessageType::Question)
                        .buttons(gtk::ButtonsType::OkCancel).text(format!("Delete {}?",entry.document.clip.name))
                        .secondary_text("Only this saved authored document is affected. Bundled clips are protected.").build();
                    dlg.set_transient_for(parent.as_ref());
                    let c=c.clone();let h=h.clone();let id=entry.id.clone();let digest=entry.digest.clone();
                    dlg.connect_response(move |d,r|{
                        if r==gtk::ResponseType::Ok{
                            let result=c.library.as_ref().ok_or("Native library unavailable".to_owned()).and_then(|store|store.delete_with_catalog(&id,&digest,|entries|c.explore.refresh_authored(entries)));
                            match result{
                                Ok(())=>{
                                    c.status.set_text("Saved clip deleted");
                                    if let Some(reload)=h.borrow().as_ref().and_then(|r|r.upgrade()){reload();}
                                }
                                Err(e)=>c.status.set_text(&e),
                            }
                        }
                        d.close();
                    });
                    dlg.present();
                });
                list.append(&row);
            }
        })
    };
    *weak_refresh.borrow_mut() = Some(Rc::downgrade(&reload));
    let handle = weak_refresh.clone();
    save.connect_clicked(move |_| {
        let s = ctx.state.borrow();
        if s.agent.is_some() || s.rig_change_pending {
            ctx.status.set_text("MCP owns the current draft");
            return;
        }
        let Some(draft) = s.draft.clone() else {
            return;
        };
        drop(s);
        let result = ctx
            .library
            .as_ref()
            .ok_or("Native saved library unavailable".to_owned())
            .and_then(|store| {
                store.save_with_catalog(&draft, |entries| ctx.explore.refresh_authored(entries))
            });
        match result {
            Ok(entry) => {
                {
                    let mut s = ctx.state.borrow_mut();
                    s.handoff = None;
                    if s.gui_previewing {
                        s.gui_previewing = false;
                        s.playing = false;
                        s.time = 0.;
                        s.generation = s.generation.wrapping_add(1);
                    }
                    if let Some(current) = s.draft.as_mut() {
                        current.bind_saved(entry.id.clone(), entry.digest.clone());
                    }
                }
                (ctx.refresh)();
                ctx.status.set_text(&format!(
                    "Saved {} · rev {}. Select its compatible reference rig in Explore.",
                    entry.document.clip.name, entry.document.revision
                ));
                if let Some(reload) = handle.borrow().as_ref().and_then(|r| r.upgrade()) {
                    reload();
                }
            }
            Err(e) => ctx.status.set_text(&e),
        }
    });
    reload();
    reload
}

/// Native MCP and GUI edit the same Editor and AuthorDraft. A remote session
/// may create a new draft only on an empty reference; attaching to an actual
/// GUI draft requires the one-shot owner binding. No clone is substituted
/// on attach or return. All viewport mutations use the same clock.
#[derive(Clone)]
pub struct AuthorAuthority {
    state: Rc<RefCell<Editor>>,
    assets: Arc<Assets>,
    refresh: Rc<dyn Fn()>,
    observations: crate::app_state::Observations,
    status: gtk::Label,
    rig_picker: gtk::DropDown,
    library: Option<Rc<AuthorLibrary>>,
    explore: ExploreAuthority,
    saved_refresh: Rc<dyn Fn()>,
}
type RigChangeResult = Result<
    serde_json::Value,
    (
        mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode,
        String,
    ),
>;
enum RigChange {
    Ready(serde_json::Value),
    Pending(Box<dyn FnMut(bool) -> Option<RigChangeResult>>),
}
impl AuthorAuthority {
    fn begin_rig_change(
        &self,
        target: SkeletonType,
        discard_gui: bool,
    ) -> Result<
        RigChange,
        (
            mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode,
            String,
        ),
    > {
        use mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode as E;
        use serde_json::json;
        let err = |code, text: &str| (code, text.to_owned());
        let index = self
            .assets
            .catalog
            .entries
            .iter()
            .position(|v| v.skeleton_type == target)
            .ok_or_else(|| err(E::BadRequest, "Unknown bundled native reference skeleton"))?;
        let obs = self.observations.get("New Animation").ok_or_else(|| {
            err(
                E::RigUnavailable,
                "Wait for the actual native authoring viewport",
            )
        })?;
        if self.observations.interacting("New Animation") {
            return Err(err(
                E::SessionConflict,
                "Finish the current editor pointer action",
            ));
        }
        let mut s = self.state.borrow_mut();
        if s.agent.is_some() || s.rig_change_pending {
            return Err(err(
                E::SessionConflict,
                "Another native editor action is active",
            ));
        }
        let d = s
            .draft
            .as_ref()
            .ok_or_else(|| err(E::InvalidDocument, "No native reference editor"))?;
        let family = SkeletonType::from_key(&d.document().rig.identifier)
            .ok_or_else(|| err(E::RigUnavailable, "Unknown native authoring rig"))?;
        let fingerprint = m2m_document::rig_identity_v1(&obs.skeleton_type, &obs.render.rest)
            .map_err(|_| err(E::RigMismatch, "Actual native rig identity unavailable"))?
            .fingerprint;
        if s.accepted != Some(s.generation) || d.document().rig.fingerprint != fingerprint {
            return Err(err(
                E::RigUnavailable,
                "Wait for the current native authoring frame",
            ));
        }
        if target == family {
            return Ok(RigChange::Ready(
                json!({"rig":target.key(),"fingerprint":fingerprint,"bone_count":obs.render.rest.len()}),
            ));
        }
        if !discard_gui
            && (s.gui_draft || !d.document().channels.is_empty() || d.can_undo() || d.can_redo())
        {
            return Err(err(
                E::SessionConflict,
                "Finish the current GUI or agent draft before switching rigs",
            ));
        }
        let next = AuthorDraft::create(
            &self.assets,
            target,
            &d.document().clip.name,
            d.document().clip.duration_seconds,
        )
        .map_err(|e| (E::RigUnavailable, e))?;
        let expected = next.document().rig.fingerprint.clone();
        let old_index = self
            .assets
            .catalog
            .entries
            .iter()
            .position(|v| v.skeleton_type == family)
            .ok_or_else(|| err(E::RigUnavailable, "Current reference rig is unavailable"))?;
        let prior = s.draft.replace(next).expect("validated current reference");
        let (time, playing, gui_previewing, bone, selected_key) = (
            s.time,
            s.playing,
            s.gui_previewing,
            s.bone,
            s.selected_key_time,
        );
        s.rig_change_pending = true;
        s.time = 0.;
        s.playing = false;
        s.gui_previewing = false;
        s.bone = usize::MAX;
        s.selected_key_time = None;
        s.generation = s.generation.wrapping_add(1);
        let generation = s.generation;
        drop(s);
        self.observations.clear("New Animation");
        (self.refresh)();
        self.status.set_text("Loading reference rig…");
        let a = self.clone();
        let mut prior = Some(prior);
        Ok(RigChange::Pending(Box::new(move |cancel| {
            let mut s = a.state.borrow_mut();
            if !s.rig_change_pending {
                return (!cancel).then(|| {
                    Err(err(
                        E::SessionConflict,
                        "Native rig selection was superseded",
                    ))
                });
            }
            if s.agent.is_some() {
                // Unexpected external ownership transfer: do not overwrite
                // another owner's state. Normal admission is fenced while pending.
                s.rig_change_pending = false;
                drop(s);
                (a.refresh)();
                return (!cancel).then(|| {
                    Err(err(
                        E::SessionConflict,
                        "Editor changed ownership during native rig selection",
                    ))
                });
            }
            let superseded = s.generation != generation;
            let render_error = s
                .render_error
                .as_ref()
                .filter(|(g, _)| *g == generation)
                .map(|(_, e)| e.clone());
            let accepted = if s.accepted == Some(generation) {
                a.observations.get("New Animation")
            } else {
                None
            };
            let ready = accepted.as_ref().and_then(|o| {
                m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest)
                    .ok()
                    .map(|identity| (o, identity))
            });
            let mismatch = ready.as_ref().is_some_and(|(o, identity)| {
                o.skeleton_type != target.key() || identity.fingerprint != expected
            });
            if cancel
                || superseded
                || render_error.is_some()
                || mismatch
                || (accepted.is_some() && ready.is_none())
            {
                if let Some(old) = prior.take() {
                    s.draft = Some(old);
                    s.time = time;
                    s.playing = playing;
                    s.gui_previewing = gui_previewing;
                    s.clock = Instant::now();
                    s.bone = bone;
                    s.selected_key_time = selected_key;
                    s.generation = s.generation.wrapping_add(1);
                }
                s.rig_change_pending = false;
                drop(s);
                a.rig_picker.set_selected(old_index as u32);
                a.observations.clear("New Animation");
                (a.refresh)();
                return if cancel {
                    None
                } else if superseded {
                    Some(Err(err(
                        E::SessionConflict,
                        "Editor changed during native rig selection; previous editor restored",
                    )))
                } else if let Some(e) = render_error {
                    Some(Err((E::RigUnavailable, e)))
                } else {
                    Some(Err(err(
                        E::RigMismatch,
                        "Accepted native rig identity differs from requested reference",
                    )))
                };
            }
            let (o, identity) = ready?;
            s.rig_change_pending = false;
            s.gui_draft = false;
            s.committed = false;
            s.handoff = None;
            drop(s);
            a.rig_picker.set_selected(index as u32);
            (a.refresh)();
            a.status.set_text("Native reference rig selected");
            Some(Ok(
                json!({"rig":o.skeleton_type,"fingerprint":identity.fingerprint,"bone_count":o.render.rest.len()}),
            ))
        })))
    }
    fn start_gui_rig_change(&self, target: SkeletonType, discard_gui: bool) {
        match self.begin_rig_change(target, discard_gui) {
            Ok(RigChange::Ready(_)) => {}
            Ok(RigChange::Pending(mut poll)) => {
                let a = self.clone();
                let deadline = Instant::now() + std::time::Duration::from_secs(30);
                glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
                    if Instant::now() >= deadline || !a.rig_picker.is_mapped() {
                        poll(true);
                        a.status
                            .set_text("Rig change cancelled; previous editor restored");
                        return glib::ControlFlow::Break;
                    }
                    match poll(false) {
                        None => glib::ControlFlow::Continue,
                        Some(result) => {
                            if let Err((_, e)) = result {
                                a.status.set_text(&e);
                            }
                            glib::ControlFlow::Break
                        }
                    }
                });
            }
            Err((_, e)) => self.status.set_text(&e),
        }
    }
    fn saved_metadata(
        entry: &crate::author_library::SavedEntry,
        fingerprint: Option<&str>,
    ) -> serde_json::Value {
        serde_json::json!({
            "stored_id":entry.id,"digest":entry.digest,"name":entry.document.clip.name,
            "revision":entry.document.revision,"rig":entry.document.rig,"duration_seconds":entry.document.clip.duration_seconds,
            "source_name":entry.source_name,"saved_at":entry.saved_at,
            "exact_current_rig":fingerprint==Some(entry.document.rig.fingerprint.as_str()),
        })
    }
    fn confirmation(
        &self,
        title: &str,
        detail: &str,
    ) -> Option<(gtk::MessageDialog, Rc<Cell<Option<bool>>>)> {
        let parent = self.status.root().and_downcast::<gtk::Window>()?;
        let dialog = gtk::MessageDialog::builder()
            .transient_for(&parent)
            .modal(true)
            .message_type(gtk::MessageType::Question)
            .buttons(gtk::ButtonsType::OkCancel)
            .text(title)
            .secondary_text(detail)
            .build();
        let result = Rc::new(Cell::new(None));
        let answer = result.clone();
        dialog.connect_response(move |d, r| {
            // GtkDialog::close can emit a second DeleteEvent response after
            // accepting OK. Keep the first physical decision immutable and
            // hide the modal until its owning deferred request consumes it.
            if answer.get().is_none() {
                answer.set(Some(r == gtk::ResponseType::Ok));
            }
            d.set_visible(false);
        });
        dialog.present();
        Some((dialog, result))
    }
    /// Begin a direct manipulation only against the exact currently shown
    /// accepted editor frame. No mutable document or camera is handed out.
    pub fn accepted_editor_frame(
        &self,
        dimensions: [u32; 2],
    ) -> Option<crate::app_state::PageObservation> {
        accepted_author_frame(&self.state.borrow(), &self.observations, dimensions)
    }

    pub fn active(&self) -> bool {
        self.state.borrow().agent.is_some()
    }
    /// Installed owner Stop/Disable returns the actual document, not a
    /// pre-session clone, and revokes an outstanding one-shot offer.
    pub fn reclaim_for_host_stop(&self) {
        let mut s = self.state.borrow_mut();
        let revoked = s.handoff.take().is_some();
        let owned = s.agent.take().is_some();
        if owned {
            s.gui_draft = !s.committed;
            s.prior = None;
            s.delegated = false;
            s.playing = false;
            s.gui_previewing = false;
            s.generation = s.generation.wrapping_add(1);
        }
        drop(s);
        if owned || revoked {
            (self.refresh)();
            self.status
                .set_text("MCP stopped; GUI retains the actual draft");
        }
    }
    pub fn disconnected(&self, session: &str) {
        // Use the same installed session return/cancellation semantics. A
        // stale disconnect from another session cannot alter the GUI draft.
        self.cancel(session);
    }
    pub fn owns(&self, session: &str) -> bool {
        self.state.borrow().agent.as_deref() == Some(session)
    }
    pub fn snapshot_for_capture(
        &self,
        req: &mesh2motion_rust_fork_desktop_mcp::PoseObservationRequest,
    ) -> Result<AuthorDraft, mesh2motion_rust_fork_desktop_mcp::PoseObservationError> {
        let s = self.state.borrow();
        if s.committed
            || s.agent.as_deref() != Some(&req.session_id)
            || req.payload["draft_id"].as_str() != Some(&req.session_id)
        {
            return Err(req.error(
                "SESSION_CONFLICT",
                "Native draft is not owned by this observation session",
            ));
        }
        let draft = s
            .draft
            .as_ref()
            .ok_or_else(|| req.error("RIG_UNAVAILABLE", "No native author draft"))?;
        if req.payload["expected_revision"].as_u64() != Some(draft.document().revision) {
            return Err(req.error("STALE_REVISION", "Native draft revision has changed"));
        }
        if req.payload["rig_fingerprint"].as_str() != Some(&draft.document().rig.fingerprint) {
            return Err(req.error("RIG_MISMATCH", "Native draft rig no longer matches request"));
        }
        if s.accepted != Some(s.generation) || self.observations.get("New Animation").is_none() {
            return Err(req.error(
                "RIG_UNAVAILABLE",
                "Current native authored frame has not been accepted",
            ));
        }
        Ok(draft.clone())
    }
    fn cancel(&self, session: &str) -> bool {
        let mut s = self.state.borrow_mut();
        if s.agent.as_deref() != Some(session) {
            return false;
        }
        let returned = s.delegated;
        let prior = s.prior.take();
        if returned {
            // Keep the actual edited document, edit history and selection.
            s.gui_draft = !s.committed;
        } else {
            s.draft = prior;
            s.gui_draft = false;
            s.committed = false;
            s.time = 0.;
            s.bone = 0;
            s.selected_key_time = None;
        }
        s.agent = None;
        s.delegated = false;
        s.handoff = None;
        s.playing = false;
        s.gui_previewing = false;
        s.generation = s.generation.wrapping_add(1);
        drop(s);
        (self.refresh)();
        self.status.set_text(if returned {
            "MCP session ended; GUI owns the edited draft"
        } else {
            "Native agent draft cancelled; GUI restored"
        });
        true
    }
    fn await_edit_frame(
        &self,
        req: &mesh2motion_rust_fork_desktop_mcp::AuthoringRequest,
        generation: u64,
        result: serde_json::Value,
        previous: Option<(AuthorDraft, f64, bool)>,
    ) -> crate::mcp::NativeDispatch {
        use mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode as E;
        let a = self.clone();
        let r = req.clone();
        let mut previous = previous;
        crate::mcp::NativeDispatch::Deferred(Box::new(move |cancel| {
            let mut s = a.state.borrow_mut();
            if s.generation != generation || s.agent.as_deref() != Some(&r.session_id) {
                return if cancel {
                    None
                } else {
                    Some(r.error_response(r.error(
                        E::SessionConflict,
                        "GUI changed before the native edit frame was accepted",
                    )))
                };
            }
            let error = s
                .render_error
                .as_ref()
                .filter(|(g, _)| *g == generation)
                .map(|(_, e)| e.clone());
            if cancel || error.is_some() {
                if let Some((draft, time, playing)) = previous.take() {
                    s.draft = Some(draft);
                    s.time = time;
                    s.playing = playing;
                    s.generation = s.generation.wrapping_add(1);
                    drop(s);
                    (a.refresh)();
                } else {
                    drop(s);
                    a.cancel(&r.session_id);
                }
                return error.map(|e| r.error_response(r.error(E::RigUnavailable, &e)));
            }
            if s.accepted == Some(generation) && a.observations.get("New Animation").is_some() {
                Some(r.success_response(result.clone()))
            } else {
                None
            }
        }))
    }
    pub fn dispatch(
        &self,
        req: &mesh2motion_rust_fork_desktop_mcp::AuthoringRequest,
    ) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        use m2m_document::{
            AnimationDocument, AnimationKeyframe, AnimationValidation, ValidationState,
        };
        use mesh2motion_rust_fork_desktop_mcp::{
            AuthoringErrorCode as E, AuthoringOperation as Op,
        };
        use serde_json::json;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        let ok = |v| D::Immediate(req.success_response(v));
        let p = &req.payload;
        let current = self.observations.get("New Animation");
        if matches!(
            req.operation,
            Op::SavedCatalog | Op::SavedGet | Op::SavedDelete
        ) {
            let Some(store) = &self.library else {
                return fail(E::CommitFailed, "Native saved library unavailable");
            };
            if req.operation == Op::SavedCatalog {
                let rows = match store.list() {
                    Ok(v) => v,
                    Err(e) => return fail(E::CommitFailed, &e),
                };
                let fingerprint = current
                    .as_ref()
                    .and_then(|o| {
                        m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest).ok()
                    })
                    .map(|r| r.fingerprint);
                return ok(
                    json!({"rig_fingerprint":fingerprint,"entries":rows.iter().map(|e|Self::saved_metadata(e,fingerprint.as_deref())).collect::<Vec<_>>(),"total":rows.len()}),
                );
            }
            let (Some(id), Some(digest)) = (p["stored_id"].as_str(), p["expected_digest"].as_str())
            else {
                return fail(E::BadRequest, "Exact saved ID and digest required");
            };
            let entry = match store.get(id, digest) {
                Ok(v) => v,
                Err(e) => return fail(E::StaleRevision, &e),
            };
            if req.operation == Op::SavedGet {
                if serde_json::to_vec(&entry.document).map_or(true, |v| v.len() > 240 * 1024) {
                    return fail(
                        E::PayloadTooLarge,
                        "Saved document exceeds bounded MCP frame; export in application",
                    );
                }
                let fingerprint = current
                    .as_ref()
                    .and_then(|o| {
                        m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest).ok()
                    })
                    .map(|r| r.fingerprint);
                let mut data = Self::saved_metadata(&entry, fingerprint.as_deref());
                data["document"] = json!(entry.document);
                return ok(data);
            }
            if self.active() || self.state.borrow().gui_draft || self.state.borrow().playing {
                return fail(
                    E::SessionConflict,
                    "Finish the current draft or release retained history before deleting saved clips",
                );
            }
            let Some((dialog,answer))=self.confirmation(
                &format!("Delete saved clip {}?",entry.document.clip.name),
                "MCP requested deletion of this exact saved document. Bundled clips and the current draft are protected.",
            ) else{return fail(E::ConfirmationRequired,"Visible native owner confirmation unavailable");};
            let a = self.clone();
            let r = req.clone();
            let id = entry.id;
            let digest = entry.digest;
            return D::Deferred(Box::new(move |cancel| {
                if cancel {
                    dialog.close();
                    return None;
                }
                match answer.get() {
                    None => None,
                    Some(false) => Some(
                        r.error_response(r.error(E::ConfirmationDenied, "Owner denied deletion")),
                    ),
                    Some(true) => {
                        if a.active() || a.state.borrow().gui_draft || a.state.borrow().playing {
                            return Some(r.error_response(
                                r.error(E::SessionConflict, "Editor ownership changed"),
                            ));
                        }
                        let result = a
                            .library
                            .as_ref()
                            .ok_or("Native saved library unavailable".to_owned())
                            .and_then(|s| {
                                s.delete_with_catalog(&id, &digest, |entries| {
                                    a.explore.refresh_authored(entries)
                                })
                            });
                        match result {
                            Ok(()) => {
                                (a.saved_refresh)();
                                Some(r.success_response(json!({"deleted":true,"stored_id":id,"digest":digest,"explore_refresh":true})))
                            }
                            Err(e) => Some(r.error_response(r.error(E::CommitFailed, &e))),
                        }
                    }
                }
            }));
        }
        if req.operation == Op::SessionCancel {
            if self.active() && !self.owns(&req.session_id) {
                return fail(
                    E::SessionConflict,
                    "Another native draft session owns the editor",
                );
            }
            let returned = self.state.borrow().delegated && self.owns(&req.session_id);
            let cancelled = self.cancel(&req.session_id);
            return ok(json!({"cancelled":cancelled,"returned_to_gui":returned && cancelled}));
        }
        if req.operation == Op::SessionStatus {
            let s = self.state.borrow();
            let owns = s.agent.as_deref() == Some(&req.session_id);
            let active = owns && !s.committed;
            let d = s.draft.as_ref();
            if s.agent.is_some() && !owns {
                return fail(E::SessionConflict, "Another native session owns the editor");
            }
            return ok(
                json!({"active":active,"session_id":req.session_id,"revision":if owns{d.map_or(0,|d|d.document().revision)}else{0},"rig_fingerprint":d.map(|d|&d.document().rig.fingerprint),"previewing":active&&s.playing,"authoring_enabled":true}),
            );
        }
        if req.operation == Op::DraftAttachStatus {
            let s = self.state.borrow();
            if s.handoff_available() && !self.observations.interacting("New Animation") {
                if let (Some(b), Some(o)) = (&s.handoff, &current) {
                    if m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest)
                        .is_ok_and(|r| r.fingerprint == b.rig_fingerprint)
                    {
                        return ok(json!({"available":true,
                            "revision":b.revision,"rig_fingerprint":b.rig_fingerprint,
                            "document_digest":b.document_digest}));
                    }
                }
            }
            return ok(json!({"available":false,
                "reason":"Ask the owner to allow one MCP session in the New Animation editor."}));
        }
        // The installed service's draft_export and draft_edit_history read
        // the authoritative document store, not an accepted camera frame.
        // A commit has already persisted and refreshed the live catalog before
        // its next paused frame is published; its immediate readback must not
        // fail or expose another session's draft during that frame transition.
        if matches!(req.operation, Op::DraftExport | Op::DraftEditHistory) {
            let s = self.state.borrow();
            if s.agent.as_deref() != Some(&req.session_id) {
                return fail(
                    E::SessionConflict,
                    "The native document store belongs to another or no session",
                );
            }
            let Some(d) = s.draft.as_ref() else {
                return fail(E::InvalidDocument, "No retained native author document");
            };
            return if req.operation == Op::DraftExport {
                ok(json!({"document":d.document()}))
            } else {
                ok(
                    json!({"revision":d.document().revision,"can_undo":d.can_undo(),"can_redo":d.can_redo(),"retained_revisions":d.retained_revisions()}),
                )
            };
        }
        let Some(obs) = current else {
            return fail(
                E::RigUnavailable,
                "Wait for the actual native authoring viewport",
            );
        };
        if self.observations.interacting("New Animation") {
            return fail(
                E::SessionConflict,
                "Finish the current editor pointer action",
            );
        }
        let mut s = self.state.borrow_mut();
        if s.rig_change_pending {
            return fail(
                E::SessionConflict,
                "Native reference rig selection is pending",
            );
        }
        let Some(d) = s.draft.as_ref() else {
            return fail(E::InvalidDocument, "No native reference editor");
        };
        let Some(family) = SkeletonType::from_key(&d.document().rig.identifier) else {
            return fail(E::RigUnavailable, "Unknown native authoring rig");
        };
        let fingerprint = match m2m_document::rig_identity_v1(&obs.skeleton_type, &obs.render.rest)
        {
            Ok(r) => r.fingerprint,
            Err(_) => return fail(E::RigMismatch, "Actual native rig identity unavailable"),
        };
        if d.document().rig.fingerprint != fingerprint {
            return fail(
                E::RigMismatch,
                "The rendered rig changed; read current rig catalog",
            );
        }
        if req.operation == Op::DraftAttach {
            if s.agent.is_some() {
                return fail(
                    E::SessionConflict,
                    "Only an explicitly approved GUI draft can be attached",
                );
            }
            if !s.handoff_available() {
                return fail(
                    E::ConfirmationRequired,
                    "Owner has not authorized this draft for MCP",
                );
            }
            let binding = s.handoff.as_ref().expect("checked handoff availability");
            let bytes = match d.json_bytes() {
                Ok(bytes) => bytes,
                Err(e) => return fail(E::InvalidDocument, &e),
            };
            if p["expected_revision"].as_u64() != Some(binding.revision)
                || p["expected_rig_fingerprint"].as_str() != Some(binding.rig_fingerprint.as_str())
                || p["document_digest"].as_str() != Some(binding.document_digest.as_str())
                || crate::display_adjustment::sha(&bytes) != binding.document_digest
            {
                return fail(
                    E::StaleRevision,
                    "Read the owner-authorized handoff details again",
                );
            }
            let revision = binding.revision;
            // Do not touch the actual document, revision, or edit history.
            s.handoff = None;
            s.prior = None;
            s.agent = Some(req.session_id.clone());
            s.delegated = true;
            s.gui_draft = false;
            // Ownership changes no pose. Force a new accepted frame token so
            // stale local dialogs/callbacks cannot overwrite the owned draft.
            s.generation = s.generation.wrapping_add(1);
            drop(s);
            (self.refresh)();
            self.status.set_text("MCP editing this draft");
            // Installed attach transfers ownership synchronously against the
            // already verified live rig and exact digest. No pose is changed.
            return ok(json!({
                "attached":true,"revision":revision,"rig_fingerprint":fingerprint
            }));
        }
        if req.operation == Op::ApplicationSelectRig {
            if p["expected_rig_fingerprint"].as_str() != Some(&fingerprint) {
                return fail(
                    E::RigMismatch,
                    "Read the exact current native authoring rig fingerprint",
                );
            }
            let Some(target) = p["rig"].as_str().and_then(SkeletonType::from_key) else {
                return fail(E::BadRequest, "Unknown native reference skeleton");
            };
            drop(s);
            return match self.begin_rig_change(target, false) {
                Ok(RigChange::Ready(value)) => ok(value),
                Err((e, m)) => fail(e, &m),
                Ok(RigChange::Pending(mut poll)) => {
                    let r = req.clone();
                    D::Deferred(Box::new(move |cancel| {
                        poll(cancel).map(|result| match result {
                            Ok(value) => r.success_response(value),
                            Err((e, m)) => r.error_response(r.error(e, &m)),
                        })
                    }))
                }
            };
        }
        if req.operation == Op::SavedOpen {
            if s.agent.is_some()
                || s.gui_draft
                || !d.document().channels.is_empty()
                || d.can_undo()
                || d.can_redo()
            {
                return fail(E::SessionConflict, "Finish the current native draft first");
            }
            let (Some(id), Some(digest), Some(expected)) = (
                p["stored_id"].as_str(),
                p["expected_digest"].as_str(),
                p["expected_rig_fingerprint"].as_str(),
            ) else {
                return fail(
                    E::BadRequest,
                    "Stored clip ID, digest and live fingerprint required",
                );
            };
            let Some(store) = &self.library else {
                return fail(E::CommitFailed, "Native saved library unavailable");
            };
            let entry = match store.get(id, digest) {
                Ok(v) => v,
                Err(e) => return fail(E::StaleRevision, &e),
            };
            if expected != fingerprint || entry.document.rig.fingerprint != fingerprint {
                return fail(
                    E::RigMismatch,
                    "Saved clip does not match the actual live authoring rig",
                );
            }
            let mut next = match entry.open(&self.assets) {
                Ok(v) => v,
                Err(e) => return fail(E::InvalidDocument, &e),
            };
            if let Some(name) = p["new_name"].as_str() {
                if name.trim().is_empty() || name.len() > 256 || name == entry.document.clip.name {
                    return fail(E::BadRequest, "Copy name must be distinct and nonempty");
                }
                match store.list() {
                    Ok(rows)
                        if rows.iter().any(|e| {
                            e.document.rig == entry.document.rig && e.document.clip.name == name
                        }) =>
                    {
                        return fail(
                            E::BadRequest,
                            "An authored clip already uses this name on the same rig",
                        )
                    }
                    Err(e) => return fail(E::CommitFailed, &e),
                    _ => {}
                }
                next.clear_saved_binding();
                next.set_source_name(Some(format!("saved:{}", entry.id)));
                let mut doc = next.document().clone();
                doc.clip.name = name.to_owned();
                if let Err(e) = next.adopt(doc) {
                    return fail(E::InvalidDocument, &e);
                }
            }
            if let Err(e) = next.raise_initial_revision(s.revision_floor) {
                return fail(E::InvalidDocument, &e);
            }
            let revision = next.document().revision;
            let validation = next.document().validation.clone();
            s.prior = s.draft.take();
            s.draft = Some(next);
            s.agent = Some(req.session_id.clone());
            s.gui_draft = false;
            s.delegated = false;
            s.handoff = None;
            s.committed = false;
            s.time = 0.;
            s.bone = 0;
            s.selected_key_time = None;
            s.playing = false;
            s.gui_previewing = false;
            s.generation = s.generation.wrapping_add(1);
            let generation = s.generation;
            drop(s);
            (self.refresh)();
            return self.await_edit_frame(req,generation,json!({"revision":revision,"validation":validation,"source_stored_id":entry.id,"source_digest":entry.digest}),None);
        }
        if req.operation == Op::DraftCreate {
            if s.agent.is_some() || s.gui_draft || !d.document().channels.is_empty() {
                return fail(
                    E::SessionConflict,
                    "An existing GUI or agent draft is protected; finish it first",
                );
            }
            let supplied = if p.get("document").is_some_and(|v| !v.is_null()) {
                match serde_json::from_value::<AnimationDocument>(p["document"].clone()) {
                    Ok(d) => Some(d),
                    Err(_) => {
                        return fail(E::InvalidDocument, "Invalid supplied animation document")
                    }
                }
            } else {
                None
            };
            let name = supplied
                .as_ref()
                .map(|d| d.clip.name.as_str())
                .or_else(|| p["name"].as_str())
                .unwrap_or("Untitled Authored Clip");
            let duration = supplied
                .as_ref()
                .map(|d| d.clip.duration_seconds)
                .or_else(|| p["duration_seconds"].as_f64())
                .unwrap_or(2.);
            let mut next = match AuthorDraft::create(&self.assets, family, name, duration) {
                Ok(d) => d,
                Err(e) => return fail(E::InvalidDocument, &e),
            };
            if next.document().rig.fingerprint != fingerprint {
                return fail(
                    E::RigMismatch,
                    "Reference rig no longer matches actual viewport",
                );
            }
            if let Some(doc) = supplied {
                if let Err(e) = next.adopt(doc) {
                    return fail(E::InvalidDocument, &e);
                }
            }
            if let Err(e) = next.raise_initial_revision(s.revision_floor) {
                return fail(E::InvalidDocument, &e);
            }
            let revision = next.document().revision;
            let validation = next.document().validation.clone();
            let prior = s.draft.take();
            s.prior = prior;
            s.draft = Some(next);
            s.agent = Some(req.session_id.clone());
            s.gui_draft = false;
            s.delegated = false;
            s.handoff = None;
            s.committed = false;
            s.playing = false;
            s.gui_previewing = false;
            s.time = 0.;
            s.bone = 0;
            s.selected_key_time = None;
            s.generation = s.generation.wrapping_add(1);
            let generation = s.generation;
            drop(s);
            (self.refresh)();
            self.status
                .set_text("Native MCP draft active · owner can take control");
            return self.await_edit_frame(
                req,
                generation,
                json!({"revision":revision,"validation":validation}),
                None,
            );
        }
        if s.agent.as_deref() != Some(&req.session_id) {
            return fail(
                E::SessionConflict,
                "Create an agent draft or ask the GUI owner to hand over their existing draft",
            );
        }
        if req.operation == Op::DraftCancel {
            if s.delegated {
                return fail(
                    E::ConfirmationRequired,
                    "Return the draft to its GUI owner instead of discarding it",
                );
            }
            drop(s);
            self.cancel(&req.session_id);
            return ok(json!({"cancelled":true}));
        }
        if s.committed
            && !matches!(
                req.operation,
                Op::DraftUndo | Op::DraftExport | Op::DraftEditHistory
            )
        {
            return fail(
                E::SessionConflict,
                "The draft is already committed; use retained revision undo or finish the session",
            );
        }
        if req.operation == Op::DraftUndo && !s.committed {
            return fail(E::SessionConflict, "Use draft edit undo before committing");
        }
        if matches!(req.operation, Op::DraftCommit | Op::DraftUndo) {
            let undo = req.operation == Op::DraftUndo;
            if p["expected_revision"].as_u64() != Some(d.document().revision) {
                return fail(E::StaleRevision, "Read current draft revision");
            }
            if s.playing {
                return fail(E::PreviewActive, "Pause native preview before committing");
            }
            if s.accepted != Some(s.generation) {
                return fail(
                    E::RigUnavailable,
                    "Wait for the current actual native frame",
                );
            }
            if p.get("document").is_some_and(|v| !v.is_null()) {
                let supplied =
                    match serde_json::from_value::<AnimationDocument>(p["document"].clone()) {
                        Ok(v) => v,
                        Err(_) => return fail(E::InvalidDocument, "Invalid commit document"),
                    };
                if &supplied != d.document() {
                    return fail(
                        E::StaleRevision,
                        "Commit document differs from the accepted draft",
                    );
                }
            }
            if self.library.is_none() {
                return fail(E::CommitFailed, "Native saved library unavailable");
            }
            let mut candidate = d.clone();
            if undo {
                let Some(target) = p["target_revision"].as_u64() else {
                    return fail(E::BadRequest, "Exact retained target revision required");
                };
                if target >= d.document().revision {
                    return fail(
                        E::BadRequest,
                        "Target must identify an earlier retained revision",
                    );
                }
                if let Err(e) = candidate.restore_retained(target) {
                    return fail(E::BadRequest, &e);
                }
                if candidate.document().clip.name != d.document().clip.name {
                    return fail(E::BadRequest, "Restoring a different clip name requires explicit saved-library identity reconciliation");
                }
            } else if let Err(e) = candidate.replace_document(d.document().clone()) {
                return fail(E::InvalidDocument, &e);
            }
            if let Err(e) = candidate.export() {
                return fail(E::CommitFailed, &e);
            }
            let revision = d.document().revision;
            let generation = s.generation;
            let title = if undo {
                format!(
                    "Restore authored clip {} to revision {}?",
                    d.document().clip.name,
                    p["target_revision"]
                )
            } else {
                format!("Save authored clip {}?", d.document().clip.name)
            };
            let detail = if undo {
                "MCP requests a new saved revision containing the exact retained document. The current saved revision will be replaced only on successful insertion."
            } else {
                "MCP requests a persistent authored-library commit of the current native animation."
            };
            drop(s);
            let Some((dialog, answer)) = self.confirmation(&title, detail) else {
                return fail(
                    E::ConfirmationRequired,
                    "Visible native owner confirmation unavailable",
                );
            };
            let a = self.clone();
            let r = req.clone();
            return D::Deferred(Box::new(move |cancel| {
                if cancel {
                    dialog.close();
                    return None;
                }
                match answer.get() {
                    None => None,
                    Some(false) => Some(
                        r.error_response(r.error(E::ConfirmationDenied, "Owner denied commit")),
                    ),
                    Some(true) => {
                        let mut s = a.state.borrow_mut();
                        if s.generation != generation
                            || s.agent.as_deref() != Some(&r.session_id)
                            || s.draft
                                .as_ref()
                                .is_none_or(|d| d.document().revision != revision)
                        {
                            return Some(r.error_response(
                                r.error(E::StaleRevision, "Draft changed before owner approval"),
                            ));
                        }
                        let result = a
                            .library
                            .as_ref()
                            .ok_or("Native saved library unavailable".to_owned())
                            .and_then(|store| {
                                store.save_with_catalog(&candidate, |entries| {
                                    a.explore.refresh_authored(entries)
                                })
                            });
                        match result {
                            Ok(entry) => {
                                candidate.bind_saved(entry.id.clone(), entry.digest.clone());
                                candidate.finish_commit();
                                s.draft = Some(candidate.clone());
                                s.committed = true;
                                s.revision_floor = entry.document.revision;
                                s.playing = false;
                                s.gui_previewing = false;
                                s.generation = s.generation.wrapping_add(1);
                                drop(s);
                                (a.refresh)();
                                (a.saved_refresh)();
                                Some(r.success_response(json!({"committed":true,"revision":entry.document.revision,"entry_id":entry.id,"stored_id":entry.id,"digest":entry.digest,"explore_refresh":true})))
                            }
                            Err(e) => Some(r.error_response(r.error(E::CommitFailed, &e))),
                        }
                    }
                }
            }));
        }
        let previous_clock = (s.time, s.playing);
        let d = s.draft.as_mut().expect("checked actual editor draft");
        match req.operation {
            Op::DraftValidate => {
                let supplied = if p.get("document").is_some_and(|v| !v.is_null()) {
                    match serde_json::from_value::<AnimationDocument>(p["document"].clone()) {
                        Ok(d) => Some(d),
                        Err(_) => {
                            return fail(E::InvalidDocument, "Invalid supplied animation document")
                        }
                    }
                } else {
                    None
                };
                let errors = d
                    .validate_candidate(supplied.as_ref().unwrap_or(d.document()))
                    .err()
                    .map(|e| vec![e])
                    .unwrap_or_default();
                ok(json!(AnimationValidation {
                    state: if errors.is_empty() {
                        ValidationState::Valid
                    } else {
                        ValidationState::Invalid
                    },
                    errors
                }))
            }
            Op::DraftSetKeyframes | Op::DraftEditUndo | Op::DraftEditRedo | Op::DraftImport => {
                if p["expected_revision"].as_u64() != Some(d.document().revision) {
                    return fail(E::StaleRevision, "Read the current native draft revision");
                }
                let previous = d.clone();
                let result = match req.operation {
                    Op::DraftSetKeyframes => {
                        let Some(id) = p["bone_id"].as_str() else {
                            return fail(E::BadRequest, "Bone ID required");
                        };
                        let property = match serde_json::from_value::<AnimationProperty>(
                            p["property"].clone(),
                        ) {
                            Ok(v) => v,
                            Err(_) => return fail(E::BadRequest, "Invalid property"),
                        };
                        let keys = match serde_json::from_value::<Vec<AnimationKeyframe>>(
                            p["keyframes"].clone(),
                        ) {
                            Ok(v) if !v.is_empty() => v,
                            _ => {
                                return fail(
                                    E::InvalidDocument,
                                    "Nonempty exact keyframe array required",
                                )
                            }
                        };
                        d.replace_channel(id, property, keys)
                    }
                    Op::DraftEditUndo => {
                        if d.undo() {
                            Ok(())
                        } else {
                            Err("No retained undo edit".into())
                        }
                    }
                    Op::DraftEditRedo => {
                        if d.redo() {
                            Ok(())
                        } else {
                            Err("No retained redo edit".into())
                        }
                    }
                    Op::DraftImport => {
                        match serde_json::from_value::<AnimationDocument>(p["document"].clone()) {
                            Ok(doc) => d.replace_document(doc),
                            Err(_) => Err("Invalid exact document".into()),
                        }
                    }
                    _ => unreachable!(),
                };
                if let Err(e) = result {
                    return fail(E::InvalidDocument, &e);
                }
                let result = json!({"revision":d.document().revision,"validation":d.document().validation,"can_undo":d.can_undo(),"can_redo":d.can_redo()});
                let length = d.document().clip.duration_seconds;
                s.time = s.time.min(length);
                s.generation = s.generation.wrapping_add(1);
                let generation = s.generation;
                drop(s);
                (self.refresh)();
                self.await_edit_frame(
                    req,
                    generation,
                    result,
                    Some((previous, previous_clock.0, previous_clock.1)),
                )
            }
            Op::DraftPreviewStart | Op::DraftPreviewStop => {
                let start = req.operation == Op::DraftPreviewStart;
                if start {
                    if p["expected_revision"].as_u64() != Some(d.document().revision) {
                        return fail(E::StaleRevision, "Read the current native draft revision");
                    }
                    if p.get("document").is_some_and(|v| {
                        !v.is_null() && serde_json::to_value(d.document()).ok().as_ref() != Some(v)
                    }) {
                        return fail(
                            E::InvalidDocument,
                            "Preview only the actual current native draft",
                        );
                    }
                }
                let previous = (s.time, s.playing);
                s.playing = start;
                s.time = 0.;
                s.clock = Instant::now();
                s.generation = s.generation.wrapping_add(1);
                let generation = s.generation;
                drop(s);
                let a = self.clone();
                let r = req.clone();
                D::Deferred(Box::new(move |cancel| {
                    let mut s = a.state.borrow_mut();
                    if cancel {
                        if s.generation == generation && s.agent.as_deref() == Some(&r.session_id) {
                            s.time = previous.0;
                            s.playing = previous.1;
                            s.generation = s.generation.wrapping_add(1);
                        }
                        return None;
                    }
                    if s.generation != generation || s.agent.as_deref() != Some(&r.session_id) {
                        return Some(r.error_response(r.error(
                            E::SessionConflict,
                            "Native editor changed before preview acceptance",
                        )));
                    }
                    if let Some((g, e)) = &s.render_error {
                        if *g == generation {
                            let e = e.clone();
                            s.time = previous.0;
                            s.playing = previous.1;
                            s.generation = s.generation.wrapping_add(1);
                            return Some(r.error_response(r.error(E::RigUnavailable, &e)));
                        }
                    }
                    if s.accepted != Some(generation) {
                        return None;
                    }
                    Some(r.success_response(json!({"previewing":start,"clip_name":s.draft.as_ref().map(|d|&d.document().clip.name)})))
                }))
            }
            _ => fail(
                E::UnknownOperation,
                "Native editor route has not yet been attached with its required authorization",
            ),
        }
    }
}

#[cfg(test)]
mod timeline_geometry_tests {
    use super::*;
    #[test]
    fn marker_edge_click_selects_exact_key_actual_drag_keeps_installed_absolute_mapping() {
        let duration = 4.;
        let width = 420;
        let key = 2.;
        let center = graph_x(key, width, duration);
        let hit_x = center + 5.;
        assert_eq!(marker_at(&[key], hit_x, 10., width, 20, duration), Some(key));
        let mut drag = MarkerDrag { from: key, pointer_x: hit_x, width, generation: 1, target: None };
        // Old release mapping changed time on an edge click without a move.
        assert!((graph_time(hit_x, width, duration).unwrap() - key).abs() > 0.01);
        assert_eq!(drag.drop_time(width), Some(key));
        // Real installed pointermove uses the absolute pointer position;
        // the release consumes the last actual move, not the press offset.
        drag.target = drag.move_target(20., width, duration);
        assert!((drag.drop_time(width).unwrap() - 2.25).abs() < 1e-10);
        assert!((drag.move_target(-20., width, duration).unwrap() - 1.85).abs() < 1e-10);
        assert_eq!(drag.move_target(-1000., width, duration), Some(0.));
        assert_eq!(drag.move_target(1000., width, duration), Some(duration));
        assert_eq!(drag.drop_time(width + 1), None);
        assert_eq!(drag.move_target(0., width + 1, duration), None);
        assert_eq!(drag.move_target(f64::NAN, width, duration), None);
    }

    #[test]
    fn current_camera_serial_cannot_authorize_stale_visible_gizmo_geometry() {
        use crate::author_manipulation::GizmoMode;
        let visible = AuthorOverlayRequest {
            bone: 1,
            mode: GizmoMode::Translate,
            space: Space::Local,
            axis: Some(GizmoAxis::X),
            dragging: false,
            world_position_start: [0.; 3],
            world_quaternion_start: [0., 0., 0., 1.],
            rotation_axis: [0.; 3],
        };
        assert!(exact_idle_overlay_matches(Some(&visible), Some(&visible)));
        assert!(exact_idle_overlay_matches(None, None));
        assert!(!exact_idle_overlay_matches(None, Some(&visible)));
        assert!(!exact_idle_overlay_matches(Some(&visible), None));
        let mut current = visible.clone();
        current.bone += 1;
        assert!(!exact_idle_overlay_matches(Some(&current), Some(&visible)));
        current = visible.clone();
        current.mode = GizmoMode::Rotate;
        assert!(!exact_idle_overlay_matches(Some(&current), Some(&visible)));
        current = visible.clone();
        current.space = Space::World;
        assert!(!exact_idle_overlay_matches(Some(&current), Some(&visible)));
        current = visible.clone();
        current.dragging = true;
        assert!(!exact_idle_overlay_matches(Some(&current), Some(&current)));
    }
    #[test]
    fn installed_ruler_intervals_endpoints_and_shared_inset() {
        assert_eq!(ruler_ticks(0.6), vec![0., 0.25, 0.5, 0.6]);
        assert_eq!(
            ruler_ticks(2.),
            vec![0., 0.25, 0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.]
        );
        assert_eq!(ruler_ticks(2.1), vec![0., 0.5, 1., 1.5, 2., 2.1]);
        assert_eq!(ruler_ticks(6.1), vec![0., 1., 2., 3., 4., 5., 6., 6.1]);
        let max = ruler_ticks(3600.);
        assert_eq!(max.len(), 3601);
        assert_eq!(max.last(), Some(&3600.));
        assert!(ruler_ticks(3600.01).is_empty());
        assert!(ruler_ticks(f64::INFINITY).is_empty());
        for w in [40, 200, 1024] {
            for t in [0., 0.5, 1.25, 2.5] {
                assert!((graph_time(graph_x(t, w, 2.5), w, 2.5).unwrap() - t).abs() < 1e-10);
            }
            assert_eq!(graph_x(0., w, 2.5), 10.);
            assert_eq!(graph_x(2.5, w, 2.5), f64::from(w - 10));
        }
    }
    #[test]
    fn exact_timeline_mapping_and_bounds() {
        for width in [21, 50, 128, 1024] {
            for t in [0., 0.125, 0.5, 1.25, 2.5] {
                assert!((lane_time(lane_x(t, width, 2.5), width, 2.5).unwrap() - t).abs() < 1e-10);
            }
        }
        assert_eq!(lane_time(-100., 200, 2.5), Some(0.));
        assert_eq!(lane_time(500., 200, 2.5), Some(2.5));
        assert!(lane_time(0., 0, 2.5).is_none());
        assert!(lane_time(f64::NAN, 200, 2.5).is_none());
    }
}
