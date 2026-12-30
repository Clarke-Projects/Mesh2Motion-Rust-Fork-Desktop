//! Retargeter math-core kernels — faithful Rust ports of the PURE methods of
//! the human-retargeting `Retargeter.ts`.
//!
//! AUTHORITY: frozen oracle
//! `tests/fixtures/retarget_retargeter_oracle_frozen.json` (7 method groups /
//! 68 scenarios captured through a REAL `Retargeter` instance with REAL rigs,
//! real `THREE.Bone` hierarchies and real world-matrix observation; sources
//! pinned by `source_sha256`). `tests/retarget_retargeter_oracle.rs` replays
//! every scenario bit-for-bit. An independent Python recompute (11,959 checks,
//! 0 errors) verified the oracle itself before freezing. Semantics derive from
//! the oracle, never from comments.
//!
//! The Retargeter is THREE-coupled end-to-end; ONLY the math core is ported
//! here (per the HAL 22:48 boundary notes): the constructor (clip/mixer/action/
//! top-level-bone cache), `apply_current_source_pose` orchestration,
//! `apply_root_correction` bone mutation, `bake_animation_to_tracks` mixer
//! sampling, the `getWorld(skel)` THREE helper and the rAF loop all stay
//! TS-side. Every coupled input arrives as RAW OBSERVED VALUES (DTO rule):
//! source world pos/rot pre-extracted TS-side as [`SourceWorld`], bone names
//! as a plain list, scalars as f64 — nothing is reconstructed from TRS.
//!
//! The kernels compose the already-oracle-verified ports exclusively — no
//! parallel numerical authority: `retarget_quat` (mul/pmul/pmul_invert/invert/
//! from_swing/from_axis_angle/quat_norm), `retarget_math` (from_quat/
//! from_lerp/norm/scale/add/sub/dot/cross/len), `retarget_transform`
//! (from_mul/to_local_pos), `retarget_pose` (get_world child-first walk,
//! set_rot/set_pos), `retarget_rigitem`.
//!
//! FROZEN QUIRKS (oracle-derived, all asserted by the gate):
//!   * [`root_correction`]: `degrees * PI / 180` then axis-angle X — signed
//!     zero components when `sin(half) < 0` (e.g. 270°), NaN propagation for
//!     NaN/±Inf degrees; `has = degrees != 0` (JS `!==`: −0 → false, NaN →
//!     TRUE — a NaN correction is ENABLED with an all-NaN quaternion).
//!   * [`root_motion_bone_name`]: the pelvis-chain mapping WINS even for
//!     non-hip bone names; out-of-range/empty/missing chain → fallback FIRST
//!     IN BONE ORDER substring match (`pelvis`/`hips`/`hip`, lowercased +
//!     trimmed) — `'Championship'` CONTAINS `'hip'` (substring quirk, order
//!     decides); the ORIGINAL bone name is returned (not the lowercased match);
//!     no match → `None` (TS warns + null; warn is caller-side).
//!   * [`is_full_chain`]: empty → false; any `idx == -1` → false; a MISSING
//!     chain throws `TypeError` in TS (`.length` on undefined) → [`Err`].
//!   * [`apply_swing_twist`]: neutral = `from_mul(working.getWorld(pindex),
//!     tpose.local)`; swing = `from_swing(dir, tar).mul(ctran.rot)`; twist =
//!     `from_swing(dir2, tar).mul(source_rot).pmulInvert(parent.rot)`; does
//!     NOT mutate the pose (the caller `setRot`s the result).
//!   * [`apply_chain`]: iterates `min(src, tar)`; SEQUENTIAL STATEFULNESS —
//!     `set_rot` mutates the working pose and the NEXT joint's `get_world`
//!     walk sees it (parent worlds come from LOCALS, never stored worlds);
//!     missing/empty chain → `Ok(None)` (TS warns + returns; warn caller-side);
//!     source world observations are recorded inputs.
//!   * [`apply_end_interp`]: ends from `src[0]`/`src[last]` world ROT; lerp
//!     `t = i/count` over the TAR length with `t = 0/0 = NaN` when `count == 0`
//!     (NaN propagation witness); EMPTY tar → silent no-op (loop range empty);
//!     slot NULL → silent no-op; missing/empty src → `Err` (TS `TypeError`).
//!   * [`apply_scaled_translation`]: offset = `(srcWorldPos − srcTposeWorldPos)
//!     * (tar.scalar / src.scalar)`; `src.scalar == 0` → ±Inf/NaN offset →
//!     `to_local_pos` `RangeError` (working UNCHANGED, throw propagates);
//!     `tar.scalar == 0` → ±0 offset (SIGNED-ZERO witness); missing/empty
//!     chain → `Err` (TS `TypeError` at `chains[k][0]`).
//!
//! DISCLOSED MODELLING BOUNDARIES (not silent divergences):
//!   * `console.log/warn` side effects are caller-side; the oracle records
//!     them per scenario and the gate pins the expected events.
//!   * TS-runtime `null` chain slots (`chains.pelvis = null` throws at
//!     `.length` in `root_motion_bone_name`; `chains[k] = null` no-ops in
//!     `applyEndInterp` but throws in `applyScaledTranslation`) cannot exist
//!     in the Rust domain model (chains values are always arrays).
//!     [`ChainSlot::Null`] models the `applyEndInterp` no-op case explicitly;
//!     for the other methods the oracle records the throw/no-op FACTS and the
//!     gate pins them.
//!   * Out-of-range joint indices / missing source-world observations /
//!     `getWorld` misses are `Err` (fail-closed) where TS throws `TypeError`.
//!   * `apply_current_source_pose`'s chain-iteration order (Object.keys of
//!     srcRig.chains + pelvis/spine special cases + additives + toSkeleton +
//!     root correction) is orchestration — caller-side (HAL lane).
//!
//! CONVENTION: `Quat=[x,y,z,w]` xyzw **w LAST**; `Vec3=[x,y,z]`.

