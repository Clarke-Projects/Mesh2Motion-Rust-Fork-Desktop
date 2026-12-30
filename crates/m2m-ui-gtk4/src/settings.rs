//! Single native scene settings authority shared by every real GTK tab.
//! Widget callbacks mutate this owner and the viewport workers observe the
//! same fields. MCP must later use these same setters, never a parallel store.
use gtk::{gdk, prelude::*};
use m2m_rig_catalog::PreviewTheme;
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Theme {
    Industrial,
    Dark,
    Light,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneSettings {
    pub theme: Theme,
    pub light_multiplier: f32,
    pub turntable: f32,
    pub opacity: f32,
    pub grid: bool,
    pub solid_background: bool,
}
impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            theme: Theme::Industrial,
            light_multiplier: 1.,
            turntable: 0.,
            opacity: 0.4,
            grid: true,
            solid_background: true,
        }
    }
}
impl SceneSettings {
    pub fn light(self) -> f32 {
        self.light_multiplier
            * match self.theme {
                Theme::Light => 14.,
                _ => 10.,
            }
    }
    pub fn preview_theme(self) -> PreviewTheme {
        match self.theme {
            Theme::Light => PreviewTheme::Light,
            _ => PreviewTheme::Dark,
        }
    }
    pub fn floor(self) -> [u32; 2] {
        match self.theme {
            Theme::Industrial => [0x191d29, 0x353c4b],
            Theme::Dark => [0x4e4e7a, 0x111155],
            Theme::Light => [0xecf0f1, 0xcccccc],
        }
    }
    pub fn angular_speed(self) -> f32 {
        self.turntable * std::f32::consts::TAU / 60.
    }
}
/// Explore presentation preferences share the native settings repository
/// lifecycle; scene/render settings stay Copy and unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspacePreferences {
    pub left_width: Option<i32>,
    pub right_width: Option<i32>,
    pub left_collapsed: bool,
    pub right_collapsed: bool,
    pub favorites: BTreeSet<(m2m_rig_catalog::SkeletonType, String)>,
}
impl WorkspacePreferences {
    pub const MAX_FAVORITES: usize = 10_000;
    pub fn valid_favorite(key: &(m2m_rig_catalog::SkeletonType, String)) -> bool {
        !matches!(
            key.0,
            m2m_rig_catalog::SkeletonType::Error | m2m_rig_catalog::SkeletonType::None
        ) && !key.1.is_empty()
            && key.1.len() <= 256
            && !key.1.chars().any(char::is_control)
    }
    pub fn toggle_favorite(&mut self, key: (m2m_rig_catalog::SkeletonType, String)) -> bool {
        if self.favorites.remove(&key) {
            return false;
        }
        if self.favorites.len() < Self::MAX_FAVORITES && Self::valid_favorite(&key) {
            self.favorites.insert(key);
            true
        } else {
            false
        }
    }
}
pub type SharedWorkspace = Rc<RefCell<WorkspacePreferences>>;
pub fn shared_workspace() -> SharedWorkspace {
    Rc::new(RefCell::new(WorkspacePreferences::default()))
}
pub type SharedSettings = Rc<RefCell<SceneSettings>>;
pub fn shared() -> SharedSettings {
    Rc::new(RefCell::new(SceneSettings::default()))
}
fn label(s: &str, c: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(s));
    l.add_css_class(c);
    l.set_xalign(0.);
    l
}
fn palette(theme: Theme) -> String {
    let css = include_str!("theme.css");
    let fields = match theme {
        Theme::Industrial => return css.to_owned(),
        Theme::Dark => [
            ("#151722", "#2b4353"),
            ("#11141F", "#1c3445"),
            ("#191D29", "#2b4353"),
            ("#232838", "#426074"),
            ("#2D3342", "#4f6074"),
            ("#353C4B", "#7a97aa"),
            ("#444D76", "#517297"),
            ("#F6A34C", "#4e84e1"),
            ("#E3E9F3", "#ffffff"),
            ("#929BAB", "#dae2e6"),
            ("#76BC95", "#76bc95"),
        ],
        Theme::Light => [
            ("#151722", "#d5dde9"),
            ("#11141F", "#d9e5ee"),
            ("#191D29", "#d5dde9"),
            ("#232838", "#c5dff0"),
            ("#2D3342", "#b9d2d6"),
            ("#353C4B", "#a7c7e9"),
            ("#444D76", "#a9c1e0"),
            ("#F6A34C", "#73b6e2"),
            ("#E3E9F3", "#203544"),
            ("#929BAB", "#40566b"),
            ("#76BC95", "#227446"),
        ],
    };
    let mut result = css.to_owned();
    for (from, to) in fields {
        result = result.replace(from, to);
    }
    result
}
pub fn apply_theme(provider: &gtk::CssProvider, theme: Theme) {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(theme != Theme::Light);
    }
    provider.load_from_data(&palette(theme));
}
pub fn build(
    state: SharedSettings,
    provider: gtk::CssProvider,
    window: &gtk::ApplicationWindow,
    mcp_panel: gtk::Box,
    persistence_status: gtk::Label,
) -> gtk::Box {
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
    panel.add_css_class("settings-panel");
    panel.set_margin_top(12);
    panel.set_margin_end(12);
    panel.set_margin_start(12);
    panel.set_margin_bottom(12);
    panel.append(&label("Appearance / Scene", "panel-header"));
    let theme = gtk::DropDown::from_strings(&["Industrial Workshop", "Dark", "Light"]);
    theme.set_selected(match state.borrow().theme {
        Theme::Industrial => 0,
        Theme::Dark => 1,
        Theme::Light => 2,
    });
    panel.append(&theme);
    let a = state.clone();
    let p = provider.clone();
    theme.connect_selected_notify(move |w| {
        let theme = match w.selected() {
            1 => Theme::Dark,
            2 => Theme::Light,
            _ => Theme::Industrial,
        };
        a.borrow_mut().theme = theme;
        apply_theme(&p, theme);
    });
    for (name, min, max, step, value, kind) in [
        (
            "Light intensity",
            0.1,
            2.,
            0.01,
            state.borrow().light_multiplier as f64,
            0,
        ),
        ("Turntable", 0., 8., 0.1, state.borrow().turntable as f64, 1),
        (
            "Bone opacity",
            0.1,
            0.7,
            0.01,
            state.borrow().opacity as f64,
            2,
        ),
    ] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = label(name, "settings-label");
        title.set_hexpand(true);
        let spin = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
        spin.set_value(value);
        spin.set_draw_value(true);
        spin.set_hexpand(true);
        row.append(&title);
        row.append(&spin);
        let a = state.clone();
        spin.connect_value_changed(move |v| {
            let mut s = a.borrow_mut();
            match kind {
                0 => s.light_multiplier = v.value() as f32,
                1 => s.turntable = v.value() as f32,
                _ => s.opacity = v.value() as f32,
            }
        });
        let weak = spin.downgrade();
        let authority = state.clone();
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(spin) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            let v = *authority.borrow();
            let value = f64::from(match kind {
                0 => v.light_multiplier,
                1 => v.turntable,
                _ => v.opacity,
            });
            if (spin.value() - value).abs() > 1e-6 {
                spin.set_value(value);
            }
            gtk::glib::ControlFlow::Continue
        });
        panel.append(&row);
    }
    let grid = gtk::CheckButton::with_label("Show floor grid");
    grid.set_active(state.borrow().grid);
    let a = state.clone();
    grid.connect_toggled(move |b| a.borrow_mut().grid = b.is_active());
    panel.append(&grid);
    // Keep settings and viewport toolbar synchronized from the same authority.
    let weak = grid.downgrade();
    let a = state.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let Some(grid) = weak.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        let enabled = a.borrow().grid;
        if grid.is_active() != enabled {
            grid.set_active(enabled);
        }
        gtk::glib::ControlFlow::Continue
    });
    let solid = gtk::CheckButton::with_label("Solid background");
    solid.set_active(state.borrow().solid_background);
    let a = state.clone();
    let win = window.clone();
    solid.connect_toggled(move |b| {
        a.borrow_mut().solid_background = b.is_active();
        if b.is_active() {
            win.add_css_class("solid-background")
        } else {
            win.remove_css_class("solid-background")
        }
    });
    panel.append(&solid);
    panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    panel.append(&label("Integrations / MCP", "panel-header"));
    panel.append(&mcp_panel);
    panel.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let about = gtk::Button::with_label("About Mesh2Motion");
    let win = window.clone();
    about.connect_clicked(move |_| show_about(&win));
    panel.append(&about);
    let learn = gtk::LinkButton::with_label("https://mesh2motion.org", "Learn");
    panel.append(&learn);
    let contributors = gtk::Button::with_label("Contributors / Model licenses");
    let win = window.clone();
    contributors.connect_clicked(move |_| show_contributors(&win));
    panel.append(&contributors);
    panel.append(&persistence_status);
    panel
}
/// Native product version, synchronized with the root VERSION release authority.
pub fn product_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn build_revision() -> &'static str {
    option_env!("M2M_UI_REVISION").unwrap_or("development (revision unavailable)")
}

