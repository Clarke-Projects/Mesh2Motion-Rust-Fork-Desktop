//! Create's native local bone editor. This is the same draft consumed by
//! bind/export; no separate GUI pose and no replacement of source geometry.
use m2m_scene::{
    plan_bone_translation, Affine64, Limits, Node, NodeId, RootSet, Scene, TranslationTarget,
    ValidatedScene,
};
use m2m_skeleton_edit::{
    math::{average_child_direction, Mat4 as Matrix64, Quat, Vec3},
    UndoRedoHistory,
};
use m2m_skin_core::paint_names::{paint_name_plan, PaintName};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, SkinnedRig};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditMode {
    Translate,
    Rotate,
}
#[derive(Clone)]
struct Pose {
    locals: Vec<([f32; 3], [f32; 4], [f32; 3])>,
    bind: Vec<Mat4>,
}
impl Pose {
    fn capture(rig: &SkinnedRig) -> Self {
        Self {
            locals: rig
                .nodes
                .iter()
                .map(|n| (n.translation, n.rotation, n.scale))
                .collect(),
            bind: rig.inverse_bind.clone(),
        }
    }
    fn restore(&self, rig: &mut SkinnedRig) {
        for (n, (t, q, s)) in rig.nodes.iter_mut().zip(&self.locals) {
            n.translation = *t;
            n.rotation = *q;
            n.scale = *s;
        }
        rig.inverse_bind.clone_from(&self.bind);
    }
}
#[derive(Clone)]
pub struct SkeletonEditor {
    pub mirror: bool,
    pub independent: bool,
    history: UndoRedoHistory<Pose>,
    rest_world: Option<Vec<WorldPose>>,
}
impl Default for SkeletonEditor {
    fn default() -> Self {
        Self {
            mirror: true,
            independent: false,
            history: UndoRedoHistory::new(50),
            rest_world: None,
        }
    }
}
fn id(i: usize) -> Result<NodeId, String> {
    Ok(NodeId::new(
        u32::try_from(i).map_err(|_| "Skeleton node limit")?,
    ))
}
fn parents(rig: &SkinnedRig) -> Result<Vec<Option<usize>>, String> {
    let mut p = vec![None; rig.nodes.len()];
    for (i, n) in rig.nodes.iter().enumerate() {
        for &c in &n.children {
            let slot = p.get_mut(c).ok_or("Missing child node")?;
            if slot.replace(i).is_some() {
                return Err("Multiple joint ancestors".into());
            }
        }
    }
    Ok(p)
}
pub(crate) fn scene(rig: &SkinnedRig) -> Result<ValidatedScene, String> {
    let parents = parents(rig)?;
    let mut nodes = Vec::with_capacity(rig.nodes.len());
    for (i, n) in rig.nodes.iter().enumerate() {
        let m = Matrix64::from_trs(
            Vec3(n.translation.map(f64::from)),
            Quat(n.rotation.map(f64::from)),
            Vec3(n.scale.map(f64::from)),
        )
        .0;
        nodes.push(Node {
            name: n.name.clone(),
            source_id: None,
            parent: parents[i].map(id).transpose()?,
            local: Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|j| m[j])),
            instance: None,
        });
    }
    let roots = parents
        .iter()
        .enumerate()
        .filter(|(_, p)| p.is_none())
        .map(|(i, _)| id(i))
        .collect::<Result<Vec<_>, _>>()?;
    Scene {
        roots: vec![RootSet {
            name: "Create fitting".into(),
            roots,
        }],
        nodes,
        ..Scene::default()
    }
    .validate(&Limits::default())
    .map_err(|e| format!("Invalid editable skeleton: {e:?}"))
}
/// Exact current source joint-palette positions in actual editor world space.
/// Direct node parent membership is required; don't invent a skeletal edge
/// through arbitrary helper nodes.
pub(crate) fn geometry_template_joints(
    rig: &SkinnedRig,
) -> Result<Vec<m2m_scene::auto_rig_centerline::TemplateJoint>, String> {
    let parents = parents(rig)?;
    let sc = scene(rig)?;
    let index = rig
        .joint_nodes
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect::<HashMap<_, _>>();
    rig.joint_nodes
        .iter()
        .map(|&n| {
            let world = sc
                .world(id(n)?)
                .ok_or("Missing actual template joint world")?;
            Ok(m2m_scene::auto_rig_centerline::TemplateJoint {
                parent: parents[n].and_then(|p| index.get(&p).copied()),
                position: world.transform_point([0.; 3]),
            })
        })
        .collect()
}
pub(crate) fn bind_matrices(rig: &SkinnedRig) -> Result<Vec<Mat4>, String> {
    let scene = scene(rig)?;
    rig.joint_nodes
        .iter()
        .map(|&j| {
            let v = scene
                .world(id(j)?)
                .ok_or("Missing edited joint world")?
                .inverse()
                .ok_or("Singular edited joint world")?
                .0;
            let values = [
                v[0], v[1], v[2], 0., v[3], v[4], v[5], 0., v[6], v[7], v[8], 0., v[9], v[10],
                v[11], 1.,
            ]
            .map(|v| v as f32);
            if values.iter().any(|v| !v.is_finite()) {
                return Err("Edited bind matrix exceeds Float32".into());
            }
            Ok(Mat4::from_array(values))
        })
        .collect()
}
/// Exact installed StepEditSkeleton.ts right-side selection regex.
fn right(name: &str) -> bool {
    let n = name.to_lowercase();
    ["right_", "r_"].iter().any(|p| n.starts_with(*p))
        || ["_right", "_r", ".right", ".r", "-right", "-r"]
            .iter()
            .any(|p| n.ends_with(*p))
}
fn counterpart(rig: &SkinnedRig, j: usize) -> Result<Option<usize>, String> {
    let p = parents(rig)?;
    let ids: HashMap<_, _> = rig
        .joint_nodes
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect();
    let orig: Vec<Vec<u16>> = rig
        .joint_names
        .iter()
        .map(|n| n.encode_utf16().collect())
        .collect();
    let lower: Vec<Vec<u16>> = rig
        .joint_names
        .iter()
        .map(|n| n.to_lowercase().encode_utf16().collect())
        .collect();
    let names: Vec<_> = rig
        .joint_nodes
        .iter()
        .enumerate()
        .map(|(i, &n)| PaintName {
            original: &orig[i],
            lower: &lower[i],
            parent: p[n].and_then(|v| ids.get(&v).copied()),
        })
        .collect();
    Ok(paint_name_plan(names[j], &names)
        .map_err(|e| format!("Mirror bone name plan: {e:?}"))?
        .edit_base_match)
}
/// StepEditSkeleton.apply_mirror_mode uses Euler XYZ (Three r187
/// Euler.setFromQuaternion followed by Quaternion.setFromEuler), including
/// the gimbal branch and canonical quaternion sign; do not mirror arbitrary
/// axes or preserve the original quaternion hemisphere by assumption.
fn mirror_rotation(q: [f64; 4]) -> [f64; 4] {
    let m = Matrix64::from_trs(Vec3([0.; 3]), Quat(q), Vec3([1.; 3])).0;
    let y = m[8].clamp(-1., 1.).asin();
    let (x, z) = if m[8].abs() < 0.9999999 {
        ((-m[9]).atan2(m[10]), (-m[4]).atan2(m[0]))
    } else {
        (m[6].atan2(m[5]), 0.)
    };
    let (s1, c1) = (x / 2.).sin_cos();
    let (s2, c2) = (-y / 2.).sin_cos();
    let (s3, c3) = (-z / 2.).sin_cos();
    [
        s1 * c2 * c3 + c1 * s2 * s3,
        c1 * s2 * c3 - s1 * c2 * s3,
        c1 * c2 * s3 + s1 * s2 * c3,
        c1 * c2 * c3 - s1 * s2 * s3,
    ]
}
fn translation(
    rig: &mut SkinnedRig,
    j: usize,
    target: [f64; 3],
    independent: bool,
) -> Result<(), String> {
    let scene = scene(rig)?;
    let bones = rig
        .joint_nodes
        .iter()
        .map(|&n| id(n))
        .collect::<Result<Vec<_>, _>>()?;
    let edits = plan_bone_translation(
        &scene,
        &bones,
        bones[j],
        TranslationTarget::Local(target),
        independent,
    )
    .map_err(|e| format!("Bone translation refused: {e:?}"))?;
    for edit in edits {
        rig.nodes[edit.id.index()].translation =
            std::array::from_fn(|i| edit.after.0[9 + i] as f32);
    }
    Ok(())
}
// Installed IndependentBoneMovement.ts: pin direct bone children during
// translation, then re-aim parent and selected bone from the fixed rest axes.
// This helper shares the existing checked scene planner and f64 quaternion math.
#[derive(Clone, Copy)]
struct WorldPose {
    p: Vec3,
    q: Quat,
}
fn world_pose(w: Affine64) -> Result<WorldPose, String> {
    let m = w.0;
    let matrix = Matrix64([
        m[0], m[1], m[2], 0., m[3], m[4], m[5], 0., m[6], m[7], m[8], 0., m[9], m[10], m[11], 1.,
    ]);
    let mut scales = [
        Vec3([m[0], m[1], m[2]]).length(),
        Vec3([m[3], m[4], m[5]]).length(),
        Vec3([m[6], m[7], m[8]]).length(),
    ];
    if matrix.determinant() < 0. {
        scales[0] = -scales[0];
    }
    if scales.iter().any(|v| !v.is_finite() || v.abs() < 1e-14) {
        return Err("Independent edit encountered singular world scale".into());
    }
    let [a, b, c, d, e, f, g, h, i] = std::array::from_fn(|j| m[j] / scales[j / 3]);
    // Three Matrix4.decompose / Quaternion.setFromRotationMatrix, column-major.
    let tr = a + e + i;
    let q = if tr > 0. {
        let t = 0.5 / (tr + 1.).sqrt();
        Quat([(f - h) * t, (g - c) * t, (b - d) * t, 0.25 / t])
    } else if a > e && a > i {
        let t = 2. * (1. + a - e - i).sqrt();
        Quat([0.25 * t, (d + b) / t, (g + c) / t, (f - h) / t])
    } else if e > i {
        let t = 2. * (1. + e - a - i).sqrt();
        Quat([(d + b) / t, 0.25 * t, (h + f) / t, (g - c) / t])
    } else {
        let t = 2. * (1. + i - a - e).sqrt();
        Quat([(g + c) / t, (h + f) / t, 0.25 * t, (b - d) / t])
    };
    let q = q.normalize();
    if !q.0.iter().all(|v| v.is_finite()) {
        return Err("Independent edit world rotation is not finite".into());
    }
    Ok(WorldPose {
        p: Vec3([m[9], m[10], m[11]]),
        q,
    })
}
fn world_poses(rig: &SkinnedRig) -> Result<Vec<WorldPose>, String> {
    let sc = scene(rig)?;
    (0..rig.nodes.len())
        .map(|n| world_pose(sc.world(id(n)?).ok_or("Missing fitted bone world")?))
        .collect()
}
fn bone_children(rig: &SkinnedRig, node: usize) -> Vec<usize> {
    rig.nodes[node]
        .children
        .iter()
        .copied()
        .filter(|n| rig.joint_nodes.contains(n))
        .collect()
}
fn reaim(
    rig: &mut SkinnedRig,
    node: usize,
    rest: &[WorldPose],
    parents: &[Option<usize>],
) -> Result<(), String> {
    let children = bone_children(rig, node);
    let cur = world_poses(rig)?;
    let refdir = average_child_direction(
        rest[node].p,
        &children.iter().map(|&n| rest[n].p).collect::<Vec<_>>(),
    );
    let curdir = average_child_direction(
        cur[node].p,
        &children.iter().map(|&n| cur[n].p).collect::<Vec<_>>(),
    );
    if let (Some(a), Some(b)) = (refdir, curdir) {
        let world = Quat::from_unit_vectors(a, b).multiply(rest[node].q);
        let parent = parents[node].map_or(Quat::IDENTITY, |n| cur[n].q);
        rig.nodes[node].rotation = parent
            .invert()
            .multiply(world)
            .normalize()
            .0
            .map(|v| v as f32);
    }
    Ok(())
}
fn repin(rig: &mut SkinnedRig, node: usize, snapshot: &[WorldPose]) -> Result<(), String> {
    let sc = scene(rig)?;
    let w = sc.world(id(node)?).ok_or("Missing pin parent world")?;
    let inv = w.inverse().ok_or("Singular pin parent world")?;
    let rot = world_pose(w)?.q.invert();
    for child in bone_children(rig, node) {
        let position = inv.transform_point(snapshot[child].p.0);
        let rotation = rot.multiply(snapshot[child].q).normalize().0;
        if position
            .iter()
            .chain(rotation.iter())
            .any(|v| !v.is_finite() || !(*v as f32).is_finite())
        {
            return Err("Independent edit pin is not representable".into());
        }
        rig.nodes[child].translation = position.map(|v| v as f32);
        rig.nodes[child].rotation = rotation.map(|v| v as f32);
    }
    Ok(())
}
fn finalize_independent(rig: &mut SkinnedRig, j: usize, rest: &[WorldPose]) -> Result<(), String> {
    let node = rig.joint_nodes[j];
    let parents = parents(rig)?;
    // Snapshot once before either rotation just as installed finalize_drop.
    let snapshot = world_poses(rig)?;
    if let Some(parent) = parents[node].filter(|n| rig.joint_nodes.contains(n)) {
        reaim(rig, parent, rest, &parents)?;
        repin(rig, parent, &snapshot)?;
    }
    reaim(rig, node, rest, &parents)?;
    repin(rig, node, &snapshot)?;
    // Checked postcondition: direct children retain their world locations.
    let current = world_poses(rig)?;
    let mut pinned = bone_children(rig, node);
    if let Some(parent) = parents[node].filter(|n| rig.joint_nodes.contains(n)) {
        pinned.extend(bone_children(rig, parent));
    }
    if pinned
        .iter()
        .any(|&n| (current[n].p - snapshot[n].p).length() > 2e-5 * (1. + snapshot[n].p.length()))
    {
        return Err("Independent drop failed to preserve pinned joint positions".into());
    }
    Ok(())
}
fn check_independent_sides(rig: &SkinnedRig, j: usize, other: Option<usize>) -> Result<(), String> {
    if let Some(other) = other {
        let parents = parents(rig)?;
        let a = rig.joint_nodes[j];
        let b = rig.joint_nodes[other];
        let ancestor = |x: usize, mut n: usize| {
            while let Some(p) = parents[n] {
                if p == x {
                    return true;
                }
                n = p;
            }
            false
        };
        if a == b || ancestor(a, b) || ancestor(b, a) {
            return Err("Independent mirrored sides overlap".into());
        }
    }
    Ok(())
}
impl SkeletonEditor {
    pub(crate) fn capture_rest(&mut self, rig: &SkinnedRig) -> Result<(), String> {
        self.rest_world = Some(world_poses(rig)?);
        Ok(())
    }
    pub fn selectable(&self, name: &str) -> bool {
        !self.mirror || !right(name)
    }
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }
    /// Transient default mesh-placement preview: same local target and mirrored
    /// side as the committed editor, without changing history or bind matrices.
    pub(crate) fn drag_preview(
        &self,
        rig: &SkinnedRig,
        family: &str,
        j: usize,
        p: [f64; 3],
    ) -> Result<Vec<m2m_document::EvaluatedValue>, String> {
        let name = rig.joint_names.get(j).ok_or("Unknown exact bone ID")?;
        if name == "root"
            || !self.selectable(name)
            || p.iter().any(|v| !v.is_finite() || v.abs() > 1000.)
        {
            return Err("Use a selectable joint and finite local target".into());
        }
        let mirror = if self.mirror {
            counterpart(rig, j)?
        } else {
            None
        };
        let mut rows = vec![(j, p)];
        if let Some(other) = mirror {
            rows.push((other, [-p[0], p[1], p[2]]));
        }
        if self.independent {
            check_independent_sides(rig, j, mirror)?;
            let sc = scene(rig)?;
            let bones = rig
                .joint_nodes
                .iter()
                .map(|&n| id(n))
                .collect::<Result<Vec<_>, _>>()?;
            let mut pinned = vec![];
            for (j, p) in rows {
                for edit in
                    plan_bone_translation(&sc, &bones, bones[j], TranslationTarget::Local(p), true)
                        .map_err(|e| format!("Independent preview refused: {e:?}"))?
                {
                    let i = rig
                        .joint_nodes
                        .iter()
                        .position(|&n| n == edit.id.index())
                        .ok_or("Pinned bone identity")?;
                    pinned.push((i, [edit.after.0[9], edit.after.0[10], edit.after.0[11]]));
                }
            }
            rows = pinned;
        }
        rows.into_iter()
            .map(|(i, values)| {
                Ok(m2m_document::EvaluatedValue {
                    bone_id: m2m_document::stable_bone_id(family, i)
                        .map_err(|e| format!("Bone identity: {e:?}"))?,
                    index: u16::try_from(i).map_err(|_| "Bone index exceeds native limit")?,
                    property: m2m_document::AnimationProperty::Position,
                    values: values.to_vec(),
                })
            })
            .collect()
    }
    pub fn edit(
        &mut self,
        rig: &mut SkinnedRig,
        j: usize,
        mode: EditMode,
        values: &[f64],
    ) -> Result<(), String> {
        let name = rig.joint_names.get(j).ok_or("Unknown exact bone ID")?;
        if !self.selectable(name) {
            return Err("Bone is not selectable while mirror mode is active".into());
        }
        let len = match mode {
            EditMode::Translate => 3,
            EditMode::Rotate => 4,
        };
        if values.len() != len || values.iter().any(|v| !v.is_finite() || v.abs() > 1000.) {
            return Err("Invalid exact local bone transform".into());
        }
        let mirror = if self.mirror {
            counterpart(rig, j)?
        } else {
            None
        };
        if self.independent && mode == EditMode::Translate {
            check_independent_sides(rig, j, mirror)?;
            if self.rest_world.is_none() {
                self.capture_rest(rig)?;
            }
        }
        let old = Pose::capture(rig);
        // All changes occur on the worker-owned candidate. Restore this
        // snapshot locally too if any geometry/preflight fails before return.
        let result = (|| -> Result<(), String> {
            match mode {
                EditMode::Translate => {
                    let p = [values[0], values[1], values[2]];
                    translation(rig, j, p, self.independent)?;
                    if let Some(other) = mirror {
                        translation(rig, other, [-p[0], p[1], p[2]], self.independent)?;
                    }
                    if self.independent {
                        let rest = self
                            .rest_world
                            .as_deref()
                            .ok_or("Missing independent rest pose")?;
                        finalize_independent(rig, j, rest)?;
                        if let Some(other) = mirror {
                            finalize_independent(rig, other, rest)?;
                        }
                    }
                }
                EditMode::Rotate => {
                    let q = [values[0], values[1], values[2], values[3]];
                    let len = q.iter().map(|v| v * v).sum::<f64>().sqrt();
                    if (len - 1.).abs() > 0.001 {
                        return Err("Quaternion must be normalized".into());
                    }
                    let q = Quat(q).normalize().0;
                    rig.nodes[rig.joint_nodes[j]].rotation = q.map(|v| v as f32);
                    if let Some(other) = mirror {
                        rig.nodes[rig.joint_nodes[other]].rotation =
                            mirror_rotation(q).map(|v| v as f32);
                    }
                }
            }
            rig.inverse_bind = bind_matrices(rig)?;
            Ok(())
        })();
        if result.is_err() {
            old.restore(rig);
            return result;
        }
        self.history.store(old);
        Ok(())
    }
    /// Apply one explicitly reviewed chain as a single undo transaction. The
    /// installed independent-drop implementation re-aims local axes and pins
    /// descendants; mirror is disabled for this explicit stable-ID selection.
    /// Check every unrelated palette joint remains at the original world
    /// position and every selected joint reaches its reviewed world target.
    pub(crate) fn apply_reviewed_world_positions(
        &mut self,
        rig: &mut SkinnedRig,
        rows: &[m2m_scene::auto_rig_centerline::JointProposal],
    ) -> Result<(), String> {
        use std::collections::BTreeMap;
        if rows.is_empty() || rows.len() > 128 {
            return Err("Explicit bounded reviewed chain required".into());
        }
        let before = geometry_template_joints(rig)?;
        let snapshot = Pose::capture(rig);
        let close = |a: [f64; 3], b: [f64; 3]| {
            (Vec3(a) - Vec3(b)).length() <= 2e-5 * (1. + Vec3(b).length())
        };
        let mut selected = BTreeMap::new();
        for r in rows {
            let j = before.get(r.joint).ok_or("Unknown exact proposed joint")?;
            if j.parent.is_none()
                || r.proposed.iter().any(|v| !v.is_finite())
                || !close(r.original, j.position)
                || selected.insert(r.joint, r.proposed).is_some()
            {
                return Err("Stale, root, duplicate or invalid reviewed joint proposal".into());
            }
        }
        let result = (|| {
            let mut independent = self.clone();
            independent.mirror = false;
            independent.independent = true;
            for row in rows {
                let node = rig.joint_nodes[row.joint];
                let p = parents(rig)?[node].ok_or("Missing reviewed joint parent")?;
                let sc = scene(rig)?;
                let parent = sc
                    .world(id(p)?)
                    .ok_or("Missing joint parent transform")?
                    .inverse()
                    .ok_or("Singular reviewed parent transform")?;
                let local = parent.transform_point(row.proposed);
                independent.edit(rig, row.joint, EditMode::Translate, &local)?;
            }
            let after = geometry_template_joints(rig)?;
            if after.len() != before.len()
                || after.iter().enumerate().any(|(i, j)| {
                    !close(
                        j.position,
                        selected.get(&i).copied().unwrap_or(before[i].position),
                    ) || j.parent != before[i].parent
                })
            {
                return Err(
                    "Reviewed chain changed unrelated joint positions or did not reach target"
                        .into(),
                );
            }
            Ok(())
        })();
        if result.is_err() {
            snapshot.restore(rig);
            return result;
        }
        self.history.store(snapshot);
        Ok(())
    }
    pub fn history(&mut self, rig: &mut SkinnedRig, redo: bool) -> Result<(), String> {
        let current = Pose::capture(rig);
        let prior = if redo {
            self.history.redo(current)
        } else {
            self.history.undo(current)
        }
        .ok_or("No matching skeleton history entry")?;
        prior.restore(rig);
        Ok(())
    }
}

