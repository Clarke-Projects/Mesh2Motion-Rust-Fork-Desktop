//! Bounded renderer-owned mode-aware attachment draw state. Source FBX material
//! DTOs are separate from canonical Scene primitive.material, so the existing
//! source material projection must supply exact identity-tagged surfaces.
//! This is an explicit opt-in route; ordinary SkinnedRig cannot enter it.
use crate::{
    gltf::{Material, Vertex},
    nonordinary_dq_gpu::{DqFrame, DqMode, DqRow},
    nonordinary_skin_gpu::{Frame, Mode, Row},
    skinned::SkinnedDrawInput,
    RendererError,
};
use m2m_scene::{Affine64, BindingId, NodeId, PrimitiveId, SkinDeformation, ValidatedScene};
use m2m_scene_render_plan::{Capabilities, Limits};
use std::collections::BTreeMap;

pub(crate) const TAIL_BYTES: usize = 80 + 256 * 32;
pub(crate) const LANE_STRIDE: u64 = 8;

/// Source-qualified material projection for one exact expanded draw. Host
/// must use its existing FBX legacy material and texture-UV projection, not
/// synthesize a replacement material. Positions, indices, normals, joints and
/// weights are *not* caller supplied: they come from canonical DrawPlan.
#[derive(Clone, Debug)]
pub struct NonordinarySurface {
    pub node: NodeId,
    pub primitive: PrimitiveId,
    pub material: Material,
    pub base_uv: Vec<[f32; 2]>,
    /// Exact projected UVs for the six qualified source texture roles/layers.
    pub role_uv: Vec<[[f32; 2]; 6]>,
    /// The eighth opaque layer uses the otherwise unused tangent lane.
    pub last_layer_uv: Option<Vec<[f32; 4]>>,
}

fn invalid(s: impl std::fmt::Display) -> RendererError {
    RendererError::InvalidScene(format!("FBX_NONORDINARY_GPU: {s}"))
}
fn refusal<T: std::fmt::Debug>(s: T) -> RendererError {
    invalid(format_args!("{s:?}"))
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Linear(Mode),
    Dq(DqMode),
}
enum Rows {
    Linear(Vec<Row>),
    Dq(Vec<DqRow>),
}

pub(crate) struct Draw {
    node: NodeId,
    binding: BindingId,
    primitive: PrimitiveId,
    geometry_to_node: Affine64,
    palette: Vec<(NodeId, Affine64)>,
    kind: Kind,
    rows: Rows,
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    material: Material,
}

