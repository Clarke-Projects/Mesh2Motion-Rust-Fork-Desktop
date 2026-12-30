//! `author_manipulation` — direct-manipulation interaction kernel (G1/G2/G3)
//! for the New Animation tab.
//!
//! Implements, as one isolated dependency-free module (HAL seq2639/2640/2643):
//!
//! - **G2 bone picking**: real projected hit tests against the accepted
//!   frame camera (`view_projection` + `dimensions`), stable bone IDs =
//!   draft-document bone order indices;
//! - **G1 gizmo geometry**: colored local Move/Rotate/Scale axis lines and
//!   rotation rings in bone-local space, projected through the accepted
//!   camera; per-axis handle picking;
//! - **pointer ownership arbitration**: a gizmo drag NEVER orbits (the
//!   arbiter is exclusive for the gesture duration);
//! - **G3 screen→local TRS**: drag deltas mapped to local translations /
//!   quaternions / scale factors through the ACTUAL parent transform
//!   (parent-scale correction; zero-scale parents are refused, not invented);
//! - **gesture state machine**: `begin/update/end/cancel` with exactly ONE
//!   validated transaction committed per gesture; stale generation, non-finite
//!   inputs, and singular parents are typed refusals; cancel mutates nothing.
//!
//! # Contract boundary (HAL seq2643)
//!
//! This module accepts **plain inputs only**: [`Affine12`] (column-major 3×4,
//! the same 12-element layout as `m2m_scene::Affine64` — HAL maps
//! `EditorBoneFrame.world` / `parent_world` into it with the same
//! `[0,1,2,4,5,6,8,9,10,12,13,14]` mat4 index map used by viewport.rs),
//! local TRS as plain arrays (`position [f64;3]`, `quaternion [f64;4]`,
//! `scale [f64;3]` — the `AnimationRestTransform` fields), bone IDs as
//! `usize` indices in exact draft-document bone order, and a `u64` frame
//! generation. It does NOT reference GTK types, HAL private structs, or any
//! animation evaluator: the host (HAL's viewport/author wiring) maps
//! `EditorBoneFrame`/`RenderObservation` into these types and implements
//! [`DocumentHost`] against `AuthorDraft` (`validate_candidate` +
//! `adopt`/`replace_channel` + `undo`).
//!
//! # Conventions
//!
//! - `view_projection` is column-major `[f32; 16]` (WGPU/glTF layout), as
//!   produced by the accepted frame (`projection.multiply(view).to_array()`).
//! - Screen coordinates are **y-down** (GTK convention), origin top-left,
//!   pixels, per `RenderObservation.dimensions`.
//! - World units are arbitrary but consistent between bones and camera.
//! - Quaternions are `[w, x, y, z]` (glTF order).
//! - Axis colors (sRGB, for HAL's overlay): X `(0.88, 0.29, 0.29)`,
//!   Y `(0.48, 0.78, 0.42)`, Z `(0.35, 0.55, 0.93)`.

// Verified installed-source gizmo math (NATIVE-AUTHOR-DIRECT-MANIPULATION, HAL
// seq3381/5723): additive #[path] submodules of THIS module. `trs` is the 60-move
// oracle-verified TRS result math, `picking` the projected picker, `ray` the
// installed-source drag-plane ray-cast front-end. Step 3 (this revision) rewires
// the gesture driver's compute onto `ray` + `trs` for exact CTC 137b697 parity.
#[path = "author_manipulation_picking.rs"]
pub mod picking;
#[path = "author_manipulation_ray.rs"]
pub mod ray;
#[path = "author_manipulation_trs.rs"]
pub mod trs;

/// Drag-space (local/world) for translate/rotate, re-exported from the kernel so the
/// public gesture contract can name it. CTC parity: space is a real input (the web
/// UI's local/world toggle), supplied at Begin.
pub use trs::Space;

// ---------------------------------------------------------------------------
// Plain math: 3×4 column-major affine (mirrors m2m_scene::Affine64 layout)
// ---------------------------------------------------------------------------

/// Column-major 3×4 affine transform: `[c0x,c0y,c0z, c1x,c1y,c1z, c2x,c2y,c2z,
/// tx,ty,tz]` — the exact 12-element layout of `m2m_scene::Affine64`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine12(pub [f64; 12]);

impl Affine12 {
    pub const IDENTITY: Affine12 = Affine12([
        1.0, 0.0, 0.0, // col0 (x basis)
        0.0, 1.0, 0.0, // col1 (y basis)
        0.0, 0.0, 1.0, // col2 (z basis)
        0.0, 0.0, 0.0, // translation
    ]);

    /// Map a column-major 4×4 matrix using viewport.rs's index map
    /// `[0,1,2, 4,5,6, 8,9,10, 12,13,14]`.
    pub fn from_mat4_col_major(a: [f32; 16]) -> Self {
        Affine12([
            a[0] as f64,
            a[1] as f64,
            a[2] as f64,
            a[4] as f64,
            a[5] as f64,
            a[6] as f64,
            a[8] as f64,
            a[9] as f64,
            a[10] as f64,
            a[12] as f64,
            a[13] as f64,
            a[14] as f64,
        ])
    }

    pub fn translation(t: [f64; 3]) -> Self {
        Affine12([
            1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, t[0], t[1], t[2],
        ])
    }

    pub fn finite(self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }

    pub fn transform_point(self, p: [f64; 3]) -> [f64; 3] {
        let a = self.0;
        [
            a[0] * p[0] + a[3] * p[1] + a[6] * p[2] + a[9],
            a[1] * p[0] + a[4] * p[1] + a[7] * p[2] + a[10],
            a[2] * p[0] + a[5] * p[1] + a[8] * p[2] + a[11],
        ]
    }

    pub fn transform_vector(self, v: [f64; 3]) -> [f64; 3] {
        let a = self.0;
        [
            a[0] * v[0] + a[3] * v[1] + a[6] * v[2],
            a[1] * v[0] + a[4] * v[1] + a[7] * v[2],
            a[2] * v[0] + a[5] * v[1] + a[8] * v[2],
        ]
    }

    /// Linear-part column lengths (the per-axis scale factors).
    pub fn scale_factors(self) -> [f64; 3] {
        let a = self.0;
        let len = |i: usize| (a[i] * a[i] + a[i + 1] * a[i + 1] + a[i + 2] * a[i + 2]).sqrt();
        [len(0), len(3), len(6)]
    }

    pub fn is_singular(self) -> bool {
        self.scale_factors()
            .iter()
            .any(|s| !s.is_finite() || *s < 1e-12)
    }

