//! Pure anatomical inference and ordered scene selection. The host observes
//! names, parent identities, posed world positions and the optional canonical
//! root's bind/world quaternions; no Three or renderer state lives here.
use super::{
    add, cross, dot, finite, normalized, scale, sub, validate_frame, Bounds, GeometryError,
    RigFrame, Vec3, MAX_JOINTS,
};

const WORLD_UP: Vec3 = [0., 1., 0.];
const WORLD_RIGHT: Vec3 = [-1., 0., 0.];
const WORLD_FORWARD: Vec3 = [0., 0., 1.];
const THRESHOLD: f64 = 1e-10;

type Quat = [f64; 4];
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootRotations {
    pub index: usize,
    pub bind: Option<Quat>,
    pub world: Quat,
}

// The original JavaScript regexes use /i (not /iu): ASCII letters cannot
// match a non-ASCII case fold. Work on UTF-16 units, including lone surrogates.
fn ascii_lower(unit: u16) -> u16 {
    if (65..=90).contains(&unit) {
        unit + 32
    } else {
        unit
    }
}
fn starts_ascii(name: &[u16], pattern: &[u8]) -> bool {
    name.len() >= pattern.len()
        && name
            .iter()
            .zip(pattern)
            .all(|(&c, &p)| ascii_lower(c) == u16::from(p))
}
fn contains_ascii(name: &[u16], pattern: &[u8]) -> bool {
    name.windows(pattern.len())
        .any(|window| starts_ascii(window, pattern))
}
fn word(unit: u16) -> bool {
    matches!(unit, 48..=57 | 65..=90 | 95 | 97..=122)
}
fn delimiter(unit: u16) -> bool {
    matches!(unit, 0x0009..=0x000d | 0x0020 | 0x002d | 0x005f | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}
fn arm_side(name: &[u16], short: &[u8], long: &[u8]) -> bool {
    // /(upperarm|shoulder|arm|wing)[_\s-]?(l|left)\b/i, preserving
    // both backtracking possibilities for an optional single delimiter.
    for i in 0..name.len() {
        let tail = &name[i..];
        for pattern in [b"upperarm".as_slice(), b"shoulder", b"arm", b"wing"] {
            if !starts_ascii(tail, pattern) {
                continue;
            }
            let rest = &tail[pattern.len()..];
            for skipped in 0..=usize::from(rest.first().is_some_and(|c| delimiter(*c))) {
                let suffix = &rest[skipped..];
                for side in [short, long] {
                    if starts_ascii(suffix, side)
                        && suffix.get(side.len()).is_none_or(|&c| !word(c))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}
pub fn canonical_root_index(names: &[Vec<u16>]) -> Option<usize> {
    names
        .iter()
        .position(|name| name.len() == 4 && starts_ascii(name, b"root"))
}
fn quaternion_normalized(q: Quat) -> Result<Quat, GeometryError> {
    let [x, y, z, w] = q;
    let len = (x * x + y * y + z * z + w * w).sqrt();
    if !len.is_finite() {
        return Err(GeometryError::InvalidFrame);
    }
    if len == 0. {
        return Ok([0., 0., 0., 1.]);
    }
    Ok(q.map(|v| v * (1. / len)))
}
fn rotate(v: Vec3, q: Quat) -> Vec3 {
    // Three r187 Vector3.applyQuaternion expression order.
    let [vx, vy, vz] = v;
    let [qx, qy, qz, qw] = q;
    let tx = 2. * (qy * vz - qz * vy);
    let ty = 2. * (qz * vx - qx * vz);
    let tz = 2. * (qx * vy - qy * vx);
    [
        vx + qw * tx + qy * tz - qz * ty,
        vy + qw * ty + qz * tx - qx * tz,
        vz + qw * tz + qx * ty - qy * tx,
    ]
}
fn perpendicular(candidate: Vec3, reference: Vec3) -> Result<Vec3, GeometryError> {
    let projected = add(candidate, scale(reference, -dot(candidate, reference)));
    if dot(projected, projected) > THRESHOLD {
        return normalized(projected);
    }
    let fallback = add(WORLD_RIGHT, scale(reference, -dot(WORLD_RIGHT, reference)));
    if dot(fallback, fallback) > THRESHOLD {
        return normalized(fallback);
    }
    normalized(cross(WORLD_FORWARD, reference))
}

/// The canonical root bind convention is taken from the observed inverse
/// bind, never from a guessed fixed model orientation. Fallback uses the
/// first matching actual anatomical pair, preserving ordered name selection.
pub fn infer_rig_frame(
    names: &[Vec<u16>],
    positions: &[Vec3],
    rotations: Option<RootRotations>,
) -> Result<RigFrame, GeometryError> {
    if names.len() != positions.len() || names.len() > MAX_JOINTS {
        return Err(GeometryError::JointLimit);
    }
    if positions.iter().any(|&p| !finite(p)) {
        return Err(GeometryError::NonFinitePosition);
    }
    let canonical = canonical_root_index(names);
    if canonical.is_some() != rotations.is_some() {
        return Err(GeometryError::InvalidFrame);
    }
    if let Some(rot) = rotations {
        if Some(rot.index) != canonical {
            return Err(GeometryError::InvalidFrame);
        }
        if let Some(bind) = rot.bind {
            let [x, y, z, w] = quaternion_normalized(bind)?;
            let component = std::f64::consts::FRAC_1_SQRT_2;
            let reference_dot = x * (-component) + y * 0. + z * 0. + w * component;
            if reference_dot.abs() > 0.999 {
                let q = quaternion_normalized(rot.world)?;
                let frame = RigFrame {
                    up: rotate([0., 0., 1.], q),
                    right: rotate([-1., 0., 0.], q),
                    forward: rotate([0., -1., 0.], q),
                };
                validate_frame(frame)?;
                return Ok(frame);
            }
        }
    }
    let first = (!names.is_empty()).then_some(0);
    let last = names.len().checked_sub(1);
    let root = names
        .iter()
        .position(|n| {
            [b"pelvis".as_slice(), b"hips", b"root"]
                .iter()
                .any(|p| contains_ascii(n, p))
        })
        .or(first);
    let head = names
        .iter()
        .position(|n| contains_ascii(n, b"head"))
        .or(last);
    let mut up = match (root, head) {
        (Some(r), Some(h)) if r != h => sub(positions[h], positions[r]),
        _ => [0.; 3],
    };
    if dot(up, up) < THRESHOLD {
        up = WORLD_UP;
    }
    up = normalized(up)?;
    let left = names.iter().position(|n| arm_side(n, b"l", b"left"));
    let right = names.iter().position(|n| arm_side(n, b"r", b"right"));
    let mut right_axis = match (left, right) {
        (Some(l), Some(r)) if l != r => sub(positions[r], positions[l]),
        _ => [0.; 3],
    };
    if dot(right_axis, right_axis) < THRESHOLD {
        right_axis = perpendicular(WORLD_RIGHT, up)?;
    }
    right_axis = perpendicular(right_axis, up)?;
    let forward = normalized(cross(up, right_axis))?;
    right_axis = normalized(cross(forward, up))?;
    let frame = RigFrame {
        up,
        right: right_axis,
        forward,
    };
    validate_frame(frame)?;
    Ok(frame)
}

/// Legacy bounds-only helper ignores absent/out-of-range focused bones and
/// counts duplicates once for extents (duplicates cannot change an AABB).
pub fn observed_bone_bounds(
    positions: &[Vec3],
    focus: Option<&[Option<usize>]>,
) -> Result<Option<Bounds>, GeometryError> {
    if positions.len() > MAX_JOINTS {
        return Err(GeometryError::JointLimit);
    }
    let mut bounds: Option<Bounds> = None;
    let mut expand = |p: Vec3| -> Result<(), GeometryError> {
        if !finite(p) {
            return Err(GeometryError::NonFinitePosition);
        }
        if let Some(b) = bounds.as_mut() {
            for (i, v) in p.into_iter().enumerate() {
                b.min[i] = b.min[i].min(v);
                b.max[i] = b.max[i].max(v);
            }
        } else {
            bounds = Some(Bounds { min: p, max: p });
        }
        Ok(())
    };
    if let Some(indices) = focus {
        for &index in indices {
            if let Some(p) = index.and_then(|i| positions.get(i)) {
                expand(*p)?;
            }
        }
    } else {
        for &p in positions {
            expand(p)?;
        }
    }
    Ok(bounds)
}

/// Ordered DFS of descendants including the root. Reject malformed cycles
/// before any traversal; the old recursive scene helper could recurse forever.
pub fn observed_descendant_indices(
    parents: &[Option<usize>],
    root: Option<usize>,
) -> Result<Vec<usize>, GeometryError> {
    if parents.len() > MAX_JOINTS {
        return Err(GeometryError::JointLimit);
    }
    let Some(root) = root.filter(|&index| index < parents.len()) else {
        return Ok(vec![]);
    };
    let mut children = vec![Vec::new(); parents.len()];
    for (child, parent) in parents.iter().enumerate() {
        if let Some(p) = parent {
            let Some(list) = children.get_mut(*p) else {
                return Err(GeometryError::UnknownJoint(*p));
            };
            list.push(child);
        }
    }
    let mut state = vec![0u8; parents.len()];
    for start in 0..parents.len() {
        let mut current = Some(start);
        while let Some(i) = current {
            match state[i] {
                1 => return Err(GeometryError::InvalidParentTopology),
                2 => break,
                _ => state[i] = 1,
            }
            current = parents[i];
        }
        let mut current = Some(start);
        while let Some(i) = current {
            if state[i] != 1 {
                break;
            }
            state[i] = 2;
            current = parents[i];
        }
    }
    let mut result = Vec::new();
    let mut stack = vec![root];
    while let Some(i) = stack.pop() {
        result.push(i);
        stack.extend(children[i].iter().rev().copied());
    }
    Ok(result)
}
