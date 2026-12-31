//! GTK Remix page. Native drag targets, virtualized poster catalog, actual
//! Rust composition worker, full-resolution viewport playback and skeleton GLB
//! save dialog. Errors preserve the previous accepted result.
use crate::{
    catalog::{Assets, Clip},
    poster,
    remix_core::{self, NativeRemix, PrivateClip},
    viewport::{RenderReply, RenderRequest, ViewportWorker},
};
use gtk::{gdk, glib, prelude::*};
use m2m_document::{
    BoneNamingStructure, DownloadSettingsState, ExportContents, SettingsField,
};
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use mesh2motion_rust_fork_desktop_mcp::{
    AuthoringErrorCode as E, AuthoringOperation as Op, AuthoringRequest,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{mpsc::sync_channel, Arc},
    time::Instant,
};
struct ResultClip {
    result: NativeRemix,
    file: PrivateClip,
}
struct State {
    upper: usize,
    lower: usize,
    requested: u64,
    accepted: u64,
    dirty: bool,
    result: Option<Rc<ResultClip>>,
    rendered: Option<(u64, f32)>,
    revision: u64,
    committed_slots: (usize, usize),
    prior: Option<RemixSnapshot>,
    error: Option<(u64, String)>,
    pending_commit: bool,
    playback_epoch: u64,
    time: f32,
    playing: bool,
    clock: Instant,
    bones: bool,
    wire: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    orthographic: bool,
}
#[derive(Clone)]
struct RemixSnapshot {
    slots: (usize, usize),
    result: Option<Rc<ResultClip>>,
    revision: u64,
    time: f32,
    playing: bool,
}
impl State {
    // All playback mutations (GUI and MCP) share the exact render generation,
    // epoch and clock invalidation. An older frame cannot certify a new seek.
    fn playback_editable(&self) -> bool {
        !self.dirty
            && self.requested == self.accepted
            && !self.pending_commit
            && self.result.is_some()
    }
    fn begin_playback(&mut self, time: f32, playing: bool) -> (u64, u64) {
        self.time = time;
        self.playing = playing;
        self.requested = self.requested.wrapping_add(1);
        self.accepted = self.requested;
        self.rendered = None;
        self.error = None;
        self.clock = Instant::now();
        self.playback_epoch = self.playback_epoch.wrapping_add(1);
        (self.accepted, self.playback_epoch)
    }
    fn ready(&self) -> bool {
        !self.dirty
            && self.requested == self.accepted
            && self.rendered.is_some_and(|(g, _)| g == self.accepted)
            && !self.pending_commit
            && self.result.is_some()
    }
    fn snapshot(&self) -> RemixSnapshot {
        RemixSnapshot {
            slots: self.committed_slots,
            result: self.result.clone(),
            revision: self.revision,
            time: self.time,
            playing: self.playing,
        }
    }
    fn start(&mut self, upper: usize, lower: usize) -> u64 {
        if self.prior.is_none()
            && self.result.is_some()
            && !self.pending_commit
            && self.committed_slots == (self.upper, self.lower)
        {
            self.prior = Some(self.snapshot());
        }
        self.upper = upper;
        self.lower = lower;
        self.requested = self.requested.wrapping_add(1);
        self.dirty = true;
        self.error = None;
        self.requested
    }
    fn restore(&mut self, old: RemixSnapshot) {
        (self.upper, self.lower) = old.slots;
        self.committed_slots = old.slots;
        self.result = old.result;
        self.revision = old.revision;
        self.time = old.time;
        self.playing = old.playing;
        self.clock = Instant::now();
        self.requested = self.requested.wrapping_add(1);
        self.accepted = self.requested;
        self.rendered = None;
        self.dirty = false;
        self.pending_commit = false;
        self.prior = None;
    }
    fn failed(&mut self, generation: u64, message: String) {
        if let Some(old) = self.prior.take() {
            self.restore(old);
        } else {
            self.pending_commit = false;
            self.dirty = false;
        }
        self.error = Some((generation, message));
    }
}
fn sync_slots(s: &State, clips: &[Clip], slots: &[gtk::Button; 2]) {
    for (i, id) in [s.upper, s.lower].into_iter().enumerate() {
        let half = if i == 0 { "Upper body" } else { "Lower body" };
        let name = &clips[id].label;
        if let Some(row) = slots[i].child().and_downcast::<gtk::Box>() {
            if let Some(text) = row.last_child().and_downcast::<gtk::Label>() {
                text.set_text(name);
            }
        }
        slots[i].set_tooltip_text(Some(&format!(
            "{half}: {name}. Drop an animation here to replace it."
        )));
    }
}

// Exact 40x64 figure geometry from installed composer/index.html. GTK
// paints it at 20x32 logical pixels, with palette colors instead of a new asset.
fn rounded_rect(c: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::FRAC_PI_2;
    c.new_sub_path();
    c.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.);
    c.arc(x + w - r, y + h - r, r, 0., FRAC_PI_2);
    c.arc(x + r, y + h - r, r, FRAC_PI_2, 2. * FRAC_PI_2);
    c.arc(x + r, y + r, r, 2. * FRAC_PI_2, 3. * FRAC_PI_2);
    c.close_path();
}
fn slot_figure(upper: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_size_request(20, 32);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.set_draw_func(move |w, c, width, height| {
        let scale = (f64::from(width) / 40.).min(f64::from(height) / 64.);
        c.translate(
            (f64::from(width) - 40. * scale) / 2.,
            (f64::from(height) - 64. * scale) / 2.,
        );
        c.scale(scale, scale);
        let style = w.style_context();
        let bright = style
            .lookup_color("wk_text")
            .unwrap_or_else(|| style.color());
        let dim = style
            .lookup_color("wk_control")
            .unwrap_or_else(|| style.color());
        let color = |highlight| {
            let rgba = if highlight { &bright } else { &dim };
            c.set_source_rgba(
                f64::from(rgba.red()),
                f64::from(rgba.green()),
                f64::from(rgba.blue()),
                if highlight { 1. } else { 0.45 },
            );
        };
        color(upper);
        c.arc(20., 7., 6., 0., std::f64::consts::TAU);
        let _ = c.fill();
        for (x, y, w, h, r) in [
            (13., 14., 14., 17., 3.),
            (6., 15., 5., 17., 2.5),
            (29., 15., 5., 17., 2.5),
        ] {
            rounded_rect(c, x, y, w, h, r);
            let _ = c.fill();
        }
        color(!upper);
        for (x, y, w, h, r) in [
            (13., 32., 14., 6., 2.),
            (13., 39., 6., 22., 3.),
            (21., 39., 6., 22., 3.),
        ] {
            rounded_rect(c, x, y, w, h, r);
            let _ = c.fill();
        }
    });
    area
}
fn slot_button(upper: bool) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("remix-slot");
    b.set_hexpand(true);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&slot_figure(upper));
    let name = label("—", "anim-name");
    name.set_hexpand(true);
    name.set_wrap(true);
    name.set_lines(2);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    row.append(&name);
    b.set_child(Some(&row));
    b
}
fn drag_grip() -> gtk::DrawingArea {
    let grip = gtk::DrawingArea::new();
    grip.set_size_request(30, 32);
    grip.set_halign(gtk::Align::Start);
    grip.set_valign(gtk::Align::Start);
    // GTK DragSource attached to the full tile owns native drag initiation,
    // including the grip; no WebKit pointer workaround or duplicate resolver.
    grip.set_can_target(false);
    grip.set_draw_func(|w, c, _, _| {
        let style = w.style_context();
        let fg = style
            .lookup_color("wk_text")
            .unwrap_or_else(|| style.color());
        for x in [9.5, 14.5] {
            for y in [9.5, 14.5, 19.5] {
                c.set_source_rgba(0., 0., 0., 0.6);
                c.arc(x, y, 2., 0., std::f64::consts::TAU);
                let _ = c.fill();
                c.set_source_rgba(
                    f64::from(fg.red()),
                    f64::from(fg.green()),
                    f64::from(fg.blue()),
                    0.85,
                );
                c.arc(x, y, 1.5, 0., std::f64::consts::TAU);
                let _ = c.fill();
            }
        }
    });
    grip
}
fn tile_overlay(item: &gtk::ListItem) -> Option<gtk::Overlay> {
    item.child()
        .and_downcast::<gtk::Box>()?
        .first_child()
        .and_downcast::<gtk::Overlay>()
}
fn sync_tile_markers(item: &gtk::ListItem, upper: usize, lower: usize) {
    let Some(id) = clip_id(item) else { return };
    let Some(col) = item.child().and_downcast::<gtk::Box>() else {
        return;
    };
    let Some(overlay) = tile_overlay(item) else {
        return;
    };
    let Some(badges) = overlay.last_child().and_downcast::<gtk::Box>() else {
        return;
    };
    if let Some(b) = badges.first_child() {
        b.set_visible(id == upper);
    }
    if let Some(b) = badges.last_child() {
        b.set_visible(id == lower);
    }
    if id == upper || id == lower {
        col.add_css_class("remix-in-slot");
    } else {
        col.remove_css_class("remix-in-slot");
    }
}
type MountedTiles = Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>;
fn sync_mounted_markers(mounted: &MountedTiles, upper: usize, lower: usize) {
    mounted.borrow_mut().retain(|weak| {
        if let Some(item) = weak.upgrade() {
            sync_tile_markers(&item, upper, lower);
            true
        } else {
            false
        }
    });
}
fn focused_clip(grid: &gtk::GridView, mounted: &MountedTiles) -> Option<usize> {
    let focused = grid.root()?.focus()?;
    mounted
        .borrow()
        .iter()
        .filter_map(glib::WeakRef::upgrade)
        .find_map(|item| {
            let col = item.child()?;
            // GTK may focus the list item's wrapper rather than the tile child.
            let owns_focus = focused == col
                || focused.is_ancestor(&col)
                || col.parent().is_some_and(|parent| parent == focused);
            owns_focus.then(|| clip_id(&item)).flatten()
        })
}
fn accepted_drop(text: &str, active: Option<usize>, count: usize) -> Option<usize> {
    let id = active?;
    (id < count && text == format!("m2m-remix:{id}")).then_some(id)
}
fn shortcut_slot(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<usize> {
    if modifiers.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::META_MASK
            | gdk::ModifierType::SUPER_MASK,
    ) {
        return None;
    }
    match key.to_unicode()?.to_ascii_lowercase() {
        'u' => Some(0),
        'l' => Some(1),
        _ => None,
    }
}

