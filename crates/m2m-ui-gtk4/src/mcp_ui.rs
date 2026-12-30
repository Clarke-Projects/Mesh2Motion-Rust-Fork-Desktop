//! Live GTK integrations drawer. The native session owns its actual publisher,
//! local IPC host and managed HTTP sidecar. Status never contains a token.
use crate::{
    app_state::Publisher,
    mcp::{NativeDispatch, NativeEndpoint},
};
use gtk::{glib, prelude::*};
use mesh2motion_rust_fork_desktop_mcp::{
    lifecycle::{probe_process, stdio_probe, ManagedHttp},
    AuthoringRequest, MCP_TOOL_NAMES,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::mpsc::sync_channel,
    time::{Duration, Instant},
};

fn sidecar() -> Option<PathBuf> {
    let candidate = std::env::var_os("M2M_MCP_SIDECAR_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe().ok().and_then(|p| {
                p.parent()
                    .map(|p| p.join("mesh2motion-rust-fork-desktop-mcp"))
            })
        })?;
    candidate
        .is_absolute()
        .then_some(candidate)
        .filter(|p| p.is_file())
}
type Command = Rc<dyn Fn(&AuthoringRequest) -> NativeDispatch>;
type Page = Rc<dyn Fn() -> String>;
type Snapshot = Rc<
    dyn Fn(
        &mesh2motion_rust_fork_desktop_mcp::PoseObservationRequest,
    ) -> Result<
        crate::author::AuthorDraft,
        mesh2motion_rust_fork_desktop_mcp::PoseObservationError,
    >,
