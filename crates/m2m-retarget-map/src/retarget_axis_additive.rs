//! Dormant AxisAdditive source semantics, reusing the qualified retarget math.
//! No scene mutation or per-joint bridge. The caller owns the pose and receives
//! an explicit decision, including the original no-op/warning cases.
use crate::motion::{Quat, Vec3};
use crate::retarget_math::from_quat;
use crate::retarget_quat::{quat_from_axis_angle, quat_mul, quat_pmul_invert};
use crate::retarget_transform::{from_mul, Transform};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisJoint {
    pub index: usize,
    pub parent_world: Transform,
    pub local: Transform,
    pub twist: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisAdditiveOutcome {
    NoRotation,
    MissingChain,
    UnsupportedAxis,
    Rotation { index: usize, rotation: Quat },
}

pub fn axis_additive(
    angle: f64,
    axis: &str,
    first_joint: Option<&AxisJoint>,
) -> AxisAdditiveOutcome {
    if angle == 0.0 {
        return AxisAdditiveOutcome::NoRotation;
    }
    let Some(joint) = first_joint else {
        return AxisAdditiveOutcome::MissingChain;
    };
    // Legacy apply computes the parent/child world rotation before dispatch;
    // the pure function does not mutate or inspect a host Pose.
    let current = from_mul(&joint.parent_world, &joint.local);
    if axis != "y" {
        return AxisAdditiveOutcome::UnsupportedAxis;
    }
    let world_axis = from_quat(current.rot, joint.twist);
    let rotated = quat_mul(quat_from_axis_angle(world_axis, angle), current.rot);
    AxisAdditiveOutcome::Rotation {
        index: joint.index,
        rotation: quat_pmul_invert(rotated, joint.parent_world.rot),
    }
}
