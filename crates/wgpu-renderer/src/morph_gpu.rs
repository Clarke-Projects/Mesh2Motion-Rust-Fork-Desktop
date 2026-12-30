//! Dynamic shape deltas are uploaded once, scalar weights alone per frame.
//! Ordinary and nonordinary skin paths remain unchanged when no morph plan.
use crate::RendererError;
#[cfg(test)]
use crate::Vertex;
use wgpu::util::DeviceExt;

const MAX_ROWS: usize = 4_000_000;
pub(crate) const MAX_SLOTS: usize = 128;
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Delta {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 3],
}
#[derive(Clone, Debug)]
pub(crate) struct MorphRows {
    pub slots: usize,
    // Vertex-major; exact source row index is also the WGSL vertex_index.
    pub deltas: Vec<Delta>,
}
fn bad(reason: &str) -> RendererError {
    RendererError::InvalidScene(reason.into())
}
impl MorphRows {
    pub(crate) fn new(
        slots: usize,
        deltas: Vec<Delta>,
        vertices: usize,
    ) -> Result<Self, RendererError> {
        if slots == 0
            || slots > MAX_SLOTS
            || vertices == 0
            || slots.checked_mul(vertices) != Some(deltas.len())
            || deltas.len() > MAX_ROWS
            || deltas.iter().any(|d| {
                d.position
                    .into_iter()
                    .chain(d.normal)
                    .chain(d.tangent)
                    .any(|v| !v.is_finite())
            })
        {
            return Err(bad("Dynamic morph row budget/extent/finite values"));
        }
        Ok(Self { slots, deltas })
    }
    pub(crate) fn remap(&self, indices: &[u32]) -> Result<Self, RendererError> {
        let mut rows = Vec::with_capacity(
            indices
                .len()
                .checked_mul(self.slots)
                .filter(|n| *n <= MAX_ROWS)
                .ok_or_else(|| bad("Morph material compaction budget"))?,
        );
        for &idx in indices {
            let start = (idx as usize)
                .checked_mul(self.slots)
                .ok_or_else(|| bad("Morph source vertex index"))?;
            rows.extend_from_slice(
                self.deltas
                    .get(start..start + self.slots)
                    .ok_or_else(|| bad("Morph source vertex row"))?,
            );
        }
        Self::new(self.slots, rows, indices.len())
    }
    pub(crate) fn position(
        &self,
        index: usize,
        base: [f32; 3],
        weights: &[f32],
    ) -> Result<[f32; 3], RendererError> {
        if weights.len() != self.slots {
            return Err(bad("Dynamic morph weight extent"));
        }
        let mut out = base;
        let start = index
            .checked_mul(self.slots)
            .ok_or_else(|| bad("Morph source vertex index"))?;
        for (row, &w) in self
            .deltas
            .get(start..start + self.slots)
            .ok_or_else(|| bad("Morph source vertex row"))?
            .iter()
            .zip(weights)
        {
            for (p, d) in out.iter_mut().zip(row.position) {
                *p += w * d;
            }
        }
        if out.iter().any(|v| !v.is_finite()) {
            return Err(bad("Nonfinite morph position"));
        }
        Ok(out)
    }
    #[cfg(test)]
    pub(crate) fn cpu_reference(
        &self,
        vertices: &[Vertex],
        weights: &[f32],
    ) -> Result<Vec<Vertex>, RendererError> {
        let mut out = vertices.to_vec();
        for (i, v) in out.iter_mut().enumerate() {
            v.position = self.position(i, v.position, weights)?;
            let start = i * self.slots;
            let source = &self.deltas[start..start + self.slots];
            for (normal, tangent) in [(true, false), (false, true)] {
                if tangent && v.tangent[3] == 0. {
                    continue;
                }
                let base = if normal {
                    v.normal
                } else {
                    [v.tangent[0], v.tangent[1], v.tangent[2]]
                };
                let mut value = base;
                let mut changed = false;
                for (d, &w) in source.iter().zip(weights) {
                    let delta = if normal { d.normal } else { d.tangent };
                    changed |= w != 0. && delta != [0.; 3];
                    for (a, b) in value.iter_mut().zip(delta) {
                        *a += w * b;
                    }
                }
                if changed {
                    let l = value.iter().map(|x| x * x).sum::<f32>().sqrt();
                    if !l.is_finite() || l < 1e-10 {
                        return Err(bad("Degenerate morph direction"));
                    }
                    value = value.map(|x| x / l);
                }
                if normal {
                    v.normal = value
                } else {
                    v.tangent[..3].copy_from_slice(&value);
                }
            }
        }
        Ok(out)
    }
}
pub(crate) struct GpuMorph {
    pub layout: wgpu::BindGroupLayout,
    pub bind_group: wgpu::BindGroup,
    _deltas: wgpu::Buffer,
    weights: wgpu::Buffer,
    slots: usize,
}
impl GpuMorph {
    pub(crate) fn new(device: &wgpu::Device, rows: &MorphRows) -> Result<Self, RendererError> {
        let limits = device.limits();
        let size = rows
            .deltas
            .len()
            .checked_mul(48)
            .ok_or_else(|| bad("Morph GPU byte overflow"))? as u64;
        if size > u64::from(limits.max_storage_buffer_binding_size)
            || size > limits.max_buffer_size
            || limits.max_bind_groups < 2
            || limits.max_storage_buffers_per_shader_stage < 2
        {
            return Err(bad("GPU storage limits for dynamic morphs"));
        }
        let bytes = rows
            .deltas
            .iter()
            .flat_map(|d| [d.position, d.normal, d.tangent])
            .flat_map(|p| [p[0], p[1], p[2], 0.])
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let deltas = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("immutable source morph deltas"),
            contents: &bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let weights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dynamic scalar morph weights"),
            size: ((rows.slots + 1) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("morph vertex data"),
            entries: &[0, 1].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }),
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("morph vertex data"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: deltas.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: weights.as_entire_binding(),
                },
            ],
        });
        Ok(Self {
            layout,
            bind_group,
            _deltas: deltas,
            weights,
            slots: rows.slots,
        })
    }
    pub(crate) fn upload(&self, queue: &wgpu::Queue, weights: &[f32]) -> Result<(), RendererError> {
        if weights.len() != self.slots || weights.iter().any(|w| !w.is_finite()) {
            return Err(bad("Dynamic morph weight extent/finite values"));
        }
        let bytes = std::iter::once(self.slots as f32)
            .chain(weights.iter().copied())
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        queue.write_buffer(&self.weights, 0, &bytes);
        Ok(())
    }
}
const WGSL: &str = r#"
struct ShapeDelta { position:vec4f, normal:vec4f, tangent:vec4f };
@group(1) @binding(0) var<storage,read> m2m_shape_deltas:array<ShapeDelta>;
@group(1) @binding(1) var<storage,read> m2m_shape_weights:array<f32>;
struct ShapeResult { p:vec3f,n:vec3f,t:vec3f };
fn m2m_shape(vertex:u32,p:vec3f,n:vec3f,t:vec3f)->ShapeResult{
    var out:ShapeResult;
    out.p=p;out.n=n;out.t=t;
    var change_n=false;var change_t=false;
    let count=u32(m2m_shape_weights[0]);
    for(var i=0u;i<count;i++){
        let delta=m2m_shape_deltas[vertex*count+i];
        let w=m2m_shape_weights[i+1u];
        out.p+=w*delta.position.xyz;
        out.n+=w*delta.normal.xyz;
        out.t+=w*delta.tangent.xyz;
        change_n=change_n||(w!=0.&&any(delta.normal.xyz!=vec3f(0.)));
        change_t=change_t||(w!=0.&&any(delta.tangent.xyz!=vec3f(0.)));
    }
    if change_n {out.n=normalize(out.n);}
    if change_t {out.t=normalize(out.t);}
    return out;
}
"#;
pub(crate) fn shader(base: &str, shadow: bool) -> String {
    let (signature, replace) = if shadow {
        ("fn vs_shadow(input: VertexIn) -> ShadowVertex {","fn vs_shadow(input: VertexIn,@builtin(vertex_index) vertex:u32) -> ShadowVertex {\n    let morph=m2m_shape(vertex,input.position,input.normal,vec3f(0.));")
    } else {
        ("fn vs_main(input: VertexIn) -> VertexOut {","fn vs_main(input: VertexIn,@builtin(vertex_index) vertex:u32) -> VertexOut {\n    let morph=m2m_shape(vertex,input.position,input.normal,input.tangent.xyz);")
    };
    // Replace only actual vertex-stage operands, not fragment-stage inputs.
    assert!(base.contains(signature));
    let mut out = base.replacen(signature, replace, 1);
    if shadow {
        out = out
            .replacen(
                "skin*vec4f(input.position,1.0)",
                "skin*vec4f(morph.p,1.0)",
                1,
            )
            .replacen("skin*vec4f(input.normal,0.0)", "skin*vec4f(morph.n,0.0)", 1);
    } else {
        out = out
            .replacen(
                "skin * vec4f(input.position, 1.0)",
                "skin * vec4f(morph.p, 1.0)",
                1,
            )
            .replacen(
                "skin * vec4f(input.normal, 0.0)",
                "skin * vec4f(morph.n, 0.0)",
                1,
            )
            .replacen(
                "skin*vec4f(input.tangent.xyz,0.0)",
                "skin*vec4f(morph.t,0.0)",
                1,
            );
    }
    format!("{WGSL}\n{out}")
}