use crate::motion::{Quat, Vec3};
use crate::retarget_math;
use crate::retarget_pose::Pose;
use crate::retarget_quat;
use crate::retarget_rigitem::RigItem;
use crate::retarget_transform::{self, TransformError};

/// Fail-closed error model for the TS throw paths of the math core.
#[derive(Debug, Clone, PartialEq)]
pub enum RetargeterError {
    /// TS `TypeError` — e.g. `.length`/`[0]` on a missing chain, out-of-range
    /// joint access, or a missing source-world observation (DTO contract).
    TsTypeError(&'static str),
    /// TS `TypeError` from `Pose.getWorld` on a missing joint index.
    GetWorld(i32),
    /// TS `RangeError` from `Transform.toLocalPos` (nonfinite/singular/overflow).
    RangeError(TransformError),
}

impl std::fmt::Display for RetargeterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TsTypeError(what) => write!(f, "Retargeter TypeError: {what}"),
            Self::GetWorld(i) => write!(f, "Pose.getWorld TypeError (TS), index {i}"),
            Self::RangeError(e) => write!(f, "Retargeter RangeError: {e:?}"),
        }
    }
}

impl std::error::Error for RetargeterError {}

/// A recorded `chains[k]` slot state (TS runtime distinguishes null from
/// undefined; the Rust domain model cannot hold null — see module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChainSlot<'a> {
    /// TS `chains[k] === null` (only `applyEndInterp` no-ops on it).
    Null,
    /// TS `chains[k] === undefined` (key never assigned).
    Missing,
    /// The item list (possibly empty — empty behaves differently per method).
    Items(&'a [RigItem]),
}

/// One pre-extracted source-bone world observation (DTO: raw Three-observed
/// values; extraction stays TS-side).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceWorld {
    /// `bone.getWorldPosition` result.
    pub pos: Vec3,
    /// `bone.getWorldQuaternion` result (xyzw, w last).
    pub rot: Quat,
}

