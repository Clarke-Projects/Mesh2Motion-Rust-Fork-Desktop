//! TRS transform kernels — faithful Rust ports of the human-retargeting `Transform.ts`
//! (`mesh2motion-app/src/retarget/human-retargeting/Transform.ts`).
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_transform_oracle_frozen.json`
//! (11 methods / 598 cases captured from the REAL TypeScript under vitest, source pinned
//! by `source_sha256`). `tests/retarget_transform_oracle.rs` verifies each case bit-for-bit
//! (and the `toLocalPos` throw-vs-output behavior). Semantics derive from the oracle.
//!
//! REPRESENTATION: `Transform { rot: Quat, pos: Vec3, scl: Vec3 }` is a CONTAINER composing
//! `motion`'s array aliases — NOT a parallel numeric authority. The TS module-level helpers
//! `qTransform`/`qInvert`/`qMul` are byte-identical to the already-verified `from_quat`
//! (`retarget_math`), `quat_invert`/`quat_mul` (`retarget_quat`) — REUSED here, not recreated.
//!
//! CONVENTION: `Quat=[x,y,z,w]` xyzw **w LAST**; transform output layout is 10 f64
//! `[rot0..3, pos0..2, scl0..2]`.
//!
//! BIT-EXACTNESS NOTES:
//!  * `transform_vec3(v) == from_quat(rot, v*scl) + pos` and
//!    `transform_vec3_rev(v) == from_quat(rot, v+pos) * scl` are exact reuse of the verified
//!    `from_quat` (same x1/y1/z1/x2/y2/z2 op order), so they inherit its bit-exactness.
//!  * `to_local_pos` is FALLIBLE: TS throws `RangeError` on (a) any nonfinite component of
//!    wp/pos/rot/scl, all-zero rot, or any zero scl component ('Cannot invert a nonfinite or
//!    singular TRS transform'), or (b) a nonfinite result ('TRS inverse overflowed'). Both
//!    map to `TransformError`. The `c == 0.0` guards mirror TS `c === 0` (true for -0 too).
//!  * `from_invert` reproduces qInvert's `-0` xyz for an identity rotation (the oracle pins
//!    `[-0,-0,-0,1]`), inherited from the verified `quat_invert`.

use crate::motion::{Quat, Vec3};
use crate::retarget_math::from_quat; // == TS qTransform
use crate::retarget_quat::{quat_invert, quat_mul}; // == TS qInvert / qMul

/// TRS transform — container of the `motion` Quat/Vec3 aliases (no parallel numeric type).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub rot: Quat,
    pub pos: Vec3,
    pub scl: Vec3,
}

impl Transform {
    /// TS default field values: `rot = new Quat(0,0,0,1)` (identity), `pos = new Vec3()`
    /// (`[0,0,0]`), `scl = new Vec3(1,1,1)`.
    pub fn new() -> Self {
        Self {
            rot: [0.0, 0.0, 0.0, 1.0],
            pos: [0.0; 3],
            scl: [1.0, 1.0, 1.0],
        }
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::new()
    }
}

/// The two `RangeError` cases `toLocalPos` throws (messages preserved for diagnosis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformError {
    /// 'Cannot invert a nonfinite or singular TRS transform'
    NonfiniteOrSingular,
    /// 'TRS inverse overflowed'
    Overflow,
}

// ---- setters / getters ----

/// TS `copy(t)` — component copy (pure: identity on the value).
#[inline]
pub fn copy(src: &Transform) -> Transform {
    *src
}

/// TS `clone()` — `new Transform(this)`; identical to `copy`.
#[inline]
pub fn clone(t: &Transform) -> Transform {
    *t
}

/// TS `set(r?, p?, s?)` — null-safe partial set onto `base`. `None` mirrors TS `!= null`
/// being false for `undefined`/`null` (field left unchanged).
#[inline]
pub fn set(base: &Transform, r: Option<Quat>, p: Option<Vec3>, s: Option<Vec3>) -> Transform {
    let mut t = *base;
    if let Some(r) = r {
        t.rot = r;
    }
    if let Some(p) = p {
        t.pos = p;
    }
    if let Some(s) = s {
        t.scl = s;
    }
    t
}

// ---- operations (hierarchical composition) ----

/// TS `mul(tran)` — `this = this * tran` (parent * child). Position: `this.pos += R_this *
/// (S_this * tran.pos)`; scale: component-wise product; rotation: `R_this * R_tran`.
/// Mirrors the exact TS op order (rotation uses the PRE-update `this.rot`).
#[inline]
pub fn mul(a: &Transform, tran: &Transform) -> Transform {
    let mut t = *a;
    let p = [
        t.scl[0] * tran.pos[0],
        t.scl[1] * tran.pos[1],
        t.scl[2] * tran.pos[2],
    ];
    let p = from_quat(t.rot, p); // qTransform(this.rot, p, p)
    t.pos = [t.pos[0] + p[0], t.pos[1] + p[1], t.pos[2] + p[2]];
    t.scl = [
        t.scl[0] * tran.scl[0],
        t.scl[1] * tran.scl[1],
        t.scl[2] * tran.scl[2],
    ];
    t.rot = quat_mul(t.rot, tran.rot);
    t
}

