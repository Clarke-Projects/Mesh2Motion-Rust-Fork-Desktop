//! Isolated explicit FBX DQ/blended GPU candidate, F310a4ff source semantics.
//! Requires nonordinary_skin_gpu (linear mode scratch), not enabled by itself.
//! DQ source authority: m2m_scene::skin_deformation.rs, local_trs_for_world;
//! source shader authority: m2m_scene_render_plan::skin_glsl.rs.
//! CPU chooses the canonical running-accumulator hemisphere per accepted pose.
//! A four-bit mask travels with each expanded vertex to both GPU passes.
//! Float32 dot ties cannot change the canonical f64 source hemisphere.

use crate::{
    math::Mat4,
    nonordinary_skin_gpu::{Frame, Mode as LinearMode, Refusal as LinearRefusal},
};
use m2m_scene::{local_trs_for_world, Affine64, SkinDeformation};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum DqMode {
    DualQuaternion = 3,
    BlendedLinearDualQuaternion = 4,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DqRefusal {
    UnsupportedMode,
    AttachmentOrPalette(LinearRefusal),
    InvalidWeight,
    BlendFactor,
    RowExtent,
    InvalidJoint,
    DuplicateJoint,
    NonrigidTransform,
    DegenerateRotation,
    Narrowing,
    NonfiniteResult,
}
impl DqMode {
    pub fn from_source(mode: &SkinDeformation) -> Result<Self, DqRefusal> {
        match mode {
            SkinDeformation::DualQuaternionNormalized => Ok(Self::DualQuaternion),
            SkinDeformation::BlendedLinearDualQuaternion { .. } => {
                Ok(Self::BlendedLinearDualQuaternion)
            }
            _ => Err(DqRefusal::UnsupportedMode),
        }
    }
}
fn narrow(v: f64) -> Result<f32, DqRefusal> {
    let n = v as f32;
    if n.is_finite() && (v == 0. || n != 0.) {
        Ok(n)
    } else {
        Err(DqRefusal::Narrowing)
    }
}
fn pack4(v: [f64; 4]) -> Result<[f32; 4], DqRefusal> {
    // Derived rigid-matrix quaternion components can have tiny cancellation
    // residues. IEEE f32 rounding to zero is valid for these computed
    // components, not for authored positive influence weights or blend.
    let packed = v.map(|value| value as f32);
    if packed.iter().all(|v| v.is_finite()) {
        Ok(packed)
    } else {
        Err(DqRefusal::Narrowing)
    }
}
fn dot64(a: [f64; 4], b: [f64; 4]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn mul64(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [x, y, z, w] = a;
    let [u, v, t, s] = b;
    [
        w * u + x * s + y * t - z * v,
        w * v - x * t + y * s + z * u,
        w * t + x * v - y * u + z * s,
        w * s - x * u - y * v - z * t,
    ]
}
fn dot32(a: [f32; 4], b: [f32; 4]) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn mul32(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = a;
    let [u, v, t, s] = b;
    [
        w * u + x * s + y * t - z * v,
        w * v - x * t + y * s + z * u,
        w * t + x * v - y * u + z * s,
        w * s - x * u - y * v - z * t,
    ]
}

#[derive(Clone, Copy, Debug)]
struct Pair {
    real64: [f64; 4],
    real: [f32; 4],
    dual: [f32; 4],
}
impl Pair {
    fn from_affine(local: Affine64) -> Result<Self, DqRefusal> {
        let t = local_trs_for_world(Affine64::IDENTITY, local, [1.; 3])
            .map_err(|_| DqRefusal::NonrigidTransform)?;
        let real64 = t.rotation;
        let [x, y, z] = t.translation;
        let dual64 = mul64([x, y, z, 0.], real64).map(|v| v * 0.5);
        Ok(Self {
            real64,
            real: pack4(real64)?,
            dual: pack4(dual64)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct DqRow {
    mode: DqMode,
    joints: [u16; 4],
    raw_weights: [f64; 4],
    weights: [f32; 4],
    blend: f32,
}
impl DqRow {
    pub(crate) fn joints(&self) -> [u16; 4] {
        self.joints
    }
    pub(crate) fn weights(&self) -> [f32; 4] {
        self.weights
    }
    /// Source row order retained, even authored zero slots. Do not normalize
    /// weights to alter the raw source. Blend must be source control-point value.
    /// Pure DQ mode intentionally has no blend attribute in source.
    pub fn from_source(
        mode: DqMode,
        palette_len: usize,
        raw: &[(u32, f64)],
        blend: Option<f64>,
    ) -> Result<Self, DqRefusal> {
        if palette_len == 0 || palette_len > 256 {
            return Err(DqRefusal::InvalidJoint);
        }
        if raw.len() > 4 {
            return Err(DqRefusal::RowExtent);
        }
        let blend = match (mode, blend) {
            (DqMode::DualQuaternion, None) => 1.,
            (DqMode::BlendedLinearDualQuaternion, Some(v)) if (0. ..=1.).contains(&v) => narrow(v)?,
            _ => return Err(DqRefusal::BlendFactor),
        };
        let mut row = Self {
            mode,
            joints: [0; 4],
            raw_weights: [0.; 4],
            weights: [0.; 4],
            blend,
        };
        let mut seen = [false; 256];
        let mut sum = 0.;
        for (i, &(j, w)) in raw.iter().enumerate() {
            if j as usize >= palette_len {
                return Err(DqRefusal::InvalidJoint);
            }
            if seen[j as usize] {
                return Err(DqRefusal::DuplicateJoint);
            }
            seen[j as usize] = true;
            if !w.is_finite() || w < 0. {
                return Err(DqRefusal::InvalidWeight);
            }
            row.joints[i] = j as u16;
            row.raw_weights[i] = w;
            row.weights[i] = narrow(w)?;
            sum += w;
        }
        // Canonical source contract, including rejecting empty/all-zero rows.
        if !sum.is_finite() || (sum - 1.).abs() > 1e-6 {
            return Err(DqRefusal::InvalidWeight);
        }
        Ok(row)
    }
}
#[derive(Debug, Clone, Copy)]
pub struct PreparedDqRow {
    joints: [u16; 4],
    weights: [f32; 4],
    blend: f32,
    hemisphere_mask: u32,
}
impl PreparedDqRow {
    #[cfg(test)]
    pub fn joints(self) -> [u16; 4] {
        self.joints
    }
    #[cfg(test)]
    pub fn weights(self) -> [f32; 4] {
        self.weights
    }
    #[cfg(test)]
    pub fn blend(self) -> f32 {
        self.blend
    }
    #[cfg(test)]
    pub fn hemisphere_mask(self) -> u32 {
        self.hemisphere_mask
    }
    /// Dynamic packed vertex lane Float32x2; mask [0,15] is exactly representable.
    /// Recompute on accepted pose changes; never reuse stale sign data.
    pub fn vertex_lane(self) -> [f32; 2] {
        [self.blend, self.hemisphere_mask as f32]
    }
}

#[derive(Debug, Clone)]
pub struct DqFrame {
    pub mode: DqMode,
    // Reuse existing exact M/current local-palette narrowing and material gate;
    // additive mode flag is never used for drawing this DQ frame.
    attachment: Frame,
    pairs: Vec<Result<Pair, DqRefusal>>,
}
impl DqFrame {
    pub fn new(
        mode: DqMode,
        model: Affine64,
        world_bind: &[(Affine64, Affine64)],
    ) -> Result<Self, DqRefusal> {
        let attachment = Frame::new(LinearMode::AdditiveOrdered, model, world_bind)
            .map_err(DqRefusal::AttachmentOrPalette)?;
        let inv = model.inverse().ok_or(DqRefusal::AttachmentOrPalette(
            LinearRefusal::InvalidAttachment,
        ))?;
        let pairs = world_bind
            .iter()
            .map(|(world, bind)| Pair::from_affine(inv.compose(world.compose(*bind))))
            .collect();
        // Non-rigid unreferenced/zero slots are allowed by canonical evaluator.
        // Every positive slot is checked when preparing each row, even blend=0.
        Ok(Self {
            mode,
            attachment,
            pairs,
        })
    }
    pub fn check_surface(
        &self,
        authored_tangent: bool,
        normal_map: bool,
        material_blend: bool,
    ) -> Result<(), DqRefusal> {
        self.attachment
            .check_surface(authored_tangent, normal_map, material_blend)
            .map_err(DqRefusal::AttachmentOrPalette)
    }
    pub fn model(&self) -> [f32; 16] {
        self.attachment.model()
    }
    pub fn locals(&self) -> &[[f32; 16]] {
        self.attachment.locals()
    }
    fn pair(&self, slot: u16) -> Result<Pair, DqRefusal> {
        *self
            .pairs
            .get(slot as usize)
            .ok_or(DqRefusal::InvalidJoint)?
    }

    /// Canonical f64 running sum, not first/reference joint and not f32 GPU
    /// comparison. Row order is significant even at orthogonal/tie cases.
    pub fn prepare_row(&self, row: &DqRow) -> Result<PreparedDqRow, DqRefusal> {
        if self.mode != row.mode {
            return Err(DqRefusal::UnsupportedMode);
        }
        let mut r = [0.; 4];
        let mut mask: u32 = 0;
        for (i, &w) in row.raw_weights.iter().enumerate() {
            if w == 0. {
                continue;
            }
            let pair = self.pair(row.joints[i])?;
            let negative = dot64(r, pair.real64) < 0.;
            if negative {
                mask |= 1 << i;
            }
            let signed = if negative { -w } else { w };
            r = std::array::from_fn(|k| r[k] + signed * pair.real64[k]);
        }
        let length = dot64(r, r).sqrt();
        if !length.is_finite() || length <= f64::EPSILON {
            return Err(DqRefusal::DegenerateRotation);
        }
        let prepared = PreparedDqRow {
            joints: row.joints,
            weights: row.weights,
            blend: row.blend,
            hemisphere_mask: mask,
        };
        // Check the actual narrowed GPU sum too. Avoid any GPU normalize(0).
        self.local_skin(prepared)?;
        Ok(prepared)
    }

    /// Upload only after all referenced rows pass prepare_row. Invalid unused
    /// slots stay zero and are not accessed by positive shader weights. Each
    /// pair occupies 32 bytes (two vec4f), padded to 256 slots =8192 bytes.
    pub fn dq_palette_uniform(&self) -> Vec<f32> {
        let mut out = vec![0.; 256 * 8];
        for (i, pair) in self.pairs.iter().enumerate() {
            if let Ok(p) = pair {
                out[i * 8..i * 8 + 4].copy_from_slice(&p.real);
                out[i * 8 + 4..i * 8 + 8].copy_from_slice(&p.dual);
            }
        }
        out
    }
    /// Common mode-aware attachment tail (mat4x4f plus vec4u). Identical layout
    /// to explicit linear shader; overwrite mode with 3/4, never 2.
    pub fn mode_tail(&self) -> [u8; 80] {
        let mut t = self.attachment.uniform_tail();
        t[64..68].copy_from_slice(&(self.mode as u32).to_le_bytes());
        t
    }

    fn local_skin(&self, row: PreparedDqRow) -> Result<[f32; 16], DqRefusal> {
        let mut real = [0.; 4];
        let mut dual = [0.; 4];
        let mut matrices = [[0.; 16]; 4];
        for (i, (&j, &w)) in row.joints.iter().zip(&row.weights).enumerate() {
            matrices[i] = *self
                .locals()
                .get(j as usize)
                .ok_or(DqRefusal::InvalidJoint)?;
            if w == 0. {
                continue;
            }
            let p = self.pair(j)?;
            let signed = if row.hemisphere_mask & (1 << i) != 0 {
                -w
            } else {
                w
            };
            real = std::array::from_fn(|k| real[k] + signed * p.real[k]);
            dual = std::array::from_fn(|k| dual[k] + signed * p.dual[k]);
        }
        let len = dot32(real, real).sqrt();
        if !len.is_finite() || len <= f32::EPSILON {
            return Err(DqRefusal::DegenerateRotation);
        }
        real = real.map(|v| v / len);
        dual = dual.map(|v| v / len);
        let parallel = dot32(real, dual);
        dual = std::array::from_fn(|k| dual[k] - parallel * real[k]);
        let [x, y, z, w] = real;
        let t = mul32(dual, [-x, -y, -z, w]);
        let dq = [
            1. - 2. * (y * y + z * z),
            2. * (x * y + w * z),
            2. * (x * z - w * y),
            0.,
            2. * (x * y - w * z),
            1. - 2. * (x * x + z * z),
            2. * (y * z + w * x),
            0.,
            2. * (x * z + w * y),
            2. * (y * z - w * x),
            1. - 2. * (x * x + y * y),
            0.,
            2. * t[0],
            2. * t[1],
            2. * t[2],
            1.,
        ];
        let weight = row.weights;
        let sum = weight[0] + weight[1] + weight[2] + weight[3];
        let mut local = match self.mode {
            DqMode::DualQuaternion => dq,
            DqMode::BlendedLinearDualQuaternion => {
                if !sum.is_finite() || sum <= 0. {
                    return Err(DqRefusal::InvalidWeight);
                }
                std::array::from_fn(|k| {
                    // Canonical linear branch divides by the actual source sum.
                    let linear = (matrices[0][k] * weight[0]
                        + matrices[1][k] * weight[1]
                        + matrices[2][k] * weight[2]
                        + matrices[3][k] * weight[3])
                        * (1. / sum);
                    (1. - row.blend) * linear + row.blend * dq[k]
                })
            }
        };
        local[3] = 0.;
        local[7] = 0.;
        local[11] = 0.;
        local[15] = 1.;
        if local.iter().all(|v| v.is_finite()) {
            Ok(local)
        } else {
            Err(DqRefusal::NonfiniteResult)
        }
    }

    pub fn world_skin(&self, row: PreparedDqRow) -> Result<[f32; 16], DqRefusal> {
        let m = Mat4::from_array(self.model())
            .multiply(Mat4::from_array(self.local_skin(row)?))
            .to_array();
        if m.iter().all(|v| v.is_finite()) {
            Ok(m)
        } else {
            Err(DqRefusal::NonfiniteResult)
        }
    }
    /// GPU-narrowed position used by CPU shadow fit and camera fit.
    pub fn point(&self, row: PreparedDqRow, p: [f32; 3]) -> Result<[f32; 3], DqRefusal> {
        let m = self.world_skin(row)?;
        let v: [f32; 3] =
            std::array::from_fn(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]);
        if v.iter().all(|v| v.is_finite()) {
            Ok(v)
        } else {
            Err(DqRefusal::NonfiniteResult)
        }
    }
    pub fn check_normal(&self, row: PreparedDqRow, n: [f32; 3]) -> Result<(), DqRefusal> {
        let m = self.world_skin(row)?;
        let v: [f32; 3] = std::array::from_fn(|r| m[r] * n[0] + m[4 + r] * n[1] + m[8 + r] * n[2]);
        let len2 = v.iter().map(|v| v * v).sum::<f32>();
        if len2.is_finite() && len2 > 0. {
            Ok(())
        } else {
            Err(DqRefusal::NonfiniteResult)
        }
    }
}

/// Append after shared m2m_affine helper. Both main and shadow call this exact
/// function with identical per-draw palette and per-frame prepared row mask.
/// CPU must validate every animated/presented pose before GPU submission.
pub const DQ_SHADER_FN: &str = r#"
struct M2mDqPair { real:vec4f, dual:vec4f, };
fn m2m_qmul(a:vec4f,b:vec4f)->vec4f {
    return vec4f(
       a.w*b.x+a.x*b.w+a.y*b.z-a.z*b.y,
       a.w*b.y-a.x*b.z+a.y*b.w+a.z*b.x,
       a.w*b.z+a.x*b.y-a.y*b.x+a.z*b.w,
       a.w*b.w-a.x*b.x-a.y*b.y-a.z*b.z);
}
fn m2m_signed(w:f32,mask:u32,i:u32)->f32 {
    return select(w,-w,(mask & (1u<<i)) != 0u);
}
fn m2m_dq_world_skin(mode:u32,model:mat4x4f,j0:mat4x4f,j1:mat4x4f,j2:mat4x4f,j3:mat4x4f,
                      q0:M2mDqPair,q1:M2mDqPair,q2:M2mDqPair,q3:M2mDqPair,
                      weights:vec4f,lane:vec2f)->mat4x4f {
    let mask=u32(lane.y);
    let s0=m2m_signed(weights.x,mask,0u);
    let s1=m2m_signed(weights.y,mask,1u);
    let s2=m2m_signed(weights.z,mask,2u);
    let s3=m2m_signed(weights.w,mask,3u);
    var r=q0.real*s0+q1.real*s1+q2.real*s2+q3.real*s3;
    var d=q0.dual*s0+q1.dual*s1+q2.dual*s2+q3.dual*s3;
    let len=length(r);
    r=r/len;
    d=d/len;
    d=d-r*dot(r,d);
    let translation=2.0*m2m_qmul(d,vec4f(-r.xyz,r.w)).xyz;
    let x=r.x;let y=r.y;let z=r.z;let w=r.w;
    let dq=mat4x4f(
        vec4f(1.-2.*(y*y+z*z),2.*(x*y+w*z),2.*(x*z-w*y),0.),
        vec4f(2.*(x*y-w*z),1.-2.*(x*x+z*z),2.*(y*z+w*x),0.),
        vec4f(2.*(x*z+w*y),2.*(y*z-w*x),1.-2.*(x*x+y*y),0.),
        vec4f(translation,1.));
    if mode==3u{return model*dq;}
    let sum=weights.x+weights.y+weights.z+weights.w;
    let linear=(j0*weights.x+j1*weights.y+j2*weights.z+j3*weights.w)*(1./sum);
    return model*m2m_affine(linear*(1.-lane.x)+dq*lane.x);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    fn rz(a: f64) -> Affine64 {
        let (s, c) = a.sin_cos();
        Affine64([c, s, 0., -s, c, 0., 0., 0., 1., 0., 0., 0.])
    }
    fn close(a: [f32; 3], b: [f64; 3]) {
        for i in 0..3 {
            assert!(
                (f64::from(a[i]) - b[i]).abs() < 2e-5,
                "actual {a:?}, expected {b:?}"
            );
        }
    }
    #[test]
    fn endpoints_hemisphere_and_current_attachment() {
        let model = Affine64::translation([3., 2., 1.]);
        let poses = [
            (model.compose(rz(100_f64.to_radians())), Affine64::IDENTITY),
            (model.compose(rz(-100_f64.to_radians())), Affine64::IDENTITY),
        ];
        let f = DqFrame::new(DqMode::DualQuaternion, model, &poses).unwrap();
        let row = DqRow::from_source(f.mode, 2, &[(0, 0.5), (1, 0.5)], None).unwrap();
        let prepared = f.prepare_row(&row).unwrap();
        assert_eq!(prepared.hemisphere_mask, 2);
        // Current attachment translated once, not incorporated in DQ blend.
        close(f.point(prepared, [1., 0., 0.]).unwrap(), [2., 2., 1.]);
        let model = Affine64::IDENTITY;
        let poses = [
            (rz(std::f64::consts::PI / 3.), model),
            (rz(-std::f64::consts::PI / 3.), model),
        ];
        let f = DqFrame::new(DqMode::BlendedLinearDualQuaternion, model, &poses).unwrap();
        for (blend, expect) in [(0., 0.5), (0.5, 0.75), (1., 1.)] {
            let row = DqRow::from_source(f.mode, 2, &[(0, 0.5), (1, 0.5)], Some(blend)).unwrap();
            let ready = f.prepare_row(&row).unwrap();
            close(f.point(ready, [1., 0., 0.]).unwrap(), [expect, 0., 0.]);
            f.check_normal(ready, [0., 0., 1.]).unwrap();
        }
    }
    #[test]
    fn running_hemisphere_is_not_first_joint_reference() {
        use m2m_scene::{evaluate_dual_quaternion_influences, ResolvedLinearInfluence};
        let identity = Affine64::IDENTITY;
        let matrices = [identity, rz(160_f64.to_radians()), rz(200_f64.to_radians())];
        let f = DqFrame::new(
            DqMode::DualQuaternion,
            identity,
            &matrices.map(|m| (m, identity)),
        )
        .unwrap();
        let raw = [(0, 0.05), (1, 0.9), (2, 0.05)];
        let r = DqRow::from_source(f.mode, 3, &raw, None).unwrap();
        let prepared = f.prepare_row(&r).unwrap();
        // Last canonical quaternion has negative scalar (first-reference would
        // flip it), but current weighted real is dominated by the second and
        // dot with last is positive. Canonical running sum keeps all signs.
        assert!(f.pair(2).unwrap().real64[3] < 0.);
        assert_eq!(prepared.hemisphere_mask(), 0);
        let source = raw.map(|(slot, weight)| ResolvedLinearInfluence {
            transform: matrices[slot as usize],
            weight,
        });
        let p = [1., 2., 3.];
        close(
            f.point(prepared, p.map(|v| v as f32)).unwrap(),
            evaluate_dual_quaternion_influences(p, &source).unwrap(),
        );
    }
    #[test]
    fn rejects_nonrigid_positive_even_at_blend_zero_and_all_zero_rows() {
        let m = Affine64::IDENTITY;
        let scaled = Affine64([2., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]);
        let f = DqFrame::new(
            DqMode::BlendedLinearDualQuaternion,
            m,
            &[(m, m), (scaled, m)],
        )
        .unwrap();
        let row = DqRow::from_source(f.mode, 2, &[(0, 0.5), (1, 0.5)], Some(0.)).unwrap();
        assert_eq!(
            f.prepare_row(&row).unwrap_err(),
            DqRefusal::NonrigidTransform
        );
        let row = DqRow::from_source(f.mode, 2, &[(0, 1.), (1, 0.)], Some(0.)).unwrap();
        close(
            f.point(f.prepare_row(&row).unwrap(), [1., 2., 3.]).unwrap(),
            [1., 2., 3.],
        );
        assert_eq!(
            DqRow::from_source(f.mode, 2, &[], Some(0.)).unwrap_err(),
            DqRefusal::InvalidWeight
        );
        assert_eq!(
            DqRow::from_source(f.mode, 2, &[(0, 1.)], None).unwrap_err(),
            DqRefusal::BlendFactor
        );
    }
    // Append inside nonordinary_dq_gpu.rs test module after F310a4ff merge.
    // Dev dependency: m2m-fbx-transfer = { path = "../m2m-fbx-transfer" }.
    // Actual imported geometry, control-point influence order and blend factors.
    #[test]
    fn actual_dq_and_blend_source_rows_match_current_attachment() {
        use m2m_fbx_transfer::generic_skin_scene::decode_unassociated_nonordinary_skin_scene;
        use m2m_scene::{BindEvidence, BindingId, NodeId, SkinDeformation};
        for (bytes, mode) in [
            (
                include_bytes!(
                    "../../m2m-fbx-transfer/tests/fixtures/generic-skin-dual-quaternion.fbx"
                )
                .as_slice(),
                DqMode::DualQuaternion,
            ),
            (
                include_bytes!(
                    "../../m2m-fbx-transfer/tests/fixtures/generic-skin-blend-dual-linear.fbx"
                )
                .as_slice(),
                DqMode::BlendedLinearDualQuaternion,
            ),
        ] {
            let (transfer, validated) = decode_unassociated_nonordinary_skin_scene(bytes).unwrap();
            let scene = validated.scene();
            let binding = &scene.bindings[0];
            let skin = &scene.skins[binding.skin.index()];
            let owner = transfer.bindings[0].node;
            assert_eq!(DqMode::from_source(&binding.deformation).unwrap(), mode);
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
            let original = pose[owner];
            // Nontrivial actual bind palettes and controlled rigid relative motion,
            // including hemisphere flips, moved current mesh attachment, mixed
            // rotations/translations, and every source blend endpoint.
            for movement in [[0., 0., 0.], [3., -2., 1.]] {
                pose[owner] = Affine64::translation(movement).compose(original);
                let model = pose[owner].compose(geo);
                for (root_degrees, child_degrees) in
                    [(0., 90.), (100., -100.), (179., -179.), (0., 0.)]
                {
                    let root = Affine64::translation([0.125, 0., 0.])
                        .compose(rz(f64::to_radians(root_degrees)));
                    let child = Affine64::translation([0., 1., 0.])
                        .compose(rz(f64::to_radians(child_degrees)))
                        .compose(Affine64::translation([0., -1., 0.]));
                    for (slot, effective) in [root, child].into_iter().enumerate() {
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
                    let frame = DqFrame::new(mode, model, &palette).unwrap();
                    frame.check_surface(false, false, false).unwrap();
                    for influence_rows in &binding.influences {
                        let primitive = &scene.primitives[influence_rows.primitive.index()];
                        for (cp, raw) in influence_rows.rows.iter().enumerate() {
                            let blend = match &binding.deformation {
                                SkinDeformation::DualQuaternionNormalized => None,
                                SkinDeformation::BlendedLinearDualQuaternion { weights } => Some(
                                    weights
                                        .iter()
                                        .find(|r| r.primitive == influence_rows.primitive)
                                        .unwrap()
                                        .weights[cp],
                                ),
                                _ => unreachable!(),
                            };
                            let source = raw
                                .iter()
                                .map(|inf| (inf.joint_slot, inf.weight))
                                .collect::<Vec<_>>();
                            let row =
                                DqRow::from_source(mode, palette.len(), &source, blend).unwrap();
                            let prepared = frame.prepare_row(&row).unwrap();
                            for (i, (joint, weight)) in source.iter().enumerate() {
                                assert_eq!(prepared.joints()[i] as u32, *joint);
                                assert_eq!(prepared.weights()[i], *weight as f32);
                            }
                            assert_eq!(prepared.blend(), blend.unwrap_or(1.) as f32);
                            let actual = frame
                                .point(prepared, primitive.positions[cp].map(|v| v as f32))
                                .unwrap();
                            let expected = validated
                                .deform_point(
                                    BindingId::new(0),
                                    influence_rows.primitive,
                                    cp,
                                    &pose,
                                )
                                .unwrap();
                            close(actual, expected);
                        }
                    }
                }
            }
            // Per-pose explicit nonrigid refusal even if a point blend factor is zero.
            let model = pose[owner].compose(geo);
            let scaled = Affine64([2., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]);
            pose[skin.joints[0].index()] = model
                .compose(scaled)
                .compose(joints[0].geometry_to_bone.inverse().unwrap());
            let palette = skin
                .joints
                .iter()
                .zip(joints)
                .map(|(joint, bind)| (pose[joint.index()], bind.geometry_to_bone))
                .collect::<Vec<_>>();
            let frame = DqFrame::new(mode, model, &palette).unwrap();
            let rows = &binding.influences[0];
            let cp = rows
                .rows
                .iter()
                .position(|row| row.iter().any(|inf| inf.joint_slot == 0 && inf.weight > 0.))
                .unwrap();
            let raw = rows.rows[cp]
                .iter()
                .map(|inf| (inf.joint_slot, inf.weight))
                .collect::<Vec<_>>();
            let row = DqRow::from_source(
                mode,
                palette.len(),
                &raw,
                (mode == DqMode::BlendedLinearDualQuaternion).then_some(0.),
            )
            .unwrap();
            assert_eq!(
                frame.prepare_row(&row).unwrap_err(),
                DqRefusal::NonrigidTransform
            );
        }
    }
}
