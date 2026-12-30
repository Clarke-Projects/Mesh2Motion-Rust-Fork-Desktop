//! Per-draw explicit FBX linear modes; isolated candidate, not an enabled route.
//! Source F310a4ff DrawPlan::position and skin_glsl::nonordinary_skin_program.
//! Source rows remain f64 in Scene; renderer narrows only its private upload.
//! Do not sort, normalize, deduplicate, truncate or merge mesh attachment draws.

use crate::math::Mat4;
use m2m_scene::Affine64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Mode {
    TotalOne = 1,
    AdditiveOrdered = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    UnsupportedMode,
    PaletteExtent,
    RowExtent,
    InvalidJoint,
    DuplicateJoint,
    NegativeWeight,
    TotalAboveOne,
    Narrowing,
    InvalidAttachment,
    NonfiniteDeformation,
    UnsupportedNormalAttachment,
    UnsupportedTangent,
    UnsupportedBlend,
}

impl Mode {
    pub fn from_source(mode: &m2m_scene::SkinDeformation) -> Result<Self, Refusal> {
        match mode {
            m2m_scene::SkinDeformation::LinearTotalOne => Ok(Self::TotalOne),
            m2m_scene::SkinDeformation::LinearAdditiveOrdered => Ok(Self::AdditiveOrdered),
            _ => Err(Refusal::UnsupportedMode),
        }
    }
}