    /// Inverse affine; `None` for singular (zero-scale) transforms — callers
    /// MUST refuse rather than invent a correction (HAL seq2642).
    pub fn inverse(self) -> Option<Affine12> {
        if !self.finite() || self.is_singular() {
            return None;
        }
        let a = self.0;
        // 3×3 linear part L = [a0 a3 a6; a1 a4 a7; a2 a5 a8] (column storage).
        let (m00, m01, m02) = (a[0], a[3], a[6]);
        let (m10, m11, m12) = (a[1], a[4], a[7]);
        let (m20, m21, m22) = (a[2], a[5], a[8]);
        let det = m00 * (m11 * m22 - m12 * m21) - m01 * (m10 * m22 - m12 * m20)
            + m02 * (m10 * m21 - m11 * m20);
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let id = 1.0 / det;
        // Cofactor (adjugate) transpose / det → inverse linear part.
        let i00 = (m11 * m22 - m12 * m21) * id;
        let i01 = (m02 * m21 - m01 * m22) * id;
        let i02 = (m01 * m12 - m02 * m11) * id;
        let i10 = (m12 * m20 - m10 * m22) * id;
        let i11 = (m00 * m22 - m02 * m20) * id;
        let i12 = (m02 * m10 - m00 * m12) * id;
        let i20 = (m10 * m21 - m11 * m20) * id;
        let i21 = (m01 * m20 - m00 * m21) * id;
        let i22 = (m00 * m11 - m01 * m10) * id;
        // Inverse translation = -Lin^-1 * t.
        let (tx, ty, tz) = (a[9], a[10], a[11]);
        Some(Affine12([
            i00,
            i10,
            i20, // col0 of inverse linear (column-major)
            i01,
            i11,
            i21,
            i02,
            i12,
            i22,
            -(i00 * tx + i01 * ty + i02 * tz),
            -(i10 * tx + i11 * ty + i12 * tz),
            -(i20 * tx + i21 * ty + i22 * tz),
        ]))
    }
}

/// Compose `parent * child` (apply child, then parent).
pub fn compose_affine(parent: Affine12, child: Affine12) -> Affine12 {
    // Column composition: transform the child's basis columns and translation
    // through the parent.
    let t = parent.transform_point([child.0[9], child.0[10], child.0[11]]);
    let c0 = parent.transform_vector([child.0[0], child.0[1], child.0[2]]);
    let c1 = parent.transform_vector([child.0[3], child.0[4], child.0[5]]);
    let c2 = parent.transform_vector([child.0[6], child.0[7], child.0[8]]);
    Affine12([
        c0[0], c0[1], c0[2], c1[0], c1[1], c1[2], c2[0], c2[1], c2[2], t[0], t[1], t[2],
    ])
}

// ---------------------------------------------------------------------------
// Quaternion helpers (glTF [w,x,y,z])
// ---------------------------------------------------------------------------

pub fn quat_normalize(q: [f64; 4]) -> [f64; 4] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !n.is_finite() || n < 1e-12 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
}

/// Hamilton product. Host-facing utility: apply a delta rotation as
/// `mul(delta, start)` when committing rotate transactions. Unused inside
/// the kernel itself (allowed for standalone test compilation).
#[allow(dead_code)]
pub fn quat_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

/// Rotate vector v by quaternion q.
pub fn quat_rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    // t = 2 * cross(q.xyz, v); v' = v + q.w * t + cross(q.xyz, t)
    let (qw, qx, qy, qz) = (q[0], q[1], q[2], q[3]);
    let u = [qx, qy, qz];
    let cx = u[1] * v[2] - u[2] * v[1];
    let cy = u[2] * v[0] - u[0] * v[2];
    let cz = u[0] * v[1] - u[1] * v[0];
    let tx = 2.0 * cx;
    let ty = 2.0 * cy;
    let tz = 2.0 * cz;
    let dx = qy * tz - qz * ty;
    let dy = qz * tx - qx * tz;
    let dz = qx * ty - qy * tx;
    [
        v[0] + qw * tx + dx,
        v[1] + qw * ty + dy,
        v[2] + qw * tz + dz,
    ]
}

/// Quaternion for a rotation of `angle` radians about a unit axis.
pub fn quat_from_axis_angle(axis: [f64; 3], angle: f64) -> [f64; 4] {
    let h = angle * 0.5;
    let s = h.sin();
    quat_normalize([h.cos(), axis[0] * s, axis[1] * s, axis[2] * s])
}

// ---------------------------------------------------------------------------
// Kernel-bridge helpers (NATIVE-AUTHOR-DIRECT-MANIPULATION step 3)
// ---------------------------------------------------------------------------

/// `Affine12` (column-major 3×4) -> THREE column-major 4×4 (`Mat4x4` = `[f64;16]`),
/// column 3 = `[0,0,0,1]`. Feeds the ray module's extraction helpers (`affine_scale`,
/// `affine_rotation_quat`, `affine_rotation_inverse`) with the native bone/parent
/// world affines. Inverse of `Affine12::from_mat4_col_major`'s index map.
pub fn affine12_to_mat4(a: Affine12) -> [f64; 16] {
    let x = a.0;
    [
        x[0], x[1], x[2], 0.0, x[3], x[4], x[5], 0.0, x[6], x[7], x[8], 0.0, x[9], x[10], x[11],
        1.0,
    ]
}

/// Driver `GizmoMode` -> kernel `trs::GizmoMode` (the verified TRS result functions).
fn trs_mode(m: GizmoMode) -> trs::GizmoMode {
    match m {
        GizmoMode::Translate => trs::GizmoMode::Translate,
        GizmoMode::Rotate => trs::GizmoMode::Rotate,
        GizmoMode::Scale => trs::GizmoMode::Scale,
    }
}

/// Exact mapping between public picker names and installed TRS axes.
fn trs_axis(a: GizmoAxis) -> trs::GizmoAxis {
    match a {
        GizmoAxis::X => trs::GizmoAxis::X,
        GizmoAxis::Y => trs::GizmoAxis::Y,
        GizmoAxis::Z => trs::GizmoAxis::Z,
        GizmoAxis::XY => trs::GizmoAxis::XY,
        GizmoAxis::YZ => trs::GizmoAxis::YZ,
        GizmoAxis::XZ => trs::GizmoAxis::XZ,
        GizmoAxis::XYZ => trs::GizmoAxis::XYZ,
        GizmoAxis::E => trs::GizmoAxis::E,
        GizmoAxis::XYZE => trs::GizmoAxis::XYZE,
    }
}

// ---------------------------------------------------------------------------
// Input frames (plain contract types)
// ---------------------------------------------------------------------------

/// One bone of the accepted editor pose, in EXACT draft-document bone order.
/// HAL maps `EditorBoneFrame { world, parent_world, local }` into this plain
/// shape at the boundary (seq2643): `local.position/quaternion/scale`.
#[derive(Clone, Copy, Debug)]
pub struct BoneFrame {
    pub world: Affine12,
    pub parent_world: Option<Affine12>,
    pub local_position: [f64; 3],
    pub local_rotation: [f64; 4],
    pub local_scale: [f64; 3],
}

impl BoneFrame {
    pub fn finite(&self) -> bool {
        self.world.finite()
            && self.parent_world.is_none_or(|p| p.finite())
            && self.local_position.iter().all(|v| v.is_finite())
            && self.local_rotation.iter().all(|v| v.is_finite())
            && self.local_scale.iter().all(|v| v.is_finite())
    }

