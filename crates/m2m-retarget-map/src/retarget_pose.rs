//! Pose kernels — faithful Rust ports of the human-retargeting `Pose.ts`.
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_pose_oracle_frozen.json`
//! (31 cases captured from the REAL TypeScript under vitest with REAL
//! `THREE.Bone` hierarchies and real world-matrix observation; sources pinned by
//! `source_sha256`). `tests/retarget_pose_oracle.rs` replays every case
//! bit-for-bit. An independent Python recompute of the FK kernels verified the
//! oracle itself (1,140 values, 0 mismatches) before freezing. Semantics derive
//! from the oracle, never from comments.
//!
//! `Pose` is the joint container + forward-kinematics authority for the
//! retarget batch. FK composes the already-verified `Transform` kernels with
//! their EXACT association orders:
//!   * [`Pose::update_world`] stores parent-first worlds in ARRAY order
//!     (`((root*pose)*R)*M…`); a `pindex` greater than the child's index reads
//!     the parent's STALE world (first pass: defaults) — the re-run is then
//!     NON-idempotent (frozen by `updateWorld_parent_later`).
//!   * [`Pose::get_world`] accumulates child-first via `pmul`
//!     (`root*(pose*(R*(…*(P*C))))`) — the same mathematical product with a
//!     DIFFERENT fp association; the two forms diverge at bit level (frozen by
//!     `getWorld_leaf_divergence`). Do not "simplify" one into the other.
//!
//! FROZEN QUIRKS (oracle-derived):
//!   * `get_world(-1)` is the armature-root special case (`root*pose`); a numeric
//!     index that MISSES throws in TS (`getJoint` returns `undefined`, the
//!     `=== null` guard never catches it) — modelled as [`GetWorldError`]. The
//!     TS `return out_transform` null-guard path is dead code for numeric input.
//!   * `reset_from` restores `local` ONLY — worlds stay STALE until the next
//!     `update_world` (frozen by `multi_frame_sequence`).
//!   * `Clone` IS the TS `clone()`: joints clone via [`Joint`]'s idx-dropping
//!     `Clone` (cloned joints keep `idx = 1`), offsets copy, `name_idx` copies
//!     by value.
//!   * `from_skeleton`: `name_idx` cleared first; `joints[i]` assigned BEFORE
//!     parent linking; links resolve through `name_idx` (ORDER-DEPENDENT — a
//!     parent later in the bones array never links); duplicate names are
//!     LAST-WINS (a bone can even self-parent); the joints array is NOT reset
//!     on reuse (a stale tail survives a shorter rebuild); `pose_offset` is the
//!     raw observed world of `bones[0].parent` (set only when a parent exists —
//!     `isBone` is irrelevant for the offset but required for links).
//!
//! DISCLOSED MODELLING BOUNDARIES (not silent divergences):
//!   * `srcPose` identity is NOT modelled (caller-level in the detached kernel;
//!     the oracle records the identity classes). [`Pose::reset_from`] takes the
//!     source explicitly; TS's no-source case is a caller-side no-op.
//!   * `name_idx` is a `Vec<(String, i32)>` preserving JS-Map insertion order
//!     (overwrite keeps the original position); O(n) lookup is fine for rig
//!     sizes and keeps the frozen entry order exact.
//!   * TS `nameIdx` is shared BY REFERENCE in `clone()` under a "should never
//!     change" contract; this port copies it under the same contract.
//!   * THREE world-matrix extraction (and `toSkeleton` bone writes) stay on the
//!     coupled TS side per HAL 22:48 — exact Three-observed values go IN, never
//!     reconstructed from TRS. [`BoneInput`]/[`ParentWorld`] carry them raw.
//!   * Out-of-range setter indices and a too-short reset source throw
//!     `TypeError` in TS; the Rust port panics (invalid input, not oracle-frozen).
//!
//! CONVENTION: `Quat=[x,y,z,w]` xyzw **w LAST**; `Vec3=[x,y,z]`.

use crate::motion::{Quat, Vec3};
use crate::retarget_joint::Joint;
use crate::retarget_transform::{self, Transform};

/// Raw bone input for the detached [`Pose::from_skeleton`] core: the bone's
/// local TRS values plus parent identity, exactly as observed THREE-side.
/// World-matrix extraction stays coupled — this never reconstructs.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneInput<'a> {
    /// Bone name (`b.name`).
    pub name: &'a str,
    /// `b.position` raw values.
    pub pos: Vec3,
    /// `b.quaternion` raw values (xyzw, w last).
    pub rot: Quat,
    /// `b.scale` raw values.
    pub scl: Vec3,
    /// `b.parent.name` when a parent exists, else `None`.
    pub parent_name: Option<&'a str>,
    /// `'isBone' in b.parent && b.parent.isBone` — required for parent LINKS
    /// (irrelevant for `pose_offset`).
    pub parent_is_bone: bool,
}

/// Observed world transform of `bones[0].parent` (the `poseOffset` source).
/// Raw Three-observed values — copied verbatim into `pose_offset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParentWorld {
    /// `parent.getWorldPosition` result.
    pub pos: Vec3,
    /// `parent.getWorldQuaternion` result (xyzw, w last).
    pub rot: Quat,
    /// `parent.getWorldScale` result.
    pub scl: Vec3,
}