fn narrow(v: f64) -> Result<f32, Refusal> {
    let n = v as f32;
    if n.is_finite() && (v == 0. || n != 0.) {
        Ok(n)
    } else {
        Err(Refusal::Narrowing)
    }
}
fn affine(a: Affine64) -> Result<[f32; 16], Refusal> {
    let mut m = [0.; 16];
    for c in 0..4 {
        for r in 0..3 {
            m[c * 4 + r] = narrow(a.0[c * 3 + r])?;
        }
    }
    m[15] = 1.;
    Ok(m)
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}
impl Row {
    /// Preserve actual cluster application order, even authored zero slots.
    /// Empty rows remain at rest. Padding uses valid slot zero with zero weight.
    pub fn from_source(mode: Mode, joints: usize, row: &[(u32, f64)]) -> Result<Self, Refusal> {
        if joints == 0 || joints > 256 {
            return Err(Refusal::PaletteExtent);
        }
        if row.len() > 4 {
            return Err(Refusal::RowExtent);
        }
        let mut packed = Self {
            joints: [0; 4],
            weights: [0.; 4],
        };
        let mut seen = [false; 256];
        let mut sum = 0.;
        for (i, &(slot, weight)) in row.iter().enumerate() {
            if slot as usize >= joints {
                return Err(Refusal::InvalidJoint);
            }
            if seen[slot as usize] {
                return Err(Refusal::DuplicateJoint);
            }
            seen[slot as usize] = true;
            if weight < 0. {
                return Err(Refusal::NegativeWeight);
            }
            packed.joints[i] = slot as u16;
            packed.weights[i] = narrow(weight)?;
            sum += weight;
        }
        if !sum.is_finite() {
            return Err(Refusal::Narrowing);
        }
        if mode == Mode::TotalOne && sum > 1. {
            return Err(Refusal::TotalAboveOne);
        }
        Ok(packed)
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub mode: Mode,
    // These are attachment-local joint transforms, not legacy world skin matrices.
    model: [f32; 16],
    locals: Vec<[f32; 16]>,
}

impl Frame {
    /// M=current node world * geometry_to_node. Never bind-time M.
    /// local[j]=M^-1 * current joint world[j] * geometry_to_joint[j].
    pub fn new(
        mode: Mode,
        model: Affine64,
        world_bind: &[(Affine64, Affine64)],
    ) -> Result<Self, Refusal> {
        if world_bind.is_empty() || world_bind.len() > 256 {
            return Err(Refusal::PaletteExtent);
        }
        let inv = model.inverse().ok_or(Refusal::InvalidAttachment)?;
        let local =
            |(world, bind): &(Affine64, Affine64)| affine(inv.compose(world.compose(*bind)));
        let locals = world_bind
            .iter()
            .map(local)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            mode,
            model: affine(model)?,
            locals,
        })
    }

    pub fn locals(&self) -> &[[f32; 16]] {
        &self.locals
    }
    pub fn model(&self) -> [f32; 16] {
        self.model
    }

    /// The installed GLSL normal path applies the local affine vector, then
    /// mesh inverse-transpose. Existing WGSL applies world skin to vectors.
    /// These directions are equivalent only for positive uniform orthogonal
    /// mesh attachment. Refuse non-uniform/reflected/sheared attachment until
    /// an explicit normal matrix has its own visual oracle. Tangents and
    /// transparent sort also need dedicated acceptance, not LBS fallback.
    pub fn check_surface(
        &self,
        authored_tangent: bool,
        normal_map: bool,
        blended: bool,
    ) -> Result<(), Refusal> {
        if authored_tangent || normal_map {
            return Err(Refusal::UnsupportedTangent);
        }
        if blended {
            return Err(Refusal::UnsupportedBlend);
        }
        let m = self.model;
        let x = [m[0], m[1], m[2]];
        let y = [m[4], m[5], m[6]];
        let z = [m[8], m[9], m[10]];
        let dot = |a: [f32; 3], b: [f32; 3]| {
            a.iter()
                .zip(b)
                .map(|(x, y)| f64::from(*x) * f64::from(y))
                .sum::<f64>()
        };
        let lengths = [dot(x, x), dot(y, y), dot(z, z)];
        let scale2 = lengths[0];
        let det = f64::from(x[0])
            * (f64::from(y[1]) * f64::from(z[2]) - f64::from(y[2]) * f64::from(z[1]))
            - f64::from(x[1])
                * (f64::from(y[0]) * f64::from(z[2]) - f64::from(y[2]) * f64::from(z[0]))
            + f64::from(x[2])
                * (f64::from(y[0]) * f64::from(z[1]) - f64::from(y[1]) * f64::from(z[0]));
        if scale2 <= 0.
            || det <= 0.
            || lengths.iter().any(|v| (v - scale2).abs() > scale2 * 1e-5)
            || [dot(x, y), dot(x, z), dot(y, z)]
                .iter()
                .any(|v| v.abs() > scale2 * 1e-5)
        {
            return Err(Refusal::UnsupportedNormalAttachment);
        }
        Ok(())
    }

    /// Same f32 algebra as shader (used for CPU shadow/camera fitting).
    /// For source truth use ValidatedScene::deform_point, not this approximation.
    pub fn world_skin(&self, row: Row) -> Result<[f32; 16], Refusal> {
        let id = Mat4::identity().to_array();
        let mut matrices = [[0.; 16]; 4];
        for (i, slot) in row.joints.iter().enumerate() {
            matrices[i] = *self
                .locals
                .get(*slot as usize)
                .ok_or(Refusal::InvalidJoint)?;
        }
        let w = row.weights;
        let mut local = match self.mode {
            Mode::TotalOne => {
                let residual = 1. - ((w[0] + w[1]) + w[2] + w[3]);
                std::array::from_fn(|k| {
                    matrices[0][k] * w[0]
                        + matrices[1][k] * w[1]
                        + matrices[2][k] * w[2]
                        + matrices[3][k] * w[3]
                        + id[k] * residual
                })
            }
            Mode::AdditiveOrdered => {
                let mut out = Mat4::identity();
                for i in 0..4 {
                    let step = std::array::from_fn(|k| id[k] + w[i] * (matrices[i][k] - id[k]));
                    out = Mat4::from_array(step).multiply(out);
                }
                out.to_array()
            }
        };
        // Preserve the affine homogeneous row exactly despite Float32 sum rounding.
        local[3] = 0.;
        local[7] = 0.;
        local[11] = 0.;
        local[15] = 1.;
        let world = Mat4::from_array(self.model)
            .multiply(Mat4::from_array(local))
            .to_array();
        if world.iter().all(|v| v.is_finite()) {
            Ok(world)
        } else {
            Err(Refusal::NonfiniteDeformation)
        }
    }

    pub fn point(&self, row: Row, position: [f32; 3]) -> Result<[f32; 3], Refusal> {
        // Use shader affine xyz explicitly (mat4x4 * vec4(position,1)).
        let m = self.world_skin(row)?;
        let result = std::array::from_fn(|r| {
            m[r] * position[0] + m[4 + r] * position[1] + m[8 + r] * position[2] + m[12 + r]
        });
        if result.iter().all(|v| v.is_finite()) {
            Ok(result)
        } else {
            Err(Refusal::NonfiniteDeformation)
        }
    }

    /// Validate vector normalization pre-upload. Does not replace source
    /// normals with recomputed shading or silently ignore collapsed normals.
    pub fn check_normal(&self, row: Row, normal: [f32; 3]) -> Result<(), Refusal> {
        let m = self.world_skin(row)?;
        let v: [f32; 3] =
            std::array::from_fn(|r| m[r] * normal[0] + m[4 + r] * normal[1] + m[8 + r] * normal[2]);
        let length2 = v.iter().map(|n| n * n).sum::<f32>();
        if length2.is_finite() && length2 > 0. {
            Ok(())
        } else {
            Err(Refusal::NonfiniteDeformation)
        }
    }

    /// Append to both main and shadow uniform blocks after existing fields.
    /// 16-byte aligned model matrix then vec4u (mode, 0,0,0), 80 bytes.
    pub fn uniform_tail(&self) -> [u8; 80] {
        let mut out = [0; 80];
        for (i, n) in self.model.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&n.to_le_bytes());
        }
        out[64..68].copy_from_slice(&(self.mode as u32).to_le_bytes());
        out
    }
}