>;
enum ResultMessage {
    Test(Result<(), String>),
    HttpStarted(Result<ManagedHttp, String>),
    HttpStopped,
}
pub fn build(
    publisher: Publisher,
    page: Page,
    dispatch: Command,
    capture: Snapshot,
    reclaim_author: Rc<dyn Fn()>,
    disconnected: Rc<dyn Fn(&AuthoringRequest)>,
) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 7);
    let status = gtk::Label::new(Some("Disabled · local IPC and HTTP stopped"));
    status.set_wrap(true);
    status.set_xalign(0.);
    status.add_css_class("status-text");
    root.append(&status);
    let capability=gtk::Label::new(Some("Native preview: actual scene/status/rig/animation snapshots and skeleton catalog, navigation, Explore library playback and rig/variation selection, exact Explore camera and overlay controls, and private agent pose observations. Other operations explicitly refuse until wired."));
    capability.set_wrap(true);
    capability.set_xalign(0.);
    capability.add_css_class("status-text");
    root.append(&capability);
    let diag = gtk::Label::new(None);
    diag.set_xalign(0.);
    diag.set_wrap(true);
    diag.add_css_class("status-text");
    root.append(&diag);
    let ipc = Rc::new(RefCell::new(None::<NativeEndpoint>));
    let http = Rc::new(RefCell::new(None::<ManagedHttp>));
    let busy = Rc::new(Cell::new(false));
    let (tx, rx) = sync_channel::<ResultMessage>(4);
    let rx = Rc::new(rx);
    let publisher = Rc::new(RefCell::new(publisher));
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let enable = gtk::Button::with_label("Enable");
    let disable = gtk::Button::with_label("Disable");
    let test = gtk::Button::with_label("Test connection");
    let copy = gtk::Button::with_label("Copy config");
    for b in [&enable, &disable, &test, &copy] {
        actions.append(b);
    }
    root.append(&actions);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let l = gtk::Label::new(Some("Local HTTP MCP · port"));
    l.set_hexpand(true);
    l.set_xalign(0.);
    let port = gtk::SpinButton::with_range(1024., 65535., 1.);
    port.set_value(8766.);
    row.append(&l);
    row.append(&port);
    root.append(&row);
    let http_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let start = gtk::Button::with_label("Start HTTP");
    let stop = gtk::Button::with_label("Stop HTTP");
    let http_test = gtk::Button::with_label("Test HTTP");
    let http_copy = gtk::Button::with_label("Copy HTTP config");
    for b in [&start, &stop, &http_test, &http_copy] {
        http_row.append(b);
    }
    // Narrow panel: put copy on its own row rather than overflowing.
    http_row.remove(&http_copy);
    root.append(&http_row);
    root.append(&http_copy);
    let help=gtk::Label::new(Some("Loopback only. Copied HTTP configuration contains a temporary bearer token. Stop HTTP or disable MCP to revoke it."));
    help.set_wrap(true);
    help.set_xalign(0.);
    help.add_css_class("status-text");
    root.append(&help);
    let inventory = gtk::Expander::new(Some(&format!(
        "Tool inventory ({} protocol tools)",
        MCP_TOOL_NAMES.len()
    )));
    let list = gtk::Label::new(Some(&MCP_TOOL_NAMES.join("\n")));
    list.set_xalign(0.);
    list.set_selectable(true);
    list.set_wrap(true);
    list.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    let sw = gtk::ScrolledWindow::new();
    sw.set_max_content_height(180);
    sw.set_propagate_natural_height(true);
    sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sw.set_child(Some(&list));
    inventory.set_child(Some(&sw));
    root.append(&inventory);
    let a = ipc.clone();
    let p = publisher.clone();
    let current = page.clone();
    let st = status.clone();
    enable.connect_clicked(move |_| {
        if a.borrow().is_some() {
            return;
        }
        let result = p
            .borrow_mut()
            .snapshot(&current(), true)
            .and_then(NativeEndpoint::start);
        match result {
            Ok(host) => {
                *a.borrow_mut() = Some(host);
                st.set_text("Enabled · native local publisher");
            }
            Err(_) => st.set_text(
                "Unable to enable local host. Check the existing app and runtime directory.",
            ),
        }
    });
    let a = ipc.clone();
    let h = http.clone();
    let st = status.clone();
    let b = busy.clone();
    let send = tx.clone();
    disable.connect_clicked(move |_| {
        if b.get() {
            return;
        }
        let process = h.borrow_mut().take();
        let host = a.borrow_mut().take().and_then(NativeEndpoint::shutdown);
        reclaim_author();
        b.set(true);
        let send = send.clone();
        std::thread::spawn(move || {
            drop(process);
            drop(host);
            let _ = send.send(ResultMessage::HttpStopped);
        });
        st.set_text("Stopping local integration…");
    });
    let a = ipc.clone();
    let send = tx.clone();
    let b = busy.clone();
    let st = status.clone();
    test.connect_clicked(move |_| {
        if b.get() {
            return;
        }
        let (Some(binary), Some(endpoint)) = (
            sidecar(),
            a.borrow().as_ref().map(|v| v.endpoint().to_owned()),
        ) else {
            st.set_text("No enabled host or packaged MCP sidecar");
            return;
        };
        let Some(endpoint) = endpoint.to_str().map(str::to_owned) else {
            st.set_text("Invalid local socket");
            return;
        };
        b.set(true);
        let send = send.clone();
        std::thread::spawn(move || {
            let _ = send.send(ResultMessage::Test(stdio_probe(&binary, &endpoint)));
        });
    });
    let a = ipc.clone();
    let st = status.clone();
    copy.connect_clicked(move|w|{
        let (Some(binary),Some(endpoint))=(sidecar(),a.borrow().as_ref().map(|v|v.endpoint().to_owned()))else {st.set_text("No active sidecar/socket configuration");return;};
        if let (Some(binary),Some(endpoint))=(binary.to_str(),endpoint.to_str()){
            let config=serde_json::json!({"mcpServers":{"mesh2motion-rust-fork-desktop":{"command":binary,"env":{"M2M_MCP_IPC_ENDPOINT":endpoint}}}});
            if let Ok(text)=serde_json::to_string_pretty(&config){w.clipboard().set_text(&text);st.set_text("Actual local MCP configuration copied");}
        }
    });
    let a = ipc.clone();
    let b = busy.clone();
    let send = tx.clone();
    let st = status.clone();
    let p = port.clone();
    start.connect_clicked(move |_| {
        if b.get() {
            return;
        }
        let (Some(binary), Some(endpoint)) = (
            sidecar(),
            a.borrow().as_ref().map(|v| v.endpoint().to_owned()),
        ) else {
            st.set_text("Enable IPC and install built MCP sidecar first");
            return;
        };
        let Some(endpoint) = endpoint.to_str().map(str::to_owned) else {
            return;
        };
        b.set(true);
        let send = send.clone();
        let port = p.value_as_int() as u16;
        std::thread::spawn(move || {
            let _ = send.send(ResultMessage::HttpStarted(ManagedHttp::start(
                &binary, &endpoint, port,
            )));
        });
    });
    let h = http.clone();
    let b = busy.clone();
    let send = tx.clone();
    stop.connect_clicked(move |_| {
        if b.get() {
            return;
        }
        let process = h.borrow_mut().take();
        b.set(true);
        let send = send.clone();
        std::thread::spawn(move || {
            drop(process);
            let _ = send.send(ResultMessage::HttpStopped);
        });
    });
    let h = http.clone();
    let b = busy.clone();
    let send = tx.clone();
    http_test.connect_clicked(move |_| {
        if b.get() {
            return;
        }
        let Some((port, token)) = h.borrow().as_ref().map(|p| (p.port, p.token.clone())) else {
            return;
        };
        let Some(binary) = sidecar() else {
            return;
        };
        b.set(true);
        let send = send.clone();
        std::thread::spawn(move || {
            let _ = send.send(ResultMessage::Test(probe_process(&binary, port, &token)));
        });
    });
    let h = http.clone();
    let st = status.clone();
    http_copy.connect_clicked(move |w| {
        if let Some(p) = h.borrow().as_ref() {
            if let Ok(text) = serde_json::to_string_pretty(&p.config()) {
                w.clipboard().set_text(&text);
                st.set_text("Temporary loopback HTTP configuration copied");
            }
        }
    });
    let weak = root.downgrade();
    let last = Cell::new(Instant::now() - Duration::from_secs(1));
    let st = status.clone();
    let autostart = Cell::new(std::env::var_os("M2M_MCP_ENABLE").is_some_and(|s| s == "1"));
    glib::timeout_add_local(Duration::from_millis(32), move || {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        while let Ok(result) = rx.try_recv() {
            busy.set(false);
            match result {
                ResultMessage::Test(Ok(())) => st.set_text("Connection test passed"),
                ResultMessage::Test(Err(e)) => {
                    st.set_text(&format!("Connection test refused: {e}"))
                }
                ResultMessage::HttpStarted(Ok(process)) => {
                    st.set_text(&format!("HTTP listening on {}", process.endpoint()));
                    *http.borrow_mut() = Some(process);
                }
                ResultMessage::HttpStarted(Err(e)) => {
                    st.set_text(&format!("HTTP start refused: {e}"))
                }
                ResultMessage::HttpStopped => st.set_text(if ipc.borrow().is_some() {
                    "HTTP stopped · IPC enabled"
                } else {
                    "Disabled · local IPC and HTTP stopped"
                }),
            }
        }
        if autostart.get() && !busy.get() && ipc.borrow().is_none() {
            let ready = publisher
                .borrow_mut()
                .snapshot(&page(), true)
                .is_ok_and(|s| {
                    s.application.phase == mesh2motion_rust_fork_desktop_mcp::AppPhase::Ready
                });
            if ready {
                autostart.set(false);
                enable.emit_clicked();
            }
        }
        let enabled = ipc.borrow().is_some();
        let idle = !busy.get();
        let http_enabled = http.borrow_mut().as_mut().is_some_and(ManagedHttp::alive);
        if enabled {
            // Drain on the application context; no socket thread mutates GTK.
            if let Some(host) = ipc.borrow().as_ref() {
                host.drain_with_disconnect(
                    |request| dispatch(request),
                    |request| disconnected(request),
                );
                host.drain_observation(|request| capture(request));
                if last.get().elapsed() >= Duration::from_millis(250) {
                    last.set(Instant::now());
                    match publisher
                        .borrow_mut()
                        .snapshot(&page(), true)
                        .and_then(|s| host.publish(s))
                    {
                        Ok(()) => {}
                        Err(_) => st.set_text("Publisher rejected current snapshot"),
                    }
                    let d = host.diagnostics();
                    diag.set_text(&format!(
                        "Publisher · {} accepted / {} rejected · sequence {}",
                        d.publish_accepted,
                        d.publish_rejected,
                        d.last_accepted_sequence.unwrap_or(0)
                    ));
                }
            }
        } else {
            diag.set_text("Publisher inactive");
        }
        enable.set_sensitive(!enabled && idle);
        disable.set_sensitive(enabled && idle);
        test.set_sensitive(enabled && idle && sidecar().is_some());
        copy.set_sensitive(enabled && sidecar().is_some());
        start.set_sensitive(enabled && idle && !http_enabled && sidecar().is_some());
        stop.set_sensitive(http_enabled && idle);
        http_test.set_sensitive(http_enabled && idle);
        http_copy.set_sensitive(http_enabled);
        glib::ControlFlow::Continue
    });
    root
}
