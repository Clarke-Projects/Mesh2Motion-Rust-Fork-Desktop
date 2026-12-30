//! Source-faithful TRS delta math for the Mesh2Motion authoring gizmo.
//!
//! Ported EXACTLY from the installed `CustomTransformControls.ts` @ rev 137b697,
//! lines 394-533 (the `pointerMove` translate/scale/rotate branches), reusing the
//! existing frozen-oracle math crates — NO duplicate math library (HAL seq2733/2734):
//!
//!   m2m_retarget_map::retarget_math::{from_quat, angle, cross, dot, sub, scale, len}
//!   m2m_retarget_map::retarget_quat::{quat_mul, quat_norm, quat_from_axis_angle, quat_invert}
//!
//! `from_quat(q, v)` is Three.js `applyQuaternion`; `angle(a, b)` is `angleTo`;
//! `quat_from_axis_angle` is `setFromAxisAngle`. `Vec3 = [f64; 3]`, `Quat = [f64; 4]`
//! with w LAST (xyzw), matching Three.js.
//!
//! This module is the math core only. It consumes the pointerDown-captured state
//! (TrsState) and the accepted-frame camera geometry; it does NOT own the gesture
//! protocol, picking, drag-plane intersection, or document transactions (those are
//! separate increments). Expected values in the tests are hand-computed from the
//! source formulas; full per-axis/plane/space/projection Three oracle pins land with
//! the research spec / HAL captures.

use m2m_retarget_map::retarget_math::{cross, dot, from_quat, len, scale, sub};
use m2m_retarget_map::retarget_quat::{quat_from_axis_angle, quat_mul, quat_norm};

pub type Vec3 = [f64; 3];
pub type Quat = [f64; 4];

/// Three.js `Vector3.normalize()` semantics: `divideScalar(length() || 1)` — a
/// zero-length (or NaN-length) vector is divided by 1 and returned unchanged.
#[inline]
pub fn normalize(v: Vec3) -> Vec3 {
    let l = len(v);
    if l > 0.0 {
        scale(v, 1.0 / l)
    } else {
        v
    }
}

/// Three r187 `Quaternion.invert() === conjugate()` — negate x,y,z, keep w
/// (Quaternion.js:558-562; skeleton-edit `Quat::invert` does the same, math.rs:185-190).
/// This is NOT `retarget_quat::quat_invert` (a true inverse that divides by the dot
/// product) — for unit quaternions those agree only to rounding, and the frozen oracle
/// is the exact negate. `_worldQuaternionInv` / `_parentQuaternionInv` are both conjugates.
#[inline]
pub fn conjugate(q: Quat) -> Quat {
    [-q[0], -q[1], -q[2], q[3]]
}

/// NaN-propagating min/max matching JS `Math.min`/`Math.max` (Rust `f64::min/max` DROP
/// NaN; the source's clamps must propagate it). Precedent: retarget_quat.rs js_min/js_max.
#[inline]
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a <= b { a } else { b }
}
#[inline]
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a >= b { a } else { b }
}

/// JS `Math.round` (round half toward +Infinity) === `floor(x + 0.5)` over the finite
/// ranges snap uses. Rust `f64::round` rounds half AWAY from zero and diverges on
/// negatives; the source's `Math.round(out[k]/snap)*snap` must match it exactly.
#[inline]
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// TS translate clamping bounds (CTC:442-444): `Math.max(min, Math.min(max, position))`
/// applied to ALL THREE axes (`minX/maxX`, `minY/maxY`, `minZ/maxZ`). The installed
/// source defaults every bound to ±Infinity (CTC:240-245), so the clamp is a no-op
/// unless bounds are set — and the frozen web UI never sets them (no app code assigns
/// minX..maxZ; the capture fixture's only limits case records X/Y bounds with Z left
/// at the ±Infinity default). Unset Z bounds are therefore ±Infinity.
#[derive(Debug, Clone, Copy)]
pub struct TranslateLimits {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
    pub min_z: f64,
    pub max_z: f64,
}

