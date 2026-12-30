//! Pure camera geometry candidate. Input is actual posed world positions and
//! an explicitly verified anatomical frame, not inferred bone names or image.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

mod camera_shake;
pub use camera_shake::CameraShakeState;

mod control_camera;
pub use control_camera::{
    plan_turntable, validate_control_camera, CameraControlError, CameraControlLimits,
    TurntablePlan, CONTROL_CAMERA_COMPONENT_LIMIT,
};

mod scene_camera_fit;
pub use scene_camera_fit::{
    plan_scene_camera_fit, CameraFitBasis, CameraFitError, SceneCameraFitInput, SceneCameraFitPlan,
};

mod view_helper;
pub use view_helper::{
    view_helper_pointer_ndc, view_helper_viewport, HelperAxis, HelperFrame, HelperOrbit, HelperRect,
};

mod rig_frame;
pub use rig_frame::{
    canonical_root_index, infer_rig_frame, observed_bone_bounds, observed_descendant_indices,
    RootRotations,
};

pub type Vec3 = [f64; 3];
pub type Mat4 = [f64; 16];
const EPS: f64 = 1e-8;
const NEAR: f64 = 0.01;
const FOV: f64 = 40.;
pub const MAX_JOINTS: usize = 4096;
const MIN_DIMENSION: u32 = 64;
const MAX_DIMENSION: u32 = 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RigFrame {
    pub up: Vec3,
    pub right: Vec3,
    pub forward: Vec3,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}