pub struct RemixView {
    pub root: gtk::Box,
    pub authority: RemixAuthority,
}
#[derive(Clone)]
pub struct RemixAuthority {
    state: Rc<RefCell<State>>,
    clips: Arc<Vec<Clip>>,
    slots: [gtk::Button; 2],
    observations: crate::app_state::Observations,
    default: usize,
}
impl RemixAuthority {
    fn state_value(&self, offset: usize, limit: usize) -> Value {
        let s = self.state.borrow();
        let obs = self.observations.get("Remix");
        let fingerprint = obs
            .as_ref()
            .and_then(|o| m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest).ok())
            .map(|r| r.fingerprint);
        let ready = s.ready() && fingerprint.is_some();
        let token_bytes = serde_json::to_vec(&json!([
            fingerprint,
            self.clips[s.upper].id,
            self.clips[s.lower].id,
            ready,
            s.revision,
            self.clips
                .iter()
                .map(|c| (&c.id, &c.label))
                .collect::<Vec<_>>()
        ]))
        .expect("bounded serializable native catalog");
        let token = Sha256::digest(token_bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let composed=s.result.as_ref().filter(|_|ready).map(|c|json!({"name":c.result.name,"duration_seconds":c.result.duration,"tracks":obs.as_ref().and_then(|o|o.render.track_count)}));
        let playback=s.result.as_ref().filter(|_|ready).map(|c|json!({"clip_name":c.result.name,"duration_seconds":c.result.duration,"time_seconds":s.rendered.map(|(_,t)|t),"playing":s.playing})).unwrap_or_else(||json!({"clip_name":null,"duration_seconds":null,"time_seconds":null,"playing":false}));
        json!({"state_token":token,"ready":ready,"rig_fingerprint":fingerprint,"playback":playback,
            "upper_id":self.clips[s.upper].id,"lower_id":self.clips[s.lower].id,"default_id":self.clips[self.default].id,
            "composed_id":ready.then(||format!("remix-{token}")),"composed_clip":composed,
            "total":self.clips.len(),"offset":offset,"next_offset":(offset.saturating_add(limit)<self.clips.len()).then_some(offset.saturating_add(limit)),
            "entries":self.clips.iter().skip(offset).take(limit).map(|c|json!({"id":c.id,"name":c.label,"state":"ready"})).collect::<Vec<_>>()})
    }
    pub fn export_snapshot(
        &self,
        req: &AuthoringRequest,
    ) -> Result<crate::managed_artifact::ExportSnapshot, crate::managed_artifact::ExportError> {
        let err = |e, msg: &str| (e, msg.to_owned());
        let p = &req.payload;
        let before = self.state_value(0, 24);
        if before["ready"] != true || self.observations.interacting("Remix") {
            return Err(err(
                E::SessionConflict,
                "Wait for the actual composed native Remix frame",
            ));
        }
        if before["state_token"] != p["expected_catalog_revision"] {
            return Err(err(
                E::StaleRevision,
                "Read current exact Remix state before export",
            ));
        }
        if before["rig_fingerprint"] != p["expected_rig_fingerprint"] {
            return Err(err(
                E::RigMismatch,
                "Read current exact native Remix rig fingerprint",
            ));
        }
        let Some(selections) = p["selections"].as_array().filter(|a| a.len() == 1) else {
            return Err(err(
                E::BadRequest,
                "Select exactly the accepted composed Remix clip",
            ));
        };
        if selections[0]["animation_id"] != before["composed_id"]
            || selections[0]["mirror_export_mode"] != "none"
            || p["retarget"] != false
        {
            return Err(err(
                E::BadRequest,
                "Select exact composed ID and no mirror/retarget",
            ));
        }
        let contents = p["contents"]
            .as_str()
            .filter(|v| matches!(*v, "full" | "skeleton"))
            .ok_or_else(|| err(E::BadRequest, "Unsupported Remix export contents"))?;
        let naming = p["bone_naming"]
            .as_str()
            .filter(|v| matches!(*v, "default" | "mixamo"))
            .ok_or_else(|| err(E::BadRequest, "Unsupported Remix bone naming"))?;
        let accepted = self
            .state
            .borrow()
            .result
            .clone()
            .ok_or_else(|| err(E::RigUnavailable, "Actual native Remix clip unavailable"))?;
        let bytes = remix_export_glb(
            &accepted.result,
            ExportContents::from_wire(contents).expect("validated contents"),
            BoneNamingStructure::from_wire(naming).expect("validated naming"),
            None,
        )
        .map_err(|e| err(E::InvalidDocument, &e))?;
        Ok(crate::managed_artifact::ExportSnapshot {
            bytes,
            contents: contents.into(),
            bone_naming: naming.into(),
            animation_count: 1,
            animation_ids: vec![selections[0]["animation_id"]
                .as_str()
                .ok_or_else(|| err(E::BadRequest, "Invalid exact composed ID"))?
                .into()],
        })
    }
    pub fn dispatch(&self, req: &AuthoringRequest) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        if req.operation == Op::RemixState {
            let offset = req.payload["offset"].as_u64().unwrap_or(0);
            let limit = req.payload["limit"].as_u64().unwrap_or(24);
            if offset > 10_000 || !(1..=100).contains(&limit) {
                return fail(E::BadRequest, "Invalid Remix catalog page");
            }
            return D::Immediate(
                req.success_response(self.state_value(offset as usize, limit as usize)),
            );
        }
        let before = self.state_value(0, 24);
        if before["state_token"] != req.payload["expected_state_token"] {
            return fail(E::StaleRevision, "Read current exact Remix state");
        }
        if before["ready"] != true || self.observations.interacting("Remix") {
            return fail(
                E::SessionConflict,
                "Remix composition or pointer interaction is active",
            );
        }
        match req.operation {
            Op::RemixSetSlots => {
                let Some(upper) = self
                    .clips
                    .iter()
                    .position(|c| req.payload["upper_id"].as_str() == Some(&c.id))
                else {
                    return fail(E::BadRequest, "Unknown upper animation ID");
                };
                let Some(lower) = self
                    .clips
                    .iter()
                    .position(|c| req.payload["lower_id"].as_str() == Some(&c.id))
                else {
                    return fail(E::BadRequest, "Unknown lower animation ID");
                };
                let mut s = self.state.borrow_mut();
                if (upper, lower) == (s.upper, s.lower) {
                    drop(s);
                    return D::Immediate(req.success_response(before));
                }
                let old = s.snapshot();
                let epoch = s.playback_epoch;
                let generation = s.start(upper, lower);
                sync_slots(&s, &self.clips, &self.slots);
                drop(s);
                let a = self.clone();
                let r = req.clone();
                let mut old = Some(old);
                D::Deferred(Box::new(move |cancel| {
                    let mut s = a.state.borrow_mut();
                    if let Some((g, e)) = &s.error {
                        if *g == generation {
                            return (!cancel)
                                .then(|| r.error_response(r.error(E::RigUnavailable, e)));
                        }
                    }
                    if s.requested != generation || s.playback_epoch != epoch {
                        return (!cancel).then(|| {
                            r.error_response(r.error(
                                E::SessionConflict,
                                "Owner changed Remix during pending request",
                            ))
                        });
                    }
                    if cancel {
                        if let Some(old) = old.take() {
                            s.restore(old);
                            sync_slots(&s, &a.clips, &a.slots);
                            a.observations.clear("Remix");
                        }
                        return None;
                    }
                    if !s.ready() {
                        return None;
                    }
                    drop(s);
                    Some(r.success_response(a.state_value(0, 24)))
                }))
            }
            Op::RemixPlayback => {
                if before["composed_id"] != req.payload["composed_id"] {
                    return fail(E::StaleRevision, "Read current composed Remix identity");
                }
                let mut s = self.state.borrow_mut();
                let duration = s.result.as_ref().unwrap().result.duration;
                let previous = (s.time, s.playing);
                let observed = s.rendered.unwrap().1;
                let action = req.payload["action"].as_str().unwrap_or("");
                match action {
                    "play" => {
                        if !req.payload["time_seconds"].is_null() {
                            return fail(E::BadRequest, "Play takes no seek time");
                        }
                        s.playing = true;
                    }
                    "pause" => {
                        if !req.payload["time_seconds"].is_null() {
                            return fail(E::BadRequest, "Pause takes no seek time");
                        }
                        s.playing = false;
                        s.time = observed;
                    }
                    "seek" => {
                        let Some(time) = req.payload["time_seconds"]
                            .as_f64()
                            .filter(|t| t.is_finite() && *t >= 0. && *t <= f64::from(duration))
                        else {
                            return fail(E::BadRequest, "Seek outside actual duration");
                        };
                        s.playing = false;
                        s.time = time as f32;
                    }
                    _ => return fail(E::BadRequest, "Unknown Remix playback action"),
                }
                let target = s.time;
                let playing = s.playing;
                // New generation makes a pending older playback frame incapable of
                // satisfying this seek/pause/readback or overwriting it later.
                let (generation, epoch) = s.begin_playback(target, playing);
                drop(s);
                self.observations.clear("Remix");
                let r = req.clone();
                let a = self.clone();
                D::Deferred(Box::new(move |cancel| {
                    let mut s = a.state.borrow_mut();
                    if s.requested != generation || s.playback_epoch != epoch {
                        return (!cancel).then(|| {
                            r.error_response(
                                r.error(E::SessionConflict, "Owner changed Remix playback"),
                            )
                        });
                    }
                    let render_error = s
                        .error
                        .as_ref()
                        .filter(|(g, _)| *g == generation)
                        .map(|(_, e)| e.clone());
                    if cancel || render_error.is_some() {
                        s.time = previous.0;
                        s.playing = previous.1;
                        s.clock = Instant::now();
                        s.requested = s.requested.wrapping_add(1);
                        s.accepted = s.requested;
                        s.rendered = None;
                        a.observations.clear("Remix");
                        return if cancel {
                            None
                        } else {
                            render_error.map(|e| r.error_response(r.error(E::RigUnavailable, &e)))
                        };
                    }
                    let (g, t) = s.rendered?;
                    if g != generation
                        || if playing {
                            t == observed && duration > 0. && !previous.1
                        } else {
                            t.to_bits() != target.to_bits()
                        }
                    {
                        return None;
                    }
                    drop(s);
                    Some(r.success_response(a.state_value(0, 24)))
                }))
            }
            _ => fail(E::UnknownOperation, "Native Remix operation not attached"),
        }
    }
}
// Single actual full/skeleton animation export used by GUI and MCP. MCP
// retains its previously qualified clip name; installed Composer GUI cleans
// only its exported snapshot, without renaming the live composed clip.
fn remix_export_glb(
    result: &NativeRemix,
    contents: ExportContents,
    naming: BoneNamingStructure,
    export_name: Option<&str>,
) -> Result<Vec<u8>, String> {
    let full = contents == ExportContents::Full;
    let mut bytes = if full {
        let model = crate::display_export::bounded(&result.model)?;
        crate::full_glb_export::append_animations(
            &model,
            &[(export_name.unwrap_or(&result.name), result.bytes.clone())],
        )?
    } else if let Some(name) = export_name.filter(|name| *name != result.name) {
        let parsed = m2m_glb::parse_glb(&result.bytes).map_err(|e| e.to_string())?;
        let mut doc = parsed.json().clone();
        let animation = doc["animations"]
            .as_array_mut()
            .filter(|a| a.len() == 1)
            .ok_or("Expected one composed animation")?;
        animation[0]["name"] = json!(name);
        crate::full_glb_export::encode(&doc, crate::full_glb_export::binary(&result.bytes)?)?
    } else {
        result.bytes.clone()
    };
    if naming == BoneNamingStructure::Mixamo {
        bytes = remix_mixamo(&bytes, full)?;
    }
    Ok(bytes)
}
fn clean_export_name(name: &str) -> String {
    // Installed ComposerExport.clean_name, including ECMAScript whitespace
    // (not Rust's slightly different Unicode White_Space definition).
    let whitespace = |c: char| {
        matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
    };
    let mut out = String::new();
    let mut pending = false;
    for c in name.trim_matches(whitespace).chars() {
        if whitespace(c) {
            pending = true;
        } else {
            if pending {
                out.push('_');
                pending = false;
            }
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                out.push(c);
            }
        }
    }
    if out.is_empty() {
        "Animation_Remix".into()
    } else {
        out
    }
}
#[derive(Clone, Copy)]
struct RemixDownloadOptions {
    shared: DownloadSettingsState,
    // Existing native contained glTF extension, not an installed enum value.
    gltf: bool,
}
impl RemixDownloadOptions {
    fn defaults() -> Self {
        Self {
            shared: DownloadSettingsState::defaults(),
            gltf: false,
        }
    }
    fn extension(self) -> &'static str {
        if self.gltf {
            "gltf"
        } else {
            self.shared.export_format.wire()
        }
    }
    fn preset(self) -> Option<&'static str> {
        (self.extension() == "fbx").then(|| self.shared.fbx_export_preset.wire())
    }
    fn filter_name(self) -> &'static str {
        match (self.extension(), self.preset()) {
            ("gltf", _) => "glTF (contained JSON)",
            ("fbx", Some("unreal")) => "FBX (Unreal)",
            ("fbx", _) => "FBX (Unity)",
            _ => "GLB (binary)",
        }
    }
    fn validate(self) -> Result<(), RemixExportRefusal> {
        if self.preset().is_some() && self.shared.export_contents != ExportContents::Full {
            Err(RemixExportRefusal::SkeletonFbx)
        } else {
            Ok(())
        }
    }
    fn validate_path(self, path: &std::path::Path) -> Result<(), RemixExportRefusal> {
        self.validate()?;
        if path
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.eq_ignore_ascii_case(self.extension()))
        {
            Ok(())
        } else {
            Err(RemixExportRefusal::ExtensionMismatch)
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RemixExportRefusal {
    SkeletonFbx,
    ExtensionMismatch,
}
impl std::fmt::Display for RemixExportRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::SkeletonFbx => "FBX_UNSUPPORTED: Native Remix skeleton-only FBX writer not qualified; choose GLB/glTF or full model.",
            Self::ExtensionMismatch => "BAD_REQUEST: Filename extension does not match the explicitly chosen export format.",
        })
    }
}
fn radio_row(
    parent: &gtk::Box,
    heading: &str,
    options: &[&str],
    selected: usize,
) -> Vec<gtk::CheckButton> {
    parent.append(&label(heading, "panel-header"));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let mut buttons: Vec<gtk::CheckButton> = Vec::new();
    for (i, name) in options.iter().enumerate() {
        let b = gtk::CheckButton::with_label(name);
        if let Some(first) = buttons.first() {
            b.set_group(Some(first));
        }
        b.set_active(i == selected);
        row.append(&b);
        buttons.push(b);
    }
    parent.append(&row);
    buttons
}
fn settings_radios(
    buttons: Vec<gtk::CheckButton>,
    wires: &[&'static str],
    state: &Rc<RefCell<RemixDownloadOptions>>,
    field: SettingsField,
) {
    for (button, wire) in buttons.into_iter().zip(wires.iter().copied()) {
        let state = state.clone();
        button.connect_toggled(move |b| {
            if b.is_active() {
                state.borrow_mut().shared.apply_radio_value(field, wire);
            }
        });
    }
}
fn remix_download_options() -> (gtk::MenuButton, Rc<RefCell<RemixDownloadOptions>>) {
    let state = Rc::new(RefCell::new(RemixDownloadOptions::defaults()));
    let menu = gtk::MenuButton::new();
    menu.set_label("▾");
    menu.set_tooltip_text(Some("Download options"));
    menu.add_css_class("tool-btn");
    let pop = gtk::Popover::new();
    pop.set_autohide(true);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.add_css_class("panel");
    body.set_margin_start(10);
    body.set_margin_end(10);
    body.set_margin_top(10);
    body.set_margin_bottom(10);
    body.append(&label("Download Options", "panel-header"));
    if m2m_document::bone_naming_section_visible("human") {
        settings_radios(
            radio_row(&body, "Bone Naming Pattern", &["Default", "Mixamo"], 0),
            &["default", "mixamo"],
            &state,
            SettingsField::BoneNamingStructure,
        );
    }
    let formats = radio_row(
        &body,
        "File Format",
        &["GLB", "FBX 7.4", "glTF (native)"],
        0,
    );
    let presets = gtk::Box::new(gtk::Orientation::Vertical, 3);
    settings_radios(
        radio_row(&presets, "FBX Preset", &["Unreal", "Unity"], 0),
        &["unreal", "unity"],
        &state,
        SettingsField::FbxExportPreset,
    );
    presets.set_visible(!m2m_document::fbx_preset_section_hidden(
        state.borrow().shared.export_format,
    ));
    body.append(&presets);
    for (button, wire) in formats.into_iter().zip(["glb", "fbx", "gltf"]) {
        let state = state.clone();
        let presets = presets.clone();
        button.connect_toggled(move |b| {
            if !b.is_active() {
                return;
            }
            let mut s = state.borrow_mut();
            s.gltf = wire == "gltf";
            let shared_wire = if s.gltf { "glb" } else { wire };
            s.shared
                .apply_radio_value(SettingsField::ExportFormat, shared_wire);
            presets.set_visible(!m2m_document::fbx_preset_section_hidden(
                s.shared.export_format,
            ));
        });
    }
    settings_radios(
        radio_row(&body, "Contents", &["Default", "Skeleton + Animations"], 0),
        &["full", "skeleton"],
        &state,
        SettingsField::ExportContents,
    );
    pop.set_child(Some(&body));
    menu.set_popover(Some(&pop));
    (menu, state)
}
fn export_notice(
    parent: Option<&gtk::Window>,
    status: &gtk::Label,
    result: Result<(), String>,
    name: &str,
) {
    let (title, message, kind) = match result {
        Ok(()) => (
            "Export complete",
            format!("Saved {name}."),
            gtk::MessageType::Info,
        ),
        Err(e) => ("Export failed", e, gtk::MessageType::Error),
    };
    status.set_text(&message);
    let dialog = gtk::MessageDialog::builder()
        .modal(true)
        .message_type(kind)
        .buttons(gtk::ButtonsType::Close)
        .text(title)
        .secondary_text(&message)
        .build();
    if let Some(parent) = parent {
        dialog.set_transient_for(Some(parent));
    }
    dialog.connect_response(|d, _| d.close());
    dialog.present();
}
const REMIX_FPS: f32 = 30.;
fn frame_step(time: f32, duration: f32, direction: f32) -> f32 {
    (time + direction / REMIX_FPS).clamp(0., duration)
}
#[derive(Clone, Copy)]
struct ScrubSession {
    revision: u64,
    generation: u64,
    epoch: u64,
    resume: bool,
}
impl ScrubSession {
    fn matches(self, s: &State) -> bool {
        s.playback_editable()
            && self.revision == s.revision
            && self.generation == s.accepted
            && self.epoch == s.playback_epoch
    }
}
pub(crate) fn remix_mixamo(bytes: &[u8], full: bool) -> Result<Vec<u8>, String> {
    let source = m2m_glb::parse_glb(bytes).map_err(|e| e.to_string())?;
    let mut doc = source.json().clone();
    let indices: std::collections::BTreeSet<usize> = if full {
        doc["skins"]
            .as_array()
            .ok_or("Missing actual Human skin")?
            .iter()
            .flat_map(|s| s["joints"].as_array().into_iter().flatten())
            .map(|n| {
                n.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("Invalid joint index")
            })
            .collect::<Result<_, _>>()?
    } else {
        (0..doc["nodes"]
            .as_array()
            .ok_or("Missing skeleton nodes")?
            .len())
            .collect()
    };
    let nodes = doc["nodes"].as_array_mut().ok_or("Missing actual nodes")?;
    let mut names = std::collections::HashSet::new();
    let mut mapped = 0;
    for i in indices {
        let node = nodes.get_mut(i).ok_or("Invalid joint index")?;
        let current = node["name"].as_str().ok_or("Unnamed joint")?;
        let new = m2m_retarget_map::map_source_bone_name_to_mixamo(current)
            .map_err(|e| format!("Mixamo mapping: {e:?}"))?;
        if new.is_some() {
            mapped += 1;
        }
        let name = new.unwrap_or(current).to_string();
        if !names.insert(name.clone()) {
            return Err("Duplicate mapped Human bone".into());
        }
        node["name"] = json!(name);
    }
    if mapped != 65 {
        return Err(format!(
            "Expected canonical Human 65 mapped bones, got {mapped}"
        ));
    }
    crate::full_glb_export::encode(&doc, crate::full_glb_export::binary(bytes)?)
}
fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class(class);
    l.set_xalign(0.);
    l
}
fn button(text: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class(class);
    b
}
fn clip_id(item: &gtk::ListItem) -> Option<usize> {
    item.item()?
        .downcast::<gtk::StringObject>()
        .ok()?
        .string()
        .parse()
        .ok()
}
fn matches_filter(name: &str, tags: &[String], normalized_query: &str) -> bool {
    normalized_query.is_empty()
        || name
            .to_lowercase()
            .replace('_', " ")
            .contains(normalized_query)
        || tags
            .iter()
            .any(|tag| tag.to_lowercase().contains(normalized_query))
}
fn update_filter(model: &gtk::StringList, clips: &[Clip], query: &str, count: &gtk::Label) {
    let q = query.to_lowercase().replace('_', " ");
    let q = q.trim();
    let ids = clips
        .iter()
        .enumerate()
        .filter(|(_, c)| matches_filter(&c.animation.name, &c.animation.tags, q))
        .map(|(i, _)| i.to_string())
        .collect::<Vec<_>>();
    let refs = ids.iter().map(String::as_str).collect::<Vec<_>>();
    model.splice(0, model.n_items(), &refs);
    count.set_text(&format!(
        "{} {}",
        ids.len(),
        if ids.len() == 1 { "result" } else { "results" }
    ));
}
fn choose(
    state: &Rc<RefCell<State>>,
    slot: usize,
    id: usize,
    clips: &[Clip],
    slots: &[gtk::Button; 2],
) {
    if id >= clips.len() {
        return;
    }
    let mut s = state.borrow_mut();
    let (upper, lower) = if slot == 0 {
        (id, s.lower)
    } else {
        (s.upper, id)
    };
    if (upper, lower) != (s.upper, s.lower) {
        s.start(upper, lower);
        sync_slots(&s, clips, slots);
    }
}
pub fn build(
    assets: Arc<Assets>,
    status: gtk::Label,
    shared: crate::settings::SharedSettings,
    observations: crate::app_state::Observations,
) -> Result<RemixView, String> {
    let clips = Arc::new(assets.clips(SkeletonType::Human, PreviewTheme::Dark)?);
    let idle = clips
        .iter()
        .position(|c| c.id == "Idle_A")
        .ok_or("Missing actual Idle A source")?;
    let state = Rc::new(RefCell::new(State {
        upper: idle,
        lower: idle,
        requested: 1,
        accepted: 0,
        dirty: true,
        result: None,
        rendered: None,
        revision: 0,
        committed_slots: (idle, idle),
        prior: None,
        error: None,
        pending_commit: false,
        playback_epoch: 0,
        time: 0.,
        playing: true,
        clock: Instant::now(),
        bones: false,
        wire: false,
        yaw: 0.35,
        pitch: 0.15,
        zoom: 1.,
        pan: [0.; 2],
        orthographic: false,
    }));
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.set_vexpand(true);
    let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    paned.set_hexpand(true);
    paned.set_vexpand(true);
    root.append(&paned);
    let center = gtk::Box::new(gtk::Orientation::Vertical, 4);
    center.set_hexpand(true);
    center.set_vexpand(true);
    let viewport = gtk::Overlay::new();
    viewport.set_vexpand(true);
    viewport.add_css_class("viewport");
    viewport.add_css_class("workshop-viewport");
    viewport.set_overflow(gtk::Overflow::Hidden);
    let pic = gtk::Picture::new();
    pic.set_can_shrink(true);
    pic.set_hexpand(true);
    pic.set_vexpand(true);
    viewport.set_child(Some(&pic));
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tools.set_halign(gtk::Align::Start);
    tools.set_valign(gtk::Align::Start);
    tools.set_margin_top(8);
    tools.set_margin_start(8);
    tools.add_css_class("viewport-tools");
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
    viewport.add_overlay(&tools);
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
    crate::workshop::attach_orientation_and_hints(&viewport, read, apply);
    let orbit = gtk::GestureDrag::new();
    orbit.set_button(1);
    let drag = Rc::new(Cell::new((0., 0.)));
    let a = state.clone();
    let orig = drag.clone();
    orbit.connect_drag_begin(move |_, _, _| {
        let s = a.borrow();
        orig.set((s.yaw, s.pitch));
    });
    let a = state.clone();
    orbit.connect_drag_update(move |_, x, y| {
        let mut s = a.borrow_mut();
        let (yaw, pitch) = drag.get();
        s.yaw = yaw - x as f32 * 0.006;
        s.pitch = (pitch + y as f32 * 0.006).clamp(-1.565, 1.565);
    });

    let observe = observations.clone();
    orbit.connect_drag_begin(move |_, _, _| observe.pointer("Remix", "orbit", true));
    let observe = observations.clone();
    orbit.connect_drag_end(move |_, _, _| observe.pointer("Remix", "orbit", false));
    let observe = observations.clone();
    orbit.connect_cancel(move |_, _| observe.pointer("Remix", "orbit", false));
    pic.add_controller(orbit);
    // Same native pan coordinate convention as Explore, applied to this
    // existing RenderRequest::pan. No renderer or camera state duplication.
    let pan = gtk::GestureDrag::new();
    pan.set_button(2);
    let origin = Rc::new(Cell::new([0.; 2]));
    let o = origin.clone();
    let a = state.clone();
    pan.connect_drag_begin(move |_, _, _| o.set(a.borrow().pan));
    let a = state.clone();
    pan.connect_drag_update(move |_, x, y| {
        let p = origin.get();
        a.borrow_mut().pan = [p[0] - x as f32 * 0.005, p[1] + y as f32 * 0.005];
    });
    let observe = observations.clone();
    pan.connect_drag_begin(move |_, _, _| observe.pointer("Remix", "pan", true));
    let observe = observations.clone();
    pan.connect_drag_end(move |_, _, _| observe.pointer("Remix", "pan", false));
    let observe = observations.clone();
    pan.connect_cancel(move |_, _| observe.pointer("Remix", "pan", false));
    pic.add_controller(pan);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let a = state.clone();
    scroll.connect_scroll(move |_, _, dy| {
        let mut s = a.borrow_mut();
        s.zoom = (s.zoom * (dy * 0.08).exp() as f32).clamp(0.15, 8.);
        glib::Propagation::Stop
    });
    pic.add_controller(scroll);
    center.append(&viewport);
    let playback = gtk::Box::new(gtk::Orientation::Vertical, 3);
    playback.add_css_class("playback");
    let title = label("Waiting for native Remix…", "pb-title");
    playback.append(&title);
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let prev = button("◁", "tool-btn");
    prev.set_tooltip_text(Some("Previous frame"));
    let toggle = button("⏸", "seg-active");
    let next = button("▷", "tool-btn");
    next.set_tooltip_text(Some("Next frame"));
    controls.append(&prev);
    controls.append(&toggle);
    controls.append(&next);
    let frames = label("0 / 0", "status-text");
    controls.append(&frames);
    let scrub = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 1., 0.001);
    scrub.set_draw_value(false);
    scrub.set_hexpand(true);
    controls.append(&scrub);
    playback.append(&controls);
    center.append(&playback);
    paned.set_start_child(Some(&center));
    let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);
    rail.add_css_class("rail");
    rail.set_size_request(320, -1);
    rail.append(&label("Remix Animations", "panel-header"));
    let desc = label(
        "Create a new animation by dragging animations to the upper and lower animation slots. With a library tile focused, press U or L to assign it.",
        "hint",
    );
    desc.set_wrap(true);
    rail.append(&desc);
    let slot_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let slots = [slot_button(true), slot_button(false)];
    sync_slots(&state.borrow(), &clips, &slots);
    // Only the exact native drag begun by this library may assign a slot.
    // Clipboard text or another application's identical-looking string is ignored.
    let active_drag = Rc::new(Cell::new(None::<usize>));
    for (i, b) in slots.iter().enumerate() {
        b.set_focusable(false);
        let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::COPY);
        let a = state.clone();
        let rows = clips.clone();
        let targets = slots.clone();
        let active = active_drag.clone();
        let target = b.downgrade();
        let active_enter = active_drag.clone();
        drop.connect_enter(move |_, _, _| {
            if active_enter.get().is_none() {
                return gdk::DragAction::empty();
            }
            if let Some(b) = target.upgrade() {
                b.add_css_class("remix-drop-over");
            }
            gdk::DragAction::COPY
        });
        let target = b.downgrade();
        drop.connect_leave(move |_| {
            if let Some(b) = target.upgrade() {
                b.remove_css_class("remix-drop-over");
            }
        });
        drop.connect_drop(move |_, val, _, _| {
            let Ok(text) = val.get::<String>() else {
                return false;
            };
            targets[i].remove_css_class("remix-drop-over");
            let Some(id) = accepted_drop(&text, active.get(), rows.len()) else {
                return false;
            };
            choose(&a, i, id, &rows, &targets);
            true
        });
        b.add_controller(drop);
        slot_row.append(b);
    }
    rail.append(&slot_row);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Filter animations"));
    rail.append(&search);
    let count = label("", "status-text");
    rail.append(&count);
    let model = gtk::StringList::new(&[]);
    update_filter(&model, &clips, "", &count);
    let selection = gtk::SingleSelection::new(Some(model.clone()));
    selection.set_autoselect(false);
    let factory = gtk::SignalListItemFactory::new();
    let mounted: MountedTiles = Rc::new(RefCell::new(Vec::new()));
    let registry = mounted.clone();
    let drag_state = active_drag.clone();
    let drag_slots = slots.clone();
    let drag_observations = observations.clone();
    factory.connect_setup(move |_, item| {
        registry.borrow_mut().push(item.downgrade());
        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        col.add_css_class("anim-cell");
        col.add_css_class("remix-tile");
        col.set_focusable(true);
        col.set_cursor_from_name(Some("grab"));
        let overlay = gtk::Overlay::new();
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_size_request(103, 124);
        overlay.set_child(Some(&picture));
        overlay.add_overlay(&drag_grip());
        let badges = gtk::Box::new(gtk::Orientation::Vertical, 2);
        badges.set_halign(gtk::Align::End);
        badges.set_valign(gtk::Align::Start);
        badges.set_margin_top(6);
        badges.set_margin_end(6);
        badges.set_can_target(false);
        for name in ["Upper", "Lower"] {
            let badge = label(name, "remix-slot-badge");
            badge.set_visible(false);
            badges.append(&badge);
        }
        overlay.add_overlay(&badges);
        col.append(&overlay);
        let title = label("", "anim-name");
        title.set_wrap(true);
        title.set_lines(2);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        col.append(&title);
        item.set_child(Some(&col));
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        let weak = item.downgrade();
        let prepared = Rc::new(Cell::new(None::<usize>));
        let prep = prepared.clone();
        drag.connect_prepare(move |_, _, _| {
            let id = clip_id(&weak.upgrade()?)?;
            prep.set(Some(id));
            Some(gdk::ContentProvider::for_value(
                &format!("m2m-remix:{id}").to_value(),
            ))
        });
        let active = drag_state.clone();
        let targets = drag_slots.clone();
        let observe = drag_observations.clone();
        let tile = col.downgrade();
        drag.connect_drag_begin(move |_, _| {
            if let Some(id) = prepared.take() {
                active.set(Some(id));
                observe.pointer("Remix", "library-drag", true);
                for slot in &targets {
                    slot.add_css_class("remix-drop-ready");
                }
                if let Some(col) = tile.upgrade() {
                    col.grab_focus();
                    col.add_css_class("remix-dragging");
                }
            }
        });
        let clear = {
            let active = drag_state.clone();
            let targets = drag_slots.clone();
            let observe = drag_observations.clone();
            let tile = col.downgrade();
            move || {
                active.set(None);
                observe.pointer("Remix", "library-drag", false);
                for slot in &targets {
                    slot.remove_css_class("remix-drop-ready");
                    slot.remove_css_class("remix-drop-over");
                }
                if let Some(col) = tile.upgrade() {
                    col.remove_css_class("remix-dragging");
                }
            }
        };
        let cancel = clear.clone();
        drag.connect_drag_cancel(move |_, _, _| {
            cancel();
            false
        });
        drag.connect_drag_end(move |_, _, _| clear());
        col.add_controller(drag);
    });
    let rows = clips.clone();
    let theme_assets = assets.clone();
    let theme_state = shared.clone();
    let marker_state = state.clone();
    factory.connect_bind(move |_, item| {
        let Some(id) = clip_id(item) else { return };
        let Some(clip) = rows.get(id) else { return };
        let Some(col) = item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        if let Some(p) = tile_overlay(item)
            .and_then(|o| o.child())
            .and_downcast::<gtk::Picture>()
        {
            let themed = theme_assets
                .catalog
                .preview_urls(
                    SkeletonType::Human,
                    theme_state.borrow().preview_theme(),
                    &clip.animation.name,
                )
                .and_then(|u| u.poster.strip_prefix("../").map(str::to_owned))
                .and_then(|relative| theme_assets.path(&relative).ok());
            match themed
                .as_ref()
                .map_or_else(|| poster::texture(&clip.poster), |p| poster::texture(p))
            {
                Ok(t) => p.set_paintable(Some(&t)),
                Err(_) => p.set_paintable(None::<&gdk::Paintable>),
            };
        }
        if let Some(l) = col.last_child().and_downcast::<gtk::Label>() {
            l.set_text(&clip.label);
        }
        col.set_tooltip_text(Some(&format!(
            "Drag {} onto a slot, or press U (upper) / L (lower)",
            clip.label
        )));
        let s = marker_state.borrow();
        sync_tile_markers(item, s.upper, s.lower);
    });
    factory.connect_unbind(|_, item| {
        if let Some(p) = tile_overlay(item)
            .and_then(|o| o.child())
            .and_downcast::<gtk::Picture>()
        {
            p.set_paintable(None::<&gdk::Paintable>);
        }
    });
    let grid = gtk::GridView::new(Some(selection), Some(factory));
    grid.set_min_columns(2);
    grid.set_max_columns(3);
    // Installed Remix only assigns by a drop or U/L on the focused tile;
    // a plain catalog click must not silently change a selected slot.
    grid.set_single_click_activate(false);
    let key = gtk::EventControllerKey::new();
    key.set_propagation_phase(gtk::PropagationPhase::Capture);
    let held = Rc::new(RefCell::new(std::collections::BTreeSet::<u32>::new()));
    let press = held.clone();
    let weak = grid.downgrade();
    let a = state.clone();
    let rows = clips.clone();
    let targets = slots.clone();
    let registry = mounted.clone();
    key.connect_key_pressed(move |_, key, code, mods| {
        let Some(slot) = shortcut_slot(key, mods) else {
            return glib::Propagation::Proceed;
        };
        let Some(grid) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let Some(id) = focused_clip(&grid, &registry) else {
            return glib::Propagation::Proceed;
        };
        if press.borrow_mut().insert(code) {
            choose(&a, slot, id, &rows, &targets);
        }
        glib::Propagation::Stop
    });
    let release = held.clone();
    key.connect_key_released(move |_, _, code, _| {
        release.borrow_mut().remove(&code);
    });
    grid.add_controller(key);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(move |_| held.borrow_mut().clear());
    grid.add_controller(focus);
    let theme_list = model.clone();
    let theme_state = shared.clone();
    let weak = grid.downgrade();
    let previous = Cell::new(theme_state.borrow().preview_theme());
    let marker_state = state.clone();
    let previous_markers = Cell::new((usize::MAX, usize::MAX));
    let empty = label("No animations match the filter.", "hint");
    empty.set_wrap(true);
    empty.set_visible(false);
    let empty_view = empty.clone();
    model.connect_items_changed(move |model, _, _, _| {
        empty_view.set_visible(model.n_items() == 0);
    });
    grid.add_tick_callback(move |_, _| {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        let current = theme_state.borrow().preview_theme();
        let markers = {
            let s = marker_state.borrow();
            (s.upper, s.lower)
        };
        if previous_markers.replace(markers) != markers {
            sync_mounted_markers(&mounted, markers.0, markers.1);
        }
        if previous.replace(current) != current {
            let ids = (0..theme_list.n_items())
                .filter_map(|i| theme_list.string(i))
                .collect::<Vec<_>>();
            let refs = ids.iter().map(|s| s.as_str()).collect::<Vec<_>>();
            theme_list.splice(0, theme_list.n_items(), &refs);
        }
        glib::ControlFlow::Continue
    });
    let sw = gtk::ScrolledWindow::new();
    sw.set_vexpand(true);
    sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sw.set_child(Some(&grid));
    rail.append(&sw);
    rail.append(&empty);
    let list = model.clone();
    let rows = clips.clone();
    search.connect_search_changed(move |s| update_filter(&list, &rows, &s.text(), &count));
    let download_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let import = button("↑", "tool-btn");
    import.set_sensitive(false);
    import.set_tooltip_text(Some(
        "Import GLB or FBX animations (disabled on installed Remix)",
    ));
    download_row.append(&import);
    let download = button("Download (1)", "btn-primary");
    download.set_hexpand(true);
    download.set_tooltip_text(Some("Download the composed animation as a single file."));
    download.set_sensitive(false);
    let (options_button, options) = remix_download_options();
    download_row.append(&download);
    download_row.append(&options_button);
    rail.append(&download_row);
    paned.set_end_child(Some(&rail));
    paned.set_resize_end_child(false);
    let first = Rc::new(Cell::new(true));
    let p = paned.clone();
    root.add_tick_callback(move |w, _| {
        if first.get() && w.width() > 800 {
            p.set_position(w.width() * 55 / 100);
            first.set(false);
        }
        glib::ControlFlow::Continue
    });
    let a = state.clone();
    let st = status.clone();
    let observe = observations.clone();
    let export_busy = Rc::new(Cell::new(false));
    let busy = export_busy.clone();
    download.connect_clicked(move |b| {
        if busy.get() {
            return;
        }
        let selected = *options.borrow();
        let parent = b.root().and_downcast::<gtk::Window>();
        if let Err(e) = selected.validate() {
            export_notice(parent.as_ref(), &st, Err(e.to_string()), "");
            return;
        }
        let (snapshot, revision) = {
            let s = a.borrow();
            if !s.ready() || observe.interacting("Remix") {
                return;
            }
            let Some(c) = &s.result else { return };
            (NativeRemix {
                name: c.result.name.clone(),
                duration: c.result.duration,
                bytes: c.result.bytes.clone(),
                model: c.result.model.clone(),
            }, s.revision)
        };
        let name = clean_export_name(&snapshot.name);
        let dlg = crate::file_access::Browser::native(
            "Export Remix animation",
            parent.as_ref(),
            gtk::FileChooserAction::Save,
            "Save",
            "Cancel",
        );
        dlg.chooser().set_current_name(&format!("{name}.{}", selected.extension()));
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(selected.filter_name()));
        filter.add_pattern(&format!("*.{}", selected.extension()));
        dlg.chooser().add_filter(&filter);
        dlg.chooser().set_filter(&filter);
        // Keep installed is_exporting semantics across chooser AND native worker.
        busy.set(true);
        b.set_sensitive(false);
        let st = st.clone();
        let busy = busy.clone();
        let guard = a.clone();
        let owner = b.downgrade();
        let status = st.clone();
        dlg.run(&status, move || {
            let s = guard.borrow();
            owner.upgrade().is_some_and(|b| b.is_mapped()) && !s.dirty && !s.pending_commit
                && s.result.is_some() && s.revision == revision
        }, move |selection| {
            let Some(selection) = selection else { busy.set(false); return; };
            let parent = selection.parent();
            let path = match selection.path() {
                Ok(path) => path,
                Err(e) => {
                    busy.set(false);
                    export_notice(parent.as_ref(), &st, Err(e), "");
                    return;
                }
            };
            let grant = selection.grant();
            if let Err(e) = selected.validate_path(&path) {
                busy.set(false);
                export_notice(parent.as_ref(), &st, Err(e.to_string()), "");
                return;
            }

            let clip_name = name.clone();
            let filename = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let (tx, rx) = sync_channel(1);
            let worker = std::thread::Builder::new()
                .name("m2m-remix-native-export".into())
                .spawn(move || {
                    let result = remix_export_glb(
                        &snapshot,
                        selected.shared.export_contents,
                        selected.shared.bone_naming_structure,
                        Some(&clip_name),
                    )
                    .and_then(|bytes| {
                        crate::full_glb_export::write_selected_scoped(
                            &path, &bytes, selected.preset(), grant.as_ref(),
                        )
                    });
                    let _ = tx.send(result);
                });
            if let Err(e) = worker {
                busy.set(false);
                export_notice(parent.as_ref(), &st, Err(e.to_string()), &filename);
                return;
            }
            st.set_text("Encoding and saving selected Remix format…");
            let busy = busy.clone();
            let st = st.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                let result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        return glib::ControlFlow::Continue
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Err("Native Remix export worker stopped".into())
                    }
                };
                busy.set(false);
                export_notice(parent.as_ref(), &st, result, &filename);
                glib::ControlFlow::Break
            });
        });
    });
    let a = state.clone();
    let observe = observations.clone();
    toggle.connect_clicked(move |_| {
        let mut s = a.borrow_mut();
        if !s.playback_editable() {
            return;
        }
        let playing = !s.playing;
        let time = if playing {
            s.time
        } else {
            s.rendered.map_or(s.time, |(_, t)| t)
        };
        s.begin_playback(time, playing);
        observe.clear("Remix");
    });
    for (button, direction) in [(&prev, -1.), (&next, 1.)] {
        let a = state.clone();
        let observe = observations.clone();
        button.connect_clicked(move |_| {
            let mut s = a.borrow_mut();
            if !s.playback_editable() {
                return;
            }
            let duration = s
                .result
                .as_ref()
                .expect("editable composition")
                .result
                .duration;
            let current = if s.playing {
                s.rendered.map_or(s.time, |(_, t)| t)
            } else {
                s.time
            };
            let target = frame_step(current, duration, direction);
            s.begin_playback(target, false);
            observe.clear("Remix");
        });
    }
    let changing = Rc::new(Cell::new(false));
    let session = Rc::new(Cell::new(None::<ScrubSession>));
    let changed = changing.clone();
    let scrub_session = session.clone();
    let a = state.clone();
    let observe = observations.clone();
    scrub.connect_value_changed(move |r| {
        if changed.get() {
            return;
        }
        let mut s = a.borrow_mut();
        if !s.playback_editable() {
            return;
        }
        let active = scrub_session.get();
        if active.is_some_and(|w| !w.matches(&s)) {
            return;
        }
        let duration = s
            .result
            .as_ref()
            .expect("editable composition")
            .result
            .duration;
        let target = (r.value() as f32 / REMIX_FPS).clamp(0., duration);
        // Installed input seeks at frame/30, with pointer scrubbing paused;
        // keyboard input does not force a pause.
        let playing = active.is_none() && s.playing;
        let (generation, epoch) = s.begin_playback(target, playing);
        if let Some(w) = active {
            scrub_session.set(Some(ScrubSession {
                generation,
                epoch,
                ..w
            }));
        }
        observe.clear("Remix");
    });
    // Listen without claiming the scale's native pointer events. GtkScale
    // remains the only geometry and value authority, with installed pause/
    // resume-on-release semantics and exact generation witnesses.
    let events = gtk::EventControllerLegacy::new();
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pointer_session = session.clone();
    let a = state.clone();
    let observe = observations.clone();
    events.connect_event(move |_, event| {
        let left = event
            .downcast_ref::<gdk::ButtonEvent>()
            .is_some_and(|e| e.button() == 1);
        match event.event_type() {
            gdk::EventType::ButtonPress if left => {
                let mut s = a.borrow_mut();
                if s.playback_editable() && pointer_session.get().is_none() {
                    let resume = s.playing;
                    let current = s.rendered.map_or(s.time, |(_, t)| t);
                    let revision = s.revision;
                    let (generation, epoch) = s.begin_playback(current, false);
                    pointer_session.set(Some(ScrubSession {
                        revision,
                        generation,
                        epoch,
                        resume,
                    }));
                    observe.pointer("Remix", "timeline-scrub", true);
                    observe.clear("Remix");
                }
            }
            gdk::EventType::ButtonRelease if left => {
                let session = pointer_session.clone();
                let a = a.clone();
                let observe = observe.clone();
                // Native scale may update its last value in the release handler.
                glib::idle_add_local_once(move || {
                    if let Some(w) = session.take() {
                        let mut s = a.borrow_mut();
                        if w.matches(&s) && w.resume {
                            let time = s.time;
                            s.begin_playback(time, true);
                            observe.clear("Remix");
                        }
                    }
                    observe.pointer("Remix", "timeline-scrub", false);
                });
            }
            gdk::EventType::GrabBroken => {
                pointer_session.set(None);
                observe.pointer("Remix", "timeline-scrub", false);
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    scrub.add_controller(events);
    let cancel_session = session.clone();
    let observe = observations.clone();
    scrub.connect_unmap(move |_| {
        cancel_session.set(None);
        observe.pointer("Remix", "timeline-scrub", false);
    });
    let (tx, rx) = sync_channel::<(u64, usize, usize)>(1);
    let (out, received) = sync_channel::<(u64, Result<ResultClip, String>)>(1);
    let rows = clips.clone();
    std::thread::Builder::new()
        .name("m2m-remix-native".into())
        .spawn(move || {
            while let Ok((mut generation, mut upper, mut lower)) = rx.recv() {
                while let Ok((g, u, l)) = rx.try_recv() {
                    generation = g;
                    upper = u;
                    lower = l;
                }
                let result =
                    remix_core::build(&assets, &rows[upper], &rows[lower]).and_then(|result| {
                        let file = PrivateClip::new(&result.bytes)?;
                        Ok(ResultClip { result, file })
                    });
                if out.send((generation, result)).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let worker = ViewportWorker::spawn();
    let a = state.clone();
    let last = Rc::new(RefCell::new(None::<RenderRequest>));
    let p = pic.clone();
    let root_weak = root.downgrade();
    let st = status.clone();
    let fps = REMIX_FPS;
    let authority = RemixAuthority {
        state: state.clone(),
        clips: clips.clone(),
        slots: slots.clone(),
        observations: observations.clone(),
        default: idle,
    };
    let ui_clips = clips.clone();
    let ui_slots = slots.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let Some(root) = root_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !root.is_mapped() {
            a.borrow_mut().clock = Instant::now();
            return glib::ControlFlow::Continue;
        }
        let mut s = a.borrow_mut();
        let scene_settings = *shared.borrow();
        if s.dirty && tx.try_send((s.requested, s.upper, s.lower)).is_ok() {
            s.dirty = false;
            st.set_text("Computing native Remix…");
        }
        while let Ok((g, c)) = received.try_recv() {
            if g == s.requested {
                match c {
                    Ok(c) => {
                        s.accepted = g;
                        s.result = Some(Rc::new(c));
                        s.pending_commit = true;
                        s.rendered = None;
                        s.time = 0.;
                        s.clock = Instant::now();
                        s.playing = true;
                    }
                    Err(e) => {
                        s.failed(g, e.clone());
                        sync_slots(&s, &ui_clips, &ui_slots);
                        st.set_text(&e);
                    }
                }
            }
        }
        let now = Instant::now();
        let dt = (now - s.clock).as_secs_f32().min(0.1);
        s.clock = now;
        s.yaw += dt * scene_settings.angular_speed();
        let duration = s.result.as_ref().map(|c| c.result.duration).unwrap_or(0.);
        if s.playing && duration > 0. {
            s.time = (s.time + dt) % duration;
        }
        changing.set(true);
        let total = (duration * fps).floor();
        // Source slider uses frame units; its maximum is floor(duration*30).
        // Avoid GTK's empty range while no composition exists.
        scrub.set_range(0., f64::from(total.max(0.001)));
        if session.get().is_none() {
            scrub.set_value(f64::from(s.time * fps));
        }
        changing.set(false);
        let editable = s.playback_editable();
        prev.set_sensitive(editable);
        next.set_sensitive(editable);
        toggle.set_sensitive(editable);
        scrub.set_sensitive(editable);
        let prior_playing = session.get().is_some_and(|w| w.resume && w.matches(&s));
        toggle.set_label(if s.playing || prior_playing {
            "⏸"
        } else {
            "▶"
        });
        frames.set_text(&format!("{} / {}", (s.time * fps).round(), total));
        if let Some(c) = &s.result {
            title.set_text(&c.result.name.replace('_', " "));
            let scale = p.scale_factor().max(1);
            let dims = [
                (p.width() * scale).max(16) as u32,
                (p.height() * scale).max(16) as u32,
            ];
            let req = RenderRequest {
                generation: s.accepted,
                model: c.result.model.clone(),
                clip: Some(c.file.path().to_path_buf()),
                display: None,
                time: s.time,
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
                overrides: None,
                prepared: None,
                props: vec![],
            };
            if p.width() > 32
                && p.height() > 32
                && last.borrow().as_ref() != Some(&req)
                && worker.request(req.clone())
            {
                if last
                    .borrow()
                    .as_ref()
                    .is_none_or(|old| old.generation != req.generation)
                {
                    observations.clear("Remix");
                }
                *last.borrow_mut() = Some(req);
            }
        }
        if let Some(reply) = worker.latest() {
            match reply {
                RenderReply::Frame(g, frame, observation) if g == s.accepted => {
                    s.rendered = Some((g, observation.time));
                    if g == s.requested && s.pending_commit {
                        s.pending_commit = false;
                        s.revision = s.revision.wrapping_add(1);
                        s.committed_slots = (s.upper, s.lower);
                        s.prior = None;
                    }
                    let projection = crate::app_state::PageObservation {
                        skeleton_type: "human".into(),
                        catalog_rig: Some(m2m_rig_catalog::SkeletonType::Human),
                        active_animation: None,
                        active_track_count: observation.track_count,
                        active_duration: observation.duration,
                        process_step: "Remix playback".into(),
                        render: *observation,
                    };
                    observations.accept("Remix", projection);
                    let texture = gdk::MemoryTexture::new(
                        frame.info.width as i32,
                        frame.info.height as i32,
                        gdk::MemoryFormat::R8g8b8a8Premultiplied,
                        &glib::Bytes::from_owned(frame.rgba),
                        frame.info.width as usize * 4,
                    );
                    p.set_paintable(Some(&texture));
                    if s.requested == s.accepted {
                        if let Some((_, e)) = &s.error {
                            st.set_text(e);
                        } else if !export_busy.get() {
                            st.set_text("Ready · native Remix")
                        }
                    }
                }
                RenderReply::Error(g, e) if g == s.accepted => {
                    if s.pending_commit && g == s.requested {
                        s.failed(g, e.clone());
                        sync_slots(&s, &ui_clips, &ui_slots);
                    } else {
                        s.error = Some((g, e.clone()));
                    }
                    st.set_text(&e);
                }
                _ => {}
            }
        }
        download.set_sensitive(s.ready() && !export_busy.get());
        glib::ControlFlow::Continue
    });
    Ok(RemixView { root, authority })
}

#[cfg(test)]
mod installed_remix_interaction_tests {
    use super::*;
    #[test]
    fn focused_slot_shortcuts_match_installed() {
        let none = gdk::ModifierType::empty();
        assert_eq!(shortcut_slot(gdk::Key::u, none), Some(0));
        assert_eq!(
            shortcut_slot(gdk::Key::L, gdk::ModifierType::SHIFT_MASK),
            Some(1)
        );
        for modifier in [
            gdk::ModifierType::CONTROL_MASK,
            gdk::ModifierType::ALT_MASK,
            gdk::ModifierType::META_MASK,
            gdk::ModifierType::SUPER_MASK,
        ] {
            assert_eq!(shortcut_slot(gdk::Key::u, modifier), None);
        }
        assert_eq!(shortcut_slot(gdk::Key::Escape, none), None);
    }
    #[test]
    fn local_native_drop_requires_the_exact_active_drag() {
        assert_eq!(accepted_drop("m2m-remix:7", Some(7), 8), Some(7));
        assert_eq!(accepted_drop("m2m-remix:7", None, 8), None);
        assert_eq!(accepted_drop("m2m-remix:7", Some(6), 8), None);
        assert_eq!(accepted_drop("m2m-remix:7", Some(7), 7), None);
        assert_eq!(accepted_drop("m2m-remix:07", Some(7), 8), None);
        assert_eq!(accepted_drop("7", Some(7), 8), None);
    }
    #[test]
    fn installed_filter_reads_name_and_tags_without_changing_source_ids() {
        let tags = vec!["Combat".to_string()];
        assert!(matches_filter("Attack_Ground_Pound", &tags, "ground pound"));
        assert!(matches_filter("Attack_Ground_Pound", &tags, "combat"));
        assert!(matches_filter("Attack_Ground_Pound", &tags, ""));
        assert!(!matches_filter("Attack_Ground_Pound", &tags, "swim"));
    }
}

#[cfg(test)]
mod installed_remix_export_playback_tests {
    use super::*;
    #[test]
    fn exact_installed_download_defaults_and_explicit_refusal() {
        let mut options = RemixDownloadOptions::defaults();
        assert_eq!(options.shared, DownloadSettingsState::defaults());
        assert_eq!(options.extension(), "glb");
        assert_eq!(options.preset(), None);
        options
            .shared
            .apply_radio_value(SettingsField::ExportFormat, "fbx");
        assert_eq!(options.preset(), Some("unreal"));
        options
            .shared
            .apply_radio_value(SettingsField::FbxExportPreset, "unity");
        assert_eq!(options.preset(), Some("unity"));
        options
            .shared
            .apply_radio_value(SettingsField::ExportContents, "skeleton");
        assert_eq!(options.validate(), Err(RemixExportRefusal::SkeletonFbx));
        options
            .shared
            .apply_radio_value(SettingsField::ExportFormat, "glb");
        assert_eq!(options.validate(), Ok(()));
        assert_eq!(
            options.validate_path(std::path::Path::new("x.fbx")),
            Err(RemixExportRefusal::ExtensionMismatch)
        );
        options.gltf = true;
        assert_eq!(options.extension(), "gltf");
        assert_eq!(
            options.validate_path(std::path::Path::new("x.GLTF")),
            Ok(())
        );
    }
    #[test]
    fn installed_name_and_frame_step_endpoints() {
        assert_eq!(
            clean_export_name("  Bow   Pull_Back!_Remix  "),
            "Bow_Pull_Back_Remix"
        );
        assert_eq!(clean_export_name("A\u{feff}B-ä_R"), "A_B-_R");
        assert_eq!(frame_step(0., 1., -1.), 0.);
        assert_eq!(frame_step(1., 1., 1.), 1.);
        assert_eq!(frame_step(0., 1., 1.), 1. / 30.);
    }
    #[test]
    fn actual_remix_shared_gui_export_renames_only_private_snapshot() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
        let assets = Assets::open(&root).expect("exact catalog");
        let clips = assets
            .clips(SkeletonType::Human, PreviewTheme::Dark)
            .unwrap();
        let get = |id: &str| clips.iter().find(|c| c.id == id).unwrap();
        let composed = remix_core::build(&assets, get("Bow Pull Back"), get("Idle_A")).unwrap();
        let name = clean_export_name(&composed.name);
        assert!(name != composed.name);
        let original = composed.bytes.clone();
        for contents in [ExportContents::Skeleton, ExportContents::Full] {
            for naming in [BoneNamingStructure::Default, BoneNamingStructure::Mixamo] {
                let data = remix_export_glb(&composed, contents, naming, Some(&name)).unwrap();
                let parsed = m2m_glb::parse_glb(&data).unwrap();
                assert_eq!(parsed.json()["animations"][0]["name"], name);
                assert_eq!(
                    parsed.json()["meshes"]
                        .as_array()
                        .is_some_and(|meshes| !meshes.is_empty()),
                    contents == ExportContents::Full
                );
            }
        }
        assert_eq!(composed.bytes, original);
        assert_eq!(
            remix_export_glb(
                &composed,
                ExportContents::Skeleton,
                BoneNamingStructure::Default,
                None
            )
            .unwrap(),
            original
        );
    }
}