    pub fn origin_world(&self) -> [f64; 3] {
        [self.world.0[9], self.world.0[10], self.world.0[11]]
    }
}

/// Accepted-frame camera, plain mirror of the relevant `RenderObservation`
/// fields (seq2643: "projected accepted frame view_projection + dimensions").
#[derive(Clone, Copy, Debug)]
pub struct CameraFrame {
    /// Column-major 4×4 (WGPU/glTF layout).
    pub view_projection: [f32; 16],
    /// Viewport size in pixels `[width, height]`.
    pub dimensions: [u32; 2],
    pub camera: [f32; 3],
    pub camera_target: [f32; 3],
}

impl CameraFrame {
    pub fn finite(&self) -> bool {
        self.view_projection.iter().all(|v| v.is_finite())
            && self.dimensions[0] > 0
            && self.dimensions[1] > 0
            && self.camera.iter().all(|v| v.is_finite())
            && self.camera_target.iter().all(|v| v.is_finite())
    }
}

// ---------------------------------------------------------------------------
// Projection (G2 + G1 overlay)
// ---------------------------------------------------------------------------

/// Project a world point to y-down screen pixels. `None` when behind the
/// camera (w <= 0) or on non-finite input — callers refuse, never clamp.
pub fn project_to_screen(world: [f64; 3], cam: &CameraFrame) -> Option<[f64; 2]> {
    if !world.iter().all(|v| v.is_finite()) || !cam.finite() {
        return None;
    }
    let vp = cam.view_projection;
    let (x, y, z) = (world[0] as f32, world[1] as f32, world[2] as f32);
    let cx = vp[0] * x + vp[4] * y + vp[8] * z + vp[12];
    let cy = vp[1] * x + vp[5] * y + vp[9] * z + vp[13];
    let cz = vp[2] * x + vp[6] * y + vp[10] * z + vp[14];
    let cw = vp[3] * x + vp[7] * y + vp[11] * z + vp[15];
    if !(cw.is_finite()) || cw <= 1e-9 {
        return None;
    }
    let ndc_x = cx / cw;
    let ndc_y = cy / cw;
    let _ = cz;
    let sx = (ndc_x * 0.5 + 0.5) * cam.dimensions[0] as f32;
    let sy = (0.5 - ndc_y * 0.5) * cam.dimensions[1] as f32;
    if !sx.is_finite() || !sy.is_finite() {
        return None;
    }
    Some([sx as f64, sy as f64])
}

// ---------------------------------------------------------------------------
// G2: bone picking (projected hit test)
// ---------------------------------------------------------------------------

/// Default pick radius in pixels for bone origins.
pub const DEFAULT_BONE_RADIUS_PX: f64 = 14.0;

/// Pick the bone whose projected world origin is nearest the pointer within
/// `radius_px`. Deterministic: nearest screen distance; exact ties resolved
/// by smaller bone index (stable ID). Non-finite bones are skipped.
pub fn pick_bone(
    bones: &[BoneFrame],
    cam: &CameraFrame,
    screen: [f64; 2],
    radius_px: f64,
) -> Option<usize> {
    if !screen.iter().all(|v| v.is_finite())
        || !cam.finite()
        || radius_px.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
    {
        return None;
    }
    let mut best: Option<(f64, usize)> = None; // (distance, index)
    for (i, b) in bones.iter().enumerate() {
        if !b.finite() {
            continue;
        }
        let Some(sp) = project_to_screen(b.origin_world(), cam) else {
            continue;
        };
        let dx = sp[0] - screen[0];
        let dy = sp[1] - screen[1];
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > radius_px {
            continue;
        }
        if best.is_none_or(|(bd, _)| dist < bd - 1e-9) {
            best = Some((dist, i));
        }
    }
    best.map(|(_, i)| i)
}

// ---------------------------------------------------------------------------
// G1: gizmo geometry (local-space, colored, projectable)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoMode {
    Translate,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoAxis {
    X,
    Y,
    Z,
    XY,
    YZ,
    XZ,
    XYZ,
    E,
    XYZE,
}

impl GizmoAxis {
    pub fn unit(self) -> [f64; 3] {
        match self {
            GizmoAxis::X => [1.0, 0.0, 0.0],
            GizmoAxis::Y => [0.0, 1.0, 0.0],
            GizmoAxis::Z => [0.0, 0.0, 1.0],
            // Installed _unit table contains only single axes. Compound
            // axes are handled by the actual planar/trackball kernels.
            _ => [0., 0., 0.],
        }
    }
    pub fn color(self) -> [f32; 3] {
        match self {
            GizmoAxis::X => [0.88, 0.29, 0.29],
            GizmoAxis::Y => [0.48, 0.78, 0.42],
            GizmoAxis::Z => [0.35, 0.55, 0.93],
            // Installed compound handle material colors, CTC 971-974,
            // 1005-1011 and 1041-1044. Exact picker geometry is separate.
            GizmoAxis::XY => [0., 0., 1.],
            GizmoAxis::YZ => [1., 0., 0.],
            GizmoAxis::XZ => [0., 1., 0.],
            GizmoAxis::XYZ => [1., 1., 1.],
            GizmoAxis::E => [1., 1., 0.],
            GizmoAxis::XYZE => [120. / 255.; 3],
        }
    }
    pub fn index(self) -> usize {
        match self {
            GizmoAxis::X => 0,
            GizmoAxis::Y => 1,
            GizmoAxis::Z => 2,
            GizmoAxis::XY => 3,
            GizmoAxis::YZ => 4,
            GizmoAxis::XZ => 5,
            GizmoAxis::XYZ => 6,
            GizmoAxis::E => 7,
            GizmoAxis::XYZE => 8,
        }
    }
    /// Exact axis inventory of installed pickerTranslate/pickerRotate/pickerScale.
    pub fn valid_for(self, mode: GizmoMode) -> bool {
        match mode {
            GizmoMode::Translate | GizmoMode::Scale => !matches!(self, Self::E | Self::XYZE),
            GizmoMode::Rotate => matches!(self, Self::X | Self::Y | Self::Z | Self::E | Self::XYZE),
        }
    }
}

/// A pickable gizmo handle. `sign` = -1/+1 for axis ends, 0 for rings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandleId {
    pub mode: GizmoMode,
    pub axis: GizmoAxis,
    pub sign: i8,
}

/// One projected gizmo sample point with its handle id and sRGB color.
#[derive(Clone, Copy, Debug)]
pub struct GizmoPoint {
    pub handle: HandleId,
    pub world: [f64; 3],
    pub color: [f32; 3],
}

const RING_STEPS: usize = 24;

