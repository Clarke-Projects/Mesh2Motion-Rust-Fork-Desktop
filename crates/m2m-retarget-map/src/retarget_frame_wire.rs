//! Versioned stateless LE f64 retarget batch wire. Fixed fields are precisely
//! those consumed by the qualified whole-frame chain kernel. No names/world
//! TRS reconstruction, no retained engine/rig handle, no JSON numeric drift.
use crate::retarget_frame::{apply_validated_frame, validate_frame_inputs, MAX_FRAME_BONES};
use crate::retarget_joint::Joint;
use crate::retarget_pose::Pose;
use crate::retarget_retargeter::SourceWorld;
use crate::retarget_rig::Rig;
use crate::retarget_rigitem::RigItem;
use crate::retarget_transform::Transform;

pub const MAX_FRAME_WIRE: usize = 4 * 1024 * 1024;
pub const MAX_FRAME_CHUNK: usize = 64;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameWireError;
type Res<T> = Result<T, FrameWireError>;
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let end = self.at.checked_add(n).ok_or(FrameWireError)?;
        let result = self.bytes.get(self.at..end).ok_or(FrameWireError)?;
        self.at = end;
        Ok(result)
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| FrameWireError)?,
        ))
    }
    fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| FrameWireError)?,
        ))
    }
    fn f64(&mut self) -> Res<f64> {
        Ok(f64::from_bits(u64::from_le_bytes(
            self.take(8)?.try_into().map_err(|_| FrameWireError)?,
        )))
    }
    fn floats<const N: usize>(&mut self) -> Res<[f64; N]> {
        let mut a = [0.0; N];
        for x in &mut a {
            *x = self.f64()?;
        }
        Ok(a)
    }
    fn transform(&mut self) -> Res<Transform> {
        Ok(Transform {
            rot: self.floats()?,
            pos: self.floats()?,
            scl: self.floats()?,
        })
    }
    fn pose(&mut self, n: usize, kind: u8) -> Res<Pose> {
        let mut pose = Pose::new();
        if kind == 2 {
            pose.root_offset = self.transform()?;
            pose.pose_offset = self.transform()?;
        }
        for i in 0..n {
            let mut joint = Joint::new();
            joint.index = i as i32;
            joint.pindex = self.i32()?;
            if kind == 0 {
                joint.world.pos = self.floats()?;
            } else {
                joint.local = self.transform()?;
            }
            pose.joints.push(joint);
        }
        Ok(pose)
    }
    fn chains(&mut self, n: usize, bones: usize) -> Res<Vec<(String, Vec<RigItem>)>> {
        if n > 256 {
            return Err(FrameWireError);
        }
        let mut result = Vec::with_capacity(n);
        for _ in 0..n {
            let len = self.u32()? as usize;
            if len == 0 || len > 128 {
                return Err(FrameWireError);
            }
            let name = std::str::from_utf8(self.take(len)?)
                .map_err(|_| FrameWireError)?
                .to_owned();
            let count = self.u32()? as usize;
            if count > bones {
                return Err(FrameWireError);
            }
            let mut items = Vec::with_capacity(count);
            for _ in 0..count {
                items.push(RigItem {
                    idx: self.i32()?,
                    pidx: self.i32()?,
                    swing: self.floats()?,
                    twist: self.floats()?,
                });
            }
            result.push((name, items));
        }
        Ok(result)
    }
}

/// TL-frame v1 header RTS1, source/target bone and chain counts, frame count,
/// two scales, source rest world-pos+parent, target rest local+parent,
/// working offsets and locals+parent, ordered chains and observed frame rows.
/// Output RTO1, target count/frame count, full working local TRS for every
/// sequential frame. Exact f64 payload preserved, atomic output on error.
pub fn run_frame_wire(bytes: &[u8]) -> Res<Vec<u8>> {
    if bytes.len() > MAX_FRAME_WIRE {
        return Err(FrameWireError);
    }
    let mut r = Reader { bytes, at: 0 };
    if r.take(4)? != b"RTS1" {
        return Err(FrameWireError);
    }
    let sn = r.u32()? as usize;
    let tn = r.u32()? as usize;
    let sc = r.u32()? as usize;
    let tc = r.u32()? as usize;
    let frames = r.u32()? as usize;
    if sn == 0
        || tn == 0
        || sn > MAX_FRAME_BONES
        || tn > MAX_FRAME_BONES
        || frames == 0
        || frames > MAX_FRAME_CHUNK
    {
        return Err(FrameWireError);
    }
    let size = 12usize
        .checked_add(
            tn.checked_mul(frames)
                .and_then(|n| n.checked_mul(80))
                .ok_or(FrameWireError)?,
        )
        .ok_or(FrameWireError)?;
    if size > MAX_FRAME_WIRE {
        return Err(FrameWireError);
    }
    let ss = r.f64()?;
    let ts = r.f64()?;
    let sp = r.pose(sn, 0)?;
    let tp = r.pose(tn, 1)?;
    let mut working = r.pose(tn, 2)?;
    let source = Rig {
        scalar: ss,
        tpose: sp,
        chains: r.chains(sc, sn)?,
    };
    let target = Rig {
        scalar: ts,
        tpose: tp,
        chains: r.chains(tc, tn)?,
    };
    validate_frame_inputs(&source, &target, &working).map_err(|_| FrameWireError)?;
    let expected = sn
        .checked_mul(frames)
        .and_then(|n| n.checked_mul(56))
        .ok_or(FrameWireError)?;
    if bytes.len() - r.at != expected {
        return Err(FrameWireError);
    }
    let mut output = Vec::with_capacity(size);
    output.extend_from_slice(b"RTO1");
    output.extend_from_slice(&(tn as u32).to_le_bytes());
    output.extend_from_slice(&(frames as u32).to_le_bytes());
    for _ in 0..frames {
        let mut obs = Vec::with_capacity(sn);
        for _ in 0..sn {
            obs.push(SourceWorld {
                pos: r.floats()?,
                rot: r.floats()?,
            });
        }
        apply_validated_frame(&source, &target, &obs, &mut working).map_err(|_| FrameWireError)?;
        for joint in &working.joints {
            for n in joint
                .local
                .rot
                .iter()
                .chain(&joint.local.pos)
                .chain(&joint.local.scl)
            {
                output.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
    Ok(output)
}
