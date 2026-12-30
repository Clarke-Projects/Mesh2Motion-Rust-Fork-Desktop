//! RigItem kernels — faithful Rust ports of the human-retargeting `RigItem.ts`.
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_rigitem_oracle_frozen.json`
//! (43 cases: 42 `fromJoint` + 1 `defaults`, captured from the REAL TypeScript under
//! vitest, source pinned by `source_sha256`). `tests/retarget_rigitem_oracle.rs` verifies
//! each case bit-for-bit. Semantics derive from the oracle.
//!
//! `RigItem` is rig data for a single joint: `{ idx, pidx, swing, twist }`. `fromJoint`
//! sets the indices from the `Joint` and, when a swing OR twist direction is supplied,
//! rotates it into joint-local space by `invert(world.rot)` — reusing the already-verified
//! `quat_invert` (`retarget_quat`) and `from_quat` (`retarget_math`; the TS `Vec3.fromQuat`
//! mutator is byte-identical in op order). No parallel numerical authority.
//!
//! CONVENTION: `Quat=[x,y,z,w]` xyzw **w LAST**; `Vec3=[x,y,z]`.

use crate::motion::{Quat, Vec3};
use crate::retarget_math::from_quat;
use crate::retarget_quat::quat_invert;

/// Rig data about a single joint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigItem {
    /// Joint index.
    pub idx: i32,
    /// Parent joint index.
    pub pidx: i32,
    /// Swing direction (default Z axis).
    pub swing: Vec3,
    /// Twist direction (default Y axis).
    pub twist: Vec3,
}

impl RigItem {
    /// TS field defaults: `idx = -1`, `pidx = -1`, `swing = new Vec3(0,0,1)`,
    /// `twist = new Vec3(0,1,0)`.
    pub fn new() -> Self {
        Self {
            idx: -1,
            pidx: -1,
            swing: [0.0, 0.0, 1.0],
            twist: [0.0, 1.0, 0.0],
        }
    }
}

impl Default for RigItem {
    fn default() -> Self {
        Self::new()
    }
}

/// TS `fromJoint(j, swing?, twist?)` — set `idx`/`pidx` from the joint, and when a swing
/// OR twist direction is non-null compute `q = quat_invert(world_rot)` and rotate the
/// supplied direction(s) into local space. Mirrors the exact TS: `this.swing.fromQuat(q,
/// swing)` is `from_quat(q, swing)` (verified byte-identical). A `None` param keeps the
/// receiver's existing `swing`/`twist` (the defaults for a fresh `RigItem`).
///
/// `Joint` is a type-only dependency in TS (only `index`/`pindex`/`world.rot` are read),
/// so this takes those values directly rather than a Joint object.
#[inline]
pub fn from_joint(
    t: RigItem,
    idx: i32,
    pidx: i32,
    world_rot: Quat,
    swing: Option<Vec3>,
    twist: Option<Vec3>,
) -> RigItem {
    let mut t = t;
    t.idx = idx;
    t.pidx = pidx;
    if swing.is_some() || twist.is_some() {
        let q = quat_invert(world_rot);
        if let Some(s) = swing {
            t.swing = from_quat(q, s);
        }
        if let Some(tw) = twist {
            t.twist = from_quat(q, tw);
        }
    }
    t
}