/// TS `set_root_correction_x(degrees)` — corrective rotation around X applied
/// to top-level target bones. Returns `(quat, has_root_correction)`; the
/// quaternion is `setFromAxisAngle((1,0,0), degrees * PI / 180)` and `has` is
/// the JS `degrees !== 0` rule (−0 → false, NaN → TRUE).
pub fn root_correction(degrees: f64) -> (Quat, bool) {
    let rad = degrees * std::f64::consts::PI / 180.0;
    let q = retarget_quat::quat_from_axis_angle([1.0, 0.0, 0.0], rad);
    (q, degrees != 0.0)
}

/// TS `root_motion_bone_name()` pure core. The pelvis-chain mapping wins when
/// the chain exists, is non-empty, and `chain[0].idx` addresses a bone;
/// otherwise the fallback scans `bone_names` IN ORDER for the first
/// lowercased+trimmed name containing `pelvis`/`hips`/`hip` (substring quirk:
/// 'Championship' contains 'hip'). `None` = TS warn + null (warn caller-side).
///
/// TS `chains.pelvis === null` throws at `.length` — a Rust caller cannot hold
/// a null chain (domain values are arrays); the oracle records that FACT.
pub fn root_motion_bone_name(
    pelvis_chain: Option<&[RigItem]>,
    bone_names: &[String],
) -> Option<String> {
    if let Some(chain) = pelvis_chain {
        if !chain.is_empty() {
            if let Some(name) = bone_names.get(chain[0].idx as usize) {
                return Some(name.clone());
            }
        }
    }
    bone_names
        .iter()
        .find(|n| {
            let ln = n.to_lowercase();
            let ln = ln.trim();
            ["pelvis", "hips", "hip"].iter().any(|c| ln.contains(c))
        })
        .cloned()
}

/// TS `is_full_chain(chain_name)` pure core: empty → false; all `idx != -1` →
/// true; a MISSING chain throws `TypeError` (`.length` on undefined) → `Err`.
/// (TS `chains[k] === null` also throws — unrepresentable in Rust; oracle fact.)
pub fn is_full_chain(chain: Option<&[RigItem]>) -> Result<bool, RetargeterError> {
    match chain {
        None => Err(RetargeterError::TsTypeError(
            "chain.length on missing chain",
        )),
        Some(items) => {
            if items.is_empty() {
                return Ok(false);
            }
            Ok(items.iter().all(|it| it.idx != -1))
        }
    }
}

/// TS `applySwingTwist(rig_item, tar_swing_dir, tar_twist_dir, tpose,
/// current_pose)` — the per-joint swing/twist kernel. Composes:
/// `neutral = from_mul(working.getWorld(j.pindex), tpose.local)`;
/// `swing = from_swing(from_quat(neutral.rot, item.swing), tar_swing).mul(neutral.rot)`;
/// `twist = from_swing(from_quat(swing.rot, item.twist), tar_twist).mul(swing)
/// .pmulInvert(parent.rot)`. Does NOT mutate the working pose.
pub fn apply_swing_twist(
    item: &RigItem,
    tar_swing_dir: Vec3,
    tar_twist_dir: Vec3,
    tpose: &Pose,
    current_pose: &Pose,
) -> Result<Quat, RetargeterError> {
    let j = tpose
        .joints
        .get(item.idx as usize)
        .ok_or(RetargeterError::TsTypeError(
            "tpose.joints[item.idx] out of range",
        ))?;
    let ptran = current_pose
        .get_world(j.pindex)
        .map_err(|e| RetargeterError::GetWorld(e.0))?;
    let ctran = retarget_transform::from_mul(&ptran, &j.local);
    let dir = retarget_math::from_quat(ctran.rot, item.swing);
    let source_rot = retarget_quat::quat_mul(
        retarget_quat::quat_from_swing(dir, tar_swing_dir),
        ctran.rot,
    );
    let dir2 = retarget_math::from_quat(source_rot, item.twist);
    let target = retarget_quat::quat_pmul_invert(
        retarget_quat::quat_mul(
            retarget_quat::quat_from_swing(dir2, tar_twist_dir),
            source_rot,
        ),
        ptran.rot,
    );
    Ok(target)
}

