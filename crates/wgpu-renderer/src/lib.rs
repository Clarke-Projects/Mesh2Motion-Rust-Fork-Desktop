//! Native wgpu renderer for Mesh2Motion (M2M-034, increment 1).
//!
//! The crate is default-off in the Tauri app and deliberately forbids unsafe
//! code: no raw-window-handle unsafety lives here yet. It owns a bounded
//! offscreen target, exposes adapter descriptions and produces real RGBA8
//! frames. Attaching a wgpu surface to the Tauri/Wayland window is increment 2.

#![forbid(unsafe_code)]

mod adapter;
mod assets;
mod clock;
mod config;
mod cloth_preview;
mod device;
mod floor_grid;
mod gizmo_overlay;
mod gltf;
mod math;
mod morph_gpu;
mod nonordinary_dq_gpu;
mod nonordinary_scene;
mod nonordinary_skin_gpu;
mod scene;
#[cfg(feature = "scene-diagnostic")]
mod scene_diagnostic;
mod skeleton;
mod skinned;
mod surface;
#[cfg(feature = "native-window")]
mod window;

pub use adapter::{AdapterSummary, BackendKind};
pub use assets::resolve_rig_model;
pub use clock::{FrameClock, RenderLoopGuard};
pub use config::{
    FrameInfo, RendererConfig, DEFAULT_LIGHT_STRENGTH, MAX_LIGHT_STRENGTH, MIN_LIGHT_STRENGTH,
};
pub use device::{probe_adapters, Frame, OffscreenRenderer};
pub use cloth_preview::ClothSurfaceInput;
pub use floor_grid::{
    FloorGridSettings, DARK_FLOOR_RGB, DARK_GRID_RGB, FLOOR_OPACITY, FLOOR_SIZE, FLOOR_Y,
    GRID_DIVISIONS, LIGHT_FLOOR_RGB, LIGHT_GRID_RGB,
};
pub use gizmo_overlay::{
    GizmoPrimitive, GizmoSpan, GizmoVertex, MAX_GIZMO_SPANS, MAX_GIZMO_VERTICES,
};
pub use gltf::{
    decode_interactive_texture, decode_material_image, Animation, ChannelTrack, Interpolation,
    Material, MaterialPart, MaterialSampler, MaterialTexture, NodeTrack, OpaqueLayer, PbrMaterial,
    PhongMaterial, SkinnedRig, TextureFilter, TextureWrap, Vertex, DESKTOP_IMAGE_PIXEL_LIMIT,
};
pub use math::Mat4;
pub use morph_gpu::AnimatedMorphRig;
pub use nonordinary_scene::NonordinarySurface;
pub use scene::{validate_mesh, MAX_BONES, MAX_INDICES, MAX_VERTICES};
pub use skeleton::{
    validate_skeleton_segments, validate_skeleton_styles, SkeletonSegment, SkeletonStyle,
    MAX_SKELETON_SEGMENTS,
};
pub use skinned::SkinnedMesh;
pub use surface::{validate_surface_size, NativeSurface, SurfaceRenderer, SurfaceStatus};
#[cfg(feature = "native-window")]
pub use window::{run_native_viewport, ViewportCommand};

use std::fmt::{Display, Formatter};

/// Closed, log-safe error set for the native renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RendererError {
    InvalidConfig(String),
    InvalidScene(String),
    NoAdapter,
    Device(String),
    Render(String),
    Surface(String),
}

impl Display for RendererError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(formatter, "INVALID_CONFIG: {message}"),
            Self::InvalidScene(message) => write!(formatter, "INVALID_SCENE: {message}"),
            Self::NoAdapter => formatter.write_str("NO_ADAPTER"),
            Self::Device(message) => write!(formatter, "DEVICE: {message}"),
            Self::Render(message) => write!(formatter, "RENDER: {message}"),
            Self::Surface(message) => write!(formatter, "SURFACE: {message}"),
        }
    }
}

impl std::error::Error for RendererError {}

/// Owns renderer configuration and, once initialised, the GPU resources.
/// Construction never touches a device, so it is safe on headless hosts.
pub struct NativeRenderer {
    config: RendererConfig,
    light_strength: f32,
    shadow_strength: f32,
    floor_grid_settings: FloorGridSettings,
    skeleton_segments: Vec<SkeletonSegment>,
    skeleton_styles: Vec<SkeletonStyle>,
    skeleton_visible: bool,
    gizmo_data: std::sync::Arc<gizmo_overlay::GizmoOverlayData>,
    wireframe: bool,
    offscreen: Option<OffscreenRenderer>,
}

