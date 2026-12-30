//! Nonactivated visible-viewport framing candidate. Unlike the six offscreen
//! observation cameras, this preserves the observed live orbit orientation.
//! The caller decides when fitting is authorized (initial/explicit fit only).
use super::{
    add, cross, dot, finite, length, scale, sub, Bounds, Vec3, CONTROL_CAMERA_COMPONENT_LIMIT,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct CameraFitBasis {
    pub right: Vec3,
    pub up: Vec3,
    pub back: Vec3,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct SceneCameraFitInput {
    pub bounds: Bounds,
    pub basis: CameraFitBasis,
    pub effective_fov_degrees: f64,
    pub aspect: f64,
    pub near: f64,
    pub far: f64,
    /// Fraction of each screen half-axis permitted for the projected bounds.
    pub ndc_margin: f64,
    pub min_distance: f64,
    pub max_distance: f64,
    /// Explicit hard ceiling for proposing an expanded orbit limit.
    pub hard_max: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct SceneCameraFitPlan {
    pub target: Vec3,
    pub position: Vec3,
    pub distance: f64,
    pub max_distance: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum CameraFitError {
    InvalidInput,
    CannotFit,
}

pub fn plan_scene_camera_fit(
    input: SceneCameraFitInput,
) -> Result<SceneCameraFitPlan, CameraFitError> {
    let SceneCameraFitInput {
        bounds,
        basis,
        effective_fov_degrees,
        aspect,
        near,
        far,
        ndc_margin,
        min_distance,
        max_distance,
        hard_max,
    } = input;
    let CameraFitBasis { right, up, back } = basis;
    let orthonormal = [right, up, back]
        .into_iter()
        .all(|v| finite(v) && (length(v) - 1.0).abs() <= 1e-8)
        && dot(right, up).abs() <= 1e-8
        && dot(right, back).abs() <= 1e-8
        && dot(up, back).abs() <= 1e-8
        && length(sub(cross(right, up), back)) <= 1e-8;
    if !finite(bounds.min)
        || !finite(bounds.max)
        || (0..3).any(|i| bounds.min[i] > bounds.max[i])
        || !orthonormal
        || ![
            effective_fov_degrees,
            aspect,
            near,
            far,
            ndc_margin,
            min_distance,
            max_distance,
            hard_max,
        ]
        .into_iter()
        .all(f64::is_finite)
        || effective_fov_degrees <= 0.0
        || effective_fov_degrees >= 180.0
        || aspect <= 0.0
        || near <= 0.0
        || far <= near
        || ndc_margin <= 0.0
        || ndc_margin > 1.0
        || min_distance < 0.0
        || max_distance < min_distance
        || hard_max < max_distance
        || hard_max > CONTROL_CAMERA_COMPONENT_LIMIT
    {
        return Err(CameraFitError::InvalidInput);
    }
    let target = scale(add(bounds.min, bounds.max), 0.5);
    if !finite(target) {
        return Err(CameraFitError::InvalidInput);
    }
    let vertical = (effective_fov_degrees.to_radians() * 0.5).tan() * ndc_margin;
    let horizontal = vertical * aspect;
    if !vertical.is_finite() || !horizontal.is_finite() || vertical <= 0.0 || horizontal <= 0.0 {
        return Err(CameraFitError::InvalidInput);
    }
    let mut distance = min_distance;
    let mut furthest = hard_max;
    // Every point in an AABB is in the convex hull of these eight corners.
    // At a camera at target + d*back, depth is d - dot(corner-target,back).
    // Fit each corner into both perspective side planes and near/far planes.
    for x in [bounds.min[0], bounds.max[0]] {
        for y in [bounds.min[1], bounds.max[1]] {
            for z in [bounds.min[2], bounds.max[2]] {
                let local = sub([x, y, z], target);
                let depth_offset = dot(local, back);
                let requirement = (dot(local, right).abs() / horizontal)
                    .max(dot(local, up).abs() / vertical)
                    .max(near + 1e-8 * near.max(1.0));
                distance = distance.max(depth_offset + requirement);
                furthest = furthest.min(depth_offset + far - 1e-8 * far.max(1.0));
            }
        }
    }
    if !distance.is_finite() || !furthest.is_finite() || distance > furthest {
        return Err(CameraFitError::CannotFit);
    }
    let position = add(target, scale(back, distance));
    if !position
        .into_iter()
        .chain(target)
        .all(|v| v.is_finite() && v.abs() <= CONTROL_CAMERA_COMPONENT_LIMIT)
    {
        return Err(CameraFitError::CannotFit);
    }
    Ok(SceneCameraFitPlan {
        target,
        position,
        distance,
        max_distance: max_distance.max(distance),
    })
}
