//! Numerical viewport-control policy. Actual OrbitControls, the authoritative
//! camera and GUI ownership/transition arbitration belong to the host.
use super::{length, sub, Vec3};
use serde::{Deserialize, Serialize};

pub const CONTROL_CAMERA_COMPONENT_LIMIT: f64 = 1000.0;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct CameraControlLimits {
    pub enabled: bool,
    pub min_distance: f64,
    pub max_distance: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum CameraControlError {
    SessionConflict,
    BadRequest,
}

/// Historical validation order: a control/interaction conflict wins even
/// when the requested camera numbers are malformed. The caller separately
/// validates the MCP payload schema (including valid next turntable speed).
/// Existing limits are observations, not silently clamped or rewritten.
pub fn validate_control_camera(
    controls: Option<CameraControlLimits>,
    interacting: bool,
    next_turntable: f64,
    position: Vec3,
    target: Vec3,
) -> Result<(), CameraControlError> {
    let Some(controls) = controls else {
        return Err(CameraControlError::SessionConflict);
    };
    if !controls.enabled || interacting || next_turntable > 0.0 {
        return Err(CameraControlError::SessionConflict);
    }
    let distance = length(sub(position, target));
    if !position
        .into_iter()
        .chain(target)
        .all(|value| value.is_finite() && value.abs() <= CONTROL_CAMERA_COMPONENT_LIMIT)
        || distance < controls.min_distance
        || distance > controls.max_distance
    {
        return Err(CameraControlError::BadRequest);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct TurntablePlan {
    pub speed: f64,
    pub auto_rotate: bool,
    pub auto_rotate_speed: f64,
    /// A positive speed copies this value into the existing live target.
    /// Stopping leaves the current target untouched.
    pub target_override: Option<Vec3>,
}

/// Numerical setter policy only. The GUI/MCP host must first arbitrate active
/// transitions/pointer ownership; the plan never mutates a live camera.
pub fn plan_turntable(speed: f64) -> Option<TurntablePlan> {
    if !speed.is_finite() || speed < 0.0 {
        return None;
    }
    let auto_rotate = speed > 0.0;
    Some(TurntablePlan {
        speed,
        auto_rotate,
        auto_rotate_speed: -speed,
        target_override: auto_rotate.then_some([0., 1., 0.]),
    })
}
