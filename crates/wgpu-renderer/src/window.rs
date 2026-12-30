//! Dedicated native viewport window for platforms where presenting into the
//! webview surface is unsafe (observed on Wayland: GTK/wgpu fight over the
//! same `wl_surface`). Uses winit's pure Wayland backend — no GTK — and runs
//! in its own process so it owns a distinct main context.

use std::sync::Arc;
use std::time::{Duration, Instant};

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::gltf::SkinnedRig;
use crate::surface::{validate_surface_size, SurfaceRenderer};
use crate::RendererError;

#[cfg(target_os = "linux")]
use winit::platform::wayland::EventLoopBuilderExtWayland;

/// winit's `Window` is not Clone; an Arc-backed handle keeps it alive for the
/// surface lifetime and delegates the raw-window-handle traits safely.
#[derive(Clone)]
struct SharedWindow(Arc<Window>);

impl HasWindowHandle for SharedWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.0.window_handle()
    }
}

impl HasDisplayHandle for SharedWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}

/// Closed user-event set for the dedicated viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportCommand {
    Stop,
}

struct ViewportApp {
    width: u32,
    height: u32,
    fps: u32,
    rig: Option<SkinnedRig>,
    renderer: Option<SurfaceRenderer<SharedWindow>>,
}

impl ApplicationHandler<ViewportCommand> for ViewportApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }
        let window = match event_loop.create_window(
            Window::default_attributes()
                .with_title("Mesh2Motion — native wgpu viewport")
                .with_inner_size(PhysicalSize::new(self.width, self.height)),
        ) {
            Ok(window) => window,
            Err(error) => {
                eprintln!("M2M_VIEWPORT window_error={error}");
                return;
            }
        };
        let mut renderer = match SurfaceRenderer::new(
            SharedWindow(Arc::new(window)),
            self.width,
            self.height,
            self.fps,
        ) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("M2M_VIEWPORT surface_error={error}");
                return;
            }
        };
        if let Some(rig) = self.rig.take() {
            if let Err(error) = renderer.load_rig(rig) {
                eprintln!("M2M_VIEWPORT rig_error={error}");
            } else {
                eprintln!("M2M_VIEWPORT rig_loaded");
            }
        }
        self.renderer = Some(renderer);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    if let Err(error) = renderer.resize(size.width, size.height) {
                        eprintln!("M2M_VIEWPORT resize_error={error}");
                    }
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: ViewportCommand) {
        match event {
            ViewportCommand::Stop => event_loop.exit(),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(renderer) = self.renderer.as_mut() {
            if let Err(error) = renderer.render_frame() {
                eprintln!("M2M_VIEWPORT frame_error={error}");
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(16),
        ));
    }
}

/// Run a dedicated native window with its own wgpu surface.
pub fn run_native_viewport(width: u32, height: u32, fps: u32) -> Result<(), RendererError> {
    validate_surface_size(width, height)?;
    let model = crate::resolve_rig_model("human")?;
    let rig = SkinnedRig::load(&model, None)?;
    eprintln!(
        "M2M_VIEWPORT rig_source={} joints={}",
        model.display(),
        rig.joint_count()
    );

    let mut builder = EventLoop::<ViewportCommand>::with_user_event();
    #[cfg(target_os = "linux")]
    builder.with_any_thread(true);
    let event_loop = builder
        .build()
        .map_err(|error| RendererError::Surface(format!("event loop: {error}")))?;
    let mut app = ViewportApp {
        width,
        height,
        fps,
        rig: Some(rig),
        renderer: None,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|error| RendererError::Surface(format!("run: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_size_shares_surface_bounds() {
        assert!(validate_surface_size(0, 600).is_err());
        assert_eq!(validate_surface_size(800, 600), Ok(()));
    }
}
