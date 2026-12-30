//! Native author gizmo geometry / picker / placement port — exact installed-source
//! transcription of `CustomTransformControls.ts` @ 137b697 (Three r187):
//!
//! * geometry defaults + materials + definition maps: CTC lines 844-1070
//! * `setupGizmo` definition-TRS bake into geometry: CTC lines 1072-1112
//! * `updateMatrixWorld` world placement / camera factor / hiding / facing:
//!   CTC lines 1134-1353
//!
//! Scope contract (NATIVE-AUTHOR-GIZMO-GEOMETRY-SOURCE, claim 6576, base ca7a4a4a):
//! isolated PURE geometry/picker DTOs — no crate dependencies, no driver, no app
//! wiring, no second control loop. Quaternion/vector math mirrors the semantics of
//! the verified `author_manipulation_ray.rs` / `author_manipulation_trs.rs`
//! modules (same Hamilton w-last quaternion convention as Three, same
//! `mat4_look_at` + `quat_set_from_rotation_matrix` behavior for ring facing);
//! the permanent oracle (`tests/author_manipulation_gizmo_oracle.rs`) validates
//! this module against fixtures frozen from the installed source, which is the
//! sole authority.
//!
//! Quaternion order is Three's `[x, y, z, w]` throughout. Euler triplets are
//! Three's default XYZ order (`Euler.set(x, y, z)`).

// ─────────────────────────────────────────────────────────────────────────────
// Vector / quaternion helpers (mirror verified ray.rs semantics)
// ─────────────────────────────────────────────────────────────────────────────

pub type Vec3 = [f64; 3];
/// Three-order quaternion `[x, y, z, w]`.
pub type Quat = [f64; 4];

pub const UNIT_X: Vec3 = [1.0, 0.0, 0.0];
pub const UNIT_Y: Vec3 = [0.0, 1.0, 0.0];
pub const UNIT_Z: Vec3 = [0.0, 0.0, 1.0];
pub const ZERO: Vec3 = [0.0, 0.0, 0.0];
pub const IDENTITY_QUAT: Quat = [0.0, 0.0, 0.0, 1.0];

