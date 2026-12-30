//! Frontend retarget math kernels — faithful Rust ports of the human-retargeting
//! `Vec3` / `Quat` operations from `mesh2motion-app/src/retarget/human-retargeting/`.
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_vec3_oracle_frozen.json`
//! (33 methods / 1948 cases captured from the REAL TypeScript under vitest, source
//! pinned by `source_sha256`). Every function mirrors the exact TypeScript operation
//! order; `tests/retarget_vec3_oracle.rs` verifies each oracle case bit-for-bit.
//!
//! CONVENTION: `Vec3 = [x, y, z]`; `Quat = [x, y, z, w]` — xyzw, **w LAST** (THREE.js
//! style), matching the TS source AND `motion.rs` (whose `qinv` negates `q[0..2]` and
//! keeps `q[3] = w`). Representation reuses `motion`'s array aliases, so no parallel
//! numeric type or second authority is created.
//!
//! BIT-EXACTNESS NOTES:
//!  * `+ - * /` and `sqrt` are IEEE-exact and match the oracle bit-for-bit.
//!  * TS `x ** 2` is computed here as `x * x` — the identical single-rounding square
//!    (verified bit-exact against the oracle for the full corpus, incl. subnormals/Inf).
//!  * `sin`/`cos`/`atan2` (`axis_angle`, `angle`) are platform-libm dependent: JS
//!    `Math.*` and Rust `f64::*` may differ by <=1 ulp. Parity allows a documented
//!    ulp bound for exactly these two methods; every other method is exact-bit.
//!
//! These are PURE functions (input -> output). The TS methods mutate `this` and chain;
//! the oracle records the same input->output pairs, so purity loses no observable
//! behavior. Method-name -> function mapping is documented per function and exercised
//! by the parity test.

use crate::motion::{Quat, Vec3};

// ---- component getters (TS `x`/`y`/`z` getters) ----

#[inline]
pub fn x(v: Vec3) -> f64 {
    v[0]
}
#[inline]
pub fn y(v: Vec3) -> f64 {
    v[1]
}
#[inline]
pub fn z(v: Vec3) -> f64 {
    v[2]
}

// ---- scalar reductions ----

/// `sqrt(x²+y²+z²)` — TS `len` getter and static `len` (same computation).
#[inline]
pub fn len(v: Vec3) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// `x²+y²+z²` — TS `lenSqr` getter and static `lenSqr`.
#[inline]
pub fn len_sqr(v: Vec3) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

/// TS static `dist`.
#[inline]
pub fn dist(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// TS static `distSqr`.
#[inline]
pub fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    dx * dx + dy * dy + dz * dz
}

/// `a·b` — TS static `dot`.
#[inline]
pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

// ---- vector binary operators ----

/// `v + a` — TS instance `add` and `fromAdd` (both reduce to first+second).
#[inline]
pub fn add(v: Vec3, a: Vec3) -> Vec3 {
    [v[0] + a[0], v[1] + a[1], v[2] + a[2]]
}

/// `v - a` — TS instance `sub` and `fromSub`.
#[inline]
pub fn sub(v: Vec3, a: Vec3) -> Vec3 {
    [v[0] - a[0], v[1] - a[1], v[2] - a[2]]
}

/// component-wise `v * a` — TS `mul`.
#[inline]
pub fn mul(v: Vec3, a: Vec3) -> Vec3 {
    [v[0] * a[0], v[1] * a[1], v[2] * a[2]]
}

/// cross product — TS `fromCross`, instance `cross`, and static `cross` (same formula).
#[inline]
pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

// ---- scalar operators ----

/// `v * scalar` — TS `scale` and `fromScale`.
#[inline]
pub fn scale(v: Vec3, scalar: f64) -> Vec3 {
    [v[0] * scalar, v[1] * scalar, v[2] * scalar]
}

/// `v / scalar` — TS `invScale`.
#[inline]
pub fn inv_scale(v: Vec3, scalar: f64) -> Vec3 {
    [v[0] / scalar, v[1] / scalar, v[2] / scalar]
}

/// `base + addend * scalar` — TS `scaleThenAdd(scalar, v)` (`this += v*scalar`).
#[inline]
pub fn scale_then_add(base: Vec3, scalar: f64, addend: Vec3) -> Vec3 {
    [
        base[0] + addend[0] * scalar,
        base[1] + addend[1] * scalar,
        base[2] + addend[2] * scalar,
    ]
}

/// `a * scalar + b` — TS `fromScaleThenAdd(scale, a, b)`. NOTE: distinct from
/// `scale_then_add` (here the product comes first, then the addend is added).
#[inline]
pub fn from_scale_then_add(scalar: f64, a: Vec3, b: Vec3) -> Vec3 {
    [
        a[0] * scalar + b[0],
        a[1] * scalar + b[1],
        a[2] * scalar + b[2],
    ]
}

/// `a*(1-t) + b*t` — TS `fromLerp`.
#[inline]
pub fn from_lerp(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    let ti = 1.0 - t;
    [
        a[0] * ti + b[0] * t,
        a[1] * ti + b[1] * t,
        a[2] * ti + b[2] * t,
    ]
}

/// `-v` (IEEE sign flip: `+0 <-> -0`) — TS `negate`.
#[inline]
pub fn negate(v: Vec3) -> Vec3 {
    [-v[0], -v[1], -v[2]]
}

// ---- normalization ----

/// TS `fromNorm(v)` — MUTATOR semantics: set the receiver to the normalized `v`, or leave
/// the RECEIVER unchanged when `|v| == 0`. The TS zero-guard is `return this`, which
/// preserves the receiver, NOT the input — a real source quirk the oracle pins (e.g.
/// `new Vec3().fromNorm([-0,-0,-0])` yields `[0,0,0]`, and subnormal inputs whose squares
/// underflow the magnitude to 0 also yield the receiver). Modeled purely as
/// `from_norm(receiver, v)`.
#[inline]
#[allow(clippy::float_cmp)] // exact `mag != 0.0` mirrors TS `mag === 0`; mag >= 0 so exact
pub fn from_norm(receiver: Vec3, v: Vec3) -> Vec3 {
    let mag = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if mag != 0.0 {
        let inv = 1.0 / mag;
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        receiver
    }
}

/// TS instance `norm()` — normalize in place. Here the receiver IS the source, so the
/// zero case returns `v` itself: `norm(v) == from_norm(v, v)`.
#[inline]
pub fn norm(v: Vec3) -> Vec3 {
    from_norm(v, v)
}

// ---- quaternion (xyzw, w LAST) ----

/// Rotate `v` by quaternion `q` — TS `fromQuat(quat, vec)`. Exact TS operation order:
/// `x1/y1/z1 = qvec × v`; `x2/y2/z2 = (qw*x1)+(qy*z1)-(qz*y1)` (etc.); `out = v + 2*x2`.
#[inline]
pub fn from_quat(q: Quat, v: Vec3) -> Vec3 {
    let (qx, qy, qz, qw) = (q[0], q[1], q[2], q[3]);
    let (vx, vy, vz) = (v[0], v[1], v[2]);
    let x1 = (qy * vz) - (qz * vy);
    let y1 = (qz * vx) - (qx * vz);
    let z1 = (qx * vy) - (qy * vx);
    let x2 = (qw * x1) + (qy * z1) - (qz * y1);
    let y2 = (qw * y1) + (qz * x1) - (qx * z1);
    let z2 = (qw * z1) + (qx * y1) - (qy * x1);
    [vx + (2.0 * x2), vy + (2.0 * y2), vz + (2.0 * z2)]
}

/// TS `transformQuat(q)` — rotates `this`; identical formula to `from_quat(q, this)`.
#[inline]
pub fn transform_quat(v: Vec3, q: Quat) -> Vec3 {
    from_quat(q, v)
}

/// Rodrigues rotation of `v` about `axis` by `rad` radians — TS `axisAngle`:
/// `v*c + (axis×v)*s + axis*(axis·v)*(1-c)`. `sin`/`cos` are libm-dependent (see notes).
#[inline]
pub fn axis_angle(v: Vec3, axis: Vec3, rad: f64) -> Vec3 {
    let cp = cross(axis, v);
    let d = dot(axis, v);
    let s = rad.sin();
    let c = rad.cos();
    let ci = 1.0 - c;
    [
        v[0] * c + cp[0] * s + axis[0] * d * ci,
        v[1] * c + cp[1] * s + axis[1] * d * ci,
        v[2] * c + cp[2] * s + axis[2] * d * ci,
    ]
}

/// Angle between `a` and `b`: `atan2(|a×b|, a·b)` — TS static `angle`.
/// `atan2` is libm-dependent (see notes).
#[inline]
pub fn angle(a: Vec3, b: Vec3) -> f64 {
    len(cross(a, b)).atan2(dot(a, b))
}

// ---- orthonormal frame ----

/// TS static `look(fwd, up)` -> `[xAxis, yAxis, zAxis]`, reproducing the parallel-vector
/// guard exactly: when `|up × z|²==0`, shift `z[0]` if `|up[2]|==1` else `z[2]` by 0.0001,
/// re-normalize z, redo x.
#[allow(clippy::float_cmp)] // exact guards mirror TS `lenSqr === 0` / `abs(up[2]) === 1`
pub fn look(fwd: Vec3, up: Vec3) -> [Vec3; 3] {
    let mut z = norm(fwd);
    let mut x = norm(cross(up, z));
    if len_sqr(x) == 0.0 {
        if up[2].abs() == 1.0 {
            z[0] += 0.0001;
        } else {
            z[2] += 0.0001;
        }
        z = norm(z);
        x = norm(cross(up, z));
    }
    let yv = norm(cross(z, x));
    [x, yv, z]
}

// ---- plane snap ----

/// TS `fromPlaneSnap(pnt, planeNorm, planePos)` — project `pnt` onto the plane. When
/// `pnt` is `None`, the target `this` is used as the point (TS clones `this`). For an
/// explicit point, `this` is unused (it is only the mutation target, overwritten here).
#[inline]
pub fn from_plane_snap(this: Vec3, pnt: Option<Vec3>, n: Vec3, pos: Vec3) -> Vec3 {
    let p = pnt.unwrap_or(this);
    let d = (p[0] - pos[0]) * n[0] + (p[1] - pos[1]) * n[1] + (p[2] - pos[2]) * n[2];
    [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]]
}
