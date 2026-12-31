//! Native GTK Explore surface. The actual Rust bundled catalog drives every
//! rig, model and animation row. Native viewport requests reflect the same
//! selected item and playback clock. No duplicated fake renderer state.
use crate::{
    catalog::{Assets, Clip},
    poster,
    viewport::{RenderReply, RenderRequest, ViewportWorker},
};
use gtk::{gdk, glib, prelude::*};
use m2m_rig_catalog::{PreviewTheme, SkeletonType};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

// Exact installed AnimationPlayer 137b697 uses 30 display frames/second
// independent of an authored clip's source sample rate.
const DISPLAY_FPS: f32 = 30.;
const PLAYBACK_RATES: [f32; 6] = [0.1, 0.25, 0.5, 1., 1.5, 2.];

fn displayed_frame(time: f32) -> u32 {
    (time * DISPLAY_FPS).round() as u32
}
fn total_frames(duration: f64) -> u32 {
    (duration * f64::from(DISPLAY_FPS)).floor() as u32
}
fn tick_frames(total: u32) -> Vec<u32> {
    if total == 0 {
        return vec![0];
    }
    // A bounded ruler, including both endpoints, never one widget per frame.
    let stride = total.div_ceil(5);
    let mut ticks: Vec<_> = (0..total).step_by(stride as usize).collect();
    ticks.push(total);
    ticks
}
fn advance_playback(time: f32, delta: f32, duration: f32, rate: f32, looping: bool) -> (f32, bool) {
    if duration <= 0. {
        return (0., false);
    }
    let next = time + delta * rate;
    if looping {
        (next % duration, true)
    } else if next >= duration {
        (duration, false)
    } else {
        (next, true)
    }
}

#[cfg(test)]
mod playback_contract_tests {
    use super::*;
    #[test]
    fn exact_installed_frame_math_and_bounded_ticks() {
        assert_eq!(displayed_frame(0.05), 2);
        assert_eq!(total_frames(0.20833333333333333), 6);
        assert_eq!(tick_frames(0), vec![0]);
        assert_eq!(tick_frames(3), vec![0, 1, 2, 3]);
        assert_eq!(tick_frames(110), vec![0, 22, 44, 66, 88, 110]);
        assert!(tick_frames(u32::MAX).len() <= 6);
    }
    #[test]
    fn advance_single_clock_loop_speed_and_endpoint() {
        assert_eq!(advance_playback(0.25, 0.25, 1., 2., true), (0.75, true));
        assert_eq!(advance_playback(0.75, 0.25, 1., 2., true), (0.25, true));
        assert_eq!(advance_playback(0.75, 0.25, 1., 2., false), (1., false));
        assert_eq!(advance_playback(0., 1., 0., 1., true), (0., false));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Locomotion,
    Combat,
    Favorites,
}
#[derive(Clone, Debug)]
struct AcceptedPlayback {
    family: SkeletonType,
    variant: Option<String>,
    current: Option<String>,
    generation: u64,
    time: f32,
}
struct State {
    assets: Arc<Assets>,
    family: SkeletonType,
    variant: Option<String>,
    clips: Vec<Clip>,
    props: Vec<crate::props::PropRequest>,
    prior_props: Option<Vec<crate::props::PropRequest>>,
    imported: Vec<(
        SkeletonType,
        Option<String>,
        crate::animation_ingress::ImportedClip,
    )>,
    authored: Vec<(SkeletonType, String, crate::animation_ingress::ImportedClip)>,
    catalog_generation: u64,
    library_instance: String,
    library_revision: u64,
    published_library_revision: Option<u64>,
    accepted: Option<AcceptedPlayback>,
    render_error: Option<(u64, String)>,
    imported_posters: HashMap<String, gdk::Texture>,
    current: Option<String>,
    selected: BTreeSet<(SkeletonType, String)>,
    workspace: crate::settings::SharedWorkspace,
    selected_only: bool,
    filter: Filter,
    query: String,
    time: f32,
    playing: bool,
    looping: bool,
    playback_rate: f32,
    scrub_resume: Option<bool>,
    clock: Instant,
    generation: u64,
    shared: crate::settings::SharedSettings,
    theme: PreviewTheme,
    bones: bool,
    wire: bool,
    orthographic: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    camera_anchor: Option<[f32; 3]>,
}
impl State {
    fn new(
        assets: Arc<Assets>,
        shared: crate::settings::SharedSettings,
        workspace: crate::settings::SharedWorkspace,
    ) -> Result<Self, String> {
        let family = SkeletonType::Human;
        let theme = shared.borrow().preview_theme();
        let clips = assets.clips(family, theme)?;
        let current = clips.first().map(|c| c.id.clone());
        let variant = assets
            .rig(family)
            .model_variations
            .first()
            .map(|v| v.name.clone());
        Ok(Self {
            assets,
            family,
            variant,
            clips,
            props: vec![],
            prior_props: None,
            imported: Vec::new(),
            authored: Vec::new(),
            catalog_generation: 1,
            library_instance: format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
            library_revision: 1,
            published_library_revision: None,
            accepted: None,
            render_error: None,
            imported_posters: HashMap::new(),
            current,
            selected: BTreeSet::new(),
            workspace,
            selected_only: false,
            filter: Filter::All,
            query: String::new(),
            time: 0.,
            playing: true,
            looping: true,
            playback_rate: 1.,
            scrub_resume: None,
            clock: Instant::now(),
            generation: 1,
            shared,
            theme,
            bones: false,
            wire: false,
            orthographic: false,
            yaw: 0.50,
            pitch: 0.27,
            zoom: 1.,
            pan: [0.; 2],
            camera_anchor: None,
        })
    }
    fn clip(&self) -> Option<&Clip> {
        self.clips
            .iter()
            .find(|c| Some(&c.id) == self.current.as_ref())
    }
    fn current_key(&self, id: &str) -> (SkeletonType, String) {
        (self.family, id.to_owned())
    }
    fn visible(&self) -> Vec<String> {
        let q = self.query.to_lowercase();
        self.clips
            .iter()
            .filter(|c| {
                let key = self.current_key(&c.id);
                let tagged =
                    |tag: &str| c.animation.tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
                (!self.selected_only || self.selected.contains(&key))
                    && (q.is_empty() || c.label.to_lowercase().contains(&q))
                    && match self.filter {
                        Filter::All => true,
                        Filter::Locomotion => tagged("locomotion"),
                        Filter::Combat => tagged("combat"),
                        Filter::Favorites => self.workspace.borrow().favorites.contains(&key),
                    }
            })
            .map(|c| c.id.clone())
            .collect()
    }
    fn change(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.render_error = None;
        self.clock = Instant::now();
    }
    fn select(&mut self, id: String) {
        if self.clips.iter().any(|c| c.id == id) {
            self.current = Some(id);
            self.time = 0.;
            self.playing = true;
            self.scrub_resume = None;
            self.change();
        }
    }
    fn rebuild_catalog(&mut self, theme: PreviewTheme) -> Result<(), String> {
        let mut rows = self.assets.clips(self.family, theme)?;
        rows.extend(
            self.imported
                .iter()
                .filter(|(f, v, _)| *f == self.family && *v == self.variant)
                .map(|(_, _, i)| i.clip.clone()),
        );
        // A persisted authored clip is only offered on a source whose
        // independently observed rest fingerprint agrees exactly. No silent
        // proportional remap to a different variation.
        if self.authored.iter().any(|(f, _, _)| *f == self.family) {
            let path = self.model_path()?;
            let model = mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig::load(&path, None)
                .map_err(|e| e.to_string())?;
            let fingerprint = crate::display_export::trusted(&model, self.family.key())?
                .rig
                .fingerprint;
            rows.extend(
                self.authored
                    .iter()
                    .filter(|(f, fp, _)| *f == self.family && fp == &fingerprint)
                    .map(|(_, _, i)| i.clip.clone()),
            );
        }
        if !self
            .clips
            .iter()
            .map(|c| &c.animation.file)
            .eq(rows.iter().map(|c| &c.animation.file))
        {
            self.library_revision = self.library_revision.wrapping_add(1);
        }
        self.clips = rows;
        self.theme = theme;
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        if self.current.is_some() && self.clip().is_none() {
            self.current = self.clips.first().map(|c| c.id.clone());
            self.time = 0.;
        }
        Ok(())
    }
    fn authored_id(&self, id: &str) -> bool {
        self.authored
            .iter()
            .any(|(f, _, c)| *f == self.family && c.clip.id == id)
    }
    fn imported_id(&self, id: &str) -> bool {
        self.authored_id(id)
            || self
                .imported
                .iter()
                .any(|(f, v, c)| *f == self.family && *v == self.variant && c.clip.id == id)
    }
    fn set_rig(&mut self, family: SkeletonType) -> Result<(), String> {
        self.theme = self.shared.borrow().preview_theme();
        self.family = family;
        self.prior_props = None;
        if m2m_rig_catalog::props::is_supported_skeleton(family) {
            for p in &mut self.props {
                p.family = family;
            }
        } else {
            self.props.clear();
        }
        self.variant = None;
        self.library_revision = self.library_revision.wrapping_add(1);
        self.rebuild_catalog(self.theme)?;
        self.current = self.clips.first().map(|c| c.id.clone());
        self.time = 0.;
        self.query.clear();
        self.filter = Filter::All;
        self.selected_only = false;
        self.playing = true;
        self.scrub_resume = None;
        self.pan = [0.; 2];
        self.camera_anchor = None;
        self.zoom = 1.;
        self.change();
        Ok(())
    }
    fn model_path(&self) -> Result<std::path::PathBuf, String> {
        let rig = self.assets.rig(self.family);
        let relative = self
            .variant
            .as_ref()
            .and_then(|name| rig.model_variations.iter().find(|v| &v.name == name))
            .map(|v| v.model_file.as_str())
            .unwrap_or(&rig.model_file);
        self.assets.path(relative)
    }
    fn select_prop(
        &mut self,
        side: m2m_rig_catalog::props::PropSide,
        id: Option<&str>,
    ) -> Result<(), String> {
        let next = if let Some(id) = id {
            Some(crate::props::PropRequest::from_catalog(
                &self.assets,
                self.family,
                side,
                id,
            )?)
        } else {
            None
        };
        if self.props.iter().find(|p| p.side == side) == next.as_ref() {
            return Ok(());
        }
        if self.prior_props.is_none() {
            self.prior_props = Some(self.props.clone());
        }
        self.props.retain(|p| p.side != side);
        if let Some(p) = next {
            self.props.push(p);
        }
        self.props
            .sort_by_key(|p| usize::from(p.side == m2m_rig_catalog::props::PropSide::Right));
        self.change();
        Ok(())
    }
    fn play(&mut self) {
        self.scrub_resume = None;
        if self.clip().is_some() && self.duration() > 0. {
            if !self.looping && self.time >= self.duration() {
                self.time = 0.;
            }
            self.playing = true;
        }
    }
    fn begin_scrub(&mut self) {
        if self.scrub_resume.is_none() && self.clip().is_some() {
            self.scrub_resume = Some(self.playing);
            self.playing = false;
            self.change();
        }
    }
    fn finish_scrub(&mut self) {
        if let Some(resume) = self.scrub_resume.take() {
            self.playing = resume && self.clip().is_some();
            self.change();
        }
    }
    fn duration(&self) -> f32 {
        self.clip()
            .map(|c| c.animation.duration as f32)
            .unwrap_or(0.)
    }
    fn request(&self, dimensions: [u32; 2]) -> Result<RenderRequest, String> {
        let settings = *self.shared.borrow();
        let floor = settings.floor();
        let entry = self.assets.rig(self.family);
        let variant = self
            .variant
            .as_ref()
            .and_then(|id| entry.model_variations.iter().find(|v| &v.name == id));
        let display = self
            .clip()
            .filter(|clip| !self.imported_id(&clip.id))
            .map(|clip| crate::display_adjustment::DisplayAdjustment {
                source_id: clip.animation.file.clone(),
                variant_id: self.variant.clone(),
                tracking_bone: entry.position_tracking_bone_name.clone(),
                arm_warp: variant.map_or(0., |v| v.expand_arms),
                pelvis_scale: variant.map_or(1., |v| v.pelvis_position_scale),
            });
        Ok(RenderRequest {
            generation: self.generation,
            model: self.model_path()?,
            clip: self.clip().map(|c| c.file.clone()),
            display,
            time: self.time,
            dimensions,
            yaw: self.yaw,
            pitch: self.pitch,
            zoom: self.zoom,
            pan: self.pan,
            camera_anchor: self.camera_anchor,
            orthographic: self.orthographic,
            grid: settings.grid,
            floor_rgb: floor[0],
            grid_rgb: floor[1],
            bones: self.bones,
            wire: self.wire,
            light: settings.light(),
            bone_opacity: settings.opacity,
            overrides: None,
            prepared: None,
            props: self.props.clone(),
        })
    }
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
fn current_id(item: &gtk::ListItem) -> Option<String> {
    item.item()?
        .downcast::<gtk::StringObject>()
        .ok()
        .map(|s| s.string().to_string())
}
fn replace_list(model: &gtk::StringList, state: &Rc<RefCell<State>>, count: &gtk::Label) {
    let ids = state.borrow().visible();
    let items = ids.iter().map(String::as_str).collect::<Vec<_>>();
    model.splice(0, model.n_items(), &items);
    count.set_text(&format!("{} animations", ids.len()));
}
fn model_grid(container: &gtk::FlowBox, state: &Rc<RefCell<State>>, status: &gtk::Label) {
    // Selecting a model must not destroy the currently focused GTK cell or
    // collapse the scroll extent. Reconcile selection against the stable
    // actual rig/variant inventory; rebuild only when that inventory changes.
    let (family, variants, selected) = {
        let app = state.borrow();
        (
            app.family,
            app.assets.rig(app.family).model_variations.clone(),
            app.variant.clone(),
        )
    };
    let tile_id = |name: &str| format!("m2m-model-{}-{name}", family.key());
    let mut existing = Vec::new();
    let mut child = container.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        let tile = widget
            .downcast::<gtk::FlowBoxChild>()
            .ok()
            .and_then(|v| v.child())
            .and_then(|v| v.downcast::<gtk::Button>().ok());
        if let Some(tile) = tile {
            existing.push(tile)
        } else {
            existing.clear();
            break;
        }
    }
    if !variants.is_empty()
        && existing.len() == variants.len()
        && existing
            .iter()
            .zip(&variants)
            .all(|(tile, v)| tile.widget_name().as_str() == tile_id(&v.name))
    {
        for (tile, v) in existing.iter().zip(&variants) {
            let on = selected.as_ref() == Some(&v.name);
            if on {
                tile.add_css_class("model-selected");
            } else {
                tile.remove_css_class("model-selected");
            }
        }
        return;
    }
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    if variants.is_empty() {
        // A homogeneous two-column FlowBox doubles a lone label's minimum
        // width. Keep this empty-state cell single-column and wrap its text,
        // so selecting a rig cannot push the resizable dock or camera aside.
        container.set_min_children_per_line(1);
        container.set_max_children_per_line(1);
        let l = label("No alternate models for this rig.", "hint");
        l.set_wrap(true);
        l.set_max_width_chars(17);
        container.insert(&l, -1);
        return;
    }
    container.set_max_children_per_line(2);
    container.set_min_children_per_line(2);
    for v in variants {
        let tile = gtk::Button::new();
        tile.add_css_class("model-tile");
        tile.set_widget_name(&tile_id(&v.name));
        if selected.as_ref() == Some(&v.name) {
            tile.add_css_class("model-selected");
        }
        tile.set_tooltip_text(Some(&format!("{} — {}", v.display_name, v.license)));
        let media = gtk::Overlay::new();
        tile.set_valign(gtk::Align::Start);
        tile.set_vexpand(false);
        let image = match state.borrow().assets.path(&v.preview_image).and_then(|p| {
            gdk::Texture::from_file(&gtk::gio::File::for_path(p)).map_err(|e| e.to_string())
        }) {
            Ok(texture) => gtk::Picture::for_paintable(&texture),
            Err(error) => {
                status.set_text(&error);
                gtk::Picture::new()
            }
        };
        image.set_size_request(100, 100);
        image.set_can_shrink(true);
        let license = label(&v.license, "license-chip");
        license.set_halign(gtk::Align::End);
        license.set_valign(gtk::Align::End);
        license.set_margin_bottom(3);
        license.set_margin_end(3);
        media.set_child(Some(&image));
        media.add_overlay(&license);
        tile.set_child(Some(&media));
        let id = v.name.clone();
        let owner = state.clone();
        let flow = container.clone();
        let st = status.clone();
        tile.connect_clicked(move |_| {
            {
                let mut app = owner.borrow_mut();
                app.variant = Some(id.clone());
                app.library_revision = app.library_revision.wrapping_add(1);
                let theme = app.theme;
                if let Err(e) = app.rebuild_catalog(theme) {
                    st.set_text(&e);
                }
                app.time = 0.;
                app.change();
            }
            model_grid(&flow, &owner, &st);
        });
        container.insert(&tile, -1);
    }
}
// A small real viewport capture for each imported animation, not a
// stock placeholder or a full-resolution framebuffer retained per clip.
fn imported_poster(
    frame: &mesh2motion_rust_fork_desktop_wgpu_renderer::Frame,
) -> Option<gdk::Texture> {
    let w = frame.info.width as usize;
    let h = frame.info.height as usize;
    if w == 0 || h == 0 || w.checked_mul(h)?.checked_mul(4)? != frame.rgba.len() {
        return None;
    }
    let nw = 160usize;
    let nh = (h.checked_mul(nw)? / w).clamp(1, 160);
    let nw = if h > w {
        (w.checked_mul(nh)? / h).max(1)
    } else {
        nw
    };
    let mut rgba = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        for x in 0..nw {
            let i = ((y * h / nh) * w + x * w / nw) * 4;
            rgba.extend_from_slice(&frame.rgba[i..i + 4]);
        }
    }
    Some(
        gdk::MemoryTexture::new(
            nw as i32,
            nh as i32,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &glib::Bytes::from_owned(rgba),
            nw * 4,
        )
        .upcast(),
    )
}
fn dock_header(name: &str, collapse: &str) -> (gtk::Box, gtk::Label, gtk::Button) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    row.add_css_class("dock-title");
    let title = label(name, "panel-header");
    title.set_hexpand(true);
    row.append(&title);
    let b = button(collapse, "icon-btn");
    row.append(&b);
    (row, title, b)
}

