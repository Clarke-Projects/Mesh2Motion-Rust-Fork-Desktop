//! Minimal column-major 4x4 matrix helpers for the native camera.
//!
//! These are pure functions: they are exercised in unit tests without a device,
//! and are intentionally small rather than pulling a math crate into the app.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4 {
    columns: [f32; 16],
}

fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(vector: [f32; 3]) -> Option<[f32; 3]> {
    let length = dot(vector, vector).sqrt();
    if !length.is_finite() || length <= f32::EPSILON {
        return None;
    }
    Some([vector[0] / length, vector[1] / length, vector[2] / length])
}

impl Mat4 {
    pub fn identity() -> Self {
        let mut columns = [0.0; 16];
        columns[0] = 1.0;
        columns[5] = 1.0;
        columns[10] = 1.0;
        columns[15] = 1.0;
        Self { columns }
    }

    /// `self * other`, both column-major as consumed by WGSL uniforms.
    pub fn multiply(self, other: Self) -> Self {
        let mut columns = [0.0; 16];
        for col in 0..4 {
            for row in 0..4 {
                let mut value = 0.0;
                for k in 0..4 {
                    value += self.columns[k * 4 + row] * other.columns[col * 4 + k];
                }
                columns[col * 4 + row] = value;
            }
        }
        Self { columns }
    }

    /// Right-handed look-at matrix; `None` for degenerate eye/target/up.
    pub fn look_at(eye: [f32; 3], center: [f32; 3], up: [f32; 3]) -> Option<Self> {
        let z = normalize(subtract(eye, center))?;
        let x = normalize(cross(up, z))?;
        let y = cross(z, x);
        let mut columns = [0.0; 16];
        columns[0] = x[0];
        columns[1] = y[0];
        columns[2] = z[0];
        columns[4] = x[1];
        columns[5] = y[1];
        columns[6] = z[1];
        columns[8] = x[2];
        columns[9] = y[2];
        columns[10] = z[2];
        columns[12] = -dot(x, eye);
        columns[13] = -dot(y, eye);
        columns[14] = -dot(z, eye);
        columns[15] = 1.0;
        Some(Self { columns })
    }

    /// Right-handed perspective matrix with a finite, positive depth range.
    pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Option<Self> {
        if !fov_y.is_finite() || !aspect.is_finite() || !near.is_finite() || !far.is_finite() {
            return None;
        }
        if fov_y <= 0.0
            || fov_y >= std::f32::consts::PI
            || aspect <= 0.0
            || near <= 0.0
            || far <= near
        {
            return None;
        }
        let f = 1.0 / (fov_y * 0.5).tan();
        let mut columns = [0.0; 16];
        columns[0] = f / aspect;
        columns[5] = f;
        columns[10] = (far + near) / (near - far);
        columns[11] = -1.0;
        columns[14] = (2.0 * far * near) / (near - far);
        Some(Self { columns })
    }

    /// Right-handed orthographic projection with WebGPU's zero-to-one depth range.
    pub fn orthographic(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Option<Self> {
        if [left, right, bottom, top, near, far]
            .iter()
            .any(|value| !value.is_finite())
            || right <= left
            || top <= bottom
            || near < 0.0
            || far <= near
        {
            return None;
        }
        let mut columns = [0.0; 16];
        columns[0] = 2.0 / (right - left);
        columns[5] = 2.0 / (top - bottom);
        columns[10] = 1.0 / (near - far);
        columns[12] = -(right + left) / (right - left);
        columns[13] = -(top + bottom) / (top - bottom);
        columns[14] = near / (near - far);
        columns[15] = 1.0;
        Some(Self { columns })
    }

    /// Transform an affine point using this column-major matrix.
    pub fn transform_point(self, point: [f32; 3]) -> [f32; 3] {
        let m = self.columns;
        [
            m[0] * point[0] + m[4] * point[1] + m[8] * point[2] + m[12],
            m[1] * point[0] + m[5] * point[1] + m[9] * point[2] + m[13],
            m[2] * point[0] + m[6] * point[1] + m[10] * point[2] + m[14],
        ]
    }

    /// Compose translation * rotation * scale (glTF local-node transform).
    pub fn from_trs(translation: [f32; 3], rotation: [f32; 4], scale: [f32; 3]) -> Self {
        let [x, y, z, w] = rotation;
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let (xy, xz, yz) = (x * y, x * z, y * z);
        let (wx, wy, wz) = (w * x, w * y, w * z);
        let mut columns = [0.0; 16];
        columns[0] = (1.0 - 2.0 * (yy + zz)) * scale[0];
        columns[1] = (2.0 * (xy + wz)) * scale[0];
        columns[2] = (2.0 * (xz - wy)) * scale[0];
        columns[4] = (2.0 * (xy - wz)) * scale[1];
        columns[5] = (1.0 - 2.0 * (xx + zz)) * scale[1];
        columns[6] = (2.0 * (yz + wx)) * scale[1];
        columns[8] = (2.0 * (xz + wy)) * scale[2];
        columns[9] = (2.0 * (yz - wx)) * scale[2];
        columns[10] = (1.0 - 2.0 * (xx + yy)) * scale[2];
        columns[12] = translation[0];
        columns[13] = translation[1];
        columns[14] = translation[2];
        columns[15] = 1.0;
        Self { columns }
    }

    pub fn from_array(columns: [f32; 16]) -> Self {
        Self { columns }
    }

    pub fn to_array(self) -> [f32; 16] {
        self.columns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_multiplication_is_neutral() {
        let view = Mat4::look_at([0.0, 1.0, 3.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!(Mat4::identity().multiply(view), view);
        assert_eq!(view.multiply(Mat4::identity()), view);
    }

    #[test]
    fn look_at_translates_the_eye_to_the_origin() {
        let view = Mat4::look_at([0.0, 0.0, 2.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
        let columns = view.to_array();
        assert!(
            (columns[14] + 2.0).abs() < 1e-6,
            "z translation {columns:?}"
        );
        assert!((columns[0] - 1.0).abs() < 1e-6);
        assert!((columns[5] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn perspective_has_expected_core_terms() {
        let projection = Mat4::perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 100.0).unwrap();
        let columns = projection.to_array();
        assert!((columns[0] - 1.0).abs() < 1e-6);
        assert!((columns[5] - 1.0).abs() < 1e-6);
        assert!((columns[11] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn degenerate_camera_inputs_are_rejected() {
        assert!(Mat4::look_at([0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]).is_none());
        assert!(Mat4::perspective(0.0, 1.0, 0.1, 100.0).is_none());
        assert!(Mat4::perspective(1.0, 0.0, 0.1, 100.0).is_none());
        assert!(Mat4::perspective(1.0, 1.0, 1.0, 1.0).is_none());
    }

    #[test]
    fn orthographic_projection_maps_near_and_far_to_webgpu_depth() {
        let projection = Mat4::orthographic(-2.0, 2.0, -2.0, 2.0, 1.0, 5.0).unwrap();
        assert!((projection.transform_point([0.0, 0.0, -1.0])[2]).abs() < 1e-6);
        assert!((projection.transform_point([0.0, 0.0, -5.0])[2] - 1.0).abs() < 1e-6);
        assert!(Mat4::orthographic(1.0, 1.0, -1.0, 1.0, 0.1, 10.0).is_none());
        assert!(Mat4::orthographic(-1.0, 1.0, -1.0, 1.0, 10.0, 0.1).is_none());
    }
}