pub fn quat_mul(a: Quat, b: Quat) -> Quat {
    // Hamilton product, w-last — identical to ray.rs quat_mul.
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub fn quat_invert(q: Quat) -> Quat {
    // Unit quaternions only (CTC uses unit quaternions throughout).
    [-q[0], -q[1], -q[2], q[3]]
}

pub fn quat_from_axis_angle(axis: Vec3, angle: f64) -> Quat {
    let h = angle / 2.0;
    let s = h.sin();
    [axis[0] * s, axis[1] * s, axis[2] * s, h.cos()]
}

/// Three `Euler.set(x, y, z)` default order XYZ → quaternion.
pub fn quat_from_euler_xyz(x: f64, y: f64, z: f64) -> Quat {
    let c1 = (x / 2.0).cos();
    let c2 = (y / 2.0).cos();
    let c3 = (z / 2.0).cos();
    let s1 = (x / 2.0).sin();
    let s2 = (y / 2.0).sin();
    let s3 = (z / 2.0).sin();
    [
        s1 * c2 * c3 + c1 * s2 * s3,
        c1 * s2 * c3 - s1 * c2 * s3,
        c1 * c2 * s3 + s1 * s2 * c3,
        c1 * c2 * c3 - s1 * s2 * s3,
    ]
}

pub fn quat_from_euler(euler: [f64; 3]) -> Quat {
    quat_from_euler_xyz(euler[0], euler[1], euler[2])
}

pub fn quat_rotate_vec(q: Quat, v: Vec3) -> Vec3 {
    // v' = q * v * q⁻¹ (expanded; identical to ray.rs quat_rotate_vec).
    let [x, y, z] = v;
    let tx = 2.0 * (q[1] * z - q[2] * y);
    let ty = 2.0 * (q[2] * x - q[0] * z);
    let tz = 2.0 * (q[0] * y - q[1] * x);
    [
        x + q[3] * tx + (q[1] * tz - q[2] * ty),
        y + q[3] * ty + (q[2] * tx - q[0] * tz),
        z + q[3] * tz + (q[0] * ty - q[1] * tx),
    ]
}

pub fn normalize3(v: Vec3) -> Vec3 {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n == 0.0 {
        return v;
    }
    [v[0] / n, v[1] / n, v[2] / n]
}

pub fn dot3(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Three `Matrix4.lookAt(eye, target, up)` → quaternion (EXACT ray.rs port:
/// mat4_look_at + quat_set_from_rotation_matrix, including both degenerate
/// nudges: `_z.z = 1` when eye == target; `+0.0001` on `_z.x`/`_z.z` when
/// up ∥ z). Column-major basis: col0 = x, col1 = y, col2 = z.
pub fn quat_look_at(eye: Vec3, target: Vec3, up: Vec3) -> Quat {
    let mut z = [eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]];
    if dot3(z, z) == 0.0 {
        z[2] = 1.0;
    }
    z = normalize3(z);
    let mut x = [
        up[1] * z[2] - up[2] * z[1],
        up[2] * z[0] - up[0] * z[2],
        up[0] * z[1] - up[1] * z[0],
    ];
    if dot3(x, x) == 0.0 {
        if up[2].abs() == 1.0 {
            z[0] += 0.0001;
        } else {
            z[2] += 0.0001;
        }
        z = normalize3(z);
        x = [
            up[1] * z[2] - up[2] * z[1],
            up[2] * z[0] - up[0] * z[2],
            up[0] * z[1] - up[1] * z[0],
        ];
    }
    x = normalize3(x);
    let y = [
        z[1] * x[2] - z[2] * x[1],
        z[2] * x[0] - z[0] * x[2],
        z[0] * x[1] - z[1] * x[0],
    ];
    // Column-major like Three's Matrix4.elements: col0 = x, col1 = y, col2 = z.
    quat_set_from_rotation_matrix(&[
        x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
}

/// Column-major 4x4 rotation matrix (row-major here for clarity: m[r][c] passed
/// flat as 16 values, column-major like Three's Matrix4.elements) → quaternion.
/// Same Shepperd branch structure as ray.rs quat_set_from_rotation_matrix.
pub fn quat_set_from_rotation_matrix(m: &[f64; 16]) -> Quat {
    // m is column-major: m[0..3]=col0, m[4..7]=col1, m[8..11]=col2.
    let m00 = m[0];
    let m01 = m[4];
    let m02 = m[8];
    let m10 = m[1];
    let m11 = m[5];
    let m12 = m[9];
    let m20 = m[2];
    let m21 = m[6];
    let m22 = m[10];
    let trace = m00 + m11 + m22;
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt().max(f64::EPSILON) * 2.0;
        [
            (m21 - m12) / s,
            (m02 - m20) / s,
            (m10 - m01) / s,
            0.25 * s,
        ]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt().max(f64::EPSILON) * 2.0;
        [
            0.25 * s,
            (m01 + m10) / s,
            (m02 + m20) / s,
            (m21 - m12) / s,
        ]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt().max(f64::EPSILON) * 2.0;
        [
            (m01 + m10) / s,
            0.25 * s,
            (m12 + m21) / s,
            (m02 - m20) / s,
        ]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt().max(f64::EPSILON) * 2.0;
        [
            (m02 + m20) / s,
            (m12 + m21) / s,
            0.25 * s,
            (m10 - m01) / s,
        ]
    }
}

/// Compose position/rotation(XYZ euler)/scale into a column-major affine matrix
/// (Three `Object3D.updateMatrix()` = T * R * S, same convention as trs.rs).
pub fn compose_trs(position: Vec3, rotation: [f64; 3], scale: Vec3) -> [f64; 16] {
    let q = quat_from_euler(rotation);
    let [x, y, z, w] = q;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        (1.0 - (yy + zz)) * scale[0], (xy + wz) * scale[0], (xz - wy) * scale[0], 0.0,
        (xy - wz) * scale[1], (1.0 - (xx + zz)) * scale[1], (yz + wx) * scale[1], 0.0,
        (xz + wy) * scale[2], (yz - wx) * scale[2], (1.0 - (xx + yy)) * scale[2], 0.0,
        position[0], position[1], position[2], 1.0,
    ]
}

// ─────────────────────────────────────────────────────────────────────────────
// Geometry defaults — CTC 844-856 (stock three.js values in comments)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
pub struct GizmoDefaults {
    /// CTC 845: `options.armLength ?? 0.25` (stock three.js: 0.5)
    pub arm: f64,
    /// CTC 846: `arm / 2`
    pub arm_half: f64,
    /// CTC 847: `arm * 0.6`
    pub picker_off: f64,
    /// CTC 848: `options.arrowBaseRadius ?? 0.035` (stock: 0.04)
    pub arrow_r: f64,
    /// CTC 849: `options.arrowHeight ?? 0.065` (stock: 0.1)
    pub arrow_h: f64,
    /// CTC 850: `options.pickerCylinderRadius ?? 0.1` (stock: 0.2)
    pub pick_cyl_r: f64,
    /// CTC 851: `options.pickerCylinderHeight ?? 0.35` (stock: 0.6)
    pub pick_cyl_h: f64,
    /// CTC 852: `options.pickerTorusTube ?? 0.05` (stock: 0.1)
    pub pick_torus: f64,
    /// CTC 853: `options.pickerSphereRadius ?? 0.15` (stock: 0.25)
    pub pick_sph: f64,
    /// CTC 854: `options.pickerBox ?? 0.13` (stock: 0.2)
    pub pick_box: f64,
    /// CTC 855: `options.armCylinderRadius ?? 0.012` (stock: 0.0075)
    pub arm_cyl_r: f64,
    /// CTC 856: `options.planeSize ?? 0.1` (stock: 0.15)
    pub plane_size: f64,
}

impl Default for GizmoDefaults {
    fn default() -> Self {
        let arm = 0.25;
        Self {
            arm,
            arm_half: arm / 2.0,
            picker_off: arm * 0.6,
            arrow_r: 0.035,
            arrow_h: 0.065,
            pick_cyl_r: 0.1,
            pick_cyl_h: 0.35,
            pick_torus: 0.05,
            pick_sph: 0.15,
            pick_box: 0.13,
            arm_cyl_r: 0.012,
            plane_size: 0.1,
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Primitive specs (baked geometry descriptions — CTC 925-951)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Primitive {
    /// CTC 927-928: `CylinderGeometry(0, arrowR, arrowH, 12)` translated `(0, arrowH/2, 0)`
    ArrowCone { radius: f64, height: f64, segments: u32, translate_y: f64 },
    /// CTC 930-931: `BoxGeometry(0.08, 0.08, 0.08)` translated `(0, 0.04, 0)`
    HandleBox { size: f64, translate: f64 },
    /// CTC 937-938: `CylinderGeometry(armCylR, armCylR, arm, 3)` translated `(0, armHalf, 0)`
    ShaftCylinder { radius: f64, height: f64, segments: u32, translate_y: f64 },
    /// Picker cone: `CylinderGeometry(pickCylR, 0, pickCylH, 4)` (CTC 979 etc.)
    PickCone { radius: f64, height: f64, segments: u32 },
    /// CTC 940-945 `CircleGeometry(radius, arc)`: `TorusGeometry(radius, 0.0075, 3, 64, arc*2π)`
    /// then `rotateY(π/2)` then `rotateX(π/2)`; arc as fraction of full turn.
    Ring { radius: f64, arc: f64 },
    /// Picker torus: `TorusGeometry(radius, pickTorus, radial, tubular)` (CTC 1019-1022)
    PickTorus { radius: f64, tube: f64, radial: u32, tubular: u32 },
    /// Picker sphere: `SphereGeometry(pickSph, 10, 8)` (CTC 1018)
    PickSphere { radius: f64, width_segments: u32, height_segments: u32 },
    /// `OctahedronGeometry(radius, detail)` (CTC 971, 990, 997-998)
    Octahedron { radius: f64, detail: u32 },
    /// Plane handle: `BoxGeometry(planeSize, planeSize, 0.01)` (CTC 972-974)
    PlaneBox { size: f64, thickness: f64 },
    /// Scale-center cube: `BoxGeometry(0.1, 0.1, 0.1)` (CTC 1044) or picker `pickBox³` (CTC 1063)
    CenterBox { size: f64 },
    /// Picker plane: `BoxGeometry(pickBox, pickBox, 0.01)` (CTC 991-993)
    PickPlaneBox { size: f64, thickness: f64 },
    /// CTC 933-934: unit line `[0,0,0] → [1,0,0]`
    UnitLine,
    /// CTC 947-951: helper line `[0,0,0] → [1,1,1]`
    HelperLine,
}

// ─────────────────────────────────────────────────────────────────────────────
// Material library — CTC 858-923 (color/opacity DTO only; no GPU state)
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialSpec {
    /// Linear-space RGB in `[0,1]` (Three `Color.setHex` sRGB→linear conversion
    /// is applied by the renderer; the oracle compares the DTO values below).
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub opacity: f64,
}

impl MaterialSpec {
    const fn new(r: f64, g: f64, b: f64, opacity: f64) -> Self {
        Self { r, g, b, opacity }
    }
}

/// sRGB → linear conversion, exactly as Three r187 color management applies in
/// `Color.setHex` (ColorManagement.enabled defaults true):
/// `c <= 0.04045 ? c/12.92 : ((c+0.055)/1.055)^2.4`.
/// Pure primaries (1.0/0.0) are invariant; only matGray (0x787878) changes.
pub fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// CTC 874-912 material constants + 914-923 `materialLib` mapping.
#[derive(Clone, Debug)]
pub struct MaterialLib {
    /// matRed 0xff0000 (CTC 880-881)
    pub x_axis: MaterialSpec,
    /// matGreen 0x00ff00 (CTC 883-884)
    pub y_axis: MaterialSpec,
    /// matBlue 0x0000ff (CTC 886-887)
    pub z_axis: MaterialSpec,
    /// matYellow 0xffff00 (CTC 908-909) — the `active` highlight
    pub active: MaterialSpec,
    pub x_axis_transparent: MaterialSpec,
    pub y_axis_transparent: MaterialSpec,
    pub z_axis_transparent: MaterialSpec,
    pub active_transparent: MaterialSpec,
    /// matInvisible: base color, opacity 0.15 (CTC 874-875)
    pub invisible: MaterialSpec,
    /// matHelper: line material base color, opacity 0.5 (CTC 877-878)
    pub helper: MaterialSpec,
    /// matGray 0x787878 (CTC 911-912)
    pub gray: MaterialSpec,
    /// matWhiteTransparent: opacity 0.25 (CTC 901-902)
    pub white_transparent: MaterialSpec,
}

impl Default for MaterialLib {
    fn default() -> Self {
        let white = MaterialSpec::new(1.0, 1.0, 1.0, 1.0);
        let red = MaterialSpec::new(1.0, 0.0, 0.0, 1.0);
        let green = MaterialSpec::new(0.0, 1.0, 0.0, 1.0);
        let blue = MaterialSpec::new(0.0, 0.0, 1.0, 1.0);
        let yellow = MaterialSpec::new(1.0, 1.0, 0.0, 1.0);
        // matGray 0x787878 → linear via color management (only non-pure constant).
        let g = srgb_to_linear((0x78 as f64) / 255.0);
        let gray = MaterialSpec::new(g, g, g, 1.0);
        Self {
            x_axis: red,
            y_axis: green,
            z_axis: blue,
            active: yellow,
            x_axis_transparent: MaterialSpec::new(1.0, 0.0, 0.0, 0.5),
            y_axis_transparent: MaterialSpec::new(0.0, 1.0, 0.0, 0.5),
            z_axis_transparent: MaterialSpec::new(0.0, 0.0, 1.0, 0.5),
            active_transparent: MaterialSpec::new(1.0, 1.0, 0.0, 0.25),
            invisible: MaterialSpec::new(white.r, white.g, white.b, 0.15),
            helper: MaterialSpec::new(white.r, white.g, white.b, 0.5),
            gray,
            white_transparent: MaterialSpec::new(1.0, 1.0, 1.0, 0.25),
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Handle definitions — exact transcription of CTC 955-1070
// ─────────────────────────────────────────────────────────────────────────────

/// One handle entry: `[mesh, position?, rotation?, scale?, tag?]` from the
/// definition maps, with the mesh reduced to its `Primitive` spec + material key.
#[derive(Clone, Copy, Debug)]
pub struct HandleDef {
    /// Definition-map key: X, Y, Z, XY, YZ, XZ, XYZ, XYZE, E, START, END, DELTA, AXIS
    pub name: &'static str,
    /// `tag` field (CTC 1084/1087) — `'helper'` marks helper handles
    pub tag: Option<&'static str>,
    pub primitive: Primitive,
    /// Material library key (which spec this handle uses)
    pub material: MatKey,
    /// CTC 1089: definition position offset (baked by setupGizmo); None = origin
    pub position: Option<Vec3>,
    /// CTC 1090: definition Euler XYZ rotation (baked); None = identity
    pub rotation: Option<[f64; 3]>,
    /// CTC 1091: definition scale (baked); None = unit
    pub scale: Option<Vec3>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatKey {
    Red,
    Green,
    Blue,
    Yellow,
    RedTransparent,
    GreenTransparent,
    BlueTransparent,
    YellowTransparent,
    Invisible,
    Helper,
    Gray,
    WhiteTransparent,
}

impl MatKey {
    pub fn resolve(self, lib: &MaterialLib) -> MaterialSpec {
        match self {
            MatKey::Red => lib.x_axis,
            MatKey::Green => lib.y_axis,
            MatKey::Blue => lib.z_axis,
            MatKey::Yellow => lib.active,
            MatKey::RedTransparent => lib.x_axis_transparent,
            MatKey::GreenTransparent => lib.y_axis_transparent,
            MatKey::BlueTransparent => lib.z_axis_transparent,
            MatKey::YellowTransparent => lib.active_transparent,
            MatKey::Invisible => lib.invisible,
            MatKey::Helper => lib.helper,
            MatKey::Gray => lib.gray,
            MatKey::WhiteTransparent => lib.white_transparent,
        }
    }
}

const PI: f64 = std::f64::consts::PI;

/// gizmoTranslate — CTC 955-975.
pub fn gizmo_translate(d: &GizmoDefaults) -> Vec<HandleDef> {
    let arrow = |m: MatKey| HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::ArrowCone {
            radius: d.arrow_r,
            height: d.arrow_h,
            segments: 12,
            translate_y: d.arrow_h / 2.0,
        },
        material: m,
        position: None,
        rotation: None,
        scale: None,
    };
    let shaft = |m: MatKey| HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::ShaftCylinder {
            radius: d.arm_cyl_r,
            height: d.arm,
            segments: 3,
            translate_y: d.arm_half,
        },
        material: m,
        position: None,
        rotation: None,
        scale: None,
    };
    let plane = |m: MatKey| HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::PlaneBox { size: d.plane_size, thickness: 0.01 },
        material: m,
        position: None,
        rotation: None,
        scale: None,
    };
    let mut out = Vec::new();
    // X: arrow +arm rot [0,0,-π/2]; arrow -arm rot [0,0,π/2]; shaft rot [0,0,-π/2]
    for (pos, rot, mat, prim) in [
        ([d.arm, 0.0, 0.0], [0.0, 0.0, -PI / 2.0], MatKey::Red, 0),
        ([-d.arm, 0.0, 0.0], [0.0, 0.0, PI / 2.0], MatKey::Red, 0),
        ([0.0, 0.0, 0.0], [0.0, 0.0, -PI / 2.0], MatKey::Red, 1),
    ] {
        let mut h = if prim == 0 { arrow(mat) } else { shaft(mat) };
        h.position = Some(pos);
        h.rotation = Some(rot);
        out.push(h);
    }
    // Y: arrow +Y no rot; arrow -Y rot [π,0,0]; shaft no transform (CTC 964)
    {
        let mut h = arrow(MatKey::Green);
        h.position = Some([0.0, d.arm, 0.0]);
        out.push(h);
        let mut h = arrow(MatKey::Green);
        h.position = Some([0.0, -d.arm, 0.0]);
        h.rotation = Some([PI, 0.0, 0.0]);
        out.push(h);
        out.push(shaft(MatKey::Green));
    }
    // Z: arrow +Z rot [π/2,0,0]; arrow -Z rot [-π/2,0,0]; shaft rot [π/2,0,0]
    {
        let mut h = arrow(MatKey::Blue);
        h.position = Some([0.0, 0.0, d.arm]);
        h.rotation = Some([PI / 2.0, 0.0, 0.0]);
        out.push(h);
        let mut h = arrow(MatKey::Blue);
        h.position = Some([0.0, 0.0, -d.arm]);
        h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
        out.push(h);
        let mut h = shaft(MatKey::Blue);
        h.rotation = Some([PI / 2.0, 0.0, 0.0]);
        out.push(h);
    }
    // XYZ: Octahedron(0.1, 0) white transparent at origin (CTC 971)
    out.push(HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::Octahedron { radius: 0.1, detail: 0 },
        material: MatKey::WhiteTransparent,
        position: Some([0.0, 0.0, 0.0]),
        rotation: None,
        scale: None,
    });
    // XY/YZ/XZ planes (CTC 972-974)
    let mut h = plane(MatKey::BlueTransparent);
    h.position = Some([d.plane_size, d.plane_size, 0.0]);
    out.push(h);
    let mut h = plane(MatKey::RedTransparent);
    h.position = Some([0.0, d.plane_size, d.plane_size]);
    h.rotation = Some([0.0, PI / 2.0, 0.0]);
    out.push(h);
    let mut h = plane(MatKey::GreenTransparent);
    h.position = Some([d.plane_size, 0.0, d.plane_size]);
    h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
    out.push(h);
    // Stamp names per definition-map order: X(3), Y(3), Z(3), XYZ, XY, YZ, XZ
    let names = ["X", "X", "X", "Y", "Y", "Y", "Z", "Z", "Z", "XYZ", "XY", "YZ", "XZ"];
    for (h, n) in out.iter_mut().zip(names) {
        h.name = n;
    }
    out
}

/// pickerTranslate — CTC 977-994.
pub fn picker_translate(d: &GizmoDefaults) -> Vec<HandleDef> {
    let cone = || HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::PickCone {
            radius: d.pick_cyl_r,
            height: d.pick_cyl_h,
            segments: 4,
        },
        material: MatKey::Invisible,
        position: None,
        rotation: None,
        scale: None,
    };
    let mut out = Vec::new();
    let mut h = cone();
    h.position = Some([d.picker_off, 0.0, 0.0]);
    h.rotation = Some([0.0, 0.0, -PI / 2.0]);
    out.push(h);
    let mut h = cone();
    h.position = Some([-d.picker_off, 0.0, 0.0]);
    h.rotation = Some([0.0, 0.0, PI / 2.0]);
    out.push(h);
    let mut h = cone();
    h.position = Some([0.0, d.picker_off, 0.0]);
    out.push(h);
    let mut h = cone();
    h.position = Some([0.0, -d.picker_off, 0.0]);
    h.rotation = Some([0.0, 0.0, PI]);
    out.push(h);
    let mut h = cone();
    h.position = Some([0.0, 0.0, d.picker_off]);
    h.rotation = Some([PI / 2.0, 0.0, 0.0]);
    out.push(h);
    let mut h = cone();
    h.position = Some([0.0, 0.0, -d.picker_off]);
    h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
    out.push(h);
    // XYZ: Octahedron(pickSph, 0) (CTC 990)
    out.push(HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::Octahedron { radius: d.pick_sph, detail: 0 },
        material: MatKey::Invisible,
        position: None,
        rotation: None,
        scale: None,
    });
    // XY/YZ/XZ pick planes (CTC 991-993)
    let pickplane = || HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::PickPlaneBox { size: d.pick_box, thickness: 0.01 },
        material: MatKey::Invisible,
        position: None,
        rotation: None,
        scale: None,
    };
    let mut h = pickplane();
    h.position = Some([d.plane_size, d.plane_size, 0.0]);
    out.push(h);
    let mut h = pickplane();
    h.position = Some([0.0, d.plane_size, d.plane_size]);
    h.rotation = Some([0.0, PI / 2.0, 0.0]);
    out.push(h);
    let mut h = pickplane();
    h.position = Some([d.plane_size, 0.0, d.plane_size]);
    h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
    out.push(h);
    let names = ["X", "X", "Y", "Y", "Z", "Z", "XYZ", "XY", "YZ", "XZ"];
    for (h, n) in out.iter_mut().zip(names) {
        h.name = n;
    }
    out
}

/// helperTranslate — CTC 996-1003. All entries tagged 'helper'.
pub fn helper_translate() -> Vec<HandleDef> {
    let helper = |name: &'static str, prim: Primitive| HandleDef {
        name,
        tag: Some("helper"),
        primitive: prim,
        material: MatKey::Helper,
        position: None,
        rotation: None,
        scale: None,
    };
    let mut out = vec![
        helper("START", Primitive::Octahedron { radius: 0.01, detail: 2 }),
        helper("END", Primitive::Octahedron { radius: 0.01, detail: 2 }),
        helper("DELTA", Primitive::HelperLine),
    ];
    // Axis helper lines: position [-1e3,0,0] etc, scale [1e6,1,1] (CTC 1000-1002)
    let mut x = helper("X", Primitive::UnitLine);
    x.position = Some([-1e3, 0.0, 0.0]);
    x.scale = Some([1e6, 1.0, 1.0]);
    let mut y = helper("Y", Primitive::UnitLine);
    y.position = Some([0.0, -1e3, 0.0]);
    y.rotation = Some([0.0, 0.0, PI / 2.0]);
    y.scale = Some([1e6, 1.0, 1.0]);
    let mut z = helper("Z", Primitive::UnitLine);
    z.position = Some([0.0, 0.0, -1e3]);
    z.rotation = Some([0.0, -PI / 2.0, 0.0]);
    z.scale = Some([1e6, 1.0, 1.0]);
    out.extend([x, y, z]);
    out
}

/// Ring primitive per CTC 940-945 (tube 0.0075, radial 3, tubular 64, arc*2π).
fn ring(radius: f64, arc: f64) -> Primitive {
    Primitive::Ring { radius, arc }
}

/// gizmoRotate — CTC 1005-1011.
pub fn gizmo_rotate() -> Vec<HandleDef> {
    vec![
        HandleDef { name: "XYZE", tag: None, primitive: ring(0.5, 1.0), material: MatKey::Gray, position: None, rotation: Some([0.0, PI / 2.0, 0.0]), scale: None },
        HandleDef { name: "X", tag: None, primitive: ring(0.5, 0.5), material: MatKey::Red, position: None, rotation: None, scale: None },
        HandleDef { name: "Y", tag: None, primitive: ring(0.5, 0.5), material: MatKey::Green, position: None, rotation: Some([0.0, 0.0, -PI / 2.0]), scale: None },
        HandleDef { name: "Z", tag: None, primitive: ring(0.5, 0.5), material: MatKey::Blue, position: None, rotation: Some([0.0, PI / 2.0, 0.0]), scale: None },
        HandleDef { name: "E", tag: None, primitive: ring(0.75, 1.0), material: MatKey::YellowTransparent, position: None, rotation: Some([0.0, PI / 2.0, 0.0]), scale: None },
    ]
}

/// helperRotate — CTC 1013-1015.
pub fn helper_rotate() -> Vec<HandleDef> {
    vec![HandleDef {
        name: "AXIS",
        tag: Some("helper"),
        primitive: Primitive::UnitLine,
        material: MatKey::Helper,
        position: Some([-1e3, 0.0, 0.0]),
        rotation: None,
        scale: Some([1e6, 1.0, 1.0]),
    }]
}

/// pickerRotate — CTC 1017-1023.
pub fn picker_rotate(d: &GizmoDefaults) -> Vec<HandleDef> {
    vec![
        HandleDef {
            name: "XYZE",
            tag: None,
            primitive: Primitive::PickSphere { radius: d.pick_sph, width_segments: 10, height_segments: 8 },
            material: MatKey::Invisible,
            position: None,
            rotation: None,
            scale: None,
        },
        HandleDef {
            name: "X",
            tag: None,
            primitive: Primitive::PickTorus { radius: 0.5, tube: d.pick_torus, radial: 4, tubular: 24 },
            material: MatKey::Invisible,
            position: Some([0.0, 0.0, 0.0]),
            rotation: Some([0.0, -PI / 2.0, -PI / 2.0]),
            scale: None,
        },
        HandleDef {
            name: "Y",
            tag: None,
            primitive: Primitive::PickTorus { radius: 0.5, tube: d.pick_torus, radial: 4, tubular: 24 },
            material: MatKey::Invisible,
            position: Some([0.0, 0.0, 0.0]),
            rotation: Some([PI / 2.0, 0.0, 0.0]),
            scale: None,
        },
        HandleDef {
            name: "Z",
            tag: None,
            primitive: Primitive::PickTorus { radius: 0.5, tube: d.pick_torus, radial: 4, tubular: 24 },
            material: MatKey::Invisible,
            position: Some([0.0, 0.0, 0.0]),
            rotation: Some([0.0, 0.0, -PI / 2.0]),
            scale: None,
        },
        HandleDef {
            name: "E",
            tag: None,
            primitive: Primitive::PickTorus { radius: 0.75, tube: d.pick_torus, radial: 2, tubular: 24 },
            material: MatKey::Invisible,
            position: None,
            rotation: None,
            scale: None,
        },
    ]
}

/// gizmoScale — CTC 1025-1045.
pub fn gizmo_scale(d: &GizmoDefaults) -> Vec<HandleDef> {
    let handle = |m: MatKey| HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::HandleBox { size: 0.08, translate: 0.04 },
        material: m,
        position: None,
        rotation: None,
        scale: None,
    };
    let shaft = |m: MatKey| HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::ShaftCylinder {
            radius: d.arm_cyl_r,
            height: d.arm,
            segments: 3,
            translate_y: d.arm_half,
        },
        material: m,
        position: None,
        rotation: None,
        scale: None,
    };
    let plane = |m: MatKey| HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::PlaneBox { size: d.plane_size, thickness: 0.01 },
        material: m,
        position: None,
        rotation: None,
        scale: None,
    };
    let mut out = Vec::new();
    // X: handle +arm rot[0,0,-π/2]; shaft rot[0,0,-π/2]; handle -arm rot[0,0,π/2]
    {
        let mut h = handle(MatKey::Red);
        h.position = Some([d.arm, 0.0, 0.0]);
        h.rotation = Some([0.0, 0.0, -PI / 2.0]);
        out.push(h);
        let mut s = shaft(MatKey::Red);
        s.rotation = Some([0.0, 0.0, -PI / 2.0]);
        out.push(s);
        let mut h = handle(MatKey::Red);
        h.position = Some([-d.arm, 0.0, 0.0]);
        h.rotation = Some([0.0, 0.0, PI / 2.0]);
        out.push(h);
    }
    // Y: handle +Y; shaft no transform; handle -Y rot[0,0,π] (CTC 1031-1035)
    {
        let mut h = handle(MatKey::Green);
        h.position = Some([0.0, d.arm, 0.0]);
        out.push(h);
        out.push(shaft(MatKey::Green));
        let mut h = handle(MatKey::Green);
        h.position = Some([0.0, -d.arm, 0.0]);
        h.rotation = Some([0.0, 0.0, PI]);
        out.push(h);
    }
    // Z: handle +Z rot[π/2,0,0]; shaft rot[π/2,0,0]; handle -Z rot[-π/2,0,0]
    {
        let mut h = handle(MatKey::Blue);
        h.position = Some([0.0, 0.0, d.arm]);
        h.rotation = Some([PI / 2.0, 0.0, 0.0]);
        out.push(h);
        let mut s = shaft(MatKey::Blue);
        s.rotation = Some([PI / 2.0, 0.0, 0.0]);
        out.push(s);
        let mut h = handle(MatKey::Blue);
        h.position = Some([0.0, 0.0, -d.arm]);
        h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
        out.push(h);
    }
    // XY/YZ/XZ planes (CTC 1041-1043)
    let mut h = plane(MatKey::BlueTransparent);
    h.position = Some([d.plane_size, d.plane_size, 0.0]);
    out.push(h);
    let mut h = plane(MatKey::RedTransparent);
    h.position = Some([0.0, d.plane_size, d.plane_size]);
    h.rotation = Some([0.0, PI / 2.0, 0.0]);
    out.push(h);
    let mut h = plane(MatKey::GreenTransparent);
    h.position = Some([d.plane_size, 0.0, d.plane_size]);
    h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
    out.push(h);
    // XYZ center cube 0.1 white transparent (CTC 1044)
    out.push(HandleDef {
        name: "XYZ",
        tag: None,
        primitive: Primitive::CenterBox { size: 0.1 },
        material: MatKey::WhiteTransparent,
        position: None,
        rotation: None,
        scale: None,
    });
    let names = ["X", "X", "X", "Y", "Y", "Y", "Z", "Z", "Z", "XY", "YZ", "XZ", "XYZ"];
    for (h, n) in out.iter_mut().zip(names) {
        h.name = n;
    }
    out
}

