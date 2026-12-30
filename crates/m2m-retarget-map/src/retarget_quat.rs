//! Quaternion-domain retarget kernels — faithful Rust ports of the human-retargeting
//! `Quat.ts` operations (`mesh2motion-app/src/retarget/human-retargeting/Quat.ts`).
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_quat_oracle_frozen.json`
//! (24 methods / 1032 cases captured from the REAL TypeScript under vitest, source
//! pinned by `source_sha256`). `tests/retarget_quat_oracle.rs` verifies each case
//! bit-for-bit. Semantics derive from the oracle, never from reading the source.
//!
//! CONVENTION: `Quat = [x, y, z, w]` — xyzw, **w LAST** (THREE.js), matching TS, the
//! Vec3 oracle, and `motion.rs`. Reuses `crate::motion`'s array aliases (no parallel
//! numeric type) AND the verified Vec3 kernels in `retarget_math` (`cross`, `dot`,
//! `len`, `len_sqr`, `norm`) — reuse, not duplication.
//!
//! BIT-EXACTNESS NOTES:
//!  * `+ - * /` and `sqrt` are IEEE-exact; TS `x ** 2` is `x * x` (identical square).
//!  * `sin`/`cos` (axis-angle, rot*, polar) are platform-libm dependent. The oracle
//!    pins that JS `Math.sin(pi/4) != Math.cos(pi/4)` by 1 ulp; parity bounds these.
//!  * `from_polar` clamps with JS `Math.min/Math.max` semantics (NaN-propagating),
//!    NOT Rust `f64::min/max` (which drop NaN) — mirrored explicitly via `js_min/js_max`.
//!  * `from_polar` uses the SOURCE's degenerate `0.01745329251` literal (comment says
//!    "PI/180" but the value is truncated) — preserved verbatim, not `PI/180`.
//!  * `from_look` shifts the UNNORMALIZED forward copy in its parallel guard (unlike
//!    Vec3 `look`, which normalizes first) — mirrored exactly.
//!
//! PURE functions (input -> output). TS mutates `this` and chains; the oracle records
//! the same input->output pairs, so purity loses no observable behavior. `invert`'s
//! `console.warn` is a side effect with no effect on the quaternion output (not modeled).

use crate::motion::{Quat, Vec3};
use crate::retarget_math::{cross, dot, len, len_sqr, norm};

// ---- JS Math.min / Math.max (NaN-propagating; Rust f64::min/max drop NaN) ----

#[inline]
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a <= b {
        a
    } else {
        b
    }
}

#[inline]
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a >= b {
        a
    } else {
        b
    }
}

// ---- trivial setters / getters (component copies; captured for parity completeness) ----

/// TS `identity()` — `[0, 0, 0, 1]`.
#[inline]
pub fn identity() -> Quat {
    [0.0, 0.0, 0.0, 1.0]
}

/// TS `copy(v)` — component copy (pure: identity on the value).
#[inline]
pub fn copy(q: Quat) -> Quat {
    q
}

/// TS `clone()` — `new Quat(this)`; component copy, identical to `copy` (pure: identity).
#[inline]
pub fn clone(q: Quat) -> Quat {
    q
}

/// TS `xyzw(x, y, z, w)`.
#[inline]
pub fn xyzw(x: f64, y: f64, z: f64, w: f64) -> Quat {
    [x, y, z, w]
}

// ---- quaternion product family (Hamilton, xyzw w-last) ----

/// Hamilton product `a * b` — mirrors the TS `mul`/`fromMul` formula and operand
/// hoisting order exactly (left-associative `+`/`-`, same as JS).
#[inline]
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

/// TS `pmul(q)` — pre-multiply: `q * this`. Here `pmul(receiver, q) == quat_mul(q, receiver)`.
#[inline]
pub fn quat_pmul(receiver: Quat, q: Quat) -> Quat {
    quat_mul(q, receiver)
}

/// TS `fromInvert(q)` / `invert()` — multiplicative inverse. Zero-dot guard yields the
/// all-`+0` quaternion (TS `this[0]=this[1]=this[2]=this[3]=0`); `invert`'s console.warn
/// is a side effect with no output effect. Exact `dot == 0.0` mirrors TS `dot === 0`.
#[inline]
#[allow(clippy::float_cmp)] // exact `dot == 0.0` mirrors TS `dot === 0` (NaN falls through)
pub fn quat_invert(q: Quat) -> Quat {
    let d = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if d == 0.0 {
        [0.0, 0.0, 0.0, 0.0]
    } else {
        let id = 1.0 / d;
        [-q[0] * id, -q[1] * id, -q[2] * id, q[3] * id]
    }
}

/// TS `pmulInvert(q)` — invert `q`, then pre-multiply: `invert(q) * this`.
#[inline]
pub fn quat_pmul_invert(receiver: Quat, q: Quat) -> Quat {
    quat_mul(quat_invert(q), receiver)
}

/// TS `norm()` — normalize to unit length. Guard is `lenSqr > 0` (NOT `!== 0`): a NaN
/// squared-length falls through unnormalized, exactly as in TS.
#[inline]
pub fn quat_norm(q: Quat) -> Quat {
    let l2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if l2 > 0.0 {
        let l = 1.0 / l2.sqrt();
        [q[0] * l, q[1] * l, q[2] * l, q[3] * l]
    } else {
        q
    }
}

/// TS `dotNegate(chk)` — negate `this` when `this · chk < 0` (hemisphere selection).
#[inline]
pub fn quat_dot_negate(a: Quat, b: Quat) -> Quat {
    let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if d < 0.0 {
        [-a[0], -a[1], -a[2], -a[3]]
    } else {
        a
    }
}

// ---- axis-angle ----

/// TS `fromAxisAngle(axis, rad)` — quaternion from axis (must be unit) + angle (radians).
/// `sin`/`cos` are libm-dependent (see notes).
#[inline]
pub fn quat_from_axis_angle(axis: Vec3, rad: f64) -> Quat {
    let half = rad * 0.5;
    let s = half.sin();
    [axis[0] * s, axis[1] * s, axis[2] * s, half.cos()]
}

/// TS `pmulAxisAngle(axis, rad)` — pre-multiply an axis-angle rotation: `aa * this`.
#[inline]
pub fn quat_pmul_axis_angle(receiver: Quat, axis: Vec3, rad: f64) -> Quat {
    quat_mul(quat_from_axis_angle(axis, rad), receiver)
}

// ---- Shoemake mat3 -> quat (i/j/k largest-diagonal branching) ----

/// Ken Shoemake's mat3->quat (1987 SIGGRAPH notes), mirroring TS `fromMat3` / the
/// second half of `fromLook`: `fTrace > 0` branch vs largest-diagonal `i/j/k` branch.
fn shoemake_ijik(m: [f64; 9]) -> Quat {
    let mut out = [0.0f64; 4];
    let ftrace = m[0] + m[4] + m[8];
    if ftrace > 0.0 {
        let mut froot = (ftrace + 1.0).sqrt();
        out[3] = 0.5 * froot;
        froot = 0.5 / froot;
        out[0] = (m[5] - m[7]) * froot;
        out[1] = (m[6] - m[2]) * froot;
        out[2] = (m[1] - m[3]) * froot;
    } else {
        let mut i = 0usize;
        if m[4] > m[0] {
            i = 1;
        }
        if m[8] > m[i * 3 + i] {
            i = 2;
        }
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        let mut froot = (m[i * 3 + i] - m[j * 3 + j] - m[k * 3 + k] + 1.0).sqrt();
        out[i] = 0.5 * froot;
        froot = 0.5 / froot;
        out[3] = (m[j * 3 + k] - m[k * 3 + j]) * froot;
        out[j] = (m[j * 3 + i] + m[i * 3 + j]) * froot;
        out[k] = (m[k * 3 + i] + m[i * 3 + k]) * froot;
    }
    out
}

/// TS `fromMat3(m)` — 3x3 row-major flat matrix -> quaternion (Shoemake i/j/k).
#[inline]
pub fn from_mat3(m: [f64; 9]) -> Quat {
    shoemake_ijik(m)
}

/// TS `fromLook(fwd, up)` — build the look frame, then Shoemake. Mirrors the source's
/// frame construction EXACTLY: `zAxis` is the UNNORMALIZED `fwd` copy; the parallel
/// guard shifts that copy by 0.0001 (z[0] if |up[2]|==1 else z[2]) then re-normalizes.
/// (Vec3 `look` normalizes first — a real difference the oracle pins.)
#[allow(clippy::float_cmp)] // exact guards mirror TS `lenSqr === 0` / `abs(up[2]) === 1`
pub fn from_look(fwd: Vec3, up: Vec3) -> Quat {
    let mut z_axis = fwd; // new Vec3(fwd) — unnormalized copy
    let mut x_axis = norm(cross(up, z_axis));
    if len_sqr(x_axis) == 0.0 {
        if up[2].abs() == 1.0 {
            z_axis[0] += 0.0001;
        } else {
            z_axis[2] += 0.0001;
        }
        z_axis = norm(z_axis);
        x_axis = norm(cross(up, z_axis));
    }
    let y_axis = norm(cross(z_axis, x_axis));
    let m = [
        x_axis[0], x_axis[1], x_axis[2], y_axis[0], y_axis[1], y_axis[2], z_axis[0], z_axis[1],
        z_axis[2],
    ];
    shoemake_ijik(m)
}

// ---- polar ----

/// TS `fromPolar(lon, lat, up)` — clamp lat, build a direction vector, `fromLook`.
/// Uses JS `Math.min/max` clamp semantics (NaN-propagating) and the source's truncated
/// `0.01745329251` literal (NOT `PI/180`). `up = None` -> default `[0, 1, 0]`.
pub fn from_polar(lon: f64, lat: f64, up: Option<Vec3>) -> Quat {
    const DEG: f64 = 0.01745329251; // source literal (truncated PI/180) — preserved verbatim
    let lat = js_max(js_min(lat, 89.999999), -89.999999);
    let phi = (90.0 - lat) * DEG;
    let theta = lon * DEG;
    let phi_s = phi.sin();
    let v: Vec3 = [-(phi_s * theta.sin()), phi.cos(), phi_s * theta.cos()];
    from_look(v, up.unwrap_or([0.0, 1.0, 0.0]))
}

// ---- fromAxes (4-branch Shoemake with explicit m00/m11/m22 comparisons) ----

/// TS `fromAxes(xAxis, yAxis, zAxis)` — rows are the axis vectors. Mirrors the source's
/// 4-branch structure (t>0 / x-dominant / y-dominant / z-dominant), distinct from the
/// i/j/k formulation used by `fromMat3`/`fromLook`.
pub fn from_axes(x_axis: Vec3, y_axis: Vec3, z_axis: Vec3) -> Quat {
    let m00 = x_axis[0];
    let m01 = x_axis[1];
    let m02 = x_axis[2];
    let m10 = y_axis[0];
    let m11 = y_axis[1];
    let m12 = y_axis[2];
    let m20 = z_axis[0];
    let m21 = z_axis[1];
    let m22 = z_axis[2];
    let t = m00 + m11 + m22;
    let (x, y, z, w): (f64, f64, f64, f64);
    if t > 0.0 {
        let mut s = (t + 1.0).sqrt();
        w = s * 0.5;
        s = 0.5 / s;
        x = (m12 - m21) * s;
        y = (m20 - m02) * s;
        z = (m01 - m10) * s;
    } else if m00 >= m11 && m00 >= m22 {
        let mut s = (1.0 + m00 - m11 - m22).sqrt();
        x = 0.5 * s;
        s = 0.5 / s;
        y = (m01 + m10) * s;
        z = (m02 + m20) * s;
        w = (m12 - m21) * s;
    } else if m11 > m22 {
        let mut s = (1.0 + m11 - m00 - m22).sqrt();
        y = 0.5 * s;
        s = 0.5 / s;
        x = (m10 + m01) * s;
        z = (m21 + m12) * s;
        w = (m20 - m02) * s;
    } else {
        let mut s = (1.0 + m22 - m00 - m11).sqrt();
        z = 0.5 * s;
        s = 0.5 / s;
        x = (m20 + m02) * s;
        y = (m21 + m12) * s;
        w = (m01 - m10) * s;
    }
    [x, y, z, w]
}

// ---- swing (shortest-arc rotation between directions) ----

/// TS `fromSwing(a, b)` — unit-vector shortest-arc rotation a->b. Mirrors the three
/// branches exactly: 180-opposite (perpendicular fallback via cross with (-1,0,0) then
/// (0,1,0), then axis-angle PI), same-direction (identity), else cross+normalize.
pub fn quat_from_swing(a: Vec3, b: Vec3) -> Quat {
    let d = dot(a, b);
    if d < -0.999999 {
        let mut tmp = cross([-1.0, 0.0, 0.0], a);
        if len(tmp) < 0.000001 {
            tmp = cross([0.0, 1.0, 0.0], a);
        }
        quat_from_axis_angle(norm(tmp), std::f64::consts::PI)
    } else if d > 0.999999 {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        let v = cross(a, b);
        quat_norm([v[0], v[1], v[2], 1.0 + d])
    }
}

/// TS `pmulSwing(a, b)` — pre-multiply the swing onto `this`, with the source's
/// normalize + dot-negate-against-this (hemisphere) step before the product.
pub fn quat_pmul_swing(receiver: Quat, a: Vec3, b: Vec3) -> Quat {
    let d = dot(a, b);
    if d < -0.999999 {
        let mut tmp = cross([-1.0, 0.0, 0.0], a);
        if len(tmp) < 0.000001 {
            tmp = cross([0.0, 1.0, 0.0], a);
        }
        quat_pmul_axis_angle(receiver, norm(tmp), std::f64::consts::PI)
    } else if d > 0.999999 {
        receiver // same direction: identity pre-multiply, early return
    } else {
        let v = cross(a, b);
        let mut ax = v[0];
        let mut ay = v[1];
        let mut az = v[2];
        let mut aw = 1.0 + d;
        let l2 = ax * ax + ay * ay + az * az + aw * aw;
        if l2 > 0.0 {
            let l = 1.0 / l2.sqrt();
            ax *= l;
            ay *= l;
            az *= l;
            aw *= l;
        }
        let dot2 = receiver[0] * ax + receiver[1] * ay + receiver[2] * az + receiver[3] * aw;
        if dot2 < 0.0 {
            ax = -ax;
            ay = -ay;
            az = -az;
            aw = -aw;
        }
        quat_mul([ax, ay, az, aw], receiver)
    }
}

// ---- in-place axis rotations ----

/// TS `rotX(rad)` — rotate `this` about X (gl-matrix formulation). `sin`/`cos` libm-dependent.
#[inline]
pub fn quat_rot_x(q: Quat, rad: f64) -> Quat {
    let rad = rad * 0.5;
    let (ax, ay, az, aw) = (q[0], q[1], q[2], q[3]);
    let bx = rad.sin();
    let bw = rad.cos();
    [
        ax * bw + aw * bx,
        ay * bw + az * bx,
        az * bw - ay * bx,
        aw * bw - ax * bx,
    ]
}

/// TS `rotY(rad)`.
#[inline]
pub fn quat_rot_y(q: Quat, rad: f64) -> Quat {
    let rad = rad * 0.5;
    let (ax, ay, az, aw) = (q[0], q[1], q[2], q[3]);
    let by = rad.sin();
    let bw = rad.cos();
    [
        ax * bw - az * by,
        ay * bw + aw * by,
        az * bw + ax * by,
        aw * bw - ay * by,
    ]
}

/// TS `rotZ(rad)`.
#[inline]
pub fn quat_rot_z(q: Quat, rad: f64) -> Quat {
    let rad = rad * 0.5;
    let (ax, ay, az, aw) = (q[0], q[1], q[2], q[3]);
    let bz = rad.sin();
    let bw = rad.cos();
    [
        ax * bw + ay * bz,
        ay * bw - ax * bz,
        az * bw + aw * bz,
        aw * bw - az * bz,
    ]
}