/// Gizmo sample points in WORLD space for a bone, in the given mode.
/// Translate/Scale: origin + both signed axis ends at `size` world units.
/// Rotate: `RING_STEPS` points per axis ring (plane perpendicular to the
/// axis), radius `size`. Local-space geometry is transformed by the bone's
/// world affine (real pose, no synthetic frame).
pub fn gizmo_world_points(bone: &BoneFrame, mode: GizmoMode, size: f64) -> Vec<GizmoPoint> {
    let mut out = Vec::new();
    if !bone.finite() || size.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return out;
    }
    for axis in [GizmoAxis::X, GizmoAxis::Y, GizmoAxis::Z] {
        let u = axis.unit();
        match mode {
            GizmoMode::Translate | GizmoMode::Scale => {
                for sign in [1.0, -1.0] {
                    let lp = [u[0] * size * sign, u[1] * size * sign, u[2] * size * sign];
                    out.push(GizmoPoint {
                        handle: HandleId {
                            mode,
                            axis,
                            sign: sign as i8,
                        },
                        world: bone.world.transform_point(lp),
                        color: axis.color(),
                    });
                }
            }
            GizmoMode::Rotate => {
                // Ring plane: perpendicular to the axis (X→YZ, Y→ZX, Z→XY).
                let (e1, e2) = match axis {
                    GizmoAxis::X => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
                    GizmoAxis::Y => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
                    GizmoAxis::Z => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                    _ => unreachable!("legacy geometry iterates single axes only"),
                };
                for k in 0..RING_STEPS {
                    let t = (k as f64) * std::f64::consts::TAU / RING_STEPS as f64;
                    let (c, s) = (t.cos(), t.sin());
                    let lp = [
                        e1[0] * size * c + e2[0] * size * s,
                        e1[1] * size * c + e2[1] * size * s,
                        e1[2] * size * c + e2[2] * size * s,
                    ];
                    out.push(GizmoPoint {
                        handle: HandleId {
                            mode,
                            axis,
                            sign: 0,
                        },
                        world: bone.world.transform_point(lp),
                        color: axis.color(),
                    });
                }
            }
        }
    }
    out
}

/// Project gizmo points to screen; points behind the camera drop out.
pub fn gizmo_screen_points(
    points: &[GizmoPoint],
    cam: &CameraFrame,
) -> Vec<(HandleId, [f64; 2], [f32; 3])> {
    let mut out = Vec::new();
    for p in points {
        if let Some(sp) = project_to_screen(p.world, cam) {
            out.push((p.handle, sp, p.color));
        }
    }
    out
}

/// Pick the gizmo handle nearest the pointer within `radius_px`.
/// Deterministic: nearest screen distance, then mode/axis/sign order.
pub fn pick_handle(
    projected: &[(HandleId, [f64; 2], [f32; 3])],
    screen: [f64; 2],
    radius_px: f64,
) -> Option<HandleId> {
    if !screen.iter().all(|v| v.is_finite())
        || radius_px.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
    {
        return None;
    }
    let mut best: Option<(f64, HandleId)> = None;
    for (handle, sp, _) in projected {
        let dx = sp[0] - screen[0];
        let dy = sp[1] - screen[1];
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > radius_px {
            continue;
        }
        if best.is_none_or(|(bd, _)| dist < bd - 1e-9) {
            best = Some((dist, *handle));
        }
    }
    best.map(|(_, h)| h)
}

// ---------------------------------------------------------------------------
// Pointer ownership arbitration
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PointerOwner {
    #[default]
    None,
    Orbit,
    Gizmo,
}

/// Exclusive ownership for the gesture duration: once the gizmo owns the
/// pointer, orbit can NEVER take it mid-gesture ("gizmo drag must never
/// orbit", seq2639).
#[derive(Clone, Copy, Debug, Default)]
pub struct PointerArbiter {
    owner: PointerOwner,
}

impl PointerArbiter {
    /// Called at pointer-down: a gizmo handle hit claims the pointer for the
    /// gizmo; otherwise orbit owns it.
    pub fn begin(&mut self, gizmo_hit: bool) -> PointerOwner {
        self.owner = if gizmo_hit {
            PointerOwner::Gizmo
        } else {
            PointerOwner::Orbit
        };
        self.owner
    }
    /// Sticky for the gesture: orbit never steals a gizmo-owned pointer.
    pub fn update(&self) -> PointerOwner {
        self.owner
    }
    pub fn end(&mut self) -> PointerOwner {
        let o = self.owner;
        self.owner = PointerOwner::None;
        o
    }
    pub fn cancel(&mut self) {
        self.owner = PointerOwner::None;
    }
}

// ---------------------------------------------------------------------------
// G3: screen→local TRS mapping (parent-scale correct)
// ---------------------------------------------------------------------------

/// Typed refusals — never silent coercion, never invented corrections.
#[derive(Clone, Debug, PartialEq)]
pub enum ManipError {
    NonFinite,
    SingularParent,
    MissingParent,
    SingularBone,
    InvalidCamera,
    InvalidSnap,
    InvalidLimits,
    InvalidAxisMode { axis: GizmoAxis, mode: GizmoMode },
    StaleGeneration { have: u64, want: u64 },
    NoBonePicked,
    NoHandlePicked,
    StaleBoneId { bone: usize, count: usize },
    AlreadyCommitted,
    NotActive,
    Validate(String),
    Commit(String),
}

/// The ABSOLUTE local TRS a gesture produces. CTC parity: the installed source's TRS
/// kernel returns absolute position/quaternion/scale (not deltas), so the host SETS
/// these directly on the bone's channel — this replaces the old delta/multiplier
/// contract (there was no production `DocumentHost` impl yet, only the test mock, so
/// the boundary is being set now). Quaternion is driver WXYZ, matching `BoneFrame.local_rotation`. The native
/// glTF/document convention is XYZW and must be bridged at the host.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrsEdit {
    pub position: [f64; 3],
    pub quaternion: [f64; 4],
    pub scale: [f64; 3],
}

/// The single transaction committed per gesture (host maps it onto
/// AuthorDraft: validate_candidate + adopt/replace_channel, seq2639).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transaction {
    pub bone_id: usize,
    pub mode: GizmoMode,
    pub axis: GizmoAxis,
    pub edit: TrsEdit,
    pub generation: u64,
}

/// Host-side document bridge (HAL wires AuthorDraft here).
pub trait DocumentHost {
    /// Current draft-document bone count (stable-ID validation).
    fn bone_count(&self) -> usize;
    /// Validate the candidate edit for this transaction (HAL: build the
    /// candidate AnimationDocument and run `AuthorDraft::validate_candidate`).
    fn validate_transaction(&self, tx: &Transaction) -> Result<(), String>;
    /// Commit exactly the one transaction (HAL: `AuthorDraft::adopt` /
    /// `replace_channel`). Called AT MOST once per gesture, only after a
    /// successful `validate_transaction`, only on `End`.
    fn commit_transaction(&mut self, tx: &Transaction) -> Result<(), String>;
    /// Undo the committed gesture (HAL: `AuthorDraft::undo`).
    fn undo(&mut self) -> bool;
}