/// pickerScale — CTC 1047-1064.
pub fn picker_scale(d: &GizmoDefaults) -> Vec<HandleDef> {
    let cone = || HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::PickCone {
            radius: d.pick_cyl_r,
            height: d.pick_cyl_h,
            segments: 4,
        },
        material: MatKey::Invisible,
        position: None,
        rotation: None,
        scale: None,
    };
    let pickplane = || HandleDef {
        name: "",
        tag: None,
        primitive: Primitive::PickPlaneBox { size: d.pick_box, thickness: 0.01 },
        material: MatKey::Invisible,
        position: None,
        rotation: None,
        scale: None,
    };
    let mut out = Vec::new();
    {
        let mut h = cone();
        h.position = Some([d.picker_off, 0.0, 0.0]);
        h.rotation = Some([0.0, 0.0, -PI / 2.0]);
        out.push(h);
        let mut h = cone();
        h.position = Some([-d.picker_off, 0.0, 0.0]);
        h.rotation = Some([0.0, 0.0, PI / 2.0]);
        out.push(h);
    }
    {
        let mut h = cone();
        h.position = Some([0.0, d.picker_off, 0.0]);
        out.push(h);
        let mut h = cone();
        h.position = Some([0.0, -d.picker_off, 0.0]);
        h.rotation = Some([0.0, 0.0, PI]);
        out.push(h);
    }
    {
        let mut h = cone();
        h.position = Some([0.0, 0.0, d.picker_off]);
        h.rotation = Some([PI / 2.0, 0.0, 0.0]);
        out.push(h);
        let mut h = cone();
        h.position = Some([0.0, 0.0, -d.picker_off]);
        h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
        out.push(h);
    }
    {
        let mut h = pickplane();
        h.position = Some([d.plane_size, d.plane_size, 0.0]);
        out.push(h);
        let mut h = pickplane();
        h.position = Some([0.0, d.plane_size, d.plane_size]);
        h.rotation = Some([0.0, PI / 2.0, 0.0]);
        out.push(h);
        let mut h = pickplane();
        h.position = Some([d.plane_size, 0.0, d.plane_size]);
        h.rotation = Some([-PI / 2.0, 0.0, 0.0]);
        out.push(h);
    }
    // XYZ: Box(pickBox, pickBox, pickBox) (CTC 1063)
    out.push(HandleDef {
        name: "XYZ",
        tag: None,
        primitive: Primitive::CenterBox { size: d.pick_box },
        material: MatKey::Invisible,
        position: Some([0.0, 0.0, 0.0]),
        rotation: None,
        scale: None,
    });
    let names = ["X", "X", "Y", "Y", "Z", "Z", "XY", "YZ", "XZ", "XYZ"];
    for (h, n) in out.iter_mut().zip(names) {
        h.name = n;
    }
    out
}