/// TS `pmul(tran)` — reverse (child -> parent): scale `this.pos` by `tran.scl`, rotate by
/// `tran.rot`, add `tran.pos`, scale by `tran.scl`, rotation `R_tran * R_this`.
#[inline]
pub fn pmul(a: &Transform, tran: &Transform) -> Transform {
    let mut t = *a;
    t.pos = [
        t.pos[0] * tran.scl[0],
        t.pos[1] * tran.scl[1],
        t.pos[2] * tran.scl[2],
    ];
    t.pos = from_quat(tran.rot, t.pos); // qTransform(tran.rot, this.pos, this.pos)
    t.pos = [
        t.pos[0] + tran.pos[0],
        t.pos[1] + tran.pos[1],
        t.pos[2] + tran.pos[2],
    ];
    t.scl = [
        t.scl[0] * tran.scl[0],
        t.scl[1] * tran.scl[1],
        t.scl[2] * tran.scl[2],
    ];
    t.rot = quat_mul(tran.rot, t.rot);
    t
}

/// TS `fromMul(parent, child)` — world transform `parent * child` (fresh result, receiver
/// unused). `pos = parent.pos + R_parent * (S_parent * child.pos)`; `scl`/`rot` componentwise.
#[inline]
pub fn from_mul(parent: &Transform, child: &Transform) -> Transform {
    let v = [
        parent.scl[0] * child.pos[0],
        parent.scl[1] * child.pos[1],
        parent.scl[2] * child.pos[2],
    ];
    let v = from_quat(parent.rot, v);
    Transform {
        pos: [
            parent.pos[0] + v[0],
            parent.pos[1] + v[1],
            parent.pos[2] + v[2],
        ],
        scl: [
            parent.scl[0] * child.scl[0],
            parent.scl[1] * child.scl[1],
            parent.scl[2] * child.scl[2],
        ],
        rot: quat_mul(parent.rot, child.rot),
    }
}

/// TS `fromInvert(t)` — inverse TRS. `rot = invert(t.rot)`; `scl = 1/t.scl`;
/// `pos = R_inv * ((-t.pos) * scl_inv)`. Reproduces qInvert's `-0` xyz for identity rot.
#[inline]
pub fn from_invert(t: &Transform) -> Transform {
    let rot = quat_invert(t.rot);
    let scl = [1.0 / t.scl[0], 1.0 / t.scl[1], 1.0 / t.scl[2]];
    let mut pos = [-t.pos[0] * scl[0], -t.pos[1] * scl[1], -t.pos[2] * scl[2]];
    pos = from_quat(rot, pos); // qTransform(this.rot, this.pos, this.pos)
    Transform { rot, pos, scl }
}

// ---- transformation ----

/// TS `transformVec3(v)` — forward: `(R * (v * S)) + T`. Exact reuse of `from_quat`
/// (identical rotation op order), then add translation.
#[inline]
pub fn transform_vec3(t: &Transform, v: Vec3) -> Vec3 {
    let scaled = [v[0] * t.scl[0], v[1] * t.scl[1], v[2] * t.scl[2]];
    let r = from_quat(t.rot, scaled);
    [r[0] + t.pos[0], r[1] + t.pos[1], r[2] + t.pos[2]]
}

/// TS `transformVec3Rev(v)` — inverse (world -> local): `(R * (v + T)) * S`. Exact reuse
/// of `from_quat` on the translated vector, then scale.
#[inline]
pub fn transform_vec3_rev(t: &Transform, v: Vec3) -> Vec3 {
    let translated = [v[0] + t.pos[0], v[1] + t.pos[1], v[2] + t.pos[2]];
    let r = from_quat(t.rot, translated);
    [r[0] * t.scl[0], r[1] * t.scl[1], r[2] * t.scl[2]]
}

/// TS `toLocalPos(wp)` — FALLIBLE world -> local position. Throws (-> `Err`) exactly when
/// TS does: nonfinite component of wp/pos/rot/scl, all-zero rot, any zero scl component,
/// or a nonfinite result. Otherwise `R_inv * (wp - T) / S`.
#[allow(clippy::float_cmp)] // exact `c == 0.0` mirrors TS `c === 0` (true for -0 as well)
pub fn to_local_pos(t: &Transform, wp: Vec3) -> Result<Vec3, TransformError> {
    let all_finite = wp
        .iter()
        .chain(t.pos.iter())
        .chain(t.rot.iter())
        .chain(t.scl.iter())
        .all(|&c| c.is_finite());
    let rot_all_zero = t.rot.iter().all(|&c| c == 0.0);
    // `contains(&0.0)` uses f64 `==`, so -0.0 counts — mirrors TS `scl.some(c => c === 0)`.
    let scl_has_zero = t.scl.contains(&0.0);
    if !all_finite || rot_all_zero || scl_has_zero {
        return Err(TransformError::NonfiniteOrSingular);
    }
    let qi = quat_invert(t.rot);
    let mut p = [wp[0] - t.pos[0], wp[1] - t.pos[1], wp[2] - t.pos[2]];
    p = from_quat(qi, p);
    let local = [p[0] / t.scl[0], p[1] / t.scl[1], p[2] / t.scl[2]];
    if !local.iter().all(|&c| c.is_finite()) {
        return Err(TransformError::Overflow);
    }
    Ok(local)
}

/// TS `toLocalRot(wq)` — `R_inv * wq` (world -> local rotation).
#[inline]
pub fn to_local_rot(t: &Transform, wq: Quat) -> Quat {
    quat_mul(quat_invert(t.rot), wq)
}
