//! Renderer-independent orientation-gizmo geometry and orbit transition.
//! Actual DOM metrics, ray intersections, camera observations, sprite labels,
//! GPU drawing, and applying returned transforms belong to the GUI adapter.
use super::{add, cross, dot, length, scale, sub, Vec3};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub type Quat = [f64; 4];

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct HelperRect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// The renderer viewport is local to the canvas, not the page.
pub fn view_helper_viewport(
    hitbox: HelperRect,
    canvas: HelperRect,
    dim: f64,
    webgpu: bool,
) -> [f64; 2] {
    [
        hitbox.left - canvas.left + hitbox.width - dim,
        if webgpu { hitbox.height - dim } else { 0.0 },
    ]
}

/// Convert a pointer to NDC. The DOM right/bottom and layout offset sizes
/// are independent observations (fractional CSS pixels may differ).
pub fn view_helper_pointer_ndc(
    rect_edges: [f64; 4],
    offset_size: [f64; 2],
    dim: f64,
    pointer: [f64; 2],
) -> [f64; 2] {
    let [left, top, right, bottom] = rect_edges;
    let offset_x = left + (offset_size[0] - dim);
    let offset_y = top + (offset_size[1] - dim);
    [
        ((pointer[0] - offset_x) / (right - offset_x)) * 2.0 - 1.0,
        -((pointer[1] - offset_y) / (bottom - offset_y)) * 2.0 + 1.0,
    ]
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum HelperAxis {
    #[serde(rename = "posX")]
    PosX,
    #[serde(rename = "posY")]
    PosY,
    #[serde(rename = "posZ")]
    PosZ,
    #[serde(rename = "negX")]
    NegX,
    #[serde(rename = "negY")]
    NegY,
    #[serde(rename = "negZ")]
    NegZ,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct HelperOrbit {
    pub radius: f64,
    pub target_position: Vec3,
    pub target_quaternion: Quat,
    pub q1: Quat,
    pub q2: Quat,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct HelperFrame {
    pub position: Vec3,
    pub quaternion: Quat,
}

fn axis_target(axis: HelperAxis) -> (Vec3, Quat) {
    let positive = (PI * 0.5) * 0.5;
    let negative = (-PI * 0.5) * 0.5;
    match axis {
        HelperAxis::PosX => ([1., 0., 0.], [0., positive.sin(), 0., positive.cos()]),
        HelperAxis::PosY => ([0., 1., 0.], [negative.sin(), 0., 0., negative.cos()]),
        HelperAxis::PosZ => ([0., 0., 1.], [0., 0., 0., 1.]),
        HelperAxis::NegX => ([-1., 0., 0.], [0., negative.sin(), 0., negative.cos()]),
        HelperAxis::NegY => ([0., -1., 0.], [positive.sin(), 0., 0., positive.cos()]),
        HelperAxis::NegZ => ([0., 0., -1.], [0., (PI * 0.5).sin(), 0., (PI * 0.5).cos()]),
    }
}

fn normalize_vec(v: Vec3) -> Vec3 {
    let len = length(v);
    // JS Vector3.normalize uses length || 1, including NaN.
    scale(v, 1.0 / if len == 0.0 || len.is_nan() { 1.0 } else { len })
}

fn quat_dot(a: Quat, b: Quat) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

fn normalize_quat(q: Quat) -> Quat {
    let len = quat_dot(q, q).sqrt();
    if len == 0.0 {
        [0., 0., 0., 1.]
    } else {
        q.map(|v| v * (1.0 / len))
    }
}

fn object_look_at(origin: Vec3, target: Vec3) -> Quat {
    // A standalone Object3D (not a Camera) faces +Z. At the pole the
    // original Three r187 lookAt nudges Z by 0.0001 before normalization.
    let up = [0., 1., 0.];
    let mut z = sub(target, origin);
    if dot(z, z) == 0.0 {
        z[2] = 1.0;
    }
    z = normalize_vec(z);
    let mut x = cross(up, z);
    if dot(x, x) == 0.0 {
        z[2] += 0.0001;
        z = normalize_vec(z);
        x = cross(up, z);
    }
    x = normalize_vec(x);
    let y = cross(z, x);
    matrix_quaternion(x, y, z)
}

fn matrix_quaternion(x: Vec3, y: Vec3, z: Vec3) -> Quat {
    let [m11, m21, m31] = x;
    let [m12, m22, m32] = y;
    let [m13, m23, m33] = z;
    let trace = m11 + m22 + m33;
    if trace > 0.0 {
        let s = 0.5 / (trace + 1.0).sqrt();
        [(m32 - m23) * s, (m13 - m31) * s, (m21 - m12) * s, 0.25 / s]
    } else if m11 > m22 && m11 > m33 {
        let s = 2.0 * (1.0 + m11 - m22 - m33).sqrt();
        [0.25 * s, (m12 + m21) / s, (m13 + m31) / s, (m32 - m23) / s]
    } else if m22 > m33 {
        let s = 2.0 * (1.0 + m22 - m11 - m33).sqrt();
        [(m12 + m21) / s, 0.25 * s, (m23 + m32) / s, (m13 - m31) / s]
    } else {
        let s = 2.0 * (1.0 + m33 - m11 - m22).sqrt();
        [(m13 + m31) / s, (m23 + m32) / s, 0.25 * s, (m21 - m12) / s]
    }
}

fn angle_to(a: Quat, b: Quat) -> f64 {
    2.0 * quat_dot(a, b).clamp(-1.0, 1.0).abs().acos()
}

fn rotate_towards(a: Quat, mut b: Quat, step: f64) -> Quat {
    let angle = angle_to(a, b);
    if angle == 0.0 {
        return a;
    }
    let ratio = step / angle;
    let mut t = if ratio.is_nan() {
        ratio
    } else {
        ratio.min(1.0)
    };
    let mut dot = quat_dot(a, b);
    if dot < 0.0 {
        b = b.map(|v| -v);
        dot = -dot;
    }
    let mut s = 1.0 - t;
    if dot < 0.9995 {
        let theta = dot.acos();
        let sin = theta.sin();
        s = (s * theta).sin() / sin;
        t = (t * theta).sin() / sin;
        std::array::from_fn(|i| a[i] * s + b[i] * t)
    } else {
        normalize_quat(std::array::from_fn(|i| a[i] * s + b[i] * t))
    }
}

fn rotate_forward(q: Quat) -> Vec3 {
    let [qx, qy, qz, qw] = q;
    // Match Three's general Vector3.applyQuaternion expression order,
    // including signed zero and nonfinite behavior, with v=(0,0,1).
    let [vx, vy, vz] = [0., 0., 1.];
    let tx = 2.0 * (qy * vz - qz * vy);
    let ty = 2.0 * (qz * vx - qx * vz);
    let tz = 2.0 * (qx * vy - qy * vx);
    [
        vx + qw * tx + qy * tz - qz * ty,
        vy + qw * ty + qz * tx - qx * tz,
        vz + qw * tz + qx * ty - qy * tx,
    ]
}

impl Default for HelperOrbit {
    fn default() -> Self {
        let identity = [0.0, 0.0, 0.0, 1.0];
        Self {
            radius: 0.0,
            target_position: [0.0; 3],
            target_quaternion: identity,
            q1: identity,
            q2: identity,
            active: false,
        }
    }
}

impl HelperOrbit {
    /// A valid axis is determined by the actual ray intersection in the GUI.
    pub fn prepare(axis: HelperAxis, camera_position: Vec3, center: Vec3) -> Self {
        let (direction, target_quaternion) = axis_target(axis);
        let radius = length(sub(camera_position, center));
        let target_position = add(scale(direction, radius), center);
        Self {
            radius,
            target_position,
            target_quaternion,
            q1: object_look_at(center, camera_position),
            q2: object_look_at(center, target_position),
            active: true,
        }
    }

    /// The helper's position orbit and rendered camera orientation use two
    /// independently evolving quaternions, as in the original implementation.
    /// Completion is based only on the orbit, not the camera's roll/orientation.
    /// The caller observes the current camera quaternion and focus every frame.
    pub fn advance(&mut self, camera_quaternion: Quat, center: Vec3, delta: f64) -> HelperFrame {
        let step = delta * (2.0 * PI);
        self.q1 = rotate_towards(self.q1, self.q2, step);
        let position = add(scale(rotate_forward(self.q1), self.radius), center);
        let quaternion = rotate_towards(camera_quaternion, self.target_quaternion, step);
        if angle_to(self.q1, self.q2) == 0.0 {
            self.active = false;
        }
        HelperFrame {
            position,
            quaternion,
        }
    }
}
