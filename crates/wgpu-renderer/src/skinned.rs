//! GPU skinning pipeline for the vendored glTF rigs.
//!
//! The shader composes up to four joint matrices per vertex, matching glTF
//! `JOINTS_0`/`WEIGHTS_0`. Joint matrices come from `SkinnedRig::skin_matrices`,
//! so animation data can be supplied by any owner (native loader or frontend
//! bridge) without changing the GPU path.

#[cfg(test)]
#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use crate::floor_grid::FLOOR_Y;
use crate::gltf::{Material, SkinnedRig, Vertex};
use crate::math::Mat4;
use crate::nonordinary_scene::{PreparedDraw, LANE_STRIDE, TAIL_BYTES};
use crate::RendererError;

const MAX_JOINTS: usize = 256;
pub(crate) const SHADOW_MAP_SIZE: u32 = 2048;

fn gltf_cull_mode(double_sided: bool) -> Option<wgpu::Face> {
    if double_sided {
        None
    } else {
        Some(wgpu::Face::Back)
    }
}
pub(crate) const SKINNED_VERTEX_STRIDE: u64 = 136;
const SKINNED_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 13] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Uint16x4, 3 => Float32x4, 4 => Float32x2, 5 => Float32x4, 6 => Float32x2, 7 => Float32x2, 8 => Float32x2, 9 => Float32x2, 10 => Float32x2, 11 => Float32x2, 12 => Float32x4];

const EXPLICIT_LANE_ATTRIBUTES: [wgpu::VertexAttribute; 1] =
    wgpu::vertex_attr_array![13=>Float32x2];

fn explicit_shader(base: &str, shadow: bool) -> String {
    let tail = if shadow {
        "    alpha: vec4f,\n"
    } else {
        "    clearcoat: vec4f,\n"
    };
    let data = format!(
        "{tail}    model: mat4x4f,\n    skin_mode: vec4u,\n    dq_pairs: array<M2mDqPair,256>,\n"
    );
    let base = base.replacen(tail, &data, 1).replacen(
        "struct VertexIn {",
        "struct VertexIn {\n    @location(13) dq_lane: vec2f,",
        1,
    );
    let ordinary="    let skin =\n        uniforms.joints[input.joints.x] * input.weights.x +\n        uniforms.joints[input.joints.y] * input.weights.y +\n        uniforms.joints[input.joints.z] * input.weights.z +\n        uniforms.joints[input.joints.w] * input.weights.w;";
    let replacement = r#"    let j0=uniforms.joints[input.joints.x];
    let j1=uniforms.joints[input.joints.y];
    let j2=uniforms.joints[input.joints.z];
    let j3=uniforms.joints[input.joints.w];
    let mode=uniforms.skin_mode.x;
    var skin:mat4x4f;
    if mode<3u {
        skin=m2m_world_skin(mode,uniforms.model,j0,j1,j2,j3,input.weights);
    }else{
        skin=m2m_dq_world_skin(mode,uniforms.model,j0,j1,j2,j3,
            uniforms.dq_pairs[input.joints.x],uniforms.dq_pairs[input.joints.y],
            uniforms.dq_pairs[input.joints.z],uniforms.dq_pairs[input.joints.w],
            input.weights,input.dq_lane);
    }"#;
    assert!(base.contains(ordinary)); // pinned internal template, never external text
    format!(
        "{}\n{}\n{}",
        base.replacen(ordinary, replacement, 1),
        crate::nonordinary_skin_gpu::SHADER_FN,
        crate::nonordinary_dq_gpu::DQ_SHADER_FN
    )
}
const SHADOW_SHADER: &str = r#"
struct ShadowUniforms {
    view_proj: mat4x4f,
    joints: array<mat4x4f, 256>,
    alpha: vec4f,
};
@group(0) @binding(0) var<uniform> uniforms: ShadowUniforms;
@group(0) @binding(1) var base_color_texture: texture_2d<f32>;
@group(0) @binding(2) var base_color_sampler: sampler;
@group(0) @binding(3) var displacement_map: texture_2d<f32>;
@group(0) @binding(4) var displacement_sampler: sampler;
struct VertexIn {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(10) uv4: vec2f,
    @location(2) joints: vec4u,
    @location(3) weights: vec4f,
    @location(4) uv: vec2f,
    @location(5) color: vec4f,
};
struct ShadowVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) alpha: f32,
};
@vertex
fn vs_shadow(input: VertexIn) -> ShadowVertex {
    let skin =
        uniforms.joints[input.joints.x] * input.weights.x +
        uniforms.joints[input.joints.y] * input.weights.y +
        uniforms.joints[input.joints.z] * input.weights.z +
        uniforms.joints[input.joints.w] * input.weights.w;
    var out: ShadowVertex;
    var world=skin*vec4f(input.position,1.0);
    if uniforms.alpha.w>0.5 {
        let normal=normalize((skin*vec4f(input.normal,0.0)).xyz);
        // Original direct legacy Phong defaults: displacementScale=1, displacementBias=0.
        let height=textureSampleLevel(displacement_map,displacement_sampler,input.uv4,0.0).r;
        world+=vec4f(normal*height,0.0);
    }
    out.position=uniforms.view_proj*world;
    out.uv=input.uv;
    out.alpha=input.color.a;
    return out;
}
@fragment
fn fs_shadow(input: ShadowVertex) {
    let opacity=textureSample(base_color_texture,base_color_sampler,input.uv).a*input.alpha*uniforms.alpha.x;
    if uniforms.alpha.z > 0.5 && opacity < uniforms.alpha.y { discard; }
}
"#;

/// Borrowed draw-only input, distinct from the source loader and animation
/// state. The legacy SkinnedRig still owns all geometry/material buffers.
#[derive(Clone, Copy)]
pub(crate) struct SkinnedDrawInput<'a> {
    pub(crate) vertices: &'a [Vertex],
    pub(crate) indices: &'a [u32],
    pub(crate) material: &'a Material,
    pub(crate) joint_count: usize,
}

impl<'a> From<&'a SkinnedRig> for SkinnedDrawInput<'a> {
    fn from(rig: &'a SkinnedRig) -> Self {
        Self {
            vertices: &rig.vertices,
            indices: &rig.indices,
            material: &rig.material,
            joint_count: rig.joint_count(),
        }
    }
}

pub(crate) fn directional_shadow_view_proj(
    draw: SkinnedDrawInput<'_>,
    skin_matrices: &[[f32; 16]],
) -> Result<Mat4, RendererError> {
    directional_shadow_view_proj_with_morph(draw, skin_matrices, None)
}
pub(crate) fn directional_shadow_view_proj_with_morph(
    draw: SkinnedDrawInput<'_>,
    skin_matrices: &[[f32; 16]],
    morph: Option<(&crate::morph_gpu::MorphRows, &[f32])>,
) -> Result<Mat4, RendererError> {
    if skin_matrices.len() != draw.joint_count || skin_matrices.is_empty() {
        return Err(RendererError::InvalidScene(
            "shadow fit received invalid skin matrix count".to_owned(),
        ));
    }
    if draw.vertices.is_empty() {
        return Err(RendererError::InvalidScene(
            "shadow fit received empty rig geometry".to_owned(),
        ));
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for (index, vertex) in draw.vertices.iter().enumerate() {
        let local = if let Some((rows, weights)) = morph {
            rows.position(index, vertex.position, weights)?
        } else {
            vertex.position
        };
        let mut position = [0.0; 3];
        for influence in 0..4 {
            let weight = vertex.weights[influence];
            let joint = usize::from(vertex.joints[influence]);
            let matrix = skin_matrices.get(joint).ok_or_else(|| {
                RendererError::InvalidScene("vertex references missing shadow joint".to_owned())
            })?;
            let transformed = Mat4::from_array(*matrix).transform_point(local);
            for axis in 0..3 {
                position[axis] += transformed[axis] * weight;
            }
        }
        if position.iter().any(|value| !value.is_finite()) {
            return Err(RendererError::InvalidScene(
                "shadow fit produced a non-finite vertex".to_owned(),
            ));
        }
        for axis in 0..3 {
            min[axis] = min[axis].min(position[axis]);
            max[axis] = max[axis].max(position[axis]);
        }
    }
    // A fixed source displacement range [0,1] along a normalized normal.
    // Conservative shadow fit includes every displaced vertex without assuming
    // the authored sampled height is particular to any camera or animation.
    if draw.material.phong.is_some() && draw.material.pbr_maps[4].is_some() {
        min = min.map(|v| v - 1.);
        max = max.map(|v| v + 1.);
    }
    shadow_projection_from_bounds(min, max)
}

pub(crate) fn shadow_projection_from_bounds(
    min: [f32; 3],
    max: [f32; 3],
) -> Result<Mat4, RendererError> {
    if min
        .iter()
        .zip(max)
        .any(|(a, b)| !a.is_finite() || !b.is_finite() || *a > b)
    {
        return Err(RendererError::InvalidScene("invalid shadow bounds".into()));
    }
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    // Keep the rig-bounds center stable, but fit both the deformed rig and a
    // small ground receiver patch around its footprint into the light frustum.
    let receiver_margin = 1.5;
    let mut radius = 0.1_f32;
    for x in [min[0] - receiver_margin, max[0] + receiver_margin] {
        for y in [min[1].min(FLOOR_Y), max[1]] {
            for z in [min[2] - receiver_margin, max[2] + receiver_margin] {
                let offset = [x - center[0], y - center[1], z - center[2]];
                radius = radius.max(
                    (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt(),
                );
            }
        }
    }
    let extent = radius * 1.1;
    let direction = [-2.0_f32, 2.0, 2.0];
    let direction_length =
        (direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2])
            .sqrt();
    let direction = [
        direction[0] / direction_length,
        direction[1] / direction_length,
        direction[2] / direction_length,
    ];
    let distance = radius * 3.0;
    let eye = [
        center[0] + direction[0] * distance,
        center[1] + direction[1] * distance,
        center[2] + direction[2] * distance,
    ];
    let view = Mat4::look_at(eye, center, [0.0, 1.0, 0.0]).ok_or_else(|| {
        RendererError::InvalidScene("could not fit directional shadow view".to_owned())
    })?;
    let projection =
        Mat4::orthographic(-extent, extent, -extent, extent, radius * 1.5, radius * 4.5)
            .ok_or_else(|| {
                RendererError::InvalidScene(
                    "could not fit directional shadow projection".to_owned(),
                )
            })?;
    Ok(projection.multiply(view))
}

const SKINNED_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4f,
    light_view_proj: mat4x4f,
    joints: array<mat4x4f, 256>,
    base_color_factor: vec4f,
    light_params: vec4f,
    material_params: vec4f,
    emissive_cutoff: vec4f,
    camera_position: vec4f,
    map_params: vec4f,
    dielectric_specular: vec4f,
    dielectric_source: vec4f,
    layer_modes_a: vec4f,
    layer_modes_b: vec4f,
    layer_opacity_a: vec4f,
    layer_opacity_b: vec4f,
    layer_cov_a: vec4f,
    layer_cov_b: vec4f,
    clearcoat: vec4f,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var base_color_texture: texture_2d<f32>;
@group(0) @binding(2) var base_color_sampler: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d;
@group(0) @binding(4) var map0: texture_2d<f32>;
@group(0) @binding(5) var map0_sampler: sampler;
@group(0) @binding(6) var map1: texture_2d<f32>;
@group(0) @binding(7) var map1_sampler: sampler;
@group(0) @binding(8) var map2: texture_2d<f32>;
@group(0) @binding(9) var map2_sampler: sampler;
@group(0) @binding(10) var map3: texture_2d<f32>;
@group(0) @binding(11) var map3_sampler: sampler;
@group(0) @binding(12) var shadow_compare: sampler_comparison;
@group(0) @binding(13) var specular_strength_map: texture_2d<f32>;
@group(0) @binding(14) var specular_strength_sampler: sampler;
@group(0) @binding(15) var specular_color_map: texture_2d<f32>;
@group(0) @binding(16) var specular_color_sampler: sampler;
@group(0) @binding(17) var layer_seven_map: texture_2d<f32>;
@group(0) @binding(18) var layer_seven_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) joints: vec4u,
    @location(3) weights: vec4f,
    @location(4) tex_coord: vec2f,
    @location(5) color: vec4f,
    @location(6) uv0: vec2f,
    @location(7) uv1: vec2f,
    @location(8) uv2: vec2f,
    @location(9) uv3: vec2f,
    @location(10) uv4: vec2f,
    @location(11) uv5: vec2f,
    @location(12) tangent: vec4f,
};