impl<H: DocumentHost + ?Sized> DocumentHost for &mut H {
    fn bone_count(&self) -> usize {
        (**self).bone_count()
    }
    fn validate_transaction(&self, tx: &Transaction) -> Result<(), String> {
        (**self).validate_transaction(tx)
    }
    fn commit_transaction(&mut self, tx: &Transaction) -> Result<(), String> {
        (**self).commit_transaction(tx)
    }
    fn undo(&mut self) -> bool {
        (**self).undo()
    }
}

// ---------------------------------------------------------------------------
// Gesture state machine
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub enum GestureEvent<'a> {
    Begin {
        /// Current selection (stable ID = draft-document bone order index).
        /// Selected-bone-only per seq2639; the host obtains it via
        /// `pick_bone` on pointer-down elsewhere or the bone list.
        selected_bone: usize,
        screen: [f64; 2],
        generation: u64,
        bones: &'a [BoneFrame],
        cam: &'a CameraFrame,
        mode: GizmoMode,
        /// Drag space (local/world) — CTC parity: a real input (the web UI's
        /// local/world toggle). Scale forces local internally (CTC 1386).
        space: Space,
        /// Gizmo arm length in world units.
        size: f64,
        /// Pick radius for handles (px); `None` = default.
        handle_radius_px: Option<f64>,
    },
    Update {
        screen: [f64; 2],
        generation: u64,
    },
    End {
        generation: u64,
    },
    Cancel,
}

/// Production begin event from the already accepted external geometry/picker.
/// No legacy geometry or second hit-test may run after an exact axis is selected.
#[derive(Clone, Copy, Debug)]
pub struct PickedBegin<'a> {
    pub selected_bone: usize,
    pub screen: [f64; 2],
    pub generation: u64,
    pub bones: &'a [BoneFrame],
    pub cam: &'a CameraFrame,
    pub ray_camera: &'a ray::Camera,
    pub mode: GizmoMode,
    pub space: Space,
    pub axis: GizmoAxis,
    /// Optional installed mode-specific snap, frozen when the pointer goes
    /// down. The normal native GUI has no snap setting and supplies None.
    pub snap: Option<f64>,
    /// Optional installed translation clamp. Source defaults are unbounded;
    /// None preserves that behavior for the normal native GUI.
    pub limits: Option<trs::TranslateLimits>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeedOutcome {
    pub owner: PointerOwner,
    /// Preview of the ABSOLUTE local TRS for the current pointer position (host may
    /// render an overlay); `None` until computable.
    pub pending: Option<TrsEdit>,
    /// True exactly when a validated transaction was committed (End only).
    pub committed: bool,
}

/// The evolving gizmo pose carried move-to-move by the CTC parity loop. Mirrors the
/// oracle fixture's per-state fields (worldPosition, worldQuaternion, eye,
/// planeQuaternion, planePosition). Quaternions are Three [x,y,z,w].
#[derive(Clone, Copy, Debug)]
pub struct GizmoPose {
    pub world_position: [f64; 3],
    pub world_quaternion: [f64; 4],
    pub eye: [f64; 3],
    pub plane_quaternion: [f64; 4],
    pub plane_position: [f64; 3],
}

/// Build the LOCAL affine `T * R * S` (column-major `Affine12`) from an absolute local
/// TRS. Quaternion is Three order `[x,y,z,w]`. This is exactly the bone's `.matrix`
/// (Three `Matrix4.compose`), used by `evolve_pose` to rebuild `matrixWorld =
/// parent.matrixWorld * matrix` so the world rotation is extracted by the same
/// column-normalized decomposition CTC's `getWorldQuaternion()` uses — which is NOT
/// `parent_rot * local_rot` when the parent carries a non-uniform scale (shear).
pub fn local_affine_from_trs(position: [f64; 3], q: [f64; 4], scale: [f64; 3]) -> Affine12 {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    // Rotation-matrix columns (Three `Matrix4.makeRotationFromQuaternion`, column-major).
    let c0x = 1.0 - 2.0 * (y * y + z * z);
    let c0y = 2.0 * (x * y + z * w);
    let c0z = 2.0 * (x * z - y * w);
    let c1x = 2.0 * (x * y - z * w);
    let c1y = 1.0 - 2.0 * (x * x + z * z);
    let c1z = 2.0 * (y * z + x * w);
    let c2x = 2.0 * (x * z + y * w);
    let c2y = 2.0 * (y * z - x * w);
    let c2z = 1.0 - 2.0 * (x * x + y * y);
    Affine12([
        c0x * scale[0],
        c0y * scale[0],
        c0z * scale[0],
        c1x * scale[1],
        c1y * scale[1],
        c1z * scale[1],
        c2x * scale[2],
        c2y * scale[2],
        c2z * scale[2],
        position[0],
        position[1],
        position[2],
    ])
}

/// Advance the pose after applying one move's ABSOLUTE local TRS result. This is the
/// state evolution the fixture records per move (HAL seq3035 timing): the bone's new
/// world pose = `parent_world * local_result`; the drag plane for the NEXT move is
/// re-oriented at the new world pose (CTC `updateMatrixWorld`). The world rotation is
/// extracted from the COMPOSED world matrix with the same column-normalized
/// decomposition as CTC's `bone.getWorldQuaternion()` — exact under a non-uniform-scale
/// parent (shear), where `parent_rot * local_rot` would be wrong. `perspective` selects
/// the eye branch (the native authoring viewport is perspective-only; the orthographic
/// branch exists for fixture parity). Verified against the fixture's per-state
/// worldPosition/worldQuaternion/eye/planeQuaternion by the evolution-parity oracle.
#[allow(clippy::too_many_arguments)]
pub fn evolve_pose(
    new_local_position: [f64; 3],
    new_local_quaternion: [f64; 4],
    new_local_scale: [f64; 3],
    parent_world: Affine12,
    camera_position: [f64; 3],
    camera_quaternion: [f64; 4],
    axis: trs::GizmoAxis,
    mode: GizmoMode,
    space: Space,
    perspective: bool,
) -> GizmoPose {
    // Rebuild the bone world matrix exactly as the scene graph does:
    //   matrixWorld = parent.matrixWorld * matrix(local T*R*S)
    // then extract the TRUE world rotation by the same decomposition CTC uses.
    let local = local_affine_from_trs(new_local_position, new_local_quaternion, new_local_scale);
    let world = compose_affine(parent_world, local);
    let world_position = parent_world.transform_point(new_local_position);
    let world_quaternion = ray::affine_rotation_quat(affine12_to_mat4(world));
    let eye = if perspective {
        ray::gizmo_eye(camera_position, world_position)
    } else {
        // Orthographic (CTC 805): -getWorldDirection = camera +Z = R(cam_quat)*(0,0,1).
        ray::quat_rotate_vec(camera_quaternion, [0.0, 0.0, 1.0])
    };
    let plane_quaternion = ray::plane_quaternion(
        world_quaternion,
        axis,
        trs_mode(mode),
        space,
        eye,
        camera_quaternion,
    );
    GizmoPose {
        world_position,
        world_quaternion,
        eye,
        plane_quaternion,
        // The drag plane is anchored at the bone origin (fixture: planePosition ==
        // worldPosition for every state).
        plane_position: world_position,
    }
}

