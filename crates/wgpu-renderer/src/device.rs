//! Device creation, a minimal WGSL pipeline and bounded RGBA frame readback.
//!
//! This is the first native-wgpu increment: it renders a real offscreen frame
//! through wgpu and copies it back to CPU memory. Surface attachment to the
//! Tauri window is intentionally deferred (see the M2M-034 handoff).

use std::future::Future;
use std::pin::Pin;
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Instant;

use crate::adapter::{AdapterSummary, BackendKind};
use crate::config::{FrameInfo, RendererConfig, DEFAULT_LIGHT_STRENGTH};
use crate::floor_grid::{FloorGrid, FloorGridSettings};
use crate::gizmo_overlay::{GizmoOverlay, GizmoOverlayData};
use crate::gltf::SkinnedRig;
use crate::math::Mat4;
use crate::nonordinary_scene::{ExplicitScene, NonordinarySurface};
#[cfg(feature = "scene-diagnostic")]
use crate::scene_diagnostic::GpuSceneState;
use crate::skeleton::{SkeletonOverlay, SkeletonSegment, SkeletonStyle};
use crate::skinned::{directional_shadow_view_proj, shadow_projection_from_bounds, SkinnedMesh};
use crate::{scene, RendererError};
use m2m_scene::{Affine64, ValidatedScene};

pub(crate) const SAMPLES: u32 = 4;

pub(crate) const TRIANGLE_SHADER: &str = r#"
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    var positions = array<vec2f, 3>(
        vec2f(-0.85, -0.85),
        vec2f( 0.85, -0.85),
        vec2f( 0.00,  0.85),
    );
    return vec4f(positions[index], 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4f {
    return vec4f(0.12, 0.48, 0.86, 1.0);
}
"#;

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Drive a wgpu device-request future without adding an executor dependency.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = Box::pin(future) as Pin<Box<F>>;
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

/// Build the shared WGSL pipeline for either an offscreen target or a surface.
pub(crate) fn create_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &'static str,
    depth: bool,
    samples: u32,
) -> Result<wgpu::RenderPipeline, RendererError> {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mesh2motion-triangle"),
        source: wgpu::ShaderSource::Wgsl(TRIANGLE_SHADER.into()),
    });
    Ok(
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: depth.then(|| wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        }),
    )
}

/// One RGBA8 frame plus its metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub info: FrameInfo,
    pub rgba: Vec<u8>,
}

/// Enumerate adapters without creating a device; safe to call on headless hosts.
pub fn probe_adapters() -> Vec<AdapterSummary> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..Default::default()
    });
    instance
        .enumerate_adapters(wgpu::Backends::PRIMARY)
        .iter()
        .map(|adapter| AdapterSummary::from_info(&adapter.get_info()))
        .collect()
}

fn compact_material_part(
    rig: &SkinnedRig,
    part: &crate::gltf::MaterialPart,
    mut mapping: Option<&mut Vec<u32>>,
) -> Result<(Vec<crate::gltf::Vertex>, Vec<u32>), RendererError> {
    let source = rig
        .indices
        .get(part.indices.clone())
        .ok_or_else(|| RendererError::InvalidScene("material range outside indices".into()))?;
    let mut remap = std::collections::HashMap::<u32, u32>::new();
    let mut vertices = Vec::new();
    let mut indices = Vec::with_capacity(source.len());
    for &index in source {
        let local = if let Some(&v) = remap.get(&index) {
            v
        } else {
            let vertex = *rig.vertices.get(index as usize).ok_or_else(|| {
                RendererError::InvalidScene("material vertex outside source".into())
            })?;
            let local = u32::try_from(vertices.len())
                .map_err(|_| RendererError::InvalidScene("material vertex overflow".into()))?;
            vertices.push(vertex);
            if let Some(m) = mapping.as_deref_mut() {
                m.push(index);
            }
            remap.insert(index, local);
            local
        };
        indices.push(local);
    }
    Ok((vertices, indices))
}

/// A GPU-backed offscreen target. Created lazily so configuration and adapter
/// probing remain testable without a graphics device.
enum RigRenderState {
    Legacy(Box<SkinnedRig>),
    Explicit(Box<ExplicitScene>),
    #[cfg(feature = "scene-diagnostic")]
    Candidate(Box<GpuSceneState>),
}

struct DynamicMorphState {
    rows: crate::morph_gpu::MorphRows,
    source: ValidatedScene,
    node: m2m_scene::NodeId,
    weights: Vec<f32>,
    pose_tracks: std::collections::HashMap<usize, crate::NodeTrack>,
}
pub struct OffscreenRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    texture: wgpu::Texture,
    readback: wgpu::Buffer,
    depth: wgpu::Texture,
    msaa: wgpu::Texture,
    config: RendererConfig,
    light_strength: f32,
    shadow_strength: f32,
    backend: BackendKind,
    rig: Option<RigRenderState>,
    morph: Option<DynamicMorphState>,
    cloth_frame: Option<crate::cloth_preview::Frame>,
    skinned: Option<SkinnedMesh>,
    secondary_materials: Vec<SkinnedMesh>,
    floor_grid: Option<FloorGrid>,
    floor_grid_settings: FloorGridSettings,
    skeleton: Option<SkeletonOverlay>,
    skeleton_segments: Vec<SkeletonSegment>,
    skeleton_styles: Vec<SkeletonStyle>,
    skeleton_visible: bool,
    gizmo_overlay: Option<GizmoOverlay>,
    wireframe: bool,
    pose: Option<Vec<[f32; 16]>>,
    explicit_generation_floor: Option<u64>,
    view_proj: Option<Mat4>,
    started: Instant,
}