/// Use the actual approved full-size logo (same bytes as app-icon.png).
/// The toolbar keeps its existing compact M2M badge.
pub fn branding_logo(size: i32) -> gtk::Image {
    let image = gtk::Image::new();
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    if loader
        .write(include_bytes!("../../../app-icon.png"))
        .is_ok()
        && loader.close().is_ok()
    {
        if let Some(pixbuf) = loader.pixbuf() {
            if let Some(scaled) =
                pixbuf.scale_simple(size, size, gtk::gdk_pixbuf::InterpType::Bilinear)
            {
                image.set_paintable(Some(&gdk::Texture::for_pixbuf(&scaled)));
            }
        }
    }
    image.set_tooltip_text(Some("Mesh2Motion Rust Fork Desktop illustrated logo"));
    image
}

fn show_about(window: &gtk::ApplicationWindow) {
    // Match installed WorkshopShell's large-logo About surface and links,
    // with actual native build identity and the existing catalog attribution.
    let dlg = gtk::Window::builder()
        .title("About Mesh2Motion")
        .transient_for(window)
        .modal(true)
        .default_width(440)
        .resizable(false)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.add_css_class("workshop-about");
    content.append(&branding_logo(210));
    let title = gtk::Label::new(Some("Mesh2Motion"));
    title.add_css_class("workshop-about-title");
    content.append(&title);
    let subtitle = gtk::Label::new(Some(
        "Rust Fork Desktop · 3D character rigging and animation tools",
    ));
    subtitle.set_wrap(true);
    subtitle.set_justify(gtk::Justification::Center);
    subtitle.add_css_class("workshop-brand-caption");
    content.append(&subtitle);
    let build = gtk::Label::new(Some(&format!(
        "Version {} · git:{}",
        product_version(),
        build_revision()
    )));
    build.add_css_class("workshop-build");
    build.set_wrap(true);
    build.set_selectable(true);
    content.append(&build);
    let license = gtk::Label::new(Some(
        "Upstream software: MIT · Bundled model licenses vary by asset.",
    ));
    license.set_wrap(true);
    license.add_css_class("workshop-brand-caption");
    content.append(&license);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_halign(gtk::Align::Center);
    let project = gtk::LinkButton::with_label("https://mesh2motion.org", "Upstream project");
    actions.append(&project);
    let licenses = gtk::Button::with_label("Licenses / contributors");
    let parent = window.clone();
    let close_about = dlg.downgrade();
    licenses.connect_clicked(move |_| {
        if let Some(dialog) = close_about.upgrade() {
            dialog.close();
        }
        show_contributors(&parent);
    });
    actions.append(&licenses);
    let close = gtk::Button::with_label("Close");
    close.add_css_class("suggested-action");
    let close_about = dlg.downgrade();
    close.connect_clicked(move |_| {
        if let Some(dialog) = close_about.upgrade() {
            dialog.close();
        }
    });
    actions.append(&close);
    content.append(&actions);
    dlg.set_child(Some(&content));
    if let Some(app) = window.application() {
        dlg.set_application(Some(&app));
    }
    dlg.present();
}

