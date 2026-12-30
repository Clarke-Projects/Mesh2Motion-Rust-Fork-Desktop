//! Bounded colored native octahedral skeleton overlay (the same shape as the Three helper).

use crate::math::Mat4;
use crate::RendererError;

pub const MAX_SKELETON_SEGMENTS: usize = 512;

/// Six floats per segment: start xyz followed by end xyz, in world space.
pub type SkeletonSegment = [f32; 6];

pub fn validate_skeleton_segments(flat: &[f32]) -> Result<Vec<SkeletonSegment>, RendererError> {
    if !flat.len().is_multiple_of(6) {
        return Err(RendererError::InvalidScene(
            "skeleton segments must contain six floats each".to_owned(),
        ));
    }
    let count = flat.len() / 6;
    if count == 0 || count > MAX_SKELETON_SEGMENTS {
        return Err(RendererError::InvalidScene(format!(
            "skeleton segment count {count} outside 1..={MAX_SKELETON_SEGMENTS}"
        )));
    }
    if !flat.iter().all(|value| value.is_finite()) {
        return Err(RendererError::InvalidScene(
            "skeleton segment contains a non-finite value".to_owned(),
        ));
    }
    let (segments, _) = flat.as_chunks::<6>();
    Ok(segments.to_vec())
}

/// Linear RGB, opacity, and thickness relative to bone length.
pub type SkeletonStyle = [f32; 5];
const DEFAULT_STYLE: SkeletonStyle = [1.0, 1.0, 1.0, 0.4, 0.1];

pub fn validate_skeleton_styles(
    flat: &[f32],
    count: usize,
) -> Result<Vec<SkeletonStyle>, RendererError> {
    if count > MAX_SKELETON_SEGMENTS {
        return Err(RendererError::InvalidScene(
            "too many skeleton styles".to_owned(),
        ));
    }
    if flat.is_empty() {
        return Ok(vec![DEFAULT_STYLE; count]);
    }
    if flat.len() != count * 5
        || flat
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
    {
        return Err(RendererError::InvalidScene(
            "invalid skeleton styles".to_owned(),
        ));
    }
    Ok(flat.as_chunks::<5>().0.to_vec())
}

const VERTICES_PER_BONE: usize = 24;
const VERTEX_BYTES: usize = 7 * 4;
type OverlayVertex = [f32; 7];

/// The original octahedral template: head, tip, and a square ring at 10%.
/// Generate in world space with the same shortest-arc Y-to-bone rotation,
/// facet shading and front-face winding as OctahedralBoneGeometry.ts.
fn bone_vertices(segment: SkeletonSegment, style: SkeletonStyle) -> Vec<OverlayVertex> {
    let head = [segment[0], segment[1], segment[2]];
    let tail = [segment[3], segment[4], segment[5]];
    let [dx, dy, dz] = std::array::from_fn(|i| f64::from(tail[i]) - f64::from(head[i]));
    let length = dx.hypot(dy).hypot(dz);
    if length < 1e-6 || length > f64::from(f32::MAX) {
        return Vec::new();
    }
    let [x, y, z] = [dx / length, dy / length, dz / length];
    let mut q = if y + 1.0 < f64::EPSILON {
        [0.0, 0.0, 1.0, 0.0]
    } else {
        [z, 0.0, -x, 1.0 + y]
    };
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    for v in &mut q {
        *v /= norm;
    }
    let length = length as f32;
    let width = length * style[4];
    let transform = Mat4::from_trs(head, q.map(|v| v as f32), [width, length, width]);
    let ring = [
        [0.5, 0.1, 0.5],
        [0.5, 0.1, -0.5],
        [-0.5, 0.1, -0.5],
        [-0.5, 0.1, 0.5],
    ];
    let shades = [1.0, 0.7, 0.92, 0.62];
    let mut output = Vec::with_capacity(VERTICES_PER_BONE);
    for (i, shade) in shades.into_iter().enumerate() {
        let a = ring[i];
        let b = ring[(i + 1) % 4];
        for (triangle, shade) in [
            ([b, a, [0.0, 0.0, 0.0]], shade * 0.85),
            ([a, b, [0.0, 1.0, 0.0]], shade),
        ] {
            for point in triangle {
                let p = transform.transform_point(point);
                if p.iter().any(|v| !v.is_finite()) {
                    return Vec::new();
                }
                output.push([
                    p[0],
                    p[1],
                    p[2],
                    style[0] * shade,
                    style[1] * shade,
                    style[2] * shade,
                    style[3],
                ]);
            }
        }
    }
    output
}

fn depth_key(segment: &SkeletonSegment, view_proj: Mat4) -> f64 {
    let p: [f64; 3] =
        std::array::from_fn(|i| (f64::from(segment[i]) + f64::from(segment[i + 3])) * 0.5);
    let m = view_proj.to_array().map(f64::from);
    let clip_z = m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14];
    let clip_w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
    if clip_w > 0.0 {
        clip_z / clip_w
    } else {
        f64::NEG_INFINITY
    }
}

const SKELETON_SHADER: &str = r#"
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

/// GPU-resident colored triangles for the skeleton helper overlay.
pub struct SkeletonOverlay {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    bones: Vec<(SkeletonSegment, Vec<OverlayVertex>)>,
}