fn dock_width(window: i32, requested: Option<i32>, left: bool) -> i32 {
    // Exact installed WorkshopShell absolute-width limits. Actual GTK child
    // allocation may be wider than this due to its minimum content size.
    let (ratio, min, maximum, portion) = if left {
        (0.18, 100, 440, 0.28)
    } else {
        (0.26, 170, 590, 0.42)
    };
    let max = maximum
        .min((f64::from(window) * portion).round() as i32)
        .max(min);
    requested
        .unwrap_or((f64::from(window) * ratio).round() as i32)
        .clamp(min, max)
}

fn set_dock_collapsed(
    content: &gtk::Box,
    title: &gtk::Label,
    button: &gtk::Button,
    collapsed: bool,
    left: bool,
) {
    content.set_visible(!collapsed);
    title.set_visible(!collapsed);
    button.set_label(if left == collapsed { "›" } else { "‹" });
    button.set_tooltip_text(Some(match (left, collapsed) {
        (true, true) => "Expand rig / model dock",
        (true, false) => "Collapse rig / model dock",
        (false, true) => "Expand animations dock",
        (false, false) => "Collapse animations dock",
    }));
}

#[cfg(test)]
mod dock_preference_tests {
    use super::dock_width;
    #[test]
    fn exact_installed_width_bounds_and_default_ratios() {
        assert_eq!(dock_width(1440, None, true), 259);
        assert_eq!(dock_width(1440, None, false), 374);
        assert_eq!(dock_width(1440, Some(430), true), 403);
        assert_eq!(dock_width(1920, Some(430), true), 430);
        assert_eq!(dock_width(800, Some(590), false), 336);
        assert_eq!(dock_width(600, Some(0), true), 100);
    }
}