pub(crate) struct PreparedDraw {
    pub(crate) matrices: Vec<[f32; 16]>,
    pub(crate) uniform_tail: Vec<u8>,
    pub(crate) lane: Vec<u8>,
    /// Mode-aware posed draw centroid, shared by every camera sort.
    centroid: [f32; 3],
}
impl PreparedDraw {
    pub(crate) fn sort_depth(&self, view_proj: crate::Mat4) -> f32 {
        let v = [self.centroid[0], self.centroid[1], self.centroid[2], 1.];
        let m = view_proj.to_array();
        let z = (0..4).map(|k| m[k * 4 + 2] * v[k]).sum::<f32>();
        let w = (0..4).map(|k| m[k * 4 + 3] * v[k]).sum::<f32>();
        if w.abs() > 1e-8 {
            z / w
        } else {
            z
        }
    }
}
pub(crate) struct AcceptedPose {
    pub(crate) generation: u64,
    pub(crate) draws: Vec<PreparedDraw>,
    pub(crate) min: [f32; 3],
    pub(crate) max: [f32; 3],
}
pub(crate) struct ExplicitScene {
    source: ValidatedScene,
    pub(crate) draws: Vec<Draw>,
    pub(crate) accepted: AcceptedPose,
}
impl Draw {
    pub(crate) fn draw_input(&self) -> SkinnedDrawInput<'_> {
        SkinnedDrawInput {
            vertices: &self.vertices,
            indices: &self.indices,
            material: &self.material,
            joint_count: self.palette.len(),
        }
    }
    fn prepare(
        &self,
        pose: &[Affine64],
        min: &mut [f32; 3],
        max: &mut [f32; 3],
    ) -> Result<PreparedDraw, RendererError> {
        let model = pose[self.node.index()].compose(self.geometry_to_node);
        let world_bind = self
            .palette
            .iter()
            .map(|(node, bind)| (pose[node.index()], *bind))
            .collect::<Vec<_>>();
        let mut lane = Vec::with_capacity(self.vertices.len() * LANE_STRIDE as usize);
        let mut centroid = [0.0f64; 3];
        // Source Phong displacement uses default scale=1/bias=0 and
        // samples [0,1] along a normalized normal. Expand conservative
        // fit bounds per affected draw without accumulating across frames.
        let margin = if self.material.phong.is_some() && self.material.pbr_maps[4].is_some() {
            1.
        } else {
            0.
        };
        let mut expand = |position: [f32; 3]| {
            for i in 0..3 {
                min[i] = min[i].min(position[i] - margin);
                max[i] = max[i].max(position[i] + margin);
                centroid[i] += f64::from(position[i]);
            }
        };
        let (matrices, mut uniform_tail) = match (&self.kind, &self.rows) {
            (Kind::Linear(mode), Rows::Linear(rows)) => {
                let frame = Frame::new(*mode, model, &world_bind).map_err(refusal)?;
                frame.check_surface(false, false, false).map_err(refusal)?;
                for (vertex, &row) in self.vertices.iter().zip(rows) {
                    frame.check_normal(row, vertex.normal).map_err(refusal)?;
                    expand(frame.point(row, vertex.position).map_err(refusal)?);
                }
                lane.resize(self.vertices.len() * LANE_STRIDE as usize, 0);
                (frame.locals().to_vec(), frame.uniform_tail().to_vec())
            }
            (Kind::Dq(mode), Rows::Dq(rows)) => {
                let frame = DqFrame::new(*mode, model, &world_bind).map_err(refusal)?;
                frame.check_surface(false, false, false).map_err(refusal)?;
                for (vertex, row) in self.vertices.iter().zip(rows) {
                    let row = frame.prepare_row(row).map_err(refusal)?;
                    frame.check_normal(row, vertex.normal).map_err(refusal)?;
                    expand(frame.point(row, vertex.position).map_err(refusal)?);
                    for v in row.vertex_lane() {
                        lane.extend_from_slice(&v.to_le_bytes());
                    }
                }
                let mut tail = frame.mode_tail().to_vec();
                for v in frame.dq_palette_uniform() {
                    tail.extend_from_slice(&v.to_le_bytes());
                }
                (frame.locals().to_vec(), tail)
            }
            _ => return Err(invalid("internal mode/row mismatch")),
        };
        uniform_tail.resize(TAIL_BYTES, 0);
        Ok(PreparedDraw {
            matrices,
            uniform_tail,
            lane,
            centroid: centroid.map(|v| (v / self.vertices.len() as f64) as f32),
        })
    }
}
impl ExplicitScene {
    pub(crate) fn new(
        source: ValidatedScene,
        surfaces: Vec<NonordinarySurface>,
        generation: u64,
        pose: Vec<Affine64>,
    ) -> Result<Self, RendererError> {
        let mut provided = BTreeMap::new();
        let mut texture_bytes = 0usize;
        if surfaces.len() > 256 {
            return Err(invalid("surface draw budget exceeded"));
        }
        for surface in surfaces {
            for texture in surface
                .material
                .base_color_texture
                .iter()
                .chain(surface.material.pbr_maps.iter().flatten())
                .chain(surface.material.opaque_layers.iter().map(|l| &l.texture))
            {
                let expected = (texture.width as usize)
                    .checked_mul(texture.height as usize)
                    .and_then(|v| v.checked_mul(4))
                    .ok_or_else(|| invalid("texture extent overflow"))?;
                if texture.width == 0
                    || texture.height == 0
                    || texture.width > 8192
                    || texture.height > 8192
                    || texture.rgba.len() != expected
                {
                    return Err(invalid("source texture shape/refusal"));
                }
                texture_bytes = texture_bytes
                    .checked_add(expected)
                    .filter(|v| *v <= 64 * 1024 * 1024)
                    .ok_or_else(|| invalid("source texture draw budget exceeded"))?;
            }
            if surface
                .material
                .base_color_texture
                .as_ref()
                .is_some_and(|t| t.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255))
            {
                return Err(invalid(
                    "nonopaque base texture requires qualified alpha route",
                ));
            }
            if provided
                .insert((surface.node, surface.primitive), surface)
                .is_some()
            {
                return Err(invalid("duplicate material surface identity"));
            }
        }
        let scene = source.scene();
        let root = scene
            .default_root_set
            .ok_or_else(|| invalid("missing exact source root"))?;
        let limits = Limits {
            batches: 256,
            vertices: 250_000,
            indices: 750_000,
            ..Limits::default()
        };
        let plan = m2m_scene_render_plan::plan(
            &source,
            root,
            &Capabilities {
                require_normals: true,
                ..Capabilities::default()
            },
            &limits,
        )
        .map_err(invalid)?;
        let mut draws = Vec::with_capacity(plan.batches().len());
        for batch in plan.batches() {
            if batch.vertices.is_empty() || batch.indices.is_empty() {
                return Err(invalid("empty explicit draw"));
            }
            let binding_id = batch.binding.ok_or_else(|| {
                invalid("mixed unskinned and explicit mode draws require separate admission")
            })?;
            let binding = &scene.bindings[binding_id.index()];
            let primitive = &scene.primitives[batch.primitive.index()];
            if batch.material.is_some() {
                return Err(invalid("canonical nonlegacy material projection not qualified by this FBX transfer route"));
            }
            if !primitive.morph_targets.is_empty()
                || primitive.corner_tangents.is_some()
                || !primitive.color_sets.is_empty()
            {
                return Err(invalid(
                    "morph/tangent/vertex color projection not qualified",
                ));
            }
            let kind = match &binding.deformation {
                SkinDeformation::LinearTotalOne | SkinDeformation::LinearAdditiveOrdered => {
                    Kind::Linear(Mode::from_source(&binding.deformation).map_err(refusal)?)
                }
                SkinDeformation::DualQuaternionNormalized
                | SkinDeformation::BlendedLinearDualQuaternion { .. } => {
                    Kind::Dq(DqMode::from_source(&binding.deformation).map_err(refusal)?)
                }
                SkinDeformation::LinearNormalized => {
                    return Err(invalid("mixed normalized/explicit mode draw not qualified"))
                }
            };
            let surface = provided
                .remove(&(batch.node, batch.primitive))
                .ok_or_else(|| invalid("missing identity-tagged source surface"))?;
            if surface.material.base_color_texture.is_some() && batch.uv_sets.is_empty() {
                return Err(invalid("textured source draw has no UV set"));
            }
            if surface.base_uv.len() != batch.vertices.len()
                || surface.base_uv.iter().flatten().any(|v| !v.is_finite())
            {
                return Err(invalid("surface UV extent/nonfinite"));
            }
            if surface.role_uv.len() != batch.vertices.len()
                || surface
                    .role_uv
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|v| !v.is_finite())
                || surface.last_layer_uv.as_ref().is_some_and(|uv| {
                    uv.len() != batch.vertices.len() || uv.iter().flatten().any(|v| !v.is_finite())
                })
                || surface.last_layer_uv.is_some() != (surface.material.opaque_layers.len() == 7)
            {
                return Err(invalid("surface role/layer UV extent or identity"));
            }
            // Explicit Phong math uses the same per-role shader as ordinary
            // skinning. Pose-derived depth sorting and conservative displaced
            // bounds cover the actual mode rather than normalizing weights.
            if surface.material.pbr.is_some()
                || !(0. ..=1.).contains(&surface.material.base_color_factor[3])
                || (surface.material.base_color_factor[3] != 1. && surface.material.phong.is_none())
                || (surface.material.pbr_maps.iter().any(Option::is_some)
                    && (surface.material.phong.is_none()
                        || !surface.material.opaque_layers.is_empty()))
                || (!surface.material.opaque_layers.is_empty()
                    && surface.material.base_color_factor[3] != 1.)
            {
                return Err(invalid(
                    "nonordinary surface requires source Phong or opaque layered roles",
                ));
            }
            if surface
                .material
                .base_color_factor
                .iter()
                .any(|v| !v.is_finite())
            {
                return Err(invalid("nonfinite source material factor"));
            }
            let raw = &binding
                .influences
                .iter()
                .find(|r| r.primitive == batch.primitive)
                .ok_or_else(|| invalid("missing source binding rows"))?
                .rows;
            let mut rows = match kind {
                Kind::Linear(_) => Rows::Linear(Vec::new()),
                Kind::Dq(_) => Rows::Dq(Vec::new()),
            };
            let mut vertices = Vec::with_capacity(batch.vertices.len());
            for (i, p) in batch.vertices.iter().enumerate() {
                let source = &raw[p.point as usize];
                let r = source
                    .iter()
                    .map(|v| (v.joint_slot, v.weight))
                    .collect::<Vec<_>>();
                let (joints, weights) = match (kind, &mut rows) {
                    (Kind::Linear(mode), Rows::Linear(rows)) => {
                        let row =
                            Row::from_source(mode, batch.palette.len(), &r).map_err(refusal)?;
                        rows.push(row);
                        (row.joints, row.weights)
                    }
                    (Kind::Dq(mode), Rows::Dq(rows)) => {
                        let blend = match &binding.deformation {
                            SkinDeformation::BlendedLinearDualQuaternion { weights } => Some(
                                weights
                                    .iter()
                                    .find(|w| w.primitive == batch.primitive)
                                    .ok_or_else(|| invalid("missing source blend row"))?
                                    .weights[p.point as usize],
                            ),
                            _ => None,
                        };
                        let row = DqRow::from_source(mode, batch.palette.len(), &r, blend)
                            .map_err(refusal)?;
                        let (joints, weights) = (row.joints(), row.weights());
                        rows.push(row);
                        (joints, weights)
                    }
                    _ => return Err(invalid("internal row mode mismatch")),
                };
                vertices.push(Vertex {
                    position: p.position,
                    normal: p.normal.ok_or_else(|| invalid("source normal missing"))?,
                    joints,
                    weights,
                    tex_coord: surface.base_uv[i],
                    pbr_uv: surface.role_uv[i],
                    tangent: surface.last_layer_uv.as_ref().map_or([0.; 4], |uv| uv[i]),
                    color: [1.; 4],
                });
            }
            draws.push(Draw {
                node: batch.node,
                binding: binding_id,
                primitive: batch.primitive,
                geometry_to_node: scene.nodes[batch.node.index()]
                    .instance
                    .as_ref()
                    .ok_or_else(|| invalid("mesh attachment missing"))?
                    .geometry_to_node,
                palette: batch
                    .palette
                    .iter()
                    .map(|v| (v.joint, v.geometry_to_joint))
                    .collect(),
                kind,
                rows,
                vertices,
                indices: batch.indices.clone(),
                material: surface.material,
            });
        }
        if draws.is_empty() || !provided.is_empty() {
            return Err(invalid("source draw/surface coverage mismatch"));
        }
        drop(plan);
        let accepted = Self::prepare(&source, &draws, generation, &pose)?;
        Ok(Self {
            source,
            draws,
            accepted,
        })
    }
    fn prepare(
        source: &ValidatedScene,
        draws: &[Draw],
        generation: u64,
        pose: &[Affine64],
    ) -> Result<AcceptedPose, RendererError> {
        if pose.len() != source.scene().nodes.len() || pose.iter().any(|x| !x.finite()) {
            return Err(invalid("pose must cover exact source node inventory"));
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let draws = draws
            .iter()
            .map(|draw| {
                draw.prepare(pose, &mut min, &mut max).map_err(|e| {
                    invalid(format_args!(
                        "node {:?}, binding {:?}, primitive {:?}: {e}",
                        draw.node, draw.binding, draw.primitive
                    ))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(AcceptedPose {
            generation,
            draws,
            min,
            max,
        })
    }
    pub(crate) fn update(
        &mut self,
        expected: u64,
        generation: u64,
        pose: Vec<Affine64>,
    ) -> Result<(), RendererError> {
        if self.accepted.generation != expected || generation <= expected {
            return Err(invalid("stale/nonmonotonic pose generation"));
        }
        // Validate *all* draws and normals first. Old accepted frame survives
        // every refusal; no partial buffer update or mixed-generation draw.
        let prepared = Self::prepare(&self.source, &self.draws, generation, &pose)?;
        self.accepted = prepared;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        gltf::{GlbNode, MaterialPart, SkinnedRig},
        Mat4, NativeRenderer, RendererConfig,
    };
    use m2m_fbx_transfer::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
    use m2m_scene::{
        evaluate_blended_dual_quaternion, evaluate_dual_quaternion_influences,
        evaluate_linear_influences, LinearLinkMode, ResolvedLinearInfluence,
    };
    const FIXTURES: [&[u8]; 4] = [
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/generic-skin-total-one.fbx"),
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/generic-skin-additive-order.fbx"),
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/generic-skin-dual-quaternion.fbx"),
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/generic-skin-blend-dual-linear.fbx"),
    ];
    type Fixture = (
        ValidatedScene,
        Vec<NonordinarySurface>,
        Vec<Affine64>,
        Vec<Affine64>,
        SkinnedRig,
        [[f32; 3]; 2],
    );
    fn fixture(bytes: &[u8]) -> Fixture {
        let (transfer, source) = decode_unassociated_nonordinary_skin_scene(bytes).unwrap();
        let scene = source.scene();
        let legacy = transfer.legacy_materials.as_ref().unwrap();
        // The current exact fixtures retain source-authored diffuse texture
        // resources. Both compared paths receive the actual pixels and UVs.
        let plan = m2m_scene_render_plan::plan(
            &source,
            scene.default_root_set.unwrap(),
            &Capabilities::default(),
            &Limits::default(),
        )
        .unwrap();
        let rest = (0..scene.nodes.len())
            .map(|i| source.world(NodeId::new(i as u32)).unwrap())
            .collect::<Vec<_>>();
        let mut pose = rest.clone();
        let mut surfaces = Vec::new();
        let mut reference_vertices = Vec::new();
        let mut reference_indices = Vec::new();
        let mut reference_parts = Vec::new();
        let mut bounds = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        // Actual attachment and cluster bind matrices. Apply known controlled
        // noncommuting rigid motion in the source geometry frame.
        for batch in plan.batches() {
            let instance = scene.nodes[batch.node.index()].instance.as_ref().unwrap();
            let model = pose[batch.node.index()].compose(instance.geometry_to_node);
            let root = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
            let child = Affine64::translation([0.3, 0., 0.]);
            assert_eq!(batch.palette.len(), 2);
            for (slot, effective) in [root, child].into_iter().enumerate() {
                let p = &batch.palette[slot];
                pose[p.joint.index()] = model
                    .compose(effective)
                    .compose(p.geometry_to_joint.inverse().unwrap());
            }
        }
        for batch in plan.batches() {
            let binding_id = batch.binding.unwrap();
            let binding = &scene.bindings[binding_id.index()];
            let rows = &binding
                .influences
                .iter()
                .find(|r| r.primitive == batch.primitive)
                .unwrap()
                .rows;
            let model = pose[batch.node.index()].compose(
                scene.nodes[batch.node.index()]
                    .instance
                    .as_ref()
                    .unwrap()
                    .geometry_to_node,
            );
            let inverse = model.inverse().unwrap();
            // The FBX transfer material map is the source authority, not the
            // deliberately unassigned canonical primitive material.
            let pidx = transfer.mesh_primitive_ids[batch.mesh.index()]
                .iter()
                .position(|&id| id == batch.primitive.index())
                .unwrap();
            let assigned = legacy.mesh_materials[batch.mesh.index()][pidx];
            let mut material = if let Some(id) = assigned {
                let m = &legacy.materials[id];
                assert_eq!(m.opacity, 1.);
                Material {
                    opaque_layers: vec![],
                    phong: None,
                    base_color_factor: [
                        m.color[0] as f32,
                        m.color[1] as f32,
                        m.color[2] as f32,
                        m.opacity as f32,
                    ],
                    base_color_texture: None,
                    pbr: None,
                    pbr_maps: std::array::from_fn(|_| None),
                    double_sided: true,
                }
            } else {
                Material {
                    opaque_layers: vec![],
                    phong: None,
                    base_color_factor: [1.; 4],
                    base_color_texture: None,
                    pbr: None,
                    pbr_maps: std::array::from_fn(|_| None),
                    double_sided: false,
                }
            };
            let mut base_uv = vec![[0.; 2]; batch.vertices.len()];
            if let Some(view) = assigned.and_then(|id| {
                legacy
                    .texture_views
                    .iter()
                    .find(|v| v.material == id && v.slot == "map")
            }) {
                let resources = legacy.texture_resources.as_ref().unwrap();
                let tx = &resources.textures[view.texture];
                let img = &resources.images[tx.image];
                let wrap = |v| match v {
                    0 => crate::TextureWrap::Repeat,
                    1 => crate::TextureWrap::Clamp,
                    _ => panic!("unsupported source wrap"),
                };
                material.base_color_texture = Some(
                    crate::decode_material_image(
                        img.mime,
                        &img.bytes,
                        crate::MaterialSampler {
                            wrap_u: wrap(tx.wrap[0]),
                            wrap_v: wrap(tx.wrap[1]),
                            ..Default::default()
                        },
                    )
                    .unwrap(),
                );
                let uv = batch.uv_sets.iter().find(|u| u.set == view.uv_set).unwrap();
                let (sin, cos) = tx.rotation.sin_cos();
                base_uv = uv
                    .values
                    .iter()
                    .map(|&[u, v]| {
                        let (u, v) = (f64::from(u), f64::from(v));
                        [
                            (tx.repeat[0] * (cos * u + sin * v) + tx.offset[0]) as f32,
                            (1. - (tx.repeat[1] * (-sin * u + cos * v) + tx.offset[1])) as f32,
                        ]
                    })
                    .collect();
            }
            let mut role_uv = vec![[[0.; 2]; 6]; batch.vertices.len()];
            let mut last_layer_uv = None;
            if let Some(id) = assigned {
                let m = &legacy.materials[id];
                let named_roles = legacy
                    .texture_views
                    .iter()
                    .any(|v| v.material == id && v.slot != "map");
                if named_roles || legacy.layered_resources.is_some() {
                    material.phong = Some(crate::PhongMaterial {
                        lambert: m.lambert,
                        specular: m.specular.map(|v| v as f32),
                        shininess: m.shininess as f32,
                        emissive: [0.; 3],
                        bump_scale: m.bump_scale as f32,
                    });
                }
                for v in legacy
                    .texture_views
                    .iter()
                    .filter(|v| v.material == id && v.slot != "map")
                {
                    let slot = match v.slot {
                        "bumpMap" => 0,
                        "normalMap" => 1,
                        "aoMap" => 2,
                        "alphaMap" => 3,
                        "displacementMap" => 4,
                        "specularMap" => 5,
                        _ => panic!("fixture role not qualified"),
                    };
                    let r = legacy.texture_resources.as_ref().unwrap();
                    let t = &r.textures[v.texture];
                    let im = &r.images[t.image];
                    let wrap = |v| {
                        if v == 0 {
                            crate::TextureWrap::Repeat
                        } else {
                            assert_eq!(v, 1);
                            crate::TextureWrap::Clamp
                        }
                    };
                    material.pbr_maps[slot] = Some(
                        crate::decode_material_image(
                            im.mime,
                            &im.bytes,
                            crate::MaterialSampler {
                                wrap_u: wrap(t.wrap[0]),
                                wrap_v: wrap(t.wrap[1]),
                                ..Default::default()
                            },
                        )
                        .unwrap(),
                    );
                    let uv = batch.uv_sets.iter().find(|u| u.set == v.uv_set).unwrap();
                    let (sin, cos) = t.rotation.sin_cos();
                    for (dst, &[u, v]) in role_uv.iter_mut().zip(&uv.values) {
                        let (u, v) = (f64::from(u), f64::from(v));
                        dst[slot] = [
                            (t.repeat[0] * (cos * u + sin * v) + t.offset[0]) as f32,
                            (1. - (t.repeat[1] * (-sin * u + cos * v) + t.offset[1])) as f32,
                        ];
                    }
                }
                if let Some(layered) = &legacy.layered_resources {
                    if let Some(draw) = layered
                        .draws
                        .iter()
                        .find(|d| d.mesh == batch.mesh.index() && d.material == id)
                    {
                        for (i, l) in draw.layers.iter().enumerate() {
                            let im = &layered.images[l.image];
                            let wrap = |v| {
                                if v == 0 {
                                    crate::TextureWrap::Repeat
                                } else {
                                    assert_eq!(v, 1);
                                    crate::TextureWrap::Clamp
                                }
                            };
                            let sampler = crate::MaterialSampler {
                                wrap_u: wrap(l.wrap[0]),
                                wrap_v: wrap(l.wrap[1]),
                                mag: crate::TextureFilter::Linear,
                                min: crate::TextureFilter::Linear,
                                mip: crate::TextureFilter::Nearest,
                                use_mips: false,
                            };
                            let texture =
                                crate::decode_material_image(im.mime, &im.bytes, sampler).unwrap();
                            let uv = batch
                                .uv_sets
                                .iter()
                                .find(|u| usize::from(u.set) == l.uv_index)
                                .unwrap();
                            let [a, b, _, c, d, _, x, y, _] = l.uv_matrix;
                            let coords = uv
                                .values
                                .iter()
                                .map(|&[u, v]| {
                                    let (u, v) = (f64::from(u), f64::from(v));
                                    [
                                        (a * u + c * v + x) as f32,
                                        (1. - (b * u + d * v + y)) as f32,
                                    ]
                                })
                                .collect::<Vec<_>>();
                            if i == 0 {
                                material.base_color_texture = Some(texture);
                                base_uv = coords;
                            } else {
                                if i == 7 {
                                    last_layer_uv = Some(
                                        coords
                                            .iter()
                                            .map(|&[u, v]| [u, v, 0., 0.])
                                            .collect::<Vec<_>>(),
                                    );
                                } else {
                                    for (row, uv) in role_uv.iter_mut().zip(coords) {
                                        row[i - 1] = uv;
                                    }
                                }
                                material.opaque_layers.push(crate::OpaqueLayer {
                                    mode: l.mode,
                                    opacity: l.opacity as f32,
                                    texture,
                                    // Nonordinary scenes never carry varying-alpha
                                    // proofs; the opaque family stays exact.
                                    coverage: l.coverage_from_texture,
                                });
                            }
                        }
                    }
                }
            }
            let start = reference_indices.len();
            for (vertex_index, p) in batch.vertices.iter().enumerate() {
                // Independent canonical point and vector evaluator for the
                // identity-skin reference mesh. No GPU kernel reuse.
                let world = source
                    .deform_point(binding_id, batch.primitive, p.point as usize, &pose)
                    .unwrap();
                let resolved = rows[p.point as usize]
                    .iter()
                    .map(|r| {
                        let slot = &batch.palette[r.joint_slot as usize];
                        ResolvedLinearInfluence {
                            transform: inverse
                                .compose(pose[slot.joint.index()].compose(slot.geometry_to_joint)),
                            weight: r.weight,
                        }
                    })
                    .collect::<Vec<_>>();
                let evaluate = |local| match &binding.deformation {
                    SkinDeformation::LinearTotalOne => evaluate_linear_influences(
                        LinearLinkMode::TotalOneResidual,
                        local,
                        &resolved,
                    )
                    .unwrap(),
                    SkinDeformation::LinearAdditiveOrdered => evaluate_linear_influences(
                        LinearLinkMode::AdditiveOrdered,
                        local,
                        &resolved,
                    )
                    .unwrap(),
                    SkinDeformation::DualQuaternionNormalized => {
                        evaluate_dual_quaternion_influences(local, &resolved).unwrap()
                    }
                    SkinDeformation::BlendedLinearDualQuaternion { weights } => {
                        evaluate_blended_dual_quaternion(
                            local,
                            &resolved,
                            weights
                                .iter()
                                .find(|w| w.primitive == batch.primitive)
                                .unwrap()
                                .weights[p.point as usize],
                        )
                        .unwrap()
                    }
                    _ => unreachable!(),
                };
                let normal = p.normal.unwrap().map(f64::from);
                let a = evaluate(normal);
                let b = evaluate([0.; 3]);
                let n = model.transform_vector(std::array::from_fn(|i| a[i] - b[i]));
                let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
                let position = world.map(|v| v as f32);
                for i in 0..3 {
                    bounds[0][i] = bounds[0][i].min(position[i]);
                    bounds[1][i] = bounds[1][i].max(position[i]);
                }
                reference_indices.push(reference_vertices.len() as u32);
                reference_vertices.push(Vertex {
                    position,
                    normal: n.map(|v| (v / length) as f32),
                    joints: [0; 4],
                    weights: [1., 0., 0., 0.],
                    tex_coord: base_uv[vertex_index],
                    pbr_uv: role_uv[vertex_index],
                    tangent: last_layer_uv
                        .as_ref()
                        .map_or([0.; 4], |uv| uv[vertex_index]),
                    color: [1.; 4],
                });
            }
            reference_parts.push(MaterialPart {
                indices: start..reference_indices.len(),
                material: material.clone(),
            });
            surfaces.push(NonordinarySurface {
                node: batch.node,
                primitive: batch.primitive,
                material,
                role_uv,
                base_uv,
                last_layer_uv,
            });
        }
        let reference = SkinnedRig {
            vertices: reference_vertices,
            indices: reference_indices,
            primitive_count: reference_parts.len(),
            mesh_count: reference_parts.len(),
            material: reference_parts[0].material.clone(),
            material_parts: reference_parts,
            joint_names: vec!["identity".into()],
            joint_nodes: vec![0],
            inverse_bind: vec![Mat4::identity()],
            nodes: vec![GlbNode {
                name: "identity".into(),
                translation: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                children: Vec::new(),
            }],
            animation: None,
        };
        drop(plan);
        (source, surfaces, rest, pose, reference, bounds)
    }
    fn close_bounds(a: [[f32; 3]; 2], b: [[f32; 3]; 2]) {
        for r in 0..2 {
            for i in 0..3 {
                assert!(
                    (a[r][i] - b[r][i]).abs() < 2e-5,
                    "actual {a:?} expected {b:?}"
                );
            }
        }
    }
    #[test]
    fn actual_four_mode_draw_generations_and_bounds() {
        for bytes in FIXTURES {
            let (source, surfaces, rest, pose, reference, bounds) = fixture(bytes);
            let mut candidate = ExplicitScene::new(source, surfaces, 10, rest).unwrap();
            assert!(candidate.update(9, 11, pose.clone()).is_err());
            assert_eq!(candidate.accepted.generation, 10);
            candidate.update(10, 11, pose.clone()).unwrap();
            close_bounds([candidate.accepted.min, candidate.accepted.max], bounds);
            let c: [f32; 3] = std::array::from_fn(|i| {
                reference
                    .vertices
                    .iter()
                    .map(|v| f64::from(v.position[i]))
                    .sum::<f64>() as f32
                    / reference.vertices.len() as f32
            });
            for (a, b) in candidate.accepted.draws[0].centroid.iter().zip(c) {
                assert!((*a - b).abs() < 2e-5);
            }
            assert!((candidate.accepted.draws[0].sort_depth(Mat4::identity()) - c[2]).abs() < 2e-5);
            assert!(candidate.update(11, 12, Vec::new()).is_err());
            assert_eq!(candidate.accepted.generation, 11);
            close_bounds([candidate.accepted.min, candidate.accepted.max], bounds);
        }
    }

    /// Requires actual Vulkan/device and guarded private slot. Compare explicit
    /// shader render plus shared shadow against independent predeformed ordinary
    /// identity mesh. Tolerance only permits edge/subpixel Float32 raster noise.
    #[test]
    #[ignore = "requires guarded native GPU fixture gate"]
    fn actual_four_mode_main_shadow_against_canonical_identity_reference() {
        assert_eq!(std::env::var("M2M_QA_NONORDINARY_GPU").as_deref(), Ok("1"));
        let additional: [&[u8]; 8] = [
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/nonordinary-total-one-roles.fbx"),
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/nonordinary-additive-roles.fbx"),
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/nonordinary-dual-roles.fbx"),
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/nonordinary-blend-roles.fbx"),
            include_bytes!(
                "../../m2m-fbx-transfer/tests/fixtures/nonordinary-total-one-layered.fbx"
            ),
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/nonordinary-total-one-eight.fbx"),
            include_bytes!(
                "../../m2m-fbx-transfer/tests/fixtures/nonordinary-total-one-bump-alpha.fbx"
            ),
            include_bytes!(
                "../../m2m-fbx-transfer/tests/fixtures/nonordinary-dual-displacement.fbx"
            ),
        ];
        for (mode, bytes) in FIXTURES.into_iter().chain(additional).enumerate() {
            let (source, surfaces, rest, pose, reference, bounds) = fixture(bytes);
            let transparent = surfaces.iter().any(|s| s.material.pbr_maps[3].is_some());
            let displaced = surfaces.iter().any(|s| s.material.pbr_maps[4].is_some());
            let mut r = NativeRenderer::new(RendererConfig {
                width: 512,
                height: 512,
                max_frames: 1,
            })
            .unwrap();
            r.load_nonordinary_scene(source, surfaces, 100, rest)
                .unwrap();
            assert_eq!(r.nonordinary_generation(), Some(100));
            assert!(r.set_pose(vec![Mat4::identity().to_array()]).is_err());
            assert!(r.capture_nonordinary_frame(101).is_err());
            r.set_nonordinary_pose(100, 101, pose).unwrap();
            let fit = if displaced {
                [bounds[0].map(|v| v - 1.), bounds[1].map(|v| v + 1.)]
            } else {
                bounds
            };
            close_bounds(r.nonordinary_bounds().unwrap(), fit);
            let c = std::array::from_fn(|i| (bounds[0][i] + bounds[1][i]) * 0.5);
            let eye = [c[0] + 2., c[1] + 2., c[2] + 4.];
            let view = Mat4::look_at(eye, c, [0., 1., 0.]).unwrap();
            let extent = (0..3)
                .map(|i| (bounds[1][i] - bounds[0][i]).powi(2))
                .sum::<f32>()
                .sqrt();
            assert!(extent.is_finite() && extent > 0.);
            let half = if displaced {
                extent * 0.8 + 1.
            } else {
                extent * 0.8
            };
            let projection = Mat4::orthographic(-half, half, -half, half, 0.1, 20.).unwrap();
            r.set_view_proj(projection.multiply(view).to_array());
            // First isolate the actual mesh without the floor receiver, then
            // enable the floor explicitly for an independent cast-shadow test.
            let mesh = r.capture_nonordinary_frame(101).unwrap();
            let floor = crate::FloorGridSettings {
                visible: true,
                ..Default::default()
            };
            r.set_floor_grid(floor).unwrap();
            let on = r.capture_nonordinary_frame(101).unwrap();
            r.set_shadow_strength(0.).unwrap();
            let off = r.capture_nonordinary_frame(101).unwrap();
            r.load_rig(reference).unwrap();
            r.set_pose(vec![Mat4::identity().to_array()]).unwrap();
            let expected_off = r.capture_frame().unwrap();
            r.set_shadow_strength(1.).unwrap();
            let expected_on = r.capture_frame().unwrap();
            r.set_floor_grid(crate::FloorGridSettings::default())
                .unwrap();
            let expected_mesh = r.capture_frame().unwrap();
            let coverage = |frame: &crate::Frame| {
                frame
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] > 0)
                    .count()
            };
            let expected_coverage = coverage(&expected_mesh);
            let actual_coverage = coverage(&mesh);
            eprintln!("mode {mode}: bounds={bounds:?}, mesh coverage={expected_coverage}/{actual_coverage}");
            assert!(
                expected_coverage > 1000,
                "mode {mode}: canonical mesh too small {expected_coverage}"
            );
            assert!(expected_coverage.abs_diff(actual_coverage) < expected_coverage / 100 + 10);
            for (actual, expected) in [
                (&mesh, &expected_mesh),
                (&on, &expected_on),
                (&off, &expected_off),
            ] {
                let n = actual
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(expected.rgba.as_chunks::<4>().0.iter())
                    .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 8))
                    .count();
                assert!(
                    n < expected_coverage / 100 + 10,
                    "mode {mode}: unexpected pixels {n} of mesh coverage {expected_coverage}"
                );
            }
            let changed = |a: &crate::Frame, b: &crate::Frame| {
                a.rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(b.rgba.as_chunks::<4>().0)
                    .filter(|(x, y)| x != y)
                    .count()
            };
            let canonical_shadow = changed(&expected_on, &expected_off);
            let actual_shadow = changed(&on, &off);
            eprintln!(
                "mode {mode}: canonical shadow pixels={canonical_shadow}, actual={actual_shadow}"
            );
            if transparent {
                // Both paths intentionally refuse fully opaque shadows from translucent draw.
                assert_eq!(canonical_shadow, 0);
                assert_eq!(actual_shadow, 0);
            } else {
                assert!(canonical_shadow > 0, "mode {mode}: no reference shadow");
                assert!(actual_shadow > 0, "mode {mode}: no explicit shadow");
            }
            assert!(r.capture_nonordinary_frame(101).is_err());
        }
    }
}
