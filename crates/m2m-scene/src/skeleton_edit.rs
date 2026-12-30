//! Pure translation-drag planning. No scene mutation, picking, rotation
//! finalization, mirror inference, undo, or renderer authority belongs here.
use crate::{Affine64, NodeId, ValidatedScene};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TranslationTarget {
    Local([f64; 3]),
    World([f64; 3]),
}

/// The explicit selected node must belong to this exact scene snapshot's
/// editable bone set. Callers must authenticate selection/revision separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkeletonEditError {
    DuplicateBone(NodeId),
    UnknownBone(NodeId),
    NotEditableBone(NodeId),
    SingularTransform(NodeId),
    NonFiniteTransform(NodeId),
    PreservationFailed(NodeId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneEdit {
    pub id: NodeId,
    pub before: Affine64,
    pub after: Affine64,
}

fn finite_point(p: [f64; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
}
fn with_translation(mut a: Affine64, p: [f64; 3]) -> Affine64 {
    a.0[9..].copy_from_slice(&p);
    a
}
fn position(a: Affine64) -> [f64; 3] {
    [a.0[9], a.0[10], a.0[11]]
}
fn close(a: Affine64, b: Affine64) -> bool {
    a.finite()
        && b.finite()
        && a.0
            .iter()
            .zip(b.0)
            .all(|(x, y)| (x - y).abs() <= 1e-10 * x.abs().max(y.abs()).max(1.0))
}

/// Plan one translation (mesh placement provides World, gizmo/MCP Local).
/// Direct editable bone children retain their full world matrix if `independent`.
/// Unlike decomposed quaternion re-pinning, translation does not alter any local
/// linear block, hence remains exactly representable even with skew induced by
/// nonuniform ancestor scales. Other direct children follow as in the editor.
/// All changes are returned only after full preflight, without mutating input.
/// This is the drag sample, NOT the separate drop-time rest-axis rotation step.
pub fn plan_bone_translation(
    scene: &ValidatedScene,
    editable_bones: &[NodeId],
    selected: NodeId,
    target: TranslationTarget,
    independent: bool,
) -> Result<Vec<BoneEdit>, SkeletonEditError> {
    let nodes = &scene.scene().nodes;
    let mut bones = BTreeSet::new();
    for &id in editable_bones {
        if id.index() >= nodes.len() {
            return Err(SkeletonEditError::UnknownBone(id));
        }
        if !bones.insert(id) {
            return Err(SkeletonEditError::DuplicateBone(id));
        }
    }
    if !bones.contains(&selected) {
        return Err(SkeletonEditError::NotEditableBone(selected));
    }
    let node = &nodes[selected.index()];
    let parent_world = node.parent.map_or(Affine64::IDENTITY, |p| {
        scene.world(p).expect("validated parent")
    });
    let parent_inverse = parent_world
        .inverse()
        .ok_or(SkeletonEditError::SingularTransform(
            node.parent.unwrap_or(selected),
        ))?;
    let local = match target {
        TranslationTarget::Local(p) => p,
        TranslationTarget::World(p) => parent_inverse.transform_point(p),
    };
    if !finite_point(local) {
        return Err(SkeletonEditError::NonFiniteTransform(selected));
    }
    let updated = with_translation(node.local, local);
    let new_world = parent_world.compose(updated);
    if !new_world.finite() {
        return Err(SkeletonEditError::NonFiniteTransform(selected));
    }
    let inv_new = new_world
        .inverse()
        .ok_or(SkeletonEditError::SingularTransform(selected))?;
    let mut edits = vec![BoneEdit {
        id: selected,
        before: node.local,
        after: updated,
    }];
    let mut children = vec![Vec::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            children[p.index()].push(NodeId::new(i as u32));
        }
    }
    let mut stack = Vec::new();
    for &id in &children[selected.index()] {
        let n = &nodes[id.index()];
        let pin = independent && bones.contains(&id);
        let next = if pin {
            let old = scene.world(id).expect("validated child");
            let adjusted = with_translation(n.local, inv_new.transform_point(position(old)));
            edits.push(BoneEdit {
                id,
                before: n.local,
                after: adjusted,
            });
            adjusted
        } else {
            n.local
        };
        stack.push((id, new_world.compose(next), pin));
    }
    while let Some((id, world, pinned)) = stack.pop() {
        if !world.finite() {
            return Err(SkeletonEditError::NonFiniteTransform(id));
        }
        if pinned && !close(world, scene.world(id).expect("validated descendant")) {
            return Err(SkeletonEditError::PreservationFailed(id));
        }
        for &child in &children[id.index()] {
            stack.push((child, world.compose(nodes[child.index()].local), pinned));
        }
    }
    Ok(edits)
}

/// Checked TRS representation of a requested affine at the existing signed
/// local scale. No arbitrary sign reassignment, scale edit, or shear approximation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RepresentableTrs {
    pub translation: [f64; 3],
    /// Unit quaternion in x, y, z, w order.
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrsPreflightError {
    NonFinite,
    Singular,
    Unrepresentable,
}

// 128 floating-point epsilons: conservative operation-count allowance for
// 3x3 inverse, multiply, quaternion conversion and reconstruction. Not an
// asset-specific threshold, nor an absolute tolerance on small linear scales.
const TRS_ROUNDING: f64 = 128.0 * f64::EPSILON;

fn rotation_columns([x, y, z, w]: [f64; 4]) -> [[f64; 3]; 3] {
    [
        [
            1. - 2. * (y * y + z * z),
            2. * (x * y + z * w),
            2. * (x * z - y * w),
        ],
        [
            2. * (x * y - z * w),
            1. - 2. * (x * x + z * z),
            2. * (y * z + x * w),
        ],
        [
            2. * (x * z + y * w),
            2. * (y * z - x * w),
            1. - 2. * (x * x + y * y),
        ],
    ]
}

impl RepresentableTrs {
    pub fn affine(self) -> Affine64 {
        let cols = rotation_columns(self.rotation);
        let mut out = Affine64::translation(self.translation);
        for (c, col) in cols.into_iter().enumerate() {
            for (r, value) in col.into_iter().enumerate() {
                out.0[c * 3 + r] = value * self.scale[c];
            }
        }
        out
    }
}

fn same_trs_affine(a: Affine64, b: Affine64) -> bool {
    if !a.finite() || !b.finite() {
        return false;
    }
    for c in 0..4 {
        let range = c * 3..c * 3 + 3;
        let floor = if c == 3 { 1. } else { 0. };
        let magnitude = a.0[range.clone()]
            .iter()
            .chain(&b.0[range.clone()])
            .map(|v| v.abs())
            .fold(floor, f64::max);
        if a.0[range.clone()]
            .iter()
            .zip(&b.0[range])
            .any(|(x, y)| (x - y).abs() > TRS_ROUNDING * magnitude)
        {
            return false;
        }
    }
    true
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Exact relative matrix representability (up to f64 arithmetic rounding),
/// including a proper unit quaternion and caller-supplied signed local scale.
/// If an affine needs shear or a scale change, return Unrepresentable instead
/// of decomposing it approximately. This is a pure gate, not a live drop plan.
pub fn local_trs_for_world(
    parent: Affine64,
    requested: Affine64,
    scale: [f64; 3],
) -> Result<RepresentableTrs, TrsPreflightError> {
    use TrsPreflightError::*;
    if !parent.finite() || !requested.finite() || !finite_point(scale) {
        return Err(NonFinite);
    }
    if scale.contains(&0.) {
        return Err(Singular);
    }
    let local = parent.inverse().ok_or(Singular)?.compose(requested);
    if !local.finite() {
        return Err(NonFinite);
    }
    let cols: [[f64; 3]; 3] =
        std::array::from_fn(|c| std::array::from_fn(|r| local.0[3 * c + r] / scale[c]));
    if cols.iter().any(|v| !finite_point(*v)) {
        return Err(NonFinite);
    }
    for i in 0..3 {
        for j in i..3 {
            let expected = if i == j { 1. } else { 0. };
            if (dot(cols[i], cols[j]) - expected).abs() > TRS_ROUNDING {
                return Err(Unrepresentable);
            }
        }
    }
    let [a, d, g] = cols[0];
    let [b, e, h] = cols[1];
    let [c, f, i] = cols[2];
    let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if (determinant - 1.).abs() > TRS_ROUNDING {
        return Err(Unrepresentable);
    }
    let trace = a + e + i;
    let mut q = if trace > 0. {
        let s = 2. * (trace + 1.).sqrt();
        [(h - f) / s, (c - g) / s, (d - b) / s, s / 4.]
    } else if a > e && a > i {
        let s = 2. * (1. + a - e - i).sqrt();
        [s / 4., (b + d) / s, (c + g) / s, (h - f) / s]
    } else if e > i {
        let s = 2. * (1. + e - a - i).sqrt();
        [(b + d) / s, s / 4., (f + h) / s, (c - g) / s]
    } else {
        let s = 2. * (1. + i - a - e).sqrt();
        [(c + g) / s, (f + h) / s, s / 4., (d - b) / s]
    };
    let norm = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    if !norm.is_finite() || norm == 0. {
        return Err(Unrepresentable);
    }
    q.iter_mut().for_each(|x| *x /= norm);
    let result = RepresentableTrs {
        translation: position(local),
        rotation: q,
        scale,
    };
    let recomposed = result.affine();
    if !same_trs_affine(local, recomposed)
        || !same_trs_affine(requested, parent.compose(recomposed))
    {
        return Err(Unrepresentable);
    }
    Ok(result)
}
