//! Native wgpu surface rendering, generic over any Tauri/tao window handle.
//!
//! The window type only needs raw-window-handle 0.6 traits; Tauri's
//! `WebviewWindow` already implements them, so this crate never needs unsafe
//! code or GTK/GDK FFI. All unsafe handle construction stays inside Tauri/tao.

use std::time::Instant;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use serde::Serialize;

use crate::adapter::BackendKind;
use crate::clock::{FrameClock, RenderLoopGuard};
use crate::config::RendererConfig;
use crate::device::{block_on, create_pipeline};
use crate::gltf::SkinnedRig;
use crate::math::Mat4;
use crate::skinned::SkinnedMesh;
use crate::RendererError;

/// Validate a surface size with the same bounds as an offscreen frame.
pub fn validate_surface_size(width: u32, height: u32) -> Result<(), RendererError> {
    RendererConfig {
        width,
        height,
        max_frames: 1,
    }
    .validate()
}

/// Snapshot-safe description of an attached native surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SurfaceStatus {
    pub attached: bool,
    pub width: u32,
    pub height: u32,
    pub backend: BackendKind,
    pub format: String,
    pub presenting: bool,
    pub consecutive_failures: usize,
}

/// Object-safe view used by the Tauri managed state.
pub trait NativeSurface: Send + Sync {
    fn render_frame(&mut self) -> Result<(), RendererError>;
    fn resize(&mut self, width: u32, height: u32) -> Result<(), RendererError>;
    fn status(&self) -> SurfaceStatus;
}

/// Owns a wgpu surface bound to a live native window.
pub struct SurfaceRenderer<W> {
    _window: W,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::Texture,
    clock: FrameClock,
    guard: RenderLoopGuard,
    backend: BackendKind,
    rig: Option<SkinnedRig>,
    skinned: Option<SkinnedMesh>,
    view_proj: Option<Mat4>,
    started: Instant,
}