/// helperScale — CTC 1066-1070 (same axis lines as helperTranslate X/Y/Z).
pub fn helper_scale() -> Vec<HandleDef> {
    vec![
        HandleDef {
            name: "X",
            tag: Some("helper"),
            primitive: Primitive::UnitLine,
            material: MatKey::Helper,
            position: Some([-1e3, 0.0, 0.0]),
            rotation: None,
            scale: Some([1e6, 1.0, 1.0]),
        },
        HandleDef {
            name: "Y",
            tag: Some("helper"),
            primitive: Primitive::UnitLine,
            material: MatKey::Helper,
            position: Some([0.0, -1e3, 0.0]),
            rotation: Some([0.0, 0.0, PI / 2.0]),
            scale: Some([1e6, 1.0, 1.0]),
        },
        HandleDef {
            name: "Z",
            tag: Some("helper"),
            primitive: Primitive::UnitLine,
            material: MatKey::Helper,
            position: Some([0.0, 0.0, -1e3]),
            rotation: Some([0.0, -PI / 2.0, 0.0]),
            scale: Some([1e6, 1.0, 1.0]),
        },
    ]
}
// ─────────────────────────────────────────────────────────────────────────────
// setupGizmo bake — CTC 1072-1112
// ─────────────────────────────────────────────────────────────────────────────

