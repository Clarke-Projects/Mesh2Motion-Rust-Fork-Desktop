//! Exact port of the installed `CustomTransformControls.ts` @ rev 137b697 DRAG-PLANE
//! ray-cast front-end (NATIVE-AUTHOR-DIRECT-MANIPULATION step 2, HAL seq 3381/5723).
//!
//! Pipeline: pointer NDC -> camera ray (`Raycaster.setFromCamera`) -> drag-plane
//! intersection -> world-space `pointStart`/`pointEnd` offsets that feed the TRS
//! delta math in `trs.rs`. This REPLACES the old screen-space px-follow
//! `compute_delta`; every numeric routine below is a faithful port of the ACTUAL
//! Three r187 method (runtime-dumped from the very build the oracle fixture used,
//! REVISION 187) or the installed CTC source — no screen-px/atan2/floor substitutes
//! (HAL 3381).
//!
//! Provenance:
//!   - `Raycaster.setFromCamera` (perspective + orthographic), `Vector3.unproject`,
//!     `Vector3.applyMatrix4`, `Vector3.setFromMatrixPosition`, `Vector3.transformDirection`,
//!     `Matrix4.invert` (gl-matrix form), `Matrix4.lookAt`, `Quaternion.setFromRotationMatrix`
//!     — Three r187 `three.module.js`.
//!   - Plane orientation — `CustomTransformControlsPlane.updateMatrixWorld` (CTC 1378-1443).
//!   - The drag plane is `PlaneGeometry(100000, 100000, 2, 2)` (CTC 1369) => an effectively
//!     infinite plane, so analytic ray-plane intersection is faithful for drag purposes.
//!
//! Matrices are column-major `[f64; 16]` in `THREE.Matrix4.elements` layout (same as
//! `picking::Mat4x4`). `Quat = [x, y, z, w]` (w LAST), matching Three.

use super::picking::{apply_matrix4, Mat4x4};
use super::trs::{normalize, GizmoAxis, GizmoMode, Quat, Space, Vec3};
use m2m_retarget_map::retarget_math::{cross, dot, from_quat, len, sub};

/// `Matrix4.invert()` — exact gl-matrix cofactor port (Three r187). Returns all-zero
/// when the determinant is exactly 0 (matches the source's `set(0, ...)`).
pub fn mat4_invert(m: Mat4x4) -> Mat4x4 {
    let (n11, n21, n31, n41) = (m[0], m[1], m[2], m[3]);
    let (n12, n22, n32, n42) = (m[4], m[5], m[6], m[7]);
    let (n13, n23, n33, n43) = (m[8], m[9], m[10], m[11]);
    let (n14, n24, n34, n44) = (m[12], m[13], m[14], m[15]);
    let t1 = n11 * n22 - n21 * n12;
    let t2 = n11 * n32 - n31 * n12;
    let t3 = n11 * n42 - n41 * n12;
    let t4 = n21 * n32 - n31 * n22;
    let t5 = n21 * n42 - n41 * n22;
    let t6 = n31 * n42 - n41 * n32;
    let t7 = n13 * n24 - n23 * n14;
    let t8 = n13 * n34 - n33 * n14;
    let t9 = n13 * n44 - n43 * n14;
    let t10 = n23 * n34 - n33 * n24;
    let t11 = n23 * n44 - n43 * n24;
    let t12 = n33 * n44 - n43 * n34;
    let det = t1 * t12 - t2 * t11 + t3 * t10 + t4 * t9 - t5 * t8 + t6 * t7;
    if det == 0.0 {
        return [0.0; 16];
    }
    let d = 1.0 / det;
    [
        (n22 * t12 - n32 * t11 + n42 * t10) * d,
        (n31 * t11 - n21 * t12 - n41 * t10) * d,
        (n24 * t6 - n34 * t5 + n44 * t4) * d,
        (n33 * t5 - n23 * t6 - n43 * t4) * d,
        (n32 * t9 - n12 * t12 - n42 * t8) * d,
        (n11 * t12 - n31 * t9 + n41 * t8) * d,
        (n34 * t3 - n14 * t6 - n44 * t2) * d,
        (n13 * t6 - n33 * t3 + n43 * t2) * d,
        (n12 * t11 - n22 * t9 + n42 * t7) * d,
        (n21 * t9 - n11 * t11 - n41 * t7) * d,
        (n14 * t5 - n24 * t3 + n44 * t1) * d,
        (n23 * t3 - n13 * t5 - n43 * t1) * d,
        (n22 * t8 - n12 * t10 - n32 * t7) * d,
        (n11 * t10 - n21 * t8 + n31 * t7) * d,
        (n24 * t2 - n14 * t4 - n34 * t1) * d,
        (n13 * t4 - n23 * t2 + n33 * t1) * d,
    ]
}