impl View {
    pub const ALL: [View; 6] = [
        Self::Front,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
    ];
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Projection {
    Orthographic,
    Perspective,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Framing {
    pub center: Vec3,
    pub bounds: Bounds,
    pub frame: RigFrame,
    pub half_width: f64,
    pub half_height: f64,
    pub depth_extent: f64,
    pub diagonal: f64,
    pub margin: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CameraMetadata {
    pub projection: Projection,
    pub position: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub near: f64,
    pub far: f64,
    pub view_matrix: Mat4,
    pub projection_matrix: Mat4,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub left: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub right: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub top: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bottom: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fov_degrees: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub aspect: Option<f64>,
}

/// Explicit geometric result only; occlusion and visibility belong to the
/// actual scene renderer/ray query, and are not represented by this type.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectedJoint {
    pub u: f64,
    pub v: f64,
    pub depth: f64,
    pub in_frame: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GeometryError {
    EmptyRig,
    JointLimit,
    NonFinitePosition,
    InvalidFrame,
    InvalidDimensions,
    EmptyFocus,
    UnknownJoint(usize),
    DuplicateJoint(usize),
    GeometryOverflow,
    DegenerateCamera,
    InvalidCamera,
    InvalidParentTopology,
    UndefinedProjection,
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn scale(a: Vec3, k: f64) -> Vec3 {
    a.map(|x| x * k)
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}
fn finite(a: Vec3) -> bool {
    a.iter().all(|v| v.is_finite())
}
fn normalized(a: Vec3) -> Result<Vec3, GeometryError> {
    let n = length(a);
    if !n.is_finite() || n <= EPS {
        return Err(GeometryError::DegenerateCamera);
    }
    Ok(scale(a, 1. / n))
}

fn validate_frame(f: RigFrame) -> Result<(), GeometryError> {
    if [f.up, f.right, f.forward]
        .into_iter()
        .any(|a| !finite(a) || (length(a) - 1.).abs() > EPS)
        || dot(f.up, f.right).abs() > EPS
        || dot(f.up, f.forward).abs() > EPS
        || dot(f.right, f.forward).abs() > EPS
        || length(sub(cross(f.up, f.right), f.forward)) > EPS
    {
        return Err(GeometryError::InvalidFrame);
    }
    Ok(())
}

fn validate_dimensions(width: u32, height: u32) -> Result<f64, GeometryError> {
    if !(MIN_DIMENSION..=MAX_DIMENSION).contains(&width)
        || !(MIN_DIMENSION..=MAX_DIMENSION).contains(&height)
    {
        return Err(GeometryError::InvalidDimensions);
    }
    Ok(f64::from(width) / f64::from(height))
}

/// Calculate the exact AABB of selected posed joints; compute extents along
/// the explicit anatomical axes using all eight corners, like Three Box3.
pub fn compute_framing(
    positions: &[Vec3],
    frame: RigFrame,
    width: u32,
    height: u32,
    focus: Option<&[usize]>,
) -> Result<Framing, GeometryError> {
    validate_dimensions(width, height)?;
    validate_frame(frame)?;
    if positions.is_empty() {
        return Err(GeometryError::EmptyRig);
    }
    if positions.len() > MAX_JOINTS {
        return Err(GeometryError::JointLimit);
    }
    if positions.iter().any(|p| !finite(*p)) {
        return Err(GeometryError::NonFinitePosition);
    }
    let mut bounds = Bounds {
        min: [f64::INFINITY; 3],
        max: [f64::NEG_INFINITY; 3],
    };
    let mut expand = |p: Vec3| {
        for (i, value) in p.into_iter().enumerate() {
            bounds.min[i] = bounds.min[i].min(value);
            bounds.max[i] = bounds.max[i].max(value);
        }
    };
    if let Some(indices) = focus {
        if indices.is_empty() {
            return Err(GeometryError::EmptyFocus);
        }
        let mut seen = HashSet::new();
        for &idx in indices {
            let p = positions.get(idx).ok_or(GeometryError::UnknownJoint(idx))?;
            if !seen.insert(idx) {
                return Err(GeometryError::DuplicateJoint(idx));
            }
            expand(*p);
        }
    } else {
        positions.iter().copied().for_each(expand);
    }
    let center = scale(add(bounds.min, bounds.max), 0.5);
    let diagonal = length(sub(bounds.max, bounds.min)).max(1e-3);
    let mut extent = [0.0_f64; 3];
    for x in [bounds.min[0], bounds.max[0]] {
        for y in [bounds.min[1], bounds.max[1]] {
            for z in [bounds.min[2], bounds.max[2]] {
                let delta = sub([x, y, z], center);
                for (i, axis) in [frame.right, frame.up, frame.forward]
                    .into_iter()
                    .enumerate()
                {
                    extent[i] = extent[i].max(dot(delta, axis).abs());
                }
            }
        }
    }
    let margin = (0.12 * diagonal).max(0.05);
    let result = Framing {
        center,
        bounds,
        frame,
        half_width: extent[0] + margin,
        half_height: extent[1] + margin,
        depth_extent: extent[2],
        diagonal,
        margin,
    };
    if !finite(center)
        || ![
            result.half_width,
            result.half_height,
            result.depth_extent,
            diagonal,
            margin,
        ]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(GeometryError::GeometryOverflow);
    }
    Ok(result)
}

pub fn view_basis(view: View, frame: RigFrame) -> Result<(Vec3, Vec3), GeometryError> {
    validate_frame(frame)?;
    Ok(match view {
        View::Front => (frame.forward, frame.up),
        View::Back => (scale(frame.forward, -1.), frame.up),
        View::Left => (scale(frame.right, -1.), frame.up),
        View::Right => (frame.right, frame.up),
        View::Top => (frame.up, scale(frame.forward, -1.)),
        View::Bottom => (scale(frame.up, -1.), frame.forward),
    })
}

/// Immutable camera token. Construct only via checked geometry; metadata is
/// the same column-major WebGL camera matrix contract exposed by live Three.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    metadata: CameraMetadata,
}
impl Camera {
    pub fn metadata(&self) -> &CameraMetadata {
        &self.metadata
    }
    pub fn project_joint(&self, world: Vec3) -> Result<ProjectedJoint, GeometryError> {
        let m = &self.metadata;
        project_observed_joint(world, &m.view_matrix, &m.projection_matrix, m.near, m.far)
    }
}

/// The renderer may construct its own camera object from the canonical numeric
/// parameters. Project against its *observed* matrices, not a second camera
/// whose data could drift from the actual rendered capture.
pub fn project_observed_joint(
    world: Vec3,
    view_matrix: &Mat4,
    projection_matrix: &Mat4,
    near: f64,
    far: f64,
) -> Result<ProjectedJoint, GeometryError> {
    if !near.is_finite()
        || !far.is_finite()
        || near <= 0.
        || far <= near
        || !view_matrix
            .iter()
            .chain(projection_matrix)
            .all(|v| v.is_finite())
    {
        return Err(GeometryError::InvalidCamera);
    }
    if !finite(world) {
        return Err(GeometryError::NonFinitePosition);
    }
    let p = transform(view_matrix, [world[0], world[1], world[2], 1.]);
    let depth = -p[2];
    let ndc = transform(projection_matrix, p);
    if ndc[3] == 0. || !ndc.iter().all(|v| v.is_finite()) || !depth.is_finite() {
        return Err(GeometryError::UndefinedProjection);
    }
    let u = (ndc[0] / ndc[3] + 1.) * 0.5;
    let v = (1. - ndc[1] / ndc[3]) * 0.5;
    if !u.is_finite() || !v.is_finite() {
        return Err(GeometryError::UndefinedProjection);
    }
    Ok(ProjectedJoint {
        u,
        v,
        depth,
        in_frame: (0.0..=1.0).contains(&u)
            && (0.0..=1.0).contains(&v)
            && depth >= near
            && depth <= far,
    })
}

fn transform(m: &Mat4, p: [f64; 4]) -> [f64; 4] {
    std::array::from_fn(|r| m[r] * p[0] + m[r + 4] * p[1] + m[r + 8] * p[2] + m[r + 12] * p[3])
}

pub fn create_observation_camera(
    view: View,
    f: Framing,
    width: u32,
    height: u32,
    projection: Projection,
) -> Result<Camera, GeometryError> {
    let aspect = validate_dimensions(width, height)?;
    let (offset, up) = view_basis(view, f.frame)?;
    if !finite(f.center)
        || !finite(f.bounds.min)
        || !finite(f.bounds.max)
        || f.bounds.min.iter().zip(f.bounds.max).any(|(a, b)| *a > b)
        || ![
            f.half_width,
            f.half_height,
            f.depth_extent,
            f.diagonal,
            f.margin,
        ]
        .iter()
        .all(|v| v.is_finite())
        || f.margin <= 0.
        || f.half_width < f.margin
        || f.half_height < f.margin
        || f.depth_extent < 0.
        || f.diagonal <= 0.
    {
        return Err(GeometryError::InvalidCamera);
    }
    let side = matches!(view, View::Left | View::Right);
    let overhead = matches!(view, View::Top | View::Bottom);
    let vw = if side {
        f.depth_extent + f.margin
    } else {
        f.half_width
    };
    let vh = if overhead {
        f.depth_extent + f.margin
    } else {
        f.half_height
    };
    let vd = if side {
        f.half_width - f.margin
    } else if overhead {
        f.half_height - f.margin
    } else {
        f.depth_extent
    };
    let tan = (FOV * std::f64::consts::PI / 360.).tan();
    let distance = match projection {
        Projection::Orthographic => f.diagonal * 2. + vd + 0.1,
        Projection::Perspective => (vh / tan).max(vw / (tan * aspect)) + vd + 0.1,
    };
    let position = add(f.center, scale(offset, distance));
    let far = distance + f.diagonal * 2.;
    if !finite(position) || !distance.is_finite() || !far.is_finite() || far <= NEAR {
        return Err(GeometryError::GeometryOverflow);
    }
    // Camera local +Z looks backward; view matrix = inverse of orthonormal
    // world matrix. Three camera_metadata target is ONE unit forward.
    let z = normalized(sub(position, f.center))?;
    let x = normalized(cross(up, z))?;
    let y = cross(z, x);
    let target = sub(position, z);
    if target == position {
        return Err(GeometryError::DegenerateCamera);
    }
    let view_matrix = [
        x[0],
        y[0],
        z[0],
        0.,
        x[1],
        y[1],
        z[1],
        0.,
        x[2],
        y[2],
        z[2],
        0.,
        -dot(x, position),
        -dot(y, position),
        -dot(z, position),
        1.,
    ];
    let (pm, left, right, top, bottom, fov_degrees, perspective_aspect) = match projection {
        Projection::Orthographic => {
            let hh = vh.max(vw / aspect).max(1e-3);
            let hw = hh * aspect;
            (
                [
                    1. / hw,
                    0.,
                    0.,
                    0.,
                    0.,
                    1. / hh,
                    0.,
                    0.,
                    0.,
                    0.,
                    -2. / (far - NEAR),
                    0.,
                    0.,
                    0.,
                    -(far + NEAR) / (far - NEAR),
                    1.,
                ],
                Some(-hw),
                Some(hw),
                Some(hh),
                Some(-hh),
                None,
                None,
            )
        }
        Projection::Perspective => (
            [
                1. / (tan * aspect),
                0.,
                0.,
                0.,
                0.,
                1. / tan,
                0.,
                0.,
                0.,
                0.,
                -(far + NEAR) / (far - NEAR),
                -1.,
                0.,
                0.,
                -2. * far * NEAR / (far - NEAR),
                0.,
            ],
            None,
            None,
            None,
            None,
            Some(FOV),
            Some(aspect),
        ),
    };
    if !finite(target)
        || !view_matrix.iter().chain(&pm).all(|v| v.is_finite())
        || pm[0] == 0.
        || pm[5] == 0.
    {
        return Err(GeometryError::GeometryOverflow);
    }
    Ok(Camera {
        metadata: CameraMetadata {
            projection,
            position,
            target,
            up,
            near: NEAR,
            far,
            view_matrix,
            projection_matrix: pm,
            left,
            right,
            top,
            bottom,
            fov_degrees,
            aspect: perspective_aspect,
        },
    })
}