/// Immutable geometry plus canonical animation source. The native renderer
/// owns scalar sampling; no caller-authored weight array or second evaluator.
#[derive(Debug, Clone)]
pub struct AnimatedMorphRig {
    pub(crate) rig: crate::SkinnedRig,
    pub(crate) rows: MorphRows,
    pub(crate) source: m2m_scene::ValidatedScene,
    pub(crate) node: m2m_scene::NodeId,
    pub(crate) pose_tracks: std::collections::HashMap<usize, crate::NodeTrack>,
}
impl AnimatedMorphRig {
    pub fn duration(&self) -> f64 {
        self.source.scene().clips[0].duration
    }
    pub fn rig(&self) -> &crate::SkinnedRig {
        &self.rig
    }
    pub fn pose_at(&self, time: f64) -> Result<Vec<[f32; 16]>, RendererError> {
        if !time.is_finite() || time < 0. || time > self.duration() {
            return Err(bad("Dynamic source pose time outside clip"));
        }
        self.rig
            .indexed_skin_matrices(&self.pose_tracks, time as f32)
    }

    pub(crate) fn weights(&self, time: f64) -> Result<Vec<f32>, RendererError> {
        let values = self
            .source
            .sample_morph_weights(m2m_scene::ClipId::new(0), self.node, time)
            .map_err(|e| bad(&e.to_string()))?;
        let values = values.into_iter().map(|v| v as f32).collect::<Vec<_>>();
        if values.iter().any(|v| !v.is_finite()) {
            return Err(bad("Dynamic morph weight Float32 overflow"));
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use crate::{BackendKind, OffscreenRenderer, RendererConfig, SkinnedRig};
    const SOURCE: &[u8] =
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/skinned-animated-morph.glb");
    #[test]
    fn actual_morph_source_rows_and_weights_match_canonical_geometry() {
        let m = SkinnedRig::load_animated_morph_bytes(SOURCE).unwrap();
        assert_eq!(m.rows.slots, 2);
        let mesh = m.source.scene().nodes[m.node.index()]
            .instance
            .as_ref()
            .unwrap()
            .mesh;
        let p = m.source.scene().meshes[mesh.index()].primitives[0];
        for i in 0..=24 {
            let time = (i as f64 / 24. + 1. / 24.).min(m.duration());
            let weights = m.weights(time).unwrap();
            let vertices = m.rows.cpu_reference(&m.rig.vertices, &weights).unwrap();
            for (j, v) in vertices.iter().enumerate() {
                let expected = m
                    .source
                    .morph_point_at(m2m_scene::ClipId::new(0), m.node, p, j, time)
                    .unwrap();
                assert!(expected
                    .iter()
                    .zip(v.position)
                    .all(|(a, b)| (a - f64::from(b)).abs() < 2e-6));
            }
        }
        assert!(m.weights(-1.).is_err());
    }
    #[test]
    #[ignore = "actual Vulkan main, shadow, and wireframe dynamic source morph"]
    fn actual_dynamic_morph_gpu_matches_immutable_cpu_reference() {
        let m = SkinnedRig::load_animated_morph_bytes(SOURCE).unwrap();
        let config = RendererConfig {
            width: 512,
            height: 512,
            max_frames: 1,
        };
        let mut reference = OffscreenRenderer::new(config).unwrap();
        let mut actual = OffscreenRenderer::new(config).unwrap();
        assert_eq!(actual.backend(), BackendKind::Vulkan);
        let original = m.rig.clone();
        let times = [0., 1. / 24., 7. / 24., 13. / 24., 25. / 24. - 1e-7];
        let reference_rigs = times
            .iter()
            .map(|&time| {
                let mut r = original.clone();
                r.vertices = m
                    .rows
                    .cpu_reference(&r.vertices, &m.weights(time).unwrap())
                    .unwrap();
                r
            })
            .collect::<Vec<_>>();
        actual.load_animated_morph_rig(m).unwrap();
        let mut outputs = Vec::new();
        for strength in [0., 1.] {
            actual.set_shadow_strength(strength);
            reference.set_shadow_strength(strength);
            for (i, &time) in times.iter().enumerate() {
                actual.set_morph_time(time).unwrap();
                reference.load_rig(reference_rigs[i].clone()).unwrap();
                let a = actual.render_frame().unwrap();
                let b = reference.render_frame().unwrap();
                let differing = a
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(b.rgba.as_chunks::<4>().0.iter())
                    .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 2))
                    .count();
                assert!(
                    differing < 40,
                    "time {time} shadow {strength}: {differing} pixels differ"
                );
                assert_eq!(a.rgba, actual.render_frame().unwrap().rgba);
                if strength == 1. {
                    outputs.push(a.rgba);
                }
            }
        }
        assert_ne!(
            outputs[0], outputs[3],
            "actual deformation must alter rendered pixels"
        );
        actual.set_wireframe(true);
        reference.set_wireframe(true);
        actual.set_morph_time(times[3]).unwrap();
        reference.load_rig(reference_rigs[3].clone()).unwrap();
        let a = actual.render_frame().unwrap();
        let b = reference.render_frame().unwrap();
        let changed = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .filter(|(x, y)| x.abs_diff(**y) > 2)
            .count();
        assert!(changed < 100, "wireframe changed channels {changed}");
    }
}