struct VertexOut {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) tex_coord: vec2f,
    @location(2) color: vec4f,
    @location(3) world_position: vec3f,
    @location(4) uv0: vec2f,
    @location(5) uv1: vec2f,
    @location(6) uv2: vec2f,
    @location(7) uv3: vec2f,
    @location(8) tangent: vec4f,
    @location(9) uv4: vec2f,
    @location(10) uv5: vec2f,
};

struct FragmentIn {
    @builtin(position) position: vec4f,
    @location(0) normal: vec3f,
    @location(1) tex_coord: vec2f,
    @location(2) color: vec4f,
    @location(3) world_position: vec3f,
    @location(4) uv0: vec2f,
    @location(5) uv1: vec2f,
    @location(6) uv2: vec2f,
    @location(7) uv3: vec2f,
    @location(8) tangent: vec4f,
    @location(9) uv4: vec2f,
    @location(10) uv5: vec2f,
    @builtin(front_facing) front_facing: bool,
};

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    let skin =
        uniforms.joints[input.joints.x] * input.weights.x +
        uniforms.joints[input.joints.y] * input.weights.y +
        uniforms.joints[input.joints.z] * input.weights.z +
        uniforms.joints[input.joints.w] * input.weights.w;
    var world = skin * vec4f(input.position, 1.0);
    let normal = normalize((skin * vec4f(input.normal, 0.0)).xyz);
    // Three r187 displacementmap_vertex: after skinning, along the skinned
    // normalized object normal. Vertex texture access explicitly uses LOD 0.
    if uniforms.light_params.w>1.5 && uniforms.emissive_cutoff.w>0.5 {
        let height=textureSampleLevel(specular_strength_map,specular_strength_sampler,input.uv4,0.0).r;
        world+=vec4f(normal*height,0.0);
    }
    var output: VertexOut;
    output.position = uniforms.view_proj * world;
    output.normal = normal;
    output.tex_coord = input.tex_coord;
    output.color = input.color;
    output.world_position = world.xyz;
    output.uv0 = input.uv0;
    output.uv1 = input.uv1;
    output.uv2 = input.uv2;
    output.uv3 = input.uv3;
    output.uv4 = input.uv4;
    output.uv5 = input.uv5;
    // The eighth opaque FBX layer uses the otherwise unused tangent lane.
    // No source tangent or PBR normal map is admitted on a layered draw.
    if uniforms.layer_modes_a.x >= 7.0 {
        output.tangent = input.tangent;
    } else {
        output.tangent = vec4f((skin*vec4f(input.tangent.xyz,0.0)).xyz,input.tangent.w);
    }
    return output;
}

fn linear_to_srgb(value: vec3f) -> vec3f {
    let low = value * 12.92;
    let high = 1.055 * pow(max(value, vec3f(0.0)), vec3f(0.41666)) - 0.055;
    return select(high, low, value <= vec3f(0.0031308));
}

fn aces_filmic(color: vec3f) -> vec3f {
    // Match Three.js 0.187.0 ACESFilmicToneMapping (ACES fit, not the
    // commonly substituted Narkowicz approximation).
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
    let fitted = fit_a / fit_b;
    return clamp(output_matrix * fitted, vec3f(0.0), vec3f(1.0));
}

// The original Three r187 PCF route uses a constant receiver depth,
// a five-tap Vogel disk rotated by pixel IGN, and linear hardware depth
// comparison. Receiver-plane extrapolation across triangle boundaries
// introduced discontinuities and could cancel the entire physical bias.
fn shadow_visibility(world_position: vec3f, screen_position: vec2f) -> f32 {
    if uniforms.light_params.z <= 0.0 { return 1.0; }
    let light_clip = uniforms.light_view_proj * vec4f(world_position, 1.0);
    let light_ndc = light_clip.xyz / max(abs(light_clip.w), 0.000001);
    let uv = vec2f(light_ndc.x * 0.5 + 0.5, 0.5 - light_ndc.y * 0.5);
    if light_clip.w <= 0.0 { return 1.0; }
    if any(uv < vec2f(0.0)) || any(uv > vec2f(1.0)) || light_ndc.z < 0.0 || light_ndc.z > 1.0 {
        return 1.0;
    }
    // Preserve the actual authored world-space bias of Three's 0.5..500
    // shadow camera even when our orthographic frustum fits the posed rig.
    let depth_scale = length(vec3f(uniforms.light_view_proj[0].z,
        uniforms.light_view_proj[1].z, uniforms.light_view_proj[2].z));
    let receiver_bias = 0.0001 * (500.0 - 0.5) * depth_scale;
    let receiver_depth = light_ndc.z - receiver_bias;
    let dimensions = vec2f(textureDimensions(shadow_map));
    let noise = fract(52.9829189 * fract(dot(screen_position, vec2f(0.06711056, 0.00583715))));
    let phi = noise * 6.28318530718;
    var visible_samples = 0.0;
    for (var i = 0; i < 5; i = i + 1) {
        let radius = sqrt((f32(i) + 0.5) / 5.0);
        let theta = f32(i) * 2.399963229728653 + phi;
        // Native shadow UVs are top-down (Three's convention is bottom-up).
        let disk = vec2f(cos(theta), -sin(theta)) * radius;
        visible_samples += textureSampleCompareLevel(shadow_map, shadow_compare, uv + disk / dimensions, receiver_depth);
    }
    return mix(1.0, visible_samples * 0.2, clamp(uniforms.light_params.z, 0.0, 1.0));
}

// glTF metallic-roughness direct BRDF: Lambert diffuse plus GGX
// Smith-correlated visibility and Schlick Fresnel, same source scalar
// operands used by MeshStandardMaterial. No model-specific recoloring.
fn pbr_direct(base: vec3f, metallic: f32, roughness: f32, n: vec3f,
    v: vec3f, l: vec3f, irradiance: f32, dielectric: vec4f) -> vec3f {
    let no_l = max(dot(n,l),0.0);
    let no_v = max(dot(n,v),0.0001);
    let half_vector = l+v;
    let h = half_vector/max(length(half_vector),0.000001);
    let no_h = max(dot(n,h),0.0);
    let vo_h = max(dot(v,h),0.0);
    let a = max(roughness,0.0525)*max(roughness,0.0525);
    let a2 = a*a;
    let dterm = no_h*no_h*(a2-1.0)+1.0;
    let distribution = a2 / max(3.14159265*dterm*dterm,0.000001);
    let gv = no_l*sqrt(a2+(1.0-a2)*no_v*no_v);
    let gl = no_v*sqrt(a2+(1.0-a2)*no_l*no_l);
    let visibility = 0.5/max(gv+gl,0.000001);
    let f0 = mix(dielectric.rgb,base,metallic);
    let f90 = mix(dielectric.a,1.0,metallic);
    let fresnel = f0+(vec3f(f90)-f0)*pow(1.0-vo_h,5.0);
    let diffuse = base*(1.0-metallic)/3.14159265;
    return (diffuse+distribution*visibility*fresnel)*no_l*irradiance;
}

// KHR_materials_clearcoat: separate dielectric GGX layer. The layer mixer
// applies Fresnel once, so this lobe contains only distribution/visibility.
fn coat_direct(roughness: f32, n: vec3f, v: vec3f, l: vec3f, irradiance: f32) -> f32 {
    let nl = max(dot(n,l),0.0);
    let nv = max(dot(n,v),0.0001);
    let half_vector = l+v;
    let h = half_vector/max(length(half_vector),0.000001);
    let nh = max(dot(n,h),0.0);
    let a = max(roughness,0.0525)*max(roughness,0.0525);
    let a2 = a*a;
    let dterm = nh*nh*(a2-1.0)+1.0;
    let d = a2 / max(3.14159265*dterm*dterm,0.000001);
    let gv = nl*sqrt(a2+(1.0-a2)*nv*nv);
    let gl = nv*sqrt(a2+(1.0-a2)*nl*nl);
    let vis = 0.5/max(gv+gl,0.000001);
    return d*vis*nl*irradiance;
}