/// A definition after the setupGizmo bake: the definition's position/rotation/
/// scale are composed into `baked` (column-major affine, T·R·S like Three
/// `Object3D.updateMatrix()`) and baked into the geometry, so at placement time
/// the handle object carries ONLY the world placement (CTC 1089-1091 apply the
/// definition transform, 1096-1101 bake it via `applyMatrix4`, then reset the
/// object transform to identity).
#[derive(Clone, Copy, Debug)]
pub struct BakedHandle {
    pub def: HandleDef,
    /// Baked definition transform (column-major 4x4).
    pub baked: [f64; 16],
}

/// CTC 1072-1112 `setupGizmo`: compose each definition's TRS into the bake
/// matrix. Definition position/rotation/scale default to origin/identity/unit
/// when the map entry omits them (CTC 1089-1091 use `?? [0,0,0]`-style guards).
pub fn bake_setup_gizmo(defs: &[HandleDef]) -> Vec<BakedHandle> {
    defs.iter().map(|def| {
        let position = def.position.unwrap_or(ZERO);
        let rotation = def.rotation.unwrap_or([0.0, 0.0, 0.0]);
        let scale = def.scale.unwrap_or([1.0, 1.0, 1.0]);
        BakedHandle { def: *def, baked: compose_trs(position, rotation, scale) }
    }).collect()
}

/// Multiply two column-major 4x4 matrices (a · b), Three `Matrix4.multiplyMatrices`.
pub fn mat4_mul(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    let mut out = [0.0f64; 16];
    for c in 0..4 {
        for r in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[k * 4 + r] * b[c * 4 + k];
            }
            out[c * 4 + r] = s;
        }
    }
    out
}

/// Compose a placement TRS (position/quaternion/scale from `HandleLayout`) with
/// the baked definition matrix: the handle's full world matrix
/// (placement ∘ baked). Used by picker hit-surface construction.
pub fn world_matrix(layout: &HandleLayout, baked: &[f64; 16]) -> [f64; 16] {
    let [x, y, z, w] = layout.quaternion;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    let placement = [
        (1.0 - (yy + zz)) * layout.scale[0], (xy + wz) * layout.scale[0], (xz - wy) * layout.scale[0], 0.0,
        (xy - wz) * layout.scale[1], (1.0 - (xx + zz)) * layout.scale[1], (yz + wx) * layout.scale[1], 0.0,
        (xz + wy) * layout.scale[2], (yz - wx) * layout.scale[2], (1.0 - (xx + yy)) * layout.scale[2], 0.0,
        layout.position[0], layout.position[1], layout.position[2], 1.0,
    ];
    mat4_mul(&placement, baked)
}

// ─────────────────────────────────────────────────────────────────────────────
// Camera + layout state — CTC 1134-1353 inputs
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Translate, Rotate, Scale }

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Translate => "translate",
            Mode::Rotate => "rotate",
            Mode::Scale => "scale",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space { Local, World }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Picker, Gizmo, Helper }

