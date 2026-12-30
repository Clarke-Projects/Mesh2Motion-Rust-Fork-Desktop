use crate::math::Mat4;
use crate::RendererError;

pub const FLOOR_SIZE: f32 = 180.0;
pub const GRID_DIVISIONS: u32 = 100;
pub const FLOOR_Y: f32 = -0.01;
pub const FLOOR_OPACITY: f32 = 0.7;
// Match Generators.create_grid_helper() defaults from the original app.
pub const DARK_FLOOR_RGB: u32 = 0x4e_4e_7a;
pub const DARK_GRID_RGB: u32 = 0x11_11_55;
pub const LIGHT_FLOOR_RGB: u32 = 0xec_f0_f1;
pub const LIGHT_GRID_RGB: u32 = 0xcc_cc_cc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloorGridSettings {
    pub floor_rgb: u32,
    pub grid_rgb: u32,
    pub visible: bool,
}

impl Default for FloorGridSettings {
    fn default() -> Self {
        Self {
            floor_rgb: DARK_FLOOR_RGB,
            grid_rgb: DARK_GRID_RGB,
            visible: false,
        }
    }
}

impl FloorGridSettings {
    pub fn validate(self) -> Result<(), RendererError> {
        if self.floor_rgb > 0x00ff_ffff || self.grid_rgb > 0x00ff_ffff {
            return Err(RendererError::InvalidConfig(
                "floor and grid colors must be 24-bit RGB values".to_owned(),
            ));
        }
        Ok(())
    }
}

const FLOOR_SHADER: &str = r#"
struct GroundUniforms {
    view_proj: mat4x4f,
    light_view_proj: mat4x4f,
    floor_color: vec4f,
    grid_color: vec4f,
    light_params: vec4f,
};

@group(0) @binding(0) var<uniform> uniforms: GroundUniforms;
@group(0) @binding(1) var shadow_map: texture_depth_2d;

struct VertexIn { @location(0) position: vec3f };
struct VertexOut {
    @builtin(position) position: vec4f,
    @location(0) world_position: vec3f,
};

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    var output: VertexOut;
    output.position = uniforms.view_proj * vec4f(input.position, 1.0);
    output.world_position = input.position;
    return output;
}

fn shadow_visibility(world_position: vec3f) -> f32 {
    if uniforms.light_params.y <= 0.0 { return 1.0; }
    let light_clip = uniforms.light_view_proj * vec4f(world_position, 1.0);
    if light_clip.w <= 0.0 { return 1.0; }
    let light_ndc = light_clip.xyz / light_clip.w;
    let uv = vec2f(light_ndc.x * 0.5 + 0.5, 0.5 - light_ndc.y * 0.5);
    if any(uv < vec2f(0.0)) || any(uv > vec2f(1.0)) ||
       light_ndc.z < 0.0 || light_ndc.z > 1.0 { return 1.0; }
    let dimensions = textureDimensions(shadow_map);
    let center = vec2i(uv * vec2f(dimensions));
    var visible_samples = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let coordinate = clamp(center + vec2i(x, y), vec2i(0), vec2i(dimensions) - vec2i(1));
            if light_ndc.z + -0.0001 <= textureLoad(shadow_map, coordinate, 0) {
                visible_samples += 1.0;
            }
        }
    }
    return mix(1.0, visible_samples / 9.0, clamp(uniforms.light_params.y, 0.0, 1.0));
}

fn linear_to_srgb(value: vec3f) -> vec3f {
    let low = value * 12.92;
    let high = 1.055 * pow(max(value, vec3f(0.0)), vec3f(0.41666)) - 0.055;
    return select(high, low, value <= vec3f(0.0031308));
}