struct Session {
    bone: usize,
    mode: GizmoMode,
    axis: GizmoAxis,
    generation: u64,
    space: Space,
    // --- frozen at pointerDown (CTC: start TRS + pointStart ALWAYS from downState) ---
    down_world_position: [f64; 3],
    point_start: [f64; 3],
    position_start: [f64; 3],
    quaternion_start: [f64; 4],
    scale_start: [f64; 3],
    // --- constant parent / camera geometry (config in fixture terms) ---
    parent_world: Affine12,
    parent_quaternion_inv: [f64; 4],
    parent_scale: [f64; 3],
    parent_position: [f64; 3],
    camera_position: [f64; 3],
    camera_quaternion: [f64; 4],
    perspective: bool,
    // Exact supplied split camera for production. Legacy Begin keeps its
    // original perspective VP-only route, including its historical fence.
    split_camera: Option<ray::Camera>,
    snap: Option<f64>,
    limits: Option<trs::TranslateLimits>,
    // --- evolving pose: PRIOR state for the next move's TrsState + raycast plane ---
    pose: GizmoPose,
    last_point_end: [f64; 3],
    // --- output ---
    last_edit: TrsEdit,
    committed: bool,
}

/// Driver: feed pointer events; it performs the real picking, arbitration,
/// TRS mapping, and the one-validated-commit-per-gesture protocol.
// An owned host allows GTK to keep a gesture across callback invocations
// without a self-referential mutable borrow. Existing oracle hosts can still
// pass &mut H through the forwarding implementation below.
pub struct GestureDriver<H: DocumentHost> {
    host: H,
    arbiter: PointerArbiter,
    session: Option<Session>,
    cam: Option<CameraFrame>,
    rotation_axis: [f64; 3],
}