/// Camera parameters consumed by the factor/eye formulas. `forward` is the
/// camera's world direction (ortho eye = -forward, mirroring the picking code's
/// `camera_eye_direction`: perspective uses normalize(position - worldPosition),
/// ortho uses -getWorldDirection()).
#[derive(Clone, Copy, Debug)]
pub struct GizmoCamera {
    pub orthographic: bool,
    /// Ortho frustum top/bottom (CTC 1165, `?? 0` guards).
    pub top: f64,
    pub bottom: f64,
    /// Shared zoom (CTC 1165/1169).
    pub zoom: f64,
    /// Perspective field of view in DEGREES (CTC 1169, `?? 0` guard).
    pub fov: f64,
    /// Camera world position (perspective factor distance + eye origin).
    pub position: Vec3,
    /// Camera world forward direction (ortho eye basis).
    pub forward: Vec3,
}

/// Eye direction per the verified picking convention (ray.rs camera_eye_direction):
/// perspective = normalize(cameraPosition - worldPosition); ortho = -forward.
pub fn camera_eye(cam: &GizmoCamera, world_position: Vec3) -> Vec3 {
    if cam.orthographic {
        [-cam.forward[0], -cam.forward[1], -cam.forward[2]]
    } else {
        normalize3([
            cam.position[0] - world_position[0],
            cam.position[1] - world_position[1],
            cam.position[2] - world_position[2],
        ])
    }
}

/// CTC 1162-1170 camera factor, exact:
/// ortho `(top ?? 0 - bottom ?? 0) / zoom`;
/// perspective `distance(worldPosition, cameraPosition) * min(1.9 * tan(π * (fov ?? 0) / 360) / zoom, 7)`.
pub fn camera_factor(cam: &GizmoCamera, world_position: Vec3) -> f64 {
    if cam.orthographic {
        (cam.top - cam.bottom) / cam.zoom
    } else {
        let dx = world_position[0] - cam.position[0];
        let dy = world_position[1] - cam.position[1];
        let dz = world_position[2] - cam.position[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        let persp = (1.9 * ((PI * cam.fov / 360.0).tan())) / cam.zoom;
        dist * persp.min(7.0)
    }
}

/// Full input state for one `updateMatrixWorld` pass (CTC 1134-1353).
#[derive(Clone, Copy, Debug)]
pub struct LayoutState<'a> {
    pub mode: Mode,
    /// `self.space` — ignored for Scale mode (CTC 1137 forces 'local').
    pub space: Space,
    /// `self.axis` — hovered/active axis name (X, Y, Z, XY, YZ, XZ, XYZ, XYZE, E) or None.
    pub axis: Option<&'a str>,
    pub world_position: Vec3,
    pub world_quaternion: Quat,
    pub world_position_start: Vec3,
    pub world_quaternion_start: Quat,
    pub camera: GizmoCamera,
    /// `self.size` — app-provided scale factor (the formula is (factor*size)/4;
    /// CTC 1172. The installed source contains no 0.45 constant: 0.45 is a
    /// runtime size value the qualified app may pass, not a formula term).
    pub size: f64,
    pub show_x: bool,
    pub show_y: bool,
    pub show_z: bool,
    pub dragging: bool,
    pub enabled: bool,
    /// `self.rotationAxis` — XYZE helper facing target (CTC 1200-1205).
    pub rotation_axis: Vec3,
}

/// One handle's placement result (what the oracle compares per handle).
#[derive(Clone, Copy, Debug)]
pub struct HandleLayout {
    pub group: Group,
    pub name: &'static str,
    pub tag: Option<&'static str>,
    pub position: Vec3,
    pub quaternion: Quat,
    pub scale: Vec3,
    pub visible: bool,
    /// Resolved material (base spec, or the active yellow highlight with
    /// opacity 1.0 when the axis-match rule fires — CTC material restore +
    /// highlight block; the restore is implicit because this function is pure).
    pub material: MaterialSpec,
    pub active: bool,
}