impl OffscreenRenderer {
    pub fn new(config: RendererConfig) -> Result<Self, RendererError> {
        config.validate()?;
        scene::validate_mesh(3, 3, 0)?;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..Default::default()
        });
        let adapter = instance
            .enumerate_adapters(wgpu::Backends::PRIMARY)
            .into_iter()
            .next()
            .ok_or(RendererError::NoAdapter)?;
        let backend = BackendKind::from_wgpu(adapter.get_info().backend);
        let (device, queue) = block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("mesh2motion-native"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|error| RendererError::Device(format!("{error:?}")))?;

        let pipeline = create_pipeline(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            "mesh2motion-offscreen-pipeline",
            false,
            SAMPLES,
        )?;

        let (texture, readback, depth, msaa) = Self::create_targets(&device, &config)?;
        Ok(Self {
            device,
            queue,
            pipeline,
            texture,
            readback,
            depth,
            msaa,
            config,
            light_strength: DEFAULT_LIGHT_STRENGTH,
            shadow_strength: 1.0,
            backend,
            rig: None,
            morph: None,
            cloth_frame: None,
            skinned: None,
            secondary_materials: Vec::new(),
            floor_grid: None,
            floor_grid_settings: FloorGridSettings::default(),
            skeleton: None,
            skeleton_segments: Vec::new(),
            skeleton_styles: Vec::new(),
            skeleton_visible: false,
            gizmo_overlay: None,
            wireframe: false,
            pose: None,
            explicit_generation_floor: None,
            view_proj: None,
            started: Instant::now(),
        })
    }

    pub fn config(&self) -> &RendererConfig {
        &self.config
    }

    pub fn backend(&self) -> BackendKind {
        self.backend
    }

    pub(crate) fn set_light_strength(&mut self, light_strength: f32) {
        self.light_strength = light_strength;
        if let Some(skinned) = self.skinned.as_mut() {
            skinned.set_light_strength(light_strength);
        }
        for part in &mut self.secondary_materials {
            part.set_light_strength(light_strength);
        }
    }

    pub(crate) fn set_shadow_strength(&mut self, shadow_strength: f32) {
        self.shadow_strength = shadow_strength;
        if let Some(skinned) = self.skinned.as_mut() {
            skinned.set_shadow_strength(shadow_strength);
        }
        for part in &mut self.secondary_materials {
            part.set_shadow_strength(shadow_strength);
        }
    }

    pub(crate) fn set_skeleton_segments(
        &mut self,
        segments: &[SkeletonSegment],
        styles: &[SkeletonStyle],
    ) -> Result<(), RendererError> {
        if let Some(skeleton) = self.skeleton.as_mut() {
            skeleton.set_segments(segments, styles)?;
        }
        self.skeleton_segments = segments.to_vec();
        self.skeleton_styles = styles.to_vec();
        Ok(())
    }

    pub(crate) fn set_skeleton_visible(&mut self, visible: bool) {
        self.skeleton_visible = visible;
    }

    /// Receives an already validated CPU packet. Existing overlay resources
    /// are reused; the first nonempty packet stages GPU resources before
    /// publication. Empty-to-empty never allocates a GPU buffer or pipeline.
    pub(crate) fn set_gizmo_overlay(
        &mut self,
        data: Arc<GizmoOverlayData>,
    ) -> Result<(), RendererError> {
        if let Some(overlay) = self.gizmo_overlay.as_mut() {
            overlay.replace(data);
            return Ok(());
        }
        if data.is_empty() {
            return Ok(());
        }
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let candidate =
            GizmoOverlay::new(&self.device, wgpu::TextureFormat::Rgba8Unorm, SAMPLES, data);
        let validation = block_on(self.device.pop_error_scope());
        let oom = block_on(self.device.pop_error_scope());
        if let Some(error) = validation.or(oom) {
            return Err(RendererError::Device(format!("GIZMO_OVERLAY_GPU: {error}")));
        }
        self.gizmo_overlay = Some(candidate?);
        Ok(())
    }

    pub(crate) fn set_camera_position(&mut self, position: [f32; 3]) {
        if let Some(skinned) = self.skinned.as_mut() {
            skinned.set_camera_position(position);
        }
        for part in &mut self.secondary_materials {
            part.set_camera_position(position);
        }
    }

    pub(crate) fn set_wireframe(&mut self, wireframe: bool) {
        self.wireframe = wireframe;
        if let Some(skinned) = self.skinned.as_mut() {
            skinned.set_wireframe(wireframe);
        }
        for part in &mut self.secondary_materials {
            part.set_wireframe(wireframe);
        }
    }

    pub(crate) fn set_floor_grid(
        &mut self,
        settings: FloorGridSettings,
    ) -> Result<(), RendererError> {
        settings.validate()?;
        self.floor_grid_settings = settings;
        if let Some(floor_grid) = self.floor_grid.as_mut() {
            floor_grid.set_settings(settings)?;
        }
        Ok(())
    }

    fn create_targets(
        device: &wgpu::Device,
        config: &RendererConfig,
    ) -> Result<(wgpu::Texture, wgpu::Buffer, wgpu::Texture, wgpu::Texture), RendererError> {
        let size = wgpu::Extent3d {
            width: config.width,
            height: config.height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mesh2motion-offscreen"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let bytes_per_row = align_row_pitch(config.width * RendererConfig::PIXEL_BYTES);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-frame-readback"),
            size: (bytes_per_row as u64) * (config.height as u64),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mesh2motion-offscreen-depth"),
            size,
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth24Plus,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mesh2motion-offscreen-msaa"),
            size,
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        Ok((texture, readback, depth, msaa))
    }

    /// Replace the proof triangle with a real skinned rig.
    pub fn load_rig(&mut self, rig: SkinnedRig) -> Result<(), RendererError> {
        self.load_rig_impl(rig, None,false)
    }
    pub fn load_animated_morph_rig(
        &mut self,
        rig: crate::morph_gpu::AnimatedMorphRig,
    ) -> Result<(), RendererError> {
        let weights = rig.weights(0.)?;
        let initial_pose = rig.pose_at(0.)?;
        let crate::morph_gpu::AnimatedMorphRig {
            rig,
            rows,
            source,
            node,
            pose_tracks,
        } = rig;
        self.load_rig_impl(
            rig,
            Some(DynamicMorphState {
                rows,
                source,
                node,
                weights,
                pose_tracks,
            }),
            false,
        )?;
        self.pose = Some(initial_pose);
        Ok(())
    }
    pub fn load_cloth_preview_rig(&mut self,rig:SkinnedRig)->Result<(),RendererError>{
        crate::cloth_preview::validate_rig(&rig)?;
        self.load_rig_impl(rig,None,true)
    }
    fn load_rig_impl(
        &mut self,
        rig: SkinnedRig,
        morph: Option<DynamicMorphState>,
        cloth:bool,
    ) -> Result<(), RendererError> {
        let draw = crate::skinned::SkinnedDrawInput::from(&rig);
        let mut secondary_materials = Vec::new();
        let mut skinned = if cloth {
            SkinnedMesh::new_cloth_draw(&self.device,&self.queue,wgpu::TextureFormat::Rgba8Unorm,draw,SAMPLES)?
        } else if let Some(first) = rig.material_parts.first() {
            let mut mapping = Vec::new();
            let (vertices, indices) =
                compact_material_part(&rig, first, morph.as_ref().map(|_| &mut mapping))?;
            let input = crate::skinned::SkinnedDrawInput {
                material: &first.material,
                vertices: &vertices,
                indices: &indices,
                ..draw
            };
            if let Some(m) = &morph {
                let rows = m.rows.remap(&mapping)?;
                SkinnedMesh::new_morph_draw(
                    &self.device,
                    &self.queue,
                    wgpu::TextureFormat::Rgba8Unorm,
                    input,
                    SAMPLES,
                    None,
                    &rows,
                )?
            } else {
                SkinnedMesh::new_draw(
                    &self.device,
                    &self.queue,
                    wgpu::TextureFormat::Rgba8Unorm,
                    input,
                    SAMPLES,
                )?
            }
        } else if let Some(m) = &morph {
            SkinnedMesh::new_morph_draw(
                &self.device,
                &self.queue,
                wgpu::TextureFormat::Rgba8Unorm,
                draw,
                SAMPLES,
                None,
                &m.rows,
            )?
        } else {
            SkinnedMesh::new(
                &self.device,
                &self.queue,
                wgpu::TextureFormat::Rgba8Unorm,
                &rig,
                SAMPLES,
            )?
        };
        skinned.set_light_strength(self.light_strength);
        skinned.set_shadow_strength(self.shadow_strength);
        skinned.set_wireframe(self.wireframe);
        for part in rig.material_parts.iter().skip(1) {
            let mut mapping = Vec::new();
            let (vertices, indices) =
                compact_material_part(&rig, part, morph.as_ref().map(|_| &mut mapping))?;
            let input = crate::skinned::SkinnedDrawInput {
                material: &part.material,
                vertices: &vertices,
                indices: &indices,
                ..draw
            };
            let mut mesh = if let Some(m) = &morph {
                let rows = m.rows.remap(&mapping)?;
                SkinnedMesh::new_morph_draw(
                    &self.device,
                    &self.queue,
                    wgpu::TextureFormat::Rgba8Unorm,
                    input,
                    SAMPLES,
                    Some(skinned.shadow_view()),
                    &rows,
                )?
            } else {
                SkinnedMesh::new_draw_shared_shadow(
                    &self.device,
                    &self.queue,
                    wgpu::TextureFormat::Rgba8Unorm,
                    input,
                    SAMPLES,
                    Some(skinned.shadow_view()),
                )?
            };
            mesh.set_light_strength(self.light_strength);
            mesh.set_shadow_strength(self.shadow_strength);
            mesh.set_wireframe(self.wireframe);
            secondary_materials.push(mesh);
        }
        let floor_grid = FloorGrid::new(
            &self.device,
            wgpu::TextureFormat::Rgba8Unorm,
            SAMPLES,
            skinned.shadow_view(),
            self.floor_grid_settings,
        )?;
        let skeleton =
            SkeletonOverlay::new(&self.device, wgpu::TextureFormat::Rgba8Unorm, SAMPLES)?;
        if let Some(m) = &morph {
            for draw in std::iter::once(&skinned).chain(&secondary_materials) {
                draw.upload_morph_weights(&self.queue, &m.weights)?;
            }
        }
        self.morph = morph;
        self.cloth_frame = None;
        if cloth {self.pose=None;}
        self.rig = Some(RigRenderState::Legacy(Box::new(rig)));
        self.skinned = Some(skinned);
        self.secondary_materials = secondary_materials;
        self.floor_grid = Some(floor_grid);
        self.skeleton = Some(skeleton);
        if !self.skeleton_segments.is_empty() {
            self.skeleton
                .as_mut()
                .expect("skeleton just created")
                .set_segments(&self.skeleton_segments, &self.skeleton_styles)?;
        }
        self.started = Instant::now();
        Ok(())
    }

    /// Explicit nonordinary FBX attachment route. No ordinary GLB/legacy engine
    /// fallback. Stage CPU and every GPU resource before publishing.
    pub fn load_nonordinary_scene(
        &mut self,
        source: ValidatedScene,
        surfaces: Vec<NonordinarySurface>,
        generation: u64,
        pose: Vec<Affine64>,
    ) -> Result<(), RendererError> {
        if self
            .explicit_generation_floor
            .is_some_and(|floor| generation <= floor)
        {
            return Err(RendererError::InvalidScene(
                "FBX_NONORDINARY_GPU: stale scene generation".into(),
            ));
        }
        let candidate = ExplicitScene::new(source, surfaces, generation, pose)?;
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let resources = (|| {
            let mut meshes = Vec::with_capacity(candidate.draws.len());
            for draw in &candidate.draws {
                let shared = meshes.first().map(|mesh: &SkinnedMesh| mesh.shadow_view());
                let mut mesh = SkinnedMesh::new_explicit_draw(
                    &self.device,
                    &self.queue,
                    wgpu::TextureFormat::Rgba8Unorm,
                    draw.draw_input(),
                    SAMPLES,
                    shared,
                )?;
                mesh.set_light_strength(self.light_strength);
                mesh.set_shadow_strength(self.shadow_strength);
                mesh.set_wireframe(self.wireframe);
                meshes.push(mesh);
            }
            let skinned = meshes.remove(0); // CPU validated nonempty
            let floor = FloorGrid::new(
                &self.device,
                wgpu::TextureFormat::Rgba8Unorm,
                SAMPLES,
                skinned.shadow_view(),
                self.floor_grid_settings,
            )?;
            let mut skeleton =
                SkeletonOverlay::new(&self.device, wgpu::TextureFormat::Rgba8Unorm, SAMPLES)?;
            if !self.skeleton_segments.is_empty() {
                skeleton.set_segments(&self.skeleton_segments, &self.skeleton_styles)?;
            }
            Ok::<_, RendererError>((skinned, meshes, floor, skeleton))
        })();
        let validation = block_on(self.device.pop_error_scope());
        let oom = block_on(self.device.pop_error_scope());
        if let Some(error) = validation.or(oom) {
            return Err(RendererError::Device(format!(
                "FBX_NONORDINARY_GPU: {error}"
            )));
        }
        let (skinned, secondary, floor, skeleton) = resources?;
        self.morph = None;
        self.cloth_frame = None;
        self.rig = Some(RigRenderState::Explicit(Box::new(candidate)));
        self.skinned = Some(skinned);
        self.secondary_materials = secondary;
        self.floor_grid = Some(floor);
        self.skeleton = Some(skeleton);
        self.pose = None;
        self.explicit_generation_floor = Some(generation);
        self.started = Instant::now();
        Ok(())
    }
    pub fn set_nonordinary_pose(
        &mut self,
        expected: u64,
        generation: u64,
        pose: Vec<Affine64>,
    ) -> Result<(), RendererError> {
        let Some(RigRenderState::Explicit(scene)) = self.rig.as_mut() else {
            return Err(RendererError::InvalidScene(
                "FBX_NONORDINARY_GPU: not loaded".into(),
            ));
        };
        scene.update(expected, generation, pose)?;
        self.explicit_generation_floor = Some(generation);
        Ok(())
    }
    pub fn nonordinary_generation(&self) -> Option<u64> {
        match self.rig.as_ref() {
            Some(RigRenderState::Explicit(scene)) => Some(scene.accepted.generation),
            _ => None,
        }
    }
    /// Accepted bounds use same f32 mode-aware coordinates as both GPU passes.
    pub fn nonordinary_bounds(&self) -> Option<[[f32; 3]; 2]> {
        match self.rig.as_ref() {
            Some(RigRenderState::Explicit(scene)) => Some([scene.accepted.min, scene.accepted.max]),
            _ => None,
        }
    }

    /// Atomic, explicit candidate upload. The old drawable survives refusal.
    #[cfg(feature = "scene-diagnostic")]
    pub fn load_scene_diagnostic(
        &mut self,
        prepared: m2m_scene_render_plan::legacy_preview::PreparedSceneDiagnostic,
        pose: m2m_scene_render_plan::legacy_preview::PreparedPose,
    ) -> Result<(), RendererError> {
        let candidate = GpuSceneState::new(prepared, pose, &self.device.limits())?;
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let resources = (|| {
            let mut skinned = SkinnedMesh::new_draw(
                &self.device,
                &self.queue,
                wgpu::TextureFormat::Rgba8Unorm,
                candidate.draw_input(),
                SAMPLES,
            )?;
            skinned.set_light_strength(self.light_strength);
            skinned.set_shadow_strength(self.shadow_strength);
            skinned.set_wireframe(self.wireframe);
            let floor_grid = FloorGrid::new(
                &self.device,
                wgpu::TextureFormat::Rgba8Unorm,
                SAMPLES,
                skinned.shadow_view(),
                self.floor_grid_settings,
            )?;
            let mut skeleton =
                SkeletonOverlay::new(&self.device, wgpu::TextureFormat::Rgba8Unorm, SAMPLES)?;
            if !self.skeleton_segments.is_empty() {
                skeleton.set_segments(&self.skeleton_segments, &self.skeleton_styles)?;
            }
            Ok::<_, RendererError>((skinned, floor_grid, skeleton))
        })();
        let validation = block_on(self.device.pop_error_scope());
        let oom = block_on(self.device.pop_error_scope());
        if let Some(error) = validation.or(oom) {
            return Err(RendererError::Device(format!(
                "SCENE_DIAGNOSTIC_UPLOAD: {error}"
            )));
        }
        let (skinned, floor_grid, skeleton) = resources?;
        self.morph = None;
        self.cloth_frame = None;
        self.rig = Some(RigRenderState::Candidate(Box::new(candidate)));
        self.skinned = Some(skinned);
        self.secondary_materials.clear();
        self.floor_grid = Some(floor_grid);
        self.skeleton = Some(skeleton);
        self.pose = None;
        self.started = Instant::now();
        Ok(())
    }

    #[cfg(feature = "scene-diagnostic")]
    pub fn set_scene_diagnostic_pose(
        &mut self,
        pose: m2m_scene_render_plan::legacy_preview::PreparedPose,
    ) -> Result<(), RendererError> {
        match self.rig.as_mut() {
            Some(RigRenderState::Candidate(candidate)) => candidate.set_pose(pose),
            _ => Err(RendererError::InvalidScene(
                "SCENE_DIAGNOSTIC_NOT_LOADED".into(),
            )),
        }
    }

    pub fn rig_loaded(&self) -> bool {
        self.rig.is_some()
    }

    /// Override bind-pose skinning with matrices sampled by the application.
    pub fn set_pose(&mut self, matrices: Vec<[f32; 16]>) -> Result<(), RendererError> {
        if self.morph.is_some() {
            return Err(RendererError::InvalidScene(
                "Use one source morph/pose timeline for animated morph rendering".into(),
            ));
        }

        if matches!(self.rig, Some(RigRenderState::Explicit(_))) {
            return Err(RendererError::InvalidScene(
                "FBX_NONORDINARY_GPU: generation-bound source pose required".into(),
            ));
        }
        #[cfg(feature = "scene-diagnostic")]
        if matches!(self.rig, Some(RigRenderState::Candidate(_))) {
            return Err(RendererError::InvalidScene(
                "SCENE_DIAGNOSTIC_REQUIRES_BOUND_POSE".into(),
            ));
        }
        if matrices.is_empty() || matrices.len() > crate::scene::MAX_BONES {
            return Err(RendererError::InvalidScene(format!(
                "{} joint matrices outside 1..={}",
                matrices.len(),
                crate::scene::MAX_BONES
            )));
        }
        if matrices
            .iter()
            .any(|matrix| matrix.iter().any(|value| !value.is_finite()))
        {
            return Err(RendererError::InvalidScene(
                "non-finite joint matrix".to_owned(),
            ));
        }
        // Normal pose commands disable a prior private cloth candidate;
        // never reuse a stale frame after seek or playback.
        if let Some(mesh)=self.skinned.as_ref().filter(|m|m.has_cloth_lane()){mesh.upload_cloth_lane(&self.queue,None)?;}
        self.cloth_frame=None;
        self.pose = Some(matrices);
        Ok(())
    }
    /// Atomically stage the actual accepted pose and reviewed private cloth
    /// surface for the same tick. Validate all source rows before upload.
    pub fn set_cloth_preview_frame(&mut self,matrices:Vec<[f32;16]>,input:&crate::cloth_preview::ClothSurfaceInput)->Result<(),RendererError>{
        let Some(RigRenderState::Legacy(rig))=&self.rig else{return Err(RendererError::InvalidScene("PRIVATE_CLOTH: ordinary rig required".into()))};
        let mesh=self.skinned.as_ref().filter(|m|m.has_cloth_lane()).ok_or_else(||RendererError::InvalidScene("PRIVATE_CLOTH: dedicated preview draw required".into()))?;
        let candidate=crate::cloth_preview::Frame::prepare(rig,&matrices,input)?;
        mesh.upload_cloth_lane(&self.queue,Some(&candidate))?;
        self.pose=Some(matrices);self.cloth_frame=Some(candidate);Ok(())
    }

    /// Explicit separately selected authored-normal transport candidate.
    pub fn set_cloth_preview_transport_frame(&mut self,matrices:Vec<[f32;16]>,input:&crate::cloth_preview::ClothSurfaceInput)->Result<(),RendererError>{
        let Some(RigRenderState::Legacy(rig))=&self.rig else{return Err(RendererError::InvalidScene("PRIVATE_CLOTH: ordinary rig required".into()))};
        let mesh=self.skinned.as_ref().filter(|m|m.has_cloth_lane()).ok_or_else(||RendererError::InvalidScene("PRIVATE_CLOTH: dedicated preview draw required".into()))?;
        let candidate=crate::cloth_preview::Frame::prepare_transport(rig,&matrices,input)?;
        mesh.upload_cloth_lane(&self.queue,Some(&candidate))?;
        self.pose=Some(matrices);self.cloth_frame=Some(candidate);Ok(())
    }

    pub fn set_morph_time(&mut self, time: f64) -> Result<(), RendererError> {
        let state = self
            .morph
            .as_mut()
            .ok_or_else(|| RendererError::InvalidScene("No animated morph source".into()))?;
        let Some(RigRenderState::Legacy(rig)) = &self.rig else {
            return Err(RendererError::InvalidScene(
                "Missing dynamic source rig".into(),
            ));
        };
        let pose = rig.indexed_skin_matrices(&state.pose_tracks, time as f32)?;
        let weights = state
            .source
            .sample_morph_weights(m2m_scene::ClipId::new(0), state.node, time)
            .map_err(|e| RendererError::InvalidScene(e.to_string()))?
            .into_iter()
            .map(|w| w as f32)
            .collect::<Vec<_>>();
        if weights.iter().any(|w| !w.is_finite()) {
            return Err(RendererError::InvalidScene(
                "Morph scalar exceeds Float32".into(),
            ));
        }
        if state.weights != weights {
            let primary = self
                .skinned
                .as_ref()
                .ok_or_else(|| RendererError::InvalidScene("No animated morph draw".into()))?;
            for mesh in std::iter::once(primary).chain(&self.secondary_materials) {
                mesh.upload_morph_weights(&self.queue, &weights)?;
            }
            state.weights = weights;
        }
        self.pose = Some(pose);
        Ok(())
    }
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

    /// Render one frame and copy it back as tightly packed RGBA bytes.
    pub fn render_frame(&self) -> Result<Frame, RendererError> {
        self.render_frame_with_alpha(false)
    }

    /// Native compositors accept premultiplied RGBA directly, so do not
    /// unpremultiply every pixel merely to have GTK premultiply it again.
    pub fn render_frame_premultiplied(&self) -> Result<Frame, RendererError> {
        self.render_frame_with_alpha(true)
    }

    fn render_frame_with_alpha(&self, premultiplied: bool) -> Result<Frame, RendererError> {
        let view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mesh2motion-frame-encoder"),
            });
        let rig_frame = match (self.rig.as_ref(), self.skinned.as_ref()) {
            (Some(RigRenderState::Legacy(rig)), Some(skinned)) => {
                let matrices = self
                    .pose
                    .clone()
                    .unwrap_or_else(|| rig.skin_matrices(self.started.elapsed().as_secs_f32()));
                Some((rig.as_ref().into(), skinned, matrices))
            }
            #[cfg(feature = "scene-diagnostic")]
            (Some(RigRenderState::Candidate(candidate)), Some(skinned)) => Some((
                candidate.draw_input(),
                skinned,
                candidate.matrices().to_vec(),
            )),
            #[cfg(feature = "scene-diagnostic")]
            (Some(RigRenderState::Candidate(_)), None) => {
                return Err(RendererError::InvalidScene(
                    "SCENE_DIAGNOSTIC_GPU_STATE_MISSING".into(),
                ));
            }
            _ => None,
        };
        let explicit = match self.rig.as_ref() {
            Some(RigRenderState::Explicit(scene)) => Some(&scene.accepted),
            _ => None,
        };
        let explicit_primary = if let Some(accepted) = explicit {
            let primary = self.skinned.as_ref().ok_or_else(|| {
                RendererError::InvalidScene("FBX_NONORDINARY_GPU: missing drawable".into())
            })?;
            if accepted.draws.len() != 1 + self.secondary_materials.len() {
                return Err(RendererError::InvalidScene(
                    "FBX_NONORDINARY_GPU: draw generation extent mismatch".into(),
                ));
            }
            // Both render passes consume the same immutable accepted pose and lane.
            for (mesh, prepared) in std::iter::once(primary)
                .chain(&self.secondary_materials)
                .zip(&accepted.draws)
            {
                mesh.upload_explicit_lane(&self.queue, prepared)?;
            }
            Some(primary)
        } else {
            None
        };
        let light_view_proj = if self.shadow_strength <= 0.0 {
            None
        } else if let Some(accepted) = explicit {
            Some(shadow_projection_from_bounds(accepted.min, accepted.max)?)
        } else if let Some(cloth)=&self.cloth_frame {
            Some(shadow_projection_from_bounds(cloth.min,cloth.max)?)
        } else {
            rig_frame
                .as_ref()
                .map(|(draw, _, matrices)| {
                    if let Some(m) = &self.morph {
                        crate::skinned::directional_shadow_view_proj_with_morph(
                            *draw,
                            matrices,
                            Some((&m.rows, &m.weights)),
                        )
                    } else {
                        directional_shadow_view_proj(*draw, matrices)
                    }
                })
                .transpose()?
        };
        let primary = rig_frame
            .as_ref()
            .map(|(_, mesh, _)| *mesh)
            .or(explicit_primary);
        if let (Some(skinned), Some(light_view_proj)) = (primary, light_view_proj) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mesh2motion-shadow-pass"),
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
            if let Some(accepted) = explicit {
                for (mesh, prepared) in std::iter::once(skinned)
                    .chain(&self.secondary_materials)
                    .zip(&accepted.draws)
                {
                    mesh.draw_explicit_shadow(&self.queue, &mut pass, light_view_proj, prepared)?;
                }
            } else if let Some((_, _, matrices)) = rig_frame.as_ref() {
                skinned.draw_shadow(&self.queue, &mut pass, light_view_proj, matrices)?;
                for part in &self.secondary_materials {
                    part.draw_shadow(&self.queue, &mut pass, light_view_proj, matrices)?;
                }
            }
        }
        let msaa_view = self
            .msaa
            .create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = self
            .depth
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mesh2motion-frame-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &msaa_view,
                    resolve_target: Some(&view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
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
            if let (Some(_), Some(floor_grid)) = (primary, self.floor_grid.as_ref()) {
                let view_proj = self.view_proj.unwrap_or_else(|| self.default_view_proj());
                let light_view_proj = light_view_proj.unwrap_or_else(Mat4::identity);
                floor_grid.draw(
                    &self.queue,
                    &mut pass,
                    view_proj,
                    light_view_proj,
                    self.light_strength,
                    if self.shadow_strength > 0.0 {
                        self.shadow_strength
                    } else {
                        0.0
                    },
                );
            }
            if let (Some(accepted), Some(skinned)) = (explicit, explicit_primary) {
                let view_proj = self.view_proj.unwrap_or_else(|| self.default_view_proj());
                let light_view_proj = light_view_proj.unwrap_or_else(Mat4::identity);
                let mut transparent = Vec::new();
                for (mesh, prepared) in std::iter::once(skinned)
                    .chain(&self.secondary_materials)
                    .zip(&accepted.draws)
                {
                    if mesh.is_blended() {
                        transparent.push((prepared.sort_depth(view_proj), mesh, prepared));
                    } else {
                        mesh.draw_explicit(
                            &self.queue,
                            &mut pass,
                            view_proj,
                            light_view_proj,
                            prepared,
                        )?;
                    }
                }
                // Opaque first, stable back-to-front blended draws using
                // actual mode-aware pose centroids, not ordinary LBS weights.
                transparent.sort_by(|a, b| b.0.total_cmp(&a.0));
                for (_, mesh, prepared) in transparent {
                    mesh.draw_explicit(
                        &self.queue,
                        &mut pass,
                        view_proj,
                        light_view_proj,
                        prepared,
                    )?;
                }
            } else if let Some((_, skinned, matrices)) = rig_frame.as_ref() {
                let view_proj = self.view_proj.unwrap_or_else(|| self.default_view_proj());
                let light_view_proj = light_view_proj.unwrap_or_else(Mat4::identity);
                let mut transparent = Vec::new();
                for mesh in std::iter::once(*skinned).chain(self.secondary_materials.iter()) {
                    if mesh.is_blended() {
                        transparent.push((mesh.sort_depth(view_proj, matrices), mesh));
                    } else {
                        mesh.draw(&self.queue, &mut pass, view_proj, light_view_proj, matrices)?;
                    }
                }
                transparent.sort_by(|a, b| b.0.total_cmp(&a.0));
                for (_, mesh) in transparent {
                    mesh.draw(&self.queue, &mut pass, view_proj, light_view_proj, matrices)?;
                }
            } else {
                pass.set_pipeline(&self.pipeline);
                pass.draw(0..3, 0..1);
            }
            if self.skeleton_visible {
                if let Some(skeleton) = self.skeleton.as_ref() {
                    let view_proj = self.view_proj.unwrap_or_else(|| self.default_view_proj());
                    skeleton.draw(&self.queue, &mut pass, view_proj);
                }
            }
            // Source-sorted authoring overlay is always last, before the
            // existing MSAA resolve. Skeleton visibility is independent.
            if let Some(overlay) = self.gizmo_overlay.as_ref() {
                let view_proj = self.view_proj.unwrap_or_else(|| self.default_view_proj());
                overlay.draw(&self.queue, &mut pass, view_proj)?;
            }
        }

        let bytes_per_row = align_row_pitch(self.config.width * RendererConfig::PIXEL_BYTES);
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &self.readback,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(self.config.height),
                },
            },
            self.texture.size(),
        );
        self.queue.submit(Some(encoder.finish()));

        let (sender, receiver) = mpsc::channel();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.device.poll(wgpu::Maintain::Wait);
        receiver
            .recv()
            .map_err(|_| RendererError::Render("readback callback was not delivered".to_owned()))?
            .map_err(|error| RendererError::Render(format!("buffer map failed: {error:?}")))?;

        let mapping = self.readback.slice(..).get_mapped_range();
        let mut rgba = Vec::with_capacity(self.config.frame_bytes());
        for row in mapping.chunks_exact(bytes_per_row as usize) {
            rgba.extend_from_slice(&row[..self.config.frame_bytes() / self.config.height as usize]);
        }
        drop(mapping);
        self.readback.unmap();

        // The multisample resolve stores premultiplied edge colors. ImageData
        // expects straight RGBA, so convert those resolved edge pixels before
        // the webview composites this rig layer over the Three.js scene.
        if !premultiplied {
            unpremultiply_rgba8(&mut rgba);
        }

        if rgba.len() != self.config.frame_bytes() {
            return Err(RendererError::Render(format!(
                "expected {} frame bytes, got {}",
                self.config.frame_bytes(),
                rgba.len()
            )));
        }
        Ok(Frame {
            info: FrameInfo {
                width: self.config.width,
                height: self.config.height,
                format: if premultiplied {
                    "rgba8-premultiplied"
                } else {
                    "rgba8"
                },
                byte_len: rgba.len(),
            },
            rgba,
        })
    }
}