/// Reproduce HandHelper's ordered detach from the cloned template hierarchy.
/// Entire disconnected subtrees disappear, not merely names. This route runs
/// only on a fresh unbound preview whose vertices have root-only weights.
pub(crate) fn apply_hand_preset(
    rig: &mut SkinnedRig,
    hand: m2m_rig_catalog::HandSkeletonType,
) -> Result<(), String> {
    use m2m_rig_catalog::{hand_bone_removal::should_remove_hand_bone, HandSkeletonType};
    if hand == HandSkeletonType::AllFingers {
        return Ok(());
    }
    if rig.animation.is_some()
        || rig.joint_names.len() != rig.joint_nodes.len()
        || rig.inverse_bind.len() != rig.joint_nodes.len()
    {
        return Err("Hand preset requires complete unanimated source template".into());
    }
    let _ = parents(rig)?;
    let mut removed = vec![false; rig.nodes.len()];
    let mut stack = Vec::new();
    for (name, &node) in rig.joint_names.iter().zip(&rig.joint_nodes) {
        if should_remove_hand_bone(name, hand) {
            stack.push(node);
        }
    }
    while let Some(i) = stack.pop() {
        let flag = removed.get_mut(i).ok_or("Missing detached template node")?;
        if *flag {
            continue;
        }
        *flag = true;
        stack.extend(rig.nodes[i].children.iter().copied());
    }
    let mut node_map = vec![None; rig.nodes.len()];
    let mut nodes = Vec::new();
    for (i, node) in rig.nodes.iter().enumerate() {
        if !removed[i] {
            node_map[i] = Some(nodes.len());
            nodes.push(node.clone());
        }
    }
    for node in &mut nodes {
        node.children = node.children.iter().filter_map(|&i| node_map[i]).collect();
    }
    let mut joint_map = vec![None; rig.joint_nodes.len()];
    let mut joint_nodes = Vec::new();
    let mut names = Vec::new();
    let mut bind = Vec::new();
    for (i, &node) in rig.joint_nodes.iter().enumerate() {
        if let Some(new) = node_map.get(node).copied().flatten() {
            joint_map[i] =
                Some(u16::try_from(names.len()).map_err(|_| "Hand preset joint index limit")?);
            names.push(rig.joint_names[i].clone());
            joint_nodes.push(new);
            bind.push(rig.inverse_bind[i]);
        }
    }
    let root = names
        .iter()
        .position(|v| v == "root")
        .ok_or("Hand preset removed root")?;
    let root = u16::try_from(root).map_err(|_| "Hand preset root index limit")?;
    let mut joints = Vec::with_capacity(rig.vertices.len());
    for v in &rig.vertices {
        let mut row = [root; 4];
        for (i, dst) in row.iter_mut().enumerate() {
            if v.weights[i] != 0. {
                let j = joint_map
                    .get(usize::from(v.joints[i]))
                    .copied()
                    .flatten()
                    .ok_or("Hand preset would remove weighted source bone")?;
                if j != root {
                    return Err("Hand preset requires unbound root-only vertex weights".into());
                }
                *dst = j;
            }
        }
        joints.push(row);
    }
    rig.nodes = nodes;
    rig.joint_nodes = joint_nodes;
    rig.joint_names = names;
    rig.inverse_bind = bind;
    for (v, j) in rig.vertices.iter_mut().zip(joints) {
        v.joints = j;
    }
    Ok(())
}