// Installed Three r187 MeshPhongMaterial uses this normalized Blinn-Phong
// direct specular BRDF (bsdfs.glsl.js + lights_phong_pars_fragment.glsl.js).
fn phong_direct(base:vec3f,specular:vec3f,shininess:f32,strength:f32,
    n:vec3f,v:vec3f,l:vec3f,irradiance:f32)->vec3f{
    let no_l=clamp(dot(n,l),0.0,1.0);
    let hv=l+v;
    let h=hv/max(length(hv),0.000001);
    let no_h=clamp(dot(n,h),0.0,1.0);
    let vo_h=clamp(dot(v,h),0.0,1.0);
    let f=exp2((-5.55473*vo_h-6.98316)*vo_h);
    let fresnel=specular*(1.0-f)+vec3f(f);
    var power=1.0;
    if shininess>0.0 {power=pow(no_h,shininess);}
    let distribution=(shininess*0.5+1.0)*power/3.14159265;
    return (base/3.14159265+fresnel*(0.25*distribution*strength))*no_l*irradiance;
}

// Same normalized linear RGB recurrence as the qualified Rust/GLSL FBX layer plan.
fn opaque_layer(b:vec3f,s:vec3f,mode:f32,a:f32)->vec3f{
    switch i32(mode) {
        case 2: { return b*s; }
        case 7: { return min(b,s); }
        case 11: { return max(b,s); }
        case 12: { return vec3f(1.0)-(vec3f(1.0)-b)*(vec3f(1.0)-s); }
        case 22: { return abs(b-s); }
        case 23: { return b+s-2.0*b*s; }
        default: {return mix(b,s,a);}
    }
}
// Bounded straight-alpha coverage (FBX-LAYERED-ALPHA-SOURCE-ORACLE): cov is
// proven upstream (opaque base, straight alpha, modes {0,4} only); the
// effective factor is sampled coverage * authored opacity in common-linear
// RGB. The opaque branch calls the unchanged opaque_layer switch verbatim,
// so the fully opaque family's fragment behavior is exact.
fn cov_layer(b:vec3f,s:vec4f,a:f32)->vec3f{
    return mix(b,s.rgb,s.a*a);
}
fn layered_diffuse(b:vec3f,s:vec4f,mode:f32,a:f32,cov:f32)->vec3f{
    if cov>0.5 {return cov_layer(b,s,a);}
    return opaque_layer(b,s.rgb,mode,a);
}
@fragment
fn fs_main(input: FragmentIn) -> @location(0) vec4f {
    let texel = textureSample(base_color_texture, base_color_sampler, input.tex_coord);
    let mr = textureSample(map0,map0_sampler,input.uv0);
    let map1_sample = textureSample(map1,map1_sampler,input.uv1);
    let tangent_normal = map1_sample.xyz*2.0-1.0;
    let map2_sample = textureSample(map2,map2_sampler,input.uv2);
    let ao = map2_sample.r;
    let emissive_map4 = textureSample(map3,map3_sampler,input.uv3);
    let emissive_map = emissive_map4.rgb;
    // Strength uses the alpha channel in linear storage; the color texture
    // is an sRGB GPU view, so RGB is linear before the authored factors.
    let map4_sample = textureSample(specular_strength_map,specular_strength_sampler,input.uv4);
    let specular_strength = map4_sample.a;
    let specular_color4 = textureSample(specular_color_map,specular_color_sampler,input.uv5);
    let specular_color = specular_color4.rgb;
    var dielectric = uniforms.dielectric_specular;
    if uniforms.light_params.w == 1.0 && uniforms.map_params.w > 0.5 {
        let intensity = uniforms.dielectric_source.a * specular_strength;
        dielectric = vec4f(min(uniforms.dielectric_source.rgb * specular_color,vec3f(1.0))*intensity,intensity);
    }
    let duv0x=dpdx(input.uv0);
    let duv0y=dpdy(input.uv0);
    let dp1 = dpdx(input.world_position);
    let dp2 = dpdy(input.world_position);
    let duv1 = dpdx(input.uv1);
    let duv2 = dpdy(input.uv1);
    var diffuse_sample=texel.rgb;
    let count=uniforms.layer_modes_a.x;
    if count>=1.0 {diffuse_sample=layered_diffuse(diffuse_sample,mr,uniforms.layer_modes_a.y,uniforms.layer_opacity_a.x,uniforms.layer_cov_a.x);}
    if count>=2.0 {diffuse_sample=layered_diffuse(diffuse_sample,map1_sample,uniforms.layer_modes_a.z,uniforms.layer_opacity_a.y,uniforms.layer_cov_a.y);}
    if count>=3.0 {diffuse_sample=layered_diffuse(diffuse_sample,map2_sample,uniforms.layer_modes_a.w,uniforms.layer_opacity_a.z,uniforms.layer_cov_a.z);}
    if count>=4.0 {diffuse_sample=layered_diffuse(diffuse_sample,emissive_map4,uniforms.layer_modes_b.x,uniforms.layer_opacity_a.w,uniforms.layer_cov_a.w);}
    if count>=5.0 {diffuse_sample=layered_diffuse(diffuse_sample,map4_sample,uniforms.layer_modes_b.y,uniforms.layer_opacity_b.x,uniforms.layer_cov_b.x);}
    if count>=6.0 {diffuse_sample=layered_diffuse(diffuse_sample,specular_color4,uniforms.layer_modes_b.z,uniforms.layer_opacity_b.y,uniforms.layer_cov_b.y);}
    if count>=7.0 {
        let last=textureSampleLevel(layer_seven_map,layer_seven_sampler,input.tangent.xy,0.0);
        diffuse_sample=layered_diffuse(diffuse_sample,last,uniforms.layer_modes_b.w,uniforms.layer_opacity_b.z,uniforms.layer_cov_b.z);
    }
    let base = diffuse_sample * input.color.rgb * uniforms.base_color_factor.rgb;
    // Private Paint display: MeshBasicMaterial's unlit linear heat color
    // converted to the native sRGB-encoded target and alpha-composited over
    // opaque black. This is not an authored material or export path.
    if uniforms.light_params.w == 1.0 && uniforms.material_params.z > 1.5 {
        return vec4f(linear_to_srgb(base)*input.color.a,1.0);
    }
    // SceneEnvironmentManager defaults to dark theme, whose light strength is
    // 10: AmbientLight(white, 1.2), DirectionalLight(#777, 10), and a #777
    // backfill at half strength. #777 converts from sRGB to linear 0.184475.
    let main_light = normalize(vec3f(-2.0, 2.0, 2.0));
    let backfill_light = normalize(vec3f(2.0, 2.0, -2.0));
    let light_strength = uniforms.light_params.x;
    var normal = normalize(input.normal);
    // glTF requires back-face normals to be reversed for double-sided
    // materials. Keep single-sided material normals unchanged.
    if uniforms.light_params.y > 0.5 && !input.front_facing {
        normal = -normal;
    }
    let coat_normal = normal;
    // Derivative cotangent frame handles source UVs even without explicit tangents.
    if uniforms.map_params.z > 0.5 {
        let q1 = cross(dp2,normal);
        let q2 = cross(normal,dp1);
        var t = q1*duv1.x+q2*duv2.x;
        var b = q1*duv1.y+q2*duv2.y;
        // Prefer the actual authored tangent and handedness over the
        // derivative reconstruction. Orthogonalize after skinning.
        var authored=false;
        if abs(input.tangent.w)>0.5 {
            let axis=input.tangent.xyz-normal*dot(normal,input.tangent.xyz);
            if length(axis)>0.000001 {
                t=normalize(axis);
                b=cross(normal,t)*sign(input.tangent.w);
                authored=true;
            }
        }
        if uniforms.light_params.w > 1.5 {
            let face=select(-1.0,1.0,input.front_facing);
            if authored {
                // The authored axes have no screen/UV derivative sign to
                // correct. B already uses the face-adjusted normal above.
                t=t*face;
            } else {
                t=t*(-face);
                b=b*face;
            }
        }
        let extent = max(dot(t,t),dot(b,b));
        if extent > 0.000000000001 {
            let frame = mat3x3f(t*inverseSqrt(extent),b*inverseSqrt(extent),normal);
            let scaled = vec3f(tangent_normal.xy*uniforms.map_params.x,tangent_normal.z);
            let mapped = frame*scaled;
            if length(mapped) > 0.000001 { normal = normalize(mapped); }
        }
    }
    // Three r187 bumpmap_pars_fragment.glsl.js: forward height
    // differences from the authored scalar map, geometric normal, and
    // normalized screen-position derivatives. NormalMap has precedence.
    if uniforms.light_params.w>1.5 && uniforms.map_params.z<0.5 && uniforms.material_params.z>0.5{
        let scale=uniforms.material_params.y;
        let h=mr.r*scale;
        let dx=textureSampleGrad(map0,map0_sampler,input.uv0+duv0x,duv0x,duv0y).r*scale-h;
        let dy=textureSampleGrad(map0,map0_sampler,input.uv0+duv0y,duv0x,duv0y).r*scale-h;
        let sx=dp1/max(length(dp1),0.000001);
        let sy=dp2/max(length(dp2),0.000001);
        let r1=cross(sy,normal);let r2=cross(normal,sx);
        let face=select(-1.0,1.0,input.front_facing);
        let det=dot(sx,r1)*face;
        let gradient=sign(det)*(dx*r1+dy*r2);
        let mapped=abs(det)*normal-gradient;
        if length(mapped)>0.000001{normal=normalize(mapped);}
    }
    let shadow = shadow_visibility(input.world_position, input.position.xy);
    let main_diffuse = max(dot(normal, main_light), 0.0) * light_strength * shadow;
    let backfill_diffuse = max(dot(normal, backfill_light), 0.0) * light_strength * 0.5;
    let irradiance = vec3f(1.2) + vec3f(0.184475) * (main_diffuse + backfill_diffuse);
    var lit = base * irradiance / 3.14159265;
    var alpha = texel.a * input.color.a * uniforms.base_color_factor.a;
    if uniforms.light_params.w > 1.5 {
        if uniforms.material_params.w>0.5{alpha*=emissive_map.g;}
        let view_vector=uniforms.camera_position.xyz-input.world_position;
        let v=view_vector/max(length(view_vector),0.000001);
        let spec=uniforms.dielectric_specular.rgb;
        let strength=select(1.0,specular_color.r,uniforms.map_params.w>0.5);
        let ambient=base*1.2/3.14159265*mix(1.0,ao,uniforms.map_params.y);
        if uniforms.light_params.w>2.5 {
            // Three MeshLambertMaterial: no direct specular, even at grazing.
            lit=ambient+base*(0.184475*(main_diffuse+backfill_diffuse))/3.14159265
                +uniforms.emissive_cutoff.xyz;
        } else {
            lit=ambient+phong_direct(base,spec,uniforms.material_params.x,strength,normal,v,main_light,
                0.184475*light_strength*shadow)
                +phong_direct(base,spec,uniforms.material_params.x,strength,normal,v,backfill_light,
                0.184475*light_strength*0.5)+uniforms.emissive_cutoff.xyz;
        }
    } else if uniforms.light_params.w > 0.5 {
        let metallic = uniforms.material_params.x*mr.b;
        let roughness = uniforms.material_params.y*mr.g;
        let unlit = uniforms.material_params.z > 0.5;
        let alpha_mode = uniforms.material_params.w;
        if alpha_mode < 0.5 { alpha = 1.0; }
        else if alpha_mode < 1.5 {
            if alpha < uniforms.emissive_cutoff.w { discard; }
            alpha = 1.0;
        }
        if unlit { return vec4f(linear_to_srgb(base),alpha); }
        let view_vector = uniforms.camera_position.xyz-input.world_position;
        let v = view_vector/max(length(view_vector),0.000001);
        let ambient = base*(1.0-metallic)*1.2/3.14159265*mix(1.0,ao,uniforms.map_params.y);
        lit = ambient + pbr_direct(base,metallic,roughness,normal,v,main_light,
            0.184475*light_strength*shadow,dielectric)
            + pbr_direct(base,metallic,roughness,normal,v,backfill_light,
            0.184475*light_strength*0.5,dielectric)
            + uniforms.emissive_cutoff.xyz*emissive_map;
        if uniforms.clearcoat.x > 0.0 {
            // Fixed coating IOR 1.5, independent of the base IOR/specular.
            let nv = clamp(abs(dot(v,coat_normal)),0.0,1.0);
            let fresnel = 0.04+0.96*pow(1.0-nv,5.0);
            let weight = uniforms.clearcoat.x*fresnel;
            let coat_lit = coat_direct(uniforms.clearcoat.y,coat_normal,v,main_light,
                0.184475*light_strength*shadow)
                + coat_direct(uniforms.clearcoat.y,coat_normal,v,backfill_light,
                    0.184475*light_strength*0.5);
            // Coat sits above base direct/ambient and emission alike.
            lit = lit*(1.0-weight)+vec3f(coat_lit*weight);
        }
    }
    let mapped = aces_filmic(lit);
    return vec4f(linear_to_srgb(mapped), alpha);
}