impl<W> SurfaceRenderer<W>
where
    W: HasWindowHandle + HasDisplayHandle + Clone + Send + Sync + 'static,
{
    /// Create a surface on the supplied window and configure a pipeline.
    pub fn new(window: W, width: u32, height: u32, fps: u32) -> Result<Self, RendererError> {
        validate_surface_size(width, height)?;
        let clock = FrameClock::new(fps)?;
        let guard = RenderLoopGuard::new(3)?;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::default());
        // `create_surface` takes the window by value and keeps it alive for
        // the surface's lifetime; WebviewWindow clones are cheap handles.
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| RendererError::Surface(format!("create: {error}")))?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .ok_or(RendererError::NoAdapter)?;
        let backend = BackendKind::from_wgpu(adapter.get_info().backend);
        let (device, queue) = block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("mesh2motion-native-surface"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|error| RendererError::Device(format!("{error:?}")))?;

        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| {
                RendererError::Surface("no compatible surface configuration".to_owned())
            })?;
        config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        surface.configure(&device, &config);
        let pipeline = create_pipeline(
            &device,
            config.format,
            "mesh2motion-surface-pipeline",
            true,
            1,
        )?;
        let depth = create_depth_texture(&device, config.width, config.height);

        Ok(Self {
            _window: window,
            surface,
            device,
            queue,
            pipeline,
            config,
            depth,
            clock,
            guard,
            backend,
            rig: None,
            skinned: None,
            view_proj: None,
            started: Instant::now(),
        })
    }

    /// Rebuild the swap chain and depth target after a resize or lost surface.
    pub fn reconfigure(&mut self) {
        self.surface.configure(&self.device, &self.config);
        self.depth = create_depth_texture(&self.device, self.config.width, self.config.height);
        self.clock.reset();
    }

    /// Replace the proof triangle with a real skinned rig.
    pub fn load_rig(&mut self, rig: SkinnedRig) -> Result<(), RendererError> {
        if !rig.material_parts.is_empty() {
            return Err(RendererError::InvalidScene("standalone surface does not yet support multiple material draws; use the offscreen desktop viewport".into()));
        }
        let skinned = SkinnedMesh::new(&self.device, &self.queue, self.config.format, &rig, 1)?;
        self.rig = Some(rig);
        self.skinned = Some(skinned);
        Ok(())
    }

    pub fn rig_loaded(&self) -> bool {
        self.skinned.is_some()
    }

    /// Accept a view-projection matrix from an external camera controller.
    pub fn set_view_proj(&mut self, columns: [f32; 16]) {
        self.view_proj = Some(Mat4::from_array(columns));
    }

    fn default_view_proj(&self) -> Mat4 {
        let aspect = (self.config.width as f32 / self.config.height as f32).max(0.01);
        let projection = Mat4::perspective(std::f32::consts::FRAC_PI_4, aspect, 0.05, 100.0)
            .unwrap_or_else(Mat4::identity);
        let view = Mat4::look_at([0.0, 1.4, 3.2], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0])
            .unwrap_or_else(Mat4::identity);
        projection.multiply(view)
    }

    /// Present one triangle frame at most `fps` times per second.
    pub fn render_frame(&mut self) -> Result<(), RendererError> {
        if self.guard.is_stopped() {
            return Err(RendererError::Surface(
                "render loop stopped after repeated failures".to_owned(),
            ));
        }
        if !self.clock.should_render(Instant::now()) {
            return Ok(());
        }
        if self.config.width == 0 || self.config.height == 0 {
            return Ok(());
        }

        match self.surface.get_current_texture() {
            Ok(texture) => {
                let view = texture
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("mesh2motion-surface-encoder"),
                        });
                let rig_frame = match (self.rig.as_ref(), self.skinned.as_ref()) {
                    (Some(rig), Some(skinned)) => {
                        let matrices = rig.skin_matrices(self.started.elapsed().as_secs_f32());
                        Some((rig, skinned, matrices))
                    }
                    _ => None,
                };
                let light_view_proj = rig_frame
                    .as_ref()
                    .map(|(rig, _, matrices)| SkinnedMesh::shadow_view_proj(rig, matrices))
                    .transpose()?;
                if let (Some((_, skinned, matrices)), Some(light_view_proj)) =
                    (rig_frame.as_ref(), light_view_proj)
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("mesh2motion-surface-shadow-pass"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: skinned.shadow_view(),
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    skinned.draw_shadow(&self.queue, &mut pass, light_view_proj, matrices)?;
                }
                let depth_view = self
                    .depth
                    .create_view(&wgpu::TextureViewDescriptor::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("mesh2motion-surface-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color {
                                    r: 0.02,
                                    g: 0.03,
                                    b: 0.05,
                                    a: 1.0,
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    if let (Some((_, skinned, matrices)), Some(light_view_proj)) =
                        (rig_frame.as_ref(), light_view_proj)
                    {
                        let view_proj = self.view_proj.unwrap_or_else(|| self.default_view_proj());
                        skinned.draw(
                            &self.queue,
                            &mut pass,
                            view_proj,
                            light_view_proj,
                            matrices,
                        )?;
                    } else {
                        pass.set_pipeline(&self.pipeline);
                        pass.draw(0..3, 0..1);
                    }
                }
                self.queue.submit(Some(encoder.finish()));
                texture.present();
                self.guard.note_success();
                Ok(())
            }
            Err(wgpu::SurfaceError::Outdated) | Err(wgpu::SurfaceError::Lost) => {
                self.reconfigure();
                self.guard.note_success();
                Ok(())
            }
            Err(error) => {
                self.guard.note_failure();
                Err(RendererError::Surface(format!("present failed: {error}")))
            }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), RendererError> {
        validate_surface_size(width, height)?;
        if self.config.width == width && self.config.height == height {
            return Ok(());
        }
        self.config.width = width;
        self.config.height = height;
        self.reconfigure();
        Ok(())
    }

    pub fn status(&self) -> SurfaceStatus {
        SurfaceStatus {
            attached: true,
            width: self.config.width,
            height: self.config.height,
            backend: self.backend,
            format: format!("{:?}", self.config.format),
            presenting: !self.guard.is_stopped(),
            consecutive_failures: self.guard.failure_count(),
        }
    }
}

impl<W> NativeSurface for SurfaceRenderer<W>
where
    W: HasWindowHandle + HasDisplayHandle + Clone + Send + Sync + 'static,
{
    fn render_frame(&mut self) -> Result<(), RendererError> {
        SurfaceRenderer::render_frame(self)
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<(), RendererError> {
        SurfaceRenderer::resize(self, width, height)
    }

    fn status(&self) -> SurfaceStatus {
        SurfaceRenderer::status(self)
    }
}

fn create_depth_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mesh2motion-surface-depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24Plus,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_size_uses_the_same_bounds() {
        assert!(validate_surface_size(0, 512).is_err());
        assert!(validate_surface_size(512, 4097).is_err());
        assert_eq!(validate_surface_size(512, 512), Ok(()));
    }

    #[test]
    fn status_serialises_as_a_stable_snapshot() {
        let status = SurfaceStatus {
            attached: true,
            width: 800,
            height: 600,
            backend: BackendKind::Vulkan,
            format: "Bgra8Unorm".to_owned(),
            presenting: true,
            consecutive_failures: 0,
        };
        let value = serde_json::to_value(&status).unwrap();
        for field in [
            "attached",
            "width",
            "height",
            "backend",
            "format",
            "presenting",
            "consecutive_failures",
        ] {
            assert!(value.get(field).is_some(), "missing {field}");
        }
        assert_eq!(value["backend"], "vulkan");
    }
}