impl<H: DocumentHost> GestureDriver<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            arbiter: PointerArbiter::default(),
            session: None,
            cam: None,
            rotation_axis: [0.; 3],
        }
    }

    pub fn arbiter(&self) -> PointerOwner {
        self.arbiter.update()
    }

    /// Final installed CTC rotationAxis property from the last successful rotate
    /// move, initially zero. Retain it across release/cancel like the control.
    pub fn rotation_axis(&self) -> [f64; 3] {
        self.rotation_axis
    }

    /// Begin from a picked, source-qualified handle. The geometry owner
    /// provides the selected axis, exact accepted frame and split camera.
    pub fn begin_picked(&mut self, picked: PickedBegin<'_>) -> Result<FeedOutcome, ManipError> {
        if self.session.is_some() {
            return Err(ManipError::NotActive);
        }
        if !picked.axis.valid_for(picked.mode) {
            return Err(ManipError::InvalidAxisMode {
                axis: picked.axis,
                mode: picked.mode,
            });
        }
        if !picked.cam.finite() || !picked.screen.iter().all(|v| v.is_finite()) {
            return Err(ManipError::NonFinite);
        }
        // Snap is a mode-specific positive step. A caller that wants the
        // installed default (null/disabled snap) supplies None.
        if picked
            .snap
            .is_some_and(|step| !step.is_finite() || step <= 0.)
        {
            return Err(ManipError::InvalidSnap);
        }
        // Infinity is intentional for the source's default unbounded axes;
        // NaN and inverted limits must not enter the validated editor.
        if let Some(limits) = picked.limits {
            if picked.mode != GizmoMode::Translate
                || ![
                    (limits.min_x, limits.max_x),
                    (limits.min_y, limits.max_y),
                    (limits.min_z, limits.max_z),
                ]
                .iter()
                .all(|(min, max)| *min <= *max)
            {
                return Err(ManipError::InvalidLimits);
            }
        }
        validate_ray_camera(picked.ray_camera)?;
        let bone = picked
            .bones
            .get(picked.selected_bone)
            .ok_or(ManipError::StaleBoneId {
                bone: picked.selected_bone,
                count: picked.bones.len(),
            })?;
        if picked.selected_bone >= self.host.bone_count() {
            return Err(ManipError::StaleBoneId {
                bone: picked.selected_bone,
                count: self.host.bone_count(),
            });
        }
        if !bone.finite() {
            return Err(ManipError::NonFinite);
        }
        let parent = bone.parent_world.ok_or(ManipError::MissingParent)?;
        if parent.inverse().is_none() {
            return Err(ManipError::SingularParent);
        }
        if bone.world.inverse().is_none() {
            return Err(ManipError::SingularBone);
        }
        let norm = bone
            .local_rotation
            .iter()
            .map(|v| v * v)
            .sum::<f64>()
            .sqrt();
        if !norm.is_finite() || (norm - 1.0).abs() > 1e-4 {
            return Err(ManipError::NonFinite);
        }
        self.start_session(
            picked.selected_bone,
            picked.screen,
            picked.generation,
            bone,
            parent,
            picked.cam,
            picked.mode,
            picked.space,
            picked.axis,
            Some(*picked.ray_camera),
            picked.snap,
            picked.limits,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_session(
        &mut self,
        bone_idx: usize,
        screen: [f64; 2],
        generation: u64,
        bone: &BoneFrame,
        parent_world: Affine12,
        cam: &CameraFrame,
        mode: GizmoMode,
        space: Space,
        axis: GizmoAxis,
        split_camera: Option<ray::Camera>,
        snap: Option<f64>,
        limits: Option<trs::TranslateLimits>,
    ) -> Result<FeedOutcome, ManipError> {
        let bone_mat4 = affine12_to_mat4(bone.world);
        let parent_mat4 = affine12_to_mat4(parent_world);
        let down_world_position = bone.origin_world();
        let down_world_quat = ray::affine_rotation_quat(bone_mat4);
        let parent_quaternion_inv = ray::affine_rotation_inverse(parent_mat4);
        let parent_scale = ray::affine_scale(parent_mat4);
        let parent_position = [parent_world.0[9], parent_world.0[10], parent_world.0[11]];

        // CTC:798-805 camera.matrixWorld.decompose + projection-specific eye.
        // In the legacy route only, preserve its original perspective camera
        // derivation. Production never re-derives a camera from look-at guesses.
        let (camera_position, camera_quaternion, perspective, eye0) =
            if let Some(split) = split_camera {
                let position = ray::set_from_matrix_position(split.matrix_world);
                let quaternion = ray::affine_rotation_quat(split.matrix_world);
                let eye = if split.perspective {
                    ray::gizmo_eye(position, down_world_position)
                } else {
                    ray::gizmo_eye_orthographic(split.matrix_world)
                };
                (position, quaternion, split.perspective, eye)
            } else {
                let position = cam.camera.map(f64::from);
                let target = cam.camera_target.map(f64::from);
                let quaternion = ray::quat_set_from_rotation_matrix(ray::mat4_look_at(
                    position,
                    target,
                    [0.0, 1.0, 0.0],
                ));
                (
                    position,
                    quaternion,
                    true,
                    ray::gizmo_eye(position, down_world_position),
                )
            };
        let position_start = bone.local_position;
        let quaternion_start = ray::gltf_quat_to_three(bone.local_rotation);
        let scale_start = bone.local_scale;
        let ndc = picking::pointer_to_ndc(
            screen[0],
            screen[1],
            0.0,
            0.0,
            f64::from(cam.dimensions[0]),
            f64::from(cam.dimensions[1]),
        )
        .ok_or(ManipError::NonFinite)?;
        let plane_quat0 = ray::plane_quaternion(
            down_world_quat,
            trs_axis(axis),
            trs_mode(mode),
            space,
            eye0,
            camera_quaternion,
        );
        let point_start = if let Some(split) = &split_camera {
            ray::drag_point(
                ndc,
                split,
                plane_quat0,
                down_world_position,
                down_world_position,
            )
        } else {
            ray::drag_point_from_vp(
                f64_vp(cam),
                camera_position,
                ndc,
                plane_quat0,
                down_world_position,
                down_world_position,
            )
        }
        .filter(|point| point.iter().all(|v| v.is_finite()))
        .ok_or(ManipError::NonFinite)?;

        // Acquire orbit exclusion only once the accepted down state is valid.
        let owner = self.arbiter.begin(true);
        self.session = Some(Session {
            bone: bone_idx,
            mode,
            axis,
            generation,
            space,
            down_world_position,
            point_start,
            position_start,
            quaternion_start,
            scale_start,
            parent_world,
            parent_quaternion_inv,
            parent_scale,
            parent_position,
            camera_position,
            camera_quaternion,
            perspective,
            split_camera,
            snap,
            limits,
            pose: GizmoPose {
                world_position: down_world_position,
                world_quaternion: down_world_quat,
                eye: eye0,
                plane_quaternion: plane_quat0,
                plane_position: down_world_position,
            },
            last_point_end: point_start,
            last_edit: TrsEdit {
                position: position_start,
                quaternion: bone.local_rotation,
                scale: scale_start,
            },
            committed: false,
        });
        self.cam = Some(*cam);
        Ok(FeedOutcome {
            owner,
            pending: None,
            committed: false,
        })
    }

    pub fn feed(&mut self, ev: GestureEvent<'_>) -> Result<FeedOutcome, ManipError> {
        match ev {
            GestureEvent::Begin {
                selected_bone,
                screen,
                generation,
                bones,
                cam,
                mode,
                space,
                size,
                handle_radius_px,
            } => {
                if self.session.is_some() {
                    return Err(ManipError::NotActive);
                }
                if !cam.finite() || !screen.iter().all(|v| v.is_finite()) {
                    return Err(ManipError::NonFinite);
                }
                if bones.is_empty() {
                    return Err(ManipError::NoBonePicked);
                }
                // Selected bone only (seq2639): validate the stable ID; the
                // host owns selection (pick_bone / bone list).
                if selected_bone >= bones.len() {
                    return Err(ManipError::StaleBoneId {
                        bone: selected_bone,
                        count: bones.len(),
                    });
                }
                let bone_idx = selected_bone;
                let bone = &bones[bone_idx];
                if !bone.finite() {
                    return Err(ManipError::NonFinite);
                }
                // Parent world affine (identity for roots); a zero-scale parent is
                // refused, not invented (seq2642) — the kernel divides by parent_scale
                // for world-space moves.
                let parent_world = match bone.parent_world {
                    Some(p) => {
                        if p.is_singular() {
                            return Err(ManipError::SingularParent);
                        }
                        p
                    }
                    None => Affine12::IDENTITY,
                };
                // G1: pick the handle within this mode's gizmo geometry.
                let radius = handle_radius_px.unwrap_or(DEFAULT_BONE_RADIUS_PX);
                let pts = gizmo_world_points(bone, mode, size);
                let projected = gizmo_screen_points(&pts, cam);
                let handle =
                    pick_handle(&projected, screen, radius).ok_or(ManipError::NoHandlePicked)?;
                self.start_session(
                    bone_idx,
                    screen,
                    generation,
                    bone,
                    parent_world,
                    cam,
                    mode,
                    space,
                    handle.axis,
                    None,
                    None,
                    None,
                )
            }
            GestureEvent::Update { screen, generation } => {
                let Some(s) = self.session.as_mut() else {
                    return Err(ManipError::NotActive);
                };
                if (s.split_camera.is_some() && generation != s.generation)
                    || generation < s.generation
                {
                    return Err(ManipError::StaleGeneration {
                        have: generation,
                        want: s.generation,
                    });
                }
                if !screen.iter().all(|v| v.is_finite()) {
                    return Err(ManipError::NonFinite);
                }
                let Some(cam) = self.cam else {
                    return Err(ManipError::NotActive);
                };
                // compute_edit ray-casts the prior plane, applies the verified TRS
                // kernel, and advances the evolving pose for the next move.
                let (edit, rotation_axis) = compute_edit(s, &cam, screen)?;
                if let Some(axis) = rotation_axis {
                    self.rotation_axis = axis;
                }
                s.last_edit = edit;
                // Sticky ownership: orbit never steals a gizmo pointer.
                let owner = self.arbiter.update();
                Ok(FeedOutcome {
                    owner,
                    pending: Some(edit),
                    committed: false,
                })
            }
            GestureEvent::End { generation } => {
                let Some(s) = self.session.as_mut() else {
                    return Err(ManipError::NotActive);
                };
                if (s.split_camera.is_some() && generation != s.generation)
                    || generation < s.generation
                {
                    return Err(ManipError::StaleGeneration {
                        have: generation,
                        want: s.generation,
                    });
                }
                if s.committed {
                    return Err(ManipError::AlreadyCommitted);
                }
                if s.bone >= self.host.bone_count() {
                    return Err(ManipError::StaleBoneId {
                        bone: s.bone,
                        count: self.host.bone_count(),
                    });
                }
                let Some(cam) = self.cam else {
                    return Err(ManipError::NotActive);
                };
                // Commit the ABSOLUTE TRS from the last pointer position. CTC parity:
                // pointerUp commits the current object state (= the last pointerMove's
                // result); NO recompute, which would double-advance the evolving pose.
                let _ = cam;
                let edit = s.last_edit;
                let tx = Transaction {
                    bone_id: s.bone,
                    mode: s.mode,
                    axis: s.axis,
                    edit,
                    generation: s.generation,
                };
                // ONE validated transaction per gesture.
                self.host
                    .validate_transaction(&tx)
                    .map_err(ManipError::Validate)?;
                self.host
                    .commit_transaction(&tx)
                    .map_err(ManipError::Commit)?;
                let owner = self.arbiter.end();
                self.session = None;
                self.cam = None;
                Ok(FeedOutcome {
                    owner,
                    pending: Some(edit),
                    committed: true,
                })
            }
            GestureEvent::Cancel => {
                // Mutates nothing; ownership released.
                self.arbiter.cancel();
                self.session = None;
                self.cam = None;
                Ok(FeedOutcome {
                    owner: PointerOwner::None,
                    pending: None,
                    committed: false,
                })
            }
        }
    }
}

/// Three's inverse helper returns an all-zero matrix for a singular input;
/// also catch nonfinite results, so no fabricated inverse can enter a drag.
fn invertible_matrix(m: [f64; 16]) -> bool {
    if !m.iter().all(|x| x.is_finite()) {
        return false;
    }
    let inverse = ray::mat4_invert(m);
    inverse.iter().all(|x| x.is_finite()) && inverse.iter().any(|x| *x != 0.)
}

fn validate_ray_camera(cam: &ray::Camera) -> Result<(), ManipError> {
    let w = cam.matrix_world;
    let p = cam.projection_matrix;
    let affine = [w[3], w[7], w[11]].iter().all(|v| v.abs() < 1e-12) && (w[15] - 1.).abs() < 1e-12;
    let matching_projection = if cam.perspective {
        p[11] != 0. && p[15] == 0.
    } else {
        p[11] == 0. && p[15] == 1.
    };
    if !affine || !matching_projection || !invertible_matrix(w) || !invertible_matrix(p) {
        return Err(ManipError::InvalidCamera);
    }
    Ok(())
}

/// Construct the exact ray camera from an accepted view/projection receipt.
/// The installed ray oracle verifies both perspective and orthographic paths;
/// native projection depth is preserved, not reinterpreted as a new FOV.
pub fn ray_camera_from_view(
    view: [f64; 16],
    projection: [f64; 16],
    perspective: bool,
) -> Result<ray::Camera, ManipError> {
    if !invertible_matrix(view) || !invertible_matrix(projection) {
        return Err(ManipError::InvalidCamera);
    }
    let cam = ray::Camera {
        matrix_world: ray::mat4_invert(view),
        projection_matrix: projection,
        perspective,
    };
    validate_ray_camera(&cam)?;
    Ok(cam)
}

/// Convert the accepted frame's column-major `[f32;16]` view_projection to the kernel's
/// `[f64;16]` Mat4x4 (same column-major layout; the drag ray needs f64).
fn f64_vp(cam: &CameraFrame) -> [f64; 16] {
    let mut out = [0.0f64; 16];
    for (i, v) in cam.view_projection.iter().enumerate() {
        out[i] = *v as f64;
    }
    out
}

/// G3 (rewired): pointer -> drag-plane ray-cast -> ABSOLUTE local TRS via the verified
/// TRS kernel, with CTC parity (HAL seq3035 timing). Mutates the session's evolving
/// pose (the next move raycasts the plane re-oriented at this move's result) and records
/// `last_point_end` (CTC: a parallel ray keeps the previous pointEnd). Returns the
/// absolute local TRS for this pointer position.
fn compute_edit(
    s: &mut Session,
    cam: &CameraFrame,
    screen: [f64; 2],
) -> Result<(TrsEdit, Option<[f64; 3]>), ManipError> {
    if !screen.iter().all(|v| v.is_finite()) {
        return Err(ManipError::NonFinite);
    }
    let vp = f64_vp(cam);
    let ndc = picking::pointer_to_ndc(
        screen[0],
        screen[1],
        0.0,
        0.0,
        cam.dimensions[0] as f64,
        cam.dimensions[1] as f64,
    )
    .ok_or(ManipError::NonFinite)?;
    // pointEnd on the PRIOR plane (HAL seq3035: move i raycasts the plane before move
    // i). A parallel ray (no hit) keeps the previous pointEnd (CTC pointerMove).
    let point_end = if let Some(split) = &s.split_camera {
        ray::drag_point(
            ndc,
            split,
            s.pose.plane_quaternion,
            s.pose.plane_position,
            s.down_world_position,
        )
    } else {
        ray::drag_point_from_vp(
            vp,
            s.camera_position,
            ndc,
            s.pose.plane_quaternion,
            s.pose.plane_position,
            s.down_world_position,
        )
    }
    .unwrap_or(s.last_point_end);
    if !point_end.iter().all(|v| v.is_finite()) {
        return Err(ManipError::NonFinite);
    }
    // TrsState from the PRIOR pose (worldQuaternion/eye/worldPosition) + frozen down
    // start TRS/pointStart + constant parent/camera — exactly the fixture's assembly.
    let st = trs::TrsState {
        point_start: s.point_start,
        point_end,
        position_start: s.position_start,
        quaternion_start: s.quaternion_start,
        scale_start: s.scale_start,
        world_quaternion: s.pose.world_quaternion,
        parent_quaternion_inv: s.parent_quaternion_inv,
        parent_scale: s.parent_scale,
        parent_position: s.parent_position,
        eye: s.pose.eye,
        world_position: s.pose.world_position,
        camera_position: s.camera_position,
        snap: s.snap,
        limits: s.limits,
    };
    let axis = trs_axis(s.axis);
    // Each mode changes exactly one component; the others hold their frozen start value.
    let (position, quaternion_three, scale, rotation_axis) = match s.mode {
        GizmoMode::Translate => (
            trs::translate_result(&st, axis, s.space),
            s.quaternion_start,
            s.scale_start,
            None,
        ),
        GizmoMode::Rotate => {
            let (q, rotation_axis) = trs::rotate_result_with_axis(&st, axis, s.space);
            (s.position_start, q, s.scale_start, Some(rotation_axis))
        }
        GizmoMode::Scale => (
            s.position_start,
            s.quaternion_start,
            trs::scale_result(&st, axis),
            None,
        ),
    };
    if !position.iter().chain(scale.iter()).all(|v| v.is_finite())
        || !quaternion_three.iter().all(|v| v.is_finite())
        || rotation_axis.is_some_and(|axis| !axis.iter().all(|v| v.is_finite()))
    {
        return Err(ManipError::NonFinite);
    }
    if s.split_camera.is_some() {
        let norm = quaternion_three.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !norm.is_finite() || (norm - 1.).abs() > 1e-4 {
            return Err(ManipError::NonFinite);
        }
    }
    // Advance the evolving pose for the NEXT move (world pose + re-oriented plane).
    s.pose = evolve_pose(
        position,
        quaternion_three,
        scale,
        s.parent_world,
        s.camera_position,
        s.camera_quaternion,
        axis,
        s.mode,
        s.space,
        s.perspective,
    );
    s.last_point_end = point_end;
    // Absolute local TRS; quaternion Three -> glTF at the public boundary.
    Ok((
        TrsEdit {
            position,
            quaternion: ray::three_to_gltf(quaternion_three),
            scale,
        },
        rotation_axis,
    ))
}