pub struct ExploreView {
    pub root: gtk::Box,
    pub authority: ExploreAuthority,
}
impl ExploreView {
    pub fn build(
        assets: Arc<Assets>,
        status: gtk::Label,
        shared: crate::settings::SharedSettings,
        workspace: crate::settings::SharedWorkspace,
        observations: crate::app_state::Observations,
    ) -> Result<Self, String> {
        let state = Rc::new(RefCell::new(State::new(
            assets,
            shared.clone(),
            workspace.clone(),
        )?));
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.set_vexpand(true);
        root.set_margin_top(6);
        root.set_margin_bottom(6);
        root.set_margin_start(6);
        root.set_margin_end(6);
        let left = gtk::Box::new(gtk::Orientation::Vertical, 4);
        left.add_css_class("rail");
        let left_content = gtk::Box::new(gtk::Orientation::Vertical, 5);
        left_content.set_margin_start(8);
        left_content.set_margin_end(8);
        left_content.set_margin_top(4);
        left_content.set_margin_bottom(8);
        left_content.set_vexpand(true);
        let (left_head, left_title, left_toggle) = dock_header("RIG / MODEL", "‹");
        left.append(&left_head);
        left.append(&left_content);
        left_content.append(&label("RIG", "panel-header"));
        let rig_buttons = Rc::new(RefCell::new(Vec::<gtk::Button>::new()));
        let rig_scroll = gtk::ScrolledWindow::new();
        rig_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        rig_scroll.set_min_content_height(288);
        rig_scroll.set_max_content_height(342);
        rig_scroll.set_propagate_natural_height(true);
        let rig_list = gtk::Box::new(gtk::Orientation::Vertical, 3);
        rig_scroll.set_child(Some(&rig_list));
        left_content.append(&rig_scroll);
        left_content.append(&label("MODEL", "panel-header"));
        let models = gtk::FlowBox::new();
        models.set_selection_mode(gtk::SelectionMode::None);
        models.set_min_children_per_line(2);
        models.set_max_children_per_line(2);
        models.set_homogeneous(true);
        models.set_valign(gtk::Align::Start);
        models.set_row_spacing(6);
        models.set_column_spacing(6);
        let model_scroll = gtk::ScrolledWindow::new();
        model_scroll.set_vexpand(true);
        model_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        model_scroll.set_child(Some(&models));
        left_content.append(&model_scroll);
        model_grid(&models, &state, &status);

        let right = gtk::Box::new(gtk::Orientation::Vertical, 5);
        right.add_css_class("rail");
        let right_content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        right_content.set_margin_start(8);
        right_content.set_margin_end(8);
        right_content.set_margin_top(4);
        right_content.set_margin_bottom(8);
        right_content.set_vexpand(true);
        let (right_head, right_title, right_toggle) = dock_header("ANIMATIONS", "›");
        right.append(&right_head);
        right.append(&right_content);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        top.add_css_class("panel-controls");
        let library = button("Library", "seg-active");
        let selected = button("Selected", "seg-btn");
        let filter = gtk::SearchEntry::new();
        filter.set_placeholder_text(Some("Filter"));
        filter.set_width_chars(8);
        filter.set_max_width_chars(16);
        filter.add_css_class("filter-entry");
        filter.set_hexpand(true);
        let segment = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        segment.add_css_class("segmented");
        segment.append(&library);
        segment.append(&selected);
        top.append(&segment);
        top.append(&filter);
        right_content.append(&top);
        let chips = gtk::FlowBox::new();
        chips.set_selection_mode(gtk::SelectionMode::None);
        chips.set_max_children_per_line(4);
        chips.set_halign(gtk::Align::Start);
        chips.set_column_spacing(4);
        right_content.append(&chips);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.add_css_class("panel-controls");
        let select_all = button("Select All", "tool-btn");
        let count = label("", "status-text");
        count.set_hexpand(true);
        count.set_xalign(1.);
        actions.append(&select_all);
        actions.append(&count);
        right_content.append(&actions);
        let list = gtk::StringList::new(&[]);
        let authority = ExploreAuthority {
            state: state.clone(),
            models: models.clone(),
            buttons: rig_buttons.clone(),
            list: list.clone(),
            count: count.clone(),
            status: status.clone(),
        };
        replace_list(&list, &state, &count);
        let selection = gtk::SingleSelection::new(Some(list.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let factory = gtk::SignalListItemFactory::new();
        let in_setup = state.clone();
        let list_setup = list.clone();
        let count_setup = count.clone();
        factory.connect_setup(move |_, item| {
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 3);
            cell.add_css_class("anim-cell");
            cell.set_margin_start(2);
            cell.set_margin_end(2);
            cell.set_margin_top(2);
            cell.set_margin_bottom(2);
            let play = gtk::Overlay::new();
            play.add_css_class("anim-poster-area");
            play.set_vexpand(true);
            let pic = gtk::Picture::new();
            pic.set_can_shrink(true);
            pic.set_hexpand(true);
            pic.set_vexpand(true);
            play.set_child(Some(&pic));
            let star = button("☆", "anim-star");
            star.set_halign(gtk::Align::End);
            star.set_valign(gtk::Align::Start);
            star.set_margin_end(4);
            star.set_margin_top(4);
            play.add_overlay(&star);
            cell.append(&play);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            row.add_css_class("anim-row");
            let check = gtk::CheckButton::new();
            let name = label("", "anim-name");
            name.set_wrap(true);
            name.set_hexpand(true);
            name.set_max_width_chars(16);
            row.append(&check);
            row.append(&name);
            cell.append(&row);
            item.set_child(Some(&cell));
            let weak = item.downgrade();
            let a = in_setup.clone();
            let lm = list_setup.clone();
            let count = count_setup.clone();
            star.connect_clicked(move |b| {
                let Some(i) = weak.upgrade() else { return };
                let Some(id) = current_id(&i) else { return };
                let (prefs, key) = {
                    let s = a.borrow();
                    (s.workspace.clone(), s.current_key(&id))
                };
                let active = prefs.borrow_mut().toggle_favorite(key);
                b.set_label(if active { "★" } else { "☆" });
                if active {
                    b.add_css_class("anim-star-active")
                } else {
                    b.remove_css_class("anim-star-active")
                }
                if a.borrow().filter == Filter::Favorites {
                    let a = a.clone();
                    let lm = lm.clone();
                    let count = count.clone();
                    glib::idle_add_local_once(move || replace_list(&lm, &a, &count));
                }
            });
            let weak = item.downgrade();
            let a = in_setup.clone();
            let lm = list_setup.clone();
            let count = count_setup.clone();
            check.connect_toggled(move |b| {
                let Some(i) = weak.upgrade() else { return };
                let Some(id) = current_id(&i) else { return };
                let changed = {
                    let mut s = a.borrow_mut();
                    let key = s.current_key(&id);
                    if b.is_active() {
                        s.selected.insert(key)
                    } else {
                        s.selected.remove(&key)
                    }
                };
                if let Some(cell) = i.child().and_downcast::<gtk::Box>() {
                    if b.is_active() {
                        cell.add_css_class("anim-cell-selected");
                    } else {
                        cell.remove_css_class("anim-cell-selected");
                    }
                }
                if changed && a.borrow().selected_only {
                    let a = a.clone();
                    let lm = lm.clone();
                    let count = count.clone();
                    glib::idle_add_local_once(move || replace_list(&lm, &a, &count));
                }
            });
        });
        let bind_state = state.clone();
        let bind_status = status.clone();
        factory.connect_bind(move |_, item| {
            let Some(id) = current_id(item) else { return };
            let Some(cell) = item.child().and_downcast::<gtk::Box>() else {
                return;
            };
            let Some(overlay) = cell.first_child().and_downcast::<gtk::Overlay>() else {
                return;
            };
            let Some(pic) = overlay.child().and_downcast::<gtk::Picture>() else {
                return;
            };
            let Some(star) = pic.next_sibling().and_downcast::<gtk::Button>() else {
                return;
            };
            let Some(row) = cell.last_child().and_downcast::<gtk::Box>() else {
                return;
            };
            let Some(check) = row.first_child().and_downcast::<gtk::CheckButton>() else {
                return;
            };
            let Some(name) = row.last_child().and_downcast::<gtk::Label>() else {
                return;
            };
            let (clip, favorite, selected, imported_poster) = {
                let s = bind_state.borrow();
                let key = s.current_key(&id);
                let favorite = s.workspace.borrow().favorites.contains(&key);
                (
                    s.clips.iter().find(|c| c.id == id).cloned(),
                    favorite,
                    s.selected.contains(&key),
                    s.imported_posters.get(&id).cloned(),
                )
            };
            if let Some(clip) = clip {
                name.set_text(&clip.label);
                check.set_active(selected);
                star.set_label(if favorite { "★" } else { "☆" });
                if favorite {
                    star.add_css_class("anim-star-active")
                } else {
                    star.remove_css_class("anim-star-active")
                }
                if selected {
                    cell.add_css_class("anim-cell-selected")
                } else {
                    cell.remove_css_class("anim-cell-selected")
                }
                if clip.poster.as_os_str().is_empty() {
                    pic.set_paintable(imported_poster.as_ref());
                } else {
                    match poster::texture(&clip.poster) {
                        Ok(t) => pic.set_paintable(Some(&t)),
                        Err(e) => {
                            pic.set_paintable(None::<&gdk::Paintable>);
                            bind_status.set_text(&e)
                        }
                    }
                }
            }
        });
        factory.connect_unbind(|_, item| {
            if let Some(cell) = item.child().and_downcast::<gtk::Box>() {
                if let Some(overlay) = cell.first_child().and_downcast::<gtk::Overlay>() {
                    if let Some(pic) = overlay.child().and_downcast::<gtk::Picture>() {
                        pic.set_paintable(None::<&gdk::Paintable>);
                    }
                }
            }
        });
        let grid = gtk::GridView::new(Some(selection), Some(factory));
        grid.set_min_columns(1);
        grid.set_max_columns(2);
        grid.set_single_click_activate(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("catalog-scroll");
        grid.set_margin_start(4);
        grid.set_margin_end(4);
        grid.set_margin_top(4);
        grid.set_margin_bottom(4);
        scroller.set_vexpand(true);
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&grid));
        right_content.append(&scroller);
        // Geometry derived from the existing qualified Rust layout engine and
        // observed current GTK allocation, not a hardcoded 374px rail.
        let last_tile = Rc::new(Cell::new((0, 0)));
        let g = grid.clone();
        let last = last_tile.clone();
        let l = list.clone();
        let st = state.clone();
        let cnt = count.clone();
        let last_catalog = Rc::new(Cell::new(0u64));
        grid.add_tick_callback(move |_, _| {
            let changed = {
                let mut s = st.borrow_mut();
                let theme = s.shared.borrow().preview_theme();
                if theme != s.theme {
                    let _ = s.rebuild_catalog(theme);
                }
                let changed = last_catalog.get() != s.catalog_generation;
                last_catalog.set(s.catalog_generation);
                changed
            };
            if changed {
                replace_list(&l, &st, &cnt);
            }
            let w = g.width().max(0);
            if w > 0 {
                let width = m2m_document::catalog_layout::effective_width(f64::from(w), 10.);
                let cols = m2m_document::catalog_layout::columns(width, 2., 103., 4.) as u32;
                let tile =
                    m2m_document::catalog_layout::adaptive_width(width, f64::from(cols), 4.) as i32;
                let height = m2m_document::catalog_layout::adaptive_height(f64::from(tile)) as i32;
                if last.get() != (tile, height) {
                    last.set((tile, height));
                    g.set_min_columns(cols.max(1));
                    g.set_max_columns(cols.max(1));
                    // GTK cell children have virtualized allocation; adjust
                    // only currently materialized list items without remounting.
                }
                let mut item = g.first_child();
                while let Some(w) = item {
                    if let Some(cell) = w.first_child().and_downcast::<gtk::Box>() {
                        if cell.has_css_class("anim-cell") && cell.height_request() != height {
                            cell.set_height_request(height);
                        }
                    }
                    item = w.next_sibling();
                }
            }
            glib::ControlFlow::Continue
        });
        let a = state.clone();
        let l = list.clone();
        grid.connect_activate(move |_, position| {
            if let Some(id) = l.string(position) {
                a.borrow_mut().select(id.to_string());
            }
        });
        let a = state.clone();
        let l = list.clone();
        let c = count.clone();
        let lib = library.clone();
        let sel = selected.clone();
        library.connect_clicked(move |_| {
            a.borrow_mut().selected_only = false;
            lib.add_css_class("seg-active");
            sel.remove_css_class("seg-active");
            replace_list(&l, &a, &c);
        });
        let a = state.clone();
        let l = list.clone();
        let c = count.clone();
        let lib = library.clone();
        let sel = selected.clone();
        selected.connect_clicked(move |_| {
            a.borrow_mut().selected_only = true;
            sel.add_css_class("seg-active");
            lib.remove_css_class("seg-active");
            replace_list(&l, &a, &c);
        });
        let a = state.clone();
        let l = list.clone();
        let c = count.clone();
        filter.connect_search_changed(move |entry| {
            a.borrow_mut().query = entry.text().to_string();
            replace_list(&l, &a, &c);
        });
        for (name, kind) in [
            ("All", Filter::All),
            ("Locomotion", Filter::Locomotion),
            ("Combat", Filter::Combat),
            ("Favorites", Filter::Favorites),
        ] {
            let b = button(name, "chip");
            let a = state.clone();
            let l = list.clone();
            let c = count.clone();
            b.connect_clicked(move |_| {
                a.borrow_mut().filter = kind;
                replace_list(&l, &a, &c);
            });
            chips.insert(&b, -1);
        }
        let a = state.clone();
        let l = list.clone();
        let c = count.clone();
        select_all.connect_clicked(move |_| {
            {
                let mut s = a.borrow_mut();
                let ids = s.visible();
                let family = s.family;
                let all = ids
                    .iter()
                    .all(|id| s.selected.contains(&(family, id.clone())));
                for id in ids {
                    if all {
                        s.selected.remove(&(family, id));
                    } else {
                        s.selected.insert((family, id));
                    }
                }
            }
            replace_list(&l, &a, &c);
        });
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        footer.add_css_class("panel-footer");
        let upload = button("⬆", "icon-btn");
        upload.set_tooltip_text(Some(
            "Import GLB/glTF/FBX animations for the selected exact rig",
        ));
        let a = state.clone();
        let l = list.clone();
        let c = count.clone();
        let st = status.clone();
        let import_busy = Rc::new(Cell::new(false));
        let busy = import_busy.clone();
        upload.connect_clicked(move |b| {
            if busy.get() {
                return;
            }
            let (family, variant, generation, model, library_revision) = {
                let s = a.borrow();
                let model = match s.model_path() {
                    Ok(p) => p,
                    Err(e) => {
                        st.set_text(&e);
                        return;
                    }
                };
                (s.family, s.variant.clone(), s.generation, model, s.library_revision)
            };
            let dlg = crate::file_access::Browser::native(
                "Import animation source and explicit companion resources",
                b.root().and_downcast::<gtk::Window>().as_ref(),
                gtk::FileChooserAction::Open,
                "Import",
                "Cancel",
            );
            dlg.chooser().set_select_multiple(true);
            let f = gtk::FileFilter::new();
            f.set_name(Some("Animation sources and companion resources"));
            for p in [
                "*.glb", "*.gltf", "*.fbx", "*.GLB", "*.GLTF", "*.FBX", "*.bin", "*.png", "*.jpg",
                "*.jpeg",
            ] {
                f.add_pattern(p);
            }
            dlg.chooser().add_filter(&f);
            let all = gtk::FileFilter::new();
            all.set_name(Some("All files"));
            all.add_pattern("*");
            dlg.chooser().add_filter(&all);
            let a = a.clone();
            let l = l.clone();
            let c = c.clone();
            let st = st.clone();
            let busy = busy.clone();
            let button = b.downgrade();
            let guard = a.clone();
            let guard_variant = variant.clone();
            let owner = button.clone();
            let scoped = crate::file_access::flatpak();
            if scoped {
                busy.set(true);
                b.set_sensitive(false);
            }
            let message = st.clone();
            dlg.run(&message, move || {
                let s = guard.borrow();
                owner.upgrade().is_some_and(|b| b.is_mapped())
                    && s.family == family && s.variant == guard_variant
                    && s.library_revision == library_revision
            }, move |selection| {
                if let Some(selection) = selection {
                    let paths = match selection.paths() {
                        Ok(paths) => paths,
                        Err(e) => {
                            busy.set(false);
                            if let Some(b) = button.upgrade() { b.set_sensitive(true); }
                            st.set_text(&e);
                            return;
                        }
                    };
                    let grant = selection.grant();
                    if !paths.is_empty() {
                        busy.set(true);
                        if let Some(b) = button.upgrade() {
                            b.set_sensitive(false);
                        }
                        let (tx, rx) = std::sync::mpsc::sync_channel(1);
                        let model = model.clone();
                        let result = std::thread::Builder::new()
                            .name("m2m-native-animation-import".into())
                            .spawn(move || {
                                let checked = match grant {
                                    Some(grant) => grant.inputs(&paths),
                                    None => Ok(paths),
                                };
                                let result = checked.and_then(|paths|
                                    crate::display_export::bounded(&model).and_then(|bytes| {
                                        crate::animation_ingress::load(&paths, &bytes, family.key())
                                    }));
                                let _ = tx.send(result);
                            });
                        if let Err(e) = result {
                            busy.set(false);
                            st.set_text(&e.to_string());
                            if let Some(b) = button.upgrade() {
                                b.set_sensitive(true);
                            }
                        } else {
                            let a = a.clone();
                            let l = l.clone();
                            let c = c.clone();
                            let st = st.clone();
                            let busy = busy.clone();
                            let button = button.clone();
                            let variant = variant.clone();
                            glib::timeout_add_local(
                                std::time::Duration::from_millis(50),
                                move || {
                                    let result = match rx.try_recv() {
                                        Ok(r) => r,
                                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                                            return glib::ControlFlow::Continue
                                        }
                                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                            Err("Import worker stopped".into())
                                        }
                                    };
                                    busy.set(false);
                                    if let Some(b) = button.upgrade() {
                                        b.set_sensitive(true);
                                    }
                                    match result {
                                        Ok(rows) => {
                                            let mut state = a.borrow_mut();
                                            if state.family != family || state.variant != variant
                                                || (scoped && (state.library_revision != library_revision
                                                    || !button.upgrade().is_some_and(|b| b.is_mapped()))) {
                                                st.set_text("Source rig changed: import cancelled");
                                                return glib::ControlFlow::Break;
                                            }
                                            let mut added = 0;
                                            let mut selected = None;
                                            for row in rows {
                                                if !state.imported_id(&row.clip.id) {
                                                    if selected.is_none() {
                                                        selected = Some(row.clip.id.clone());
                                                    }
                                                    state.imported.push((
                                                        family,
                                                        variant.clone(),
                                                        row,
                                                    ));
                                                    added += 1;
                                                }
                                            }
                                            let theme = state.theme;
                                            if let Err(e) = state.rebuild_catalog(theme) {
                                                st.set_text(&e);
                                            }
                                            if state.generation == generation {
                                                if let Some(id) = selected {
                                                    state.select(id);
                                                }
                                            }
                                            drop(state);
                                            replace_list(&l, &a, &c);
                                            st.set_text(&format!(
                                                "Imported {added} verified animation(s)"
                                            ));
                                        }
                                        Err(e) => {
                                            st.set_text(&e);
                                            let d = gtk::MessageDialog::builder()
                                                .modal(true)
                                                .message_type(gtk::MessageType::Error)
                                                .buttons(gtk::ButtonsType::Close)
                                                .text("Animation import refused")
                                                .secondary_text(&e)
                                                .build();
                                            if let Some(b) = button.upgrade() {
                                                if let Some(parent) =
                                                    b.root().and_downcast::<gtk::Window>()
                                                {
                                                    d.set_transient_for(Some(&parent));
                                                }
                                            }
                                            d.connect_response(|d, _| d.close());
                                            d.present();
                                        }
                                    }
                                    glib::ControlFlow::Break
                                },
                            );
                        }
                    } else {
                        busy.set(false);
                        if let Some(b) = button.upgrade() { b.set_sensitive(true); }
                    }
                } else if scoped {
                    busy.set(false);
                    if let Some(b) = button.upgrade() { b.set_sensitive(true); }
                }
            });
        });
        let download = button("Download", "btn-primary");
        download.set_hexpand(true);
        download.set_sensitive(false);
        download.set_tooltip_text(Some(
            "Export selected animations with the original textured model",
        ));
        let export_busy = Rc::new(Cell::new(false));
        let busy = export_busy.clone();
        let a = state.clone();
        let st = status.clone();
        download.connect_clicked(move |b| {
            if busy.get() {
                return;
            }
            let (model, family, clips, props, authority) = {
                let s = a.borrow();
                if s.prior_props.is_some() {
                    st.set_text("Wait for actual prop attachment before exporting");
                    return;
                }
                let model = match s.model_path() {
                    Ok(p) => p,
                    Err(e) => {
                        st.set_text(&e);
                        return;
                    }
                };
                let entry = s.assets.rig(s.family);
                let variant = s
                    .variant
                    .as_ref()
                    .and_then(|id| entry.model_variations.iter().find(|v| &v.name == id));
                let clips = s
                    .clips
                    .iter()
                    .filter(|c| s.selected.contains(&s.current_key(&c.id)))
                    .map(|c| {
                        (
                            c.animation.name.clone(),
                            c.file.clone(),
                            (!s.imported_id(&c.id)).then(|| {
                                crate::display_adjustment::DisplayAdjustment {
                                    source_id: c.animation.file.clone(),
                                    variant_id: s.variant.clone(),
                                    tracking_bone: entry.position_tracking_bone_name.clone(),
                                    arm_warp: variant.map_or(0., |v| v.expand_arms),
                                    pelvis_scale: variant.map_or(1., |v| v.pelvis_position_scale),
                                }
                            }),
                        )
                    })
                    .collect::<Vec<_>>();
                (model, s.family.key().to_owned(), clips, s.props.clone(),
                    (s.family, s.variant.clone(), s.library_revision, s.selected.clone(), s.props.clone()))
            };
            if clips.is_empty() {
                return;
            }
            busy.set(true);
            b.set_sensitive(false);
            b.set_label("Preparing GLB…");
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let name = format!("{family}-animations.glb");
            let result = std::thread::Builder::new()
                .name("m2m-native-glb-export".into())
                .spawn(move || {
                    let outcome = (|| {
                        let data = crate::display_export::bounded(&model)?;
                        let mut loaded = Vec::new();
                        let mut total = 0usize;
                        for (id, file, display) in clips {
                            let bytes = crate::display_export::bounded(&file)?;
                            total = total
                                .checked_add(bytes.len())
                                .filter(|n| *n <= 128 * 1024 * 1024)
                                .ok_or("Selected animation input budget exceeded")?;
                            loaded.push((id, bytes, display));
                        }
                        let full = crate::display_export::export_mixed(&data, &family, &loaded)?;
                        crate::props::append_to_export(&full, &props)
                    })();
                    let _ = tx.send(outcome);
                });
            if let Err(e) = result {
                busy.set(false);
                st.set_text(&e.to_string());
                return;
            }
            let st = st.clone();
            let busy = busy.clone();
            let b = b.downgrade();
            let guard = a.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                let Some(b) = b.upgrade() else {
                    busy.set(false);
                    return glib::ControlFlow::Break;
                };
                match rx.try_recv() {
                    Ok(Ok(bytes)) => {
                        let dlg = crate::file_access::Browser::native(
                            "Export selected model animations (.glb or .gltf)",
                            b.root().and_downcast::<gtk::Window>().as_ref(),
                            gtk::FileChooserAction::Save,
                            "Save",
                            "Cancel",
                        );
                        dlg.chooser().set_current_name(&name);
                        crate::full_glb_export::configure_formats(dlg.chooser(), true);
                        let st = st.clone();
                        let busy = busy.clone();
                        let state = guard.clone();
                        let authority = authority.clone();
                        let owner = b.downgrade();
                        let status = st.clone();
                        dlg.run(&status, move || {
                            let s = state.borrow();
                            owner.upgrade().is_some_and(|b| b.is_mapped())
                                && (s.family, &s.variant, s.library_revision, &s.selected, &s.props)
                                    == (authority.0, &authority.1, authority.2, &authority.3, &authority.4)
                                && s.prior_props.is_none()
                        }, move |selection| {
                            if let Some(selection) = selection {
                                crate::full_glb_export::save_async_selection(&selection, bytes, true, st.clone());
                            }
                            busy.set(false);
                        });
                        glib::ControlFlow::Break
                    }
                    Ok(Err(e)) => {
                        busy.set(false);
                        st.set_text(&e);
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        busy.set(false);
                        st.set_text("Export worker closed before completion");
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                }
            });
        });
        footer.append(&upload);
        footer.append(&download);
        right_content.append(&footer);
        let rig_entries = state.borrow().assets.catalog.entries.clone();
        for rig in rig_entries {
            let b = gtk::Button::new();
            b.add_css_class("panel-item");
            crate::workshop::rig_button_content(
                &b,
                rig.skeleton_type,
                &rig.rig_display_name,
                rig.skeleton_type == SkeletonType::Human,
            );
            rig_buttons.borrow_mut().push(b.clone());
            let family = rig.skeleton_type;
            let a = state.clone();
            let l = list.clone();
            let c = count.clone();
            let flow = models.clone();
            let st = status.clone();
            let buttons = rig_buttons.clone();
            b.connect_clicked(move |_| {
                let result = a.borrow_mut().set_rig(family);
                match result {
                    Ok(()) => {
                        let s = a.borrow();
                        for (b, rig) in buttons.borrow().iter().zip(&s.assets.catalog.entries) {
                            crate::workshop::rig_button_content(
                                b,
                                rig.skeleton_type,
                                &rig.rig_display_name,
                                rig.skeleton_type == s.family,
                            );
                        }
                        drop(s);
                        model_grid(&flow, &a, &st);
                        replace_list(&l, &a, &c);
                    }
                    Err(e) => st.set_text(&e),
                }
            });
            rig_list.append(&b);
        }
        let center = gtk::Box::new(gtk::Orientation::Vertical, 8);
        center.set_margin_start(6);
        center.set_margin_end(6);
        center.set_hexpand(true);
        center.set_vexpand(true);
        let overlay = gtk::Overlay::new();
        overlay.set_vexpand(true);
        overlay.add_css_class("viewport");
        overlay.add_css_class("workshop-viewport");
        overlay.set_overflow(gtk::Overflow::Hidden);
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        overlay.set_child(Some(&picture));
        let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tools.set_halign(gtk::Align::Start);
        tools.set_valign(gtk::Align::Start);
        tools.set_margin_top(8);
        tools.set_margin_start(8);
        tools.add_css_class("viewport-tools");
        let mut tool_buttons = Vec::new();
        for (name, kind) in [
            ("Perspective", 0),
            ("Grid", 1),
            ("Bones", 2),
            ("Wire", 3),
            ("Frame", 4),
        ] {
            let b = button(name, "tool-btn");
            let a = state.clone();
            b.connect_clicked(move |b| {
                let mut s = a.borrow_mut();
                match kind {
                    0 => {
                        s.orthographic = !s.orthographic;
                        b.set_label(if s.orthographic {
                            "Orthographic"
                        } else {
                            "Perspective"
                        });
                    }
                    1 => {
                        let grid = s.shared.borrow().grid;
                        s.shared.borrow_mut().grid = !grid;
                    }
                    2 => s.bones = !s.bones,
                    3 => s.wire = !s.wire,
                    _ => {
                        s.pan = [0.; 2];
                        s.camera_anchor = None;
                        s.zoom = 1.;
                    }
                };
                // Camera/view-only controls do not invalidate semantic rig/clip
                // generation or stop animation playback.
            });
            tool_buttons.push((kind, b.clone()));
            tools.append(&b);
        }
        overlay.add_overlay(&tools);
        let props = build_props_panel(&state, &status)?;
        props.set_halign(gtk::Align::End);
        props.set_valign(gtk::Align::Start);
        props.set_margin_top(8);
        props.set_margin_end(8);
        overlay.add_overlay(&props);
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
        let axes = crate::workshop::orientation_widget(read, apply);
        axes.set_halign(gtk::Align::Start);
        axes.set_valign(gtk::Align::End);
        axes.set_margin_start(12);
        axes.set_margin_bottom(13);
        overlay.add_overlay(&axes);
        let hint = crate::workshop::mouse_hints();
        hint.set_halign(gtk::Align::Start);
        hint.set_valign(gtk::Align::End);
        hint.set_margin_start(110);
        hint.set_margin_bottom(12);
        overlay.add_overlay(&hint);
        let a = state.clone();
        tools.add_tick_callback(move |_, _| {
            let s = a.borrow();
            for (k, b) in &tool_buttons {
                let on = match k {
                    0 => s.orthographic,
                    1 => s.shared.borrow().grid,
                    2 => s.bones,
                    3 => s.wire,
                    _ => false,
                };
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
        let orbit = gtk::GestureDrag::new();
        orbit.set_button(1);
        let drag = Rc::new(Cell::new((0., 0.)));
        let d = drag.clone();
        let a = state.clone();
        orbit.connect_drag_begin(move |_, _, _| {
            let s = a.borrow();
            d.set((f64::from(s.yaw), f64::from(s.pitch)));
        });
        let a = state.clone();
        orbit.connect_drag_update(move |_, x, y| {
            let mut s = a.borrow_mut();
            let (yaw, pitch) = drag.get();
            s.yaw = (yaw - x * 0.006) as f32;
            s.pitch = ((pitch + y * 0.006) as f32).clamp(-1.565, 1.565);
        });

        let observe = observations.clone();
        orbit.connect_drag_begin(move |_, _, _| observe.pointer("Explore", "orbit", true));
        let observe = observations.clone();
        orbit.connect_drag_end(move |_, _, _| observe.pointer("Explore", "orbit", false));
        let observe = observations.clone();
        orbit.connect_cancel(move |_, _| observe.pointer("Explore", "orbit", false));
        picture.add_controller(orbit);
        let pan = gtk::GestureDrag::new();
        pan.set_button(2);
        let origin = Rc::new(Cell::new([0.; 2]));
        let o = origin.clone();
        let a = state.clone();
        pan.connect_drag_begin(move |_, _, _| o.set(a.borrow().pan));
        let a = state.clone();
        pan.connect_drag_update(move |_, x, y| {
            let mut s = a.borrow_mut();
            let p = origin.get();
            s.pan = [p[0] - x as f32 * 0.005, p[1] + y as f32 * 0.005];
        });

        let observe = observations.clone();
        pan.connect_drag_begin(move |_, _, _| observe.pointer("Explore", "pan", true));
        let observe = observations.clone();
        pan.connect_drag_end(move |_, _, _| observe.pointer("Explore", "pan", false));
        let observe = observations.clone();
        pan.connect_cancel(move |_, _| observe.pointer("Explore", "pan", false));
        picture.add_controller(pan);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let a = state.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let mut s = a.borrow_mut();
            s.zoom = (s.zoom * (dy * 0.08).exp() as f32).clamp(0.15, 8.);
            glib::Propagation::Stop
        });
        picture.add_controller(scroll);
        center.append(&overlay);
        let pb = gtk::Box::new(gtk::Orientation::Vertical, 2);
        pb.add_css_class("playback");
        let clip_title = label("", "pb-title");
        pb.append(&clip_title);
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let prev = button("◁", "tool-btn");
        let toggle = button("⏸", "seg-active");
        let next = button("▷", "tool-btn");
        let frames = label("0 / 0", "status-text");
        let scrub = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 1., 1.);
        scrub.set_digits(0);
        scrub.set_draw_value(false);
        scrub.set_tooltip_text(Some("Seek in 30-fps display frames"));
        prev.set_tooltip_text(Some("Previous frame"));
        next.set_tooltip_text(Some("Next frame"));
        toggle.set_tooltip_text(Some("Play / pause"));
        let looping = gtk::CheckButton::with_label("Loop");
        looping.set_active(true);
        let speed = gtk::DropDown::from_strings(&["0.1×", "0.25×", "0.5×", "1×", "1.5×", "2×"]);
        speed.set_selected(3);
        speed.set_tooltip_text(Some("Playback speed"));
        scrub.set_hexpand(true);
        bar.append(&prev);
        bar.append(&toggle);
        bar.append(&next);
        bar.append(&frames);
        bar.append(&scrub);
        bar.append(&looping);
        bar.append(&speed);
        pb.append(&bar);
        center.append(&pb);
        let a = state.clone();
        toggle.connect_clicked(move |b| {
            let mut s = a.borrow_mut();
            if s.playing || s.scrub_resume.is_some() {
                s.playing = false;
                s.scrub_resume = None;
            } else {
                s.play();
            }
            s.change();
            b.set_label(if s.playing { "⏸" } else { "▶" });
        });
        for (b, dir) in [(prev.clone(), -1.), (next.clone(), 1.)] {
            let a = state.clone();
            b.connect_clicked(move |_| {
                let mut s = a.borrow_mut();
                s.time = (s.time + dir / DISPLAY_FPS).clamp(0., s.duration());
                s.playing = false;
                s.scrub_resume = None;
                s.change();
            });
        }
        let a = state.clone();
        looping.connect_toggled(move |b| {
            let mut s = a.borrow_mut();
            s.looping = b.is_active();
            s.change();
        });
        let a = state.clone();
        speed.connect_selected_notify(move |w| {
            if let Some(rate) = PLAYBACK_RATES.get(w.selected() as usize) {
                let mut s = a.borrow_mut();
                s.playback_rate = *rate;
                s.change();
            }
        });
        // Observe GTK's real range pointer gesture without claiming it.
        // Capture runs before GtkScale consumes the press/release. Final
        // value changes only seek and cannot undo resume; handling release
        // synchronously avoids a stale idle resuming a newer gesture.
        let events = gtk::EventControllerLegacy::new();
        events.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = state.clone();
        let obs = observations.clone();
        events.connect_event(move |_, event| {
            use gdk::EventType::*;
            let primary = event
                .downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.button() == 1);
            match event.event_type() {
                ButtonPress if primary => {
                    a.borrow_mut().begin_scrub();
                    obs.pointer(
                        "Explore",
                        "timeline scrub",
                        a.borrow().scrub_resume.is_some(),
                    );
                }
                ButtonRelease if primary => {
                    a.borrow_mut().finish_scrub();
                    obs.pointer("Explore", "timeline scrub", false);
                }
                GrabBroken => {
                    a.borrow_mut().finish_scrub();
                    obs.pointer("Explore", "timeline scrub", false);
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        scrub.add_controller(events);
        let a = state.clone();
        let obs = observations.clone();
        scrub.connect_unmap(move |_| {
            a.borrow_mut().finish_scrub();
            obs.pointer("Explore", "timeline scrub", false);
        });
        let updating = Rc::new(Cell::new(false));
        let up = updating.clone();
        let a = state.clone();
        scrub.connect_value_changed(move |v| {
            if !up.get() {
                let mut s = a.borrow_mut();
                if s.clip().is_some() {
                    // GTK integer display frames match the installed HTML
                    // range input. The mixer itself still samples seconds.
                    s.time = ((v.value().round() as f32) / DISPLAY_FPS).clamp(0., s.duration());
                    s.change();
                }
            }
        });

        let worker = ViewportWorker::spawn_latest();
        let a = state.clone();
        let pic = picture.clone();
        let st = status.clone();
        let last = Rc::new(RefCell::new(None::<RenderRequest>));
        let launched = last.clone();
        let camera_qa = std::env::var_os("M2M_NATIVE_CAMERA_QA").is_some_and(|v| v == "1");
        let qa_started = Instant::now();
        let mut last_submission = None::<Instant>;
        let mut last_total = None::<u32>;
        glib::timeout_add_local(std::time::Duration::from_millis(8), move || {
            if !pic.is_mapped() {
                a.borrow_mut().clock = Instant::now();
                return glib::ControlFlow::Continue;
            }
            let mut s = a.borrow_mut();
            if !export_busy.get() {
                let selected = s
                    .clips
                    .iter()
                    .filter(|c| s.selected.contains(&s.current_key(&c.id)))
                    .count();
                if download.is_sensitive() != (selected > 0) {
                    download.set_sensitive(selected > 0);
                }
                let text = format!("Download ({selected})");
                if download.label().as_deref() != Some(text.as_str()) {
                    download.set_label(&text);
                }
            }
            let now = Instant::now();
            let dt = (now - s.clock).as_secs_f32().min(0.1);
            s.clock = now;
            if s.playing
                && s.duration() > 0.
                && s.accepted
                    .as_ref()
                    .is_some_and(|a| a.generation == s.generation)
            {
                (s.time, s.playing) =
                    advance_playback(s.time, dt, s.duration(), s.playback_rate, s.looping);
            }
            let speed = s.shared.borrow().angular_speed();
            s.yaw += dt * speed;
            let total = s.clip().map_or(0, |c| total_frames(c.animation.duration));
            let available = s.clip().is_some();
            updating.set(true);
            if last_total != Some(total) {
                scrub.set_range(0., f64::from(total.max(1)));
                scrub.clear_marks();
                for tick in tick_frames(total) {
                    scrub.add_mark(f64::from(tick), gtk::PositionType::Bottom, None);
                }
                last_total = Some(total);
            }
            // Avoid moving a held thumb from a timer-driven update.
            if s.scrub_resume.is_none() {
                scrub.set_value(f64::from(displayed_frame(s.time).min(total)));
            }
            updating.set(false);
            for b in [&prev, &toggle, &next] {
                if b.is_sensitive() != available {
                    b.set_sensitive(available);
                }
            }
            if scrub.is_sensitive() != (available && total > 0) {
                scrub.set_sensitive(available && total > 0);
            }
            if let Some(c) = s.clip() {
                if clip_title.text().as_str() != c.label {
                    clip_title.set_text(&c.label);
                }
                let frame = displayed_frame(s.time);
                let text = format!("{frame} / {total}");
                if frames.text().as_str() != text {
                    frames.set_text(&text);
                }
            } else {
                if clip_title.text().as_str() != "No animation selected" {
                    clip_title.set_text("No animation selected");
                }
                if frames.text().as_str() != "0 / 0" {
                    frames.set_text("0 / 0");
                }
            }
            let playback_label = if s.playing || s.scrub_resume == Some(true) {
                "⏸"
            } else {
                "▶"
            };
            if toggle.label().as_deref() != Some(playback_label) {
                toggle.set_label(playback_label);
            }
            let scale = pic.scale_factor().max(1);
            let dims = [
                (pic.width() * scale).max(16) as u32,
                (pic.height() * scale).max(16) as u32,
            ];
            if pic.width() > 32 && pic.height() > 32 {
                match s.request(dims) {
                    Ok(req) => {
                        // Poll the mailbox quickly for responsive pointer input,
                        // but do not render duplicate display refreshes while
                        // merely advancing the animation clock. Semantic changes,
                        // resizes and active pointer interactions remain immediate.
                        let immediate = observations.interacting("Explore")
                            || launched.borrow().as_ref().is_none_or(|old| {
                                old.generation != req.generation
                                    || old.dimensions != req.dimensions
                                    || old.yaw != req.yaw
                                    || old.pitch != req.pitch
                                    || old.zoom != req.zoom
                                    || old.pan != req.pan
                                    || old.camera_anchor != req.camera_anchor
                                    || old.grid != req.grid
                                    || old.bones != req.bones
                                    || old.wire != req.wire
                                    || old.orthographic != req.orthographic
                                    || old.light != req.light
                                    || old.floor_rgb != req.floor_rgb
                                    || old.grid_rgb != req.grid_rgb
                                    || old.bone_opacity != req.bone_opacity
                            });
                        let due = last_submission.is_none_or(|last| {
                            now.duration_since(last) >= std::time::Duration::from_millis(15)
                        });
                        if launched.borrow().as_ref() != Some(&req)
                            && (immediate || !s.playing || due)
                            && worker.request(req.clone())
                        {
                            last_submission = Some(now);
                            if launched
                                .borrow()
                                .as_ref()
                                .is_none_or(|old| old.generation != req.generation)
                            {
                                observations.clear("Explore");
                            }
                            *launched.borrow_mut() = Some(req);
                        }
                    }
                    Err(e) => {
                        s.render_error = Some((s.generation, e.clone()));
                        st.set_text(&e);
                    }
                }
            }
            if let Some(reply) = worker.latest() {
                match reply {
                    RenderReply::Frame(generation, frame, observation)
                        if generation == s.generation =>
                    {
                        if camera_qa {
                            eprintln!("M2M_CAMERA_FRAME elapsed_ms={:.3} render_ms={:.3} camera={:?} dims={:?} interacting={} playing={}",qa_started.elapsed().as_secs_f64()*1000.,observation.render_ms,observation.camera,observation.dimensions,observations.interacting("Explore"),s.playing);
                        }
                        s.accepted = Some(AcceptedPlayback {
                            family: s.family,
                            variant: s.variant.clone(),
                            current: s.current.clone(),
                            generation,
                            time: observation.time,
                        });
                        s.render_error = None;
                        s.prior_props = None;
                        let projection = crate::app_state::PageObservation {
                            skeleton_type: s.family.key().into(),
                            catalog_rig: Some(s.family),
                            active_animation: s.clip().map(|c| c.animation.file.clone()),
                            active_track_count: observation.track_count,
                            active_duration: observation.duration,
                            process_step: "Explore playback".into(),
                            render: *observation,
                        };
                        if s.published_library_revision != Some(s.library_revision) {
                            observations.library(
                                s.family,
                                s.clips.iter().map(|c| c.animation.clone()).collect(),
                            );
                            s.published_library_revision = Some(s.library_revision);
                        }
                        observations.accept("Explore", projection);
                        if let Some(id) = s.current.clone() {
                            if s.imported_id(&id) && !s.imported_posters.contains_key(&id) {
                                if let Some(poster) = imported_poster(&frame) {
                                    s.imported_posters.insert(id, poster);
                                    s.catalog_generation = s.catalog_generation.wrapping_add(1);
                                }
                            }
                        }
                        let texture = gdk::MemoryTexture::new(
                            frame.info.width as i32,
                            frame.info.height as i32,
                            gdk::MemoryFormat::R8g8b8a8Premultiplied,
                            &glib::Bytes::from_owned(frame.rgba),
                            frame.info.width as usize * 4,
                        );
                        pic.set_paintable(Some(&texture));
                        st.set_text("Ready · native wgpu");
                    }
                    RenderReply::Error(generation, e) if generation == s.generation => {
                        if let Some(previous) = s.prior_props.take() {
                            s.props = previous;
                            s.change();
                            st.set_text(&format!("Prop refused; previous selection restored: {e}"));
                            return glib::ControlFlow::Continue;
                        }
                        s.render_error = Some((generation, e.clone()));
                        s.accepted = None;
                        st.set_text(&e);
                        pic.set_paintable(None::<&gdk::Paintable>);
                    }
                    _ => {}
                }
            }
            glib::ControlFlow::Continue
        });
        let paned_left = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned_left.set_start_child(Some(&left));
        paned_left.set_resize_start_child(false);
        paned_left.set_resize_end_child(true);
        paned_left.set_shrink_start_child(false);
        let paned_right = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned_right.set_start_child(Some(&center));
        paned_right.set_end_child(Some(&right));
        paned_right.set_resize_start_child(true);
        paned_right.set_resize_end_child(false);
        paned_right.set_shrink_end_child(false);
        paned_left.set_end_child(Some(&paned_right));
        root.append(&paned_left);
        paned_left.set_hexpand(true);
        paned_left.set_vexpand(true);
        let pl = paned_left.clone();
        let pr = paned_right.clone();
        let lbox = left.clone();
        let rbox = right.clone();
        let lc = left_content.clone();
        let rc = right_content.clone();
        let last_width = Cell::new(0);
        let settle = Rc::new(Cell::new(4));
        let previous = Cell::new(([0, 0], [0, 0]));
        {
            let prefs = workspace.borrow();
            set_dock_collapsed(
                &left_content,
                &left_title,
                &left_toggle,
                prefs.left_collapsed,
                true,
            );
            set_dock_collapsed(
                &right_content,
                &right_title,
                &right_toggle,
                prefs.right_collapsed,
                false,
            );
        }
        let pending = settle.clone();
        let prefs = workspace.clone();
        // Widths are absolute preferences, as installed; default proportional
        // widths are not persisted by initial allocation or window resizing.
        // Both children have their own measured baseline; collapsing one
        // never overwrites its expanded width or the other dock's preference.
        root.add_tick_callback(move |widget, _| {
            let w = widget.width();
            if w > 0 && w != last_width.get() {
                last_width.set(w);
                pending.set(4);
            }
            if w > 0 && pending.get() > 0 {
                let p = prefs.borrow();
                let l = if lc.is_visible() {
                    dock_width(w, p.left_width, true)
                } else {
                    46
                };
                let r = if rc.is_visible() {
                    dock_width(w, p.right_width, false)
                } else {
                    46
                };
                if pl.position() != l {
                    pl.set_position(l);
                }
                if pr.width() > r + 100 {
                    let right_position = pr.width() - r - 6;
                    if pr.position() != right_position {
                        pr.set_position(right_position);
                    }
                }
                pending.set(pending.get() - 1);
                // After a final allocation, establish a fresh actual baseline.
                if pending.get() == 0 {
                    previous.set(([0, 0], [0, 0]));
                }
            } else if w > 0 {
                let widths = [lbox.width(), rbox.width()];
                let positions = [pl.position(), pr.position()];
                let (old, old_positions) = previous.replace((widths, positions));
                if old[0] > 0 && old[1] > 0 && widths[0] + widths[1] < w - 100 {
                    let left_changed = widths[0] != old[0] && positions[0] != old_positions[0];
                    let right_changed = widths[1] != old[1] && positions[1] != old_positions[1];
                    let mut p = prefs.borrow_mut();
                    if lc.is_visible() && left_changed {
                        let target = dock_width(w, Some(widths[0]), true);
                        p.left_width = Some(target);
                        if widths[0] > target + 2 && pl.min_position() <= target {
                            pending.set(4);
                        }
                    }
                    // Resizing the outer handle can also reallocate the inner
                    // pane. Do not treat this as instruction to resize the
                    // right dock; its fixed expanded width remains authoritative.
                    if rc.is_visible() && right_changed && !left_changed {
                        let target = dock_width(w, Some(widths[1]), false);
                        p.right_width = Some(target);
                        if widths[1] > target + 2 && pr.max_position() >= pr.width() - target - 6 {
                            pending.set(4);
                        }
                    }
                    if (left_changed && (!lc.is_visible() || right_changed))
                        || (right_changed && !rc.is_visible())
                    {
                        pending.set(4);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
        let p = workspace.clone();
        let pending = settle.clone();
        left_toggle.connect_clicked(move |b| {
            let collapsed = left_content.is_visible();
            p.borrow_mut().left_collapsed = collapsed;
            set_dock_collapsed(&left_content, &left_title, b, collapsed, true);
            pending.set(4);
        });
        let p = workspace;
        right_toggle.connect_clicked(move |b| {
            let collapsed = right_content.is_visible();
            p.borrow_mut().right_collapsed = collapsed;
            set_dock_collapsed(&right_content, &right_title, b, collapsed, false);
            settle.set(4);
        });

        Ok(Self { root, authority })
    }
}

/// Actual Explore state controller. The same State, buttons and accepted
/// viewport receipts serve GUI and MCP; no second animation player.
#[derive(Clone)]
pub struct ExploreAuthority {
    state: Rc<RefCell<State>>,
    models: gtk::FlowBox,
    buttons: Rc<RefCell<Vec<gtk::Button>>>,
    list: gtk::StringList,
    count: gtk::Label,
    status: gtk::Label,
}
#[derive(Clone)]
struct PriorSelection {
    family: SkeletonType,
    props: Vec<crate::props::PropRequest>,
    variant: Option<String>,
    current: Option<String>,
    time: f32,
    playing: bool,
    query: String,
    filter: Filter,
    selected_only: bool,
    pan: [f32; 2],
    zoom: f32,
    camera_anchor: Option<[f32; 3]>,
}
#[derive(Clone, Copy, PartialEq)]
struct ViewportEdit {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    pan: [f32; 2],
    anchor: Option<[f32; 3]>,
    bones: bool,
    wire: bool,
    settings: crate::settings::SceneSettings,
}
impl ViewportEdit {
    fn read(s: &State) -> Self {
        Self {
            yaw: s.yaw,
            pitch: s.pitch,
            zoom: s.zoom,
            pan: s.pan,
            anchor: s.camera_anchor,
            bones: s.bones,
            wire: s.wire,
            settings: *s.shared.borrow(),
        }
    }
    fn apply(self, s: &mut State) {
        s.yaw = self.yaw;
        s.pitch = self.pitch;
        s.zoom = self.zoom;
        s.pan = self.pan;
        s.camera_anchor = self.anchor;
        s.bones = self.bones;
        s.wire = self.wire;
        *s.shared.borrow_mut() = self.settings;
        s.change();
    }
}
impl ExploreAuthority {
    /// Materialize all persisted clips before touching the one real Explore
    /// catalog. A failed parse/export leaves the existing catalog unchanged.
    pub fn refresh_authored(
        &self,
        entries: &[crate::author_library::SavedEntry],
    ) -> Result<(), String> {
        let assets = self.state.borrow().assets.clone();
        let prepared = entries
            .iter()
            .map(|e| crate::animation_ingress::authored(e, &assets))
            .collect::<Result<Vec<_>, _>>()?;
        let mut state = self.state.borrow_mut();
        let old = std::mem::replace(&mut state.authored, prepared);
        let theme = state.theme;
        if let Err(e) = state.rebuild_catalog(theme) {
            state.authored = old;
            return Err(e);
        }
        let live = state
            .authored
            .iter()
            .map(|(_, _, x)| x.clip.id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        state
            .selected
            .retain(|(_, id)| !id.starts_with("authored-") || live.contains(id));
        state
            .workspace
            .borrow_mut()
            .favorites
            .retain(|(_, id)| !id.starts_with("authored-") || live.contains(id));
        state
            .imported_posters
            .retain(|id, _| !id.starts_with("authored-") || live.contains(id));
        state.change();
        drop(state);
        self.refresh();
        Ok(())
    }
    /// Exact camera position and pivot, integrated with the GUI's orbit/zoom/pan state.
    /// No remote-only camera or synthetic receipt. A pending action returns only
    /// after a new actual frame from the same state generation is observed.
    pub fn viewport_set(
        &self,
        req: &mesh2motion_rust_fork_desktop_mcp::AuthoringRequest,
        obs: crate::app_state::Observations,
        next: crate::settings::SceneSettings,
    ) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        use mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode as E;
        let fail = |code, msg: &str| D::Immediate(req.error_response(req.error(code, msg)));
        let Some(o) = obs.get("Explore") else {
            return fail(E::RigUnavailable, "No accepted camera frame");
        };
        let p = &req.payload;
        let mut state = self.state.borrow_mut();
        let prior = ViewportEdit::read(&state);
        let (bones, wire) = match crate::mcp_controller::viewport_overlay_plan(p, prior.bones, prior.wire) {
            Ok(v) => v,
            Err(e) => return fail(e, "Invalid overlay controls"),
        };
        let camera = match crate::mcp_controller::viewport_camera_plan(
            p, prior.yaw, o.render.base_fit_distance, next,
        ) {
            Ok(v) => v,
            Err((e, message)) => return fail(e, message),
        };
        let mut desired = ViewportEdit { bones, wire, settings: next, ..prior };
        if let Some(camera) = camera {
            desired.yaw = camera.yaw;
            desired.pitch = camera.pitch;
            desired.zoom = camera.zoom;
            desired.pan = [0.; 2];
            desired.anchor = Some(camera.target);
        }
        desired.apply(&mut state);
        let generation = state.generation;
        drop(state);
        let a = self.clone();
        let r = req.clone();
        let restore = move |s: &mut State| {
            // Never undo a more recent GUI gesture or settings edit.
            if s.generation == generation && ViewportEdit::read(s) == desired {
                prior.apply(s);
            }
        };
        D::Deferred(Box::new(move |cancel| {
            let mut s = a.state.borrow_mut();
            if cancel {
                restore(&mut s);
                return None;
            }
            if s.generation != generation || obs.interacting("Explore") {
                return Some(r.error_response(r.error(
                    E::SessionConflict,
                    "Visible viewport changed before camera acceptance",
                )));
            }
            if let Some((g, e)) = &s.render_error {
                if *g == generation {
                    let e = e.clone();
                    restore(&mut s);
                    return Some(r.error_response(r.error(E::RigUnavailable, &e)));
                }
            }
            if s.accepted
                .as_ref()
                .is_none_or(|a| a.generation != generation)
            {
                return None;
            }
            if ViewportEdit::read(&s) != desired && next.turntable == 0. {
                return Some(r.error_response(r.error(
                    E::SessionConflict,
                    "Visible controls changed before acceptance",
                )));
            }
            drop(s);
            let accepted = obs.get("Explore")?;
            if camera.is_some_and(|c| !crate::mcp_controller::viewport_camera_matches(c, &accepted.render)) {
                return None;
            }
            if accepted.render.bones != bones
                || accepted.render.wire != wire
                || accepted.render.grid != next.grid
            {
                return None;
            }
            match crate::mcp_controller::viewport_state_for("Explore", &obs, next) {
                Ok(v) => Some(r.success_response(v)),
                Err(e) => Some(r.error_response(r.error(e, "Actual camera frame unavailable"))),
            }
        }))
    }

    fn refresh(&self) {
        let s = self.state.borrow();
        for (b, rig) in self.buttons.borrow().iter().zip(&s.assets.catalog.entries) {
            crate::workshop::rig_button_content(
                b,
                rig.skeleton_type,
                &rig.rig_display_name,
                rig.skeleton_type == s.family,
            );
        }
        drop(s);
        model_grid(&self.models, &self.state, &self.status);
        replace_list(&self.list, &self.state, &self.count);
    }
    fn prior(&self) -> PriorSelection {
        let s = self.state.borrow();
        PriorSelection {
            family: s.family,
            props: s.props.clone(),
            variant: s.variant.clone(),
            current: s.current.clone(),
            time: s.time,
            playing: s.playing,
            query: s.query.clone(),
            filter: s.filter,
            selected_only: s.selected_only,
            pan: s.pan,
            zoom: s.zoom,
            camera_anchor: s.camera_anchor,
        }
    }
    fn restore(&self, p: &PriorSelection, generation: u64) {
        let mut s = self.state.borrow_mut();
        if s.generation != generation {
            return;
        } // never overwrite a newer GUI selection
        let changed = s.family != p.family || s.variant != p.variant;
        s.family = p.family;
        s.props = p.props.clone();
        s.prior_props = None;
        s.variant = p.variant.clone();
        let theme = s.theme;
        let _ = s.rebuild_catalog(theme);
        if changed {
            s.library_revision = s.library_revision.wrapping_add(1);
        }
        s.current = p.current.clone();
        s.time = p.time;
        s.playing = p.playing;
        s.query = p.query.clone();
        s.filter = p.filter;
        s.selected_only = p.selected_only;
        s.pan = p.pan;
        s.zoom = p.zoom;
        s.camera_anchor = p.camera_anchor;
        s.change();
        drop(s);
        self.refresh();
    }
    fn revision(s: &State) -> String {
        format!("{}:{}", s.library_instance, s.library_revision)
    }
    fn accepted(s: &State) -> bool {
        s.accepted.as_ref().is_some_and(|a| {
            a.family == s.family
                && a.variant == s.variant
                && a.current == s.current
                && a.generation == s.generation
        })
    }
    fn status(&self) -> serde_json::Value {
        let s = self.state.borrow();
        let loaded = Self::accepted(&s);
        let c = s.clip();
        let playback = if loaded {
            c.map(|clip|serde_json::json!({"clip_name":clip.animation.name,"duration_seconds":clip.animation.duration,"time_seconds":s.accepted.as_ref().map(|a|a.time).unwrap_or(0.),"playing":s.playing}))
        } else {
            None
        };
        serde_json::json!({"rig":s.family.key(),"catalog_revision":Self::revision(&s),"animation_id":c.map(|c|&c.animation.file),"entry_state":c.map(|_|if loaded{"loaded"}else{"unloaded"}),"playback":playback})
    }
    fn catalog(
        &self,
        p: &serde_json::Value,
    ) -> Result<serde_json::Value, mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode> {
        use mesh2motion_rust_fork_desktop_mcp::AuthoringErrorCode as E;
        let s = self.state.borrow();
        let rev = Self::revision(&s);
        if p.get("expected_catalog_revision")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(rev.as_str()))
        {
            return Err(E::StaleRevision);
        }
        let offset = p["offset"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(E::BadRequest)?;
        let limit = p["limit"]
            .as_u64()
            .filter(|v| (1..=100).contains(v))
            .ok_or(E::BadRequest)? as usize;
        let loaded = Self::accepted(&s);
        let rows=s.clips.iter().skip(offset).take(limit).map(|c|{
            let active=loaded&&s.current.as_ref()==Some(&c.id);
            serde_json::json!({"id":c.animation.file,"name":c.animation.name,"state":if active{"loaded"}else{"unloaded"},"duration_seconds":if active{Some(c.animation.duration)}else{None},"authored":s.authored_id(&c.id),"stored_id":s.authored_id(&c.id).then_some(c.id.as_str()),"protected":!s.authored_id(&c.id)})
        }).collect::<Vec<_>>();
        let next = offset.checked_add(limit).filter(|v| *v < s.clips.len());
        Ok(
            serde_json::json!({"rig":s.family.key(),"catalog_revision":rev,"total":s.clips.len(),"offset":offset,"next_offset":next,"entries":rows}),
        )
    }
    fn variation_catalog(&self, fingerprint: &str) -> serde_json::Value {
        let s = self.state.borrow();
        let e = s.assets.rig(s.family);
        serde_json::json!({"rig":s.family.key(),"selected_variation":s.variant,"reference_model":s.variant.is_none(),"fingerprint":fingerprint,"entries":e.model_variations.iter().map(|v|serde_json::json!({"id":v.name,"display_name":v.display_name,"license":v.license,"attribution":v.attribution})).collect::<Vec<_>>()})
    }
    pub fn dispatch(
        &self,
        req: &mesh2motion_rust_fork_desktop_mcp::AuthoringRequest,
        obs: crate::app_state::Observations,
    ) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        use mesh2motion_rust_fork_desktop_mcp::{
            AuthoringErrorCode as E, AuthoringOperation as Op,
        };
        let fail = |e, msg| D::Immediate(req.error_response(req.error(e, msg)));
        let current = obs.get("Explore");
        let fingerprint = current
            .as_ref()
            .and_then(|o| m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest).ok())
            .map(|r| r.fingerprint);
        if current.is_none() || !Self::accepted(&self.state.borrow()) {
            return fail(E::RigUnavailable, "No accepted native Explore frame");
        }
        match req.operation {
            Op::LibraryCatalog => D::Immediate(match self.catalog(&req.payload) {
                Ok(v) => req.success_response(v),
                Err(e) => {
                    req.error_response(req.error(e, "Invalid or stale native library catalog"))
                }
            }),
            Op::LibraryStatus => D::Immediate(req.success_response(self.status())),
            Op::ApplicationVariationCatalog => D::Immediate(
                req.success_response(self.variation_catalog(&fingerprint.unwrap_or_default())),
            ),
            Op::LibraryPlayback | Op::ApplicationSelectRig | Op::ApplicationSelectVariation => {
                if obs.interacting("Explore") {
                    return fail(
                        E::SessionConflict,
                        "Finish the current pointer action first",
                    );
                }
                let prior = self.prior();
                let result = {
                    let mut s = self.state.borrow_mut();
                    match req.operation {
                        Op::LibraryPlayback => {
                            if req.payload["expected_catalog_revision"].as_str()
                                != Some(Self::revision(&s).as_str())
                            {
                                return fail(
                                    E::StaleRevision,
                                    "Read current native library catalog",
                                );
                            }
                            let Some(id) = req.payload["animation_id"].as_str() else {
                                return fail(E::BadRequest, "Exact animation ID required");
                            };
                            let Some(action) = req.payload["action"].as_str() else {
                                return fail(E::BadRequest, "Playback action required");
                            };
                            if action == "select" {
                                let Some(clip) = s
                                    .clips
                                    .iter()
                                    .find(|c| c.animation.file == id)
                                    .map(|c| c.id.clone())
                                else {
                                    return fail(
                                        E::BadRequest,
                                        "Unknown exact library animation ID",
                                    );
                                };
                                s.select(clip);
                            } else {
                                if s.clip().is_none_or(|c| c.animation.file != id) {
                                    return fail(
                                        E::StaleRevision,
                                        "Read current library selection",
                                    );
                                }
                                if !Self::accepted(&s) {
                                    return fail(
                                        E::RigUnavailable,
                                        "Selected clip not yet accepted by renderer",
                                    );
                                }
                                match action {
                                    "play" => s.play(),
                                    "pause" => s.playing = false,
                                    "seek" => {
                                        let Some(time) = req.payload["time_seconds"]
                                            .as_f64()
                                            .filter(|v| v.is_finite() && *v >= 0.)
                                        else {
                                            return fail(E::BadRequest, "Invalid seek time");
                                        };
                                        s.time = (time as f32).clamp(0., s.duration());
                                    }
                                    "clear" => {
                                        s.current = None;
                                        s.time = 0.;
                                        s.playing = false;
                                    }
                                    _ => return fail(E::BadRequest, "Unsupported playback action"),
                                }
                                s.change();
                            }
                            Ok(())
                        }
                        Op::ApplicationSelectRig => {
                            if req.payload["expected_rig_fingerprint"].as_str()
                                != fingerprint.as_deref()
                            {
                                return fail(
                                    E::RigMismatch,
                                    "Read current exact live rig fingerprint",
                                );
                            }
                            let Some(f) = req.payload["rig"]
                                .as_str()
                                .and_then(SkeletonType::from_key)
                                .filter(|f| s.assets.catalog.by_skeleton_type(*f).is_some())
                            else {
                                return fail(E::BadRequest, "Unknown bundled skeleton");
                            };
                            s.set_rig(f)
                        }
                        Op::ApplicationSelectVariation => {
                            if req.payload["expected_rig_fingerprint"].as_str()
                                != fingerprint.as_deref()
                            {
                                return fail(
                                    E::RigMismatch,
                                    "Read current exact live rig fingerprint",
                                );
                            }
                            let Some(v) = req.payload["variation_id"].as_str().filter(|id| {
                                s.assets
                                    .rig(s.family)
                                    .model_variations
                                    .iter()
                                    .any(|v| &v.name == id)
                            }) else {
                                return fail(E::BadRequest, "Unknown exact variation ID");
                            };
                            s.variant = Some(v.into());
                            let theme = s.theme;
                            let r = s.rebuild_catalog(theme);
                            s.library_revision = s.library_revision.wrapping_add(1);
                            s.time = 0.;
                            s.change();
                            r
                        }
                        _ => unreachable!(),
                    }
                };
                if let Err(e) = result {
                    let generation = self.state.borrow().generation;
                    self.restore(&prior, generation);
                    return fail(E::Internal, &e);
                }
                let generation = self.state.borrow().generation;
                self.refresh();
                let a = self.clone();
                let r = req.clone();
                let obs = obs.clone();
                D::Deferred(Box::new(move |cancel| {
                    if cancel {
                        a.restore(&prior, generation);
                        return None;
                    }
                    let s = a.state.borrow();
                    if s.generation != generation {
                        return Some(r.error_response(r.error(
                            E::SessionConflict,
                            "Actual GUI selection changed before the frame was accepted",
                        )));
                    }
                    if let Some((g, e)) = &s.render_error {
                        if *g == generation {
                            let e = e.clone();
                            drop(s);
                            a.restore(&prior, generation);
                            return Some(r.error_response(r.error(E::RigUnavailable, &e)));
                        }
                    }
                    if s.accepted
                        .as_ref()
                        .is_none_or(|a| a.generation != generation)
                    {
                        return None;
                    }
                    drop(s);
                    match r.operation {
                        Op::LibraryPlayback => Some(r.success_response(a.status())),
                        _ => {
                            let o = obs.get("Explore")?;
                            let fp =
                                m2m_document::rig_identity_v1(&o.skeleton_type, &o.render.rest)
                                    .ok()?
                                    .fingerprint;
                            let mut response = if r.operation == Op::ApplicationSelectRig {
                                serde_json::json!({"rig":o.skeleton_type,"fingerprint":fp})
                            } else {
                                a.variation_catalog(&fp)
                            };
                            response["bone_count"] = serde_json::json!(o.render.rest.len());
                            Some(r.success_response(response))
                        }
                    }
                }))
            }
            _ => fail(E::UnknownOperation, "Native Explore operation not attached"),
        }
    }
}

/// The exact existing Rust Props catalog drives the two real native hand
/// pickers. A selection submits actual model geometry to the GPU worker; only
/// accepted source frames replace the previous prop selection.
fn build_props_panel(state: &Rc<RefCell<State>>, status: &gtk::Label) -> Result<gtk::Box, String> {
    use m2m_rig_catalog::props::{self, PropSide};
    let catalog = props::shipped_props_catalog().map_err(|e| e.to_string())?;
    let defs = Arc::new(catalog.definitions.clone());
    // An in-viewport panel avoids nested Wayland popup grabs. Unlike a
    // GtkDropDown inside GtkPopover, it needs no transient GDK seat.
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let button = gtk::Button::with_label("⚒ Props");
    button.set_halign(gtk::Align::End);
    button.add_css_class("props-button");
    button.set_tooltip_text(Some("Attach actual bundled props to either hand"));
    menu.append(&button);
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 6);
    panel.add_css_class("props-panel");
    panel.set_size_request(320, -1);
    panel.append(&label("Props · hand attachments", "panel-header"));
    let left = label("Left hand: None", "status-text");
    let right = label("Right hand: None", "status-text");
    for (side, current) in [(PropSide::Left, &left), (PropSide::Right, &right)] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        current.set_hexpand(true);
        current.set_halign(gtk::Align::Start);
        current.set_wrap(true);
        row.append(current);
        let clear = gtk::Button::with_label("Remove");
        let a = state.clone();
        let st = status.clone();
        clear.connect_clicked(move |_| {
            if let Err(e) = a.borrow_mut().select_prop(side, None) {
                st.set_text(&e);
            }
        });
        row.append(&clear);
        panel.append(&row);
    }
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search props"));
    panel.append(&search);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    let mut rows = vec![];
    for d in defs.iter() {
        let row = gtk::ListBoxRow::new();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let preview = gtk::Picture::new();
        preview.set_size_request(48, 48);
        preview.set_can_shrink(true);
        let texture = state
            .borrow()
            .assets
            .path(&d.preview_path)
            .ok()
            .and_then(|p| gdk::Texture::from_file(&gtk::gio::File::for_path(p)).ok());
        preview.set_paintable(texture.as_ref());
        content.append(&preview);
        let name = label(
            &format!("{} · {}", d.category, d.display_name),
            "status-text",
        );
        name.set_wrap(true);
        name.set_hexpand(true);
        name.set_halign(gtk::Align::Start);
        content.append(&name);
        for (side, title) in [(PropSide::Left, "L"), (PropSide::Right, "R")] {
            let choose = gtk::Button::with_label(title);
            choose.set_tooltip_text(Some(if side == PropSide::Left {
                "Attach to left hand"
            } else {
                "Attach to right hand"
            }));
            let a = state.clone();
            let st = status.clone();
            let id = d.id.clone();
            choose.connect_clicked(move |_| {
                if let Err(e) = a.borrow_mut().select_prop(side, Some(&id)) {
                    st.set_text(&e);
                }
            });
            content.append(&choose);
        }
        row.set_child(Some(&content));
        list.append(&row);
        rows.push((
            row,
            format!("{} {}", d.category, d.display_name).to_lowercase(),
        ));
    }
    search.connect_search_changed(move |w| {
        let query = w.text().to_lowercase();
        for (row, key) in &rows {
            row.set_visible(key.contains(&query));
        }
    });
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(220);
    scroll.set_max_content_height(320);
    scroll.set_propagate_natural_height(true);
    scroll.set_child(Some(&list));
    panel.append(&scroll);
    panel.set_visible(false);
    menu.append(&panel);
    let p = panel.clone();
    button.connect_clicked(move |_| p.set_visible(!p.is_visible()));
    let weak = menu.downgrade();
    let root = state.clone();
    let prior = RefCell::new([String::new(), String::new()]);
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let Some(menu) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let s = root.borrow();
        let supported = props::is_supported_skeleton(s.family);
        if menu.is_visible() != supported {
            menu.set_visible(supported);
            if !supported {
                panel.set_visible(false);
            }
        }
        let values = [PropSide::Left, PropSide::Right].map(|side| {
            s.props
                .iter()
                .find(|p| p.side == side)
                .map_or_else(|| "None".to_owned(), |p| p.definition.display_name.clone())
        });
        if *prior.borrow() != values {
            left.set_text(&format!("Left hand: {}", values[0]));
            right.set_text(&format!("Right hand: {}", values[1]));
            prior.replace(values);
        }
        glib::ControlFlow::Continue
    });
    menu.set_visible(props::is_supported_skeleton(state.borrow().family));
    Ok(menu)
}