/// `Vector3.setFromMatrixPosition(m)` — the translation column.
#[inline]
pub fn set_from_matrix_position(m: Mat4x4) -> Vec3 {
    [m[12], m[13], m[14]]
}

/// `Vector3.transformDirection(m)` — upper 3x3 (direction, no translation) then normalize.
#[inline]
pub fn transform_direction(m: Mat4x4, v: Vec3) -> Vec3 {
    let (x, y, z) = (v[0], v[1], v[2]);
    normalize([
        m[0] * x + m[4] * y + m[8] * z,
        m[1] * x + m[5] * y + m[9] * z,
        m[2] * x + m[6] * y + m[10] * z,
    ])
}

/// `Vector3.unproject(camera)` = `applyMatrix4(projectionMatrixInverse)` then
/// `applyMatrix4(matrixWorld)`. Each `applyMatrix4` carries the perspective divide
/// (`picking::apply_matrix4`), reproducing IEEE Infinity/NaN exactly (no guard).
#[inline]
pub fn unproject(v: Vec3, projection_inverse: &Mat4x4, matrix_world: Mat4x4) -> Vec3 {
    let a = apply_matrix4(*projection_inverse, v);
    apply_matrix4(matrix_world, a)
}

/// Camera geometry the ray needs (subset of the accepted native frame camera).
/// `projection_inverse` is `mat4_invert(projection_matrix)`; Three keeps
/// `projectionMatrixInverse` updated and the fixture supplies `projectionMatrix`.
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub perspective: bool,
    pub matrix_world: Mat4x4,
    pub projection_matrix: Mat4x4,
}

impl Camera {
    pub fn projection_inverse(&self) -> Mat4x4 {
        mat4_invert(self.projection_matrix)
    }
}

/// `Raycaster.setFromCamera(coords, camera)` -> (origin, direction).
///
/// Perspective: origin = camera world position; direction =
/// `normalize(unproject(x, y, 0.5) - origin)`.
/// Orthographic: origin = `unproject(x, y, projectionMatrix.elements[14])`;
/// direction = `normalize(transformDirection((0,0,-1), matrixWorld))`.
pub fn ray_from_camera(pointer: [f64; 2], cam: &Camera) -> (Vec3, Vec3) {
    let proj_inv = cam.projection_inverse();
    if cam.perspective {
        let origin = set_from_matrix_position(cam.matrix_world);
        let far = unproject([pointer[0], pointer[1], 0.5], &proj_inv, cam.matrix_world);
        let direction = normalize(sub(far, origin));
        (origin, direction)
    } else {
        let z = cam.projection_matrix[14];
        let origin = unproject([pointer[0], pointer[1], z], &proj_inv, cam.matrix_world);
        let direction = transform_direction(cam.matrix_world, [0.0, 0.0, -1.0]);
        (origin, direction)
    }
}

/// Camera-frame-compatible perspective ray for the native authoring viewport.
///
/// The renderer supplies a combined `view_projection = projection * view`
/// (`viewport.rs:453`) plus the camera world position (`camera`), but NOT the
/// projection/view split or an orthographic flag. For a perspective camera that is
/// sufficient: Three's `unproject(v) = matrixWorld * projectionMatrixInverse * v`
/// equals `view_projection^-1 * [v,1]` (the intermediate perspective divide cancels —
/// see `unproject`), and the perspective ray origin IS the camera position. So
/// `origin = eye`, `direction = normalize(view_projection^-1 * [x,y,0.5,1] - eye)`,
/// mathematically identical to `ray_from_camera` with `perspective: true` (verified by
/// `view_projection_ray_matches_camera_ray`). The authoring viewport is always
/// perspective (`author_view.rs` sets `orthographic: false`), so no orthographic path.
pub fn ray_from_view_projection(
    view_projection: Mat4x4,
    eye: Vec3,
    pointer_ndc: [f64; 2],
) -> (Vec3, Vec3) {
    let vp_inv = mat4_invert(view_projection);
    let far = apply_matrix4(vp_inv, [pointer_ndc[0], pointer_ndc[1], 0.5]);
    let direction = normalize(sub(far, eye));
    (eye, direction)
}