/// Joint lookup key (TS `getJoint(o: number | string)`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JointRef<'a> {
    /// Numeric index — TS `this.joints[o]`; out-of-range/negative yields
    /// `undefined` (modelled as `None`; the `undefined` vs `null` distinction
    /// is TS-only and unobservable in Rust).
    Index(i32),
    /// Name lookup through `name_idx`.
    Name(&'a str),
}

/// TS `getWorld` on a numeric index that misses: `getJoint` returns `undefined`,
/// the `=== null` guard never catches it, and `out.copy(joint.local)` throws
/// `TypeError`. The Rust port reports the miss as `Err` carrying the index.
#[derive(Debug, Clone, PartialEq)]
pub struct GetWorldError(pub i32);

impl std::fmt::Display for GetWorldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Pose.getWorld - joint not found (TS TypeError), index {}",
            self.0
        )
    }
}

impl std::error::Error for GetWorldError {}

/// Joint container + forward kinematics + retarget working space (TS `Pose`).
///
/// [`Clone`] IS the TS `clone()` (see module docs). `srcPose` is not modelled.
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    /// Joints in bone order (TS `joints`). NOT reset by `from_skeleton` on
    /// reuse — a stale tail survives a shorter rebuild.
    pub joints: Vec<Joint>,
    /// TS `nameIdx: Map<string, number>` — insertion-ordered (JS Map semantics:
    /// overwrite keeps the ORIGINAL position). Modelled as pairs to preserve the
    /// frozen entry order exactly.
    pub name_idx: Vec<(String, i32)>,
    /// Absolute root transform (TS `rootOffset`).
    pub root_offset: Transform,
    /// Offset applied to the pose (TS `poseOffset`) — the raw observed world of
    /// `bones[0].parent` after `from_skeleton`.
    pub pose_offset: Transform,
}

impl Pose {
    /// TS `new Pose()` (no skeleton): empty joints/name_idx, default offsets.
    pub fn new() -> Self {
        Self {
            joints: Vec::new(),
            name_idx: Vec::new(),
            root_offset: Transform::new(),
            pose_offset: Transform::new(),
        }
    }