#[cfg(test)]
mod model_rail_tests {
    use super::*;
    #[test]
    #[ignore = "requires isolated GTK Wayland display"]
    fn same_rig_selection_preserves_widget_focus_and_scroll_position() {
        gtk::init().unwrap();
        let assets = Arc::new(
            Assets::open(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../native-assets"),
            )
            .unwrap(),
        );
        let state = Rc::new(RefCell::new(
            State::new(
                assets,
                crate::settings::shared(),
                crate::settings::shared_workspace(),
            )
            .unwrap(),
        ));
        let status = gtk::Label::new(None);
        let flow = gtk::FlowBox::new();
        flow.set_selection_mode(gtk::SelectionMode::None);
        flow.set_homogeneous(true);
        flow.set_min_children_per_line(2);
        flow.set_max_children_per_line(2);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&flow));
        let win = gtk::Window::new();
        win.set_default_size(360, 270);
        win.set_child(Some(&scroller));
        model_grid(&flow, &state, &status);
        win.present();
        let wait = || {
            let context = glib::MainContext::default();
            for _ in 0..15 {
                while context.pending() {
                    context.iteration(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait();
        let adj = scroller.vadjustment();
        assert!(adj.upper() - adj.page_size() > 100.);
        adj.set_value(adj.upper() - adj.page_size());
        wait();
        let count = state
            .borrow()
            .assets
            .rig(SkeletonType::Human)
            .model_variations
            .len();
        let last = flow.child_at_index((count - 1) as i32).unwrap();
        let tile = last.child().unwrap().downcast::<gtk::Button>().unwrap();
        tile.grab_focus();
        wait();
        let before = adj.value();
        assert!(before > 100.);
        tile.emit_clicked();
        wait();
        let retained = flow.child_at_index((count - 1) as i32).unwrap();
        assert_eq!(last, retained, "selection destroyed a live flow child");
        assert!(tile.has_css_class("model-selected"));
        {
            let app = state.borrow();
            assert_eq!(
                app.variant.as_deref(),
                Some(
                    app.assets.rig(SkeletonType::Human).model_variations[count - 1]
                        .name
                        .as_str()
                )
            );
        }
        assert!(
            (adj.value() - before).abs() < 0.5,
            "scroll moved from {before} to {}",
            adj.value()
        );
        assert!(tile.has_focus(), "selected tile lost keyboard focus");
        win.close();
    }
}