#[cfg(test)]
mod combined_tests {
    use crate::{BackendKind, Mat4, OffscreenRenderer, RendererConfig, SkinnedRig};
    const SOURCE: &[u8] =
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/skinned-combined-morph.glb");
    #[test]
    fn actual_combined_source_morph_and_bone_pose_match_blender() {
        let m = SkinnedRig::load_animated_morph_bytes(SOURCE).unwrap();
        assert!(!m.pose_tracks.is_empty());
        let oracle: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../m2m-fbx-transfer/tests/fixtures/skinned-combined-morph-oracle.json"
        ))
        .unwrap();
        let clip = &m.source.scene().clips[0];
        let first = clip
            .channels
            .iter()
            .find_map(|c| {
                if let m2m_scene::ChannelValue::MorphWeights(t) = &c.values {
                    Some(t.keys[0].time)
                } else {
                    None
                }
            })
            .unwrap();
        let mut previous = None;
        for sample in oracle["samples"].as_array().unwrap() {
            let t = (first + sample["seconds"].as_f64().unwrap()).min(m.duration());
            let pose = m.pose_at(t).unwrap();
            let weights = m.weights(t).unwrap();
            let rows = m.rows.cpu_reference(&m.rig.vertices, &weights).unwrap();
            let actual = rows
                .iter()
                .map(|v| {
                    let mut out = [0.; 3];
                    for (&j, &w) in v.joints.iter().zip(&v.weights) {
                        let p = Mat4::from_array(pose[j as usize]).transform_point(v.position);
                        for i in 0..3 {
                            out[i] += p[i] * w;
                        }
                    }
                    out
                })
                .collect::<Vec<_>>();
            let expected = sample["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| {
                    [
                        v[0].as_f64().unwrap(),
                        v[2].as_f64().unwrap(),
                        -v[1].as_f64().unwrap(),
                    ]
                })
                .collect::<Vec<_>>();
            let near = |p: &[f32; 3], q: &[f64; 3]| {
                p.iter()
                    .zip(q)
                    .all(|(&a, &b)| (f64::from(a) - b).abs() < 2e-5)
            };
            assert!(
                actual.iter().all(|p| expected.iter().any(|q| near(p, q))),
                "time {t}: {actual:?} {expected:?}"
            );
            assert!(expected.iter().all(|q| actual.iter().any(|p| near(p, q))));
            if sample["frame"] == 13 {
                assert_ne!(previous.as_ref().unwrap(), &pose);
            }
            previous = Some(pose);
        }
    }
    #[test]
    #[ignore = "actual Vulkan simultaneous bone-and-shape playback"]
    fn actual_combined_source_gpu_matches_synchronized_cpu_pose() {
        let m = SkinnedRig::load_animated_morph_bytes(SOURCE).unwrap();
        let times = [0., 0.25, 0.5, 0.75, 1.];
        let states = times
            .iter()
            .map(|&time| {
                let mut r = m.rig.clone();
                r.vertices = m
                    .rows
                    .cpu_reference(&r.vertices, &m.weights(time).unwrap())
                    .unwrap();
                (r, m.pose_at(time).unwrap())
            })
            .collect::<Vec<_>>();
        let mut actual = OffscreenRenderer::new(RendererConfig {
            width: 512,
            height: 512,
            max_frames: 1,
        })
        .unwrap();
        let mut expected = OffscreenRenderer::new(RendererConfig {
            width: 512,
            height: 512,
            max_frames: 1,
        })
        .unwrap();
        assert_eq!(actual.backend(), BackendKind::Vulkan);
        actual.load_animated_morph_rig(m).unwrap();
        assert!(actual.set_pose(states[0].1.clone()).is_err());
        let mut previous = None;
        for (i, &time) in times.iter().enumerate() {
            actual.set_morph_time(time).unwrap();
            expected.load_rig(states[i].0.clone()).unwrap();
            expected.set_pose(states[i].1.clone()).unwrap();
            let a = actual.render_frame().unwrap();
            let b = expected.render_frame().unwrap();
            let differing = a
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(b.rgba.as_chunks::<4>().0.iter())
                .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 2))
                .count();
            assert!(differing < 40, "time {time}: {differing} pixels differ");
            if let Some(old) = previous {
                assert_ne!(old, a.rgba);
            }
            previous = Some(a.rgba);
        }
    }
}