    /// TS `new Pose(skel)`: empty pose then [`Pose::from_skeleton`].
    pub fn new_from_skeleton(bones: &[BoneInput<'_>], parent_world: Option<ParentWorld>) -> Self {
        let mut p = Self::new();
        p.from_skeleton(bones, parent_world);
        p
    }

    /// TS `from_skeleton(skel)` pure core — mutates `self` with the EXACT TS
    /// semantics: `name_idx` cleared; each bone becomes a joint (`from_bone` +
    /// `index = i`) registered in `name_idx` BEFORE `joints[i]` assignment and
    /// parent linking; links resolve through `name_idx` (order-dependent,
    /// last-wins, self-parent possible); `joints` NOT cleared (stale tail
    /// survives); `pose_offset` replaced only when `parent_world` is `Some`
    /// (raw copy); `update_world()` last.
    pub fn from_skeleton(&mut self, bones: &[BoneInput<'_>], parent_world: Option<ParentWorld>) {
        self.name_idx.clear();
        for (i, bone) in bones.iter().enumerate() {
            let mut j = Joint::new();
            j.from_bone(bone.name, bone.pos, bone.rot, bone.scl);
            j.index = i as i32;
            self.name_idx_set(bone.name, i as i32);
            if i < self.joints.len() {
                self.joints[i] = j;
            } else {
                self.joints.push(j);
            }
            // Parent linking AFTER assignment (TS: "parent lookup never hits
            // undefined"); requires a Bone parent whose name is already mapped.
            if bone.parent_is_bone {
                if let Some(pname) = bone.parent_name {
                    if let Some(pi) = self.name_idx_get(pname) {
                        // TS: `j.pindex = name_index` (the CHILD gets the PARENT's
                        // index), then `joints[j.pindex].children.push(j.index)`.
                        self.joints[i].pindex = pi;
                        self.joints[pi as usize].children.push(i as i32);
                    }
                }
            }
        }
        if let Some(pw) = parent_world {
            self.pose_offset = Transform {
                pos: pw.pos,
                rot: pw.rot,
                scl: pw.scl,
            };
        }
        self.update_world();
    }

    /// TS `getJoint(o)` — `None` covers both the TS `undefined` (numeric miss)
    /// and `null` (unknown name) results.
    pub fn get_joint(&self, o: JointRef<'_>) -> Option<&Joint> {
        match o {
            JointRef::Index(i) => self.joints.get(i as usize),
            JointRef::Name(n) => self
                .name_idx_get(n)
                .and_then(|idx| self.joints.get(idx as usize)),
        }
    }

    /// JS-Map `set`: overwrite keeps the insertion position; new names append.
    pub fn name_idx_set(&mut self, name: &str, idx: i32) {
        for entry in &mut self.name_idx {
            if entry.0 == name {
                entry.1 = idx;
                return;
            }
        }
        self.name_idx.push((name.to_string(), idx));
    }

    /// JS-Map `get`.
    pub fn name_idx_get(&self, name: &str) -> Option<i32> {
        self.name_idx
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| *v)
    }

    /// TS `reset()` WITH a source pose: restore each joint's `local` from `src`.
    /// Worlds are NOT updated — they stay stale until the next `update_world`
    /// (frozen). The TS no-source case is a caller-side no-op (skip the call).
    /// TS throws `TypeError` when `src` is shorter; Rust panics (invalid input).
    pub fn reset_from(&mut self, src: &Pose) {
        for i in 0..self.joints.len() {
            let s = src.joints.get(i).unwrap_or_else(|| {
                panic!("Pose.reset - source pose shorter than target (TS TypeError)")
            });
            self.joints[i].local = s.local; // Transform: Copy
        }
    }

    /// TS `updateWorld()` — parent-first stored worlds in ARRAY order. A joint
    /// whose `pindex` is greater than its own index reads the parent's world as
    /// it stands THIS pass (first pass on a fresh pose: defaults — stale).
    pub fn update_world(&mut self) {
        for i in 0..self.joints.len() {
            let pindex = self.joints[i].pindex;
            let local = self.joints[i].local; // Copy
            if pindex != -1 {
                let parent_world = self
                    .joints
                    .get(pindex as usize)
                    .unwrap_or_else(|| {
                        panic!("Pose.updateWorld - joints[{pindex}] out of range (TS TypeError)")
                    })
                    .world; // Copy
                self.joints[i].world = retarget_transform::from_mul(&parent_world, &local);
            } else {
                let root_pose = retarget_transform::from_mul(&self.root_offset, &self.pose_offset);
                self.joints[i].world = retarget_transform::mul(&root_pose, &local);
            }
        }
    }

    /// TS `getWorld(joint_idx)` — child-first `pmul` accumulation:
    /// `root*(pose*(R*(…*(P*C))))`. The `out` parameter in TS is a pure carrier
    /// (fully overwritten on every live path; the `=== null` early-return is
    /// dead code for numeric input), so the Rust port returns a fresh
    /// [`Transform`] instead of threading one. `Err` = TS `TypeError` (numeric
    /// index miss, or a malformed mid-walk parent).
    pub fn get_world(&self, joint_idx: i32) -> Result<Transform, GetWorldError> {
        if joint_idx == -1 {
            return Ok(retarget_transform::from_mul(
                &self.root_offset,
                &self.pose_offset,
            ));
        }
        let mut cur: &Joint = self
            .joints
            .get(joint_idx as usize)
            .ok_or(GetWorldError(joint_idx))?;
        let mut acc = cur.local; // out.copy(joint.local)
        while cur.pindex != -1 {
            cur = self
                .joints
                .get(cur.pindex as usize)
                .ok_or(GetWorldError(cur.pindex))?;
            acc = retarget_transform::pmul(&acc, &cur.local);
        }
        acc = retarget_transform::pmul(&acc, &self.pose_offset);
        acc = retarget_transform::pmul(&acc, &self.root_offset);
        Ok(acc)
    }

    /// TS `setRot(i, rot)` — write `joints[i].local.rot`. Out-of-range `i`
    /// throws `TypeError` in TS; Rust panics (index).
    pub fn set_rot(&mut self, i: usize, rot: Quat) {
        self.joints[i].local.rot = rot;
    }

    /// TS `setPos(i, pos)` — write `joints[i].local.pos`.
    pub fn set_pos(&mut self, i: usize, pos: Vec3) {
        self.joints[i].local.pos = pos;
    }

    /// TS `setScl(i, scl)` — write `joints[i].local.scl`.
    pub fn set_scl(&mut self, i: usize, scl: Vec3) {
        self.joints[i].local.scl = scl;
    }

    /// TS `setScalar(i, s)` — write `s` to ALL THREE `local.scl` components.
    pub fn set_scalar(&mut self, i: usize, s: f64) {
        let scl = &mut self.joints[i].local.scl;
        scl[0] = s;
        scl[1] = s;
        scl[2] = s;
    }
}

impl Default for Pose {
    fn default() -> Self {
        Self::new()
    }
}