/// `Matrix4.lookAt(eye, target, up)` — exact Three r187 port including the degenerate
/// nudges (`_z.z = 1` when eye == target; `+0.0001` on `_z.x`/`_z.z` when up ∥ z).
/// Only the upper 3x3 rotation is set (all `setFromRotationMatrix` reads).
pub fn mat4_look_at(eye: Vec3, target: Vec3, up: Vec3) -> Mat4x4 {
    let mut te = [0.0f64; 16];
    let mut z = sub(eye, target);
    if dot(z, z) == 0.0 {
        z[2] = 1.0;
    }
    z = normalize(z);
    let mut x = cross(up, z);
    if dot(x, x) == 0.0 {
        if up[2].abs() == 1.0 {
            z[0] += 0.0001;
        } else {
            z[2] += 0.0001;
        }
        z = normalize(z);
        x = cross(up, z);
    }
    x = normalize(x);
    let y = cross(z, x);
    te[0] = x[0];
    te[4] = y[0];
    te[8] = z[0];
    te[1] = x[1];
    te[5] = y[1];
    te[9] = z[1];
    te[2] = x[2];
    te[6] = y[2];
    te[10] = z[2];
    te[15] = 1.0;
    te
}

/// `Quaternion.setFromRotationMatrix(m)` — exact trace-branch port. Assumes a pure
/// (unscaled) rotation in the upper 3x3. `Quat = [x, y, z, w]`.
pub fn quat_set_from_rotation_matrix(m: Mat4x4) -> Quat {
    let (m11, m12, m13) = (m[0], m[4], m[8]);
    let (m21, m22, m23) = (m[1], m[5], m[9]);
    let (m31, m32, m33) = (m[2], m[6], m[10]);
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

/// `CustomTransformControlsPlane.updateMatrixWorld` orientation (CTC 1378-1443).
/// Returns the plane QUATERNION; the plane POSITION is the gizmo `world_position`
/// (CTC 1384). `space` is forced local for scale (CTC 1386); the E/XYZ world-forcing
/// of `pointerMove` does NOT apply to the plane. `dir == 0` (XYZ/E/rotate) => the
/// plane faces the camera (`cameraQuaternion`).
pub fn plane_quaternion(
    world_quaternion: Quat,
    axis: GizmoAxis,
    mode: GizmoMode,
    space: Space,
    eye: Vec3,
    camera_quaternion: Quat,
) -> Quat {
    let identity_q: Quat = [0.0, 0.0, 0.0, 1.0];
    let sp = if mode == GizmoMode::Scale {
        Space::Local
    } else {
        space
    };
    let orient = if sp == Space::Local {
        world_quaternion
    } else {
        identity_q
    };
    let v1 = from_quat(orient, [1.0, 0.0, 0.0]);
    let v2 = from_quat(orient, [0.0, 1.0, 0.0]);
    let v3 = from_quat(orient, [0.0, 0.0, 1.0]);
    let mut align = v2;
    let dir;
    match mode {
        GizmoMode::Translate | GizmoMode::Scale => match axis {
            GizmoAxis::X => {
                align = cross(eye, v1);
                dir = cross(v1, align);
            }
            GizmoAxis::Y => {
                align = cross(eye, v2);
                dir = cross(v2, align);
            }
            GizmoAxis::Z => {
                align = cross(eye, v3);
                dir = cross(v3, align);
            }
            GizmoAxis::XY => dir = v3,
            GizmoAxis::YZ => dir = v1,
            GizmoAxis::XZ => {
                align = v3;
                dir = v2;
            }
            GizmoAxis::XYZ | GizmoAxis::E | GizmoAxis::XYZE => dir = [0.0, 0.0, 0.0],
        },
        GizmoMode::Rotate => dir = [0.0, 0.0, 0.0],
    }
    if len(dir) == 0.0 {
        camera_quaternion
    } else {
        let m = mat4_look_at([0.0, 0.0, 0.0], dir, align);
        quat_set_from_rotation_matrix(m)
    }
}

/// Analytic ray-plane intersection. The plane passes through `plane_point` with normal
/// = the plane's local +Z axis in world (`from_quat(plane_quaternion, (0,0,1))`).
/// Returns None when the ray is parallel (denominator exactly 0), mirroring the source's
/// "no intersect => keep previous pointEnd" path. The hit point is independent of the
/// normal's sign (t is invariant under N -> -N).
pub fn ray_plane_hit(
    origin: Vec3,
    direction: Vec3,
    plane_point: Vec3,
    plane_quaternion: Quat,
) -> Option<Vec3> {
    let normal = from_quat(plane_quaternion, [0.0, 0.0, 1.0]);
    let denom = dot(direction, normal);
    if denom == 0.0 {
        return None;
    }
    let t = dot(sub(plane_point, origin), normal) / denom;
    Some([
        origin[0] + direction[0] * t,
        origin[1] + direction[1] * t,
        origin[2] + direction[2] * t,
    ])
}

/// Full drag-plane front-end: pointer NDC -> world-space offset from the bone origin
/// (`pointStart` at pointerDown, `pointEnd` during pointerMove). `world_position_start`
/// is the pointerDown-decomposed object world position (CTC 358-360 / 392).
pub fn drag_point(
    pointer: [f64; 2],
    cam: &Camera,
    plane_quaternion: Quat,
    plane_point: Vec3,
    world_position_start: Vec3,
) -> Option<Vec3> {
    let (origin, direction) = ray_from_camera(pointer, cam);
    let hit = ray_plane_hit(origin, direction, plane_point, plane_quaternion)?;
    Some(sub(hit, world_position_start))
}

/// VP-based drag point for the native driver, which carries the renderer's combined
/// `view_projection` + camera position (not a split `Camera`). Identical to `drag_point`
/// for a perspective camera because `ray_from_view_projection` == `ray_from_camera`
/// (verified by `view_projection_ray_matches_camera_ray`). `plane_point` anchors the
/// plane (the fixture confirms `planePosition == worldPosition`, i.e. the bone origin);
/// `world_position_start` is the pointerDown bone world position (CTC 392).
pub fn drag_point_from_vp(
    view_projection: Mat4x4,
    eye: Vec3,
    pointer_ndc: [f64; 2],
    plane_quaternion: Quat,
    plane_point: Vec3,
    world_position_start: Vec3,
) -> Option<Vec3> {
    let (origin, direction) = ray_from_view_projection(view_projection, eye, pointer_ndc);
    let hit = ray_plane_hit(origin, direction, plane_point, plane_quaternion)?;
    Some(sub(hit, world_position_start))
}

// ---------------------------------------------------------------------------
// Native-data extraction helpers (NATIVE-AUTHOR-DIRECT-MANIPULATION step 3 support).
//
// The native driver hands the gizmo `BoneFrame`/`CameraFrame` affine matrices, but the
// TRS kernel consumes decomposed scalars (position / quaternion / scale) exactly as the
// oracle fixture records them. These helpers are the parity-critical bridge; each is
// verified against the installed-source oracle fixture (probe tests/affine_extraction_oracle):
//   - column lengths of the 3x3 linear part == worldScale / parent.scale,
//   - translation[12..15] == worldPosition / position,
//   - column-normalized rotation == worldQuaternion (scale divided out),
//   - gizmo_eye / gizmo_eye_orthographic == the fixture `eye` per camera type.
// Matrices are column-major `Mat4x4` (THREE.Matrix4.elements layout); `Quat` is
// Three [x,y,z,w] (w last).
// ---------------------------------------------------------------------------

/// Per-axis scale = lengths of the three columns of the affine's 3x3 linear part.
/// Verified: `affine_scale(worldMatrix) == worldScale`, `affine_scale(parentWorld) == parent.scale`.
pub fn affine_scale(m: Mat4x4) -> Vec3 {
    [
        len([m[0], m[1], m[2]]),
        len([m[4], m[5], m[6]]),
        len([m[8], m[9], m[10]]),
    ]
}

/// Pure world-rotation quaternion (Three [x,y,z,w]) from a column-major affine, dividing
/// out per-axis scale by column-normalizing the 3x3 linear part. `normalize` carries the
/// Three `divideScalar(length() || 1)` zero guard, so a degenerate (zero-scale) column
/// yields a zero basis column rather than NaN/inf. Verified against `worldQuaternion`.
pub fn affine_rotation_quat(m: Mat4x4) -> Quat {
    let c0 = normalize([m[0], m[1], m[2]]);
    let c1 = normalize([m[4], m[5], m[6]]);
    let c2 = normalize([m[8], m[9], m[10]]);
    let mut r = [0.0f64; 16];
    r[0] = c0[0];
    r[1] = c0[1];
    r[2] = c0[2];
    r[4] = c1[0];
    r[5] = c1[1];
    r[6] = c1[2];
    r[8] = c2[0];
    r[9] = c2[1];
    r[10] = c2[2];
    r[15] = 1.0;
    quat_set_from_rotation_matrix(r)
}

/// Conjugate (= inverse for a unit quaternion) of the affine's world rotation — the
/// `_parentQuaternionInv` input the TRS kernel needs for world-space rotate/translate.
pub fn affine_rotation_inverse(m: Mat4x4) -> Quat {
    let q = affine_rotation_quat(m);
    [-q[0], -q[1], -q[2], q[3]]
}

/// Perspective-camera `eye` branch (CTC 807): the UNIT direction from the bone world
/// position toward the camera, `normalize(cameraPosition - worldPosition)`. NOT the camera
/// position (that is the separate `camera_position` used only for the rotate-gain distance,
/// CTC:482). The native authoring viewport is perspective-only (author_view.rs
/// `orthographic: false`), so this is the native path. Verified against the fixture's
/// perspective-case `eye` to 1e-16. Orthographic cameras use `gizmo_eye_orthographic`.
pub fn gizmo_eye(camera_position: Vec3, world_position: Vec3) -> Vec3 {
    normalize(sub(camera_position, world_position))
}

/// Orthographic-camera `eye` branch (CTC 805): `camera.getWorldDirection(eye).negate()`,
/// i.e. the camera's backward direction = normalized +Z column of its matrixWorld. Constant
/// for a fixed camera (independent of the bone). The native authoring viewport is
/// perspective-only, so `gizmo_eye` is the native path; this is ported for 1:1 source
/// fidelity + any future orthographic gizmo. Verified against the fixture's orthographic
/// cases to 1e-16.
pub fn gizmo_eye_orthographic(matrix_world: Mat4x4) -> Vec3 {
    normalize([matrix_world[8], matrix_world[9], matrix_world[10]])
}

/// glTF quaternion [w,x,y,z] (native `BoneFrame.local_rotation`) -> Three [x,y,z,w]
/// (the kernel `Quat` order). Pure reordering; no normalization (inputs are unit).
pub fn gltf_quat_to_three(g: [f64; 4]) -> Quat {
    [g[1], g[2], g[3], g[0]]
}

/// Three `[x,y,z,w]` -> glTF `[w,x,y,z]` (the driver's public quaternion order).
/// Inverse of `gltf_quat_to_three`; applied at the `TrsEdit` output boundary so
/// committed quaternions match `BoneFrame.local_rotation` / `AnimationRestTransform`.
pub fn three_to_gltf(q: Quat) -> [f64; 4] {
    [q[3], q[0], q[1], q[2]]
}

/// Three-order Hamilton product (`Quat = [x,y,z,w]`, w last): `a * b` applies `b`
/// then `a`, matching matrix `A*B` — Three's `Quaternion.multiply`. Used for the
/// world-rotation composition `world_quat = parent_world_quat * local_quat`.
pub fn quat_mul(a: Quat, b: Quat) -> Quat {
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
    [
        ax * bw + aw * bx + ay * bz - az * by,
        ay * bw + aw * by + az * bx - ax * bz,
        az * bw + aw * bz + ax * by - ay * bx,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// Rotate vector `v` by Three quaternion `q` (`retarget_math::from_quat`). The
/// orthographic eye is `R(camera_quat) * +Z`; the native perspective path uses
/// `gizmo_eye`.
pub fn quat_rotate_vec(q: Quat, v: Vec3) -> Vec3 {
    from_quat(q, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }
    fn approx3(a: Vec3, b: Vec3) -> bool {
        approx(a[0], b[0]) && approx(a[1], b[1]) && approx(a[2], b[2])
    }
    const IDENTITY: Mat4x4 = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];

    #[test]
    fn invert_identity_is_identity() {
        let inv = mat4_invert(IDENTITY);
        for i in 0..16 {
            assert!(approx(inv[i], IDENTITY[i]), "element {i}");
        }
    }

    #[test]
    fn set_from_matrix_position_reads_translation() {
        let mut m = IDENTITY;
        m[12] = 3.0;
        m[13] = -2.0;
        m[14] = 7.5;
        assert!(approx3(set_from_matrix_position(m), [3.0, -2.0, 7.5]));
    }

    #[test]
    fn transform_direction_identity_normalizes() {
        assert!(approx3(transform_direction(IDENTITY, [0.0, 0.0, -2.0]), [0.0, 0.0, -1.0]));
    }

    #[test]
    fn look_at_identity_axes() {
        // eye=(0,0,5) target=origin up=+Y => z=+Z, x=up×z=+X... check columns are unit.
        let m = mat4_look_at([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        // _z = normalize(eye-target) = +Z; _x = normalize(up × _z) = +X cross... = (0,1,0)x(0,0,1)=(1,0,0)
        assert!(approx(m[0], 1.0) && approx(m[5], 1.0) && approx(m[10], 1.0));
    }

    #[test]
    fn plane_quaternion_world_x_faces_camera_axis() {
        // world space, axis X, identity worldQuaternion, eye=+Z => dir = v1×(eye×v1)
        // = X×(Z×X)=X×Y=... produces a finite quaternion (not camera fallback).
        let q = plane_quaternion(
            [0.0, 0.0, 0.0, 1.0],
            GizmoAxis::X,
            GizmoMode::Translate,
            Space::World,
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0, 1.0],
        );
        // just assert it is a finite quaternion of unit norm
        let n: f64 = q.iter().map(|x| x * x).sum::<f64>().sqrt();
        assert!((n - 1.0).abs() < 1e-9, "norm {n}");
    }

    #[test]
    fn plane_quaternion_rotate_uses_camera_quaternion() {
        let camq = [0.0, 0.3826834, 0.0, 0.9238795];
        let q = plane_quaternion(
            [0.0, 0.0, 0.0, 1.0],
            GizmoAxis::XYZ,
            GizmoMode::Rotate,
            Space::World,
            [0.0, 0.0, 1.0],
            camq,
        );
        for i in 0..4 {
            assert!(approx(q[i], camq[i]), "component {i}: {:?} vs {:?}", q, camq);
        }
    }

    #[test]
    fn view_projection_ray_matches_camera_ray() {
        // The CameraFrame adapter (ray_from_view_projection) must reproduce the exact
        // ray_from_camera perspective ray. Concrete camera: M = world matrix
        // (translation 1.5,-2,4), P = perspective(fov=pi/2, aspect=1, near=1, far=3).
        // VP = P * M^-1; the intermediate w-divide cancels so the one-step VP^-1
        // unproject equals Three's two-step unproject to within ULPs.
        fn mat4_mul(a: Mat4x4, b: Mat4x4) -> Mat4x4 {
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
        let close = |a: Vec3, b: Vec3| {
            (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9 && (a[2] - b[2]).abs() < 1e-9
        };
        let mut m_world = IDENTITY;
        m_world[12] = 1.5;
        m_world[13] = -2.0;
        m_world[14] = 4.0;
        let eye = set_from_matrix_position(m_world);
        let p: Mat4x4 = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -2.0, -1.0, 0.0, 0.0, -3.0, 0.0,
        ];
        let vp = mat4_mul(p, mat4_invert(m_world));
        let cam = Camera {
            perspective: true,
            matrix_world: m_world,
            projection_matrix: p,
        };
        let ndcs = [[0.0, 0.0], [0.3, -0.2], [-0.7, 0.5], [0.9, 0.9], [-0.95, -0.85]];
        for ndc in ndcs {
            let (o1, d1) = ray_from_view_projection(vp, eye, ndc);
            let (o2, d2) = ray_from_camera(ndc, &cam);
            assert!(close(o1, o2), "origin mismatch at {ndc:?}: {o1:?} vs {o2:?}");
            assert!(close(d1, d2), "direction mismatch at {ndc:?}: {d1:?} vs {d2:?}");
        }
    }
}