fn align_row_pitch(bytes: u32) -> u32 {
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    bytes.div_ceil(alignment) * alignment
}

// The translucent floor covers most high-DPI pixels. A finite, exact lookup
// avoids three integer divisions per pixel, without changing any RGBA value.
const fn unpremultiply_table() -> [[u8; 256]; 256] {
    let mut table = [[0; 256]; 256];
    let mut alpha = 1usize;
    while alpha < 256 {
        let mut channel = 0usize;
        while channel < 256 {
            let straight = (channel * 255 + alpha / 2) / alpha;
            table[alpha][channel] = if straight > 255 { 255 } else { straight as u8 };
            channel += 1;
        }
        alpha += 1;
    }
    table
}

static UNPREMULTIPLY: [[u8; 256]; 256] = unpremultiply_table();

fn unpremultiply_rgba8(rgba: &mut [u8]) {
    let (pixels, remainder) = rgba.as_chunks_mut::<4>();
    debug_assert!(remainder.is_empty());
    for pixel in pixels {
        let alpha = pixel[3];
        if alpha == 0 {
            pixel[..3].fill(0);
        } else if alpha < 255 {
            let row = &UNPREMULTIPLY[usize::from(alpha)];
            for channel in &mut pixel[..3] {
                *channel = row[usize::from(*channel)];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_unpremultiply_preserves_opaque_and_transparent_pixels() {
        let mut pixels = [
            64, 32, 16, 128, // half-covered opaque edge
            24, 48, 96, 255, // opaque interior
            200, 150, 100, 0, // transparent RGB must not leak into compositing
        ];
        unpremultiply_rgba8(&mut pixels);
        assert_eq!(&pixels[0..4], &[128, 64, 32, 128]);
        assert_eq!(&pixels[4..8], &[24, 48, 96, 255]);
        assert_eq!(&pixels[8..12], &[0, 0, 0, 0]);
    }

    #[test]
    fn rgba8_unpremultiply_lookup_matches_all_scalar_channel_values() {
        for alpha in 0..=255u32 {
            for channel in 0..=255u32 {
                let expected = (channel * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
                let mut pixel = [channel as u8, channel as u8, channel as u8, alpha as u8];
                unpremultiply_rgba8(&mut pixel);
                assert_eq!(pixel, [expected, expected, expected, alpha as u8]);
            }
        }
    }

    #[test]
    fn row_pitch_is_256_byte_aligned() {
        assert_eq!(align_row_pitch(4 * 16), 256);
        assert_eq!(align_row_pitch(4 * 65), 512);
        assert_eq!(align_row_pitch(4 * 512), 2048);
    }

    #[test]
    fn immediate_future_is_driven_without_an_executor() {
        assert_eq!(block_on(async { 42 }), 42);
    }

    struct WakeLater {
        first_poll: bool,
    }

    impl Future for WakeLater {
        type Output = u8;

        fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<u8> {
            if self.first_poll {
                self.first_poll = false;
                let waker = context.waker().clone();
                thread::spawn(move || {
                    thread::yield_now();
                    waker.wake();
                });
                Poll::Pending
            } else {
                Poll::Ready(7)
            }
        }
    }

    #[test]
    fn block_on_resumes_when_another_thread_wakes_the_task() {
        assert_eq!(block_on(WakeLater { first_poll: true }), 7);
    }
}
