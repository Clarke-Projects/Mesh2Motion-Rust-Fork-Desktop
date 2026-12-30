use gtk::{gdk, prelude::*};
use m2m_ui_gtk4::{
    catalog::{discover_root, Assets},
    explore::ExploreView,
};
use std::{rc::Rc, sync::Arc};
fn build(app: &gtk::Application, starting: &Rc<std::cell::Cell<bool>>) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    if starting.replace(true) {
        return;
    }
    // Returning from activate without a window would otherwise drop the
    // GApplication use count before the async startup future is polled.
    let hold = app.hold();
    let app = app.clone();
    let starting = starting.clone();
    gtk::glib::MainContext::default().spawn_local(async move {
        build_workshop(&app).await;
        starting.set(false);
        drop(hold);
    });
}

type Startup = (gtk::Box, gtk::Label, gtk::ProgressBar);

async fn startup_stage(splash: &Option<Startup>, completed: u32, text: &str) {
    if let Some((_, label, progress)) = splash {
        label.set_text(text);
        // Five actual completed stages; never animate an invented percentage.
        progress.set_fraction(f64::from(completed) / 5.);
        // Yield GTK a frame to show the real status before synchronous work.
        gtk::glib::timeout_future(std::time::Duration::from_millis(32)).await;
    }
}

fn projection_mode(matrix: [f32; 16]) -> &'static str {
    // Renderer Mat4 is column-major. An orthographic P*V has homogeneous
    // last row [0,0,0,1]; perspective P*V has a nonzero spatial last row.
    // Label only the accepted viewport matrix, not requested widget state.
    if !matrix.iter().all(|v| v.is_finite()) {
        return "Projection unavailable";
    }
    if [matrix[3], matrix[7], matrix[11], matrix[15]] == [0., 0., 0., 1.] {
        "Orthographic"
    } else if [matrix[3], matrix[7], matrix[11]].iter().any(|v| *v != 0.) {
        "Perspective"
    } else {
        "Projection unavailable"
    }
}

