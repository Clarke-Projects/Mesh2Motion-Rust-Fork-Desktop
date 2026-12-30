//! Whole frame orchestration over the qualified pure retarget kernels. Actual
//! Three-observed source worlds, target rest pose and working locals are
//! supplied by the host. No Three transforms are reconstructed from TRS.
use crate::retarget_pose::Pose;
use crate::retarget_retargeter::{
    apply_chain, apply_end_interp, apply_scaled_translation, is_full_chain, ChainSlot,
    RetargeterError, SourceWorld,
};
use crate::retarget_rig::Rig;
use crate::retarget_rigitem::RigItem;

fn bad(msg: &'static str) -> RetargeterError {
    RetargeterError::TsTypeError(msg)
}
pub const MAX_FRAME_BONES: usize = 4096;

pub(crate) fn pose_ok(p: &Pose) -> bool {
    let n = p.joints.len();
    if n == 0 || n > MAX_FRAME_BONES {
        return false;
    }
    let mut state = vec![0u8; n];
    for start in 0..n {
        if state[start] == 2 {
            continue;
        }
        let mut path = Vec::new();
        let mut i = start as i32;
        while i != -1 {
            let Some(slot) = state.get_mut(i as usize) else {
                return false;
            };
            match *slot {
                2 => break,
                1 => return false,
                _ => {
                    *slot = 1;
                    path.push(i as usize);
                    i = p.joints[i as usize].pindex;
                }
            }
        }
        for i in path {
            state[i] = 2;
        }
    }
    true
}
fn chains_ok(r: &Rig) -> bool {
    let n = r.tpose.joints.len();
    r.chains.len() <= 256
        && r.chains.iter().enumerate().all(|(i, (key, chain))| {
            !r.chains[..i].iter().any(|(other, _)| other == key)
                && chain.len() <= n
                && chain.iter().all(|x| {
                    x.idx >= 0
                        && (x.idx as usize) < n
                        && (x.pidx == -1 || (x.pidx >= 0 && (x.pidx as usize) < n))
                })
        })
}

/// All static rig state and working pose have to satisfy the production array
/// bounds and acyclic parent contract before invoking the older kernels.
pub fn validate_frame_inputs(
    source: &Rig,
    target: &Rig,
    working: &Pose,
) -> Result<(), RetargeterError> {
    if !pose_ok(&source.tpose)
        || !pose_ok(&target.tpose)
        || !pose_ok(working)
        || !chains_ok(source)
        || !chains_ok(target)
        || target.tpose.joints.len() != working.joints.len()
    {
        return Err(bad("invalid retarget frame rig topology"));
    }
    Ok(())
}

fn chain<'a>(r: &'a Rig, name: &str) -> Option<&'a [RigItem]> {
    r.chains
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, items)| items.as_slice())
}

/// Exactly one frame's ordered chain operations. The caller owns the working
/// pose and must discard the private working candidate on failure; scene
/// correction and optional host additives are outside this coupled boundary.
pub fn apply_frame(
    source: &Rig,
    target: &Rig,
    worlds: &[SourceWorld],
    working: &mut Pose,
) -> Result<(), RetargeterError> {
    validate_frame_inputs(source, target, working)?;
    apply_validated_frame(source, target, worlds, working)
}

pub(crate) fn apply_validated_frame(
    source: &Rig,
    target: &Rig,
    worlds: &[SourceWorld],
    working: &mut Pose,
) -> Result<(), RetargeterError> {
    if worlds.len() != source.tpose.joints.len() {
        return Err(bad("wrong source observation count"));
    }
    for (name, src) in &source.chains {
        let tar = chain(target, name);
        if name == "pelvis" {
            let item = src.first().ok_or(bad("missing source pelvis"))?;
            let idx = item.idx as usize;
            apply_scaled_translation(
                Some(src),
                tar,
                worlds[idx].pos,
                source.tpose.joints[idx].world.pos,
                target.scalar,
                source.scalar,
                &target.tpose,
                working,
            )?;
        }
        // A custom rig can legitimately map the entire spine to a single
        // joint. End interpolation has no interval in that case (i/(n-1)
        // is 0/0), so the old primitive produces a nonfinite rotation.
        // Use the ordinary exact single-joint swing/twist path instead.
        // Keep the frozen multi-joint interpolation and primitive intact.
        if name == "spine" && is_full_chain(tar)? && tar.is_some_and(|t| t.len() > 1) {
            let first = src.first().ok_or(bad("missing source spine"))?;
            let last = src.last().ok_or(bad("missing source spine"))?;
            let tar = tar.map(ChainSlot::Items).unwrap_or(ChainSlot::Missing);
            apply_end_interp(
                ChainSlot::Items(src),
                tar,
                worlds[first.idx as usize].rot,
                worlds[last.idx as usize].rot,
                &target.tpose,
                working,
            )?;
        } else {
            let observed: Vec<_> = src.iter().map(|item| worlds[item.idx as usize]).collect();
            apply_chain(Some(src), tar, &observed, &target.tpose, working)?;
        }
    }
    Ok(())
}
