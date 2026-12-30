//! Feature-gated diagnostic adapter. Reuses the existing single draw upload,
//! material texture generator, WGSL, sampler and shadow pipeline.
use crate::{
    gltf::{Material, MaterialTexture, Vertex},
    scene,
    skinned::{SkinnedDrawInput, SHADOW_MAP_SIZE},
    RendererError,
};
use m2m_scene_render_plan::legacy_preview::{PreparedPose, PreparedSceneDiagnostic};

pub(crate) struct GpuSceneState {
    prepared: PreparedSceneDiagnostic,
    vertices: Vec<Vertex>,
    material: Material,
    pose: PreparedPose,
}
fn invalid(reason: impl Into<String>) -> RendererError {
    RendererError::InvalidScene(format!("SCENE_DIAGNOSTIC: {}", reason.into()))
}
impl GpuSceneState {
    pub(crate) fn new(
        prepared: PreparedSceneDiagnostic,
        pose: PreparedPose,
        limits: &wgpu::Limits,
    ) -> Result<Self, RendererError> {
        prepared
            .check_pose(&pose)
            .map_err(|e| invalid(e.to_string()))?;
        let n = prepared.vertices().len();
        let i = prepared.indices().len();
        let j = prepared.joints().len();
        scene::validate_mesh(n, i, j)?;
        if n == 0 || i == 0 || j == 0 {
            return Err(invalid("empty prepared draw"));
        }
        for (count, stride) in [
            (n, crate::skinned::SKINNED_VERTEX_STRIDE as usize),
            (i, 4),
            (i, 8),
        ] {
            if (count as u64)
                .checked_mul(stride)
                .is_none_or(|v| v > limits.max_buffer_size)
            {
                return Err(invalid("draw buffer exceeds actual device limit"));
            }
        }
        // Existing uniform buffers, bound on the actual device.
        for bytes in [
            ((2 + scene::MAX_BONES) * 16 + 32) * 4,
            ((1 + scene::MAX_BONES) * 16 + 4) * 4,
        ] {
            if bytes as u64 > limits.max_buffer_size
                || bytes as u32 > limits.max_uniform_buffer_binding_size
            {
                return Err(invalid("uniform buffer exceeds actual device limit"));
            }
        }
        let source = prepared.material();
        let [w, h] = source.dimensions;
        if w == 0
            || h == 0
            || w > limits.max_texture_dimension_2d
            || h > limits.max_texture_dimension_2d
            || SHADOW_MAP_SIZE > limits.max_texture_dimension_2d
        {
            return Err(invalid("texture exceeds actual device dimensions"));
        }
        let bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| invalid("texture byte overflow"))?;
        if bytes != source.rgba().len() || bytes > 32 * 1024 * 1024 || w.checked_mul(4).is_none() {
            return Err(invalid("legacy texture shape/byte limit"));
        }
        let mut mip_bytes = 0usize;
        let (mut width, mut height) = (w, h);
        loop {
            mip_bytes = mip_bytes
                .checked_add(
                    (width as usize)
                        .checked_mul(height as usize)
                        .and_then(|n| n.checked_mul(4))
                        .ok_or_else(|| invalid("mip byte overflow"))?,
                )
                .ok_or_else(|| invalid("mip byte overflow"))?;
            if width == 1 && height == 1 {
                break;
            }
            width = (width / 2).max(1);
            height = (height / 2).max(1);
        }
        if mip_bytes > 64 * 1024 * 1024 {
            return Err(invalid("legacy mip budget"));
        }
        let vertices = prepared
            .vertices()
            .iter()
            .map(|p| Vertex {
                position: p.position,
                normal: p.normal,
                joints: p.joints,
                weights: p.weights,
                tex_coord: p.uv,
                pbr_uv: [[0.; 2]; 6],
                tangent: [0.; 4],
                color: p.color,
            })
            .collect();
        let material = Material {
            opaque_layers: vec![],
            phong: None,
            base_color_factor: source.base_color_factor,
            pbr: None,
            pbr_maps: [None, None, None, None, None, None],
            double_sided: source.double_sided,
            base_color_texture: Some(MaterialTexture {
                sampler: Default::default(),
                width: w,
                height: h,
                rgba: source.rgba().to_vec(),
            }),
        };
        Ok(Self {
            prepared,
            vertices,
            material,
            pose,
        })
    }
    pub(crate) fn draw_input(&self) -> SkinnedDrawInput<'_> {
        SkinnedDrawInput {
            vertices: &self.vertices,
            indices: self.prepared.indices(),
            material: &self.material,
            joint_count: self.prepared.joints().len(),
        }
    }
    pub(crate) fn matrices(&self) -> &[[f32; 16]] {
        self.pose.matrices()
    }
    pub(crate) fn set_pose(&mut self, pose: PreparedPose) -> Result<(), RendererError> {
        self.prepared
            .check_pose(&pose)
            .map_err(|e| invalid(e.to_string()))?;
        self.pose = pose;
        Ok(())
    }
}