fn aces_filmic(color: vec3f) -> vec3f {
    let input_matrix = mat3x3f(
        vec3f(0.59719, 0.07600, 0.02840),
        vec3f(0.35458, 0.90834, 0.13383),
        vec3f(0.04823, 0.01566, 0.83777),
    );
    let output_matrix = mat3x3f(
        vec3f(1.60475, -0.10208, -0.00327),
        vec3f(-0.53108, 1.10813, -0.07276),
        vec3f(-0.07367, -0.00605, 1.07602),
    );
    let exposed = input_matrix * (color * (2.0 / 0.6));
    let fit_a = exposed * (exposed + vec3f(0.0245786)) - vec3f(0.000090537);
    let fit_b = exposed * (0.983729 * exposed + vec3f(0.4329510)) + vec3f(0.238081);
    return clamp(output_matrix * (fit_a / fit_b), vec3f(0.0), vec3f(1.0));
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4f {
    let base_color = uniforms.floor_color.rgb;
    let grid_color = uniforms.grid_color.rgb;
    let normal = vec3f(0.0, 1.0, 0.0);
    let main_light = normalize(vec3f(-2.0, 2.0, 2.0));
    let backfill_light = normalize(vec3f(2.0, 2.0, -2.0));
    let main_diffuse = max(dot(normal, main_light), 0.0) * uniforms.light_params.x *
        shadow_visibility(input.world_position);
    let backfill_diffuse = max(dot(normal, backfill_light), 0.0) * uniforms.light_params.x * 0.5;
    let irradiance = vec3f(1.2) + vec3f(0.184475) * (main_diffuse + backfill_diffuse);
    // Match the skinned pipeline's Lambert term; the previous unnormalized
    // irradiance made the whole floor/grid several stops too bright.
    let color = base_color * irradiance / 3.14159265;
    let coordinate = input.world_position.xz / (180.0 / 100.0);
    let derivative = max(fwidth(coordinate), vec2f(0.00001));
    let line_distance = abs(fract(coordinate - vec2f(0.5)) - vec2f(0.5)) / derivative;
    let distance = min(line_distance.x, line_distance.y);
    let line = 1.0 - smoothstep(0.65, 1.35, distance);
    // GridHelper lines are unlit in the original app; do not multiply them by
    // the floor light or the extra exposure that made them nearly white.
    let lit_color = linear_to_srgb(mix(aces_filmic(color), aces_filmic(grid_color), line));
    let alpha = mix(uniforms.light_params.z, 1.0, line);
    return vec4f(lit_color, alpha);
}
"#;

fn rgb_linear(color: u32) -> [f32; 4] {
    let channels = [
        ((color >> 16) & 0xff),
        ((color >> 8) & 0xff),
        (color & 0xff),
    ];
    let linear = channels.map(|channel| {
        let value = channel as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    [linear[0], linear[1], linear[2], 1.0]
}

pub struct FloorGrid {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    settings: FloorGridSettings,
}

impl FloorGrid {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
        shadow_view: &wgpu::TextureView,
        settings: FloorGridSettings,
    ) -> Result<Self, RendererError> {
        settings.validate()?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh2motion-floor-grid-shader"),
            source: wgpu::ShaderSource::Wgsl(FLOOR_SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh2motion-floor-grid-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh2motion-floor-grid-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh2motion-floor-grid-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                }],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview: None,
            cache: None,
        });
        let vertices = [
            -FLOOR_SIZE * 0.5,
            FLOOR_Y,
            -FLOOR_SIZE * 0.5,
            FLOOR_SIZE * 0.5,
            FLOOR_Y,
            -FLOOR_SIZE * 0.5,
            FLOOR_SIZE * 0.5,
            FLOOR_Y,
            FLOOR_SIZE * 0.5,
            -FLOOR_SIZE * 0.5,
            FLOOR_Y,
            -FLOOR_SIZE * 0.5,
            FLOOR_SIZE * 0.5,
            FLOOR_Y,
            FLOOR_SIZE * 0.5,
            -FLOOR_SIZE * 0.5,
            FLOOR_Y,
            FLOOR_SIZE * 0.5,
        ];
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-floor-grid-vertices"),
            size: std::mem::size_of_val(&vertices) as u64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: true,
        });
        let vertex_bytes: Vec<u8> = vertices
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        vertex_buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(&vertex_bytes);
        vertex_buffer.unmap();
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-floor-grid-uniforms"),
            size: 176,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh2motion-floor-grid-bind-group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(shadow_view),
                },
            ],
        });
        Ok(Self {
            pipeline,
            vertex_buffer,
            uniform_buffer,
            bind_group,
            settings,
        })
    }

    pub fn set_settings(&mut self, settings: FloorGridSettings) -> Result<(), RendererError> {
        settings.validate()?;
        self.settings = settings;
        Ok(())
    }

    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        light_view_proj: Mat4,
        light_strength: f32,
        shadow_strength: f32,
    ) {
        if !self.settings.visible {
            return;
        }
        let mut uniforms = Vec::with_capacity(44);
        uniforms.extend_from_slice(&view_proj.to_array());
        uniforms.extend_from_slice(&light_view_proj.to_array());
        uniforms.extend_from_slice(&rgb_linear(self.settings.floor_rgb));
        uniforms.extend_from_slice(&rgb_linear(self.settings.grid_rgb));
        uniforms.extend_from_slice(&[light_strength, shadow_strength, FLOOR_OPACITY, 0.0]);
        let bytes: Vec<u8> = uniforms
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        queue.write_buffer(&self.uniform_buffer, 0, &bytes);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_theme_colors_and_floor_dimensions_match_three_environment() {
        let dark = FloorGridSettings::default();
        assert_eq!(dark.floor_rgb, 0x4e_4e_7a);
        assert_eq!(dark.grid_rgb, 0x11_11_55);
        assert_eq!(FLOOR_SIZE, 180.0);
        assert_eq!(GRID_DIVISIONS, 100);
        assert_eq!(FLOOR_Y, -0.01);
        assert_eq!(FLOOR_OPACITY, 0.7);
        assert_eq!(LIGHT_FLOOR_RGB, 0xec_f0_f1);
        assert_eq!(LIGHT_GRID_RGB, 0xcc_cc_cc);
    }

    #[test]
    fn floor_shader_uses_lambert_and_unlit_grid_terms() {
        assert!(
            FLOOR_SHADER.contains("base_color * irradiance / 3.14159265"),
            "floor must use the same 1/PI Lambert term as the skinned material"
        );
        assert!(
            FLOOR_SHADER.contains("mix(aces_filmic(color), aces_filmic(grid_color), line)"),
            "grid lines must not receive the floor light or extra exposure"
        );
    }

    #[test]
    fn floor_grid_rejects_non_rgb_values() {
        assert!(FloorGridSettings {
            floor_rgb: 0x01_00_00_00,
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(FloorGridSettings {
            grid_rgb: 0x01_00_00_00,
            ..Default::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn theme_colors_decode_from_srgb_before_lighting() {
        let light = rgb_linear(LIGHT_GRID_RGB);
        assert!((light[0] - 0.6038).abs() < 0.001);
        let dark = rgb_linear(DARK_FLOOR_RGB);
        assert!((dark[0] - 0.0762).abs() < 0.001);
        assert_eq!(light[3], 1.0);
    }
}
