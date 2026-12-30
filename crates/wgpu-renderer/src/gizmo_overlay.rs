//! Renderer-only ordered authoring overlay. The caller owns source geometry,
//! semantic handle IDs and transparency sorting; the GPU receives only
//! bounded world-space vertices and ordered triangle/line spans.

use crate::{math::Mat4, RendererError};
use std::sync::Arc;

pub const MAX_GIZMO_VERTICES: usize = 65_536;
pub const MAX_GIZMO_SPANS: usize = 2_048;
const VERTEX_BYTES: usize = 7 * 4;
const UNIFORM_BYTES: usize = 16 * 4;
const BUFFER_BYTES: usize = UNIFORM_BYTES + MAX_GIZMO_VERTICES * VERTEX_BYTES;

/// World XYZ followed by straight linear RGBA, matching SkeletonOverlay's
/// vertex interface (shader converts RGB to sRGB; alpha is unchanged).
pub type GizmoVertex = [f32; 7];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoPrimitive {
    Triangles,
    Lines,
}

impl GizmoPrimitive {
    fn arity(self) -> u32 {
        match self {
            Self::Triangles => 3,
            Self::Lines => 2,
        }
    }

    fn topology(self) -> wgpu::PrimitiveTopology {
        match self {
            Self::Triangles => wgpu::PrimitiveTopology::TriangleList,
            Self::Lines => wgpu::PrimitiveTopology::LineList,
        }
    }
}

/// Ordered, nonindexed spans into one contiguous vertex array. The entire
/// vertex array must be covered once in caller order, without gaps/overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GizmoSpan {
    pub primitive: GizmoPrimitive,
    pub first: u32,
    pub count: u32,
}

#[derive(Default)]
pub(crate) struct GizmoOverlayData {
    bytes: Vec<u8>,
    spans: Vec<GizmoSpan>,
}