/// Exact port of `Vector3.angleTo` (Vector3.js:933-945): `acos(clamp(dot/(la*lb), -1, 1))`
/// with `denominator === 0 -> PI/2`. This is the INSTANCE method the gizmo uses
/// (`pointEnd.angleTo(pointStart)`, CTC:511) — NOT the static atan2 `angle` helper, which
/// returns 0 for zero-length vectors instead of PI/2. The clamp propagates NaN (js_min/js_max).
pub fn angle_to(a: Vec3, b: Vec3) -> f64 {
    let la = a[0] * a[0] + a[1] * a[1] + a[2] * a[2];
    let lb = b[0] * b[0] + b[1] * b[1] + b[2] * b[2];
    let denominator = (la * lb).sqrt();
    if denominator == 0.0 {
        return std::f64::consts::FRAC_PI_2;
    }
    let acos = dot(a, b) / denominator;
    js_max(-1.0, js_min(1.0, acos)).acos()
}

/// Component-wise `a / b` (Three.js `Vector3.divide`). IEEE: 0.0/0.0 = NaN, which the
/// source's axis mask then overwrites for non-active components (matches TS exactly).
#[inline]
fn component_divide(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] / b[0], a[1] / b[1], a[2] / b[2]]
}

/// Component-wise `a * b` (Three.js `Vector3.multiply`).
#[inline]
fn component_multiply(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

/// Gizmo handle axis / plane — the source's `axis` names (CustomTransformControls).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// TS `axis.indexOf('X') !== -1` (and Y/Z) — which world axes the handle moves along.
    fn has_x(self) -> bool {
        matches!(self, Self::X | Self::XY | Self::XZ | Self::XYZ)
    }
    fn has_y(self) -> bool {
        matches!(self, Self::Y | Self::XY | Self::YZ | Self::XYZ)
    }
    fn has_z(self) -> bool {
        matches!(self, Self::Z | Self::YZ | Self::XZ | Self::XYZ)
    }
    /// TS `_unit[axis]` — the single-axis unit vector (X/Y/Z only).
    fn unit(self) -> Vec3 {
        match self {
            Self::X => [1.0, 0.0, 0.0],
            Self::Y => [0.0, 1.0, 0.0],
            Self::Z => [0.0, 0.0, 1.0],
            _ => [0.0, 0.0, 0.0],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoMode {
    Translate,
    Rotate,
    Scale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Local,
    World,
}

/// TS pointerMove 379-383: `scale` forces local; axes E/XYZE/XYZ force world,
/// regardless of the UI space toggle.
fn effective_space(mode: GizmoMode, axis: GizmoAxis, space: Space) -> Space {
    if mode == GizmoMode::Scale {
        Space::Local
    } else if axis == GizmoAxis::E || axis == GizmoAxis::XYZE || axis == GizmoAxis::XYZ {
        Space::World
    } else {
        space
    }
}

/// State captured at pointerDown (CustomTransformControls 354-360) plus the camera
/// geometry the rotate gain needs (482). `point_start` / `point_end` are WORLD-space
/// offsets from the bone origin to the drag-plane hit points (already computed by the
/// drag-plane increment via ray-plane intersection); the quaternions / scales are the
/// bone's start local state and its parent's, in the frames the source uses.
#[derive(Debug, Clone, Copy)]
pub struct TrsState {
    pub point_start: Vec3,
    pub point_end: Vec3,
    pub position_start: Vec3,
    pub quaternion_start: Quat,
    pub scale_start: Vec3,
    /// CURRENT world orientation (per-frame `worldQuaternion` from updateMatrixWorld), NOT
    /// the pointerDown `worldQuaternionStart`. Used for `_worldQuaternionInv` (translate/scale)
    /// and the X/Y/Z local rotate axis projection (CTC:496 — source uses current worldQuaternion).
    pub world_quaternion: Quat,
    /// Conjugate of the parent world orientation (`_parentQuaternionInv` =
    /// `_parentQuaternion.invert()`; Three r187 invert() IS the conjugate). The caller
    /// MUST pass the conjugate (negate-only), not a true inverse.
    pub parent_quaternion_inv: Quat,
    /// Parent world scale (`_parentScale`).
    pub parent_scale: Vec3,
    /// Camera direction (`eye`).
    pub eye: Vec3,
    /// CURRENT bone world position (per-frame `worldPosition` from updateMatrixWorld). Used by
    /// the rotate gain `20 / distance(worldPosition, cameraPosition)` (CTC:482). The driver
    /// supplies the accepted-frame value each render — NOT the pointerDown start.
    pub world_position: Vec3,
    /// Camera world position (the rotate-gain distance denominator).
    pub camera_position: Vec3,
    /// Parent world position (`cfg.parent.position` = `pp`); used ONLY by the world-space
    /// translate snap (CTC:430-436: `position.add(pp)` … snap … `position.sub(pp)`).
    pub parent_position: Vec3,
    /// `translationSnap`/`scaleSnap`/`rotationSnap` grid step (CTC:414-440/470-476/520),
    /// or None when the gizmo runs unsnapped. The frozen UI runs unsnapped (all three
    /// default to null, CTC:231-233, and no app code calls the setters), so the driver
    /// passes None for 1:1 parity; the snap paths stay unit-tested for source fidelity.
    pub snap: Option<f64>,
    /// Translate clamp bounds (CTC:442-444; every bound defaults to ±Infinity per
    /// CTC:240-245), or None. The frozen UI never sets bounds -> the driver passes
    /// None (1:1).
    pub limits: Option<TranslateLimits>,
}

impl TrsState {
    /// `_worldQuaternionInv` = conjugate of the start world orientation (Three r187
    /// `worldQuaternion.invert()` is the conjugate — negate x,y,z, keep w).
    fn world_quaternion_inv(&self) -> Quat {
        conjugate(self.world_quaternion)
    }
    /// TS 482: `ROTATION_SPEED = 20 / worldPosition.distanceTo(cameraPosition)` — uses the
    /// CURRENT worldPosition (per-frame), not the pointerDown start.
    fn rotation_speed(&self) -> f64 {
        20.0 / len(sub(self.world_position, self.camera_position))
    }
}

/// Translate (TS 394-444): returns the NEW local position (`object.position`).
///
/// Source sequence: `offset = pointEnd - pointStart`; for local non-XYZ axes also
/// `applyQuaternion(worldQuaternionInv)` first; axis mask; then local
/// `applyQuaternion(quaternionStart)` / world `applyQuaternion(parentQuaternionInv)`,
/// each `.divide(parentScale)`; finally `position = offset + positionStart`.
/// translationSnap (CTC:414-440) and min/max clamping (CTC:442-444) are applied below,
/// in source order.
pub fn translate_result(state: &TrsState, axis: GizmoAxis, space: Space) -> Vec3 {
    let space = effective_space(GizmoMode::Translate, axis, space);
    let local_axis = space == Space::Local && axis != GizmoAxis::XYZ;

    let mut offset = sub(state.point_end, state.point_start);
    if local_axis {
        offset = from_quat(state.world_quaternion_inv(), offset);
    }
    // Axis mask (TS 402-404).
    if !axis.has_x() {
        offset[0] = 0.0;
    }
    if !axis.has_y() {
        offset[1] = 0.0;
    }
    if !axis.has_z() {
        offset[2] = 0.0;
    }
    // Frame + parent-scale (TS 406-410).
    if local_axis {
        offset = from_quat(state.quaternion_start, offset);
    } else {
        offset = from_quat(state.parent_quaternion_inv, offset);
    }
    offset = component_divide(offset, state.parent_scale);
    // object.position = offset + positionStart (TS 412).
    let mut out = [
        offset[0] + state.position_start[0],
        offset[1] + state.position_start[1],
        offset[2] + state.position_start[2],
    ];
    // translationSnap (CTC:430-436): local rotates into quaternionStart^-1, snaps the
    // ACTIVE components on the grid, rotates back; world offsets by parent position first.
    if let Some(snap) = state.snap {
        let mut v = if space == Space::Local {
            from_quat(conjugate(state.quaternion_start), out)
        } else {
            [
                out[0] + state.parent_position[0],
                out[1] + state.parent_position[1],
                out[2] + state.parent_position[2],
            ]
        };
        if axis.has_x() {
            v[0] = js_round(v[0] / snap) * snap;
        }
        if axis.has_y() {
            v[1] = js_round(v[1] / snap) * snap;
        }
        if axis.has_z() {
            v[2] = js_round(v[2] / snap) * snap;
        }
        out = if space == Space::Local {
            from_quat(state.quaternion_start, v)
        } else {
            sub(v, state.parent_position)
        };
    }
    // min/max clamping (CTC:442-444): ALL THREE axes, in X, Y, Z order.
    if let Some(lim) = state.limits {
        out[0] = js_max(lim.min_x, js_min(lim.max_x, out[0]));
        out[1] = js_max(lim.min_y, js_min(lim.max_y, out[1]));
        out[2] = js_max(lim.min_z, js_min(lim.max_z, out[2]));
    }
    out
}

/// Scale (TS 446-476): returns the NEW local scale (`object.scale`). Space is forced
/// local by the source. XYZ uses signed uniform lengths; single axes use the
/// component-wise pointEnd/pointStart ratio in the inverse-world-quat frame with
/// non-active components reset to 1. NO arbitrary floor (HAL seq2734).
pub fn scale_result(state: &TrsState, axis: GizmoAxis) -> Vec3 {
    let multiplier = if axis == GizmoAxis::XYZ {
        // d = |pointEnd| / |pointStart|, negated when the vectors point opposite.
        let mut d = len(state.point_end) / len(state.point_start);
        if dot(state.point_end, state.point_start) < 0.0 {
            d *= -1.0;
        }
        [d, d, d]
    } else {
        let wq_inv = state.world_quaternion_inv();
        let tv = from_quat(wq_inv, state.point_start);
        let mut tv2 = from_quat(wq_inv, state.point_end);
        tv2 = component_divide(tv2, tv);
        if !axis.has_x() {
            tv2[0] = 1.0;
        }
        if !axis.has_y() {
            tv2[1] = 1.0;
        }
        if !axis.has_z() {
            tv2[2] = 1.0;
        }
        tv2
    };
    // object.scale = scaleStart * multiplier (TS 468).
    let mut out = component_multiply(state.scale_start, multiplier);
    // scaleSnap (CTC:470-474): snap ACTIVE components; a zero/NaN result falls back to
    // snap (JS `Math.round(out[k]/snap)*snap || snap`).
    if let Some(snap) = state.snap {
        if axis.has_x() {
            let r = js_round(out[0] / snap) * snap;
            out[0] = if r == 0.0 || r.is_nan() { snap } else { r };
        }
        if axis.has_y() {
            let r = js_round(out[1] / snap) * snap;
            out[1] = if r == 0.0 || r.is_nan() { snap } else { r };
        }
        if axis.has_z() {
            let r = js_round(out[2] / snap) * snap;
            out[2] = if r == 0.0 || r.is_nan() { snap } else { r };
        }
    }
    out
}

/// Rotate (TS 478-533): returns the NEW local quaternion (`object.quaternion`).
///
/// Axis/angle per handle: XYZE = trackball (offset × eye); X/Y/Z = project onto the
/// axis×eye plane (local space rotates the axis by worldQuaternion first); E / in-plane
/// = signed pointEnd→pointStart angle about eye. Application: local (non-E/XYZE)
/// post-multiplies `quaternionStart * delta`; world pre-multiplies `delta * quaternionStart`
/// after rotating the axis by parentQuaternionInv.
pub fn rotate_result(state: &TrsState, axis: GizmoAxis, space: Space) -> Quat {
    rotate_result_with_axis(state, axis, space).0
}

/// The same quaternion calculation plus the final CTC `rotationAxis` property.
/// Its world branch mutates the axis by parentQuaternionInv before application;
/// the layout helper must consume that exact final value, not the initial axis.
pub fn rotate_result_with_axis(state: &TrsState, axis: GizmoAxis, space: Space) -> (Quat, Vec3) {
    let space = effective_space(GizmoMode::Rotate, axis, space);
    let offset = sub(state.point_end, state.point_start);
    let speed = state.rotation_speed();

    let mut rotation_axis = [0.0f64; 3];
    let mut rotation_angle = 0.0f64;
    let mut in_plane = false;

    if axis == GizmoAxis::XYZE {
        // Trackball: axis = normalize(offset × eye); angle = offset · (axis × eye) * speed.
        rotation_axis = normalize(cross(offset, state.eye));
        rotation_angle = dot(offset, cross(rotation_axis, state.eye)) * speed;
    } else if axis == GizmoAxis::X || axis == GizmoAxis::Y || axis == GizmoAxis::Z {
        rotation_axis = axis.unit();
        let mut tv = axis.unit();
        if space == Space::Local {
            tv = from_quat(state.world_quaternion, tv);
        }
        tv = cross(tv, state.eye);
        if len(tv) == 0.0 {
            in_plane = true;
        } else {
            rotation_angle = dot(offset, normalize(tv)) * speed;
        }
    }

    if axis == GizmoAxis::E || in_plane {
        // Screen-plane rotation: about eye, signed angle between the plane vectors.
        rotation_axis = state.eye;
        rotation_angle = angle_to(state.point_end, state.point_start);
        let start_norm = normalize(state.point_start);
        let end_norm = normalize(state.point_end);
        let sign = if dot(cross(end_norm, start_norm), state.eye) < 0.0 {
            1.0
        } else {
            -1.0
        };
        rotation_angle *= sign;
    }

    // rotationSnap (CTC:520): snap the angle on the grid before building the delta.
    if let Some(snap) = state.snap {
        rotation_angle = js_round(rotation_angle / snap) * snap;
    }

    let delta = quat_from_axis_angle(rotation_axis, rotation_angle);
    if space == Space::Local && axis != GizmoAxis::E && axis != GizmoAxis::XYZE {
        // Local: post-multiply quaternionStart * delta (TS 524-525).
        (
            quat_norm(quat_mul(state.quaternion_start, delta)),
            rotation_axis,
        )
    } else {
        // World: rotate axis by parentQuaternionInv, then pre-multiply delta * quaternionStart.
        let ra = from_quat(state.parent_quaternion_inv, rotation_axis);
        let d = quat_from_axis_angle(ra, rotation_angle);
        (quat_norm(quat_mul(d, state.quaternion_start)), ra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Quat {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn base_state(point_start: Vec3, point_end: Vec3) -> TrsState {
        TrsState {
            point_start,
            point_end,
            position_start: [0.0; 3],
            quaternion_start: identity(),
            scale_start: [1.0; 3],
            world_quaternion: identity(),
            parent_quaternion_inv: identity(),
            parent_scale: [1.0; 3],
            eye: [0.0, 0.0, 1.0],
            world_position: [0.0, 0.0, 0.0],
            camera_position: [0.0, 0.0, 10.0],
            parent_position: [0.0; 3],
            snap: None,
            limits: None,
        }
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }
    fn approx3(a: Vec3, b: Vec3) -> bool {
        approx(a[0], b[0]) && approx(a[1], b[1]) && approx(a[2], b[2])
    }

    // --- Translate ---

    #[test]
    fn translate_world_x_masks_to_axis() {
        // offset = [5,3,2]; world space; X axis keeps only x; identity quats; parent_scale 1.
        let s = base_state([0.0, 0.0, 0.0], [5.0, 3.0, 2.0]);
        let r = translate_result(&s, GizmoAxis::X, Space::World);
        assert!(approx3(r, [5.0, 0.0, 0.0]), "got {:?}", r);
    }

    #[test]
    fn translate_local_x_divides_by_parent_scale() {
        // local X: world_quaternion_inv identity, mask -> [5,0,0], quaternion_start identity,
        // divide by parent_scale [2,2,2] -> [2.5,0,0].
        let mut s = base_state([0.0, 0.0, 0.0], [5.0, 3.0, 2.0]);
        s.parent_scale = [2.0, 2.0, 2.0];
        let r = translate_result(&s, GizmoAxis::X, Space::Local);
        assert!(approx3(r, [2.5, 0.0, 0.0]), "got {:?}", r);
    }

    #[test]
    fn translate_xyz_forces_world_branch() {
        // axis XYZ with space=Local is forced to world by effective_space; the
        // `axis !== 'XYZ'` guard also skips the worldQuaternionInv step. X-axis mask off
        // (XYZ keeps all), identity quats, parent_scale 1 -> offset unchanged.
        let s = base_state([1.0, 1.0, 1.0], [4.0, 6.0, 2.0]);
        let r = translate_result(&s, GizmoAxis::XYZ, Space::Local);
        assert!(approx3(r, [3.0, 5.0, 1.0]), "got {:?}", r);
    }

    // --- Scale ---

    #[test]
    fn scale_xyz_uniform_signed_positive() {
        // |pointEnd|/|pointStart| = 3/1 = 3, dot > 0 -> +3 uniform.
        let mut s = base_state([1.0, 0.0, 0.0], [3.0, 0.0, 0.0]);
        s.scale_start = [1.0, 2.0, 3.0];
        let r = scale_result(&s, GizmoAxis::XYZ);
        assert!(approx3(r, [3.0, 6.0, 9.0]), "got {:?}", r);
    }

    #[test]
    fn scale_xyz_uniform_signed_negative() {
        // opposite direction -> dot < 0 -> d = -3.
        let s = base_state([1.0, 0.0, 0.0], [-3.0, 0.0, 0.0]);
        let r = scale_result(&s, GizmoAxis::XYZ);
        assert!(approx3(r, [-3.0, -3.0, -3.0]), "got {:?}", r);
    }

    #[test]
    fn scale_single_axis_resets_inactive_components() {
        // X axis: tv=[1,0,0], tv2=[4,0,0]; component divide -> [4, NaN, NaN]; mask sets
        // y,z = 1 -> [4,1,1]; scale_start [1,1,1] -> [4,1,1]. (NaN overwritten, as in TS.)
        let s = base_state([1.0, 0.0, 0.0], [4.0, 0.0, 0.0]);
        let r = scale_result(&s, GizmoAxis::X);
        assert!(approx3(r, [4.0, 1.0, 1.0]), "got {:?}", r);
    }

    // --- Rotate ---

    #[test]
    fn rotate_zero_offset_is_identity() {
        // pointStart == pointEnd -> offset 0 -> angle 0 -> delta identity ->
        // local post-multiply leaves quaternion_start unchanged.
        let s = base_state([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let r = rotate_result(&s, GizmoAxis::X, Space::Local);
        assert!(
            approx(r[0], 0.0) && approx(r[1], 0.0) && approx(r[2], 0.0) && approx(r[3], 1.0),
            "identity expected, got {:?}",
            r
        );
    }

    #[test]
    fn rotate_layout_axis_is_final_parent_space_axis() {
        let mut s = base_state([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        s.parent_quaternion_inv =
            quat_from_axis_angle([0.0, 0.0, 1.0], std::f64::consts::FRAC_PI_2);
        // offset × eye = -Y, rotated by the inverse parent (+90° around Z) -> +X.
        let (q, axis) = rotate_result_with_axis(&s, GizmoAxis::XYZE, Space::Local);
        assert!(approx3(axis, [1.0, 0.0, 0.0]));
        assert_eq!(q, rotate_result(&s, GizmoAxis::XYZE, Space::Local));
        let (_, axis) = rotate_result_with_axis(&s, GizmoAxis::X, Space::Local);
        assert!(approx3(axis, [1.0, 0.0, 0.0]));
    }

    #[test]
    fn normalize_matches_three_semantics() {
        assert!(approx3(normalize([3.0, 0.0, 0.0]), [1.0, 0.0, 0.0]));
        // zero-length -> unchanged (length()||1 divides by 1)
        assert!(approx3(normalize([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]));
    }

    #[test]
    fn conjugate_negates_xyz_keeps_w() {
        // Three r187 invert() === conjugate: negate x,y,z, keep w. A true inverse would
        // divide by the dot (here 30) — this pins the conjugate, not the true inverse.
        let c = conjugate([1.0, 2.0, 3.0, 4.0]);
        assert!(
            approx(c[0], -1.0) && approx(c[1], -2.0) && approx(c[2], -3.0) && approx(c[3], 4.0),
            "got {:?}",
            c
        );
    }

    #[test]
    fn angle_to_matches_three_angle_to() {
        use std::f64::consts::{FRAC_PI_2, PI};
        // perpendicular -> PI/2; parallel -> 0; opposite -> PI
        assert!(approx(angle_to([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), FRAC_PI_2));
        assert!(approx(angle_to([1.0, 0.0, 0.0], [2.0, 0.0, 0.0]), 0.0));
        assert!(approx(angle_to([1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]), PI));
        // ZERO-length -> PI/2 (Vector3.js:937); the static atan2 `angle` gives 0 here.
        assert!(approx(angle_to([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]), FRAC_PI_2));
        assert!(approx(angle_to([1.0, 0.0, 0.0], [0.0, 0.0, 0.0]), FRAC_PI_2));
    }

    // --- Snap + limits: dormant in the frozen UI (all three snaps default null,
    // CTC:231-233, and no app code sets minX..maxZ), but the installed source defines
    // them — these unit tests pin the ported formulas (CTC:414-444 / 470-476 / 520)
    // so the dormant paths stay 1:1-capable. ---

    fn infinite_limits() -> TranslateLimits {
        TranslateLimits {
            min_x: f64::NEG_INFINITY,
            max_x: f64::INFINITY,
            min_y: f64::NEG_INFINITY,
            max_y: f64::INFINITY,
            min_z: f64::NEG_INFINITY,
            max_z: f64::INFINITY,
        }
    }

    #[test]
    fn translate_world_snap_matches_js_round_on_negative_halves() {
        // JS Math.round(-1.5) === -1 (floor(x+0.5)); Rust f64::round would give -2.
        let mut s = base_state([0.0, 0.0, 0.0], [-1.5, 0.0, 0.0]);
        s.snap = Some(1.0);
        let r = translate_result(&s, GizmoAxis::X, Space::World);
        assert!(approx3(r, [-1.0, 0.0, 0.0]), "got {:?}", r);
    }

    #[test]
    fn translate_world_snap_offsets_by_parent_position() {
        // CTC:430-436 world snap: add parent position, snap, subtract. out=1.0 with
        // pp=[0.25,0,0], snap 0.5 -> round(1.25/0.5)*0.5 = 1.5 -> back to 1.25.
        let mut s = base_state([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        s.snap = Some(0.5);
        s.parent_position = [0.25, 0.0, 0.0];
        let r = translate_result(&s, GizmoAxis::X, Space::World);
        assert!(approx3(r, [1.25, 0.0, 0.0]), "got {:?}", r);
    }

    #[test]
    fn translate_local_snap_rotates_into_start_frame() {
        // CTC:416-424 local snap: rotate into quaternionStart^-1, snap the ACTIVE
        // component, rotate back. q_start = +90deg about Z; X drag 1.4 ->
        // out [0,1.4,0]; in-frame [1.4,0,0] -> round -> [1,0,0] -> back [0,1,0].
        let s7 = std::f64::consts::FRAC_1_SQRT_2;
        let mut s = base_state([0.0, 0.0, 0.0], [1.4, 0.0, 0.0]);
        s.quaternion_start = [0.0, 0.0, s7, s7];
        s.snap = Some(1.0);
        let r = translate_result(&s, GizmoAxis::X, Space::Local);
        assert!(approx3(r, [0.0, 1.0, 0.0]), "got {:?}", r);
    }

    #[test]
    fn scale_snap_zero_result_falls_back_to_snap() {
        // CTC:472 `Math.round(out/snap)*snap || snap`: a rounded-to-zero component
        // falls back to snap (JS falsy) instead of collapsing the scale to 0.
        let mut s = base_state([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        s.scale_start = [0.4, 1.0, 1.0];
        s.snap = Some(1.0);
        let r = scale_result(&s, GizmoAxis::X);
        assert!(approx3(r, [1.0, 1.0, 1.0]), "zero-guard got {:?}", r);
        // A non-zero rounded result is kept unchanged.
        let mut s2 = base_state([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        s2.scale_start = [2.0, 1.0, 1.0];
        s2.snap = Some(1.0);
        let r2 = scale_result(&s2, GizmoAxis::X);
        assert!(approx3(r2, [2.0, 1.0, 1.0]), "kept got {:?}", r2);
    }

    #[test]
    fn rotate_snap_rounds_angle_to_grid() {
        // CTC:520 snaps rotationAngle BEFORE building the delta. X-rotate, eye [0,0,1],
        // speed = 20/10 = 2; offset [0,-0.01,0] -> angle 0.02 -> snap 0.5 -> 0
        // (identity); offset [0,-0.3,0] -> angle 0.6 -> snap 0.5 -> 0.5 rad about +X
        // = [sin(0.25), 0, 0, cos(0.25)] (Three xyzw, w last).
        let mut s = base_state([0.0, 0.0, 0.0], [0.0, -0.01, 0.0]);
        s.snap = Some(0.5);
        let r = rotate_result(&s, GizmoAxis::X, Space::Local);
        assert!(
            approx(r[3], 1.0) && approx(r[0], 0.0) && approx(r[1], 0.0) && approx(r[2], 0.0),
            "snapped-to-zero got {:?}",
            r
        );
        let mut s2 = base_state([0.0, 0.0, 0.0], [0.0, -0.3, 0.0]);
        s2.snap = Some(0.5);
        let r2 = rotate_result(&s2, GizmoAxis::X, Space::Local);
        let half = 0.25f64;
        assert!(
            approx(r2[0], half.sin()) && approx(r2[3], half.cos()) && approx(r2[1], 0.0) && approx(r2[2], 0.0),
            "grid-snapped got {:?}",
            r2
        );
    }

    #[test]
    fn limits_clamp_all_three_axes_in_source_order() {
        // CTC:442-444 clamps X, then Y, then Z (Z included — an X/Y-only clamp would
        // be a fidelity bug vs the installed source).
        let mut s = base_state([0.0, 0.0, 0.0], [5.0, -5.0, 9.0]);
        s.limits = Some(TranslateLimits {
            min_x: -1.0,
            max_x: 3.0,
            min_y: -2.0,
            max_y: 2.0,
            min_z: -3.0,
            max_z: 4.0,
        });
        let r = translate_result(&s, GizmoAxis::XYZ, Space::World);
        assert!(approx3(r, [3.0, -2.0, 4.0]), "got {:?}", r);
    }

    #[test]
    fn limits_unset_bounds_are_infinite_noops() {
        // CTC:240-245 defaults every bound to ±Infinity -> clamping is a no-op. This
        // is the fixture's case-1 regime (X/Y bounds recorded, Z left at default).
        let mut s = base_state([0.0, 0.0, 0.0], [5.0, -5.0, 9.0]);
        s.limits = Some(infinite_limits());
        let r = translate_result(&s, GizmoAxis::XYZ, Space::World);
        assert!(approx3(r, [5.0, -5.0, 9.0]), "got {:?}", r);
        // Mixed: finite X/Y bounds (fixture case 1) + infinite Z -> Z untouched.
        s.limits = Some(TranslateLimits {
            min_x: -0.1,
            max_x: 0.42,
            min_y: -0.15,
            max_y: 0.65,
            ..infinite_limits()
        });
        let r2 = translate_result(&s, GizmoAxis::XYZ, Space::World);
        assert!(approx3(r2, [0.42, -0.15, 9.0]), "mixed got {:?}", r2);
    }
}