/// TS `applyChain(k)` pure core over pre-extracted source-world observations.
/// `Ok(None)` = TS guard hit (missing/empty src or tar chain — TS warns +
/// returns; warn caller-side). `Ok(Some(n))` = n joints applied (n =
/// `min(src.len, tar.len)`), mutating `working` SEQUENTIALLY (each `set_rot`
/// is visible to the next joint's `get_world` walk). `source_worlds` needs
/// one entry per src item (DTO contract; short → `Err`).
pub fn apply_chain(
    src: Option<&[RigItem]>,
    tar: Option<&[RigItem]>,
    source_worlds: &[SourceWorld],
    tpose: &Pose,
    working: &mut Pose,
) -> Result<Option<usize>, RetargeterError> {
    let (src, tar) = match (src, tar) {
        (Some(s), Some(t)) if !s.is_empty() && !t.is_empty() => (s, t),
        _ => return Ok(None),
    };
    let n = src.len().min(tar.len());
    for i in 0..n {
        let sw = *source_worlds.get(i).ok_or(RetargeterError::TsTypeError(
            "source world observation missing (DTO contract)",
        ))?;
        let source_swing = retarget_math::from_quat(sw.rot, src[i].swing);
        let source_twist = retarget_math::from_quat(sw.rot, src[i].twist);
        let j = tpose
            .joints
            .get(tar[i].idx as usize)
            .ok_or(RetargeterError::TsTypeError(
                "tpose.joints[tar[i].idx] out of range",
            ))?;
        let parent_transform = working
            .get_world(j.pindex)
            .map_err(|e| RetargeterError::GetWorld(e.0))?;
        let current_transform = retarget_transform::from_mul(&parent_transform, &j.local);
        let swing_direction = retarget_math::from_quat(current_transform.rot, tar[i].swing);
        let mut final_rotation = retarget_quat::quat_mul(
            retarget_quat::quat_from_swing(swing_direction, source_swing),
            current_transform.rot,
        );
        let twist_direction = retarget_math::from_quat(final_rotation, tar[i].twist);
        let target_rotation = retarget_quat::quat_from_swing(twist_direction, source_twist);
        final_rotation = retarget_quat::quat_pmul(final_rotation, target_rotation);
        final_rotation = retarget_quat::quat_pmul_invert(final_rotation, parent_transform.rot);
        working.set_rot(tar[i].idx as usize, final_rotation);
    }
    Ok(Some(n))
}