@fragment
fn fs_weight_heat_wire() -> @location(0) vec4f {
    // Installed MeshBasicMaterial #8a8a8a, opacity .25.
    return vec4f(138.0/255.0,138.0/255.0,138.0/255.0,0.25);
}
@fragment
fn fs_weight_index_wire() -> @location(0) vec4f {
    // Installed pre-bind topology material #337baa, opacity .2.
    return vec4f(51.0/255.0,123.0/255.0,170.0/255.0,0.2);
}
"#;

/// A GPU-resident skinned mesh. Owns its vertex/index/uniform buffers.
pub struct SkinnedMesh {
    pipeline: wgpu::RenderPipeline,
    wireframe_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    explicit_lane: Option<wgpu::Buffer>,
    cloth_lane: Option<wgpu::Buffer>,
    morph: Option<crate::morph_gpu::GpuMorph>,
    index_buffer: wgpu::Buffer,
    line_index_buffer: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    shadow_uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    shadow_bind_group: wgpu::BindGroup,
    _shadow_texture: Option<wgpu::Texture>,
    shadow_view: Option<wgpu::TextureView>,
    _base_color_texture: wgpu::Texture,
    _base_color_sampler: wgpu::Sampler,
    _pbr_resources: Vec<(wgpu::Texture, wgpu::TextureView, wgpu::Sampler)>,
    map_params: [f32; 4],
    layer_params: [[f32; 4]; 4],
    cov_params: [[f32; 4]; 2],
    blend: bool,
    blend_centroid: Vec<[f32; 4]>,
    base_color_factor: [f32; 4],
    pbr: Option<crate::gltf::PbrMaterial>,
    phong: Option<crate::gltf::PhongMaterial>,
    phong_role_flags: [f32; 3],
    camera_position: [f32; 3],
    double_sided: bool,
    light_strength: f32,
    shadow_strength: f32,
    index_count: u32,
    line_index_count: u32,
    joint_count: usize,
    wireframe: bool,
}

enum DrawVariant<'a> {
    Ordinary,
    Cloth,
    Explicit,
    Morph(&'a crate::morph_gpu::MorphRows),
}