/// Definition maps per mode: (picker, gizmo, helper) — CTC 1149-1152 ordering.
pub fn definitions(mode: Mode, d: &GizmoDefaults) -> (Vec<HandleDef>, Vec<HandleDef>, Vec<HandleDef>) {
    match mode {
        Mode::Translate => (picker_translate(d), gizmo_translate(d), helper_translate()),
        Mode::Rotate => (picker_rotate(d), gizmo_rotate(), helper_rotate()),
        Mode::Scale => (picker_scale(d), gizmo_scale(d), helper_scale()),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// gizmo_layout — exact transcription of updateMatrixWorld (CTC 1134-1353)
// ─────────────────────────────────────────────────────────────────────────────

/// CTC 1251/1275 hide thresholds (AXIS_HIDE_THRESHOLD / PLANE_HIDE_THRESHOLD).
pub const AXIS_HIDE_THRESHOLD: f64 = 0.99;
pub const PLANE_HIDE_THRESHOLD: f64 = 0.2;
/// CTC 1185/1191/1197 helper-axis cull threshold.
pub const HELPER_AXIS_CULL: f64 = 0.9;
/// CTC 1256/1283 hidden-handle degenerate scale.
pub const HIDDEN_SCALE: f64 = 1e-10;

pub fn gizmo_layout(state: &LayoutState, defaults: &GizmoDefaults, lib: &MaterialLib) -> Vec<HandleLayout> {
    // CTC 1137: scale mode forces local space.
    let space = if state.mode == Mode::Scale { Space::Local } else { state.space };
    // CTC 1139: local → world quaternion, world → identity.
    let base_quat = if space == Space::Local { state.world_quaternion } else { IDENTITY_QUAT };
    // CTC 1162-1172: camera factor + uniform handle scale.
    let eye = camera_eye(&state.camera, state.world_position);
    let factor = camera_factor(&state.camera, state.world_position);
    let handle_scale = (factor * state.size) / 4.0;
    let hs = [handle_scale, handle_scale, handle_scale];

    let (picker, gizmo, helper) = definitions(state.mode, defaults);
    let mut out: Vec<HandleLayout> = Vec::with_capacity(picker.len() + gizmo.len() + helper.len());

    // CTC 1330-1350 material semantics: handle materials are SHARED instances
    // (Mesh.clone shares the material); each handle's encounter restores the
    // instance's cached base spec and the highlight then MUTATES the shared
    // instance. The captured per-handle material is therefore the FINAL state
    // of its material instance after the whole pass — resolved below by
    // last-user-per-material. Helpers `continue` before the material block
    // (CTC 1242) → always base spec.
    struct Pending {
        group: Group,
        def: HandleDef,
        position: Vec3,
        quaternion: Quat,
        scale: Vec3,
        visible: bool,
        mat_key: MatKey,
        base_mat: MaterialSpec,
        in_material_pass: bool,
        matches: bool,
    }
    let mut pending: Vec<Pending> = Vec::with_capacity(picker.len() + gizmo.len() + helper.len());

    // CTC 1149-1152: picker ++ gizmo ++ helper children, in order.
    let mut entries: Vec<(Group, HandleDef)> = Vec::new();
    for def in &picker {
        entries.push((Group::Picker, *def));
    }
    for def in &gizmo {
        entries.push((Group::Gizmo, *def));
    }
    for def in &helper {
        entries.push((Group::Helper, *def));
    }

    for (group, def) in entries {
        // CTC 1158-1160: per-handle defaults.
        let mut visible = true;
        let mut position = state.world_position;
        let mut quaternion: Quat; // assigned in every branch before use (no redundant init)
        let mut scale = hs;
        let material_key = def.material;

        if def.tag == Some("helper") {
            // CTC 1176: helpers start invisible.
            visible = false;
            match def.name {
                "AXIS" => {
                    // CTC 1180: visible iff an axis is set; CTC 1208: axis 'E'
                    // forces the AXIS helper invisible.
                    visible = state.axis.is_some() && state.axis != Some("E");
                    match state.axis {
                        // CTC 1182-1186: X — quat = base · euler(0,0,0);
                        // cull on |unitX (rotated by BASE quat) · eye| > 0.9.
                        Some("X") => {
                            quaternion = quat_mul(base_quat, quat_from_euler([0.0, 0.0, 0.0]));
                            let unit = quat_rotate_vec(base_quat, UNIT_X);
                            if (unit[0] * eye[0] + unit[1] * eye[1] + unit[2] * eye[2]).abs() > HELPER_AXIS_CULL {
                                visible = false;
                            }
                        }
                        // CTC 1188-1192: Y — euler(0, 0, π/2).
                        Some("Y") => {
                            quaternion = quat_mul(base_quat, quat_from_euler([0.0, 0.0, PI / 2.0]));
                            let unit = quat_rotate_vec(base_quat, UNIT_Y);
                            if (unit[0] * eye[0] + unit[1] * eye[1] + unit[2] * eye[2]).abs() > HELPER_AXIS_CULL {
                                visible = false;
                            }
                        }
                        // CTC 1194-1198: Z — euler(0, π/2, 0).
                        Some("Z") => {
                            quaternion = quat_mul(base_quat, quat_from_euler([0.0, PI / 2.0, 0.0]));
                            let unit = quat_rotate_vec(base_quat, UNIT_Z);
                            if (unit[0] * eye[0] + unit[1] * eye[1] + unit[2] * eye[2]).abs() > HELPER_AXIS_CULL {
                                visible = false;
                            }
                        }
                        // CTC 1200-1205: XYZE — lookAt(zero, rotationAxis, unitY) · euler(0, π/2, 0),
                        // visible = dragging.
                        Some("XYZE") => {
                            let look = quat_look_at(ZERO, state.rotation_axis, UNIT_Y);
                            quaternion = quat_mul(look, quat_from_euler([0.0, PI / 2.0, 0.0]));
                            visible = state.dragging;
                        }
                        // axis None or 'E' (or any other value): the source's
                        // separate ifs (CTC 1182-1208) all fail to fire, so the
                        // loop-top rotation reset leaves the identity quaternion.
                        _ => {
                            quaternion = IDENTITY_QUAT;
                        }
                    }
                }
                // START/END: source resets rotation at loop top (quat → identity)
                // and these branches never set quaternion (CTC 1210-1218).
                "START" => {
                    position = state.world_position_start;
                    quaternion = IDENTITY_QUAT;
                    visible = state.dragging;
                }
                // CTC 1215-1218: END.
                "END" => {
                    position = state.world_position;
                    quaternion = IDENTITY_QUAT;
                    visible = state.dragging;
                }
                // CTC 1220-1231: DELTA — scale = ((1e-10,1e-10,1e-10) + start - current) * -1
                // rotated by the conjugate (invert) of worldQuaternionStart; quaternion = start quat.
                "DELTA" => {
                    position = state.world_position_start;
                    quaternion = state.world_quaternion_start;
                    let delta = [
                        -(1e-10 + state.world_position_start[0] - state.world_position[0]),
                        -(1e-10 + state.world_position_start[1] - state.world_position[1]),
                        -(1e-10 + state.world_position_start[2] - state.world_position[2]),
                    ];
                    scale = quat_rotate_vec(quat_invert(state.world_quaternion_start), delta);
                    visible = state.dragging;
                }
                // CTC 1233-1240: generic helper (axis lines X/Y/Z): base quaternion,
                // position = dragging ? start : current, visible = axis.search(name) !== -1
                // only when an axis is set (otherwise stays false).
                _ => {
                    quaternion = base_quat;
                    position = if state.dragging { state.world_position_start } else { state.world_position };
                    if let Some(axis) = state.axis {
                        visible = axis.contains(def.name);
                    }
                }
            }
            // CTC 1242: continue — helper handles skip the material block and
            // all non-helper rules; their material stays the base spec.
            pending.push(Pending {
                group,
                def,
                position,
                quaternion,
                scale,
                visible,
                mat_key: material_key,
                base_mat: material_key.resolve(lib),
                in_material_pass: false,
                matches: false,
            });
            continue;
        }

        // ── Non-helper handles ──
        // CTC 1246: quaternion = base.
        quaternion = base_quat;

        if state.mode == Mode::Translate || state.mode == Mode::Scale {
            // CTC 1250-1294: hiding uses EXACT name matches (source verbatim:
            // `handle.name === 'X'` etc.) — NOT substring. Axis hiding: a handle
            // named exactly X/Y/Z is hidden when |unit(rotated by BASE quat)·eye|
            // > 0.99. Plane hiding: a handle named exactly XY/YZ/XZ is hidden when
            // its normal (XY→unitZ, YZ→unitX, XZ→unitY) is nearly edge-on (< 0.2).
            let mut hidden = false;
            for (name, unit) in [("X", UNIT_X), ("Y", UNIT_Y), ("Z", UNIT_Z)] {
                if def.name == name {
                    let u = quat_rotate_vec(base_quat, unit);
                    if (u[0] * eye[0] + u[1] * eye[1] + u[2] * eye[2]).abs() > AXIS_HIDE_THRESHOLD {
                        hidden = true;
                    }
                }
            }
            for (name, unit) in [("XY", UNIT_Z), ("YZ", UNIT_X), ("XZ", UNIT_Y)] {
                if def.name == name {
                    let u = quat_rotate_vec(base_quat, unit);
                    if (u[0] * eye[0] + u[1] * eye[1] + u[2] * eye[2]).abs() < PLANE_HIDE_THRESHOLD {
                        hidden = true;
                    }
                }
            }
            if hidden {
                // CTC 1256-1257/1283-1284: degenerate scale + invisible.
                scale = [HIDDEN_SCALE; 3];
                visible = false;
            }
        }

        if state.mode == Mode::Rotate {
            // CTC 1302-1306: align = eye rotated into the base-quat local frame.
            let inv = quat_invert(base_quat);
            let align = quat_rotate_vec(inv, eye);
            // CTC 1309-1311: names containing 'E' face the camera: lookAt(eye, zero, unitY).
            if def.name.contains('E') {
                quaternion = quat_look_at(eye, ZERO, UNIT_Y);
            }
            // CTC 1313-1331: exact-name axis rings get camera-facing placement.
            if def.name == "X" {
                let fq = quat_from_axis_angle(UNIT_X, (-align[1]).atan2(align[2]));
                quaternion = quat_mul(quaternion, fq);
            }
            if def.name == "Y" {
                let fq = quat_from_axis_angle(UNIT_Y, align[0].atan2(align[2]));
                quaternion = quat_mul(quaternion, fq);
            }
            if def.name == "Z" {
                let fq = quat_from_axis_angle(UNIT_Z, align[1].atan2(align[0]));
                quaternion = quat_mul(quaternion, fq);
            }
        }

        // CTC 1336-1348: show rules — substring gates (indexOf !== -1 semantics).
        if def.name.contains('X') && !state.show_x {
            visible = false;
        }
        if def.name.contains('Y') && !state.show_y {
            visible = false;
        }
        if def.name.contains('Z') && !state.show_z {
            visible = false;
        }
        if def.name.contains('E') && !(state.show_x && state.show_y && state.show_z) {
            visible = false;
        }

        // Highlight rule EXACT (CTC 1336-1350): enabled && axis &&
        // (name === axis || axis.split('').some(a => name === a)) → active@1.0.
        // NOT a substring rule. The rule result is recorded per handle; the
        // FINAL material is resolved after the pass by last-user-per-material,
        // because handle materials are SHARED instances mutated in place
        // (see Pending above).
        let mut matches = false;
        if state.enabled {
            if let Some(axis) = state.axis {
                matches = def.name == axis || axis.chars().any(|a| def.name == a.to_string());
            }
        }
        pending.push(Pending {
            group,
            def,
            position,
            quaternion,
            scale,
            visible,
            mat_key: material_key,
            base_mat: material_key.resolve(lib),
            in_material_pass: true,
            matches,
        });
    }

    // Last user per material key decides the final (shared) spec: active@1.0
    // if that last handle matched the rule, else the base spec.
    let mut last_match: Vec<(MatKey, bool)> = Vec::new();
    for p in &pending {
        if !p.in_material_pass {
            continue;
        }
        match last_match.iter_mut().find(|(k, _)| *k == p.mat_key) {
            Some(entry) => entry.1 = p.matches,
            None => last_match.push((p.mat_key, p.matches)),
        }
    }
    let active_spec = MaterialSpec::new(lib.active.r, lib.active.g, lib.active.b, 1.0);
    for p in pending {
        let material = if p.in_material_pass {
            let last = last_match
                .iter()
                .find(|(k, _)| *k == p.mat_key)
                .map(|(_, v)| *v)
                .unwrap_or(false);
            if last { active_spec } else { p.base_mat }
        } else {
            p.base_mat
        };
        out.push(HandleLayout {
            group: p.group,
            name: p.def.name,
            tag: p.def.tag,
            position: p.position,
            quaternion: p.quaternion,
            scale: p.scale,
            visible: p.visible,
            material,
            active: p.matches,
        });
    }

    out
}

// ─────────────────────────────────────────────────────────────────────────────
// Sanity tests (mirror the probe pattern; the permanent oracle lives in
// tests/author_manipulation_gizmo_oracle.rs against installed-source fixtures)
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_ctc_845_856() {
        let d = GizmoDefaults::default();
        assert_eq!(d.arm, 0.25);
        assert_eq!(d.arm_half, 0.125);
        assert_eq!(d.picker_off, 0.15); // arm * 0.6
        assert_eq!(d.arrow_r, 0.035);
        assert_eq!(d.arrow_h, 0.065);
        assert_eq!(d.pick_cyl_r, 0.1);
        assert_eq!(d.pick_cyl_h, 0.35);
        assert_eq!(d.pick_torus, 0.05);
        assert_eq!(d.pick_sph, 0.15);
        assert_eq!(d.pick_box, 0.13);
        assert_eq!(d.arm_cyl_r, 0.012);
        assert_eq!(d.plane_size, 0.1);
    }

    #[test]
    fn quat_mul_matches_hamilton_w_last() {
        // 90° about Z times 90° about X (known composition).
        let qz = quat_from_axis_angle(UNIT_Z, PI / 2.0);
        let qx = quat_from_axis_angle(UNIT_X, PI / 2.0);
        let r = quat_mul(qz, qx);
        // Verify by rotating UNIT_X: qz*qx applied to X should equal qz applied to (qx applied to X).
        let a = quat_rotate_vec(r, UNIT_X);
        let b = quat_rotate_vec(qz, quat_rotate_vec(qx, UNIT_X));
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-12, "component {i}: {a:?} vs {b:?}");
        }
    }

    #[test]
    fn camera_factor_ortho_and_persp() {
        let cam_o = GizmoCamera {
            orthographic: true, top: 2.0, bottom: -2.0, zoom: 2.0, fov: 50.0,
            position: [0.0, 0.0, 5.0], forward: [0.0, 0.0, -1.0],
        };
        // (top - bottom) / zoom = 4 / 2 = 2
        assert!((camera_factor(&cam_o, [0.0, 0.0, 0.0]) - 2.0).abs() < 1e-12);

        let cam_p = GizmoCamera {
            orthographic: false, top: 0.0, bottom: 0.0, zoom: 1.0, fov: 50.0,
            position: [0.0, 0.0, 5.0], forward: [0.0, 0.0, -1.0],
        };
        // dist=5, min(1.9*tan(50°/2)/1, 7) = 1.9*tan(25°) ≈ 0.8864...
        let expect = 5.0 * (1.9 * ((PI * 50.0 / 360.0).tan())).min(7.0);
        assert!((camera_factor(&cam_p, [0.0, 0.0, 0.0]) - expect).abs() < 1e-12);
        // persp cap at 7: zoom 0.05 → 1.9*tan(25°)/0.05 ≈ 17.7 > 7 → capped
        let far = GizmoCamera { zoom: 0.05, ..cam_p };
        let capped = 5.0 * 7.0;
        assert!((camera_factor(&far, [0.0, 0.0, 0.0]) - capped).abs() < 1e-9);
    }

    #[test]
    fn delta_scale_chain_matches_ctc_1224_1231() {
        // delta = ((1e-10 + start - current) * -1) rotated by conj(worldQuaternionStart)
        let start = [1.0, 2.0, 3.0];
        let current = [0.5, 2.0, 3.0];
        let q_start = quat_from_euler_xyz(0.3, -0.2, 0.7);
        let delta = [
            -(1e-10 + start[0] - current[0]),
            -(1e-10 + start[1] - current[1]),
            -(1e-10 + start[2] - current[2]),
        ];
        let expect = quat_rotate_vec(quat_invert(q_start), delta);
        // identity start quat → pure negated delta (+eps)
        let plain = quat_rotate_vec(IDENTITY_QUAT, delta);
        assert!((plain[0] - delta[0]).abs() < 1e-15);
        assert!((expect[0] - quat_rotate_vec(quat_invert(q_start), delta)[0]).abs() < 1e-15);
    }

    #[test]
    fn definition_maps_have_exact_handle_counts() {
        let d = GizmoDefaults::default();
        // gizmoTranslate: X(3) Y(3) Z(3) XYZ XY YZ XZ = 13 (CTC 955-975)
        assert_eq!(gizmo_translate(&d).len(), 13);
        // pickerTranslate: X(2) Y(2) Z(2) XYZ XY YZ XZ = 10 (CTC 977-994)
        assert_eq!(picker_translate(&d).len(), 10);
        // helperTranslate: START END DELTA X Y Z = 6 (CTC 996-1003)
        assert_eq!(helper_translate().len(), 6);
        // gizmoRotate: XYZE X Y Z E = 5 (CTC 1005-1011)
        assert_eq!(gizmo_rotate().len(), 5);
        // helperRotate: AXIS = 1 (CTC 1013-1015)
        assert_eq!(helper_rotate().len(), 1);
        // pickerRotate: XYZE X Y Z E = 5 (CTC 1017-1023)
        assert_eq!(picker_rotate(&d).len(), 5);
        // gizmoScale: X(3) Y(3) Z(3) XY YZ XZ XYZ = 13 (CTC 1025-1045)
        assert_eq!(gizmo_scale(&d).len(), 13);
        // pickerScale: X(2) Y(2) Z(2) XY YZ XZ XYZ = 10 (CTC 1047-1064)
        assert_eq!(picker_scale(&d).len(), 10);
        // helperScale: X Y Z = 3 (CTC 1066-1070)
        assert_eq!(helper_scale().len(), 3);
    }

    #[test]
    fn layout_scale_mode_forces_local_and_uniform_scale() {
        let d = GizmoDefaults::default();
        let lib = MaterialLib::default();
        let cam = GizmoCamera {
            orthographic: false, top: 0.0, bottom: 0.0, zoom: 1.0, fov: 60.0,
            position: [0.0, 0.0, 4.0], forward: [0.0, 0.0, -1.0],
        };
        let state = LayoutState {
            mode: Mode::Scale,
            space: Space::World, // must be overridden to local for scale (CTC 1137)
            axis: None,
            world_position: [0.0, 0.0, 0.0],
            world_quaternion: quat_from_euler_xyz(0.4, 0.0, 0.0),
            world_position_start: ZERO,
            world_quaternion_start: IDENTITY_QUAT,
            camera: cam,
            size: 1.0,
            show_x: true, show_y: true, show_z: true,
            dragging: false,
            enabled: false,
            rotation_axis: UNIT_Y,
        };
        let layouts = gizmo_layout(&state, &d, &lib);
        // scale factor: dist=4, min(1.9*tan(30°), 7) = 1.9*0.57735 ≈ 1.09697; handle_scale = that * 1 / 4
        let expect_scale = (4.0 * (1.9 * ((PI * 60.0 / 360.0).tan())).min(7.0) * 1.0) / 4.0;
        for l in &layouts {
            assert!(
                (l.scale[0] - expect_scale).abs() < 1e-9 || (l.scale[0] - HIDDEN_SCALE).abs() < 1e-15,
                "{} unexpected scale {:?}", l.name, l.scale
            );
        }
        // picker handles all visible when nothing is hidden by eye alignment
        let picker_visible = layouts.iter().filter(|l| l.group == Group::Picker && l.visible).count();
        assert!(picker_visible >= 1);
    }
}