impl NativeRenderer {
    pub fn new(config: RendererConfig) -> Result<Self, RendererError> {
        config.validate()?;
        Ok(Self {
            config,
            light_strength: DEFAULT_LIGHT_STRENGTH,
            shadow_strength: 1.0,
            floor_grid_settings: FloorGridSettings::default(),
            skeleton_segments: Vec::new(),
            skeleton_styles: Vec::new(),
            skeleton_visible: false,
            gizmo_data: std::sync::Arc::default(),
            wireframe: false,
            offscreen: None,
        })
    }

    pub fn config(&self) -> &RendererConfig {
        &self.config
    }

    pub fn light_strength(&self) -> f32 {
        self.light_strength
    }

    pub fn shadow_strength(&self) -> f32 {
        self.shadow_strength
    }

    /// Set effective main directional-light intensity (0.1..=28.0).
    pub fn set_light_strength(&mut self, light_strength: f32) -> Result<(), RendererError> {
        if !light_strength.is_finite()
            || !(MIN_LIGHT_STRENGTH..=MAX_LIGHT_STRENGTH).contains(&light_strength)
        {
            return Err(RendererError::InvalidConfig(format!(
                "light strength {light_strength} outside {MIN_LIGHT_STRENGTH}..={MAX_LIGHT_STRENGTH}"
            )));
        }
        self.light_strength = light_strength;
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_light_strength(light_strength);
        }
        Ok(())
    }

    /// Set directional shadow contribution (0 disables it, 1 uses full visibility).
    pub fn set_shadow_strength(&mut self, shadow_strength: f32) -> Result<(), RendererError> {
        if !shadow_strength.is_finite() || !(0.0..=1.0).contains(&shadow_strength) {
            return Err(RendererError::InvalidConfig(format!(
                "shadow strength {shadow_strength} outside 0.0..=1.0"
            )));
        }
        self.shadow_strength = shadow_strength;
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_shadow_strength(shadow_strength);
        }
        Ok(())
    }

    pub fn set_floor_grid(&mut self, settings: FloorGridSettings) -> Result<(), RendererError> {
        settings.validate()?;
        self.floor_grid_settings = settings;
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_floor_grid(settings)?;
        }
        Ok(())
    }

    /// Replace bounded world-space bone endpoints (six floats per bone).
    pub fn set_skeleton_segments(&mut self, flat_segments: &[f32]) -> Result<(), RendererError> {
        self.set_skeleton_styled(flat_segments, &[])
    }

    pub fn set_skeleton_styled(
        &mut self,
        flat_segments: &[f32],
        flat_styles: &[f32],
    ) -> Result<(), RendererError> {
        let segments = validate_skeleton_segments(flat_segments)?;
        let styles = validate_skeleton_styles(flat_styles, segments.len())?;
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_skeleton_segments(&segments, &styles)?;
        }
        self.skeleton_segments = segments;
        self.skeleton_styles = styles;
        Ok(())
    }

    pub fn set_skeleton_visible(&mut self, visible: bool) {
        self.skeleton_visible = visible;
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_skeleton_visible(visible);
        }
    }

    /// Replace the renderer-only authoring overlay atomically. Input is
    /// straight linear RGBA, and caller-sorted spans are drawn in this exact
    /// order after the skeleton. Passing two empty slices clears the overlay;
    /// no GPU allocation occurs until a nonempty packet is accepted.
    pub fn set_gizmo_overlay(
        &mut self,
        vertices: &[GizmoVertex],
        spans: &[GizmoSpan],
    ) -> Result<(), RendererError> {
        let data = std::sync::Arc::new(gizmo_overlay::GizmoOverlayData::prepare(vertices, spans)?);
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_gizmo_overlay(data.clone())?;
        }
        self.gizmo_data = data;
        Ok(())
    }

    pub fn set_wireframe(&mut self, wireframe: bool) {
        self.wireframe = wireframe;
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_wireframe(wireframe);
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.offscreen.is_some()
    }

    pub fn backend(&self) -> Option<BackendKind> {
        self.offscreen.as_ref().map(|renderer| renderer.backend())
    }

    /// Lazily create the device and offscreen pipeline.
    pub fn ensure_initialized(&mut self) -> Result<&mut OffscreenRenderer, RendererError> {
        if self.offscreen.is_none() {
            let mut offscreen = OffscreenRenderer::new(self.config)?;
            offscreen.set_light_strength(self.light_strength);
            offscreen.set_shadow_strength(self.shadow_strength);
            offscreen.set_floor_grid(self.floor_grid_settings)?;
            offscreen.set_skeleton_segments(&self.skeleton_segments, &self.skeleton_styles)?;
            offscreen.set_skeleton_visible(self.skeleton_visible);
            offscreen.set_gizmo_overlay(self.gizmo_data.clone())?;
            offscreen.set_wireframe(self.wireframe);
            self.offscreen = Some(offscreen);
        }
        Ok(self
            .offscreen
            .as_mut()
            .expect("offscreen renderer just initialised"))
    }

    /// Load a rig mesh into the GPU renderer (initialises it if needed).
    pub fn load_rig(&mut self, rig: SkinnedRig) -> Result<(), RendererError> {
        self.ensure_initialized()?.load_rig(rig)
    }
    pub fn load_animated_morph_rig(&mut self, rig: AnimatedMorphRig) -> Result<(), RendererError> {
        self.ensure_initialized()?.load_animated_morph_rig(rig)
    }
    pub fn set_morph_time(&mut self, time: f64) -> Result<(), RendererError> {
        self.offscreen
            .as_mut()
            .ok_or_else(|| RendererError::InvalidScene("No animated morph source".into()))?
            .set_morph_time(time)
    }

    /// Explicit source-owned nonordinary FBX route; source and pose generation
    /// remain immutable for each accepted viewport frame.
    pub fn load_nonordinary_scene(
        &mut self,
        source: m2m_scene::ValidatedScene,
        surfaces: Vec<NonordinarySurface>,
        generation: u64,
        pose: Vec<m2m_scene::Affine64>,
    ) -> Result<(), RendererError> {
        self.ensure_initialized()?
            .load_nonordinary_scene(source, surfaces, generation, pose)
    }
    pub fn set_nonordinary_pose(
        &mut self,
        expected: u64,
        generation: u64,
        pose: Vec<m2m_scene::Affine64>,
    ) -> Result<(), RendererError> {
        self.offscreen
            .as_mut()
            .ok_or_else(|| {
                RendererError::InvalidScene("FBX_NONORDINARY_GPU: renderer not loaded".into())
            })?
            .set_nonordinary_pose(expected, generation, pose)
    }
    pub fn nonordinary_generation(&self) -> Option<u64> {
        self.offscreen
            .as_ref()
            .and_then(OffscreenRenderer::nonordinary_generation)
    }
    pub fn capture_nonordinary_frame(&mut self, generation: u64) -> Result<Frame, RendererError> {
        if self.nonordinary_generation() != Some(generation) {
            return Err(RendererError::InvalidScene(
                "FBX_NONORDINARY_GPU: stale capture generation".into(),
            ));
        }
        self.capture_frame()
    }
    pub fn nonordinary_bounds(&self) -> Option<[[f32; 3]; 2]> {
        self.offscreen
            .as_ref()
            .and_then(OffscreenRenderer::nonordinary_bounds)
    }

    /// Private diagnostic capability, never selected by the normal app.
    #[cfg(feature = "scene-diagnostic")]
    pub fn load_scene_diagnostic(
        &mut self,
        prepared: m2m_scene_render_plan::legacy_preview::PreparedSceneDiagnostic,
        pose: m2m_scene_render_plan::legacy_preview::PreparedPose,
    ) -> Result<(), RendererError> {
        self.ensure_initialized()?
            .load_scene_diagnostic(prepared, pose)
    }

    #[cfg(feature = "scene-diagnostic")]
    pub fn set_scene_diagnostic_pose(
        &mut self,
        pose: m2m_scene_render_plan::legacy_preview::PreparedPose,
    ) -> Result<(), RendererError> {
        self.ensure_initialized()?.set_scene_diagnostic_pose(pose)
    }

    pub fn rig_loaded(&self) -> bool {
        self.offscreen
            .as_ref()
            .is_some_and(OffscreenRenderer::rig_loaded)
    }

    pub fn set_camera_position(&mut self, position: [f32; 3]) -> Result<(), RendererError> {
        if position.iter().any(|v| !v.is_finite()) {
            return Err(RendererError::InvalidConfig(
                "Nonfinite camera position".into(),
            ));
        }
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_camera_position(position);
        }
        Ok(())
    }

    pub fn set_view_proj(&mut self, columns: [f32; 16]) {
        if let Some(renderer) = self.offscreen.as_mut() {
            renderer.set_view_proj(columns);
        }
    }

    pub fn load_cloth_preview_rig(&mut self,rig:SkinnedRig)->Result<(),RendererError>{self.ensure_initialized()?.load_cloth_preview_rig(rig)}
    pub fn set_cloth_preview_frame(&mut self,matrices:Vec<[f32;16]>,input:&ClothSurfaceInput)->Result<(),RendererError>{self.ensure_initialized()?.set_cloth_preview_frame(matrices,input)}
    /// Explicit alternative: locally measured authored normal transport.
    pub fn set_cloth_preview_transport_frame(&mut self,matrices:Vec<[f32;16]>,input:&ClothSurfaceInput)->Result<(),RendererError>{self.ensure_initialized()?.set_cloth_preview_transport_frame(matrices,input)}
    pub fn set_pose(&mut self, matrices: Vec<[f32; 16]>) -> Result<(), RendererError> {
        self.ensure_initialized()?.set_pose(matrices)
    }

    /// Render and read back one frame.
    pub fn capture_frame(&mut self) -> Result<Frame, RendererError> {
        self.ensure_initialized()?.render_frame()
    }

    /// A lossless native compositor frame; bytes are in premultiplied RGBA8.
    /// The public straight-alpha capture path is unchanged.
    pub fn capture_frame_premultiplied(&mut self) -> Result<Frame, RendererError> {
        self.ensure_initialized()?.render_frame_premultiplied()
    }

    /// Release GPU resources while keeping the validated configuration.
    pub fn dispose(&mut self) {
        self.offscreen = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_starts_uninitialised_without_a_device() {
        let renderer = NativeRenderer::new(RendererConfig::default()).unwrap();
        assert!(!renderer.is_initialized());
        assert_eq!(renderer.backend(), None);
        assert_eq!(renderer.config().frame_bytes(), 512 * 512 * 4);
    }

    #[test]
    fn invalid_configuration_is_rejected_at_construction() {
        let invalid = RendererConfig {
            width: 1,
            height: 512,
            max_frames: 4,
        };
        let error = match NativeRenderer::new(invalid) {
            Ok(_) => panic!("invalid configuration was accepted"),
            Err(error) => error,
        };
        assert!(matches!(error, RendererError::InvalidConfig(_)));
        assert!(error.to_string().starts_with("INVALID_CONFIG"));
    }

    #[test]
    fn dispose_is_idempotent() {
        let mut renderer = NativeRenderer::new(RendererConfig::default()).unwrap();
        renderer.dispose();
        renderer.dispose();
        assert!(!renderer.is_initialized());
    }

    #[test]
    fn light_strength_is_bounded_and_persists_without_a_device() {
        let mut renderer = NativeRenderer::new(RendererConfig::default()).unwrap();
        assert_eq!(renderer.light_strength(), DEFAULT_LIGHT_STRENGTH);
        for value in [MIN_LIGHT_STRENGTH, 10.0, 14.0, MAX_LIGHT_STRENGTH] {
            renderer.set_light_strength(value).unwrap();
            assert_eq!(renderer.light_strength(), value);
        }
        for invalid in [0.0, -1.0, f32::NAN, f32::INFINITY, 28.01] {
            let previous = renderer.light_strength();
            assert!(renderer.set_light_strength(invalid).is_err());
            assert_eq!(renderer.light_strength(), previous);
        }
    }

    #[test]
    fn floor_grid_settings_accept_rgb_and_reject_out_of_range_colors() {
        let mut renderer = NativeRenderer::new(RendererConfig::default()).unwrap();
        let settings = FloorGridSettings {
            floor_rgb: DARK_FLOOR_RGB,
            grid_rgb: DARK_GRID_RGB,
            visible: true,
        };
        renderer.set_floor_grid(settings).unwrap();
        assert_eq!(renderer.floor_grid_settings, settings);
        for invalid in [
            FloorGridSettings {
                floor_rgb: 0x01000000,
                ..settings
            },
            FloorGridSettings {
                grid_rgb: 0x01000000,
                ..settings
            },
        ] {
            assert!(renderer.set_floor_grid(invalid).is_err());
            assert_eq!(renderer.floor_grid_settings, settings);
        }
    }

    #[test]
    fn shadow_strength_is_bounded_and_persists_without_a_device() {
        let mut renderer = NativeRenderer::new(RendererConfig {
            width: 512,
            height: 512,
            max_frames: 1,
        })
        .unwrap();
        assert_eq!(renderer.shadow_strength(), 1.0);
        renderer.set_shadow_strength(0.0).unwrap();
        assert_eq!(renderer.shadow_strength(), 0.0);
        renderer.set_shadow_strength(0.5).unwrap();
        assert_eq!(renderer.shadow_strength(), 0.5);
        for invalid in [-0.01, 1.01, f32::NAN, f32::INFINITY] {
            assert!(renderer.set_shadow_strength(invalid).is_err());
            assert_eq!(renderer.shadow_strength(), 0.5);
        }
    }
}