#[cfg(test)]
mod geometry_review_transaction_tests {
    use super::*;
    use crate::{catalog::Assets, import_scene::ImportedModel, rigging::RiggingDraft};
    use m2m_rig_catalog::SkeletonType;
    #[test]
    fn one_reviewed_world_move_keeps_other_positions_and_undo_restores_exact_pose() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let source = ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        )
        .unwrap();
        let mut d = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
        d.begin_edit().unwrap();
        let before = geometry_template_joints(&d.preview).unwrap();
        let j = d
            .preview
            .joint_names
            .iter()
            .position(|n| n == "lowerarm_l")
            .expect("actual Human template forearm");
        let original = before[j].position;
        let proposed = [original[0], original[1] + 0.005, original[2]];
        let snapshot = Pose::capture(&d.preview);
        let row = m2m_scene::auto_rig_centerline::JointProposal {
            joint: j,
            original,
            proposed,
            half_widths: [0.02; 3],
            max_center_residual_fraction: 0.1,
            displacement: 0.005,
        };
        d.apply_reviewed_joint_positions(&[row]).unwrap();
        let after = geometry_template_joints(&d.preview).unwrap();
        assert!((Vec3(after[j].position) - Vec3(proposed)).length() < 1e-4);
        for (i, v) in after.iter().enumerate() {
            if i != j {
                assert!((Vec3(v.position) - Vec3(before[i].position)).length() < 1e-4);
            }
        }
        assert!(d.editor.as_ref().unwrap().can_undo());
        d.edit_history(false).unwrap();
        let restored = Pose::capture(&d.preview);
        assert_eq!(restored.locals, snapshot.locals);
        assert_eq!(restored.bind, snapshot.bind);
        assert!(!d.editor.as_ref().unwrap().can_undo());
    }
}