/// TS `applyEndInterp(k)` pure core. Slot NULL (src or tar) → silent no-op
/// `Ok(None)`; missing/empty src → `Err` (TS `TypeError` at `src[0].idx`);
/// missing tar → `Err` (TS `TypeError` at `tar.length`); EMPTY tar → silent
/// no-op (loop range `0..=-1` empty). `a_rot`/`b_rot` are the recorded world
/// ROTs of `src[0]` / `src[last]` (only `.rot` is used by the TS method).
/// `Ok(Some(n))` = n joints rotated. Sequential statefulness as [`apply_chain`].
pub fn apply_end_interp(
    src_slot: ChainSlot<'_>,
    tar_slot: ChainSlot<'_>,
    a_rot: Quat,
    b_rot: Quat,
    tpose: &Pose,
    working: &mut Pose,
) -> Result<Option<usize>, RetargeterError> {
    if matches!(src_slot, ChainSlot::Null) || matches!(tar_slot, ChainSlot::Null) {
        return Ok(None); // TS: silent no-op on slot null
    }
    let src = match src_slot {
        ChainSlot::Items(s) if !s.is_empty() => s,
        _ => {
            return Err(RetargeterError::TsTypeError(
                "src[0] on missing/empty chain",
            ))
        }
    };
    let a_swing = retarget_math::from_quat(a_rot, src[0].swing);
    let a_twist = retarget_math::from_quat(a_rot, src[0].twist);
    let last = &src[src.len() - 1];
    let b_swing = retarget_math::from_quat(b_rot, last.swing);
    let b_twist = retarget_math::from_quat(b_rot, last.twist);
    let tar = match tar_slot {
        ChainSlot::Items(t) => t,
        _ => return Err(RetargeterError::TsTypeError("tar.length on missing chain")),
    };
    let count = tar.len() as isize - 1;
    let mut applied = 0usize;
    for i in 0..=count {
        // JS `i / count`: count == 0 → 0/0 = NaN (propagation witness); count < 0 → empty range
        let t = if count == 0 {
            f64::NAN
        } else {
            i as f64 / count as f64
        };
        let target_dir = retarget_math::norm(retarget_math::from_lerp(a_swing, b_swing, t));
        let target_twist = retarget_math::norm(retarget_math::from_lerp(a_twist, b_twist, t));
        let rot = apply_swing_twist(&tar[i as usize], target_dir, target_twist, tpose, working)?;
        working.set_rot(tar[i as usize].idx as usize, rot);
        applied += 1;
    }
    Ok(Some(applied))
}

/// TS `applyScaledTranslation(k)` pure core over pre-extracted observations.
/// Missing/empty src or tar chain → `Err` (TS `TypeError` at `chains[k][0]` /
/// `.idx`). `scale_delta = tar_scalar / src_scalar` (IEEE: `x/0` → ±Inf,
/// `0/0` → NaN); offset = `(source_world_pos − src_tpose_world_pos) * delta`;
/// `pos = ctran.pos + offset`; `local = parent.toLocalPos(pos)` — a
/// nonfinite/singular parent or nonfinite pos → `RangeError` (working
/// UNCHANGED, throw propagates); else `working.set_pos(tar.idx, local)`.
#[allow(clippy::too_many_arguments)] // DTO surface: 2 chain slots + 2 observed positions + 2 scalars + 2 poses — splitting would obscure the TS signature
pub fn apply_scaled_translation(
    src_chain: Option<&[RigItem]>,
    tar_chain: Option<&[RigItem]>,
    source_world_pos: Vec3,
    src_tpose_world_pos: Vec3,
    tar_scalar: f64,
    src_scalar: f64,
    tpose: &Pose,
    working: &mut Pose,
) -> Result<(), RetargeterError> {
    // src chain: existence check only — the source world position arrives as
    // a pre-extracted DTO observation (TS reads src[0].idx for the THREE bone
    // lookup, which is caller-side per the 22:48 boundary).
    if src_chain.and_then(|s| s.first()).is_none() {
        return Err(RetargeterError::TsTypeError(
            "chains[k][0] on missing/empty chain",
        ));
    }
    let tar0 = tar_chain
        .and_then(|s| s.first())
        .ok_or(RetargeterError::TsTypeError(
            "chains[k][0] on missing/empty chain",
        ))?;
    let scale_delta = tar_scalar / src_scalar;
    let transform_offset = retarget_math::scale(
        retarget_math::sub(source_world_pos, src_tpose_world_pos),
        scale_delta,
    );
    let parent_transform = working
        .get_world(tar0.pidx)
        .map_err(|e| RetargeterError::GetWorld(e.0))?;
    let j = tpose
        .joints
        .get(tar0.idx as usize)
        .ok_or(RetargeterError::TsTypeError(
            "tpose.joints[tar.idx] out of range",
        ))?;
    let ctran = retarget_transform::from_mul(&parent_transform, &j.local);
    let pos = retarget_math::add(ctran.pos, transform_offset);
    let local = retarget_transform::to_local_pos(&parent_transform, pos)
        .map_err(RetargeterError::RangeError)?;
    working.set_pos(tar0.idx as usize, local);
    Ok(())
}
