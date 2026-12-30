//! Joint kernels — faithful Rust ports of the human-retargeting `Joint.ts`.
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_joint_oracle_frozen.json`
//! (17 cases: 1 `defaults` + 9 `fromBone` + 2 `fromBone_over_existing` + 3 `clone` +
//! 1 `clone_children_independence` + 1 `clone_nan`; captured from the REAL TypeScript
//! under vitest with REAL `THREE.Bone` instances, source pinned by `source_sha256`).
//! `tests/retarget_joint_oracle.rs` verifies every case bit-for-bit. Semantics derive
//! from the oracle, never from comments.
//!
//! `Joint` is the canonical rig-joint domain type consumed by Pose/Rig/Retargeter.
//! `from_bone` copies the bone's raw TRS values verbatim (no normalization, no matrix
//! reconstruction — world-matrix extraction stays on the coupled TS side). Three
//! frozen quirks: (1) `idx` defaults to **1** (not 0) — TS marks it "set externally";
//! (2) TS `clone()` does **not** copy `idx` — a clone of a joint with `idx = 42` comes
//! back with `idx = 1`; the [`Clone`] impl mirrors that exactly and there is no
//! faithful-idx-copy variant, by design; (3) `from_bone` overwrites `name` + `local`
//! only — `index`/`pindex`/`isRoot`/`children`/`idx`/`world` survive (frozen by the
//! `fromBone_over_existing` cases).
//!
//! CONVENTION: `Quat=[x,y,z,w]` xyzw **w LAST**; `Vec3=[x,y,z]`.

use crate::motion::{Quat, Vec3};
use crate::retarget_transform::Transform;

/// Rig data for a single joint (TS `Joint`).
#[derive(Debug, PartialEq)]
pub struct Joint {
    /// Bone name (TS `name`, default `''`).
    pub name: String,
    /// Skeleton bone index (TS `index`, default `-1`).
    pub index: i32,
    /// Parent joint index (TS `pindex`, default `-1`).
    pub pindex: i32,
    /// Root flag (TS `isRoot`, default `false`).
    pub is_root: bool,
    /// Child joint indices (TS `children`, default `[]`).
    pub children: Vec<i32>,
    /// Local TRS (TS `local: Transform`).
    pub local: Transform,
    /// World TRS (TS `world: Transform`).
    pub world: Transform,
    /// Externally-set index (TS `idx`). **Default 1**; NOT copied by [`Clone`].
    pub idx: i32,
}

impl Joint {
    /// TS field defaults: `name = ''`, `index = -1`, `pindex = -1`, `isRoot = false`,
    /// `children = []`, `local`/`world` = `Transform::new()` (rot identity, pos 0,
    /// scl 1), **`idx = 1`**.
    pub fn new() -> Self {
        Self {
            name: String::new(),
            index: -1,
            pindex: -1,
            is_root: false,
            children: Vec::new(),
            local: Transform::new(),
            world: Transform::new(),
            idx: 1,
        }
    }

    /// TS `fromBone(b)` — overwrite `name` and `local` from the bone's raw TRS values
    /// (`position.toArray()`, `quaternion.toArray()`, `scale.toArray()`; verbatim, no
    /// normalization). Every other field survives untouched. TS returns `this`; the
    /// Rust port mutates in place.
    pub fn from_bone(&mut self, name: &str, pos: Vec3, rot: Quat, scl: Vec3) {
        self.name = name.to_string();
        self.local.pos = pos;
        self.local.rot = rot;
        self.local.scl = scl;
    }
}

/// TS-faithful deep copy (the [`Clone`] trait IS the TS `clone()` semantics here):
/// copies `name`/`index`/`pindex`/`isRoot`/`children` (fresh array)/`local`/`world`,
/// but **NOT `idx`** — the result keeps the default `idx = 1`. Frozen quirk: TS
/// `clone()` omits the `idx` assignment (oracle cases `clone`/`clone_nan`/
/// `clone_children_independence` pin it). There is intentionally no faithful-idx-copy
/// variant; if future domain code needs one, add it explicitly and freeze it first.
impl Clone for Joint {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            index: self.index,
            pindex: self.pindex,
            is_root: self.is_root,
            children: self.children.clone(),
            local: self.local,
            world: self.world,
            idx: 1,
        }
    }
}

impl Default for Joint {
    fn default() -> Self {
        Self::new()
    }
}
