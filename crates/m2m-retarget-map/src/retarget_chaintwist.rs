//! ChainTwistAdditive — PURE MATH CORE (retarget cluster 5/6).
//!
//! `ChainTwistAdditive.apply(rt: Retargeter)` is DOMAIN-COUPLED: it reads
//! `rt.tarRig.chains`, `rt.pose.getWorld(...)` / `rt.pose.joints[].local` and calls
//! `rt.pose.setRot(...)`. The Retargeter/Pose/Rig domain does NOT exist in this crate
//! (HAL owns it live), so this module ports ONLY `apply`'s pure math core — a composition
//! of already-oracle-verified kernels, never a parallel numerical authority:
//!
//! ```text
//! axis = new Vec3().fromSub(etran.pos, ctran.pos).norm()
//! q    = new Quat().fromAxisAngle(axis, angle).mul(ctran.rot).pmulInvert(ptran.rot)
//! ```
//!
//! Frozen oracle: `tests/fixtures/retarget_chaintwist_oracle_frozen.json` (144 cases,
//! ChainTwistAdditive.ts sha256 `8fdf1232…`). The domain orchestration (getWorld /
//! fromMul-of-joint-local / setRot / chains) is intentionally left to HAL's live
//! Retargeter/Pose; `Transform.fromMul` is already covered by the Transform oracle.

use crate::motion::{Quat, Vec3};
use crate::retarget_math::{norm, sub};
use crate::retarget_quat::{quat_mul, quat_pmul_invert};

/// ChainTwistAdditive.apply's pure math core. Reuses the verified `sub`/`norm`
/// (`retarget_math`) and `quat_from_axis_angle`/`quat_mul`/`quat_pmul_invert`
/// (`retarget_quat`). Argument order mirrors the TS expression: the chain transform
/// (`ctran.pos`, `ctran.rot`), the parent world rotation (`ptran.rot`), the end-effector
/// world position (`etran.pos`), and the twist angle in radians.
#[inline]
pub fn chain_twist_q(
    ctran_pos: Vec3,
    ctran_rot: Quat,
    ptran_rot: Quat,
    etran_pos: Vec3,
    angle: f64,
) -> Quat {
    let half = angle * 0.5;
    chain_twist_q_from_half_trig(
        ctran_pos,
        ctran_rot,
        ptran_rot,
        etran_pos,
        half.sin(),
        half.cos(),
    )
}

/// Preserve the original engine's implementation-approximated trig results
/// on the live JS route rather than silently changing the last quaternion bits.
/// All vector/quaternion work and transform inputs remain in the Rust domain.
#[inline]
pub fn chain_twist_q_from_half_trig(
    ctran_pos: Vec3,
    ctran_rot: Quat,
    ptran_rot: Quat,
    etran_pos: Vec3,
    half_sin: f64,
    half_cos: f64,
) -> Quat {
    let axis = norm(sub(etran_pos, ctran_pos));
    let q1 = [
        axis[0] * half_sin,
        axis[1] * half_sin,
        axis[2] * half_sin,
        half_cos,
    ];
    let q2 = quat_mul(q1, ctran_rot);
    quat_pmul_invert(q2, ptran_rot)
}