/// Identical helper should be included by both shader modules; branch zero
/// is exactly the existing ordinary sum. The mode/palette/model are per draw.
/// CPU mode validation is mandatory; unknown modes never enter GPU.
pub const SHADER_FN: &str = r#"
fn m2m_affine(m:mat4x4f)->mat4x4f {
    return mat4x4f(vec4f(m[0].xyz,0.),vec4f(m[1].xyz,0.),vec4f(m[2].xyz,0.),vec4f(m[3].xyz,1.));
}
fn m2m_world_skin(mode:u32,model:mat4x4f,j0:mat4x4f,j1:mat4x4f,j2:mat4x4f,j3:mat4x4f,w:vec4f)->mat4x4f {
    let linear=j0*w.x+j1*w.y+j2*w.z+j3*w.w;
    if mode==0u {return linear;}
    let identity=mat4x4f(vec4f(1.,0.,0.,0.),vec4f(0.,1.,0.,0.),vec4f(0.,0.,1.,0.),vec4f(0.,0.,0.,1.));
    if mode==1u {
        let residual=1.-(w.x+w.y+w.z+w.w);
        return model*m2m_affine(linear+identity*residual);
    }
    let s0=identity+(j0-identity)*w.x;
    let s1=identity+(j1-identity)*w.y;
    let s2=identity+(j2-identity)*w.z;
    let s3=identity+(j3-identity)*w.w;
    return model*m2m_affine(s3*(s2*(s1*s0)));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    fn compare(a: [f32; 3], b: [f64; 3]) {
        for i in 0..3 {
            assert!(
                (f64::from(a[i]) - b[i]).abs() < 2e-5,
                "actual {a:?}, expected {b:?}"
            );
        }
    }
    #[test]
    fn residual_and_ordered_cluster_semantics_in_current_attachment() {
        let model = Affine64::translation([3., 2., 1.]);
        let rotation = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
        let world_bind = [
            (model.compose(rotation), Affine64::IDENTITY),
            (
                model.compose(Affine64::translation([2., 0., 0.])),
                Affine64::IDENTITY,
            ),
        ];
        let p = [1., 1., 0.];
        let a = Frame::new(Mode::AdditiveOrdered, model, &world_bind).unwrap();
        let row = Row::from_source(a.mode, 2, &[(0, 0.5), (1, 0.75)]).unwrap();
        compare(a.point(row, p).unwrap(), [4.5, 3., 1.]);
        let reversed = Row::from_source(a.mode, 2, &[(1, 0.75), (0, 0.5)]).unwrap();
        compare(a.point(reversed, p).unwrap(), [3.75, 3.75, 1.]);
        let t = Frame::new(Mode::TotalOne, model, &world_bind).unwrap();
        let row = Row::from_source(t.mode, 2, &[(0, 0.25), (1, 0.5)]).unwrap();
        compare(t.point(row, p).unwrap(), [4.5, 3., 1.]);
        let empty = Row::from_source(t.mode, 2, &[]).unwrap();
        compare(t.point(empty, p).unwrap(), [4., 3., 1.]);
        t.check_surface(false, false, false).unwrap();
        t.check_normal(row, [0., 0., 1.]).unwrap();
        assert_eq!(&t.uniform_tail()[64..68], &1u32.to_le_bytes());
    }
    #[test]
    fn refuses_unsupported_inputs_without_truncating() {
        let m = Mode::TotalOne;
        assert_eq!(
            Row::from_source(m, 2, &[(0, 1.00001)]).unwrap_err(),
            Refusal::TotalAboveOne
        );
        assert_eq!(
            Row::from_source(m, 2, &[(0, -1.)]).unwrap_err(),
            Refusal::NegativeWeight
        );
        assert_eq!(
            Row::from_source(m, 2, &[(2, 0.)]).unwrap_err(),
            Refusal::InvalidJoint
        );
        assert_eq!(
            Row::from_source(m, 2, &[(1, 0.), (1, 0.)]).unwrap_err(),
            Refusal::DuplicateJoint
        );
        assert_eq!(
            Row::from_source(m, 2, &[(1, 1e-100)]).unwrap_err(),
            Refusal::Narrowing
        );
        let nonuniform = Affine64([2., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]);
        let frame = Frame::new(m, nonuniform, &[(Affine64::IDENTITY, Affine64::IDENTITY)]).unwrap();
        assert_eq!(
            frame.check_surface(false, false, false),
            Err(Refusal::UnsupportedNormalAttachment)
        );
        assert_eq!(
            frame.check_surface(true, false, false),
            Err(Refusal::UnsupportedTangent)
        );
        assert_eq!(
            frame.check_surface(false, false, true),
            Err(Refusal::UnsupportedBlend)
        );
    }
    // Append inside nonordinary_skin_gpu.rs test module after F310a4ff merge.
    // Dev dependency: m2m-fbx-transfer = { path = "../m2m-fbx-transfer" }.
    // Uses actual imported scene, not handcrafted replacement of geometry/rows.
    #[test]
    fn actual_total_one_and_additive_source_rows_match_current_attachment() {
        use m2m_fbx_transfer::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
        use m2m_scene::{BindEvidence, BindingId, NodeId};
        for (bytes, mode) in [
            (
                include_bytes!("../../m2m-fbx-transfer/tests/fixtures/generic-skin-total-one.fbx")
                    .as_slice(),
                Mode::TotalOne,
            ),
            (
                include_bytes!(
                    "../../m2m-fbx-transfer/tests/fixtures/generic-skin-additive-order.fbx"
                )
                .as_slice(),
                Mode::AdditiveOrdered,
            ),
        ] {
            let (transfer, validated) = decode_unassociated_nonordinary_skin_scene(bytes).unwrap();
            let scene = validated.scene();
            let binding = &scene.bindings[0];
            let skin = &scene.skins[binding.skin.index()];
            let owner = transfer.bindings[0].node;
            assert_eq!(Mode::from_source(&binding.deformation).unwrap(), mode);
            let mut pose = (0..scene.nodes.len())
                .map(|i| validated.world(NodeId::new(i as u32)).unwrap())
                .collect::<Vec<_>>();
            let geo = scene.nodes[owner]
                .instance
                .as_ref()
                .unwrap()
                .geometry_to_node;
            let BindEvidence::ExplicitWorld { joints, .. } = &binding.evidence else {
                panic!("missing explicit binds")
            };
            let rotation = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
            // A non-identity current attachment different from bind, plus noncommuting
            // cluster operators (ordered Additive is not just weighted translation).
            let initial = pose[owner];
            for movement in [[0., 0., 0.], [3., -2., 1.]] {
                pose[owner] = Affine64::translation(movement).compose(initial);
                let model = pose[owner].compose(geo);
                let effective = [rotation, Affine64::translation([2., 0., 0.])];
                for (slot, effective) in effective.into_iter().enumerate() {
                    pose[skin.joints[slot].index()] = model
                        .compose(effective)
                        .compose(joints[slot].geometry_to_bone.inverse().unwrap());
                }
                let palette = skin
                    .joints
                    .iter()
                    .zip(joints)
                    .map(|(joint, bind)| (pose[joint.index()], bind.geometry_to_bone))
                    .collect::<Vec<_>>();
                let frame = Frame::new(mode, model, &palette).unwrap();
                frame.check_surface(false, false, false).unwrap();
                for source_rows in &binding.influences {
                    let primitive = &scene.primitives[source_rows.primitive.index()];
                    for (cp, raw) in source_rows.rows.iter().enumerate() {
                        let source = raw
                            .iter()
                            .map(|inf| (inf.joint_slot, inf.weight))
                            .collect::<Vec<_>>();
                        let row = Row::from_source(mode, palette.len(), &source).unwrap();
                        for (i, (joint, weight)) in source.iter().enumerate() {
                            assert_eq!(row.joints[i] as u32, *joint);
                            assert_eq!(row.weights[i], *weight as f32);
                        }
                        let actual = frame
                            .point(row, primitive.positions[cp].map(|v| v as f32))
                            .unwrap();
                        let expected = validated
                            .deform_point(BindingId::new(0), source_rows.primitive, cp, &pose)
                            .unwrap();
                        for i in 0..3 {
                            assert!(
                                (f64::from(actual[i]) - expected[i]).abs() < 2e-5,
                                "{mode:?} cp={cp} got {actual:?}, expected {expected:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}