impl SkinnedMesh {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        rig: &SkinnedRig,
        samples: u32,
    ) -> Result<Self, RendererError> {
        Self::new_draw(device, queue, format, rig.into(), samples)
    }

    pub(crate) fn new_draw(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        draw: SkinnedDrawInput<'_>,
        samples: u32,
    ) -> Result<Self, RendererError> {
        Self::new_draw_shared_shadow(device, queue, format, draw, samples, None)
    }
    pub(crate) fn new_draw_shared_shadow(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        draw: SkinnedDrawInput<'_>,
        samples: u32,
        shared_shadow: Option<&wgpu::TextureView>,
    ) -> Result<Self, RendererError> {
        Self::new_draw_variant(
            device,
            queue,
            format,
            draw,
            samples,
            shared_shadow,
            DrawVariant::Ordinary,
        )
    }
    pub(crate) fn new_explicit_draw(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        draw: SkinnedDrawInput<'_>,
        samples: u32,
        shared_shadow: Option<&wgpu::TextureView>,
    ) -> Result<Self, RendererError> {
        Self::new_draw_variant(
            device,
            queue,
            format,
            draw,
            samples,
            shared_shadow,
            DrawVariant::Explicit,
        )
    }
    pub(crate) fn new_morph_draw(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        draw: SkinnedDrawInput<'_>,
        samples: u32,
        shared_shadow: Option<&wgpu::TextureView>,
        morph: &crate::morph_gpu::MorphRows,
    ) -> Result<Self, RendererError> {
        Self::new_draw_variant(
            device,
            queue,
            format,
            draw,
            samples,
            shared_shadow,
            DrawVariant::Morph(morph),
        )
    }
    pub(crate) fn new_cloth_draw(device:&wgpu::Device,queue:&wgpu::Queue,format:wgpu::TextureFormat,draw:SkinnedDrawInput<'_>,samples:u32)->Result<Self,RendererError>{
        Self::new_draw_variant(device,queue,format,draw,samples,None,DrawVariant::Cloth)
    }
    fn new_draw_variant(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        draw: SkinnedDrawInput<'_>,
        samples: u32,
        shared_shadow: Option<&wgpu::TextureView>,
        variant: DrawVariant<'_>,
    ) -> Result<Self, RendererError> {
        let explicit = matches!(variant, DrawVariant::Explicit);
        let cloth = matches!(variant, DrawVariant::Cloth);
        let rows = if let DrawVariant::Morph(rows) = variant {
            Some(rows)
        } else {
            None
        };
        if rows.is_some_and(|m| m.deltas.len() != m.slots * draw.vertices.len()) {
            return Err(RendererError::InvalidScene(
                "Morph draw vertex identity".into(),
            ));
        }
        let morph = rows
            .map(|m| crate::morph_gpu::GpuMorph::new(device, m))
            .transpose()?;

        if draw.joint_count > MAX_JOINTS {
            return Err(RendererError::InvalidScene(format!(
                "{} joints exceeds {MAX_JOINTS}",
                draw.joint_count
            )));
        }
        let limits = device.limits();
        if limits.max_vertex_attributes < 13
            || u64::from(limits.max_vertex_buffer_array_stride) < SKINNED_VERTEX_STRIDE
            || limits.max_inter_stage_shader_components < 28
            || limits.max_sampled_textures_per_shader_stage < 8
            || limits.max_samplers_per_shader_stage < 8
            || limits.max_bindings_per_bind_group < 17
        {
            return Err(RendererError::InvalidScene(
                "GPU limits cannot represent six independent PBR texture roles".into(),
            ));
        }
        let ordinary_main_bytes = (((2 + MAX_JOINTS) * 16 + 60) * 4) as u64;
        if ordinary_main_bytes > u64::from(limits.max_uniform_buffer_binding_size)
            || ordinary_main_bytes > limits.max_buffer_size
        {
            return Err(RendererError::InvalidScene("GPU uniform limit cannot represent native PBR clearcoat".into()));
        }
        if draw.material.pbr.is_some_and(|p| {
            p.clearcoat.iter().any(|v| !(0. ..=1.).contains(v))
                || (p.clearcoat[0] != 0. && p.unlit)
        }) {
            return Err(RendererError::InvalidScene("Invalid native clearcoat operands or unlit combination".into()));
        }
        if cloth && (limits.max_vertex_attributes<16 || limits.max_vertex_buffers<2 || draw.vertices.len() as u64 * crate::cloth_preview::STRIDE > limits.max_buffer_size) { return Err(RendererError::InvalidScene("PRIVATE_CLOTH: actual GPU limits reject override lane".into())); }
        if explicit {
            let main = ordinary_main_bytes + TAIL_BYTES as u64;
            let shadow = (((1 + MAX_JOINTS) * 16 + 4) * 4 + TAIL_BYTES) as u64;
            if limits.max_vertex_attributes < 14
                || limits.max_vertex_buffers < 2
                || main > u64::from(limits.max_uniform_buffer_binding_size)
                || shadow > u64::from(limits.max_uniform_buffer_binding_size)
                || main > limits.max_buffer_size
                || shadow > limits.max_buffer_size
                || (draw.vertices.len() as u64) * LANE_STRIDE > limits.max_buffer_size
                || (draw.vertices.len() as u64) * SKINNED_VERTEX_STRIDE > limits.max_buffer_size
                || (draw.indices.len() as u64) * 8 > limits.max_buffer_size
                || SHADOW_MAP_SIZE > limits.max_texture_dimension_2d
                || draw.material.base_color_texture.as_ref().is_some_and(|t| {
                    t.width > limits.max_texture_dimension_2d
                        || t.height > limits.max_texture_dimension_2d
                })
            {
                return Err(RendererError::InvalidScene(
                    "FBX_NONORDINARY_GPU: explicit layout exceeds actual GPU limits".into(),
                ));
            }
        }
        let layers = &draw.material.opaque_layers;
        let mut layer_params = [[0.; 4]; 4];
        let mut cov_params = [[0.; 4]; 2];
        if !layers.is_empty() {
            use m2m_scene_render_plan::layered_glsl::{
                opaque_mode_requires_full_opacity, opaque_mode_supported,
            };
            let opaque_geometry = |t: &crate::gltf::MaterialTexture| {
                !t.sampler.use_mips
                    && t.width > 0
                    && t.height > 0
                    && t.width <= limits.max_texture_dimension_2d
                    && t.height <= limits.max_texture_dimension_2d
                    && (t.width as usize)
                        .checked_mul(t.height as usize)
                        .and_then(|n| n.checked_mul(4))
                        == Some(t.rgba.len())
            };
            let opaque = |t: &crate::gltf::MaterialTexture| {
                opaque_geometry(t) && t.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255)
            };
            if layers.len() > 7
                || draw.material.pbr.is_some()
                || draw.material.pbr_maps.iter().any(Option::is_some)
                || draw.material.base_color_factor[3] != 1.
                || !draw
                    .material
                    .base_color_texture
                    .as_ref()
                    .is_some_and(opaque)
            {
                return Err(RendererError::InvalidScene("FBX layered preview needs opaque bottom and up to seven additional layers, without PBR maps".into()));
            }
            if layers.iter().any(|l| l.coverage) && layers.iter().any(|l| !matches!(l.mode, 0 | 4)) {
                return Err(RendererError::InvalidScene("FBX coverage composition requires source-over modes".into()));
            }
            layer_params[0][0] = layers.len() as f32;
            for (i, l) in layers.iter().enumerate() {
                // Bounded varying-alpha subset: a coverage-proven layer may
                // carry varying straight alpha, but only in source-over modes
                // {0,4}; every non-coverage layer keeps the exact opaque proof.
                if l.coverage && !matches!(l.mode, 0 | 4) {
                    return Err(RendererError::InvalidScene(
                        "FBX coverage layer requires source-over modes".into(),
                    ));
                }
                if !opaque_mode_supported(l.mode)
                    || !(0. ..=1.).contains(&l.opacity)
                    || (opaque_mode_requires_full_opacity(l.mode) && l.opacity != 1.)
                    || (!l.coverage && !opaque(&l.texture))
                    || (l.coverage && !opaque_geometry(&l.texture))
                    || l.texture.width > limits.max_texture_dimension_2d
                    || l.texture.height > limits.max_texture_dimension_2d
                {
                    return Err(RendererError::InvalidScene(
                        "FBX unqualified opaque layer mode/coverage or resource".into(),
                    ));
                }
                if l.coverage {
                    cov_params[i / 4][i % 4] = 1.;
                }
                if i < 3 {
                    layer_params[0][i + 1] = l.mode as f32;
                } else {
                    layer_params[1][i - 3] = l.mode as f32;
                }
                layer_params[2 + i / 4][i % 4] = l.opacity;
            }
        }
        let specular_slots = [
            draw.material.pbr_maps[4].is_some(),
            draw.material.pbr_maps[5].is_some(),
        ];
        let phong = draw.material.phong;
        if let Some(p) = phong {
            if draw.material.pbr.is_some()
                || p.specular
                    .iter()
                    .chain(&p.emissive)
                    .chain([&p.shininess])
                    .any(|v| !v.is_finite())
                || p.shininess < 0.
                || !p.bump_scale.is_finite()
            {
                return Err(RendererError::InvalidScene(
                    "Invalid legacy Phong source roles or operands".into(),
                ));
            }
        }
        if phong.is_none()
            && draw
                .material
                .pbr
                .map_or([false; 2], |p| p.source_specular_maps)
                != specular_slots
        {
            return Err(RendererError::InvalidScene(
                "Source specular map presence does not match GPU slots".into(),
            ));
        }
        let index_preview=draw.material.pbr.is_some_and(|p|p.weight_index_preview);
        let heat = draw.material.pbr.is_some_and(|p| p.weight_heat_preview || p.weight_index_preview);
        if heat && (phong.is_some() || draw.material.pbr.is_some_and(|p| !p.unlit || p.alpha != m2m_scene::AlphaMode::Opaque)
            || draw.material.base_color_texture.is_some() || draw.material.pbr_maps.iter().any(Option::is_some)
            || !draw.material.opaque_layers.is_empty()) {
            return Err(RendererError::InvalidScene("Weight heat is an isolated opaque unlit editor preview".into()));
        }
        let blend = draw
            .material
            .pbr
            .is_some_and(|p| p.alpha == m2m_scene::AlphaMode::Blend)
            || (phong.is_some()
                && (draw.material.base_color_factor[3] < 1.
                    || draw.material.pbr_maps[3].is_some()));
        let masked = draw
            .material
            .pbr
            .is_some_and(|p| matches!(p.alpha, m2m_scene::AlphaMode::Mask { .. }));
        // Skin-weighted centroid coefficients permit per-frame depth sorting
        // without walking every vertex each frame.
        let mut blend_centroid = vec![[0.; 4]; draw.joint_count];
        if blend {
            let count = draw.vertices.len().max(1) as f32;
            for v in draw.vertices {
                for (id, w) in v.joints.into_iter().zip(v.weights) {
                    if w == 0. {
                        continue;
                    }
                    let c = blend_centroid.get_mut(id as usize).ok_or_else(|| {
                        RendererError::InvalidScene(
                            "Transparent primitive joint out of bounds".into(),
                        )
                    })?;
                    for (dst, x) in
                        c.iter_mut()
                            .zip([v.position[0], v.position[1], v.position[2], 1.])
                    {
                        *dst += x * w / count;
                    }
                }
            }
        }
        // position(12) + normal(12) + joints(8) + weights(16) + UV(8) + color(16) + six role UVs(48) + tangent(16) = 136 bytes.
        let mut vertices: Vec<u8> =
            Vec::with_capacity(draw.vertices.len() * SKINNED_VERTEX_STRIDE as usize);
        for vertex in draw.vertices {
            for value in vertex.position {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
            for value in vertex.normal {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
            for joint in vertex.joints {
                vertices.extend_from_slice(&joint.to_le_bytes());
            }
            for value in vertex.weights {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
            for value in vertex.tex_coord {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
            for value in vertex.color {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
            for value in vertex.pbr_uv.into_iter().flatten() {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
            for value in vertex.tangent {
                vertices.extend_from_slice(&value.to_le_bytes());
            }
        }
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-rig-vertices"),
            size: vertices.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        vertex_buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(&vertices);
        vertex_buffer.unmap();
        let explicit_lane = explicit.then(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh2motion-explicit-mode-vertex-lane"),
                size: draw.vertices.len() as u64 * LANE_STRIDE,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        // Zero-initialized override mask. A separate private lane is present
        // only on explicit cloth draws; ordinary pipelines remain unchanged.
        let cloth_lane=cloth.then(||device.create_buffer(&wgpu::BufferDescriptor{label:Some("private cloth world vertex lane"),size:draw.vertices.len() as u64*crate::cloth_preview::STRIDE,usage:wgpu::BufferUsages::VERTEX|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false}));
        let mut vertex_layouts = vec![wgpu::VertexBufferLayout {
            array_stride: SKINNED_VERTEX_STRIDE,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &SKINNED_VERTEX_ATTRIBUTES,
        }];
        if explicit {
            vertex_layouts.push(wgpu::VertexBufferLayout {
                array_stride: LANE_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &EXPLICIT_LANE_ATTRIBUTES,
            });
        }

        if cloth {vertex_layouts.push(wgpu::VertexBufferLayout{array_stride:crate::cloth_preview::STRIDE,step_mode:wgpu::VertexStepMode::Vertex,attributes:&crate::cloth_preview::ATTRIBUTES});}
        let mut indices = Vec::with_capacity(draw.indices.len() * 4);
        for index in draw.indices {
            indices.extend_from_slice(&index.to_le_bytes());
        }
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-rig-indices"),
            size: indices.len() as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        index_buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(&indices);
        index_buffer.unmap();

        // Deduplicated triangle edges for the native wireframe topology.
        let mut edge_keys = std::collections::HashSet::with_capacity(draw.indices.len());
        let (triangles, _) = draw.indices.as_chunks::<3>();
        for triangle in triangles {
            for (first, second) in [
                (triangle[0], triangle[1]),
                (triangle[1], triangle[2]),
                (triangle[2], triangle[0]),
            ] {
                if first != second {
                    edge_keys.insert((first.min(second), first.max(second)));
                }
            }
        }
        let mut edge_keys: Vec<_> = edge_keys.into_iter().collect();
        edge_keys.sort_unstable();
        let mut line_indices = Vec::with_capacity(edge_keys.len() * 8);
        for (first, second) in edge_keys {
            line_indices.extend_from_slice(&first.to_le_bytes());
            line_indices.extend_from_slice(&second.to_le_bytes());
        }
        let line_index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-rig-wireframe-indices"),
            size: line_indices.len() as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        line_index_buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(&line_indices);
        line_index_buffer.unmap();

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-rig-uniforms"),
            size: (((2 + MAX_JOINTS) * 16 + 60) * 4 + if explicit { TAIL_BYTES } else { 0 }) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh2motion-shadow-uniforms"),
            size: (((1 + MAX_JOINTS) * 16 + 4) * 4 + if explicit { TAIL_BYTES } else { 0 }) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_texture = shared_shadow.is_none().then(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mesh2motion-directional-shadow-map"),
                size: wgpu::Extent3d {
                    width: SHADOW_MAP_SIZE,
                    height: SHADOW_MAP_SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        });
        let shadow_view = shadow_texture
            .as_ref()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()));
        let bound_shadow = shared_shadow
            .or(shadow_view.as_ref())
            .ok_or_else(|| RendererError::Device("missing shared shadow".into()))?;
        let mip_chain = draw
            .material
            .base_color_texture
            .as_ref()
            .map(|texture| texture.mip_chain())
            .unwrap_or_else(|| vec![(1, 1, vec![255, 255, 255, 255])]);
        let (texture_width, texture_height, _) = &mip_chain[0];
        let base_color_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mesh2motion-base-color-texture"),
            size: wgpu::Extent3d {
                width: *texture_width,
                height: *texture_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_chain.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (mip_level, (width, height, rgba)) in mip_chain.iter().enumerate() {
            queue.write_texture(
                wgpu::ImageCopyTexture {
                    texture: &base_color_texture,
                    mip_level: mip_level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(*height),
                },
                wgpu::Extent3d {
                    width: *width,
                    height: *height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let base_color_view =
            base_color_texture.create_view(&wgpu::TextureViewDescriptor::default());
        use crate::{TextureFilter, TextureWrap};
        let sampler = draw
            .material
            .base_color_texture
            .as_ref()
            .map(|t| t.sampler)
            .unwrap_or_default();
        let wrap = |v| match v {
            TextureWrap::Repeat => wgpu::AddressMode::Repeat,
            TextureWrap::Clamp => wgpu::AddressMode::ClampToEdge,
            TextureWrap::Mirror => wgpu::AddressMode::MirrorRepeat,
        };
        let filter = |v| match v {
            TextureFilter::Nearest => wgpu::FilterMode::Nearest,
            TextureFilter::Linear => wgpu::FilterMode::Linear,
        };
        let base_color_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mesh2motion-base-color-sampler"),
            address_mode_u: wrap(sampler.wrap_u),
            address_mode_v: wrap(sampler.wrap_v),
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: filter(sampler.mag),
            min_filter: filter(sampler.min),
            mipmap_filter: filter(sampler.mip),
            lod_max_clamp: if sampler.use_mips { 32. } else { 0. },
            ..Default::default()
        });
        let mut pbr_resources = Vec::new();
        for (i, pbr_map) in draw
            .material
            .pbr_maps
            .iter()
            .chain(std::iter::once(&None))
            .enumerate()
        {
            let map = if layers.is_empty() {
                pbr_map.as_ref()
            } else {
                layers.get(i).map(|l| &l.texture)
            };
            let srgb = !layers.is_empty() || i == 5 || (i == 3 && phong.is_none());
            let levels = map
                .map(|t| t.mip_chain_with_color_space(srgb))
                .unwrap_or_else(|| vec![(1, 1, vec![255; 4])]);
            let (width, height, _) = &levels[0];
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mesh2motion-pbr-texture"),
                size: wgpu::Extent3d {
                    width: *width,
                    height: *height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels.len() as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if srgb {
                    wgpu::TextureFormat::Rgba8UnormSrgb
                } else {
                    wgpu::TextureFormat::Rgba8Unorm
                },
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            for (level, (w, h, rgba)) in levels.iter().enumerate() {
                queue.write_texture(
                    wgpu::ImageCopyTexture {
                        texture: &texture,
                        mip_level: level as u32,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    rgba,
                    wgpu::ImageDataLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(*h),
                    },
                    wgpu::Extent3d {
                        width: *w,
                        height: *h,
                        depth_or_array_layers: 1,
                    },
                );
            }
            let view = texture.create_view(&Default::default());
            let s = map.map(|v| v.sampler).unwrap_or_default();
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("mesh2motion-pbr-sampler"),
                address_mode_u: wrap(s.wrap_u),
                address_mode_v: wrap(s.wrap_v),
                mag_filter: filter(s.mag),
                min_filter: filter(s.min),
                mipmap_filter: filter(s.mip),
                lod_max_clamp: if s.use_mips { 32. } else { 0. },
                ..Default::default()
            });
            pbr_resources.push((texture, view, sampler));
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh2motion-skinned"),
            source: wgpu::ShaderSource::Wgsl(if explicit {
                explicit_shader(SKINNED_SHADER, false).into()
            } else if cloth {
                crate::cloth_preview::shader(SKINNED_SHADER,false).into()
            } else if morph.is_some() {
                crate::morph_gpu::shader(SKINNED_SHADER, false).into()
            } else {
                SKINNED_SHADER.into()
            }),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh2motion-rig-uniform-layout"),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 14,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 15,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 16,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 17,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 18,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let mut main_layouts = vec![&bind_group_layout];
        if let Some(m) = &morph {
            main_layouts.push(&m.layout)
        }
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh2motion-rig-pipeline-layout"),
            bind_group_layouts: &main_layouts,
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh2motion-rig-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &vertex_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: gltf_cull_mode(draw.material.double_sided),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: !blend || phong.is_some(),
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
        });
        let wireframe_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh2motion-rig-wireframe-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &vertex_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: if index_preview { "fs_weight_index_wire" } else if heat { "fs_weight_heat_wire" } else { "fs_main" },
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: (blend || heat).then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: false,
                depth_compare: if heat { wgpu::CompareFunction::LessEqual } else { wgpu::CompareFunction::Always },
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
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh2motion-skinned-shadow"),
            source: wgpu::ShaderSource::Wgsl(if explicit {
                explicit_shader(SHADOW_SHADER, true).into()
            } else if cloth {
                crate::cloth_preview::shader(SHADOW_SHADER,true).into()
            } else if morph.is_some() {
                crate::morph_gpu::shader(SHADOW_SHADER, true).into()
            } else {
                SHADOW_SHADER.into()
            }),
        });
        let shadow_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("mesh2motion-shadow-uniform-layout"),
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
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let mut shadow_layouts = vec![&shadow_bind_group_layout];
        if let Some(m) = &morph {
            shadow_layouts.push(&m.layout)
        }
        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("mesh2motion-shadow-pipeline-layout"),
                bind_group_layouts: &shadow_layouts,
                push_constant_ranges: &[],
            });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh2motion-shadow-pipeline"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: "vs_shadow",
                buffers: &vertex_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: masked.then_some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: "fs_shadow",
                targets: &[],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: if draw.material.double_sided {
                    None
                } else {
                    Some(wgpu::Face::Front)
                },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let shadow_compare = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mesh2motion-shadow-linear-comparison"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh2motion-rig-uniforms"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&base_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&base_color_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(bound_shadow),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[0].1),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[0].2),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[1].1),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[1].2),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[2].1),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[2].2),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[3].1),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[3].2),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::Sampler(&shadow_compare),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[4].1),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[4].2),
                },
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[5].1),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[5].2),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[6].1),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[6].2),
                },
            ],
        });
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh2motion-shadow-uniforms"),
            layout: &shadow_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: shadow_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&base_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&base_color_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&pbr_resources[4].1),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&pbr_resources[4].2),
                },
            ],
        });
        Ok(Self {
            pipeline,
            wireframe_pipeline,
            shadow_pipeline,
            vertex_buffer,
            explicit_lane,
            cloth_lane,
            morph,
            index_buffer,
            line_index_buffer,
            uniform_buffer,
            shadow_uniform_buffer,
            bind_group,
            shadow_bind_group,
            _shadow_texture: shadow_texture,
            shadow_view,
            _base_color_texture: base_color_texture,
            _base_color_sampler: base_color_sampler,
            _pbr_resources: pbr_resources,
            blend,
            blend_centroid,
            layer_params,
            cov_params,
            map_params: draw.material.pbr.map_or_else(
                || {
                    if phong.is_some() {
                        [
                            1.,
                            if draw.material.pbr_maps[2].is_some() {
                                1.
                            } else {
                                0.
                            },
                            if draw.material.pbr_maps[1].is_some() {
                                1.
                            } else {
                                0.
                            },
                            if draw.material.pbr_maps[5].is_some() {
                                1.
                            } else {
                                0.
                            },
                        ]
                    } else {
                        [0.; 4]
                    }
                },
                |p| {
                    [
                        p.normal_scale,
                        p.occlusion_strength,
                        if draw.material.pbr_maps[1].is_some() {
                            1.
                        } else {
                            0.
                        },
                        if p.source_specular_maps.iter().any(|v| *v) {
                            1.
                        } else {
                            0.
                        },
                    ]
                },
            ),

            base_color_factor: draw.material.base_color_factor,
            pbr: draw.material.pbr,
            phong,
            phong_role_flags: [
                if phong.is_some() && draw.material.pbr_maps[0].is_some() {
                    1.
                } else {
                    0.
                },
                if phong.is_some() && draw.material.pbr_maps[3].is_some() {
                    1.
                } else {
                    0.
                },
                if phong.is_some() && draw.material.pbr_maps[4].is_some() {
                    1.
                } else {
                    0.
                },
            ],
            camera_position: [0., 1.4, 3.2],
            double_sided: draw.material.double_sided,
            light_strength: crate::config::DEFAULT_LIGHT_STRENGTH,
            shadow_strength: 1.0,
            index_count: draw.indices.len() as u32,
            line_index_count: (line_indices.len() / 4) as u32,
            joint_count: draw.joint_count,
            wireframe: false,
        })
    }

    pub fn joint_count(&self) -> usize {
        self.joint_count
    }

    pub(crate) fn set_light_strength(&mut self, light_strength: f32) {
        self.light_strength = light_strength;
    }

    pub(crate) fn set_shadow_strength(&mut self, shadow_strength: f32) {
        self.shadow_strength = shadow_strength.clamp(0.0, 1.0);
    }

    pub(crate) fn set_camera_position(&mut self, position: [f32; 3]) {
        self.camera_position = position;
    }

    pub(crate) fn set_wireframe(&mut self, wireframe: bool) {
        self.wireframe = wireframe;
    }

    pub(crate) fn shadow_view(&self) -> &wgpu::TextureView {
        self.shadow_view
            .as_ref()
            .expect("only primary mesh owns the shadow attachment")
    }

    pub(crate) fn shadow_view_proj(
        rig: &SkinnedRig,
        skin_matrices: &[[f32; 16]],
    ) -> Result<Mat4, RendererError> {
        directional_shadow_view_proj(rig.into(), skin_matrices)
    }

    pub(crate) fn is_blended(&self) -> bool {
        self.blend
    }
    pub(crate) fn sort_depth(&self, view_proj: Mat4, matrices: &[[f32; 16]]) -> f32 {
        let mut world = [0.; 4];
        for (c, m) in self.blend_centroid.iter().zip(matrices) {
            for (row, v) in world.iter_mut().enumerate() {
                *v += (0..4).map(|k| m[k * 4 + row] * c[k]).sum::<f32>();
            }
        }
        let m = view_proj.to_array();
        let z = (0..4).map(|k| m[k * 4 + 2] * world[k]).sum::<f32>();
        let w = (0..4).map(|k| m[k * 4 + 3] * world[k]).sum::<f32>();
        if w.abs() > 1e-8 {
            z / w
        } else {
            z
        }
    }
    pub(crate) fn upload_morph_weights(
        &self,
        queue: &wgpu::Queue,
        weights: &[f32],
    ) -> Result<(), RendererError> {
        self.morph
            .as_ref()
            .ok_or_else(|| RendererError::InvalidScene("No dynamic morph draw".into()))?
            .upload(queue, weights)
    }
    pub(crate) fn draw_shadow(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        skin_matrices: &[[f32; 16]],
    ) -> Result<(), RendererError> {
        self.draw_shadow_inner(queue, pass, view_proj, skin_matrices, None)
    }
    pub(crate) fn upload_cloth_lane(&self,queue:&wgpu::Queue,frame:Option<&crate::cloth_preview::Frame>)->Result<(),RendererError>{
        let buffer=self.cloth_lane.as_ref().ok_or_else(||RendererError::InvalidScene("PRIVATE_CLOTH: override draw absent".into()))?;
        if let Some(frame)=frame { if frame.lane.len() as u64!=buffer.size(){return Err(RendererError::InvalidScene("PRIVATE_CLOTH: lane extent mismatch".into()))}queue.write_buffer(buffer,0,&frame.lane); }else{queue.write_buffer(buffer,0,&vec![0;buffer.size() as usize]);}Ok(())
    }
    pub(crate) fn has_cloth_lane(&self)->bool{self.cloth_lane.is_some()}
    pub(crate) fn upload_explicit_lane(
        &self,
        queue: &wgpu::Queue,
        prepared: &PreparedDraw,
    ) -> Result<(), RendererError> {
        let buffer = self
            .explicit_lane
            .as_ref()
            .ok_or_else(|| RendererError::InvalidScene("explicit mode lane missing".into()))?;
        if prepared.lane.len() as u64 != buffer.size()
            || prepared.uniform_tail.len() != TAIL_BYTES
            || prepared.matrices.len() != self.joint_count
        {
            return Err(RendererError::InvalidScene(
                "explicit mode frame extent mismatch".into(),
            ));
        }
        queue.write_buffer(buffer, 0, &prepared.lane);
        Ok(())
    }
    pub(crate) fn draw_explicit_shadow(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        prepared: &PreparedDraw,
    ) -> Result<(), RendererError> {
        self.draw_shadow_inner(queue, pass, view_proj, &prepared.matrices, Some(prepared))
    }
    fn draw_shadow_inner(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        skin_matrices: &[[f32; 16]],
        explicit: Option<&PreparedDraw>,
    ) -> Result<(), RendererError> {
        if self.explicit_lane.is_some() != explicit.is_some() {
            return Err(RendererError::InvalidScene(
                "wrong explicit shadow route".into(),
            ));
        }
        // A translucent surface must not cast a fully opaque shadow.
        // Transmission/colored shadowing is a separate physical feature.
        if self.blend {
            return Ok(());
        }
        if skin_matrices.len() != self.joint_count {
            return Err(RendererError::InvalidScene(format!(
                "expected {} shadow matrices, got {}",
                self.joint_count,
                skin_matrices.len()
            )));
        }
        let mut uniforms = Vec::with_capacity((1 + MAX_JOINTS) * 16 + 4);
        uniforms.extend_from_slice(&view_proj.to_array());
        uniforms.extend_from_slice(&[0.0; 16 * MAX_JOINTS]);
        for (slot, matrix) in skin_matrices.iter().enumerate() {
            let start = 16 + slot * 16;
            uniforms[start..start + 16].copy_from_slice(matrix);
        }
        let mut cutoff = match self.pbr.map(|p| p.alpha) {
            Some(m2m_scene::AlphaMode::Mask { cutoff }) => {
                [self.base_color_factor[3], cutoff as f32, 1., 0.]
            }
            _ => [1., 0., 0., 0.],
        };
        cutoff[3] = self.phong_role_flags[2];
        uniforms.extend_from_slice(&cutoff);
        let mut bytes: Vec<u8> = uniforms
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        if let Some(frame) = explicit {
            bytes.extend_from_slice(&frame.uniform_tail);
        }
        queue.write_buffer(&self.shadow_uniform_buffer, 0, &bytes);
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, &self.shadow_bind_group, &[]);
        if let Some(m) = &self.morph {
            pass.set_bind_group(1, &m.bind_group, &[]);
        }
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        if let Some(lane) = self.explicit_lane.as_ref().or(self.cloth_lane.as_ref()) {
            pass.set_vertex_buffer(1, lane.slice(..));
        }
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..1);
        Ok(())
    }

    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        light_view_proj: Mat4,
        skin_matrices: &[[f32; 16]],
    ) -> Result<(), RendererError> {
        self.draw_inner(queue, pass, view_proj, light_view_proj, skin_matrices, None)
    }
    pub(crate) fn draw_explicit(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        light_view_proj: Mat4,
        prepared: &PreparedDraw,
    ) -> Result<(), RendererError> {
        self.draw_inner(
            queue,
            pass,
            view_proj,
            light_view_proj,
            &prepared.matrices,
            Some(prepared),
        )
    }
    fn draw_inner(
        &self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        view_proj: Mat4,
        light_view_proj: Mat4,
        skin_matrices: &[[f32; 16]],
        explicit: Option<&PreparedDraw>,
    ) -> Result<(), RendererError> {
        if self.explicit_lane.is_some() != explicit.is_some() {
            return Err(RendererError::InvalidScene(
                "wrong explicit main route".into(),
            ));
        }
        if skin_matrices.len() != self.joint_count {
            return Err(RendererError::InvalidScene(format!(
                "expected {} skin matrices, got {}",
                self.joint_count,
                skin_matrices.len()
            )));
        }
        let mut uniforms = Vec::with_capacity((2 + MAX_JOINTS) * 16 + 60);
        uniforms.extend_from_slice(&view_proj.to_array());
        uniforms.extend_from_slice(&light_view_proj.to_array());
        uniforms.extend_from_slice(&[0.0; 16 * MAX_JOINTS]);
        for (slot, matrix) in skin_matrices.iter().enumerate() {
            let start = 32 + slot * 16;
            uniforms[start..start + 16].copy_from_slice(matrix);
        }
        uniforms.extend_from_slice(&self.base_color_factor);
        uniforms.extend_from_slice(&[
            self.light_strength,
            if self.double_sided { 1.0 } else { 0.0 },
            self.shadow_strength,
            if let Some(phong) = self.phong {
                if phong.lambert {
                    3.
                } else {
                    2.
                }
            } else if self.pbr.is_some() {
                1.
            } else {
                0.
            },
        ]);
        if let Some(pbr) = self.pbr {
            let (mode, cutoff) = match pbr.alpha {
                m2m_scene::AlphaMode::Opaque => (0., 0.),
                m2m_scene::AlphaMode::Mask { cutoff } => (1., cutoff as f32),
                m2m_scene::AlphaMode::Blend => (2., 0.),
            };
            uniforms.extend_from_slice(&[
                pbr.metallic,
                pbr.roughness,
                if pbr.weight_index_preview { 3. } else if pbr.weight_heat_preview { 2. } else if pbr.unlit { 1. } else { 0. },
                mode,
            ]);
            uniforms.extend_from_slice(&[
                pbr.emissive[0],
                pbr.emissive[1],
                pbr.emissive[2],
                cutoff,
            ]);
        } else if let Some(phong) = self.phong {
            uniforms.extend_from_slice(&[
                phong.shininess,
                phong.bump_scale,
                self.phong_role_flags[0],
                self.phong_role_flags[1],
            ]);
            uniforms.extend_from_slice(&[
                phong.emissive[0],
                phong.emissive[1],
                phong.emissive[2],
                self.phong_role_flags[2],
            ]);
        } else {
            uniforms.extend_from_slice(&[0.; 8]);
        }
        uniforms.extend_from_slice(&[
            self.camera_position[0],
            self.camera_position[1],
            self.camera_position[2],
            0.,
        ]);
        uniforms.extend_from_slice(&self.map_params);
        uniforms.extend_from_slice(&self.pbr.map_or_else(
            || {
                self.phong.map_or([0.04, 0.04, 0.04, 1.], |p| {
                    [p.specular[0], p.specular[1], p.specular[2], 1.]
                })
            },
            |p| p.dielectric_specular,
        ));
        uniforms.extend_from_slice(&self.pbr.map_or([0.; 4], |p| p.dielectric_source));
        uniforms.extend(self.layer_params.into_iter().flatten());
        // layer_cov_a/b tail (struct order: after layer_opacity_b, before
        // clearcoat); all-zero for the opaque family, 1.0 per proven
        // coverage layer otherwise.
        uniforms.extend(self.cov_params.iter().flatten());
        let coat = self.pbr.map_or([0.; 2], |p| p.clearcoat);
        uniforms.extend_from_slice(&[coat[0],coat[1],0.,0.]);
        let mut bytes: Vec<u8> = uniforms
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        if let Some(frame) = explicit {
            bytes.extend_from_slice(&frame.uniform_tail);
        }
        queue.write_buffer(&self.uniform_buffer, 0, &bytes);
        let heat = self.pbr.is_some_and(|p|p.weight_heat_preview || p.weight_index_preview);
        if !self.wireframe || heat {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            if let Some(m) = &self.morph {
                pass.set_bind_group(1, &m.bind_group, &[]);
            }
            pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            if let Some(lane) = self.explicit_lane.as_ref().or(self.cloth_lane.as_ref()) {
                pass.set_vertex_buffer(1, lane.slice(..));
            }
            pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        if self.wireframe {
            pass.set_pipeline(&self.wireframe_pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            if let Some(m) = &self.morph {
                pass.set_bind_group(1, &m.bind_group, &[]);
            }
            pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            if let Some(lane) = self.explicit_lane.as_ref().or(self.cloth_lane.as_ref()) {
                pass.set_vertex_buffer(1, lane.slice(..));
            }
            pass.set_index_buffer(self.line_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.line_index_count, 0, 0..1);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn cloth_shader_source_for_test(shadow: bool) -> String {
    crate::cloth_preview::shader(if shadow { SHADOW_SHADER } else { SKINNED_SHADER }, shadow)
}

#[cfg(test)]
mod tests {
    #[test]
    fn physical_shader_reads_source_dielectric_operands() {
        assert!(SKINNED_SHADER.contains("dielectric_specular: vec4f"));
        assert!(SKINNED_SHADER.contains("mix(dielectric.rgb,base,metallic)"));
        assert!(SKINNED_SHADER.contains("mix(dielectric.a,1.0,metallic)"));
        assert!(SKINNED_SHADER.contains(
            "let map4_sample = textureSample(specular_strength_map,specular_strength_sampler,input.uv4);"
        ));
        assert!(SKINNED_SHADER.contains("let specular_strength = map4_sample.a;"));
        assert!(SKINNED_SHADER.contains(
            "let specular_color4 = textureSample(specular_color_map,specular_color_sampler,input.uv5);"
        ));
        assert!(SKINNED_SHADER.contains("let specular_color = specular_color4.rgb;"));
        assert!(SKINNED_SHADER
            .contains("min(uniforms.dielectric_source.rgb * specular_color,vec3f(1.0))*intensity"));
        assert_eq!(SKINNED_VERTEX_STRIDE, 136);
        assert_eq!(SKINNED_VERTEX_ATTRIBUTES.len(), 13);
        assert!(!SKINNED_SHADER.contains("mix(vec3f(0.04),base,metallic)"));
    }

    use super::*;

    #[test]
    fn borrowed_draw_input_preserves_all_nine_legacy_sources_and_shadow_fit() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let manifest = include_str!("../tests/fixtures/corrected-rig-projection.tsv");
        assert_eq!(manifest.lines().count(), 9);
        for row in manifest.lines() {
            let columns: Vec<_> = row.split('\t').collect();
            let rig = SkinnedRig::load(&native_asset_path::resolve(&root, columns[4]), Some(&native_asset_path::resolve(&root, columns[5])))
                .expect("corrected legacy source");
            let input = SkinnedDrawInput::from(&rig);
            assert!(std::ptr::eq(input.vertices, rig.vertices.as_slice()));
            assert!(std::ptr::eq(input.indices, rig.indices.as_slice()));
            assert!(std::ptr::eq(input.material, &rig.material));
            assert_eq!(input.joint_count, rig.joint_count());
            let pose = rig.skin_matrices(rig.duration() * 0.4);
            let common = directional_shadow_view_proj(input, &pose)
                .unwrap()
                .to_array();
            let wrapper = SkinnedMesh::shadow_view_proj(&rig, &pose)
                .unwrap()
                .to_array();
            assert_eq!(common.map(f32::to_bits), wrapper.map(f32::to_bits));
        }
    }

    #[test]
    fn directional_shadow_projection_contains_deformed_human_bounds() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/human");
        let rig = SkinnedRig::load(
            &assets.join("model.glb"),
            Some(&assets.join("animations/attack-ground-pound.glb")),
        )
        .unwrap();
        let matrices = rig.skin_matrices(rig.duration() * 0.4);
        let shadow_view_proj = directional_shadow_view_proj((&rig).into(), &matrices).unwrap();
        assert!(shadow_view_proj
            .to_array()
            .iter()
            .all(|value| value.is_finite()));
        for vertex in &rig.vertices {
            let mut world = [0.0; 3];
            for influence in 0..4 {
                let joint = usize::from(vertex.joints[influence]);
                let transformed =
                    Mat4::from_array(matrices[joint]).transform_point(vertex.position);
                for axis in 0..3 {
                    world[axis] += transformed[axis] * vertex.weights[influence];
                }
            }
            let light_clip = shadow_view_proj.transform_point(world);
            assert!(
                light_clip[0].abs() <= 1.0,
                "x out of shadow frustum: {light_clip:?}"
            );
            assert!(
                light_clip[1].abs() <= 1.0,
                "y out of shadow frustum: {light_clip:?}"
            );
            assert!(
                (0.0..=1.0).contains(&light_clip[2]),
                "z out of shadow frustum: {light_clip:?}"
            );
        }
    }

    #[test]
    fn directional_shadow_projection_contains_human_floor_receiver_patch() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/human");
        let rig = SkinnedRig::load(
            &assets.join("model.glb"),
            Some(&assets.join("animations/zombie-idle.glb")),
        )
        .unwrap();
        let matrices = rig.skin_matrices(rig.duration() * 0.35);
        let shadow_view_proj = directional_shadow_view_proj((&rig).into(), &matrices).unwrap();
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for vertex in &rig.vertices {
            let mut world = [0.0; 3];
            for influence in 0..4 {
                let joint = usize::from(vertex.joints[influence]);
                let transformed =
                    Mat4::from_array(matrices[joint]).transform_point(vertex.position);
                for axis in 0..3 {
                    world[axis] += transformed[axis] * vertex.weights[influence];
                }
            }
            for axis in 0..3 {
                min[axis] = min[axis].min(world[axis]);
                max[axis] = max[axis].max(world[axis]);
            }
        }
        for x in [min[0] - 1.5, max[0] + 1.5] {
            for z in [min[2] - 1.5, max[2] + 1.5] {
                let clip = shadow_view_proj.transform_point([x, FLOOR_Y, z]);
                assert!(
                    clip[0].abs() <= 1.0,
                    "floor x outside shadow frustum: {clip:?}"
                );
                assert!(
                    clip[1].abs() <= 1.0,
                    "floor y outside shadow frustum: {clip:?}"
                );
                assert!(
                    (0.0..=1.0).contains(&clip[2]),
                    "floor z outside shadow frustum: {clip:?}"
                );
            }
        }
    }

    #[test]
    fn shader_declares_bounded_joint_array() {
        assert!(SKINNED_SHADER.contains("array<mat4x4f, 256>"));
        assert!(SKINNED_SHADER.contains("input.weights.w"));
    }

    #[test]
    fn shader_keeps_three_default_lights_and_aces_exposure() {
        for expected in [
            "vec3f(1.2)",
            "vec3f(-2.0, 2.0, 2.0)",
            "vec3f(2.0, 2.0, -2.0)",
            "max(dot(normal, main_light), 0.0) * light_strength",
            "max(dot(normal, backfill_light), 0.0) * light_strength * 0.5",
            "@builtin(front_facing) front_facing: bool",
            "uniforms.light_params.y > 0.5 && !input.front_facing",
            "normal = -normal;",
            "vec3f(0.59719, 0.07600, 0.02840)",
            "vec3f(1.60475, -0.10208, -0.00327)",
            "color * (2.0 / 0.6)",
        ] {
            assert!(
                SKINNED_SHADER.contains(expected),
                "missing shader term: {expected}"
            );
        }
    }

    #[test]
    fn gltf_material_culling_matches_double_sided_flag_in_both_pipelines() {
        assert_eq!(gltf_cull_mode(false), Some(wgpu::Face::Back));
        assert_eq!(gltf_cull_mode(true), None);
        // Geometry culling remains pipeline-owned; only an explicit glTF
        // MASK material may discard a fragment based on material alpha.
        assert_eq!(SKINNED_SHADER.matches("discard;").count(), 1);
        assert!(SKINNED_SHADER.contains("else if alpha_mode < 1.5 {\n            if alpha < uniforms.emissive_cutoff.w { discard; }"));
        assert!(SKINNED_SHADER.contains("if alpha_mode < 0.5 { alpha = 1.0; }"));
    }

    #[test]
    fn shader_uses_sampled_single_sample_shadow_depth_and_app_bias() {
        for expected in [
            "light_view_proj: mat4x4f",
            "@binding(3) var shadow_map: texture_depth_2d",
            "@binding(12) var shadow_compare: sampler_comparison",
            "0.0001 * (500.0 - 0.5) * depth_scale",
            "let receiver_depth = light_ndc.z - receiver_bias",
            "textureSampleCompareLevel(shadow_map, shadow_compare, uv + disk / dimensions, receiver_depth)",
            "i < 5",
            "2.399963229728653",
        ] {
            assert!(
                SKINNED_SHADER.contains(expected),
                "missing shadow pipeline term: {expected}"
            );
        }
        assert!(!SKINNED_SHADER.contains("dot(gradient, tap_uv"));
        assert_eq!(SHADOW_MAP_SIZE, 2048);
        assert!(SHADOW_SHADER.contains("fn vs_shadow"));
        assert!(SHADOW_SHADER.contains("array<mat4x4f, 256>"));
    }
}