fn show_contributors(window: &gtk::ApplicationWindow) {
    let dlg = gtk::Window::builder()
        .title("Contributors / Model licenses")
        .transient_for(window)
        .modal(true)
        .default_width(560)
        .default_height(540)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&label("Upstream software license", "panel-header"));
    let software_license = label(
        include_str!("../../../native-assets/licenses/LICENSE-MIT.MD"),
        "status-text",
    );
    software_license.set_wrap(true);
    software_license.set_selectable(true);
    content.append(&software_license);
    content.append(&label("Bundled model attribution", "panel-header"));
    match m2m_rig_catalog::bundled_native_catalog() {
        Ok(catalog) => {
            for rig in catalog.entries {
                for v in rig.model_variations {
                    let row = label(
                        &format!(
                            "{} · {} · {}\n{}",
                            rig.rig_display_name, v.display_name, v.license, v.attribution
                        ),
                        "status-text",
                    );
                    row.set_wrap(true);
                    row.set_selectable(true);
                    content.append(&row);
                }
            }
        }
        Err(e) => {
            let l = label(&format!("Catalog unavailable: {e:?}"), "status-error");
            l.set_wrap(true);
            content.append(&l);
        }
    }
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_child(Some(&content));
    dlg.set_child(Some(&scroll));
    // Application ownership keeps the top-level alive without leaking on close.
    if let Some(app) = window.application() {
        dlg.set_application(Some(&app));
    }
    dlg.present();
}