impl SkeletonOverlay {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> Result<Self, RendererError> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh2motion-skeleton-shader"),
            source: wgpu::ShaderSource::Wgsl(SKELETON_SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh2motion-skeleton-layout"),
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
            label: Some("mesh2motion-skeleton-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh2motion-skeleton-pipeline"),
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
            // The original Three.js helper draws over the model with depth
            // testing disabled, so use the same overlay behavior here.
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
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
        });
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-skeleton-vertices"),
            size: (MAX_SKELETON_SEGMENTS * VERTICES_PER_BONE * VERTEX_BYTES) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-skeleton-uniforms"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh2motion-skeleton-bind-group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        Ok(Self {
            pipeline,
            vertex_buffer,
            uniform_buffer,
            bind_group,
            bones: Vec::new(),
        })
    }

    pub fn set_segments(
        &mut self,
        segments: &[SkeletonSegment],
        styles: &[SkeletonStyle],
    ) -> Result<(), RendererError> {
        if segments.len() > MAX_SKELETON_SEGMENTS || styles.len() != segments.len() {
            return Err(RendererError::InvalidScene(
                "invalid skeleton geometry/style count".to_owned(),
            ));
        }
        self.bones = segments
            .iter()
            .copied()
            .zip(styles.iter().copied())
            .map(|(segment, style)| (segment, bone_vertices(segment, style)))
            .collect();
        Ok(())
    }

    pub fn draw(&self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, view_proj: Mat4) {
        // With depth disabled, transparent convex shapes must be drawn far to near.
        // Clip-space z/w is monotonic for visible perspective and orthographic points.
        let mut order: Vec<_> = (0..self.bones.len()).collect();
        order.sort_by(|&a, &b| {
            depth_key(&self.bones[b].0, view_proj)
                .total_cmp(&depth_key(&self.bones[a].0, view_proj))
        });
        let mut bytes = Vec::with_capacity(self.bones.len() * VERTICES_PER_BONE * VERTEX_BYTES);
        for index in order {
            for vertex in &self.bones[index].1 {
                for value in vertex {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        if bytes.is_empty() {
            return;
        }
        queue.write_buffer(&self.vertex_buffer, 0, &bytes);
        let uniforms: Vec<u8> = view_proj
            .to_array()
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        queue.write_buffer(&self.uniform_buffer, 0, &uniforms);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..(bytes.len() / VERTEX_BYTES) as u32, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bounded_finite_segments() {
        let good = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(validate_skeleton_segments(&good).unwrap(), [good]);
        assert!(validate_skeleton_segments(&good[..5]).is_err());
        assert!(validate_skeleton_segments(&[f32::NAN, 0.0, 0.0, 1.0, 1.0, 1.0]).is_err());
        let too_many = vec![0.0; 6 * (MAX_SKELETON_SEGMENTS + 1)];
        assert!(validate_skeleton_segments(&too_many).is_err());
    }

    #[test]
    fn exact_template_and_style_contract() {
        let style = [0.1, 0.2, 0.3, 0.4, 0.1];
        let vertices = bone_vertices([0.0, 0.0, 0.0, 0.0, 2.0, 0.0], style);
        assert_eq!(vertices.len(), 24);
        assert_eq!(&vertices[0][..3], &[0.1, 0.2, -0.1]);
        assert_eq!(&vertices[2][..3], &[0.0, 0.0, 0.0]);
        assert_eq!(&vertices[5][..3], &[0.0, 2.0, 0.0]);
        assert_eq!(vertices[5][3..], style[..4]);
        let reversed = bone_vertices([1.0, 2.0, 3.0, 1.0, 0.0, 3.0], style);
        assert!((reversed[5][1]).abs() < 1e-6);
        assert!(bone_vertices([0.0; 6], style).is_empty());
        assert_eq!(validate_skeleton_styles(&style, 1).unwrap(), [style]);
        assert!(validate_skeleton_styles(&style, 2).is_err());
        assert!(validate_skeleton_styles(&[0.0, 1.0, 0.0, f32::NAN, 0.1], 1).is_err());
        assert!(validate_skeleton_styles(&[0.0, 1.0, 0.0, 1.1, 0.1], 1).is_err());
    }

    #[test]
    fn actual_three_octahedral_reference() {
        #[derive(serde::Deserialize)]
        struct Fixture {
            records: Vec<Reference>,
        }
        #[derive(serde::Deserialize)]
        struct Reference {
            segments: SkeletonSegment,
            style: SkeletonStyle,
            vertices: Vec<OverlayVertex>,
        }
        let fixture: Fixture = serde_json::from_str(include_str!(
            "../tests/fixtures/skeleton-overlay-three.json"
        ))
        .unwrap();
        assert_eq!(fixture.records.len(), 8);
        for (index, record) in fixture.records.into_iter().enumerate() {
            let actual = bone_vertices(record.segments, record.style);
            assert_eq!(actual.len(), record.vertices.len(), "case {index}");
            for (vertex_index, (a, b)) in actual.iter().zip(&record.vertices).enumerate() {
                for (field, (a, b)) in a.iter().zip(b).enumerate() {
                    assert!(
                        (a - b).abs() <= 2e-6,
                        "case {index} vertex {vertex_index} field {field}: {a} != {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn shader_keeps_overlay_depth_behavior() {
        assert!(SKELETON_SHADER.contains("vec4f(position, 1.0)"));
        assert!(SKELETON_SHADER.contains("linear_to_srgb(input.color.rgb)"));
    }
}