impl GizmoOverlayData {
    /// Stage the entire packet before replacing an accepted overlay. The
    /// empty packet is the explicit clear operation. Never partially admit
    /// an invalid span, even when earlier spans were valid.
    pub(crate) fn prepare(
        vertices: &[GizmoVertex],
        spans: &[GizmoSpan],
    ) -> Result<Self, RendererError> {
        if vertices.len() > MAX_GIZMO_VERTICES || spans.len() > MAX_GIZMO_SPANS {
            return Err(RendererError::InvalidScene(
                "gizmo overlay exceeds bounded inventory".into(),
            ));
        }
        let mut next = 0u32;
        for span in spans {
            if span.first != next
                || span.count == 0
                || !span.count.is_multiple_of(span.primitive.arity())
            {
                return Err(RendererError::InvalidScene(
                    "invalid gizmo primitive span".into(),
                ));
            }
            next = next
                .checked_add(span.count)
                .ok_or_else(|| RendererError::InvalidScene("gizmo span overflow".into()))?;
            if next as usize > vertices.len() {
                return Err(RendererError::InvalidScene(
                    "gizmo span exceeds vertex array".into(),
                ));
            }
        }
        if next as usize != vertices.len() {
            return Err(RendererError::InvalidScene(
                "gizmo spans do not cover vertex array".into(),
            ));
        }
        if vertices.iter().any(|v| {
            !v.iter().all(|x| x.is_finite()) || v[3..].iter().any(|x| !(0.0..=1.0).contains(x))
        }) {
            return Err(RendererError::InvalidScene(
                "nonfinite gizmo vertex or out-of-range RGBA".into(),
            ));
        }
        let mut bytes = Vec::with_capacity(vertices.len() * VERTEX_BYTES);
        for vertex in vertices {
            for value in vertex {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        Ok(Self {
            bytes,
            spans: spans.to_vec(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

// Byte-for-byte existing SkeletonOverlay WGSL (skeleton.rs), retained here
// rather than altering the independent skeleton module's visibility/ABI.
const GIZMO_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4f,
};
@group(0) @binding(0) var<uniform> uniforms: Uniforms;

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
};
@vertex
fn vs_main(@location(0) position: vec3f, @location(1) color: vec4f) -> VertexOutput {
    var output: VertexOutput;
    output.position = uniforms.view_proj * vec4f(position, 1.0);
    output.color = color;
    return output;
}
fn linear_to_srgb(value: vec3f) -> vec3f {
    return select(12.92 * value, 1.055 * pow(value, vec3f(1.0 / 2.4)) - 0.055, value > vec3f(0.0031308));
}
@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    return vec4f(linear_to_srgb(input.color.rgb), input.color.a);
}
"#;

/// Shared GPU buffer (uniform at offset zero, vertex data after 64 bytes)
/// and two pipelines. Only allocated on first accepted nonempty packet.
pub(crate) struct GizmoOverlay {
    triangles: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    data: Arc<GizmoOverlayData>,
}

impl GizmoOverlay {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
        data: Arc<GizmoOverlayData>,
    ) -> Result<Self, RendererError> {
        if device.limits().max_buffer_size < BUFFER_BYTES as u64 {
            return Err(RendererError::Device(
                "gizmo overlay buffer exceeds device limit".into(),
            ));
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh2motion-gizmo-shader"),
            source: wgpu::ShaderSource::Wgsl(GIZMO_SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh2motion-gizmo-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh2motion-gizmo-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = |primitive: GizmoPrimitive, label| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: "vs_main",
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: VERTEX_BYTES as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x3,
                                offset: 0,
                                shader_location: 0,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 12,
                                shader_location: 1,
                            },
                        ],
                    }],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: "fs_main",
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                // Match SkeletonOverlay: transparent front-face overlay,
                // no model depth occlusion and no depth writes.
                primitive: wgpu::PrimitiveState {
                    topology: primitive.topology(),
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth24Plus,
                    depth_write_enabled: false,
                    depth_compare: wgpu::CompareFunction::Always,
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
            })
        };
        let triangles = pipeline(GizmoPrimitive::Triangles, "mesh2motion-gizmo-triangles");
        let lines = pipeline(GizmoPrimitive::Lines, "mesh2motion-gizmo-lines");
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-gizmo-uniform-and-vertices"),
            size: BUFFER_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM
                | wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh2motion-gizmo-bind-group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(UNIFORM_BYTES as u64),
                }),
            }],
        });
        Ok(Self {
            triangles,
            lines,
            buffer,
            bind_group,
            data,
        })
    }

    pub(crate) fn replace(&mut self, data: Arc<GizmoOverlayData>) {
        self.data = data;
    }

    pub(crate) fn draw(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
    ) -> Result<(), RendererError> {
        if self.data.is_empty() {
            return Ok(());
        }
        let matrix = view_proj.to_array();
        if !matrix.iter().all(|x| x.is_finite()) {
            return Err(RendererError::InvalidScene(
                "nonfinite gizmo view projection".into(),
            ));
        }
        // Exactly one upload for a frame, including the view-projection and
        // all ordered vertices. No buffer writes or per-span allocations
        // while walking spans, and no overlay upload when cleared.
        let mut upload = Vec::with_capacity(UNIFORM_BYTES + self.data.bytes.len());
        for v in matrix {
            upload.extend_from_slice(&v.to_le_bytes());
        }
        upload.extend_from_slice(&self.data.bytes);
        queue.write_buffer(&self.buffer, 0, &upload);
        pass.set_vertex_buffer(0, self.buffer.slice(UNIFORM_BYTES as u64..));
        let mut prior = None;
        for span in &self.data.spans {
            if prior != Some(span.primitive) {
                let pipeline = match span.primitive {
                    GizmoPrimitive::Triangles => &self.triangles,
                    GizmoPrimitive::Lines => &self.lines,
                };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                prior = Some(span.primitive);
            }
            pass.draw(span.first..span.first + span.count, 0..1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NativeRenderer, RendererConfig};

    const VERTEX: GizmoVertex = [0.25, 0.5, 0.75, 0.125, 0.25, 0.5, 0.75];

    fn span(primitive: GizmoPrimitive, first: u32, count: u32) -> GizmoSpan {
        GizmoSpan {
            primitive,
            first,
            count,
        }
    }

    #[test]
    fn validates_preserves_contiguous_mixed_primitive_order_and_bytes() {
        let spans = [
            span(GizmoPrimitive::Triangles, 0, 3),
            span(GizmoPrimitive::Lines, 3, 2),
            span(GizmoPrimitive::Triangles, 5, 3),
        ];
        let vertices = [VERTEX; 8];
        let packet = GizmoOverlayData::prepare(&vertices, &spans).unwrap();
        assert_eq!(packet.spans, spans);
        assert_eq!(packet.bytes.len(), 8 * VERTEX_BYTES);
        let expected = VERTEX
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(&packet.bytes[..VERTEX_BYTES], expected.as_slice());
        assert!(!packet.is_empty());
    }

    #[test]
    fn clear_and_reject_malformed_packets() {
        assert!(GizmoOverlayData::prepare(&[], &[]).unwrap().is_empty());
        for spans in [
            vec![span(GizmoPrimitive::Triangles, 0, 2)],
            vec![span(GizmoPrimitive::Lines, 0, 3)],
            vec![span(GizmoPrimitive::Triangles, 0, 0)],
            vec![span(GizmoPrimitive::Triangles, 1, 3)],
            vec![
                span(GizmoPrimitive::Triangles, 0, 3),
                span(GizmoPrimitive::Lines, 4, 2),
            ],
            vec![
                span(GizmoPrimitive::Triangles, 0, 3),
                span(GizmoPrimitive::Lines, 2, 2),
            ],
            vec![
                span(GizmoPrimitive::Triangles, 0, 3),
                span(GizmoPrimitive::Lines, 3, 4),
            ],
            vec![
                span(GizmoPrimitive::Triangles, 0, 3),
                span(GizmoPrimitive::Lines, 3, u32::MAX - 1),
            ],
            vec![],
        ] {
            assert!(GizmoOverlayData::prepare(&[VERTEX; 5], &spans).is_err());
        }
        let spans = [span(GizmoPrimitive::Triangles, 0, 3)];
        assert!(GizmoOverlayData::prepare(&[], &spans).is_err());
        for (i, invalid) in [(0, f32::NAN), (2, f32::INFINITY), (3, -0.01), (6, 1.01)] {
            let mut vertices = [VERTEX; 3];
            vertices[1][i] = invalid;
            assert!(GizmoOverlayData::prepare(&vertices, &spans).is_err());
        }
        assert!(GizmoOverlayData::prepare(&vec![VERTEX; MAX_GIZMO_VERTICES + 1], &[]).is_err());
        let oversized = vec![span(GizmoPrimitive::Lines, 0, 2); MAX_GIZMO_SPANS + 1];
        assert!(GizmoOverlayData::prepare(&[VERTEX; 2], &oversized).is_err());
    }

    #[test]
    fn public_setter_is_atomic_and_lazy_before_renderer_initialization() {
        let mut renderer = NativeRenderer::new(RendererConfig::default()).unwrap();
        assert!(!renderer.is_initialized());
        renderer
            .set_gizmo_overlay(&[VERTEX; 3], &[span(GizmoPrimitive::Triangles, 0, 3)])
            .unwrap();
        let accepted = renderer.gizmo_data.clone();
        assert!(!renderer.is_initialized());
        assert!(renderer
            .set_gizmo_overlay(&[VERTEX; 2], &[span(GizmoPrimitive::Triangles, 0, 2)])
            .is_err());
        assert!(Arc::ptr_eq(&accepted, &renderer.gizmo_data));
        renderer.set_gizmo_overlay(&[], &[]).unwrap();
        assert!(renderer.gizmo_data.is_empty());
        assert!(!renderer.is_initialized());
    }

    #[test]
    fn shader_is_exact_skeleton_overlay_transfer_function() {
        let source = include_str!("skeleton.rs");
        let exact = source
            .split_once("const SKELETON_SHADER: &str = r#\"")
            .unwrap()
            .1
            .split_once("\"#;")
            .unwrap()
            .0;
        assert_eq!(GIZMO_SHADER, exact);
    }
}

#[cfg(test)]
mod vulkan_overlay_test {
    use super::*;
    use crate::{
        gltf::GlbNode, BackendKind, Material, NativeRenderer, RendererConfig, SkinnedRig, Vertex,
    };

    // Real skinned draw, not the no-rig diagnostic triangle. With the explicit
    // camera below the opaque rectangle lies at depth .2, in front of every
    // gizmo primitive; the rest of the framebuffer is transparent.
    fn opaque_rig() -> SkinnedRig {
        let vertex = |x, y| Vertex {
            position: [x, y, 0.2],
            normal: [0., 0., 1.],
            joints: [0; 4],
            weights: [1., 0., 0., 0.],
            tex_coord: [0.; 2],
            pbr_uv: [[0.; 2]; 6],
            tangent: [0.; 4],
            color: [1.; 4],
        };
        SkinnedRig {
            vertices: vec![
                vertex(-0.25, -0.75),
                vertex(0.25, -0.75),
                vertex(0.25, 0.75),
                vertex(-0.25, 0.75),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            primitive_count: 1,
            mesh_count: 1,
            material: Material {
                phong: None,
                opaque_layers: vec![],
                base_color_factor: [0.4, 0.4, 0.4, 1.],
                base_color_texture: None,
                pbr_maps: std::array::from_fn(|_| None),
                pbr: None,
                double_sided: true,
            },
            material_parts: vec![],
            joint_names: vec!["root".into()],
            joint_nodes: vec![0],
            inverse_bind: vec![Mat4::identity()],
            nodes: vec![GlbNode {
                name: "root".into(),
                translation: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                children: vec![],
            }],
            animation: None,
        }
    }

    fn v(x: f32, y: f32, z: f32, c: [f32; 4]) -> GizmoVertex {
        [x, y, z, c[0], c[1], c[2], c[3]]
    }

    fn quad(z: f32, c: [f32; 4]) -> [GizmoVertex; 6] {
        let a = v(-0.75, -0.5, z, c);
        let b = v(0.75, -0.5, z, c);
        let d = v(-0.75, 0.5, z, c);
        let e = v(0.75, 0.5, z, c);
        [a, b, e, a, e, d]
    }

    fn pixel(rgba: &[u8], x: usize, y: usize) -> [u8; 4] {
        rgba[(y * 64 + x) * 4..(y * 64 + x + 1) * 4]
            .try_into()
            .unwrap()
    }

    fn near(actual: [u8; 4], expected: [u8; 4]) {
        // UNORM8 quantization and 4x MSAA resolve may each round by <1.
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "actual {actual:?}, expected {expected:?}"
        );
    }

    fn blend(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
        let a = f64::from(src[3]) / 255.;
        std::array::from_fn(|i| {
            let s = if i == 3 {
                f64::from(src[i])
            } else {
                f64::from(src[i]) * a
            };
            (s + f64::from(dst[i]) * (1. - a)).round() as u8
        })
    }

    #[test]
    #[ignore = "requires guarded actual Vulkan native renderer slot"]
    fn actual_vulkan_gizmo_order_depth_alpha_and_clear() {
        let mut renderer = NativeRenderer::new(RendererConfig {
            width: 64,
            height: 64,
            max_frames: 1,
        })
        .unwrap();
        renderer.load_rig(opaque_rig()).unwrap();
        assert_eq!(renderer.backend(), Some(BackendKind::Vulkan));
        assert!(renderer.rig_loaded());
        renderer.set_shadow_strength(0.).unwrap();
        renderer
            .set_pose(vec![Mat4::identity().to_array()])
            .unwrap();
        // Explicit nonidentity view-projection: +.125 NDC x shifts all model
        // and gizmo samples exactly four pixels right; clip depth remains z.
        let mut vp = Mat4::identity().to_array();
        vp[12] = 0.125;
        renderer.set_view_proj(vp);
        renderer.set_skeleton_visible(false);
        let base = renderer.capture_frame_premultiplied().unwrap();
        let model = pixel(&base.rgba, 36, 24);
        assert_eq!(model[3], 255, "actual opaque model fixture missing");
        assert_eq!(pixel(&base.rgba, 18, 24), [0; 4]);
        assert_eq!(pixel(&base.rgba, 9, 24), [0; 4]);

        let red = quad(0.8, [0.25, 0., 0., 0.5]);
        let green = quad(0.9, [0., 0.25, 0., 0.5]);
        let line = [
            v(-0.75, 1. / 64., 0.95, [0., 0., 1., 1.]),
            v(0.75, 1. / 64., 0.95, [0., 0., 1., 1.]),
        ];
        let t = |first| GizmoSpan {
            primitive: GizmoPrimitive::Triangles,
            first,
            count: 6,
        };
        let l = |first| GizmoSpan {
            primitive: GizmoPrimitive::Lines,
            first,
            count: 2,
        };
        let mut ordered = Vec::new();
        ordered.extend(red);
        ordered.extend(line);
        ordered.extend(green);
        let spans = [t(0), l(6), t(8)];
        renderer.set_gizmo_overlay(&ordered, &spans).unwrap();
        let image = renderer.capture_frame_premultiplied().unwrap();
        let red_srgb = [137, 0, 0, 128];
        let green_srgb = [0, 137, 0, 128];
        // Behind depth .2 model yet visible: source alpha blending and
        // triangle span order. Same color math over transparent pixels.
        near(
            pixel(&image.rgba, 36, 24),
            blend(blend(model, red_srgb), green_srgb),
        );
        near(
            pixel(&image.rgba, 18, 24),
            blend(blend([0; 4], red_srgb), green_srgb),
        );
        assert_eq!(pixel(&image.rgba, 9, 24), [0; 4]);
        let straight = renderer.capture_frame().unwrap();
        near(pixel(&straight.rgba, 18, 24), [45, 91, 0, 192]);
        // Interposed line is rasterized over opaque model, then later green
        // span attenuates the blue. Select a covered row (hardware MSAA line
        // coverage may differ), not a guessed exact sample mask.
        let line_pixels = (30..34)
            .map(|y| (y, pixel(&image.rgba, 36, y)))
            .collect::<Vec<_>>();
        let (y, line_pixel) = line_pixels.into_iter().max_by_key(|(_, p)| p[2]).unwrap();
        // Compare with the same two triangles without the line: proves a
        // separate LineList draw, even when the real model's blue is nonzero.
        let mut triangles = Vec::new();
        triangles.extend(red);
        triangles.extend(green);
        renderer
            .set_gizmo_overlay(&triangles, &[t(0), t(6)])
            .unwrap();
        let no_line = renderer.capture_frame_premultiplied().unwrap();
        assert!(
            line_pixel[2] > pixel(&no_line.rgba, 36, y)[2] + 8,
            "line draw missing at {y}: {line_pixel:?}"
        );
        // Move only the line to the last span: with identical geometry/camera,
        // line blue must become stronger because green no longer attenuates it.
        let mut line_last = triangles.clone();
        line_last.extend(line);
        renderer
            .set_gizmo_overlay(&line_last, &[t(0), t(6), l(12)])
            .unwrap();
        let last = renderer.capture_frame_premultiplied().unwrap();
        assert!(pixel(&last.rgba, 36, y)[2] > line_pixel[2] + 8);
        // Reverse triangle order as a second exact order witness.
        let mut reverse = Vec::new();
        reverse.extend(green);
        reverse.extend(red);
        renderer.set_gizmo_overlay(&reverse, &[t(0), t(6)]).unwrap();
        let reversed = renderer.capture_frame_premultiplied().unwrap();
        near(
            pixel(&reversed.rgba, 18, 24),
            blend(blend([0; 4], green_srgb), red_srgb),
        );
        assert_ne!(pixel(&reversed.rgba, 18, 24), pixel(&image.rgba, 18, 24));

        renderer.set_gizmo_overlay(&ordered, &spans).unwrap();
        assert_eq!(
            renderer.capture_frame_premultiplied().unwrap().rgba,
            image.rgba
        );
        let mut invalid = ordered.clone();
        invalid[7][0] = f32::NAN;
        assert!(renderer.set_gizmo_overlay(&invalid, &spans).is_err());
        assert_eq!(
            renderer.capture_frame_premultiplied().unwrap().rgba,
            image.rgba
        );
        renderer.set_gizmo_overlay(&[], &[]).unwrap();
        assert_eq!(
            renderer.capture_frame_premultiplied().unwrap().rgba,
            base.rgba
        );
    }
}