async fn build_workshop(app: &gtk::Application) {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }
    let shared = m2m_ui_gtk4::settings::shared();
    let workspace = m2m_ui_gtk4::settings::shared_workspace();
    let mut persistence_close: Option<Box<dyn FnOnce()>> = None;
    let persistence_status = gtk::Label::new(None);
    persistence_status.set_wrap(true);
    persistence_status.set_xalign(0.);
    persistence_status.add_css_class("status-text");
    let config = gtk::glib::user_config_dir();
    match std::fs::create_dir_all(&config)
        .map_err(|e| e.to_string())
        .and_then(|_| config.canonicalize().map_err(|e| e.to_string()))
        .and_then(|p| {
            m2m_ui_gtk4::persistence::SettingsStore::open(&p.join("mesh2motion-rust-fork-native"))
        }) {
        Ok(store) => {
            *shared.borrow_mut() = store.current();
            *workspace.borrow_mut() = store.workspace().clone();
            persistence_status.set_text("Native settings are saved locally.");
            let store = Rc::new(std::cell::RefCell::new(Some(store)));
            let state = shared.clone();
            let preferences = workspace.clone();
            let label = persistence_status.downgrade();
            let repo = store.clone();
            let last = std::cell::RefCell::new((*state.borrow(), preferences.borrow().clone()));
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(700), move || {
                let Some(label) = label.upgrade() else {
                    return gtk::glib::ControlFlow::Break;
                };
                let next = (*state.borrow(), preferences.borrow().clone());
                if last.replace(next.clone()) != next {
                    return gtk::glib::ControlFlow::Continue;
                }
                let mut slot = repo.borrow_mut();
                if let Some(s) = slot.as_mut() {
                    match s.save_all(next.0, next.1) {
                        Ok(true) => label.set_text("Native settings saved locally."),
                        Ok(false) => {}
                        Err(e) => {
                            label.set_text(&format!("Settings not saved: {e}"));
                            eprintln!("Native settings not saved: {e}");
                            *slot = None;
                        }
                    }
                }
                gtk::glib::ControlFlow::Continue
            });
            // Flush last actual GUI/MCP setting once before normal close.
            let state = shared.clone();
            let preferences = workspace.clone();
            let label = persistence_status.clone();
            let save = move || {
                if let Some(s) = store.borrow_mut().as_mut() {
                    if let Err(e) = s.save_all(*state.borrow(), preferences.borrow().clone()) {
                        label.set_text(&format!("Settings not saved: {e}"));
                        eprintln!("Native settings not saved: {e}");
                    }
                }
            };
            persistence_close = Some(Box::new(save));
        }
        Err(e) => {
            persistence_status.set_text(&format!("Settings persistence unavailable: {e}"));
            eprintln!("Native settings persistence unavailable: {e}");
        }
    }
    let provider = gtk::CssProvider::new();
    m2m_ui_gtk4::settings::apply_theme(&provider, shared.borrow().theme);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Mesh2Motion (Rust Fork Desktop)")
        .default_width(1440)
        .default_height(900)
        .build();
    if let Some(save) = persistence_close {
        let save = std::cell::RefCell::new(Some(save));
        win.connect_close_request(move |_| {
            if let Some(save) = save.borrow_mut().take() {
                save();
            }
            gtk::glib::Propagation::Proceed
        });
    }
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // Keep the workspace mapped below the splash; the existing viewport
    // only starts real rendering once its picture is mapped and sized.
    let startup_overlay = gtk::Overlay::new();
    startup_overlay.set_child(Some(&root));
    let splash = if shared.borrow().theme == m2m_ui_gtk4::settings::Theme::Industrial {
        let surface = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.add_css_class("workshop-splash");
        surface.set_hexpand(true);
        surface.set_vexpand(true);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
        card.set_valign(gtk::Align::Center);
        card.set_vexpand(true);
        card.set_halign(gtk::Align::Center);
        card.append(&m2m_ui_gtk4::settings::branding_logo(280));
        let title = gtk::Label::new(Some("Mesh2Motion"));
        title.add_css_class("workshop-splash-title");
        card.append(&title);
        let caption = gtk::Label::new(Some("Rust Fork Desktop · Industrial Workshop"));
        caption.add_css_class("workshop-brand-caption");
        card.append(&caption);
        let progress = gtk::ProgressBar::new();
        progress.set_size_request(420, -1);
        progress.add_css_class("workshop-startup-progress");
        card.append(&progress);
        let label = gtk::Label::new(Some("Loading bundled rig catalog…"));
        label.add_css_class("workshop-brand-caption");
        card.append(&label);
        surface.append(&card);
        startup_overlay.add_overlay(&surface);
        Some((surface, label, progress))
    } else {
        None
    };
    win.set_child(Some(&startup_overlay));
    win.present();
    startup_stage(&splash, 0, "Loading bundled rig catalog…").await;
    if !win.is_visible() {
        return;
    }
    let status = gtk::Label::new(Some("Loading actual native viewport…"));
    status.add_css_class("status-ready");
    status.set_xalign(0.);
    status.set_hexpand(true);
    let assets = match discover_root().and_then(|path| Assets::open(&path)) {
        Ok(a) => Arc::new(a),
        Err(e) => {
            let l = gtk::Label::new(Some(&e));
            l.set_wrap(true);
            root.append(&l);
            if let Some((surface, _, _)) = &splash {
                startup_overlay.remove_overlay(surface);
            }
            return;
        }
    };
    startup_stage(&splash, 1, "Preparing Explore viewport…").await;
    if !win.is_visible() {
        return;
    }
    let observations = m2m_ui_gtk4::app_state::Observations::default();
    let explore = match ExploreView::build(
        assets.clone(),
        status.clone(),
        shared.clone(),
        workspace.clone(),
        observations.clone(),
    ) {
        Ok(v) => v,
        Err(e) => {
            root.append(&gtk::Label::new(Some(&e)));
            if let Some((surface, _, _)) = &splash {
                startup_overlay.remove_overlay(surface);
            }
            return;
        }
    };
    startup_stage(&splash, 2, "Opening animation library and Remix…").await;
    if !win.is_visible() {
        return;
    }
    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    stack.add_named(&explore.root, Some("Explore"));
    let remix = match m2m_ui_gtk4::remix_ui::build(
        assets.clone(),
        status.clone(),
        shared.clone(),
        observations.clone(),
    ) {
        Ok(page) => {
            stack.add_named(&page.root, Some("Remix"));
            Some(page.authority)
        }
        Err(error) => {
            let l = gtk::Label::new(Some(&error));
            l.set_wrap(true);
            stack.add_named(&l, Some("Remix"));
            None
        }
    };
    // Separate native profile, no touching the legacy WebKit owner library.
    let library_root = gtk::glib::user_data_dir().join("mesh2motion-rust-fork-native");
    let library = match std::fs::create_dir_all(&library_root)
        .map_err(|e| e.to_string())
        .and_then(|_| library_root.canonicalize().map_err(|e| e.to_string()))
        .and_then(|p| m2m_ui_gtk4::author_library::AuthorLibrary::open(&p.join("authored")))
    {
        Ok(store) => {
            if let Err(e) = store
                .list()
                .and_then(|rows| explore.authority.refresh_authored(&rows))
            {
                status.set_text(&format!("Saved clip inventory unavailable: {e}"));
            }
            Some(Rc::new(store))
        }
        Err(e) => {
            status.set_text(&format!("Native saved clips unavailable: {e}"));
            None
        }
    };

    startup_stage(&splash, 3, "Preparing authoring, rigging and retargeting…").await;
    if !win.is_visible() {
        return;
    }
    let author = match m2m_ui_gtk4::author_view::build(
        assets.clone(),
        status.clone(),
        shared.clone(),
        observations.clone(),
        library,
        explore.authority.clone(),
    ) {
        Ok(page) => {
            stack.add_named(&page.root, Some("New Animation"));
            Some(page.authority)
        }
        Err(error) => {
            let l = gtk::Label::new(Some(&error));
            l.set_wrap(true);
            stack.add_named(&l, Some("New Animation"));
            None
        }
    };
    let rigging = match m2m_ui_gtk4::rigging_view::build(
        assets.clone(),
        status.clone(),
        shared.clone(),
        observations.clone(),
    ) {
        Ok(page) => {
            stack.add_named(&page.root, Some("Use Your Model"));
            Some(page.authority)
        }
        Err(error) => {
            let l = gtk::Label::new(Some(&error));
            l.set_wrap(true);
            stack.add_named(&l, Some("Use Your Model"));
            None
        }
    };
    let retarget = match m2m_ui_gtk4::retarget_view::build(
        assets.clone(),
        status.clone(),
        shared.clone(),
        observations.clone(),
    ) {
        Ok(page) => {
            stack.add_named(&page.root, Some("Use Your Rigged Model"));
            Some(page.authority)
        }
        Err(error) => {
            let l = gtk::Label::new(Some(&error));
            l.set_wrap(true);
            stack.add_named(&l, Some("Use Your Rigged Model"));
            None
        }
    };
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    nav.add_css_class("navbar");
    let badge = gtk::Label::new(Some("M2M"));
    badge.add_css_class("logo-badge");
    nav.append(&badge);
    let word = gtk::Label::new(Some("Mesh2Motion"));
    word.add_css_class("wordmark");
    nav.append(&word);
    let tabs = Rc::new(std::cell::RefCell::new(Vec::<gtk::Button>::new()));
    for (i, name) in [
        "Explore",
        "Use Your Model",
        "Use Your Rigged Model",
        "Remix",
        "New Animation",
    ]
    .into_iter()
    .enumerate()
    {
        let b = gtk::Button::with_label(name);
        b.add_css_class("tab-button");
        if i == 0 {
            b.add_css_class("tab-active");
        }
        tabs.borrow_mut().push(b.clone());
        let all = tabs.clone();
        let stack = stack.clone();
        let chosen = b.clone();
        b.connect_clicked(move |_| {
            stack.set_visible_child_name(name);
            for b in all.borrow().iter() {
                b.remove_css_class("tab-active");
            }
            chosen.add_css_class("tab-active");
        });
        nav.append(&b);
    }
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    nav.append(&spacer);
    let gear = gtk::ToggleButton::with_label("⚙");
    gear.add_css_class("gear");
    nav.append(&gear);
    let settings = gtk::ScrolledWindow::new();
    settings.add_css_class("panel");
    settings.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    settings.set_size_request(432, -1);
    settings.set_halign(gtk::Align::End);
    settings.set_valign(gtk::Align::Fill);
    settings.set_margin_end(8);
    settings.set_margin_top(8);
    settings.set_margin_bottom(8);
    let controller = Rc::new(m2m_ui_gtk4::mcp_controller::Controller {
        stack: stack.clone(),
        tabs: tabs.clone(),
        observations: observations.clone(),
        settings: shared.clone(),
        explore: explore.authority.clone(),
        author,
        remix,
        retarget,
        rigging,
        artifacts: Rc::new(std::cell::RefCell::new(Default::default())),
    });
    let publisher = m2m_ui_gtk4::app_state::Publisher::new(assets.clone(), observations.clone());
    let p = controller.clone();
    let obs_controller = controller.clone();
    let stop_controller = controller.clone();
    let disconnect_controller = controller.clone();
    let mcp_panel = m2m_ui_gtk4::mcp_ui::build(
        publisher,
        Rc::new(move || p.page()),
        Rc::new(move |req| controller.dispatch_native(req)),
        Rc::new(move |req| obs_controller.capture_snapshot(req)),
        Rc::new(move || {
            if let Some(author) = &stop_controller.author {
                author.reclaim_for_host_stop();
            }
        }),
        Rc::new(move |req| disconnect_controller.disconnected(req)),
    );
    settings.set_child(Some(&m2m_ui_gtk4::settings::build(
        shared.clone(),
        provider,
        &win,
        mcp_panel,
        persistence_status,
    )));
    if shared.borrow().solid_background {
        win.add_css_class("solid-background");
    }
    settings.set_visible(false);
    let overlay = gtk::Overlay::new();
    overlay.set_vexpand(true);
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&settings);
    gear.connect_toggled(move |b| settings.set_visible(b.is_active()));
    root.append(&nav);
    root.append(&overlay);
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.add_css_class("statusbar");
    bar.append(&status);
    let rev = m2m_ui_gtk4::settings::build_revision();
    let source = gtk::Label::new(Some(&format!(
        "Native GTK4 · awaiting viewport · git:{rev}"
    )));
    source.add_css_class("status-text");
    bar.append(&source);
    root.append(&bar);
    // Existing accepted frame authority drives the footer. Render duration
    // is not display FPS, so do not claim a fabricated frame rate.
    let obs = observations.clone();
    let stack_ref = stack.downgrade();
    let source_ref = source.downgrade();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let (Some(stack), Some(label)) = (stack_ref.upgrade(), source_ref.upgrade()) else {
            return gtk::glib::ControlFlow::Break;
        };
        let page = stack.visible_child_name().unwrap_or_default();
        let text = if let Some(o) = obs.get(page.as_str()) {
            let frame = o.render;
            format!(
                "Native GTK4 · wgpu {} · {} · {:.1} ms/render · git:{rev}",
                frame.backend.as_str(),
                projection_mode(frame.view_projection),
                frame.render_ms
            )
        } else {
            format!("Native GTK4 · awaiting viewport · git:{rev}")
        };
        if label.text().as_str() != text {
            label.set_text(&text);
        }
        gtk::glib::ControlFlow::Continue
    });
    startup_stage(&splash, 4, "Waiting for first accepted viewport frame…").await;
    if let Some((surface, _, progress)) = splash {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while win.is_visible()
            && observations.get("Explore").is_none()
            && std::time::Instant::now() < deadline
        {
            gtk::glib::timeout_future(std::time::Duration::from_millis(32)).await;
        }
        if win.is_visible() {
            if observations.get("Explore").is_some() {
                progress.set_fraction(1.);
            } else if status.text().as_str() == "Loading actual native viewport…" {
                status.set_text("No accepted viewport frame yet");
            }
            // Leave any actual renderer error unchanged in the workspace.
            startup_overlay.remove_overlay(&surface);
        }
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        println!(
            "Mesh2Motion (Rust Fork Desktop) {}",
            m2m_ui_gtk4::settings::product_version()
        );
        return;
    }
    let app = gtk::Application::builder()
        .application_id("io.github.clarke_projects.mesh2motion_rust_fork_desktop")
        .build();
    let starting = Rc::new(std::cell::Cell::new(false));
    app.connect_activate(move |app| build(app, &starting));
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh2motion_rust_fork_desktop_wgpu_renderer::Mat4;

    #[test]
    fn footer_reports_accepted_camera_projection() {
        let view = Mat4::look_at([3., 2., 4.], [0., 1., 0.], [0., 1., 0.]).unwrap();
        let ortho = Mat4::orthographic(-1., 1., -1., 1., 0.1, 100.).unwrap();
        let perspective = Mat4::perspective(0.7, 1.6, 0.1, 100.).unwrap();
        assert_eq!(
            projection_mode(ortho.multiply(view).to_array()),
            "Orthographic"
        );
        assert_eq!(
            projection_mode(perspective.multiply(view).to_array()),
            "Perspective"
        );
        assert_eq!(projection_mode([f32::NAN; 16]), "Projection unavailable");
    }
}
